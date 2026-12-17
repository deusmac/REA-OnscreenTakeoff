//! A small PDF 1.4 writer for printing (plans with takeoff drawn on them, and quantity
//! reports). Written by hand from the public PDF 1.4 reference: pages of any media size,
//! Flate-compressed RGB image XObjects, vector paths (move, line, close; stroke and fill
//! in RGB with alpha through ExtGState) and text in the standard Helvetica fonts.
//!
//! Callers work in points with the origin at the top-left corner of the page and y
//! pointing down, the same as the plan viewer; the writer flips to PDF's bottom-left
//! origin.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::Path;

#[derive(Debug, thiserror::Error)]
pub enum PdfError {
    #[error("page size {0} x {1} points is not a usable media size")]
    PageSize(f64, f64),
    #[error("image of {width} x {height} pixels needs {want} RGB bytes but has {got}")]
    ImageSize {
        width: u32,
        height: u32,
        want: usize,
        got: usize,
    },
    #[error("a drawing coordinate is not a finite number")]
    NotFinite,
    #[error("the document has no pages")]
    NoPages,
    #[error("could not compress an image: {0}")]
    Compress(std::io::Error),
    #[error("could not write the PDF file: {0}")]
    Io(#[from] std::io::Error),
}

/// An RGB color, 0 to 255 per channel.
pub type Rgb = [u8; 3];

/// The two standard fonts used for labels and reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Font {
    Helvetica,
    HelveticaBold,
}

impl Font {
    fn resource(self) -> &'static str {
        match self {
            Font::Helvetica => "F1",
            Font::HelveticaBold => "F2",
        }
    }
}

/// Stroke settings for a path.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stroke {
    pub color: Rgb,
    /// 0 transparent to 1 opaque.
    pub alpha: f32,
    /// Line width in points.
    pub width: f64,
    /// Dash on and off lengths in points; `None` for a solid line.
    pub dash: Option<(f64, f64)>,
}

impl Stroke {
    pub fn solid(color: Rgb, width: f64) -> Self {
        Self {
            color,
            alpha: 1.0,
            width,
            dash: None,
        }
    }
}

/// Fill settings for a path.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fill {
    pub color: Rgb,
    pub alpha: f32,
    /// Even-odd rule, so inner rings cut holes (area backouts).
    pub even_odd: bool,
}

/// One path: subpaths of straight segments, each optionally closed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PathData {
    pub subpaths: Vec<(Vec<(f64, f64)>, bool)>,
}

impl PathData {
    pub fn polyline(points: Vec<(f64, f64)>) -> Self {
        Self {
            subpaths: vec![(points, false)],
        }
    }

    pub fn polygon(points: Vec<(f64, f64)>) -> Self {
        Self {
            subpaths: vec![(points, true)],
        }
    }

    pub fn push(&mut self, points: Vec<(f64, f64)>, closed: bool) {
        self.subpaths.push((points, closed));
    }
}

/// A compressed image ready to place on pages.
struct ImageObj {
    width: u32,
    height: u32,
    data: Vec<u8>,
}

/// One page being drawn. Get it from `PdfDoc::page`.
pub struct PdfPage<'a> {
    width: f64,
    height: f64,
    content: String,
    images: Vec<usize>,
    gstates: BTreeMap<(u8, u8), String>,
    doc: &'a mut PdfDoc,
}

struct PageObj {
    width: f64,
    height: f64,
    content: String,
    images: Vec<usize>,
    gstates: BTreeMap<(u8, u8), String>,
}

/// A PDF document under construction.
#[derive(Default)]
pub struct PdfDoc {
    pages: Vec<PageObj>,
    images: Vec<ImageObj>,
    pub title: Option<String>,
}

fn finite(vals: &[f64]) -> Result<(), PdfError> {
    if vals.iter().all(|v| v.is_finite()) {
        Ok(())
    } else {
        Err(PdfError::NotFinite)
    }
}

/// A number written compactly: up to three decimals, no trailing zeros.
fn num(v: f64) -> String {
    let s = format!("{v:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" || s.is_empty() {
        "0".into()
    } else {
        s.to_string()
    }
}

fn unit(c: u8) -> String {
    num(f64::from(c) / 255.0)
}

fn alpha_byte(a: f32) -> u8 {
    (a.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// Bytes of `s` in WinAnsiEncoding: ASCII and Latin-1 pass through, anything else is `?`.
fn win_ansi(s: &str) -> Vec<u8> {
    s.chars()
        .map(|c| match c as u32 {
            0x20..=0x7e | 0xa0..=0xff => c as u32 as u8,
            _ => b'?',
        })
        .collect()
}

/// A PDF literal string body with `(`, `)` and `\` escaped and high bytes as octal.
fn literal(bytes: &[u8]) -> String {
    let mut out = String::new();
    for &b in bytes {
        match b {
            b'(' | b')' | b'\\' => {
                out.push('\\');
                out.push(b as char);
            }
            0x20..=0x7e => out.push(b as char),
            _ => {
                let _ = write!(out, "\\{b:03o}");
            }
        }
    }
    out
}

// Advance widths in 1/1000 em for codes 32 to 126, from the public metrics of the standard
// Helvetica fonts.
const HELVETICA: [u16; 95] = [
    278, 278, 355, 556, 556, 889, 667, 191, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556, 556,
    556, 556, 556, 556, 556, 556, 556, 278, 278, 584, 584, 584, 556, 1015, 667, 667, 722, 722, 667,
    611, 778, 722, 278, 500, 667, 556, 833, 722, 778, 667, 778, 722, 667, 611, 722, 667, 944, 667,
    667, 611, 278, 278, 278, 469, 556, 333, 556, 556, 500, 556, 556, 278, 556, 556, 222, 222, 500,
    222, 833, 556, 556, 556, 556, 333, 500, 278, 556, 500, 722, 500, 500, 500, 334, 260, 334, 584,
];
const HELVETICA_BOLD: [u16; 95] = [
    278, 333, 474, 556, 556, 889, 722, 238, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556, 556,
    556, 556, 556, 556, 556, 556, 556, 333, 333, 584, 584, 584, 611, 975, 722, 722, 722, 722, 667,
    611, 778, 722, 278, 556, 722, 611, 833, 722, 778, 667, 778, 722, 667, 611, 722, 667, 944, 667,
    667, 611, 333, 278, 333, 584, 556, 333, 556, 611, 556, 611, 556, 333, 611, 611, 278, 278, 556,
    278, 889, 611, 611, 611, 611, 389, 556, 333, 611, 556, 778, 556, 556, 500, 389, 280, 389, 584,
];

/// Width of `text` in points at `size` in `font`.
pub fn text_width(font: Font, size: f64, text: &str) -> f64 {
    let table = match font {
        Font::Helvetica => &HELVETICA,
        Font::HelveticaBold => &HELVETICA_BOLD,
    };
    let units: u32 = win_ansi(text)
        .iter()
        .map(|&b| match b {
            32..=126 => u32::from(table[usize::from(b - 32)]),
            _ => 556,
        })
        .sum();
    f64::from(units) * size / 1000.0
}

/// Cuts `text` with a trailing "..." so it fits `max` points; returns it whole if it fits.
pub fn fit_text(font: Font, size: f64, text: &str, max: f64) -> String {
    if text_width(font, size, text) <= max {
        return text.to_string();
    }
    let mut chars: Vec<char> = text.chars().collect();
    while !chars.is_empty() {
        chars.pop();
        let t: String = chars.iter().collect::<String>() + "...";
        if text_width(font, size, &t) <= max {
            return t;
        }
    }
    String::new()
}

/// RGBA pixels laid over white paper, as RGB.
pub fn rgba_on_white(rgba: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rgba.len() / 4 * 3);
    for px in rgba.chunks_exact(4) {
        let a = u16::from(px[3]);
        for &c in &px[..3] {
            out.push(((u16::from(c) * a + 255 * (255 - a)) / 255) as u8);
        }
    }
    out
}

impl PdfDoc {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn page_count(&self) -> usize {
        self.pages.len()
    }

    /// Adds an RGB image (row-major, top row first, 3 bytes a pixel) and returns its handle
    /// for `PdfPage::image`. The pixels are compressed now, so the caller can drop them.
    pub fn add_image(&mut self, width: u32, height: u32, rgb: &[u8]) -> Result<usize, PdfError> {
        let want = width as usize * height as usize * 3;
        if width == 0 || height == 0 || rgb.len() != want {
            return Err(PdfError::ImageSize {
                width,
                height,
                want,
                got: rgb.len(),
            });
        }
        let mut enc = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        enc.write_all(rgb).map_err(PdfError::Compress)?;
        let data = enc.finish().map_err(PdfError::Compress)?;
        self.images.push(ImageObj {
            width,
            height,
            data,
        });
        Ok(self.images.len() - 1)
    }

    /// Starts a page of `width` by `height` points. It is added when `PdfPage::finish` runs.
    pub fn page(&mut self, width: f64, height: f64) -> Result<PdfPage<'_>, PdfError> {
        // PDF 1.4 viewers accept 3 to 14400 units per side.
        if !(3.0..=14_400.0).contains(&width) || !(3.0..=14_400.0).contains(&height) {
            return Err(PdfError::PageSize(width, height));
        }
        Ok(PdfPage {
            width,
            height,
            content: String::new(),
            images: Vec::new(),
            gstates: BTreeMap::new(),
            doc: self,
        })
    }

    /// The whole file as bytes.
    pub fn to_bytes(&self) -> Result<Vec<u8>, PdfError> {
        if self.pages.is_empty() {
            return Err(PdfError::NoPages);
        }
        // Object numbers: 1 catalog, 2 page tree, 3 and 4 fonts, 5 info, then images, then
        // a page object and its content stream per page.
        let first_image = 6;
        let first_page = first_image + self.images.len();
        let page_obj = |i: usize| first_page + i * 2;
        let mut out: Vec<u8> = Vec::new();
        out.extend_from_slice(b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n");
        let mut offsets: Vec<usize> = Vec::new();
        let mut obj = |out: &mut Vec<u8>, n: usize, body: &[u8]| {
            debug_assert_eq!(offsets.len() + 1, n);
            offsets.push(out.len());
            out.extend_from_slice(format!("{n} 0 obj\n").as_bytes());
            out.extend_from_slice(body);
            out.extend_from_slice(b"\nendobj\n");
        };
        obj(&mut out, 1, b"<< /Type /Catalog /Pages 2 0 R >>");
        let kids: Vec<String> = (0..self.pages.len())
            .map(|i| format!("{} 0 R", page_obj(i)))
            .collect();
        obj(
            &mut out,
            2,
            format!(
                "<< /Type /Pages /Kids [{}] /Count {} >>",
                kids.join(" "),
                self.pages.len()
            )
            .as_bytes(),
        );
        for (n, base) in [(3, "Helvetica"), (4, "Helvetica-Bold")] {
            obj(
                &mut out,
                n,
                format!(
                    "<< /Type /Font /Subtype /Type1 /BaseFont /{base} /Encoding /WinAnsiEncoding >>"
                )
                .as_bytes(),
            );
        }
        let title = self.title.as_deref().unwrap_or("");
        obj(
            &mut out,
            5,
            format!(
                "<< /Title ({}) /Producer (REA) >>",
                literal(&win_ansi(title))
            )
            .as_bytes(),
        );
        for (i, im) in self.images.iter().enumerate() {
            let mut body = format!(
                "<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace /DeviceRGB \
                 /BitsPerComponent 8 /Filter /FlateDecode /Length {} >>\nstream\n",
                im.width,
                im.height,
                im.data.len()
            )
            .into_bytes();
            body.extend_from_slice(&im.data);
            body.extend_from_slice(b"\nendstream");
            obj(&mut out, first_image + i, &body);
        }
        for (i, p) in self.pages.iter().enumerate() {
            let mut res = String::from("<< /Font << /F1 3 0 R /F2 4 0 R >>");
            if !p.images.is_empty() {
                res.push_str(" /XObject <<");
                for &im in &p.images {
                    let _ = write!(res, " /Im{im} {} 0 R", first_image + im);
                }
                res.push_str(" >>");
            }
            if !p.gstates.is_empty() {
                res.push_str(" /ExtGState <<");
                for ((s, f), name) in &p.gstates {
                    let _ = write!(
                        res,
                        " /{name} << /Type /ExtGState /CA {} /ca {} >>",
                        unit(*s),
                        unit(*f)
                    );
                }
                res.push_str(" >>");
            }
            res.push_str(" >>");
            obj(
                &mut out,
                page_obj(i),
                format!(
                    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {} {}] /Resources {res} \
                     /Contents {} 0 R >>",
                    num(p.width),
                    num(p.height),
                    page_obj(i) + 1
                )
                .as_bytes(),
            );
            let mut body = format!("<< /Length {} >>\nstream\n", p.content.len()).into_bytes();
            body.extend_from_slice(p.content.as_bytes());
            body.extend_from_slice(b"\nendstream");
            obj(&mut out, page_obj(i) + 1, &body);
        }
        let xref = out.len();
        let mut tail = format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len() + 1);
        for o in &offsets {
            let _ = writeln!(tail, "{o:010} 00000 n ");
        }
        let _ = write!(
            tail,
            "trailer\n<< /Size {} /Root 1 0 R /Info 5 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            offsets.len() + 1
        );
        out.extend_from_slice(tail.as_bytes());
        Ok(out)
    }

    /// Writes the file through a temp file in the same folder, so a failed print never
    /// leaves a broken PDF in place.
    pub fn save(&self, path: &Path) -> Result<(), PdfError> {
        let bytes = self.to_bytes()?;
        let tmp = path.with_extension("pdf.part");
        std::fs::write(&tmp, &bytes)?;
        if let Err(e) = std::fs::rename(&tmp, path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(e.into());
        }
        Ok(())
    }
}

impl PdfPage<'_> {
    pub fn size(&self) -> (f64, f64) {
        (self.width, self.height)
    }

    fn y(&self, y: f64) -> f64 {
        self.height - y
    }

    fn gstate(&mut self, stroke: f32, fill: f32) -> String {
        let key = (alpha_byte(stroke), alpha_byte(fill));
        let n = self.gstates.len();
        self.gstates
            .entry(key)
            .or_insert_with(|| format!("GS{n}"))
            .clone()
    }

    /// Places image `handle` in the rectangle with top-left `(x, y)` and size `w` by `h`.
    pub fn image(&mut self, handle: usize, x: f64, y: f64, w: f64, h: f64) -> Result<(), PdfError> {
        finite(&[x, y, w, h])?;
        if handle >= self.doc.images.len() {
            return Err(PdfError::ImageSize {
                width: 0,
                height: 0,
                want: 0,
                got: 0,
            });
        }
        if !self.images.contains(&handle) {
            self.images.push(handle);
        }
        let _ = writeln!(
            self.content,
            "q {} 0 0 {} {} {} cm /Im{handle} Do Q",
            num(w),
            num(h),
            num(x),
            num(self.y(y + h))
        );
        Ok(())
    }

    /// Strokes and or fills `path`. Nothing happens when both are `None` or the path is
    /// empty.
    pub fn path(
        &mut self,
        path: &PathData,
        stroke: Option<Stroke>,
        fill: Option<Fill>,
    ) -> Result<(), PdfError> {
        let pts: Vec<f64> = path
            .subpaths
            .iter()
            .flat_map(|(p, _)| p.iter().flat_map(|&(x, y)| [x, y]))
            .collect();
        finite(&pts)?;
        if let Some(s) = &stroke {
            finite(&[s.width])?;
        }
        if (stroke.is_none() && fill.is_none()) || path.subpaths.iter().all(|(p, _)| p.is_empty()) {
            return Ok(());
        }
        let sa = stroke.map_or(1.0, |s| s.alpha);
        let fa = fill.map_or(1.0, |f| f.alpha);
        let gs = self.gstate(sa, fa);
        let mut c = format!("q /{gs} gs ");
        if let Some(s) = stroke {
            let _ = write!(
                c,
                "{} {} {} RG {} w 1 J 1 j ",
                unit(s.color[0]),
                unit(s.color[1]),
                unit(s.color[2]),
                num(s.width.max(0.0))
            );
            if let Some((on, off)) = s.dash {
                let _ = write!(c, "[{} {}] 0 d ", num(on), num(off));
            }
        }
        if let Some(f) = fill {
            let _ = write!(
                c,
                "{} {} {} rg ",
                unit(f.color[0]),
                unit(f.color[1]),
                unit(f.color[2])
            );
        }
        for (points, closed) in &path.subpaths {
            for (i, &(x, y)) in points.iter().enumerate() {
                let op = if i == 0 { "m" } else { "l" };
                let _ = write!(c, "{} {} {op} ", num(x), num(self.y(y)));
            }
            if *closed && !points.is_empty() {
                c.push_str("h ");
            }
        }
        let op = match (stroke.is_some(), fill) {
            (true, Some(f)) if f.even_odd => "B*",
            (true, Some(_)) => "B",
            (false, Some(f)) if f.even_odd => "f*",
            (false, Some(_)) => "f",
            _ => "S",
        };
        let _ = writeln!(c, "{op} Q");
        self.content.push_str(&c);
        Ok(())
    }

    /// Writes `text` with its baseline starting at `(x, y)`.
    pub fn text(
        &mut self,
        x: f64,
        y: f64,
        font: Font,
        size: f64,
        color: Rgb,
        text: &str,
    ) -> Result<(), PdfError> {
        finite(&[x, y, size])?;
        if text.is_empty() {
            return Ok(());
        }
        let _ = writeln!(
            self.content,
            "BT /{} {} Tf {} {} {} rg {} {} Td ({}) Tj ET",
            font.resource(),
            num(size),
            unit(color[0]),
            unit(color[1]),
            unit(color[2]),
            num(x),
            num(self.y(y)),
            literal(&win_ansi(text))
        );
        Ok(())
    }

    /// Adds the page to the document.
    pub fn finish(self) {
        self.doc.pages.push(PageObj {
            width: self.width,
            height: self.height,
            content: self.content,
            images: self.images,
            gstates: self.gstates,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read as _;

    /// Byte offset of `needle` in `hay` at or after `from`.
    fn find(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
        hay[from..]
            .windows(needle.len())
            .position(|w| w == needle)
            .map(|p| p + from)
    }

    /// The xref table's entries, parsed back from the trailer's startxref.
    fn xref(bytes: &[u8]) -> Vec<usize> {
        let sx = find(bytes, b"startxref\n", 0).unwrap() + 10;
        let end = find(bytes, b"\n", sx).unwrap();
        let at: usize = std::str::from_utf8(&bytes[sx..end])
            .unwrap()
            .parse()
            .unwrap();
        assert!(bytes[at..].starts_with(b"xref\n"));
        let text = std::str::from_utf8(&bytes[at..]).unwrap();
        let mut lines = text.lines().skip(1);
        let count: usize = lines
            .next()
            .unwrap()
            .split(' ')
            .nth(1)
            .unwrap()
            .parse()
            .unwrap();
        let entries: Vec<&str> = lines.take(count).collect();
        assert_eq!(entries[0], "0000000000 65535 f ");
        entries[1..]
            .iter()
            .map(|e| {
                assert_eq!(e.len(), 19, "entry {e:?} is not 20 bytes with its newline");
                e[..10].parse().unwrap()
            })
            .collect()
    }

    fn sample() -> PdfDoc {
        let mut d = PdfDoc::new();
        d.title = Some("Test (1)".into());
        let rgb: Vec<u8> = (0..4 * 3 * 3).map(|i| i as u8).collect();
        let im = d.add_image(4, 3, &rgb).unwrap();
        let mut p = d.page(612.0, 792.0).unwrap();
        p.image(im, 36.0, 36.0, 400.0, 300.0).unwrap();
        p.path(
            &PathData::polygon(vec![(10.0, 10.0), (100.0, 10.0), (100.0, 100.0)]),
            Some(Stroke::solid([255, 0, 0], 2.0)),
            Some(Fill {
                color: [0, 0, 255],
                alpha: 0.35,
                even_odd: true,
            }),
        )
        .unwrap();
        p.text(
            50.0,
            700.0,
            Font::Helvetica,
            10.0,
            [0, 0, 0],
            "Wall (A) \\ 1",
        )
        .unwrap();
        p.finish();
        let mut p = d.page(1224.0, 792.0).unwrap();
        p.path(
            &PathData::polyline(vec![(0.0, 0.0), (5.0, 5.0)]),
            Some(Stroke {
                dash: Some((4.0, 2.0)),
                alpha: 0.5,
                ..Stroke::solid([0, 0, 0], 1.0)
            }),
            None,
        )
        .unwrap();
        p.finish();
        d
    }

    #[test]
    fn xref_offsets_point_at_their_objects() {
        let bytes = sample().to_bytes().unwrap();
        assert!(bytes.starts_with(b"%PDF-1.4\n"));
        assert!(bytes.ends_with(b"%%EOF\n"));
        let offsets = xref(&bytes);
        // catalog, pages, 2 fonts, info, 1 image, 2 pages with content each.
        assert_eq!(offsets.len(), 10);
        for (i, &o) in offsets.iter().enumerate() {
            let want = format!("{} 0 obj\n", i + 1);
            assert!(
                bytes[o..].starts_with(want.as_bytes()),
                "object {} offset {o}",
                i + 1
            );
        }
    }

    #[test]
    fn page_tree_counts_pages_and_media_sizes() {
        let bytes = sample().to_bytes().unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains("/Type /Pages /Kids [7 0 R 9 0 R] /Count 2"));
        assert_eq!(text.matches("/Type /Page ").count(), 2);
        assert!(text.contains("/MediaBox [0 0 612 792]"));
        assert!(text.contains("/MediaBox [0 0 1224 792]"));
        // Alpha through ExtGState, escaped text, y flipped to the bottom-left origin.
        assert!(text.contains("/CA 1 /ca 0.349"));
        assert!(text.contains("/CA 0.502 /ca 1"));
        assert!(text.contains("(Wall \\(A\\) \\\\ 1) Tj"));
        assert!(text.contains("10 782 m 100 782 l 100 692 l h B* Q"));
        assert!(text.contains("[4 2] 0 d"));
        assert!(text.contains("/Title (Test \\(1\\))"));
    }

    #[test]
    fn image_stream_decompresses_to_rgb_bytes() {
        let bytes = sample().to_bytes().unwrap();
        let at = find(&bytes, b"/Subtype /Image", 0).unwrap();
        let len_at = find(&bytes, b"/Length ", at).unwrap() + 8;
        let len_end = find(&bytes, b" >>", len_at).unwrap();
        let len: usize = std::str::from_utf8(&bytes[len_at..len_end])
            .unwrap()
            .parse()
            .unwrap();
        let start = find(&bytes, b"stream\n", at).unwrap() + 7;
        assert_eq!(&bytes[start + len..start + len + 10], b"\nendstream");
        let mut raw = Vec::new();
        flate2::read::ZlibDecoder::new(&bytes[start..start + len])
            .read_to_end(&mut raw)
            .unwrap();
        assert_eq!(raw.len(), 4 * 3 * 3);
        assert_eq!(raw[5], 5);
    }

    #[test]
    fn content_stream_lengths_match() {
        let bytes = sample().to_bytes().unwrap();
        let mut from = 0;
        let mut seen = 0;
        while let Some(at) = find(&bytes, b"<< /Length ", from) {
            let n_end = find(&bytes, b" >>", at).unwrap();
            let len: usize = std::str::from_utf8(&bytes[at + 11..n_end])
                .unwrap()
                .parse()
                .unwrap();
            let start = n_end + 3 + 8; // " >>" then "\nstream\n"
            assert_eq!(&bytes[n_end + 3..start], b"\nstream\n");
            assert_eq!(&bytes[start + len..start + len + 10], b"\nendstream");
            from = start;
            seen += 1;
        }
        assert_eq!(seen, 2);
    }

    #[test]
    fn text_metrics_and_fitting() {
        assert!((text_width(Font::Helvetica, 10.0, "AB") - 13.34).abs() < 1e-9);
        assert!(
            text_width(Font::HelveticaBold, 10.0, "i") > text_width(Font::Helvetica, 10.0, "i")
        );
        let long = "Interior partition type A with long name";
        let cut = fit_text(Font::Helvetica, 10.0, long, 60.0);
        assert!(cut.ends_with("..."));
        assert!(text_width(Font::Helvetica, 10.0, &cut) <= 60.0);
        assert_eq!(fit_text(Font::Helvetica, 10.0, "Hi", 60.0), "Hi");
        assert_eq!(
            rgba_on_white(&[0, 0, 0, 0, 10, 20, 30, 255]),
            [255, 255, 255, 10, 20, 30]
        );
    }

    #[test]
    fn save_writes_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.pdf");
        sample().save(&path).unwrap();
        assert!(std::fs::read(&path).unwrap().starts_with(b"%PDF-1.4"));
        assert!(!dir.path().join("out.pdf.part").exists());
    }

    #[test]
    fn bad_input_is_an_error() {
        let mut d = PdfDoc::new();
        assert!(matches!(d.to_bytes(), Err(PdfError::NoPages)));
        assert!(matches!(
            d.add_image(2, 2, &[0; 11]),
            Err(PdfError::ImageSize { .. })
        ));
        assert!(matches!(
            d.add_image(0, 2, &[]),
            Err(PdfError::ImageSize { .. })
        ));
        assert!(matches!(d.page(0.0, 100.0), Err(PdfError::PageSize(..))));
        assert!(matches!(
            d.page(f64::NAN, 100.0),
            Err(PdfError::PageSize(..))
        ));
        assert!(matches!(
            d.page(100.0, 20_000.0),
            Err(PdfError::PageSize(..))
        ));
        let mut p = d.page(100.0, 100.0).unwrap();
        assert!(matches!(
            p.path(
                &PathData::polyline(vec![(0.0, f64::INFINITY)]),
                Some(Stroke::solid([0, 0, 0], 1.0)),
                None
            ),
            Err(PdfError::NotFinite)
        ));
        assert!(matches!(
            p.text(f64::NAN, 0.0, Font::Helvetica, 10.0, [0, 0, 0], "x"),
            Err(PdfError::NotFinite)
        ));
        assert!(p.image(7, 0.0, 0.0, 1.0, 1.0).is_err());
        p.finish();
        assert!(d.to_bytes().is_ok());
        // Non-Latin text never breaks the file.
        let mut p = d.page(100.0, 100.0).unwrap();
        p.text(
            1.0,
            50.0,
            Font::Helvetica,
            10.0,
            [0, 0, 0],
            "Wand \u{3042} \u{4E2D}",
        )
        .unwrap();
        p.finish();
        let text = String::from_utf8_lossy(&d.to_bytes().unwrap()).into_owned();
        assert!(text.contains("(Wand ? ?) Tj"));
    }
}
