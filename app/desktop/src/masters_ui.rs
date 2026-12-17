//! Masters window: open or save a master library file, pick master conditions to add to
//! the project, pick project conditions to save to the master, and move the bid library
//! (items, assemblies, payroll classes, markups) either way. Logic in `masters.rs`.

use std::collections::BTreeSet;
use std::path::PathBuf;

use eframe::egui;
use rea_core::model::{Condition, ConditionStyle, Id};

use crate::doc::Doc;
use crate::masters::{self, Duplicates, Master, MASTER_EXTENSION};

#[derive(Default)]
pub struct MastersUi {
    pub open: bool,
    master: Option<Master>,
    path: Option<PathBuf>,
    /// Changed since opened or saved.
    modified: bool,
    /// Picked master conditions, by index into `master.conditions`.
    picked_master: BTreeSet<usize>,
    /// Picked project conditions, by id.
    picked_project: BTreeSet<Id>,
    dup: Duplicates,
    /// Last report, shown in the window until the next action.
    report: Option<String>,
}

/// What the window did this frame, for the App.
pub struct Outcome {
    /// Status line: info or error.
    pub message: Result<String, String>,
    /// The project's estimate changed, so the Bid window must show the new one.
    pub estimate_changed: bool,
}

fn style_name(s: ConditionStyle) -> &'static str {
    match s {
        ConditionStyle::Linear => "Linear",
        ConditionStyle::Area => "Area",
        ConditionStyle::Count => "Count",
    }
}

/// One checkbox row per condition.
pub(crate) fn condition_rows<K: Ord + Copy>(
    ui: &mut egui::Ui,
    id: &str,
    rows: impl Iterator<Item = (K, Condition)>,
    picked: &mut BTreeSet<K>,
) {
    egui::ScrollArea::vertical()
        .id_salt(id)
        .max_height(300.0)
        .show(ui, |ui| {
            egui::Grid::new(id).striped(true).show(ui, |ui| {
                for h in ["", "#", "Name", "Style", "Type", "Height"] {
                    ui.strong(h);
                }
                ui.end_row();
                for (k, c) in rows {
                    let mut on = picked.contains(&k);
                    if ui.checkbox(&mut on, "").changed() {
                        if on {
                            picked.insert(k);
                        } else {
                            picked.remove(&k);
                        }
                    }
                    ui.label(c.number.to_string());
                    ui.horizontal(|ui| {
                        let [r, g, b] = c.color;
                        let (rect, _) =
                            ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
                        ui.painter()
                            .rect_filled(rect, 1.0, egui::Color32::from_rgb(r, g, b));
                        ui.label(&c.name);
                    });
                    ui.label(style_name(c.style));
                    ui.label(&c.ctype);
                    ui.label(format!("{:.0}", c.height));
                    ui.end_row();
                }
            });
        });
}

impl MastersUi {
    fn new_master(&mut self) {
        self.master = Some(Master::new("Company master"));
        self.path = None;
        self.modified = true;
        self.picked_master.clear();
    }

    fn open_file(&mut self) -> Option<Result<String, String>> {
        let p = rfd::FileDialog::new()
            .add_filter("Master library", &[MASTER_EXTENSION])
            .pick_file()?;
        Some(match Master::load(&p) {
            Ok(m) => {
                let msg = format!(
                    "Opened master {} ({} conditions)",
                    m.name,
                    m.conditions.len()
                );
                self.master = Some(m);
                self.path = Some(p);
                self.modified = false;
                self.picked_master.clear();
                Ok(msg)
            }
            Err(e) => Err(e.to_string()),
        })
    }

    fn save_file(&mut self, save_as: bool) -> Option<Result<String, String>> {
        let m = self.master.as_ref()?;
        let path = match (&self.path, save_as) {
            (Some(p), false) => p.clone(),
            _ => rfd::FileDialog::new()
                .add_filter("Master library", &[MASTER_EXTENSION])
                .set_file_name(format!("{}.{MASTER_EXTENSION}", m.name))
                .save_file()?,
        };
        Some(match m.save(&path) {
            Ok(()) => {
                let msg = format!("Saved master to {}", path.display());
                self.path = Some(path);
                self.modified = false;
                Ok(msg)
            }
            Err(e) => Err(e.to_string()),
        })
    }

    /// Shows the window. `doc` is the open project, if any.
    pub fn show(&mut self, ctx: &egui::Context, mut doc: Option<&mut Doc>) -> Option<Outcome> {
        if !self.open {
            return None;
        }
        let mut out: Option<Outcome> = None;
        let mut say = |message: Result<String, String>, estimate_changed: bool| {
            out = Some(Outcome {
                message,
                estimate_changed,
            });
        };
        let mut open = true;
        egui::Window::new("Masters")
            .open(&mut open)
            .default_width(820.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if ui.button("New master").clicked() {
                        self.new_master();
                    }
                    if ui.button("Open...").clicked() {
                        if let Some(m) = self.open_file() {
                            say(m, false);
                        }
                    }
                    let has = self.master.is_some();
                    if ui.add_enabled(has, egui::Button::new("Save")).clicked() {
                        if let Some(m) = self.save_file(false) {
                            say(m, false);
                        }
                    }
                    if ui
                        .add_enabled(has, egui::Button::new("Save As..."))
                        .clicked()
                    {
                        if let Some(m) = self.save_file(true) {
                            say(m, false);
                        }
                    }
                    if let Some(m) = &mut self.master {
                        ui.separator();
                        ui.label("Name");
                        if ui.text_edit_singleline(&mut m.name).changed() {
                            self.modified = true;
                        }
                        if self.modified {
                            ui.label("(unsaved)");
                        }
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Same condition number:");
                    ui.radio_value(&mut self.dup, Duplicates::Skip, "Skip");
                    ui.radio_value(&mut self.dup, Duplicates::Renumber, "Next free number");
                    ui.radio_value(&mut self.dup, Duplicates::Replace, "Replace settings")
                        .on_hover_text(
                            "Overwrite the existing condition's settings, keeping its takeoff. \
                             Only when both have the same style.",
                        );
                });
                ui.separator();
                let Some(master) = self.master.as_mut() else {
                    ui.label("Open a master file or start a new one.");
                    return;
                };
                ui.columns(2, |cols| {
                    let ui = &mut cols[0];
                    ui.strong(format!("Master conditions ({})", master.conditions.len()));
                    ui.horizontal(|ui| {
                        if ui.small_button("All").clicked() {
                            self.picked_master = (0..master.conditions.len()).collect();
                        }
                        if ui.small_button("None").clicked() {
                            self.picked_master.clear();
                        }
                    });
                    condition_rows(
                        ui,
                        "master_conditions",
                        master.conditions.iter().cloned().enumerate(),
                        &mut self.picked_master,
                    );
                    let can = doc.is_some() && !self.picked_master.is_empty();
                    if ui
                        .add_enabled(can, egui::Button::new("Add to project"))
                        .clicked()
                    {
                        if let Some(d) = doc.as_deref_mut() {
                            let sel: Vec<usize> = self.picked_master.iter().copied().collect();
                            match d.import_master_conditions(master, &sel, self.dup) {
                                Ok(r) => {
                                    say(Ok(format!("Added to project: {}", r.text())), false);
                                    self.report = Some(r.text());
                                }
                                Err(e) => say(Err(e), false),
                            }
                        }
                    }

                    let ui = &mut cols[1];
                    let Some(d) = doc.as_deref_mut() else {
                        ui.label("Open a project to move conditions to or from the master.");
                        return;
                    };
                    ui.strong(format!("Project conditions ({})", d.conditions.len()));
                    ui.horizontal(|ui| {
                        if ui.small_button("All").clicked() {
                            self.picked_project = d.conditions.iter().map(|c| c.id).collect();
                        }
                        if ui.small_button("None").clicked() {
                            self.picked_project.clear();
                        }
                    });
                    self.picked_project
                        .retain(|id| d.conditions.iter().any(|c| c.id == *id));
                    condition_rows(
                        ui,
                        "project_conditions",
                        d.conditions.iter().map(|c| (c.id, c.clone())),
                        &mut self.picked_project,
                    );
                    if ui
                        .add_enabled(
                            !self.picked_project.is_empty(),
                            egui::Button::new("Save selected project conditions to master"),
                        )
                        .clicked()
                    {
                        let ids: Vec<Id> = self.picked_project.iter().copied().collect();
                        match masters::export_conditions(master, &d.conditions, &ids, self.dup) {
                            Ok(r) => {
                                if r.changed() {
                                    self.modified = true;
                                    self.picked_master.clear();
                                }
                                say(Ok(format!("Saved to master: {}", r.text())), false);
                                self.report = Some(r.text());
                            }
                            Err(e) => say(Err(e.to_string()), false),
                        }
                    }
                });
                ui.separator();
                ui.strong("Bid library");
                match &master.library {
                    Some(l) => ui.label(format!(
                        "{} item(s), {} assembly(ies), {} payroll class(es), {} section markup(s), {} additional markup row(s)",
                        l.items.len(),
                        l.assemblies.len(),
                        l.payroll.len(),
                        l.sections.len(),
                        l.additional.len()
                    )),
                    None => ui.label("This master has no bid library yet."),
                };
                ui.horizontal(|ui| {
                    let d = doc.as_deref_mut();
                    let has_doc = d.is_some();
                    let has_est = d.as_ref().is_some_and(|d| d.estimate.is_some());
                    let fresh = d
                        .as_ref()
                        .is_some_and(|d| d.conditions.is_empty() && d.estimate.is_none());
                    if ui
                        .add_enabled(
                            has_doc && master.library.is_some(),
                            egui::Button::new("Add bid library to project"),
                        )
                        .on_hover_text("Existing items, assemblies and payroll classes are kept")
                        .clicked()
                    {
                        if let Some(d) = doc.as_deref_mut() {
                            if let Some(r) = d.import_master_library(master) {
                                say(Ok(r.text()), true);
                                self.report = Some(r.text());
                            }
                        }
                    }
                    if ui
                        .add_enabled(has_est, egui::Button::new("Save project bid library to master"))
                        .on_hover_text("Items, assemblies, payroll classes and markups; the job's own conditions stay in the project")
                        .clicked()
                    {
                        if let Some(est) = doc.as_deref().and_then(|d| d.estimate.as_ref()) {
                            let r = masters::export_library(master, est);
                            self.modified = true;
                            say(Ok(r.text()), false);
                            self.report = Some(r.text());
                        }
                    }
                    if ui
                        .add_enabled(fresh, egui::Button::new("Start project from master"))
                        .on_hover_text(
                            "For a new project with no conditions: take every master condition \
                             with its number, and the bid library",
                        )
                        .clicked()
                    {
                        if let Some(d) = doc {
                            say(d.start_from_master(master), true);
                        }
                    }
                });
                if let Some(r) = &self.report {
                    ui.separator();
                    egui::ScrollArea::vertical()
                        .id_salt("master_report")
                        .max_height(120.0)
                        .show(ui, |ui| ui.label(r));
                }
            });
        self.open = open;
        out
    }
}
