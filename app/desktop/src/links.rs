//! Hot links between sheets: Doc mutators, following a link, Back and Forward, and drawing
//! link boxes. The model and hit testing live in `rea_core::annotations`, the history in
//! `rea_core::nav_history`. OST-08-036 to OST-08-038.

use eframe::egui::{self, Color32, Rect, Stroke, Vec2};
use rea_core::annotations::{link_at, link_view, HotLink};
use rea_core::model::{Id, Point};
use rea_core::nav_history::NavHistory;

use crate::doc::Doc;
use crate::viewer::{Viewer, SELECT_COLOR};

/// Hot link color (OST-08-032: one color for manual views and links).
pub const LINK_COLOR: [u8; 3] = [30, 110, 230];

impl Doc {
    /// Adds a hot link and returns its id. OST-08-036.
    pub fn add_link(&mut self, mut link: HotLink) -> u64 {
        self.checkpoint();
        link.id = self.markup.next_link_id();
        let id = link.id;
        self.markup.links.push(link);
        id
    }

    /// Deletes one hot link. Returns false when there is no such id. OST-08-038.
    pub fn delete_link(&mut self, id: u64) -> bool {
        if !self.markup.links.iter().any(|l| l.id == id) {
            return false;
        }
        self.checkpoint();
        self.markup.links.retain(|l| l.id != id);
        true
    }
}

/// Where the viewer was: page, zoom and pan.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Place {
    pub page_id: Id,
    pub zoom: f32,
    pub offset: Vec2,
}

/// Zoom and pan that show page region `r` (two corners, page points) centered in a view of
/// `size` screen points with a margin around it.
pub fn fit_region(size: Vec2, r: [Point; 2]) -> (f32, Vec2) {
    let (x0, x1) = (r[0].x.min(r[1].x) as f32, r[0].x.max(r[1].x) as f32);
    let (y0, y1) = (r[0].y.min(r[1].y) as f32, r[0].y.max(r[1].y) as f32);
    let (w, h) = ((x1 - x0).max(1.0), (y1 - y0).max(1.0));
    let zoom = ((size.x / w).min(size.y / h) * 0.9).clamp(0.02, 40.0);
    let center = Vec2::new(x0 + x1, y0 + y1) / 2.0;
    (zoom, size / 2.0 - center * zoom)
}

/// The page region visible in `view`, clipped to the page.
pub fn visible_region(viewer: &Viewer, view: Rect) -> [Point; 2] {
    let size = viewer.page_size();
    let a = viewer.to_page(view, view.min);
    let b = viewer.to_page(view, view.max);
    let clip = |p: Point| Point {
        x: p.x.clamp(0.0, size.x as f64),
        y: p.y.clamp(0.0, size.y as f64),
    };
    [clip(a), clip(b)]
}

/// Shows project page `page`, zoomed to `region` (page points) or fit whole. The region is
/// turned with the page first, since zoom and offset are in turned view points.
pub fn show(viewer: &mut Viewer, doc: &Doc, view: Rect, page: usize, region: Option<[Point; 2]>) {
    viewer.go_to_turned(page, doc.page_quarters(page));
    match region {
        Some(r) => {
            viewer.fit_pending = false;
            let (a, b) = viewer.turn().page_rect_to_view(r[0], r[1]);
            (viewer.zoom, viewer.offset) = fit_region(view.size(), [a, b]);
        }
        None => viewer.fit_pending = true,
    }
}

/// Sheet number and name of a page, or "Page n".
pub fn page_name(doc: &Doc, page_id: Id) -> String {
    match doc.pages.iter().position(|p| p.id == page_id) {
        Some(i) => {
            let p = &doc.pages[i];
            let t = format!("{} {}", p.sheet_no, p.sheet_name);
            if t.trim().is_empty() {
                format!("Page {}", i + 1)
            } else {
                t.trim().to_string()
            }
        }
        None => "(deleted page)".into(),
    }
}

/// Where following a link goes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LinkTarget {
    /// A named view's page, zoom and pan. OST-08-031.
    View(Place),
    /// A project page, zoomed to a region or fit whole.
    Page(usize, Option<[Point; 2]>),
}

/// Resolves a link: its named view while that view and its page exist, else its page.
/// `None` when the target page is gone.
pub fn link_target(doc: &Doc, link: &HotLink) -> Option<LinkTarget> {
    if let Some(v) = link_view(link, &doc.markup.views) {
        if doc.pages.iter().any(|p| p.id == v.page_id) {
            return Some(LinkTarget::View(Place {
                page_id: v.page_id,
                zoom: v.zoom,
                offset: Vec2::from(v.offset),
            }));
        }
    }
    let i = doc.pages.iter().position(|p| p.id == link.target_page_id)?;
    Some(LinkTarget::Page(i, link.target))
}

/// Opens a link's target without recording history (the Markup window's Show target).
pub fn show_target(viewer: &mut Viewer, doc: &Doc, view: Rect, link: &HotLink) {
    match link_target(doc, link) {
        Some(LinkTarget::View(place)) => Nav::restore(doc, viewer, place),
        Some(LinkTarget::Page(i, region)) => show(viewer, doc, view, i, region),
        None => {}
    }
}

/// Link following and the Back and Forward history.
#[derive(Default)]
pub struct Nav {
    history: NavHistory<Place>,
    /// Shown in the status bar when a link could not be followed.
    pub note: Option<String>,
}

impl Nav {
    fn here(doc: &Doc, viewer: &Viewer) -> Option<Place> {
        doc.pages.get(viewer.page).map(|p| Place {
            page_id: p.id,
            zoom: viewer.zoom,
            offset: viewer.offset,
        })
    }

    fn restore(doc: &Doc, viewer: &mut Viewer, to: Place) {
        if let Some(i) = doc.pages.iter().position(|p| p.id == to.page_id) {
            viewer.go_to_turned(i, doc.page_quarters(i));
            viewer.fit_pending = false;
            viewer.zoom = to.zoom;
            viewer.offset = to.offset;
        }
    }

    /// Jumps to a link's target, remembering where it came from. OST-08-036.
    pub fn follow(&mut self, doc: &Doc, viewer: &mut Viewer, view: Rect, link: &HotLink) {
        if link_target(doc, link).is_none() {
            self.note = Some("This hot link's target page no longer exists.".into());
            return;
        }
        if let Some(from) = Self::here(doc, viewer) {
            self.history.jumped_from(from);
        }
        self.note = None;
        show_target(viewer, doc, view, link);
    }

    /// Goes back to where the last jump started. Returns false when there is none.
    pub fn back(&mut self, doc: &Doc, viewer: &mut Viewer) -> bool {
        let Some(cur) = Self::here(doc, viewer) else {
            return false;
        };
        match self.history.back(cur) {
            Some(to) => {
                Self::restore(doc, viewer, to);
                true
            }
            None => false,
        }
    }

    /// Redoes a jump undone by Back.
    pub fn forward(&mut self, doc: &Doc, viewer: &mut Viewer) -> bool {
        let Some(cur) = Self::here(doc, viewer) else {
            return false;
        };
        match self.history.forward(cur) {
            Some(to) => {
                Self::restore(doc, viewer, to);
                true
            }
            None => false,
        }
    }

    pub fn can_back(&self) -> bool {
        self.history.can_back()
    }

    pub fn can_forward(&self) -> bool {
        self.history.can_forward()
    }

    /// Records a jump made some other way (such as a Find hit) so Back returns from it.
    pub fn record_jump(&mut self, doc: &Doc, viewer: &Viewer) {
        if let Some(from) = Self::here(doc, viewer) {
            self.history.jumped_from(from);
        }
    }

    /// Follows the link under a click. A plain click follows when `plain_follows` (the
    /// Select tool); Ctrl+click always does. Hovering a followable link shows a hand and
    /// the target. Returns true when it took the click. OST-08-038.
    pub fn handle(
        &mut self,
        doc: &Doc,
        viewer: &mut Viewer,
        view: Rect,
        resp: &egui::Response,
        plain_follows: bool,
    ) -> bool {
        let Some(page) = doc.pages.get(viewer.page) else {
            return false;
        };
        let ctx = &resp.ctx;
        let follows = plain_follows || ctx.input(|i| i.modifiers.command);
        if !follows {
            return false;
        }
        let tol = 2.0 / viewer.zoom as f64;
        if let Some(h) = resp.hover_pos() {
            if let Some(l) = link_at(&doc.markup.links, page.id, viewer.to_page(view, h), tol) {
                ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                let name = link_label(doc, l);
                resp.clone().on_hover_text(format!("Hot link to {name}"));
            }
        }
        if !resp.clicked_by(egui::PointerButton::Primary) {
            return false;
        }
        let Some(s) = resp.interact_pointer_pos() else {
            return false;
        };
        let p = viewer.to_page(view, s);
        let Some(link) = link_at(&doc.markup.links, page.id, p, tol).cloned() else {
            return false;
        };
        self.follow(doc, viewer, view, &link);
        true
    }
}

/// What a link opens, for its box and tooltip: the view name, or the sheet.
fn link_label(doc: &Doc, l: &HotLink) -> String {
    let mut name = page_name(doc, l.target_page_id);
    match link_view(l, &doc.markup.views) {
        Some(v) => name = format!("{} ({name})", v.name),
        None if l.target.is_some() => name.push_str(" (detail)"),
        None => {}
    }
    name
}

/// Draws the page's hot link boxes: a tinted box with the target sheet in its corner.
pub fn paint_links(
    painter: &egui::Painter,
    viewer: &Viewer,
    view: Rect,
    doc: &Doc,
    selected: Option<u64>,
) {
    let Some(page) = doc.pages.get(viewer.page) else {
        return;
    };
    for l in doc.markup.links.iter().filter(|l| l.page_id == page.id) {
        let col = if selected == Some(l.id) {
            SELECT_COLOR
        } else {
            Color32::from_rgb(l.color[0], l.color[1], l.color[2])
        };
        let r = Rect::from_two_pos(viewer.to_screen(view, l.a), viewer.to_screen(view, l.b));
        painter.rect_filled(r, 3.0, col.gamma_multiply(0.15));
        painter.rect_stroke(r, 3.0, Stroke::new(2.0, col), egui::StrokeKind::Middle);
        let name = link_label(doc, l);
        painter.text(
            r.left_top() + Vec2::new(3.0, -2.0),
            egui::Align2::LEFT_BOTTOM,
            format!("-> {name}"),
            egui::FontId::proportional(12.0),
            col,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::tests::{filled, pt};

    fn link(page_id: Id, target_page_id: Id) -> HotLink {
        HotLink {
            id: 0,
            page_id,
            a: pt(0.0, 0.0),
            b: pt(20.0, 20.0),
            target_page_id,
            target: Some([pt(100.0, 100.0), pt(200.0, 150.0)]),
            target_view: None,
            color: LINK_COLOR,
        }
    }

    /// OST-08-036, OST-08-038: adding and deleting links is undoable.
    #[test]
    fn links_add_delete_undo() {
        let mut d = filled();
        let page = d.pages[0].id;
        let a = d.add_link(link(page, page));
        let b = d.add_link(link(page, page));
        assert_ne!(a, b);
        assert!(d.delete_link(a));
        assert!(!d.delete_link(a));
        assert_eq!(d.markup.links.len(), 1);
        d.undo();
        assert_eq!(d.markup.links.len(), 2);
        d.undo();
        d.undo();
        assert!(d.markup.links.is_empty());
    }

    /// The region fits the view with a margin and sits in its middle.
    #[test]
    fn fit_region_centers_target() {
        let (zoom, offset) = fit_region(
            Vec2::new(1000.0, 500.0),
            [pt(200.0, 150.0), pt(100.0, 100.0)],
        );
        // 100 x 50 region: width and height both limit to 10x; 90 percent of that.
        assert!((zoom - 9.0).abs() < 1e-4);
        let center = Vec2::new(150.0, 125.0) * zoom + offset;
        assert!((center - Vec2::new(500.0, 250.0)).length() < 1e-3);
        // A degenerate region does not divide by zero.
        let (z, _) = fit_region(Vec2::new(100.0, 100.0), [pt(5.0, 5.0), pt(5.0, 5.0)]);
        assert!(z.is_finite() && z > 0.0);
    }

    /// OST-08-036 to OST-08-038: links survive save and reopen.
    #[test]
    fn links_round_trip_in_project_file() {
        let path = std::env::temp_dir().join("opentakeoff_links_round_trip.reaproj");
        let _ = std::fs::remove_file(&path);
        let mut d = filled();
        let page = d.pages[0].id;
        d.add_link(link(page, page));
        d.add_link(HotLink {
            target: None,
            ..link(page, page)
        });
        crate::project::save(&mut d, &path, None).unwrap();
        let r = crate::project::open_reaproj(&path).unwrap();
        assert_eq!(r.markup.links, d.markup.links);
        let _ = std::fs::remove_file(&path);
    }

    /// OST-08-031: a link to a named view opens the view; once the view is deleted it
    /// falls back to the link's page and region; a link to a deleted page goes nowhere.
    #[test]
    fn view_links_open_the_view_or_fall_back() {
        let mut d = filled();
        let page = d.pages[0].id;
        d.save_view(rea_core::annotations::NamedView {
            name: "Detail 4".into(),
            page_id: page,
            zoom: 3.0,
            offset: [10.0, 20.0],
        });
        let mut l = link(page, page);
        l.target_view = Some("Detail 4".into());
        assert_eq!(
            link_target(&d, &l),
            Some(LinkTarget::View(Place {
                page_id: page,
                zoom: 3.0,
                offset: Vec2::new(10.0, 20.0),
            }))
        );
        assert!(link_label(&d, &l).starts_with("Detail 4 ("));
        d.delete_view("Detail 4");
        assert_eq!(link_target(&d, &l), Some(LinkTarget::Page(0, l.target)));
        assert_eq!(link_target(&d, &link(page, 999_999)), None);
    }
}
