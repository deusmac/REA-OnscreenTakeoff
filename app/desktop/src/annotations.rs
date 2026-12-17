//! Annotations, image legend and named views: Doc mutators, the Markup window, page input
//! and drawing. Math lives in `rea_core::annotations`. OST-08-001 to OST-08-060.

use std::cell::Cell;

use eframe::egui::{self, Color32, Pos2, Rect, Stroke, Vec2};
use rea_core::annotations::{
    cloud_scallops, dimension_label, hit, legend_rows, link_at, rect_corners, AnnotKind,
    Annotation, HotLink, NamedView,
};
use rea_core::model::{Id, Point};

use crate::doc::Doc;
use crate::links::{self, LINK_COLOR};
use crate::viewer::{Viewer, SELECT_COLOR};

/// Default annotation color (OST-08-001 defaults per type are program options).
// shortcut: one red for every type; add per-type defaults with program options.
const ANNOT_COLOR: [u8; 3] = [220, 60, 40];

impl Doc {
    /// Adds an annotation and returns its id. OST-08-001.
    pub fn add_annotation(&mut self, mut an: Annotation) -> u64 {
        self.checkpoint();
        an.id = self.markup.next_id();
        let id = an.id;
        self.markup.annotations.push(an);
        id
    }

    /// Deletes one annotation. Returns false when there is no such id.
    pub fn delete_annotation(&mut self, id: u64) -> bool {
        if !self.markup.annotations.iter().any(|a| a.id == id) {
            return false;
        }
        self.checkpoint();
        self.markup.annotations.retain(|a| a.id != id);
        true
    }

    /// One switch for the legend on all pages. OST-08-044.
    pub fn set_legend_visible(&mut self, on: bool) {
        if self.markup.legend.visible != on {
            self.checkpoint();
            self.markup.legend.visible = on;
        }
    }

    /// Moves the legend on one page to `at` (its top-left, page points).
    pub fn move_legend(&mut self, page_id: Id, at: Point) {
        self.checkpoint();
        self.markup.legend.positions.insert(page_id, at);
    }

    /// Saves a named view, replacing one of the same name. OST-08-030.
    pub fn save_view(&mut self, view: NamedView) {
        self.checkpoint();
        self.markup.views.retain(|v| v.name != view.name);
        self.markup.views.push(view);
    }

    /// Deletes a named view. OST-08-035 deletes hot links to it; ours target pages, not
    /// views, so they stay.
    pub fn delete_view(&mut self, name: &str) -> bool {
        if !self.markup.views.iter().any(|v| v.name == name) {
            return false;
        }
        self.checkpoint();
        self.markup.views.retain(|v| v.name != name);
        true
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkTool {
    Off,
    /// Click picks an annotation; drag moves the legend.
    Select,
    Text,
    Line,
    Arrow,
    Rectangle,
    Cloud,
    Dimension,
    /// Two clicks draw a hot link box to the chosen target. OST-08-036.
    Link,
}

pub struct MarkupUi {
    pub open: bool,
    pub tool: MarkTool,
    first: Option<Point>,
    text: String,
    pub selected: Option<u64>,
    view_name: String,
    legend_rect: Cell<Option<Rect>>,
    legend_drag: Option<Vec2>,
    /// Selected hot link (Select tool), separate from annotations.
    pub selected_link: Option<u64>,
    /// Target page id for new hot links.
    link_page: Option<Id>,
    /// Region of the target page for new hot links; `None` fits the page.
    link_region: Option<[Point; 2]>,
    /// Named view new links open, if one was picked as the target (OST-08-031).
    link_view: Option<String>,
    /// The viewer area last painted, to capture the current view as a link target.
    view_rect: Cell<Option<Rect>>,
    note: Option<String>,
}

impl Default for MarkupUi {
    fn default() -> Self {
        MarkupUi {
            open: false,
            tool: MarkTool::Off,
            first: None,
            text: "Note".into(),
            selected: None,
            view_name: String::new(),
            legend_rect: Cell::new(None),
            legend_drag: None,
            selected_link: None,
            link_page: None,
            link_region: None,
            link_view: None,
            view_rect: Cell::new(None),
            note: None,
        }
    }
}

fn color(c: [u8; 3]) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

impl MarkupUi {
    /// Page input while a markup tool is on. Returns true when it took the input, so the
    /// takeoff tools skip this frame.
    pub fn handle(
        &mut self,
        doc: &mut Doc,
        viewer: &Viewer,
        view: Rect,
        resp: &egui::Response,
    ) -> bool {
        if self.tool == MarkTool::Off {
            return false;
        }
        let ctx = &resp.ctx;
        let Some(page) = doc.pages.get(viewer.page) else {
            return false;
        };
        let page_id = page.id;
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            self.first = None;
            self.tool = MarkTool::Off;
            return true;
        }
        if (self.selected.is_some() || self.selected_link.is_some())
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Delete))
        {
            if let Some(id) = self.selected.take() {
                doc.delete_annotation(id);
            }
            if let Some(id) = self.selected_link.take() {
                doc.delete_link(id);
            }
        }
        // Legend drag in Select.
        if self.tool == MarkTool::Select {
            if resp.drag_started_by(egui::PointerButton::Primary) {
                if let (Some(r), Some(p)) = (self.legend_rect.get(), resp.interact_pointer_pos()) {
                    if r.contains(p) {
                        self.legend_drag = Some(p - r.min);
                    }
                }
            }
            if let Some(grab) = self.legend_drag {
                if resp.drag_stopped() {
                    if let Some(p) = ctx.input(|i| i.pointer.latest_pos()) {
                        doc.move_legend(page_id, viewer.to_page(view, p - grab));
                    }
                    self.legend_drag = None;
                }
                return true;
            }
        }
        if !resp.clicked_by(egui::PointerButton::Primary) {
            return true;
        }
        let Some(s) = resp.interact_pointer_pos() else {
            return true;
        };
        let p = viewer.to_page(view, s);
        let kind = match self.tool {
            MarkTool::Off => return false,
            MarkTool::Select => {
                let tol = 6.0 / viewer.zoom as f64;
                self.selected = doc
                    .markup
                    .annotations
                    .iter()
                    .rev()
                    .find(|a| a.page_id == page_id && hit(a, p, tol))
                    .map(|a| a.id);
                // OST-08-038: a link is picked here, since a click elsewhere follows it.
                self.selected_link = if self.selected.is_none() {
                    link_at(&doc.markup.links, page_id, p, tol).map(|l| l.id)
                } else {
                    None
                };
                return true;
            }
            MarkTool::Link => {
                let Some(target_page_id) = self.link_page else {
                    self.note = Some("Pick a target page first.".into());
                    return true;
                };
                match self.first.take() {
                    None => self.first = Some(p),
                    Some(a) => {
                        let id = doc.add_link(HotLink {
                            id: 0,
                            page_id,
                            a,
                            b: p,
                            target_page_id,
                            target: self.link_region,
                            color: LINK_COLOR,
                            target_view: self.link_view.clone(),
                        });
                        self.selected_link = Some(id);
                        self.note = None;
                    }
                }
                return true;
            }
            MarkTool::Text => {
                let id = doc.add_annotation(Annotation {
                    id: 0,
                    page_id,
                    kind: AnnotKind::Text(self.text.clone()),
                    a: p,
                    b: p,
                    color: ANNOT_COLOR,
                });
                self.selected = Some(id);
                return true;
            }
            MarkTool::Line => AnnotKind::Line,
            MarkTool::Arrow => AnnotKind::Arrow,
            MarkTool::Rectangle => AnnotKind::Rectangle,
            MarkTool::Cloud => AnnotKind::Cloud,
            MarkTool::Dimension => AnnotKind::Dimension,
        };
        match self.first.take() {
            None => self.first = Some(p),
            Some(a) => {
                let id = doc.add_annotation(Annotation {
                    id: 0,
                    page_id,
                    kind,
                    a,
                    b: p,
                    color: ANNOT_COLOR,
                });
                self.selected = Some(id);
            }
        }
        true
    }

    /// Draws the page's annotations, the legend and a rubber band for the second click.
    pub fn paint(
        &self,
        painter: &egui::Painter,
        viewer: &Viewer,
        view: Rect,
        doc: &Doc,
        hover: Option<Pos2>,
    ) {
        let Some(page) = doc.pages.get(viewer.page) else {
            return;
        };
        self.view_rect.set(Some(view));
        links::paint_links(painter, viewer, view, doc, self.selected_link);
        let sc = |p: Point| viewer.to_screen(view, p);
        for an in doc
            .markup
            .annotations
            .iter()
            .filter(|a| a.page_id == page.id)
        {
            let col = if self.selected == Some(an.id) {
                SELECT_COLOR
            } else {
                color(an.color)
            };
            let st = Stroke::new(2.0, col);
            let (a, b) = (sc(an.a), sc(an.b));
            match &an.kind {
                AnnotKind::Text(t) => {
                    painter.text(
                        a,
                        egui::Align2::LEFT_TOP,
                        t,
                        egui::FontId::proportional(14.0),
                        col,
                    );
                }
                AnnotKind::Line => {
                    painter.line_segment([a, b], st);
                }
                AnnotKind::Arrow => {
                    painter.arrow(a, b - a, st);
                }
                AnnotKind::Rectangle => {
                    let c = rect_corners(an.a, an.b).map(sc);
                    painter.add(egui::Shape::closed_line(c.to_vec(), st));
                }
                AnnotKind::Cloud => {
                    let step = 12.0 / viewer.zoom as f64;
                    let r = (step / 2.0) as f32 * viewer.zoom;
                    for c in cloud_scallops(an.a, an.b, step) {
                        painter.circle_stroke(sc(c), r, st);
                    }
                }
                AnnotKind::Dimension => {
                    painter.line_segment([a, b], st);
                    let n = (b - a).normalized().rot90() * 6.0;
                    painter.line_segment([a - n, a + n], st);
                    painter.line_segment([b - n, b + n], st);
                    let label =
                        dimension_label(an.a, an.b, page.scale.as_ref(), doc.project.measure);
                    painter.text(
                        a + (b - a) / 2.0 + n * 1.5,
                        egui::Align2::CENTER_CENTER,
                        label,
                        egui::FontId::proportional(13.0),
                        col,
                    );
                }
            }
        }
        if let (Some(a), Some(h)) = (self.first, hover) {
            if self.tool == MarkTool::Link {
                painter.rect_stroke(
                    Rect::from_two_pos(sc(a), h),
                    3.0,
                    Stroke::new(1.0, color(LINK_COLOR)),
                    egui::StrokeKind::Middle,
                );
            } else {
                painter.line_segment([sc(a), h], Stroke::new(1.0, color(ANNOT_COLOR)));
            }
        }

        self.legend_rect.set(None);
        if !doc.markup.legend.visible {
            return;
        }
        let rows = legend_rows(&doc.conditions, &doc.takeoffs, page.id);
        if rows.is_empty() {
            return;
        }
        let at = doc
            .markup
            .legend
            .positions
            .get(&page.id)
            .copied()
            .unwrap_or(Point { x: 10.0, y: 10.0 });
        let mut top = sc(at);
        if let (Some(grab), Some(h)) = (self.legend_drag, hover) {
            top = h - grab;
        }
        let line = 18.0;
        let rect = Rect::from_min_size(top, Vec2::new(220.0, line * rows.len() as f32 + 8.0));
        painter.rect_filled(rect, 2.0, Color32::from_white_alpha(230));
        painter.rect_stroke(
            rect,
            2.0,
            Stroke::new(1.0, Color32::BLACK),
            egui::StrokeKind::Inside,
        );
        for (i, r) in rows.iter().enumerate() {
            let y = top.y + 4.0 + line * i as f32 + line / 2.0;
            painter.circle_filled(Pos2::new(top.x + 12.0, y), 5.0, color(r.color));
            painter.text(
                Pos2::new(top.x + 24.0, y),
                egui::Align2::LEFT_CENTER,
                format!("{} {}", r.number, r.name),
                egui::FontId::proportional(13.0),
                Color32::BLACK,
            );
        }
        self.legend_rect.set(Some(rect));
    }

    /// The Markup window: tools, legend switch and named views.
    pub fn window(&mut self, ctx: &egui::Context, doc: &mut Doc, viewer: &mut Viewer) {
        let mut open = self.open;
        egui::Window::new("Markup")
            .open(&mut open)
            .default_width(260.0)
            .show(ctx, |ui| {
                ui.label("Annotations (never counted as takeoff)");
                ui.horizontal_wrapped(|ui| {
                    for (t, name) in [
                        (MarkTool::Off, "Off"),
                        (MarkTool::Select, "Select"),
                        (MarkTool::Text, "Text"),
                        (MarkTool::Line, "Line"),
                        (MarkTool::Arrow, "Arrow"),
                        (MarkTool::Rectangle, "Rectangle"),
                        (MarkTool::Cloud, "Cloud"),
                        (MarkTool::Dimension, "Dimension"),
                        (MarkTool::Link, "Hot link"),
                    ] {
                        if ui.selectable_label(self.tool == t, name).clicked() {
                            self.tool = t;
                            self.first = None;
                        }
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Text");
                    ui.text_edit_singleline(&mut self.text);
                });
                if let Some(id) = self.selected {
                    if ui.button("Delete selected (Del)").clicked() {
                        doc.delete_annotation(id);
                        self.selected = None;
                    }
                }
                ui.separator();
                self.link_section(ui, doc, viewer);
                ui.separator();
                let mut legend = doc.markup.legend.visible;
                if ui
                    .checkbox(&mut legend, "Image legend (all pages)")
                    .changed()
                {
                    doc.set_legend_visible(legend);
                }
                ui.label("Drag the legend with the Select tool.");
                ui.separator();
                ui.label("Named views");
                ui.horizontal(|ui| {
                    ui.text_edit_singleline(&mut self.view_name);
                    let name = self.view_name.trim().to_string();
                    if ui
                        .add_enabled(!name.is_empty(), egui::Button::new("Save view"))
                        .clicked()
                    {
                        if let Some(p) = doc.pages.get(viewer.page) {
                            let v = NamedView {
                                name,
                                page_id: p.id,
                                zoom: viewer.zoom,
                                offset: [viewer.offset.x, viewer.offset.y],
                            };
                            doc.save_view(v);
                            self.view_name.clear();
                        }
                    }
                });
                let mut go = None;
                let mut del = None;
                for v in &doc.markup.views {
                    ui.horizontal(|ui| {
                        if ui.button(&v.name).clicked() {
                            go = Some(v.clone());
                        }
                        if ui.small_button("x").clicked() {
                            del = Some(v.name.clone());
                        }
                    });
                }
                if let Some(v) = go {
                    if let Some(i) = doc.pages.iter().position(|p| p.id == v.page_id) {
                        viewer.go_to(i);
                        viewer.fit_pending = false;
                        viewer.zoom = v.zoom;
                        viewer.offset = Vec2::new(v.offset[0], v.offset[1]);
                    }
                }
                if let Some(n) = del {
                    doc.delete_view(&n);
                }
            });
        self.open = open;
    }
}

impl MarkupUi {
    /// Hot link target picking and the selected link's actions. OST-08-036.
    fn link_section(&mut self, ui: &mut egui::Ui, doc: &mut Doc, viewer: &mut Viewer) {
        ui.label("Hot links (click follows with Select; Ctrl+click with any tool)");
        let shown = match (&self.link_view, self.link_page) {
            (Some(v), _) => format!("View: {v}"),
            (None, Some(id)) => links::page_name(doc, id),
            (None, None) => "Choose target page or view".into(),
        };
        egui::ComboBox::from_id_salt("link_target")
            .selected_text(shown)
            .height(400.0)
            .show_ui(ui, |ui| {
                for p in &doc.pages {
                    let name = links::page_name(doc, p.id);
                    if ui
                        .selectable_label(self.link_page == Some(p.id), name)
                        .clicked()
                    {
                        self.link_page = Some(p.id);
                        self.link_region = None;
                        self.link_view = None;
                    }
                }
                if !doc.markup.views.is_empty() {
                    ui.separator();
                }
                for v in &doc.markup.views {
                    let picked = self.link_view.as_deref() == Some(v.name.as_str());
                    if ui
                        .selectable_label(picked, format!("View: {}", v.name))
                        .clicked()
                    {
                        self.link_page = Some(v.page_id);
                        self.link_region = None;
                        self.link_view = Some(v.name.clone());
                    }
                }
            });
        if ui
            .button("Use current view as target")
            .on_hover_text("Zoom to the detail you want, press this, then draw the link box on the source sheet")
            .clicked()
        {
            if let (Some(p), Some(view)) = (doc.pages.get(viewer.page), self.view_rect.get()) {
                self.link_page = Some(p.id);
                self.link_region = Some(links::visible_region(viewer, view));
                self.link_view = None;
            }
        }
        if self.link_page.is_some() {
            ui.label(if self.link_view.is_some() {
                "New links open the named view."
            } else if self.link_region.is_some() {
                "New links zoom to the captured region."
            } else {
                "New links fit the whole target page."
            });
        }
        if let Some(n) = &self.note {
            ui.colored_label(Color32::from_rgb(200, 60, 40), n);
        }
        if let Some(id) = self.selected_link {
            ui.horizontal(|ui| {
                if ui.button("Delete selected link").clicked() {
                    doc.delete_link(id);
                    self.selected_link = None;
                }
                if let Some(link) = doc.markup.links.iter().find(|l| l.id == id).cloned() {
                    if ui.button("Show target").clicked() {
                        if let Some(view) = self.view_rect.get() {
                            links::show_target(viewer, doc, view, &link);
                        }
                    }
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::tests::{filled, pt};

    fn line(page_id: Id) -> Annotation {
        Annotation {
            id: 0,
            page_id,
            kind: AnnotKind::Dimension,
            a: pt(0.0, 0.0),
            b: pt(72.0, 0.0),
            color: ANNOT_COLOR,
        }
    }

    /// OST-08-001: adding and deleting annotations is undoable.
    #[test]
    fn annotations_undo_and_delete() {
        let mut d = filled();
        let page = d.pages[0].id;
        let a = d.add_annotation(line(page));
        let b = d.add_annotation(line(page));
        assert_ne!(a, b);
        assert!(d.delete_annotation(a));
        assert!(!d.delete_annotation(a));
        assert_eq!(d.markup.annotations.len(), 1);
        d.undo();
        assert_eq!(d.markup.annotations.len(), 2);
        d.undo();
        d.undo();
        assert!(d.markup.annotations.is_empty());
        d.redo();
        assert_eq!(d.markup.annotations.len(), 1);
    }

    /// OST-08-001: annotations never change takeoff totals.
    #[test]
    fn annotations_never_count() {
        let mut d = filled();
        let before = d.summary();
        d.add_annotation(line(d.pages[0].id));
        let after = d.summary();
        assert_eq!(before.len(), after.len());
        for (x, y) in before.iter().zip(&after) {
            assert_eq!(x.qty, y.qty);
        }
    }

    /// OST-08-044: legend switch and position are undoable; rows list used conditions.
    #[test]
    fn legend_switch_and_move() {
        let mut d = filled();
        let page = d.pages[0].id;
        d.set_legend_visible(true);
        d.move_legend(page, pt(5.0, 6.0));
        assert_eq!(d.markup.legend.positions[&page], pt(5.0, 6.0));
        let rows = legend_rows(&d.conditions, &d.takeoffs, page);
        assert!(!rows.is_empty());
        assert!(rows.windows(2).all(|w| w[0].number <= w[1].number));
        d.undo();
        d.undo();
        assert!(!d.markup.legend.visible);
    }

    /// OST-08-030: a view saved under an existing name replaces it; delete removes it.
    #[test]
    fn named_views_replace_and_delete() {
        let mut d = filled();
        let page = d.pages[0].id;
        let v = |z: f32| NamedView {
            name: "Lobby".into(),
            page_id: page,
            zoom: z,
            offset: [1.0, 2.0],
        };
        d.save_view(v(1.0));
        d.save_view(v(2.0));
        assert_eq!(d.markup.views.len(), 1);
        assert_eq!(d.markup.views[0].zoom, 2.0);
        assert!(d.delete_view("Lobby"));
        assert!(!d.delete_view("Lobby"));
    }

    /// OST-08-001 to OST-08-060: markup survives save and reopen.
    #[test]
    fn markup_round_trips_in_project_file() {
        let path = std::env::temp_dir().join("opentakeoff_markup_round_trip.reaproj");
        let _ = std::fs::remove_file(&path);
        let mut d = filled();
        let page = d.pages[0].id;
        d.add_annotation(line(page));
        d.add_annotation(Annotation {
            kind: AnnotKind::Text("Verify in field".into()),
            ..line(page)
        });
        d.set_legend_visible(true);
        d.move_legend(page, pt(30.0, 40.0));
        d.save_view(NamedView {
            name: "Stair 2".into(),
            page_id: page,
            zoom: 1.5,
            offset: [10.0, -20.0],
        });
        crate::project::save(&mut d, &path, None).unwrap();
        let r = crate::project::open_reaproj(&path).unwrap();
        assert_eq!(r.markup, d.markup);
        let _ = std::fs::remove_file(&path);
    }

    /// A project saved before markup existed opens with none.
    #[test]
    fn old_project_opens_without_markup() {
        let path = std::env::temp_dir().join("opentakeoff_no_markup.reaproj");
        let _ = std::fs::remove_file(&path);
        let mut d = filled();
        crate::project::save(&mut d, &path, None).unwrap();
        let r = crate::project::open_reaproj(&path).unwrap();
        assert_eq!(r.markup, rea_core::annotations::Markup::default());
        let _ = std::fs::remove_file(&path);
    }
}
