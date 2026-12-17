//! Overlay and revision controls: pick an overlay page, turn it on or off, start the
//! two-point align tool, replace the sheet with another page through the overlay
//! alignment, and the revision quantity delta window. OST-11-049 to OST-11-063.

use eframe::egui;
use rea_core::revisions::{DeltaKind, Similarity};

use crate::doc::{DeltaRow, Doc};
use crate::tools::{Tool, Tools};

/// Quantities within this of each other count as unchanged in the delta window.
const DELTA_TOLERANCE: f64 = 1e-6;

pub struct RevisionsUi {
    /// Page index the delta window compares the current page against.
    compare: Option<usize>,
    show_delta: bool,
    /// Overlay drawn as a compare composite (this page only red, overlay only green,
    /// common gray); off falls back to the plain blue tint over the page.
    pub compare_colors: bool,
    pub message: Option<String>,
}

impl Default for RevisionsUi {
    fn default() -> Self {
        RevisionsUi {
            compare: None,
            show_delta: false,
            compare_colors: true,
            message: None,
        }
    }
}

fn label(doc: &Doc, i: usize) -> String {
    doc.pages
        .get(i)
        .map_or_else(String::new, |p| format!("{} {}", p.sheet_no, p.sheet_name))
}

impl RevisionsUi {
    /// Toolbar controls for the current page.
    pub fn controls(&mut self, ui: &mut egui::Ui, doc: &mut Doc, tools: &mut Tools, page: usize) {
        let current = doc.overlay(page).copied();
        let over_index = current.and_then(|o| doc.pages.iter().position(|p| p.id == o.page_id));
        let mut picked = None;
        egui::ComboBox::from_id_salt("overlay")
            .selected_text(over_index.map_or("Overlay: none".into(), |i| {
                format!("Overlay: {}", label(doc, i))
            }))
            .show_ui(ui, |ui| {
                if ui.selectable_label(over_index.is_none(), "None").clicked() {
                    picked = Some(None);
                }
                for i in (0..doc.pages.len()).filter(|&i| i != page) {
                    if ui
                        .selectable_label(over_index == Some(i), label(doc, i))
                        .clicked()
                    {
                        picked = Some(Some(i));
                    }
                }
            });
        match picked {
            Some(None) => doc.clear_overlay(page),
            Some(Some(i)) => {
                if let Err(e) = doc.set_overlay(page, i) {
                    self.message = Some(e);
                }
            }
            None => {}
        }
        let Some(o) = doc.overlay(page).copied() else {
            return;
        };
        let mut visible = o.visible;
        if ui.checkbox(&mut visible, "Show").changed() {
            doc.set_overlay_visible(page, visible);
        }
        ui.checkbox(&mut self.compare_colors, "Compare colors")
            .on_hover_text(
                "Red: only on this page. Green: only on the overlay. Gray: on both. \
                 Off shows the overlay as a blue tint over the page.",
            );
        if ui
            .selectable_label(tools.tool == Tool::AlignOverlay, "Align")
            .on_hover_text("Click two points on the overlay, then the same two on the page")
            .clicked()
        {
            tools.set(Tool::AlignOverlay);
        }
        if ui
            .button("Replace sheet")
            .on_hover_text("Move this page's takeoff onto the overlay page, through the alignment")
            .clicked()
        {
            self.replace(doc, page, &o.align, o.page_id);
        }
        if ui.button("Compare").clicked() {
            self.compare = doc.pages.iter().position(|p| p.id == o.page_id);
            self.show_delta = true;
        }
    }

    /// The alignment maps overlay points onto this page, so this page's takeoff goes to the
    /// overlay page through its inverse.
    fn replace(
        &mut self,
        doc: &mut Doc,
        page: usize,
        align: &Similarity,
        new_id: rea_core::model::Id,
    ) {
        let Some(new) = doc.pages.iter().position(|p| p.id == new_id) else {
            return;
        };
        let Some(to_new) = align.inverse() else {
            self.message = Some("The overlay alignment cannot be inverted.".into());
            return;
        };
        self.message = Some(match doc.replace_sheet(page, new, &to_new) {
            Ok(r) => format!(
                "Moved {} takeoffs to {}: {} partly off the page, {} off the page.",
                r.moved,
                label(doc, new),
                r.partly_outside,
                r.outside
            ),
            Err(e) => e,
        });
    }

    /// The revision delta window: current page (before) against the compare page (after).
    pub fn window(&mut self, ctx: &egui::Context, doc: &Doc, page: usize) {
        if !self.show_delta {
            return;
        }
        let Some(after) = self.compare else {
            return;
        };
        let mut open = true;
        egui::Window::new("Revision delta")
            .open(&mut open)
            .show(ctx, |ui| {
                ui.label(format!("{}  to  {}", label(doc, page), label(doc, after)));
                match doc.revision_delta(page, after, DELTA_TOLERANCE) {
                    Err(e) => {
                        ui.label(e);
                    }
                    Ok(rows) if rows.is_empty() => {
                        ui.label("No quantity changes.");
                    }
                    Ok(rows) => delta_grid(ui, &rows),
                }
            });
        self.show_delta = open;
    }
}

fn delta_grid(ui: &mut egui::Ui, rows: &[DeltaRow]) {
    egui::Grid::new("delta").striped(true).show(ui, |ui| {
        for h in ["#", "Condition", "Change", "Before", "After", "Delta"] {
            ui.strong(h);
        }
        ui.end_row();
        for r in rows {
            ui.label(r.number.to_string());
            ui.label(&r.name);
            ui.label(match r.kind {
                DeltaKind::Added => "Added",
                DeltaKind::Removed => "Removed",
                DeltaKind::Changed => "Changed",
            });
            ui.label(format!("{:.2} {}", r.before, r.unit));
            ui.label(format!("{:.2} {}", r.after, r.unit));
            ui.label(format!("{:+.2} {}", r.delta, r.unit));
            ui.end_row();
        }
    });
}
