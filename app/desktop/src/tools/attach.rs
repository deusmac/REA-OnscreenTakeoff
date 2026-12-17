//! Attach a condition to a takeoff (OST-05-040) and multi-condition takeoff (OST-06-065 to
//! OST-06-070) on the plan. The Doc methods and `rea_core::attachments` hold the rules;
//! this file picks, arms and paints.

use eframe::egui::{self, Color32, Rect, Stroke};
use rea_core::attachments::multi_draw_style;
use rea_core::model::{ConditionStyle, Geometry, Id, Point};

use super::{Tool, Tools};
use crate::conditions_ui::style_name;
use crate::doc::Doc;
use crate::viewer::Viewer;

impl Tools {
    /// How the multi-condition shape is drawn: any area means an area, else a linear,
    /// else counts.
    pub(super) fn multi_style(&self, doc: &Doc) -> Option<ConditionStyle> {
        let styles: Vec<ConditionStyle> = self
            .multi
            .iter()
            .filter_map(|id| doc.condition(*id).map(|c| c.style))
            .collect();
        multi_draw_style(&styles).ok()
    }

    /// Drops deleted conditions from the multi set; under two left, it is a plain draw.
    pub(super) fn prune_multi(&mut self, doc: &Doc) {
        if self.multi.is_empty() {
            return;
        }
        self.multi.retain(|id| doc.condition(*id).is_some());
        if self.multi.len() < 2 {
            let first = self.multi.first().copied();
            self.multi.clear();
            if let Some(id) = first {
                self.tool = Tool::Draw(id);
            }
        } else {
            self.tool = Tool::Draw(self.multi[0]);
        }
    }

    pub(super) fn add_multi(&mut self, doc: &mut Doc, page: usize, points: Vec<Point>) {
        let multi = self.multi.clone();
        match doc.add_multi_takeoff(page, &multi, points) {
            Ok(_) => self.message = None,
            Err(e) => self.message = Some(e),
        }
    }

    /// Ctrl+click in the conditions list: adds or removes `id` from the multi-condition
    /// set, starting from the condition already armed. One condition left is a plain draw.
    pub fn toggle_multi(&mut self, id: Id) {
        let mut set = std::mem::take(&mut self.multi);
        if set.is_empty() {
            if let Tool::Draw(armed) = self.tool {
                set.push(armed);
            }
        }
        if let Some(i) = set.iter().position(|c| *c == id) {
            set.remove(i);
        } else {
            set.push(id);
        }
        match set.first().copied() {
            Some(first) => {
                self.set(Tool::Draw(first));
                if set.len() > 1 {
                    self.multi = set;
                }
            }
            None => self.set(Tool::Select),
        }
    }

    /// Whether `id` is armed for drawing, alone or in the multi set.
    pub fn is_armed(&self, id: Id) -> bool {
        self.tool == Tool::Draw(id) || self.multi.contains(&id)
    }

    /// Status bar text of the draw tool.
    pub fn draw_label(&self, doc: &Doc, id: Id) -> String {
        if self.multi.len() > 1 {
            let style = self.multi_style(doc).map_or("", style_name);
            return format!("Drawing {} conditions as {style}", self.multi.len());
        }
        doc.condition(id)
            .map_or(String::new(), |c| format!("Drawing {}", c.name))
    }

    /// Opens the attach picker for the one selected takeoff (A key or toolbar).
    pub fn open_attach(&mut self, doc: &Doc, page: usize) {
        let ids = self.selected_ids(doc, page);
        match ids.as_slice() {
            [one] if doc.attach_choices(*one).is_empty() => {
                self.message = Some("No condition can attach to that takeoff.".into());
            }
            [one] => {
                self.message = None;
                self.attach_for = Some(*one);
            }
            _ => self.message = Some("Select one takeoff to attach a condition to.".into()),
        }
    }

    /// The attach picker: the conditions whose style may attach; a click attaches it.
    pub fn attach_dialog(&mut self, ctx: &egui::Context, doc: &mut Doc) {
        let Some(parent) = self.attach_for else {
            return;
        };
        if !doc.takeoffs.iter().any(|t| t.id == parent) {
            self.attach_for = None;
            return;
        }
        let choices = doc.attach_choices(parent);
        let (mut picked, mut cancel) = (None, false);
        egui::Window::new("Attach condition")
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                ui.label("Pick the condition to attach to the selected takeoff:");
                egui::ScrollArea::vertical()
                    .max_height(300.0)
                    .show(ui, |ui| {
                        for id in &choices {
                            let Some(c) = doc.condition(*id) else {
                                continue;
                            };
                            let text =
                                format!("{}  {}  ({})", c.number, c.name, style_name(c.style));
                            if ui.selectable_label(false, text).clicked() {
                                picked = Some(*id);
                            }
                        }
                    });
                cancel =
                    ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape));
            });
        if let Some(cid) = picked {
            self.attach_for = None;
            match doc.attach_condition(parent, cid) {
                Ok(child) => {
                    self.message = None;
                    self.selected = Some(child);
                    self.selection = vec![child];
                }
                Err(e) => self.message = Some(e),
            }
        } else if cancel {
            self.attach_for = None;
        }
    }
}

/// A small link marker on each attached child on the page shown: a white dot with a dark
/// ring at the child's first point (OST-05-040).
pub fn paint_attachments(painter: &egui::Painter, viewer: &Viewer, view: Rect, doc: &Doc) {
    let Some(page_id) = doc.pages.get(viewer.page).map(|p| p.id) else {
        return;
    };
    for (child, _) in doc.attachments() {
        let Some(t) = doc
            .takeoffs
            .iter()
            .find(|t| t.id == child && t.page_id == page_id)
        else {
            continue;
        };
        let anchor = match &t.geometry {
            Geometry::Point(p) => Some(*p),
            Geometry::Polyline(v) => v.first().copied(),
            Geometry::Polygon { outer, .. } => outer.first().copied(),
        };
        if let Some(p) = anchor {
            let c = viewer.to_screen(view, p);
            painter.circle_filled(c + egui::vec2(6.0, -6.0), 3.0, Color32::WHITE);
            painter.circle_stroke(
                c + egui::vec2(6.0, -6.0),
                3.0,
                Stroke::new(1.0, Color32::BLACK),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ctrl_click_builds_and_shrinks_the_multi_set() {
        let mut t = Tools::default();
        t.set(Tool::Draw(1));
        t.toggle_multi(2);
        assert_eq!(t.multi, vec![1, 2]);
        assert_eq!(t.tool, Tool::Draw(1));
        assert!(t.is_armed(2));
        t.toggle_multi(1);
        assert!(t.multi.is_empty());
        assert_eq!(t.tool, Tool::Draw(2));
        t.toggle_multi(2);
        assert_eq!(t.tool, Tool::Select);
        // A plain pick ends the multi set.
        t.toggle_multi(3);
        t.toggle_multi(4);
        t.set(Tool::Draw(5));
        assert!(t.multi.is_empty());
    }

    #[test]
    fn multi_draw_makes_one_takeoff_per_condition() {
        let mut d = crate::doc::tests::filled();
        let ids: Vec<Id> = d.conditions.iter().map(|c| c.id).collect();
        let mut t = Tools::default();
        t.set(Tool::Draw(ids[0]));
        t.toggle_multi(ids[1]);
        assert_eq!(t.multi_style(&d), Some(ConditionStyle::Area));
        let before = d.takeoffs.len();
        t.points = vec![
            Point { x: 0.0, y: 0.0 },
            Point { x: 36.0, y: 0.0 },
            Point { x: 36.0, y: 36.0 },
        ];
        t.finish(&mut d, 0);
        assert_eq!(t.message, None);
        assert_eq!(d.takeoffs.len(), before + 2);
        // Too few points for an area: an error in the status bar, nothing added.
        t.points = vec![Point { x: 0.0, y: 0.0 }, Point { x: 9.0, y: 0.0 }];
        t.finish(&mut d, 0);
        assert!(t.message.is_some());
        assert_eq!(d.takeoffs.len(), before + 2);
    }

    #[test]
    fn attach_picker_needs_one_selected_takeoff() {
        let mut d = crate::doc::tests::filled();
        let mut t = Tools::default();
        t.open_attach(&d, 0);
        assert!(t.message.is_some() && t.attach_for.is_none());
        // The area takeoff (second) takes every style: a linear runs its perimeter.
        let area = d.takeoffs[1].id;
        t.selected = Some(area);
        t.open_attach(&d, 0);
        assert_eq!(t.attach_for, Some(area));
        let choices = d.attach_choices(area);
        assert_eq!(
            choices,
            vec![d.conditions[0].id, d.conditions[1].id, d.conditions[2].id]
        );
        let child = d.attach_condition(area, d.conditions[2].id).unwrap();
        assert_eq!(d.attachments().collect::<Vec<_>>(), vec![(child, area)]);
        // Deleting the parent drops the link.
        d.delete_takeoffs(&[area]);
        assert_eq!(d.attachments().count(), 0);
        assert!(d.attached_parent(child).is_none());
    }
}
