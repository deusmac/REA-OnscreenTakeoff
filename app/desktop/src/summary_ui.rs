//! Summary panel: condition totals, optionally grouped by zone (OST-12-009, OST-07-020),
//! the current page's repeat count (OST-10-051), and the zones on the current page with
//! rename and delete (OST-07-015). Totals come from `Doc`.

use eframe::egui::{self, Color32, Vec2};
use rea_core::model::{Id, Point};

use crate::conditions_ui::qty_text;
use crate::doc::Doc;
use crate::quantities::{SummaryRow, ZoneSummaryRow};
use crate::tools::Tools;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum GroupBy {
    #[default]
    None,
    Zone,
}

#[derive(Default)]
pub struct SummaryUi {
    pub group_by: GroupBy,
    /// Zone rows and the `Doc::rev` they were built at.
    zone_rows: Option<(u64, Result<Vec<ZoneSummaryRow>, String>)>,
    /// A drawn zone waiting for its name: page id, ring, name typed so far.
    naming: Option<(Id, Vec<Point>, String)>,
    /// The zone being renamed and the name typed so far.
    renaming: Option<(Id, String)>,
    /// Shown under the zone list until the next zone action.
    zone_message: Option<String>,
    /// Typical groups list (OST-10-019); shown above the grid.
    pub typical: crate::typical_ui::TypicalUi,
}

impl SummaryUi {
    /// The controls and the grid. `page` is the page shown in the viewer.
    pub fn show(&mut self, ui: &mut egui::Ui, doc: &mut Doc, rows: &[SummaryRow], page: usize) {
        ui.horizontal(|ui| {
            ui.label("Group by:");
            egui::ComboBox::from_id_salt("summary_group_by")
                .selected_text(match self.group_by {
                    GroupBy::None => "None",
                    GroupBy::Zone => "Zone",
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.group_by, GroupBy::None, "None");
                    ui.selectable_value(&mut self.group_by, GroupBy::Zone, "Zone");
                });
            if let Some(p) = doc.pages.get(page).map(|p| p.id) {
                repeat_control(ui, doc, p);
            }
        });
        if let Some(p) = doc.pages.get(page).map(|p| p.id) {
            self.zone_list(ui, doc, p);
        }
        ui.separator();
        if self.group_by == GroupBy::Zone && self.zone_rows.as_ref().map(|z| z.0) != Some(doc.rev) {
            self.zone_rows = Some((doc.rev, doc.zone_summary()));
        }
        egui::ScrollArea::vertical().show(ui, |ui| {
            egui::Grid::new("summary_grid")
                .striped(true)
                .num_columns(5)
                .show(ui, |ui| {
                    ui.strong("No.");
                    ui.strong("Condition");
                    ui.strong("Qty 1");
                    ui.strong("Qty 2");
                    ui.strong("Qty 3");
                    ui.end_row();
                    match (self.group_by, &self.zone_rows) {
                        (GroupBy::Zone, Some((_, Err(e)))) => {
                            ui.colored_label(Color32::RED, e);
                            ui.end_row();
                        }
                        (GroupBy::Zone, Some((_, Ok(zr)))) => {
                            let mut last: Option<&str> = None;
                            for z in zr {
                                if last != Some(z.zone.as_str()) {
                                    ui.strong(&z.zone);
                                    ui.end_row();
                                    last = Some(&z.zone);
                                }
                                row_ui(ui, &z.row);
                            }
                        }
                        _ => rows.iter().for_each(|r| row_ui(ui, r)),
                    }
                });
        });
    }
}

impl SummaryUi {
    /// Zones on page id `page`: rename and delete, each one undoable edit (OST-07-015).
    fn zone_list(&mut self, ui: &mut egui::Ui, doc: &mut Doc, page: Id) {
        let zones: Vec<(Id, String)> = doc
            .typicals
            .zones
            .iter()
            .filter(|z| z.page_id == page)
            .map(|z| (z.id, z.name.clone()))
            .collect();
        if zones.is_empty() {
            return;
        }
        egui::CollapsingHeader::new(format!("Zones on this page ({})", zones.len()))
            .id_salt("zones_on_page")
            .show(ui, |ui| {
                for (id, name) in zones {
                    ui.horizontal(|ui| match &mut self.renaming {
                        Some((rid, text)) if *rid == id => {
                            let r = ui.text_edit_singleline(text);
                            let enter =
                                r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                            if ui.small_button("OK").clicked() || enter {
                                let text = text.clone();
                                self.zone_message = doc.rename_zone(id, &text).err();
                                self.renaming = None;
                            } else if ui.small_button("Cancel").clicked() {
                                self.renaming = None;
                            }
                        }
                        _ => {
                            ui.label(&name);
                            if ui.small_button("Rename").clicked() {
                                self.renaming = Some((id, name.clone()));
                                self.zone_message = None;
                            }
                            if ui.small_button("Delete").clicked() {
                                doc.delete_zone(id);
                                self.zone_message = None;
                            }
                        }
                    });
                }
                if let Some(m) = &self.zone_message {
                    ui.colored_label(Color32::from_rgb(220, 60, 40), m);
                }
            });
    }

    /// Asks for the name of a zone just drawn (default "Zone N") and adds it. A ring that
    /// `Doc::add_zone` refuses (crossing itself, overlapping) puts the reason in the status bar.
    pub fn zone_dialog(&mut self, ctx: &egui::Context, doc: &mut Doc, tools: &mut Tools) {
        if let Some((page, ring)) = tools.zone_drawn.take() {
            self.naming = Some((page, ring, doc.next_zone_name()));
        }
        let Some((page, _, name)) = &mut self.naming else {
            return;
        };
        let page = *page;
        let (mut ok, mut cancel) = (false, false);
        egui::Window::new("Name zone")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.label("Zone name");
                let r = ui.text_edit_singleline(name);
                r.request_focus();
                ok = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                ui.horizontal(|ui| {
                    ok |= ui.button("OK").clicked();
                    cancel = ui.button("Cancel").clicked()
                        || ui.input(|i| i.key_pressed(egui::Key::Escape));
                });
            });
        if ok {
            if let Some((_, ring, name)) = self.naming.take() {
                tools.message = doc.add_zone(page, &name, ring).err();
            }
        } else if cancel {
            self.naming = None;
        }
    }
}

/// Repeats of the current page: each step is one undoable edit.
fn repeat_control(ui: &mut egui::Ui, doc: &mut Doc, page: Id) {
    let n = doc.typicals.page_repeats.get(&page).copied().unwrap_or(1);
    ui.label("Page repeats:");
    if ui.small_button("-").clicked() && n > 1 {
        doc.set_page_repeat(page, n - 1);
    }
    ui.label(n.to_string())
        .on_hover_text("How many times this page counts in the totals");
    if ui.small_button("+").clicked() {
        doc.set_page_repeat(page, n + 1);
    }
}

fn row_ui(ui: &mut egui::Ui, r: &SummaryRow) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(10.0), egui::Sense::hover());
        let [cr, cg, cb] = r.color;
        ui.painter()
            .rect_filled(rect, 2.0, Color32::from_rgb(cr, cg, cb));
        ui.label(r.number.to_string());
    });
    ui.label(&r.name);
    for q in r.qty {
        ui.label(qty_text(q));
    }
    ui.end_row();
}
