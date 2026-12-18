//! Typical groups list in the Summary panel (OST-10-019 to OST-10-047): make a group from
//! the selection, arm the Place typical marker tool, rename and delete groups, and set or
//! delete each marker's count. Every change is one undoable `Doc` edit.

use eframe::egui::{self, Color32};
use rea_core::model::Id;

use crate::doc::Doc;
use crate::tools::{Tool, Tools};

#[derive(Default)]
pub struct TypicalUi {
    /// The group being renamed and the name typed so far.
    renaming: Option<(Id, String)>,
    /// Shown under the list until the next action.
    message: Option<String>,
}

impl TypicalUi {
    /// The collapsible list. `page` is the page index shown in the viewer.
    pub fn show(&mut self, ui: &mut egui::Ui, doc: &mut Doc, tools: &mut Tools, page: usize) {
        let n = doc.typicals.groups.len();
        egui::CollapsingHeader::new(format!("Typical groups ({n})"))
            .id_salt("typical_groups")
            .show(ui, |ui| {
                if ui
                    .button("Make typical group from selection")
                    .on_hover_text(
                        "The selected takeoff counts once where drawn, plus once per marker",
                    )
                    .clicked()
                {
                    let ids = tools.selected_ids(doc, page);
                    self.message = doc.make_typical_group(&ids, "").err();
                }
                let groups: Vec<(Id, String, usize)> = doc
                    .typicals
                    .groups
                    .iter()
                    .map(|g| (g.id, g.name.clone(), g.takeoffs.len()))
                    .collect();
                for (id, name, members) in groups {
                    self.group_row(ui, doc, tools, id, &name, members);
                }
                if let Some(m) = &self.message {
                    ui.colored_label(Color32::from_rgb(220, 60, 40), m);
                }
            });
    }

    fn group_row(
        &mut self,
        ui: &mut egui::Ui,
        doc: &mut Doc,
        tools: &mut Tools,
        id: Id,
        name: &str,
        members: usize,
    ) {
        ui.horizontal(|ui| match &mut self.renaming {
            Some((rid, text)) if *rid == id => {
                let r = ui.text_edit_singleline(text);
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if ui.small_button("OK").clicked() || enter {
                    let text = text.clone();
                    self.message = doc.rename_typical_group(id, &text).err();
                    self.renaming = None;
                } else if ui.small_button("Cancel").clicked() {
                    self.renaming = None;
                }
            }
            _ => {
                ui.strong(name);
                ui.label(format!("({members} takeoffs)"));
                let armed = tools.tool == Tool::PlaceMarker(id);
                if ui
                    .selectable_label(armed, "Place marker")
                    .on_hover_text("Click on a plan to place a copy of this group")
                    .clicked()
                {
                    tools.set(if armed {
                        Tool::Select
                    } else {
                        Tool::PlaceMarker(id)
                    });
                }
                if ui.small_button("Rename").clicked() {
                    self.renaming = Some((id, name.to_string()));
                    self.message = None;
                }
                if ui.small_button("Delete").clicked() {
                    doc.delete_typical_group(id);
                    self.message = None;
                }
            }
        });
        let markers: Vec<(Id, Id, u32)> = doc
            .typicals
            .markers
            .iter()
            .filter(|m| m.group_id == id)
            .map(|m| (m.id, m.page_id, m.count))
            .collect();
        for (mid, page_id, count) in markers {
            let sheet = doc
                .pages
                .iter()
                .find(|p| p.id == page_id)
                .map_or_else(|| "?".to_string(), |p| p.sheet_no.clone());
            ui.horizontal(|ui| {
                ui.add_space(16.0);
                ui.label(format!("Marker on {sheet}  copies:"));
                if ui.small_button("-").clicked() && count > 0 {
                    doc.set_marker_count(mid, count - 1);
                }
                ui.label(count.to_string());
                if ui.small_button("+").clicked() {
                    doc.set_marker_count(mid, count + 1);
                }
                if ui.small_button("Delete").clicked() {
                    doc.delete_typical_marker(mid);
                }
            });
        }
    }
}
