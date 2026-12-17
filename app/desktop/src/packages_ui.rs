//! File > Packages: save picked conditions with their bid lines as a `.reapkg`, and insert
//! a package into the open job (see `crate::packages`).

use std::collections::BTreeSet;

use eframe::egui;
use rea_core::model::Id;

use crate::doc::Doc;
use crate::masters_ui::condition_rows;
use crate::packages::{package_from, Package, PACKAGE_EXTENSION};

/// The "save as package" window.
#[derive(Default)]
pub struct PackagesUi {
    pub open: bool,
    name: String,
    picked: BTreeSet<Id>,
}

impl PackagesUi {
    /// Opens the save window with `current` (the Conditions panel's row) ticked.
    pub fn start_save(&mut self, current: Option<Id>) {
        self.open = true;
        self.picked = current.into_iter().collect();
        if self.name.is_empty() {
            self.name = "Package".into();
        }
    }

    /// Picks a package file and inserts it into `doc` as one undo step.
    pub fn insert(doc: &mut Doc) -> Option<Result<String, String>> {
        let path = rfd::FileDialog::new()
            .add_filter("Package", &[PACKAGE_EXTENSION])
            .pick_file()?;
        Some(
            Package::load(&path)
                .map(|p| doc.insert_package(&p).text())
                .map_err(|e| format!("{}: {e}", path.display())),
        )
    }

    /// Draws the save window. Returns a status message.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        doc: Option<&Doc>,
    ) -> Option<Result<String, String>> {
        if !self.open {
            return None;
        }
        let Some(doc) = doc else {
            self.open = false;
            return None;
        };
        let mut msg = None;
        let mut open = true;
        egui::Window::new("Save conditions as package")
            .open(&mut open)
            .default_width(560.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Package name");
                    ui.text_edit_singleline(&mut self.name);
                });
                ui.label("Conditions to save (their bid lines, items and assemblies go along):");
                let rows = doc.conditions.iter().map(|c| (c.id, c.clone()));
                condition_rows(ui, "package_conditions", rows, &mut self.picked);
                let ok = !self.picked.is_empty() && !self.name.trim().is_empty();
                if ui
                    .add_enabled(ok, egui::Button::new("Save package..."))
                    .clicked()
                {
                    msg = self.save(doc);
                }
            });
        if msg.as_ref().is_some_and(|m| m.is_ok()) {
            open = false;
        }
        self.open = open;
        msg
    }

    fn save(&self, doc: &Doc) -> Option<Result<String, String>> {
        let ids: Vec<Id> = self.picked.iter().copied().collect();
        let pkg = match package_from(
            self.name.trim(),
            &doc.conditions,
            &ids,
            doc.estimate.as_ref(),
        ) {
            Ok(p) => p,
            Err(e) => return Some(Err(e.to_string())),
        };
        let path = rfd::FileDialog::new()
            .add_filter("Package", &[PACKAGE_EXTENSION])
            .set_file_name(format!("{}.{PACKAGE_EXTENSION}", pkg.name))
            .save_file()?;
        Some(
            pkg.save(&path)
                .map(|()| {
                    format!(
                        "Saved package {} ({} condition(s), {} bid condition(s))",
                        path.display(),
                        pkg.conditions.len(),
                        pkg.bid_conditions.len()
                    )
                })
                .map_err(|e| e.to_string()),
        )
    }
}
