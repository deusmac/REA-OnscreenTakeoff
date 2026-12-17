//! Summary panel: condition totals, optionally grouped by zone (OST-12-009, OST-07-020),
//! and the current page's repeat count (OST-10-051). Totals come from `Doc`.

use eframe::egui::{self, Color32, Vec2};
use rea_core::model::Id;

use crate::conditions_ui::qty_text;
use crate::doc::Doc;
use crate::quantities::{SummaryRow, ZoneSummaryRow};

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
