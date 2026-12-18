//! Print to PDF: plan pages with their takeoff, markup and legend drawn as vectors over the
//! plan image, and the Summary as a printed quantity report. Pure: the plan image comes in
//! already rendered (see `print_ui`), so everything here runs in tests with synthetic docs.
//! The PDF itself is written by `rea_export::pdf_out`.
//!
//! Layout works in "view" points (the page as turned for display, `page_turn`) mapped onto
//! the paper by one scale and offset, so a rotated page prints the way it is shown.

use std::collections::HashMap;
use std::f64::consts::{PI, TAU};

use rea_core::annotations::{
    cloud_scallops, dimension_label, legend_rows, rect_corners, AnnotKind,
};
use rea_core::model::{ConditionStyle, CountShape, Geometry, Id, Point};
use rea_export::pdf_out::{
    fit_text, text_width, Fill, Font, PathData, PdfDoc, PdfError, Rgb, Stroke,
};

use crate::doc::Doc;
use crate::page_turn::PageTurn;
use crate::quantities::{SummaryRow, ZoneSummaryRow};

#[derive(Debug, thiserror::Error)]
pub enum PrintError {
    #[error("page range: {0}")]
    Range(String),
    #[error("no pages to print")]
    NoPages,
    #[error("page {0} is not in the project")]
    NoPage(usize),
    #[error("page {0} has no usable size")]
    PageSize(usize),
    #[error("{0}")]
    Pdf(#[from] PdfError),
}

/// Which pages to print.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PageChoice {
    #[default]
    Current,
    All,
    /// Page numbers typed as "1-3, 5" (1-based, as the page list shows them).
    Range,
}

/// Paper to print on. Plan size prints each page at its own size, one plan point to one
/// paper point.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Paper {
    #[default]
    PlanSize,
    Letter,
    Tabloid,
    ArchD,
}

impl Paper {
    pub const ALL: [Paper; 4] = [Paper::PlanSize, Paper::Letter, Paper::Tabloid, Paper::ArchD];

    pub fn label(self) -> &'static str {
        match self {
            Paper::PlanSize => "Plan size",
            Paper::Letter => "Letter 8.5 x 11 in",
            Paper::Tabloid => "Tabloid 11 x 17 in",
            Paper::ArchD => "Arch D 24 x 36 in",
        }
    }

    /// Short and long side in points; `None` for plan size.
    fn sides(self) -> Option<(f64, f64)> {
        match self {
            Paper::PlanSize => None,
            Paper::Letter => Some((612.0, 792.0)),
            Paper::Tabloid => Some((792.0, 1224.0)),
            Paper::ArchD => Some((1728.0, 2592.0)),
        }
    }
}

/// Everything the page print takes besides the doc.
#[derive(Debug, Clone, PartialEq)]
pub struct PrintOptions {
    pub paper: Paper,
    /// Resolution of the plan image on paper.
    pub dpi: f32,
    pub header_footer: bool,
    /// Area fill opacity, 0 to 1.
    pub fill_alpha: f32,
    /// Takeoff line width on paper, points.
    pub line_width: f64,
    /// Count marker size on paper, points.
    pub marker_size: f64,
    pub annotations: bool,
    pub legend: bool,
    /// Preformatted print date for the footer and report.
    pub date: String,
}

impl Default for PrintOptions {
    fn default() -> Self {
        Self {
            paper: Paper::PlanSize,
            dpi: 150.0,
            header_footer: true,
            fill_alpha: 0.35,
            line_width: 1.5,
            marker_size: 9.0,
            annotations: true,
            legend: true,
            date: String::new(),
        }
    }
}

/// Page indices (0-based) from 1-based text such as "1-3, 5". Repeats are kept once, in
/// the order typed.
pub fn parse_range(text: &str, count: usize) -> Result<Vec<usize>, PrintError> {
    let bad = |m: String| Err(PrintError::Range(m));
    let mut out: Vec<usize> = Vec::new();
    for part in text
        .split([',', ';'])
        .map(str::trim)
        .filter(|p| !p.is_empty())
    {
        let (a, b) = match part.split_once('-') {
            Some((a, b)) => (a.trim(), b.trim()),
            None => (part, part),
        };
        let (Ok(a), Ok(b)) = (a.parse::<usize>(), b.parse::<usize>()) else {
            return bad(format!("\"{part}\" is not a page number or range"));
        };
        if a == 0 || b == 0 || a > count || b > count {
            return bad(format!("\"{part}\" is outside pages 1 to {count}"));
        }
        if a > b {
            return bad(format!("\"{part}\" runs backwards"));
        }
        for p in a - 1..b {
            if !out.contains(&p) {
                out.push(p);
            }
        }
    }
    if out.is_empty() {
        return bad("type page numbers such as 1-3, 5".into());
    }
    Ok(out)
}

/// The pages a choice covers.
pub fn chosen_pages(
    choice: PageChoice,
    range: &str,
    current: usize,
    count: usize,
) -> Result<Vec<usize>, PrintError> {
    if count == 0 {
        return Err(PrintError::NoPages);
    }
    match choice {
        PageChoice::Current => Ok(vec![current.min(count - 1)]),
        PageChoice::All => Ok((0..count).collect()),
        PageChoice::Range => parse_range(range, count),
    }
}

const HEADER: f64 = 22.0;
const FOOTER: f64 = 20.0;
const MARGIN: f64 = 18.0;
const MAX_MEDIA: f64 = 14_400.0;

/// Where a turned page sits on the paper: view point `v` lands at `origin + v * scale`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Layout {
    pub media: (f64, f64),
    pub origin: (f64, f64),
    pub scale: f64,
    pub view: (f64, f64),
}

/// Fits a page of `view` size (turned) onto the paper, with header and footer bands.
pub fn layout(view: (f64, f64), paper: Paper, header_footer: bool) -> Layout {
    let bands = if header_footer { HEADER + FOOTER } else { 0.0 };
    let top = if header_footer { HEADER } else { 0.0 };
    match paper.sides() {
        None => {
            let scale = (MAX_MEDIA / view.0)
                .min((MAX_MEDIA - bands) / view.1)
                .min(1.0);
            Layout {
                media: (view.0 * scale, view.1 * scale + bands),
                origin: (0.0, top),
                scale,
                view,
            }
        }
        Some((short, long)) => {
            let media = if view.0 > view.1 {
                (long, short)
            } else {
                (short, long)
            };
            let avail = (media.0 - 2.0 * MARGIN, media.1 - 2.0 * MARGIN - bands);
            let scale = (avail.0 / view.0).min(avail.1 / view.1);
            Layout {
                media,
                origin: (
                    MARGIN + (avail.0 - view.0 * scale) / 2.0,
                    MARGIN + top + (avail.1 - view.1 * scale) / 2.0,
                ),
                scale,
                view,
            }
        }
    }
}

/// Largest plan image side and pixel count rendered for one printed page.
// shortcut: the plan image is capped at 16000 px a side and 160 MP so a huge sheet at high
// DPI cannot exhaust memory; upgrade to banded rendering if sharper large prints are needed.
const MAX_SIDE_PX: f64 = 16_000.0;
const MAX_PIXELS: f64 = 160.0e6;

/// Pixels per page point to render the plan at for `dpi` on this layout.
pub fn render_scale(l: &Layout, dpi: f32) -> f32 {
    let mut s = l.scale * f64::from(dpi.clamp(36.0, 600.0)) / 72.0;
    let (w, h) = l.view;
    s = s.min(MAX_SIDE_PX / w.max(h));
    s = s.min((MAX_PIXELS / (w * h)).sqrt());
    s as f32
}

/// A rendered plan image, already turned to the view, as RGB.
pub struct PlanRaster {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

/// One page's mapping from unrotated page points to paper points.
struct Mapper {
    turn: PageTurn,
    l: Layout,
}

impl Mapper {
    fn at(&self, p: Point) -> (f64, f64) {
        let v = self.turn.to_view(p);
        (
            self.l.origin.0 + v.x * self.l.scale,
            self.l.origin.1 + v.y * self.l.scale,
        )
    }

    fn all(&self, pts: &[Point]) -> Vec<(f64, f64)> {
        pts.iter().map(|p| self.at(*p)).collect()
    }
}

const BLACK: Rgb = [0, 0, 0];
const DASH: (f64, f64) = (6.0, 3.0);

/// Corners of a regular polygon around `c`, first corner at `start` radians.
fn regular(c: (f64, f64), rx: f64, ry: f64, n: usize, start: f64) -> Vec<(f64, f64)> {
    (0..n)
        .map(|i| {
            let a = start + TAU * i as f64 / n as f64;
            (c.0 + rx * a.cos(), c.1 + ry * a.sin())
        })
        .collect()
}

/// Outline of a count marker of `size` points centered at `c`.
// shortcut: door and window symbols print as squares; draw their own symbols once the
// viewer has them.
pub fn marker(shape: Option<CountShape>, c: (f64, f64), size: f64) -> Vec<(f64, f64)> {
    let r = size / 2.0;
    match shape {
        None | Some(CountShape::Circle) => regular(c, r, r, 24, 0.0),
        Some(CountShape::Ellipse) => regular(c, r, r * 0.65, 24, 0.0),
        Some(CountShape::Triangle) => regular(c, r, r, 3, -PI / 2.0),
        Some(CountShape::Diamond) => regular(c, r, r, 4, -PI / 2.0),
        Some(CountShape::Hexagon) => regular(c, r, r, 6, 0.0),
        Some(CountShape::Octagon) => regular(c, r, r, 8, PI / 8.0),
        Some(CountShape::Rectangle) => vec![
            (c.0 - r, c.1 - r * 0.6),
            (c.0 + r, c.1 - r * 0.6),
            (c.0 + r, c.1 + r * 0.6),
            (c.0 - r, c.1 + r * 0.6),
        ],
        Some(_) => regular(c, r * 2f64.sqrt(), r * 2f64.sqrt(), 4, PI / 4.0),
    }
}

/// Draws project page `index` onto a new PDF page: plan image, takeoffs, annotations,
/// legend, then header and footer. `size` is the unrotated page size in points; `nth` is
/// this sheet's place in the print job and `of` the job's page count.
#[allow(clippy::too_many_arguments)]
pub fn draw_page(
    pdf: &mut PdfDoc,
    doc: &Doc,
    index: usize,
    size: (f64, f64),
    plan: Option<&PlanRaster>,
    opts: &PrintOptions,
    nth: usize,
    of: usize,
) -> Result<(), PrintError> {
    let page = doc.pages.get(index).ok_or(PrintError::NoPage(index + 1))?;
    if !(size.0 > 0.0 && size.1 > 0.0 && size.0.is_finite() && size.1.is_finite()) {
        return Err(PrintError::PageSize(index + 1));
    }
    let turn = PageTurn::new(size, doc.page_quarters(index));
    let l = layout(turn.view_size(), opts.paper, opts.header_footer);
    let m = Mapper { turn, l };
    let image = match plan {
        Some(r) => Some(pdf.add_image(r.width, r.height, &r.rgb)?),
        None => None,
    };
    let mut pg = pdf.page(l.media.0, l.media.1)?;
    let (vw, vh) = (l.view.0 * l.scale, l.view.1 * l.scale);
    if let Some(im) = image {
        pg.image(im, l.origin.0, l.origin.1, vw, vh)?;
    }
    // Sheet edge, so a blank or missing plan still shows where the page is.
    let edge = PathData::polygon(vec![
        l.origin,
        (l.origin.0 + vw, l.origin.1),
        (l.origin.0 + vw, l.origin.1 + vh),
        (l.origin.0, l.origin.1 + vh),
    ]);
    pg.path(&edge, Some(Stroke::solid([160, 160, 160], 0.5)), None)?;

    let conds: HashMap<Id, _> = doc.conditions.iter().map(|c| (c.id, c)).collect();
    for t in doc.takeoffs.iter().filter(|t| t.page_id == page.id) {
        let c = conds.get(&t.condition_id);
        let color = c.map_or([255, 0, 0], |c| c.color);
        let line = Stroke {
            dash: t.negative.then_some(DASH),
            ..Stroke::solid(color, opts.line_width)
        };
        match &t.geometry {
            Geometry::Polyline(v) => pg.path(&PathData::polyline(m.all(v)), Some(line), None)?,
            Geometry::Polygon { outer, backouts } => {
                let mut fill_path = PathData::polygon(m.all(outer));
                for b in backouts {
                    fill_path.push(m.all(b), true);
                }
                if opts.fill_alpha > 0.0 {
                    let fill = Fill {
                        color,
                        alpha: opts.fill_alpha,
                        even_odd: true,
                    };
                    pg.path(&fill_path, None, Some(fill))?;
                }
                pg.path(&PathData::polygon(m.all(outer)), Some(line), None)?;
                for b in backouts {
                    let hole = Stroke {
                        dash: Some(DASH),
                        ..line
                    };
                    pg.path(&PathData::polygon(m.all(b)), Some(hole), None)?;
                }
            }
            Geometry::Point(p) => {
                let shape = c.and_then(|c| {
                    (c.style == ConditionStyle::Count)
                        .then_some(c.count_shape)
                        .flatten()
                });
                let fill = Fill {
                    color,
                    alpha: 1.0,
                    even_odd: false,
                };
                pg.path(
                    &PathData::polygon(marker(shape, m.at(*p), opts.marker_size)),
                    Some(Stroke::solid(BLACK, 0.5)),
                    Some(fill),
                )?;
            }
        }
    }

    if opts.annotations {
        for an in doc
            .markup
            .annotations
            .iter()
            .filter(|a| a.page_id == page.id)
        {
            let color = an.color;
            let st = Stroke::solid(color, 1.0);
            let (a, b) = (m.at(an.a), m.at(an.b));
            match &an.kind {
                AnnotKind::Text(t) => pg.text(a.0, a.1 + 10.0, Font::Helvetica, 10.0, color, t)?,
                AnnotKind::Line => pg.path(&PathData::polyline(vec![a, b]), Some(st), None)?,
                AnnotKind::Arrow => {
                    pg.path(&PathData::polyline(vec![a, b]), Some(st), None)?;
                    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
                    let len = dx.hypot(dy);
                    if len > 0.0 {
                        let (ux, uy) = (dx / len, dy / len);
                        let (hl, hw) = (8.0, 3.5);
                        let base = (b.0 - ux * hl, b.1 - uy * hl);
                        let head = vec![
                            b,
                            (base.0 - uy * hw, base.1 + ux * hw),
                            (base.0 + uy * hw, base.1 - ux * hw),
                        ];
                        let fill = Fill {
                            color,
                            alpha: 1.0,
                            even_odd: false,
                        };
                        pg.path(&PathData::polygon(head), None, Some(fill))?;
                    }
                }
                AnnotKind::Rectangle => {
                    let c = rect_corners(an.a, an.b);
                    pg.path(&PathData::polygon(m.all(&c)), Some(st), None)?;
                }
                AnnotKind::Cloud => {
                    let step = 9.0 / l.scale;
                    let r = 4.5;
                    let mut p = PathData::default();
                    for c in cloud_scallops(an.a, an.b, step) {
                        p.push(regular(m.at(c), r, r, 16, 0.0), true);
                    }
                    pg.path(&p, Some(st), None)?;
                }
                AnnotKind::Dimension => {
                    pg.path(&PathData::polyline(vec![a, b]), Some(st), None)?;
                    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
                    let len = dx.hypot(dy).max(1e-9);
                    let n = (-dy / len * 4.0, dx / len * 4.0);
                    for e in [a, b] {
                        let tick = vec![(e.0 - n.0, e.1 - n.1), (e.0 + n.0, e.1 + n.1)];
                        pg.path(&PathData::polyline(tick), Some(st), None)?;
                    }
                    let label =
                        dimension_label(an.a, an.b, page.scale.as_ref(), doc.project.measure);
                    let w = text_width(Font::Helvetica, 9.0, &label);
                    let mid = ((a.0 + b.0) / 2.0 + n.0 * 1.5, (a.1 + b.1) / 2.0 + n.1 * 1.5);
                    pg.text(
                        mid.0 - w / 2.0,
                        mid.1 + 3.0,
                        Font::Helvetica,
                        9.0,
                        color,
                        &label,
                    )?;
                }
            }
        }
    }

    if opts.legend && doc.markup.legend.visible {
        let rows = legend_rows(&doc.conditions, &doc.takeoffs, page.id);
        if !rows.is_empty() {
            let at = doc
                .markup
                .legend
                .positions
                .get(&page.id)
                .copied()
                .unwrap_or(Point { x: 10.0, y: 10.0 });
            let top = m.at(at);
            let (line, font) = (12.0, 8.0);
            let labels: Vec<String> = rows
                .iter()
                .map(|r| format!("{} {}", r.number, r.name))
                .collect();
            let w = labels
                .iter()
                .map(|t| text_width(Font::Helvetica, font, t))
                .fold(0.0, f64::max)
                + 24.0;
            let h = line * rows.len() as f64 + 6.0;
            let bx = PathData::polygon(vec![
                top,
                (top.0 + w, top.1),
                (top.0 + w, top.1 + h),
                (top.0, top.1 + h),
            ]);
            let white = Fill {
                color: [255, 255, 255],
                alpha: 0.9,
                even_odd: false,
            };
            pg.path(&bx, Some(Stroke::solid(BLACK, 0.75)), Some(white))?;
            for (i, (r, t)) in rows.iter().zip(&labels).enumerate() {
                let cy = top.1 + 3.0 + line * i as f64 + line / 2.0;
                let dot = Fill {
                    color: r.color,
                    alpha: 1.0,
                    even_odd: false,
                };
                pg.path(
                    &PathData::polygon(regular((top.0 + 9.0, cy), 3.5, 3.5, 16, 0.0)),
                    None,
                    Some(dot),
                )?;
                pg.text(top.0 + 18.0, cy + 3.0, Font::Helvetica, font, BLACK, t)?;
            }
        }
    }

    if opts.header_footer {
        let (mw, mh) = l.media;
        let x0 = if opts.paper == Paper::PlanSize {
            8.0
        } else {
            MARGIN
        };
        let x1 = mw - x0;
        let name = crate::links::page_name(doc, page.id);
        let head_y = if opts.paper == Paper::PlanSize {
            15.0
        } else {
            MARGIN + 14.0
        };
        let proj = fit_text(
            Font::HelveticaBold,
            10.0,
            &doc.project.name,
            (x1 - x0) / 2.0,
        );
        pg.text(x0, head_y, Font::HelveticaBold, 10.0, BLACK, &proj)?;
        let name = fit_text(Font::Helvetica, 10.0, &name, (x1 - x0) / 2.0 - 8.0);
        let nw = text_width(Font::Helvetica, 10.0, &name);
        pg.text(x1 - nw, head_y, Font::Helvetica, 10.0, BLACK, &name)?;
        let foot_y = if opts.paper == Paper::PlanSize {
            mh - 6.0
        } else {
            mh - MARGIN - 4.0
        };
        pg.text(
            x0,
            foot_y,
            Font::Helvetica,
            8.0,
            BLACK,
            &format!("Printed {}", opts.date),
        )?;
        let scale = page
            .scale
            .as_ref()
            .map_or("Not scaled".to_string(), |s| format!("Scale {}", s.label));
        let sw = text_width(Font::Helvetica, 8.0, &scale);
        pg.text(
            mw / 2.0 - sw / 2.0,
            foot_y,
            Font::Helvetica,
            8.0,
            BLACK,
            &scale,
        )?;
        let num = format!("Sheet {nth} of {of}");
        let w = text_width(Font::Helvetica, 8.0, &num);
        pg.text(x1 - w, foot_y, Font::Helvetica, 8.0, BLACK, &num)?;
    }
    pg.finish();
    Ok(())
}

/// One line of the printed report.
enum Line<'a> {
    Group(&'a str),
    Row(&'a SummaryRow),
}

const R_PAGE: (f64, f64) = (612.0, 792.0);
const R_MARGIN: f64 = 36.0;
const R_ROW: f64 = 14.0;
const R_FIRST_TOP: f64 = R_MARGIN + 64.0;
const R_TOP: f64 = R_MARGIN + 18.0;
const R_BOTTOM: f64 = R_PAGE.1 - R_MARGIN - 18.0;

/// The Summary as a printed table on Letter pages: condition number, name and up to three
/// quantities with units, one row per condition, or grouped under zone headings when
/// `zones` is given (OST-12-009, OST-07-020).
pub fn report_pdf(
    project: &str,
    date: &str,
    rows: &[SummaryRow],
    zones: Option<&[ZoneSummaryRow]>,
) -> Result<PdfDoc, PrintError> {
    let mut lines: Vec<Line> = Vec::new();
    match zones {
        Some(zr) => {
            let mut last: Option<&str> = None;
            for z in zr {
                if last != Some(z.zone.as_str()) {
                    lines.push(Line::Group(&z.zone));
                    last = Some(&z.zone);
                }
                lines.push(Line::Row(&z.row));
            }
        }
        None => lines.extend(rows.iter().map(Line::Row)),
    }
    let first_cap = ((R_BOTTOM - R_FIRST_TOP - R_ROW) / R_ROW).floor() as usize;
    let cap = ((R_BOTTOM - R_TOP - R_ROW) / R_ROW).floor() as usize;
    let mut chunks: Vec<&[Line]> = Vec::new();
    let mut rest: &[Line] = &lines;
    let mut n = first_cap;
    loop {
        let take = n.min(rest.len());
        chunks.push(&rest[..take]);
        rest = &rest[take..];
        n = cap;
        if rest.is_empty() {
            break;
        }
    }
    let mut pdf = PdfDoc::new();
    pdf.title = Some(format!("{project} Quantity Summary"));
    let total = chunks.len();
    let width = R_PAGE.0 - 2.0 * R_MARGIN;
    let (x_no, x_name, qty_w) = (R_MARGIN, R_MARGIN + 40.0, 88.0);
    let name_w = width - 40.0 - 3.0 * qty_w - 6.0;
    let qty_right = |i: usize| R_MARGIN + width - qty_w * (2 - i) as f64;
    for (pi, chunk) in chunks.iter().enumerate() {
        let mut pg = pdf.page(R_PAGE.0, R_PAGE.1)?;
        let mut y = if pi == 0 {
            pg.text(
                R_MARGIN,
                R_MARGIN + 14.0,
                Font::HelveticaBold,
                14.0,
                BLACK,
                "Quantity Summary",
            )?;
            pg.text(
                R_MARGIN,
                R_MARGIN + 32.0,
                Font::Helvetica,
                9.0,
                BLACK,
                &format!("Project: {project}"),
            )?;
            let by = if zones.is_some() {
                "Grouped by zone"
            } else {
                "By condition"
            };
            pg.text(
                R_MARGIN,
                R_MARGIN + 44.0,
                Font::Helvetica,
                9.0,
                BLACK,
                &format!("Printed: {date}    {by}"),
            )?;
            R_FIRST_TOP
        } else {
            R_TOP
        };
        // Column heads and a rule under them.
        pg.text(x_no, y + 10.0, Font::HelveticaBold, 9.0, BLACK, "No.")?;
        pg.text(
            x_name,
            y + 10.0,
            Font::HelveticaBold,
            9.0,
            BLACK,
            "Condition",
        )?;
        for i in 0..3 {
            let h = format!("Qty {}", i + 1);
            let w = text_width(Font::HelveticaBold, 9.0, &h);
            pg.text(
                qty_right(i) - w,
                y + 10.0,
                Font::HelveticaBold,
                9.0,
                BLACK,
                &h,
            )?;
        }
        pg.path(
            &PathData::polyline(vec![(R_MARGIN, y + 13.0), (R_MARGIN + width, y + 13.0)]),
            Some(Stroke::solid(BLACK, 0.75)),
            None,
        )?;
        y += R_ROW;
        if pi == 0 && lines.is_empty() {
            pg.text(
                x_name,
                y + 10.0,
                Font::Helvetica,
                9.0,
                BLACK,
                "No conditions",
            )?;
        }
        for line in chunk.iter() {
            match line {
                Line::Group(g) => {
                    let g = fit_text(Font::HelveticaBold, 9.0, g, width);
                    pg.text(x_no, y + 10.0, Font::HelveticaBold, 9.0, BLACK, &g)?;
                }
                Line::Row(r) => {
                    pg.text(
                        x_no,
                        y + 10.0,
                        Font::Helvetica,
                        9.0,
                        BLACK,
                        &r.number.to_string(),
                    )?;
                    let fill = Fill {
                        color: r.color,
                        alpha: 1.0,
                        even_odd: false,
                    };
                    let sw = PathData::polygon(vec![
                        (x_name, y + 3.0),
                        (x_name + 8.0, y + 3.0),
                        (x_name + 8.0, y + 11.0),
                        (x_name, y + 11.0),
                    ]);
                    pg.path(&sw, Some(Stroke::solid(BLACK, 0.4)), Some(fill))?;
                    let name = fit_text(Font::Helvetica, 9.0, &r.name, name_w - 12.0);
                    pg.text(x_name + 12.0, y + 10.0, Font::Helvetica, 9.0, BLACK, &name)?;
                    for (i, q) in r.qty.iter().enumerate() {
                        let t = crate::conditions_ui::qty_text(*q);
                        let w = text_width(Font::Helvetica, 9.0, &t);
                        pg.text(qty_right(i) - w, y + 10.0, Font::Helvetica, 9.0, BLACK, &t)?;
                    }
                }
            }
            y += R_ROW;
        }
        let foot = format!("Page {} of {total}", pi + 1);
        let w = text_width(Font::Helvetica, 8.0, &foot);
        pg.text(
            R_PAGE.0 - R_MARGIN - w,
            R_PAGE.1 - R_MARGIN,
            Font::Helvetica,
            8.0,
            BLACK,
            &foot,
        )?;
        pg.text(
            R_MARGIN,
            R_PAGE.1 - R_MARGIN,
            Font::Helvetica,
            8.0,
            BLACK,
            project,
        )?;
        pg.finish();
    }
    Ok(pdf)
}

/// Suggested file name for a print job.
pub fn file_name(project: &str, report: bool) -> String {
    let base = crate::excel::file_name(project);
    let stem = base.strip_suffix(" Summary.xlsx").unwrap_or("");
    let what = if report { "Summary" } else { "Plans" };
    if stem.is_empty() {
        format!("{what}.pdf")
    } else {
        format!("{stem} {what}.pdf")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::tests::{filled, pt};
    use rea_core::annotations::Annotation;

    fn text(pdf: &PdfDoc) -> String {
        String::from_utf8_lossy(&pdf.to_bytes().unwrap()).into_owned()
    }

    #[test]
    fn ranges_parse_one_based() {
        assert_eq!(parse_range("1-3, 5", 6).unwrap(), vec![0, 1, 2, 4]);
        assert_eq!(parse_range(" 2 ;2; 1", 3).unwrap(), vec![1, 0]);
        assert_eq!(
            chosen_pages(PageChoice::All, "", 0, 3).unwrap(),
            vec![0, 1, 2]
        );
        assert_eq!(
            chosen_pages(PageChoice::Current, "", 7, 3).unwrap(),
            vec![2]
        );
    }

    #[test]
    fn bad_input_is_an_error() {
        for bad in ["", "0", "4", "3-1", "a", "1-", "1-x", ",,"] {
            assert!(
                matches!(parse_range(bad, 3), Err(PrintError::Range(_))),
                "{bad:?}"
            );
        }
        assert!(matches!(
            chosen_pages(PageChoice::All, "", 0, 0),
            Err(PrintError::NoPages)
        ));
        let d = filled();
        let mut pdf = PdfDoc::new();
        let opts = PrintOptions::default();
        assert!(matches!(
            draw_page(&mut pdf, &d, 9, (100.0, 100.0), None, &opts, 1, 1),
            Err(PrintError::NoPage(10))
        ));
        assert!(matches!(
            draw_page(&mut pdf, &d, 0, (0.0, 100.0), None, &opts, 1, 1),
            Err(PrintError::PageSize(1))
        ));
        let bad_raster = PlanRaster {
            width: 3,
            height: 3,
            rgb: vec![0; 5],
        };
        assert!(matches!(
            draw_page(
                &mut pdf,
                &d,
                0,
                (100.0, 100.0),
                Some(&bad_raster),
                &opts,
                1,
                1
            ),
            Err(PrintError::Pdf(_))
        ));
        assert_eq!(pdf.page_count(), 0);
    }

    #[test]
    fn layout_fits_paper_and_follows_orientation() {
        // A 36 x 24 in sheet turned a quarter prints portrait on tabloid.
        let l = layout((1728.0, 2592.0), Paper::Tabloid, true);
        assert_eq!(l.media, (792.0, 1224.0));
        let (w, h) = (1728.0 * l.scale, 2592.0 * l.scale);
        assert!(l.origin.0 >= MARGIN - 1e-9 && l.origin.0 + w <= 792.0 - MARGIN + 1e-9);
        assert!(l.origin.1 >= MARGIN + HEADER - 1e-9);
        assert!(l.origin.1 + h <= 1224.0 - MARGIN - FOOTER + 1e-9);
        // Plan size keeps one point to one point, plus the bands.
        let p = layout((2592.0, 1728.0), Paper::PlanSize, true);
        assert_eq!(p.scale, 1.0);
        assert_eq!(p.media, (2592.0, 1728.0 + HEADER + FOOTER));
        let q = layout((2592.0, 1728.0), Paper::PlanSize, false);
        assert_eq!(q.origin, (0.0, 0.0));
        // Too big for a PDF page: scaled down to fit.
        let big = layout((20_000.0, 1000.0), Paper::PlanSize, false);
        assert!(big.media.0 <= MAX_MEDIA + 1e-9);
        // 150 dpi on plan size is 150/72 pixels a point; capped for huge sheets.
        assert!((render_scale(&p, 150.0) - 150.0 / 72.0).abs() < 1e-6);
        let s = render_scale(&layout((14_000.0, 14_000.0), Paper::PlanSize, false), 600.0);
        assert!(f64::from(s) * 14_000.0 <= MAX_SIDE_PX + 1.0);
    }

    #[test]
    fn page_print_draws_plan_takeoff_markup_and_legend() {
        let mut d = filled();
        let page = d.pages[0].id;
        d.add_annotation(Annotation {
            id: 0,
            page_id: page,
            kind: AnnotKind::Text("Verify (field)".into()),
            a: pt(100.0, 100.0),
            b: pt(100.0, 100.0),
            color: [200, 0, 0],
        });
        for kind in [
            AnnotKind::Arrow,
            AnnotKind::Cloud,
            AnnotKind::Dimension,
            AnnotKind::Rectangle,
        ] {
            d.add_annotation(Annotation {
                id: 0,
                page_id: page,
                kind,
                a: pt(10.0, 200.0),
                b: pt(82.0, 260.0),
                color: [0, 0, 200],
            });
        }
        d.set_legend_visible(true);
        let raster = PlanRaster {
            width: 6,
            height: 4,
            rgb: vec![200; 6 * 4 * 3],
        };
        let opts = PrintOptions {
            date: "2026-12-17".into(),
            ..PrintOptions::default()
        };
        let mut pdf = PdfDoc::new();
        draw_page(
            &mut pdf,
            &d,
            0,
            (2592.0, 1728.0),
            Some(&raster),
            &opts,
            1,
            2,
        )
        .unwrap();
        draw_page(&mut pdf, &d, 1, (2592.0, 1728.0), None, &opts, 2, 2).unwrap();
        assert_eq!(pdf.page_count(), 2);
        let t = text(&pdf);
        assert_eq!(t.matches("/Im0 Do").count(), 1);
        // Area fill at 35 percent; count markers and text.
        assert!(t.contains("/ca 0.349"));
        assert!(t.contains("(Verify \\(field\\)) Tj"));
        assert!(t.contains("(Sheet 2 of 2) Tj"));
        assert!(t.contains("(Printed 2026-12-17) Tj"));
        assert!(t.contains("Scale 1/4\" = 1'-0\""));
        assert!(t.contains("(Not scaled) Tj"));
        assert!(t.contains("(Sample) Tj"));
        // The dimension label at the page scale.
        let dim = dimension_label(
            pt(10.0, 200.0),
            pt(82.0, 260.0),
            d.pages[0].scale.as_ref(),
            d.project.measure,
        );
        assert!(t.contains(&format!("({dim}) Tj")), "{dim}");
        let legend = legend_rows(&d.conditions, &d.takeoffs, page);
        assert_eq!(legend.len(), 3);
        for r in &legend {
            assert!(t.contains(&format!("({} {}) Tj", r.number, r.name)));
        }
        // Without annotations and legend fewer drawing calls.
        let plain = PrintOptions {
            annotations: false,
            legend: false,
            header_footer: false,
            ..opts
        };
        let mut pdf2 = PdfDoc::new();
        draw_page(&mut pdf2, &d, 0, (2592.0, 1728.0), None, &plain, 1, 1).unwrap();
        let t2 = text(&pdf2);
        assert!(!t2.contains("Verify"));
        assert!(!t2.contains("Sheet 1"));
        assert!(t2.contains("/MediaBox [0 0 2592 1728]"));
    }

    #[test]
    fn rotated_page_prints_turned() {
        let mut d = filled();
        d.rotate_page(0, true);
        let opts = PrintOptions {
            header_footer: false,
            legend: false,
            annotations: false,
            ..PrintOptions::default()
        };
        let mut pdf = PdfDoc::new();
        draw_page(&mut pdf, &d, 0, (2592.0, 1728.0), None, &opts, 1, 1).unwrap();
        let t = text(&pdf);
        // Turned a quarter: the media is portrait.
        assert!(t.contains("/MediaBox [0 0 1728 2592]"));
        // The linear takeoff starts at page (0, 0), which a clockwise turn puts at the
        // view's top-right corner: x 1728, y 0, so PDF y 2592.
        assert!(t.contains("1728 2592 m"), "{t}");
    }

    #[test]
    fn markers_follow_count_shapes() {
        assert_eq!(
            marker(Some(CountShape::Triangle), (0.0, 0.0), 10.0).len(),
            3
        );
        assert_eq!(marker(Some(CountShape::Octagon), (0.0, 0.0), 10.0).len(), 8);
        assert_eq!(marker(None, (0.0, 0.0), 10.0).len(), 24);
        let sq = marker(Some(CountShape::Square), (5.0, 5.0), 10.0);
        assert_eq!(sq.len(), 4);
        for (x, y) in sq {
            assert!((x - 5.0).abs() <= 5.0 + 1e-9 && (y - 5.0).abs() <= 5.0 + 1e-9);
        }
    }

    #[test]
    fn report_paginates_and_groups() {
        let row = |n: i64| SummaryRow {
            id: n,
            number: n,
            name: format!("Wall type {n}"),
            color: [10, 20, 30],
            qty: [Some((12.5, "LF")), None, Some((3.0, "EA"))],
        };
        let rows: Vec<SummaryRow> = (1..=80).map(row).collect();
        let pdf = report_pdf("Job (A)", "2026-12-17", &rows, None).unwrap();
        assert_eq!(pdf.page_count(), 2);
        let t = text(&pdf);
        assert!(t.contains("(Page 2 of 2) Tj"));
        assert!(t.contains("(Wall type 80) Tj"));
        assert!(t.contains("(12.50 LF) Tj"));
        assert!(t.contains("(3.00 EA) Tj"));
        assert!(t.contains("(Project: Job \\(A\\)) Tj"));
        assert_eq!(t.matches("(Qty 1) Tj").count(), 2);

        let zones = vec![
            ZoneSummaryRow {
                zone: "Level 1".into(),
                row: row(1),
            },
            ZoneSummaryRow {
                zone: "Level 1".into(),
                row: row(2),
            },
            ZoneSummaryRow {
                zone: "Unassigned".into(),
                row: row(1),
            },
        ];
        let pdf = report_pdf("Job", "d", &rows, Some(&zones)).unwrap();
        assert_eq!(pdf.page_count(), 1);
        let t = text(&pdf);
        assert_eq!(t.matches("(Level 1) Tj").count(), 1);
        assert!(t.contains("(Unassigned) Tj"));
        assert!(t.contains("Grouped by zone"));

        let empty = report_pdf("Job", "d", &[], None).unwrap();
        assert_eq!(empty.page_count(), 1);
        assert!(text(&empty).contains("(No conditions) Tj"));
    }

    #[test]
    fn print_file_names() {
        assert_eq!(file_name("Tower: A", false), "Tower_ A Plans.pdf");
        assert_eq!(file_name("", true), "Summary.pdf");
    }
}
