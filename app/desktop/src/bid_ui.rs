//! Bid window: shows the open project's estimate, imports and exports it as JSON, pulls
//! Condition quantities from the open takeoff (QB-06-019 to QB-06-039), shows the priced
//! result and exports it to Excel. Pricing lives in `rea-bid`; this file only maps desktop
//! rows to `TakeoffQty` and draws.

use std::path::{Path, PathBuf};

use eframe::egui;
use rea_bid::takeoff::{sync, SyncReport, TakeoffQty};
use rea_bid::{Category, Estimate, ImportReport, Priced, Uom};
use rea_core::model::Id;

use crate::bid_edit::merge_library;
use crate::bid_tabs::{self, EditState, Tab};
use crate::doc::Doc;
use crate::quantities::SummaryRow;

/// Estimate file extension (plain JSON written by `Estimate::to_json`).
const EXT: &str = "json";

/// Maps a Summary display unit (`rea_core::ost_totals::display_unit`) to a bid unit.
/// `None` for a unit the bid side does not know.
pub fn uom_of(unit: &str) -> Option<Uom> {
    let u = match unit.trim().to_ascii_uppercase().as_str() {
        "EA" => Uom::EA,
        "IN" => Uom::IN,
        "LF" => Uom::LF,
        "LY" => Uom::LY,
        "IN2" => Uom::IN2,
        "SF" => Uom::SF,
        "SY" => Uom::SY,
        "SQ" => Uom::SQ,
        "CF" => Uom::CF,
        "CY" => Uom::CY,
        "MM" => Uom::MM,
        "M" => Uom::M,
        "MM2" => Uom::MM2,
        "M2" => Uom::M2,
        "MM3" => Uom::MM3,
        "M3" => Uom::M3,
        _ => return None,
    };
    Some(u)
}

/// Summary rows to bid takeoff quantities, matched by Condition number (QB-06-019).
/// `height_in` gives a Condition's height in inches; the bid wants feet. An unused result
/// slot becomes 0 with no unit.
pub fn takeoff_qtys(rows: &[SummaryRow], height_in: impl Fn(Id) -> f64) -> Vec<TakeoffQty> {
    rows.iter()
        .map(|r| TakeoffQty {
            number: r.number,
            name: r.name.clone(),
            quantities: r.qty.map(|q| q.map_or(0.0, |(v, _)| v)),
            uoms: r.qty.map(|q| q.and_then(|(_, u)| uom_of(u))),
            height: height_in(r.id) / 12.0,
        })
        .collect()
}

/// Status line for a sync.
pub fn sync_text(r: &SyncReport) -> String {
    format!(
        "Pulled quantities: {} updated, {} added, {} orphaned",
        r.updated.len(),
        r.added.len(),
        r.orphaned.len()
    )
}

/// Dollars with thousands separators and two decimals: `1,234.50`, `-12.00`.
pub fn money(v: f64) -> String {
    let s = format!("{:.2}", v.abs());
    let (whole, frac) = s.split_once('.').unwrap_or((&s, "00"));
    let mut out = String::new();
    for (i, ch) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    let sign = if v < 0.0 && s != "0.00" { "-" } else { "" };
    format!("{sign}{out}.{frac}")
}

/// Suggested workbook name for a bid export.
pub fn export_name(est: &str) -> String {
    let clean: String = est
        .chars()
        .map(|c| {
            if c.is_control() || "\\/:*?\"<>|".contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let clean = clean.trim();
    if clean.is_empty() {
        "Bid.xlsx".into()
    } else {
        format!("{clean} Bid.xlsx")
    }
}

/// How a QuickBid package lands in the Bid window.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum QbpMode {
    /// The package becomes the estimate.
    #[default]
    Replace,
    /// Only its items, assemblies and payroll classes join the open estimate (QB-01-044).
    Merge,
}

/// Puts a converted package into `target` by `mode` and returns the status line. Merge
/// with nothing open behaves as Replace.
pub fn apply_import(target: &mut Option<Estimate>, source: Estimate, mode: QbpMode) -> String {
    match (target.as_mut(), mode) {
        (Some(t), QbpMode::Merge) => merge_library(t, &source).text(),
        _ => {
            let msg = format!(
                "Imported {} with {} item(s) and {} Condition(s)",
                source.name,
                source.items.len(),
                source.conditions.len()
            );
            *target = Some(source);
            msg
        }
    }
}

/// Lines for the Import report section: skipped rows with reasons, gaps, unread tables.
pub fn report_lines(r: &ImportReport) -> Vec<String> {
    let skipped = r
        .skipped
        .iter()
        .map(|s| format!("Skipped {} {}: {}", s.table, s.uid, s.reason));
    let gaps = r.gaps.iter().map(|g| format!("Not mapped: {g}"));
    let unread = r
        .unread_tables
        .iter()
        .map(|t| format!("Table not read: {t}"));
    skipped.chain(gaps).chain(unread).collect()
}

/// Window state. The estimate belongs to the open project (`Doc::estimate`, saved in the
/// `.reaproj`); the App copies it in on project open with `adopt` and copies changes back
/// when `take_changed` says so. JSON files are import and export only.
#[derive(Default)]
pub struct BidUi {
    pub open: bool,
    estimate: Option<Estimate>,
    /// JSON file last imported from or exported to.
    path: Option<PathBuf>,
    priced: Option<Result<Priced, String>>,
    skip_zero: bool,
    /// Changed since the last JSON import or export.
    modified: bool,
    /// Changed since the App last copied the estimate into the project.
    changed: bool,
    /// The estimate as of the last undo step; edits since then are one pending step.
    base: Option<Estimate>,
    /// Edited since `base` was taken.
    dirty: bool,
    edit: EditState,
    qbp_mode: QbpMode,
    /// Report of the last QuickBid import, shown until the next one.
    qbp_report: Option<(String, ImportReport)>,
}

impl BidUi {
    fn set(&mut self, est: Estimate) {
        self.estimate = Some(est);
        self.changed = true;
        self.reprice();
    }

    /// Shows the estimate of a project just opened (or none), replacing what was open.
    pub fn adopt(&mut self, est: Option<Estimate>) {
        self.base = est.clone();
        self.dirty = false;
        self.estimate = est;
        self.path = None;
        self.modified = false;
        self.changed = false;
        self.reprice();
    }

    pub fn estimate(&self) -> Option<&Estimate> {
        self.estimate.as_ref()
    }

    /// True once after the estimate changed, so the App can store it in the project.
    pub fn take_changed(&mut self) -> bool {
        let c = std::mem::take(&mut self.changed);
        self.dirty |= c;
        c
    }

    /// Ends the pending edit as one undo step once the user is `idle` (no field focused,
    /// nothing dragged) or `force`d (before an undo). Returns the estimate as it was ahead
    /// of the edit, for `Doc::record_estimate_edit`.
    pub fn take_commit(&mut self, idle: bool) -> Option<Option<Estimate>> {
        if !self.dirty || !idle {
            return None;
        }
        self.dirty = false;
        if self.base == self.estimate {
            return None;
        }
        Some(std::mem::replace(&mut self.base, self.estimate.clone()))
    }

    /// Once per frame (and with `idle` true before an undo): copies Bid window edits into
    /// the project, ends a finished edit as one undo step, and shows an estimate that an
    /// undo or redo brought back.
    pub fn sync(&mut self, doc: &mut Doc, idle: bool) {
        if doc.take_estimate_restored() {
            self.restore(doc.estimate.clone());
            return;
        }
        if self.take_changed() {
            doc.estimate = self.estimate().cloned();
            doc.touch();
        }
        if let Some(before) = self.take_commit(idle) {
            doc.record_estimate_edit(before);
        }
    }

    /// Shows the estimate an undo or redo brought back. Not a new change.
    pub fn restore(&mut self, est: Option<Estimate>) {
        self.base = est.clone();
        self.dirty = false;
        self.changed = false;
        self.estimate = est;
        self.modified = true;
        self.reprice();
    }

    /// After an edit in a tab: re-price and mark the estimate and project changed.
    fn edited(&mut self) {
        self.changed = true;
        self.modified = true;
        self.reprice();
    }

    fn reprice(&mut self) {
        self.priced = self
            .estimate
            .as_ref()
            .map(|e| e.price().map_err(|e| e.to_string()));
    }

    fn load(&mut self, path: &Path) -> Result<String, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("Could not read {}: {e}", path.display()))?;
        let est = Estimate::from_json(&text)
            .map_err(|e| format!("Could not open {}: {e}", path.display()))?;
        self.set(est);
        self.path = Some(path.into());
        self.modified = false;
        Ok(format!("Imported estimate {}", path.display()))
    }

    fn open_dialog(&mut self) -> Option<Result<String, String>> {
        let p = rfd::FileDialog::new()
            .set_title("Import estimate")
            .add_filter("Estimate", &[EXT])
            .pick_file()?;
        Some(self.load(&p))
    }

    fn save(&mut self, save_as: bool) -> Option<Result<String, String>> {
        let est = self.estimate.as_ref()?;
        let path = match (&self.path, save_as) {
            (Some(p), false) => p.clone(),
            _ => rfd::FileDialog::new()
                .set_title("Export estimate")
                .add_filter("Estimate", &[EXT])
                .set_file_name(format!("{}.{EXT}", est.name.trim()))
                .save_file()?
                .with_extension(EXT),
        };
        let result = est
            .to_json()
            .map_err(|e| e.to_string())
            .and_then(|t| std::fs::write(&path, t).map_err(|e| e.to_string()));
        Some(match result {
            Ok(()) => {
                self.path = Some(path.clone());
                self.modified = false;
                Ok(format!("Exported estimate {}", path.display()))
            }
            Err(e) => Err(format!("Could not export {}: {e}", path.display())),
        })
    }

    /// Reads a QuickBid package (rea-quickbid), converts it (`rea_bid::from_qbp`) and puts
    /// it in by `self.qbp_mode`. The estimate is marked changed so it saves into the project.
    fn import_qbp(&mut self, path: &Path) -> Result<String, String> {
        let bytes =
            std::fs::read(path).map_err(|e| format!("Could not read {}: {e}", path.display()))?;
        let pkg = rea_quickbid::read_package(&bytes)
            .map_err(|e| format!("Could not open {}: {e}", path.display()))?;
        let (est, report) = rea_bid::from_qbp(&pkg)
            .map_err(|e| format!("Could not convert {}: {e}", path.display()))?;
        let msg = apply_import(&mut self.estimate, est, self.qbp_mode);
        let file = path
            .file_name()
            .map_or_else(String::new, |f| f.to_string_lossy().into_owned());
        self.qbp_report = Some((file, report));
        self.edited();
        Ok(msg)
    }

    fn qbp_dialog(&mut self) -> Option<Result<String, String>> {
        let p = rfd::FileDialog::new()
            .set_title("Import from QuickBid")
            .add_filter("QuickBid bid package", &["qbp"])
            .pick_file()?;
        Some(self.import_qbp(&p))
    }

    /// Copies the open takeoff's Summary totals into the estimate, starting a new one if
    /// none is open.
    fn pull(&mut self, doc: &Doc) -> Result<String, String> {
        let qtys = takeoff_qtys(&doc.summary(), |id| {
            doc.condition(id).map_or(0.0, |c| c.height)
        });
        let est = self.estimate.get_or_insert_with(|| Estimate {
            name: doc.project.name.clone(),
            ..Default::default()
        });
        let report = sync(est, &qtys, None, self.skip_zero);
        self.modified = true;
        self.changed = true;
        self.reprice();
        Ok(sync_text(&report))
    }

    fn export(&self) -> Option<Result<String, String>> {
        let priced = match self.priced.as_ref()? {
            Ok(p) => p,
            Err(e) => return Some(Err(format!("Cannot export: {e}"))),
        };
        let mut dialog = rfd::FileDialog::new()
            .set_title("Export bid to Excel")
            .add_filter("Excel workbook", &["xlsx"])
            .set_file_name(export_name(&priced.name));
        if let Some(dir) = self.path.as_deref().and_then(Path::parent) {
            dialog = dialog.set_directory(dir);
        }
        let path = dialog.save_file()?.with_extension("xlsx");
        Some(
            rea_bid::report::write(&path, priced)
                .map(|()| format!("Exported bid {}", path.display()))
                .map_err(|e| format!("Could not export {}: {e}", path.display())),
        )
    }

    /// Draws the window. Returns a message for the status bar: `Ok` info or `Err` error.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        doc: Option<&Doc>,
    ) -> Option<Result<String, String>> {
        if !self.open {
            return None;
        }
        let mut open = self.open;
        let mut msg = None;
        egui::Window::new("Bid")
            .open(&mut open)
            .default_size([560.0, 480.0])
            .show(ctx, |ui| {
                msg = self.contents(ui, doc);
            });
        self.open = open;
        msg
    }

    fn contents(&mut self, ui: &mut egui::Ui, doc: Option<&Doc>) -> Option<Result<String, String>> {
        let mut msg = None;
        ui.horizontal_wrapped(|ui| {
            if ui.button("New").clicked() {
                self.set(Estimate {
                    name: doc.map_or("Estimate".into(), |d| d.project.name.clone()),
                    ..Default::default()
                });
                self.path = None;
                self.modified = true;
            }
            if ui.button("Import JSON...").clicked() {
                msg = self.open_dialog();
            }
            if ui.button("Import from QuickBid (.qbp)...").clicked() {
                msg = self.qbp_dialog();
            }
            egui::ComboBox::from_id_salt("qbp_mode")
                .selected_text(match self.qbp_mode {
                    QbpMode::Replace => "Replace estimate",
                    QbpMode::Merge => "Merge library",
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.qbp_mode, QbpMode::Replace, "Replace estimate");
                    ui.selectable_value(
                        &mut self.qbp_mode,
                        QbpMode::Merge,
                        "Merge items and assemblies into current estimate",
                    );
                });
            let has = self.estimate.is_some();
            if ui
                .add_enabled(has, egui::Button::new("Export JSON"))
                .clicked()
            {
                msg = self.save(false);
            }
            if ui
                .add_enabled(has, egui::Button::new("Export JSON As..."))
                .clicked()
            {
                msg = self.save(true);
            }
            ui.separator();
            if ui
                .add_enabled(
                    doc.is_some(),
                    egui::Button::new("Pull quantities from takeoff"),
                )
                .on_hover_text("Copy Summary totals into the estimate by Condition number")
                .clicked()
            {
                if let Some(d) = doc {
                    msg = Some(self.pull(d));
                }
            }
            ui.checkbox(&mut self.skip_zero, "Skip new zero Conditions");
            ui.separator();
            let priced = matches!(self.priced, Some(Ok(_)));
            if ui
                .add_enabled(priced, egui::Button::new("Export bid to Excel..."))
                .clicked()
            {
                msg = self.export();
            }
        });
        ui.separator();
        if let Some((file, r)) = &self.qbp_report {
            let lines = report_lines(r);
            egui::CollapsingHeader::new(format!("Import report: {file} ({})", lines.len()))
                .id_salt("qbp_report")
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("qbp_report_rows")
                        .max_height(120.0)
                        .show(ui, |ui| {
                            if lines.is_empty() {
                                ui.label("Nothing skipped.");
                            }
                            for l in &lines {
                                ui.label(l);
                            }
                        });
                });
        }
        let Some(est) = self.estimate.as_mut() else {
            ui.label("Import an estimate file, start a new one, or pull quantities from takeoff.");
            return msg;
        };
        ui.horizontal(|ui| {
            ui.label("Name");
            if ui.text_edit_singleline(&mut est.name).changed() {
                self.changed = true;
                self.modified = true;
            }
            ui.separator();
            for t in Tab::ALL {
                ui.selectable_value(&mut self.edit.tab, t, t.label());
            }
        });
        if self.edit.tab != Tab::Summary {
            let st = &mut self.edit;
            let tab = st.tab;
            let edit = egui::ScrollArea::both()
                .id_salt("bid_edit")
                .max_height(ui.available_height() - 40.0)
                .show(ui, |ui| match tab {
                    Tab::Items => bid_tabs::items_tab(ui, est, st),
                    Tab::Lines => bid_tabs::lines_tab(ui, est, st),
                    Tab::Markups => bid_tabs::markups_tab(ui, est, st),
                    Tab::Alternates => bid_tabs::alternates_tab(ui, est, st),
                    Tab::ChangeOrders => bid_tabs::change_orders_tab(ui, est, st),
                    Tab::Quotes => crate::bid_quotes::quotes_tab(ui, est, &mut st.quotes),
                    Tab::Proposal => bid_tabs::proposal_tab(ui, est, st),
                    Tab::Payroll | Tab::Summary => bid_tabs::payroll_tab(ui, est, st),
                })
                .inner;
            if edit.changed {
                self.edited();
            }
            if edit.msg.is_some() {
                msg = edit.msg;
            }
            ui.separator();
            match &self.priced {
                Some(Ok(p)) => {
                    ui.strong(format!(
                        "Selling subtotal {}   Bid total {}",
                        money(p.selling_subtotal),
                        money(p.bid_total)
                    ));
                }
                Some(Err(e)) => {
                    ui.colored_label(egui::Color32::from_rgb(220, 60, 40), e);
                }
                None => {}
            }
            return msg;
        }
        let est = &*est;
        ui.label(format!(
            "{}{}{}",
            est.name,
            if self.modified { " *" } else { "" },
            self.path
                .as_ref()
                .map_or(String::new(), |p| format!("   {}", p.display()))
        ));
        match &self.priced {
            Some(Ok(p)) => priced_view(ui, p),
            Some(Err(e)) => {
                ui.colored_label(egui::Color32::from_rgb(220, 60, 40), e);
            }
            None => {}
        }
        msg
    }
}

/// One row per Condition, then the totals block (QB-12 bid summary in our own layout).
fn priced_view(ui: &mut egui::Ui, p: &Priced) {
    egui::ScrollArea::vertical().show(ui, |ui| {
        egui::Grid::new("bid_conditions")
            .striped(true)
            .num_columns(6)
            .show(ui, |ui| {
                ui.strong("No.");
                ui.strong("Condition");
                ui.strong("Q1");
                ui.strong("Unit");
                ui.strong("Selling");
                ui.strong("Unit price");
                ui.end_row();
                for c in &p.conditions {
                    ui.label(c.number.to_string());
                    ui.label(&c.name);
                    ui.label(format!("{:.2}", c.quantities[0]));
                    ui.label(c.uoms[0].map_or("", Uom::label));
                    ui.label(money(c.selling));
                    ui.label(c.unit_price.map_or(String::new(), money));
                    ui.end_row();
                }
            });
        ui.separator();
        egui::Grid::new("bid_totals").num_columns(2).show(ui, |ui| {
            for cat in Category::ALL {
                ui.label(format!("Direct {}", cat.label()));
                ui.label(money(p.direct.get(cat)));
                ui.end_row();
            }
            ui.label("Direct cost");
            ui.label(money(p.direct.total()));
            ui.end_row();
            ui.label("Labor burden");
            ui.label(money(p.labor_burden));
            ui.end_row();
            ui.label("Labor hours");
            ui.label(format!("{:.2}", p.man_hours));
            ui.end_row();
            ui.strong("Selling subtotal");
            ui.strong(money(p.selling_subtotal));
            ui.end_row();
            for a in &p.additional {
                ui.label(&a.description);
                ui.label(money(a.shown));
                ui.end_row();
            }
            ui.strong("Bid total");
            ui.strong(money(p.bid_total));
            ui.end_row();
        });
        crate::bid_materials::bill_view(ui, &p.bill);
    });
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use rea_bid::labor::{CrewMember, PayrollClass};
    use rea_bid::{Condition, Item, LaborSpec, Line, MaterialPrice, QtyMethod};

    fn row(number: i64, qty: [Option<(f64, &'static str)>; 3]) -> SummaryRow {
        SummaryRow {
            id: number * 10,
            number,
            name: format!("Wall {number}"),
            color: [0, 0, 0],
            qty,
        }
    }

    fn close(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-9, "{a} != {b}");
    }

    /// QB-06-019: Summary units map to bid units; unknown text maps to none.
    #[test]
    fn units_map_to_bid_uoms() {
        assert_eq!(uom_of("LF"), Some(Uom::LF));
        assert_eq!(uom_of("SF"), Some(Uom::SF));
        assert_eq!(uom_of("SY"), Some(Uom::SY));
        assert_eq!(uom_of("CY"), Some(Uom::CY));
        assert_eq!(uom_of("EA"), Some(Uom::EA));
        assert_eq!(uom_of(" lf "), Some(Uom::LF));
        assert_eq!(uom_of("bundles"), None);
        assert_eq!(uom_of(""), None);
    }

    /// QB-06-019: one TakeoffQty per Summary row, by number, height in feet.
    #[test]
    fn summary_rows_become_takeoff_qtys() {
        let rows = [
            row(1, [Some((120.5, "LF")), Some((964.0, "SF")), None]),
            row(2, [Some((7.0, "EA")), None, None]),
        ];
        let t = takeoff_qtys(&rows, |id| if id == 10 { 96.0 } else { 0.0 });
        assert_eq!(t.len(), 2);
        assert_eq!(t[0].number, 1);
        assert_eq!(t[0].name, "Wall 1");
        assert_eq!(t[0].quantities, [120.5, 964.0, 0.0]);
        assert_eq!(t[0].uoms, [Some(Uom::LF), Some(Uom::SF), None]);
        close(t[0].height, 8.0);
        assert_eq!(t[1].quantities, [7.0, 0.0, 0.0]);
        assert_eq!(t[1].uoms, [Some(Uom::EA), None, None]);
        close(t[1].height, 0.0);
    }

    /// A one-item estimate: track at 1.00 per LF, 100 LF per hour, one 30.00 framer.
    pub(crate) fn tiny() -> Estimate {
        Estimate {
            name: "Tiny".into(),
            payroll: vec![PayrollClass {
                name: "Framer".into(),
                base_wage: 30.0,
                burdens: vec![],
            }],
            items: vec![Item {
                code: "TRK".into(),
                description: "Track".into(),
                uom: Uom::LF,
                section: "09 22 16".into(),
                labor_code: "FRM".into(),
                waste_pct: 0.0,
                material: Some(MaterialPrice::PerUnit {
                    price: 1.0,
                    per: 1.0,
                }),
                labor: Some(LaborSpec {
                    per_hour: 100.0,
                    crew: vec![CrewMember {
                        class: "Framer".into(),
                        count: 1.0,
                    }],
                }),
                oc_factors: None,
                default_height: None,
                ..Default::default()
            }],
            conditions: vec![Condition {
                number: 1,
                name: "old name".into(),
                quantities: [0.0; 3],
                uoms: [None; 3],
                height: 0.0,
                lines: vec![Line {
                    method: QtyMethod::ConditionQty,
                    ..Line::new("TRK")
                }],
            }],
            ..Default::default()
        }
    }

    /// QB-01-044: merge keeps the open bid and adds the library; replace swaps it.
    #[test]
    fn import_modes() {
        let mut src = tiny();
        src.name = "Package".into();
        src.items[0].code = "NEW".into();
        src.conditions[0].lines[0].item = "NEW".into();
        let mut open = Some(tiny());
        let m = apply_import(&mut open, src.clone(), QbpMode::Merge);
        assert!(m.starts_with("Merged 1 item"), "{m}");
        let e = open.as_ref().unwrap();
        assert_eq!(e.name, "Tiny");
        assert_eq!(e.items.len(), 2);
        apply_import(&mut open, src.clone(), QbpMode::Replace);
        assert_eq!(open.as_ref().unwrap().name, "Package");
        let mut none = None;
        apply_import(&mut none, src, QbpMode::Merge);
        assert_eq!(none.unwrap().name, "Package");
    }

    #[test]
    fn report_lists_every_kind() {
        let r = ImportReport {
            skipped: vec![rea_bid::Skipped {
                table: "BidItems",
                uid: "7".into(),
                reason: "no code".into(),
            }],
            gaps: vec!["alternates".into()],
            unread_tables: vec!["Notes".into()],
        };
        assert_eq!(
            report_lines(&r),
            vec![
                "Skipped BidItems 7: no code".to_string(),
                "Not mapped: alternates".into(),
                "Table not read: Notes".into(),
            ]
        );
    }

    /// Adopting a project's estimate is not a change; editing it is, once.
    #[test]
    fn changes_are_reported_once() {
        let mut b = BidUi::default();
        b.adopt(Some(tiny()));
        assert!(!b.take_changed());
        assert_eq!(b.estimate(), Some(&tiny()));
        b.set(Estimate::default());
        assert!(b.take_changed());
        assert!(!b.take_changed());
        b.adopt(None);
        assert!(b.estimate().is_none());
        assert!(!b.take_changed());
    }

    /// A field edit typed over several frames is one undo step once the field is left.
    #[test]
    fn item_edit_undoes_and_redoes() {
        let mut doc = crate::doc::tests::sample();
        let mut b = BidUi::default();
        doc.estimate = Some(tiny());
        b.adopt(doc.estimate.clone());
        for price in [2.0, 2.5, 3.0] {
            b.estimate.as_mut().unwrap().items[0].material =
                Some(MaterialPrice::PerUnit { price, per: 1.0 });
            b.edited();
            b.sync(&mut doc, false);
        }
        assert!(!doc.can_undo(), "no step while the field is focused");
        assert_eq!(doc.estimate, b.estimate.clone());
        b.sync(&mut doc, true);
        assert!(doc.can_undo());
        let edited = b.estimate.clone();
        assert!(doc.undo());
        b.sync(&mut doc, true);
        assert_eq!(b.estimate(), Some(&tiny()));
        assert!(!doc.can_undo());
        assert!(doc.redo());
        b.sync(&mut doc, true);
        assert_eq!(b.estimate, edited);
        assert!(!b.take_changed());
    }

    /// A material swap (a button press) undoes as one step.
    #[test]
    fn material_swap_undoes() {
        use rea_bid::MaterialRef;
        let mut doc = crate::doc::tests::sample();
        let mut start = tiny();
        let mut other = start.items[0].clone();
        other.code = "TRK2".into();
        other.material = Some(MaterialPrice::PerUnit {
            price: 4.0,
            per: 1.0,
        });
        start.items.push(other);
        doc.estimate = Some(start.clone());
        let mut b = BidUi::default();
        b.adopt(doc.estimate.clone());
        crate::bid_materials::run_swap(
            b.estimate.as_mut().unwrap(),
            &MaterialRef::new("TRK", None),
            &MaterialRef::new("TRK2", None),
            None,
        )
        .unwrap();
        b.edited();
        b.sync(&mut doc, true);
        assert_eq!(
            doc.estimate.as_ref().unwrap().conditions[0].lines[0].item,
            "TRK2"
        );
        assert!(doc.undo());
        b.sync(&mut doc, true);
        assert_eq!(b.estimate(), Some(&start));
        assert_eq!(doc.estimate, Some(start));
    }

    /// QB-06-019, QB-06-034 to QB-06-039: pull from Summary rows, then price.
    #[test]
    fn sync_then_price_round_trip() {
        let mut est = tiny();
        let rows = [
            row(1, [Some((100.0, "LF")), None, None]),
            row(2, [Some((5.0, "EA")), None, None]),
        ];
        let r = sync(&mut est, &takeoff_qtys(&rows, |_| 120.0), None, false);
        assert_eq!(r.updated, vec![1]);
        assert_eq!(r.added, vec![2]);
        assert!(r.orphaned.is_empty());
        assert_eq!(
            sync_text(&r),
            "Pulled quantities: 1 updated, 1 added, 0 orphaned"
        );
        assert_eq!(est.conditions[0].name, "Wall 1");
        close(est.conditions[0].height, 10.0);

        let est = Estimate::from_json(&est.to_json().unwrap()).unwrap();
        let p = est.price().unwrap();
        let c = &p.conditions[0];
        close(c.quantities[0], 100.0);
        close(c.material, 100.0);
        close(c.labor, 30.0);
        close(p.direct.get(Category::Material), 100.0);
        close(p.direct.get(Category::Labor), 30.0);
        close(p.man_hours, 1.0);
        close(p.selling_subtotal, 130.0);
        close(p.bid_total, 130.0);
    }

    #[test]
    fn money_groups_thousands() {
        assert_eq!(money(0.0), "0.00");
        assert_eq!(money(1234.5), "1,234.50");
        assert_eq!(money(1_234_567.891), "1,234,567.89");
        assert_eq!(money(-12.0), "-12.00");
        assert_eq!(money(-0.001), "0.00");
        assert_eq!(money(999.999), "1,000.00");
    }

    #[test]
    fn export_name_is_safe() {
        assert_eq!(export_name("Job: A/B"), "Job_ A_B Bid.xlsx");
        assert_eq!(export_name("  "), "Bid.xlsx");
    }
}
