//! Plan viewer: the page image (a low-detail whole page plus a sharp render of the visible
//! area), zoom and pan, and the takeoffs drawn over it.

use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

use crate::plan::{Image, PlanSource as PlanFile};
use eframe::egui::{self, Color32, Pos2, Rect, Stroke, Vec2};
use rea_core::model::{Geometry, Id, Page, Point};
use rea_core::revisions::Similarity;

use crate::doc::Doc;
use crate::page_turn::PageTurn;

mod render_cache;
use render_cache::{Lru, RenderKey};

/// Whole-page renders kept for quick page flips.
const RECENT_PAGES: usize = 6;

/// Longest side, in pixels, of the low-detail whole-page image shown while zooming and panning.
const BASE_PX: f32 = 2048.0;
/// The sharp image of the visible area is rendered once input has been quiet this long.
const SETTLE: Duration = Duration::from_millis(150);
const ZOOM_MIN: f32 = 0.02;
const ZOOM_MAX: f32 = 40.0;
pub const SELECT_COLOR: Color32 = Color32::from_rgb(255, 200, 0);

pub struct Viewer {
    files: Vec<PlanFile>,
    /// Per project page: index into `files`, `None` when its plan file did not open.
    page_file: Vec<Option<usize>>,
    /// Per project page, in PDF points.
    sizes: Vec<Vec2>,
    /// Plan files that could not be opened.
    pub missing: Vec<String>,
    /// Index into the project's pages.
    pub page: usize,
    /// Clockwise quarter turns of the current page's view (OST-11-030); set from the doc
    /// each frame through `set_quarters`. Zoom, offset and the rendered images are in turned
    /// view points; takeoff stays in unrotated page points.
    quarters: u32,
    /// Deskew of the current page in degrees (OST-11-039); set from the doc each frame
    /// through `set_skew`. Image plans render turned back by it.
    skew: f64,
    /// Screen points per PDF point.
    pub zoom: f32,
    /// Where the page's top-left corner sits, relative to the viewer's top-left corner.
    pub offset: Vec2,
    pub fit_pending: bool,
    pub last_input: Instant,
    base: Option<Shown>,
    detail: Option<Shown>,
    /// Low-detail render of the overlay page, recolored (see `overlay_tint`), or the
    /// compare composite in base page points (see `compare_composite`).
    overlay: Option<Shown>,
    /// What `overlay` was made from, so it is rebuilt only when that changes.
    overlay_key: Option<OverlayKey>,
    pub last_render_ms: u128,
    /// Recent whole-page renders, so going back to a page shows it without rendering.
    recent: Lru<RenderKey, egui::TextureHandle>,
}

/// The base page and alignment for an overlay compare composite.
#[derive(Debug, Clone, Copy)]
pub struct OverlayCompare {
    /// Project page index of the base (old) page.
    pub base_page: usize,
    pub base_file_page: usize,
    /// Overlay page points to base page points.
    pub align: Similarity,
}

/// Overlay page and, for a compare composite, base page and alignment bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct OverlayKey {
    page: usize,
    /// Overlay page deskew and, for a compare, base page deskew, as bits.
    skew: (u64, u64),
    compare: Option<(usize, [u64; 4])>,
}

/// A rendered image on the GPU and the part of the page it covers.
struct Shown {
    tex: egui::TextureHandle,
    page: usize,
    /// Quarter turns it was rendered at.
    quarters: u32,
    /// Pixels per PDF point it was rendered at.
    scale: f32,
    /// Covered area in view points (turned page; unrotated for the overlay image).
    area: Rect,
}

impl Viewer {
    /// Opens each plan file once; a page whose file is missing shows blank with its takeoffs.
    pub fn new(pages: &[Page]) -> Viewer {
        let mut files = Vec::new();
        let mut by_path: HashMap<&str, Option<usize>> = HashMap::new();
        let mut missing = Vec::new();
        let page_file = pages
            .iter()
            .map(|p| {
                *by_path.entry(&p.file_path).or_insert_with(|| {
                    let opened = if crate::project::local_plan_path(&p.file_path) {
                        PlanFile::open(Path::new(&p.file_path)).ok()
                    } else {
                        None
                    };
                    match opened.ok_or(()) {
                        Ok(f) => {
                            files.push(f);
                            Some(files.len() - 1)
                        }
                        Err(_) => {
                            missing.push(p.file_path.clone());
                            None
                        }
                    }
                })
            })
            .collect::<Vec<_>>();
        let sizes = pages
            .iter()
            .zip(&page_file)
            .map(|(p, f)| {
                f.and_then(|f| files[f].page_size(p.file_page_index as usize))
                    .map_or(Vec2::new(p.width as f32, p.height as f32), |(w, h)| {
                        Vec2::new(w, h)
                    })
            })
            .collect();
        Viewer {
            files,
            page_file,
            sizes,
            missing,
            page: 0,
            quarters: 0,
            skew: 0.0,
            zoom: 1.0,
            offset: Vec2::ZERO,
            fit_pending: true,
            last_input: Instant::now(),
            base: None,
            detail: None,
            overlay: None,
            overlay_key: None,
            last_render_ms: 0,
            recent: Lru::new(RECENT_PAGES),
        }
    }

    pub fn page_size(&self) -> Vec2 {
        self.sizes
            .get(self.page)
            .copied()
            .unwrap_or(Vec2::splat(1.0))
    }

    /// The current page's quarter-turn mapping.
    pub fn turn(&self) -> PageTurn {
        let s = self.page_size();
        PageTurn::new((s.x as f64, s.y as f64), self.quarters)
    }

    /// Width and height of the current page as shown, turned.
    pub fn view_size(&self) -> Vec2 {
        let (w, h) = self.turn().view_size();
        Vec2::new(w as f32, h as f32)
    }

    /// Takes the current page's deskew from the doc; a change re-renders the page.
    pub fn set_skew(&mut self, degrees: f64) {
        if degrees != self.skew {
            self.skew = degrees;
            self.base = None;
            self.detail = None;
        }
    }

    /// Takes the current page's rotation from the doc; a change refits the page.
    pub fn set_quarters(&mut self, quarters: u32) {
        let q = quarters % 4;
        if q != self.quarters {
            self.quarters = q;
            self.fit_pending = true;
        }
    }

    /// The opened plan file behind project page `page`, if it opened.
    pub fn plan_for(&self, page: usize) -> Option<&PlanFile> {
        self.page_file
            .get(page)
            .copied()
            .flatten()
            .map(|f| &self.files[f])
    }

    /// Goes to `page` already turned `quarters`, so a jump that sets its own zoom is not
    /// refit when the next frame applies the page's rotation.
    pub fn go_to_turned(&mut self, page: usize, quarters: u32) {
        self.go_to(page);
        self.quarters = quarters % 4;
    }

    pub fn go_to(&mut self, page: usize) {
        if page < self.sizes.len() && page != self.page {
            self.page = page;
            self.fit_pending = true;
        }
    }

    pub fn fit(&mut self, view: Rect) {
        let size = self.view_size();
        self.zoom = (view.width() / size.x).min(view.height() / size.y) * 0.98;
        self.offset = (view.size() - size * self.zoom) / 2.0;
    }

    /// Zooms by `factor`, keeping the page point under `anchor` (a screen position) still.
    pub fn zoom_at(&mut self, view: Rect, anchor: Pos2, factor: f32) {
        let new_zoom = (self.zoom * factor).clamp(ZOOM_MIN, ZOOM_MAX);
        let on_page = (anchor - view.min - self.offset) / self.zoom;
        self.offset = anchor - view.min - on_page * new_zoom;
        self.zoom = new_zoom;
    }

    /// Unrotated page point to screen, through the page's turn.
    pub fn to_screen(&self, view: Rect, p: Point) -> Pos2 {
        let v = self.turn().to_view(p);
        view.min + self.offset + Vec2::new(v.x as f32, v.y as f32) * self.zoom
    }

    /// Screen position to unrotated page point, through the page's turn.
    pub fn to_page(&self, view: Rect, s: Pos2) -> Point {
        let v = (s - view.min - self.offset) / self.zoom;
        self.turn().to_page(Point {
            x: v.x as f64,
            y: v.y as f64,
        })
    }

    fn upload(ctx: &egui::Context, name: &str, img: Image) -> egui::TextureHandle {
        let color = egui::ColorImage::from_rgba_unmultiplied([img.width, img.height], &img.rgba);
        ctx.load_texture(name, color, egui::TextureOptions::LINEAR)
    }

    /// Renders whatever is missing: the base image after a page change, and the sharp image of
    /// the visible area once zoom and pan have settled.
    pub fn refresh(
        &mut self,
        ctx: &egui::Context,
        view: Rect,
        ppp: f32,
        file_page: usize,
    ) -> Result<(), crate::plan::Error> {
        let Some(fi) = self.page_file.get(self.page).copied().flatten() else {
            return Ok(()); // no plan file: the page shows blank with its takeoffs
        };
        let size = self.page_size();
        let turn = self.turn();
        let q = self.quarters;
        if self
            .base
            .as_ref()
            .is_none_or(|b| b.page != self.page || b.quarters != q)
        {
            // shortcut: the whole-page render still runs on the UI thread (a cache miss
            // blocks for its render time, see last_render_ms); only recent pages are
            // instant. Move it to a worker that opens its own PlanSource (Pdfium calls
            // take turns through the rea-pdf lock), shows the previous page with
            // "Rendering..." meanwhile and fills this cache, when big sheets feel slow.
            let started = Instant::now();
            let scale = BASE_PX / size.x.max(size.y);
            let key = RenderKey::new(fi, file_page, scale, q, self.skew);
            let tex = match self.recent.get(&key) {
                Some(t) => t.clone(),
                None => {
                    let img = self.files[fi].render_page_deskewed(file_page, scale, self.skew)?;
                    let t = Self::upload(ctx, "base", crate::plan::turn(img, q));
                    self.recent.insert(key, t.clone());
                    t
                }
            };
            self.base = Some(Shown {
                tex,
                page: self.page,
                quarters: q,
                scale,
                area: Rect::from_min_size(Pos2::ZERO, self.view_size()),
            });
            self.detail = None;
            self.last_render_ms = started.elapsed().as_millis();
        }

        let scale = self.zoom * ppp;
        let base_scale = self.base.as_ref().map_or(0.0, |b| b.scale);
        let visible = Rect::from_min_size(
            Pos2::ZERO - self.offset / self.zoom,
            view.size() / self.zoom,
        )
        .intersect(Rect::from_min_size(Pos2::ZERO, self.view_size()));
        let up_to_date = self.detail.as_ref().is_some_and(|d| {
            d.page == self.page
                && d.quarters == q
                && (d.scale - scale).abs() < scale * 0.01
                && d.area.contains_rect(visible)
        });
        if scale <= base_scale * 1.1 || up_to_date || !visible.is_positive() {
            return Ok(());
        }
        if self.last_input.elapsed() < SETTLE {
            ctx.request_repaint_after(SETTLE);
            return Ok(());
        }
        let started = Instant::now();
        // The visible view area back on the unrotated page, rendered there, then turned.
        let (pmin, pmax) = turn.view_rect_to_page(to_point(visible.min), to_point(visible.max));
        let on_page = Rect::from_min_max(to_pos(pmin), to_pos(pmax));
        let px = Rect::from_min_max((on_page.min * scale).floor(), (on_page.max * scale).ceil());
        let img = self.files[fi].render_region_deskewed(
            file_page,
            scale,
            px.min.x as i32,
            px.min.y as i32,
            px.width().max(1.0) as i32,
            px.height().max(1.0) as i32,
            self.skew,
        )?;
        let (vmin, vmax) =
            turn.page_rect_to_view(to_point(px.min / scale), to_point(px.max / scale));
        self.detail = Some(Shown {
            tex: Self::upload(ctx, "detail", crate::plan::turn(img, q)),
            page: self.page,
            quarters: q,
            scale,
            area: Rect::from_min_max(to_pos(vmin), to_pos(vmax)),
        });
        self.last_render_ms = started.elapsed().as_millis();
        Ok(())
    }

    /// Renders the overlay page (project page index `page`, deskewed by `skew_deg`) once,
    /// at the low-detail size.
    /// With `compare`, renders the base page too and shows the compare composite instead
    /// of the tinted overlay (see `compare_composite`).
    // shortcut: overlay is the low-detail whole-page image only, no sharp zoomed render;
    // add a detail pass like `refresh` if overlays look soft at high zoom.
    pub fn refresh_overlay(
        &mut self,
        ctx: &egui::Context,
        page: usize,
        file_page: usize,
        skew_deg: f64,
        compare: Option<OverlayCompare>,
    ) -> Result<(), crate::plan::Error> {
        let key = OverlayKey {
            page,
            skew: (skew_deg.to_bits(), self.skew.to_bits()),
            compare: compare.map(|c| {
                let a = c.align;
                (
                    c.base_page,
                    [a.scale, a.rotation, a.tx, a.ty].map(f64::to_bits),
                )
            }),
        };
        if self.overlay.is_some() && self.overlay_key == Some(key) {
            return Ok(());
        }
        self.overlay_key = Some(key);
        let Some(fi) = self.page_file.get(page).copied().flatten() else {
            self.overlay = None;
            return Ok(());
        };
        let size = self.sizes.get(page).copied().unwrap_or(Vec2::splat(1.0));
        let scale = BASE_PX / size.x.max(size.y);
        let mut img = self.files[fi].render_page_deskewed(file_page, scale, skew_deg)?;
        if let Some(c) = compare {
            if let Some(shown) = self.compare_composite(ctx, &img, scale, c)? {
                self.overlay = Some(shown);
                return Ok(());
            }
        }
        overlay_tint(&mut img.rgba);
        self.overlay = Some(Shown {
            tex: Self::upload(ctx, "overlay", img),
            page,
            quarters: 0,
            scale,
            area: Rect::from_min_size(Pos2::ZERO, size),
        });
        Ok(())
    }

    /// The compare composite: the base page (old) against the overlay render (new) brought
    /// onto the base page's pixel grid through the alignment. Old only shows red, new only
    /// green, common gray. The result lies in base page points, so it is drawn without the
    /// alignment. `None` when the base page has no plan file or the compare fails, so the
    /// caller falls back to the plain tint. OST-11-049, OST-11-059.
    fn compare_composite(
        &self,
        ctx: &egui::Context,
        over: &Image,
        over_scale: f32,
        c: OverlayCompare,
    ) -> Result<Option<Shown>, crate::plan::Error> {
        use rea_core::sheet_compare::{compare_ink, resample, CompareColors, Raster};
        let Some(bi) = self.page_file.get(c.base_page).copied().flatten() else {
            return Ok(None);
        };
        let size = self
            .sizes
            .get(c.base_page)
            .copied()
            .unwrap_or(Vec2::splat(1.0));
        let scale = BASE_PX / size.x.max(size.y);
        // The base page is the current page, so it takes the viewer's deskew.
        let base = self.files[bi].render_page_deskewed(c.base_file_page, scale, self.skew)?;
        let src = Raster {
            rgba: &over.rgba,
            width: over.width,
            height: over.height,
            px_per_pt: f64::from(over_scale),
        };
        let composite = resample(src, base.width, base.height, f64::from(scale), &c.align)
            .and_then(|moved| {
                compare_ink(
                    &base.rgba,
                    &moved,
                    base.width,
                    base.height,
                    &CompareColors::default(),
                )
            });
        let Ok(rgba) = composite else {
            return Ok(None);
        };
        let img = Image {
            width: base.width,
            height: base.height,
            rgba,
        };
        // The render covers whole pixels, which may run a little past the page edge.
        let area = Rect::from_min_size(
            Pos2::ZERO,
            Vec2::new(img.width as f32, img.height as f32) / scale,
        );
        Ok(Some(Shown {
            tex: Self::upload(ctx, "overlay", img),
            page: c.base_page,
            quarters: 0,
            scale,
            area,
        }))
    }

    /// Draws the overlay page over the plan through its alignment (overlay page points to
    /// base page points). OST-11-049 to OST-11-063.
    pub fn paint_overlay(
        &self,
        painter: &egui::Painter,
        view: Rect,
        page: usize,
        align: &Similarity,
    ) {
        let key = self.overlay_key.filter(|k| k.page == page);
        let Some(o) = self.overlay.as_ref().filter(|_| key.is_some()) else {
            return;
        };
        // A compare composite already lies in base page points; it carries the base page's
        // index, while a tinted overlay (also the compare fallback) carries `page`.
        let align = if key.is_some_and(|k| k.compare.is_some()) && o.page != page {
            &Similarity::IDENTITY
        } else {
            align
        };
        let corners = [
            (o.area.left_top(), Pos2::new(0.0, 0.0)),
            (o.area.right_top(), Pos2::new(1.0, 0.0)),
            (o.area.right_bottom(), Pos2::new(1.0, 1.0)),
            (o.area.left_bottom(), Pos2::new(0.0, 1.0)),
        ];
        let mut mesh = egui::Mesh::with_texture(o.tex.id());
        for (p, uv) in corners {
            let q = align.apply(Point {
                x: p.x as f64,
                y: p.y as f64,
            });
            mesh.vertices.push(egui::epaint::Vertex {
                pos: self.to_screen(view, q),
                uv,
                color: Color32::WHITE,
            });
        }
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        painter.add(egui::Shape::mesh(mesh));
    }

    pub fn paint_plan(&self, painter: &egui::Painter, view: Rect) {
        let origin = view.min + self.offset;
        let to_screen = |r: Rect| {
            Rect::from_min_max(
                origin + r.min.to_vec2() * self.zoom,
                origin + r.max.to_vec2() * self.zoom,
            )
        };
        let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
        let page = to_screen(Rect::from_min_size(Pos2::ZERO, self.view_size()));
        painter.rect_filled(
            page.translate(Vec2::splat(3.0)),
            0.0,
            Color32::from_black_alpha(60),
        );
        painter.rect_filled(page, 0.0, Color32::WHITE);
        let q = self.quarters;
        if let Some(base) = self
            .base
            .as_ref()
            .filter(|b| b.page == self.page && b.quarters == q)
        {
            painter.image(base.tex.id(), to_screen(base.area), uv, Color32::WHITE);
        }
        // A sharp image from an older zoom would sit at the wrong size; skip it.
        let scale = self.zoom * painter.ctx().pixels_per_point();
        if let Some(detail) = self.detail.as_ref().filter(|d| {
            d.page == self.page && d.quarters == q && (d.scale - scale).abs() < scale * 0.01
        }) {
            painter.image(detail.tex.id(), to_screen(detail.area), uv, Color32::WHITE);
        }
    }

    /// The page's takeoffs in their condition colors; the selected one highlighted with its
    /// vertex handles.
    pub fn paint_takeoffs(
        &self,
        painter: &egui::Painter,
        view: Rect,
        doc: &Doc,
        selected: Option<Id>,
    ) {
        let Some(page_id) = doc.pages.get(self.page).map(|p| p.id) else {
            return;
        };
        let colors: HashMap<Id, Color32> = doc
            .conditions
            .iter()
            .map(|c| (c.id, Color32::from_rgb(c.color[0], c.color[1], c.color[2])))
            .collect();
        let pos = |p: &Point| self.to_screen(view, *p);
        let mut chosen = None;
        for t in doc.takeoffs.iter().filter(|t| t.page_id == page_id) {
            let color = colors.get(&t.condition_id).copied().unwrap_or(Color32::RED);
            if Some(t.id) == selected {
                chosen = Some(t);
            }
            shape(painter, &t.geometry, pos, Stroke::new(2.0, color));
        }
        if let Some(t) = chosen {
            shape(painter, &t.geometry, pos, Stroke::new(4.0, SELECT_COLOR));
            for v in crate::geom::vertices(&t.geometry) {
                let r = Rect::from_center_size(pos(v), Vec2::splat(8.0));
                painter.rect_filled(r, 0.0, Color32::WHITE);
                painter.rect_stroke(
                    r,
                    0.0,
                    Stroke::new(1.5, Color32::BLACK),
                    egui::StrokeKind::Inside,
                );
            }
        }
    }
}

fn to_point(p: Pos2) -> Point {
    Point {
        x: p.x as f64,
        y: p.y as f64,
    }
}

fn to_pos(p: Point) -> Pos2 {
    Pos2::new(p.x as f32, p.y as f32)
}

/// Overlay colors (OST-11-049: content only on the overlay shows blue): dark ink becomes
/// blue, paper becomes transparent, so the base page shows through.
// shortcut: the spec also shows base-only content red; the base page keeps its own colors
// until the base render gets a matching red pass.
fn overlay_tint(rgba: &mut [u8]) {
    for px in rgba.chunks_exact_mut(4) {
        let lum = (u16::from(px[0]) * 3 + u16::from(px[1]) * 6 + u16::from(px[2])) / 10;
        let ink = 255 - lum.min(255) as u8;
        px[0] = 0;
        px[1] = 90;
        px[2] = 255;
        px[3] = ((u16::from(ink) * u16::from(px[3])) / 255) as u8;
    }
}

fn shape(painter: &egui::Painter, g: &Geometry, pos: impl Fn(&Point) -> Pos2, stroke: Stroke) {
    match g {
        Geometry::Polyline(v) => {
            painter.line(v.iter().map(pos).collect(), stroke);
        }
        Geometry::Polygon { outer, backouts } => {
            let mut ring: Vec<Pos2> = outer.iter().map(&pos).collect();
            if let Some(first) = ring.first().copied() {
                ring.push(first);
            }
            painter.line(ring, stroke);
            // Backouts dashed so a hole reads apart from the outline (OST-06-098).
            for b in backouts {
                let mut hole: Vec<Pos2> = b.iter().map(&pos).collect();
                if let Some(first) = hole.first().copied() {
                    hole.push(first);
                }
                painter.extend(egui::Shape::dashed_line(&hole, stroke, 6.0, 4.0));
            }
        }
        Geometry::Point(p) => {
            painter.circle_filled(pos(p), stroke.width + 3.0, stroke.color);
        }
    }
}
