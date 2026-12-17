//! Typical group markers on the plan (OST-10-038 to OST-10-043): the Place typical marker
//! tool and the marker symbols. The Doc methods in `doc/typical_groups.rs` hold the data;
//! `rea_core::rollup` holds the totals rule.

use eframe::egui::{self, Align2, Color32, FontId, Rect, Stroke};
use rea_core::model::{Id, Point};

use super::{Keys, Tool, Tools};
use crate::doc::Doc;
use crate::viewer::Viewer;

impl Tools {
    /// Place typical marker: each click places one marker of `group` on the page shown,
    /// the tool stays armed for the next; Esc ends it.
    pub(super) fn handle_marker(
        &mut self,
        doc: &mut Doc,
        page: usize,
        click: Option<Point>,
        keys: Keys,
        group: Id,
    ) {
        if !doc.typicals.groups.iter().any(|g| g.id == group) {
            self.set(Tool::Select); // the group was deleted
            return;
        }
        if let Some(p) = click {
            self.message = doc.place_typical_marker(group, page, p).err();
        }
        if keys.escape {
            self.set(Tool::Select);
        }
    }

    /// Status bar text of the marker tool.
    pub fn marker_label(&self, doc: &Doc, group: Id) -> String {
        doc.typicals
            .groups
            .iter()
            .find(|g| g.id == group)
            .map_or(String::new(), |g| {
                format!("Place typical marker: {} (Esc to stop)", g.name)
            })
    }
}

/// Each typical marker on the page shown: a diamond with the group name and, when it stands
/// for more than one copy, its count.
pub fn paint_typical_markers(painter: &egui::Painter, viewer: &Viewer, view: Rect, doc: &Doc) {
    let Some(page_id) = doc.pages.get(viewer.page).map(|p| p.id) else {
        return;
    };
    let color = Color32::from_rgb(140, 60, 200);
    for m in doc.typicals.markers.iter().filter(|m| m.page_id == page_id) {
        let Some(g) = doc.typicals.groups.iter().find(|g| g.id == m.group_id) else {
            continue;
        };
        let c = viewer.to_screen(view, m.at);
        let r = 7.0;
        let diamond = vec![
            c + egui::vec2(0.0, -r),
            c + egui::vec2(r, 0.0),
            c + egui::vec2(0.0, r),
            c + egui::vec2(-r, 0.0),
        ];
        painter.add(egui::Shape::convex_polygon(
            diamond,
            color.gamma_multiply(0.35),
            Stroke::new(1.5, color),
        ));
        let text = if m.count == 1 {
            g.name.clone()
        } else {
            format!("{} x{}", g.name, m.count)
        };
        painter.text(
            c + egui::vec2(r + 3.0, 0.0),
            Align2::LEFT_CENTER,
            text,
            FontId::proportional(12.0),
            color,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marker_tool_places_and_stops() {
        let mut d = crate::doc::tests::filled();
        let lin = d.takeoffs[0].id;
        let g = d.make_typical_group(&[lin], "Unit A").unwrap();
        let mut t = Tools::default();
        t.set(Tool::PlaceMarker(g));
        let p = Point { x: 300.0, y: 200.0 };
        t.handle_marker(&mut d, 0, Some(p), Keys::default(), g);
        assert_eq!(d.typicals.markers.len(), 1);
        assert_eq!(d.typicals.markers[0].at, p);
        assert_eq!(t.tool, Tool::PlaceMarker(g));
        assert!(t.marker_label(&d, g).contains("Unit A"));
        let esc = Keys {
            escape: true,
            ..Keys::default()
        };
        t.handle_marker(&mut d, 0, None, esc, g);
        assert_eq!(t.tool, Tool::Select);
        // A deleted group disarms the tool.
        t.set(Tool::PlaceMarker(g));
        d.delete_typical_group(g);
        t.handle_marker(&mut d, 0, Some(p), Keys::default(), g);
        assert_eq!(t.tool, Tool::Select);
    }
}
