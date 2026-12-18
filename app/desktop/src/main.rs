// Hide the console window in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod annotations;
mod bid_edit;
mod bid_materials;
mod bid_quotes;
mod bid_tabs;
mod bid_ui;
mod conditions_ui;
mod doc;
mod excel;
mod find;
mod geom;
mod links;
mod masters;
mod masters_ui;
mod os_print;
mod packages;
mod packages_ui;
mod page_deskew;
mod page_turn;
mod plan;
mod print;
mod print_ui;
mod project;
mod quantities;
mod revisions_ui;
mod summary_ui;
mod tools;
mod typical_ui;
mod viewer;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use eframe::egui::{self, Color32, Vec2};
use rea_core::model::{Id, Point, Scale, ScaleStyle};
use rea_core::scale::{self as cs, ARCHITECTURAL_PRESETS, CIVIL_FEET_PER_INCH, METRIC_RATIOS};
use rea_core::units::{format_feet_inches, parse_packed_imperial};

use conditions_ui::ConditionsUi;
use doc::Doc;
use quantities::SummaryRow;
use summary_ui::SummaryUi;
use tools::{Keys, Tool, Tools};
use viewer::Viewer;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("OpenTakeoff")
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([900.0, 600.0]),
        ..Default::default()
    };
    // A project, OST job or plan PDF path on the command line opens straight away.
    let start = std::env::args_os().nth(1).map(PathBuf::from);
    eframe::run_native(
        "OpenTakeoff",
        options,
        Box::new(|_cc| {
            let mut app = App::default();
            if let Some(path) = start {
                app.load(&path);
            }
            Ok(Box::new(app))
        }),
    )
}

/// An action that waits on the unsaved-changes prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pending {
    New,
    Open,
    Close,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Pages,
    Conditions,
}

struct Calibration {
    a: Point,
    b: Point,
    length: String,
    all_pages: bool,
}

/// The open project and everything the UI keeps about it.
struct Open {
    doc: Doc,
    /// The `.reaproj` file; `None` until first saved.
    path: Option<PathBuf>,
    /// Temp folder of an OST job's plans, until a save moves them next to the project.
    unpacked: Option<PathBuf>,
    viewer: Viewer,
    tools: Tools,
    conds: ConditionsUi,
    summary: Vec<SummaryRow>,
    summary_rev: Option<u64>,
    summary_ui: SummaryUi,
    tab: Tab,
    scale_all: bool,
    calibration: Option<Calibration>,
    revs: revisions_ui::RevisionsUi,
    markup: annotations::MarkupUi,
    nav: links::Nav,
    find: find::FindUi,
}

#[derive(Default)]
struct App {
    open: Option<Open>,
    error: Option<String>,
    info: Option<String>,
    pending: Option<Pending>,
    allow_close: bool,
    bid: bid_ui::BidUi,
    print: print_ui::PrintUi,
    masters: masters_ui::MastersUi,
    packages: packages_ui::PackagesUi,
}

fn model_scale(s: cs::Scale) -> Scale {
    Scale {
        real_per_page_unit: s.inches_per_point(),
        style: match s.style {
            cs::ScaleStyle::Architectural => ScaleStyle::Architectural,
            cs::ScaleStyle::Civil => ScaleStyle::Civil,
            cs::ScaleStyle::Metric => ScaleStyle::Metric,
            cs::ScaleStyle::Custom => ScaleStyle::Custom,
        },
        label: s.label,
    }
}

/// Every preset scale, in menu order.
fn presets() -> Vec<Scale> {
    let arch = ARCHITECTURAL_PRESETS
        .iter()
        .filter_map(|(p, r, l)| cs::Scale::architectural(*p, *r, l).ok());
    let civil = CIVIL_FEET_PER_INCH
        .iter()
        .filter_map(|f| cs::Scale::civil(*f).ok());
    let metric = METRIC_RATIOS
        .iter()
        .filter_map(|m| cs::Scale::metric(*m).ok());
    arch.chain(civil).chain(metric).map(model_scale).collect()
}

fn page_label(doc: &Doc, i: usize) -> String {
    let p = &doc.pages[i];
    let title = format!("{} {}", p.sheet_no, p.sheet_name);
    if title.trim().is_empty() {
        format!("Page {}", i + 1)
    } else {
        title.trim().to_string()
    }
}

impl App {
    fn load(&mut self, path: &Path) {
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase());
        let result = match ext.as_deref() {
            Some(project::EXT) => project::open_reaproj(path).map(|d| (d, Some(path.into()), None)),
            Some("osp" | "ost") => project::open_ost(path).map(|(d, dir)| (d, None, Some(dir))),
            _ => project::new_from_pdf(path).map(|d| (d, None, None)),
        };
        match result {
            Ok((doc, path, unpacked)) if !doc.pages.is_empty() => {
                self.bid.adopt(doc.estimate.clone());
                let viewer = Viewer::new(&doc.pages);
                self.error = (!viewer.missing.is_empty())
                    .then(|| format!("Plan file not found: {}", viewer.missing.join(", ")));
                self.info = None;
                self.open = Some(Open {
                    doc,
                    path,
                    unpacked,
                    viewer,
                    tools: Tools::default(),
                    conds: ConditionsUi::default(),
                    summary: Vec::new(),
                    summary_rev: None,
                    summary_ui: SummaryUi::default(),
                    tab: Tab::Conditions,
                    scale_all: false,
                    calibration: None,
                    revs: Default::default(),
                    markup: Default::default(),
                    nav: Default::default(),
                    find: Default::default(),
                });
            }
            Ok(_) => self.error = Some(format!("{} has no pages", path.display())),
            Err(e) => self.error = Some(format!("Could not open {}: {e}", path.display())),
        }
    }

    /// Runs `action` now, or after the unsaved-changes prompt.
    fn request(&mut self, ctx: &egui::Context, action: Pending) {
        if self.open.as_ref().is_some_and(|o| o.doc.modified()) {
            self.pending = Some(action);
        } else {
            self.run(ctx, action);
        }
    }

    fn run(&mut self, ctx: &egui::Context, action: Pending) {
        match action {
            Pending::New => {
                if let Some(p) = rfd::FileDialog::new()
                    .set_title("New project from plan PDF")
                    .add_filter("Plans (PDF, TIFF, PNG, JPEG)", &plan::PLAN_EXTENSIONS)
                    .pick_file()
                {
                    self.load(&p);
                }
            }
            Pending::Open => {
                if let Some(p) = rfd::FileDialog::new()
                    .add_filter(
                        "Projects, OST jobs and plans",
                        &[
                            project::EXT,
                            "osp",
                            "ost",
                            "pdf",
                            "tif",
                            "tiff",
                            "png",
                            "jpg",
                            "jpeg",
                        ],
                    )
                    .pick_file()
                {
                    self.load(&p);
                }
            }
            Pending::Close => {
                self.allow_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    /// Asks where to save, then writes the Summary to an Excel workbook (OST-16-007).
    fn export_excel(&mut self) {
        let Some(o) = &self.open else {
            return;
        };
        let name = &o.doc.project.name;
        let mut dialog = rfd::FileDialog::new()
            .set_title("Export Summary to Excel")
            .add_filter("Excel workbook", &["xlsx"])
            .set_file_name(excel::file_name(name));
        if let Some(dir) = o.path.as_deref().and_then(Path::parent) {
            dialog = dialog.set_directory(dir);
        }
        let Some(p) = dialog.save_file() else {
            return;
        };
        let path = p.with_extension("xlsx");
        // Fresh totals, in case the panel copy is a frame behind.
        match excel::export_summary(&path, name, &o.doc.summary()) {
            Ok(()) => {
                self.info = Some(format!("Exported {}", path.display()));
                self.error = None;
            }
            Err(e) => self.error = Some(e),
        }
    }

    /// Saves to the project file, asking for one the first time. True when saved.
    fn save(&mut self, save_as: bool) -> bool {
        let Some(o) = &mut self.open else {
            return false;
        };
        let path = match (&o.path, save_as) {
            (Some(p), false) => p.clone(),
            _ => {
                let Some(p) = rfd::FileDialog::new()
                    .set_title("Save project")
                    .add_filter("OpenTakeoff project", &[project::EXT])
                    .set_file_name(format!("{}.{}", o.doc.project.name, project::EXT))
                    .save_file()
                else {
                    return false;
                };
                p.with_extension(project::EXT)
            }
        };
        match project::save(&mut o.doc, &path, o.unpacked.as_deref()) {
            Ok(()) => {
                self.info = Some(format!("Saved {}", path.display()));
                self.error = None;
                o.path = Some(path);
                o.unpacked = None;
                true
            }
            Err(e) => {
                self.error = Some(e);
                false
            }
        }
    }

    fn unsaved_prompt(&mut self, ctx: &egui::Context) {
        let Some(action) = self.pending else {
            return;
        };
        let name = self
            .open
            .as_ref()
            .map_or(String::new(), |o| o.doc.project.name.clone());
        let mut choice = None;
        egui::Modal::new(egui::Id::new("unsaved")).show(ctx, |ui| {
            ui.heading("Unsaved changes");
            ui.label(format!("Save changes to {name} first?"));
            ui.horizontal(|ui| {
                if ui.button("Save").clicked() {
                    choice = Some(0);
                }
                if ui.button("Don't save").clicked() {
                    choice = Some(1);
                }
                if ui.button("Cancel").clicked() {
                    choice = Some(2);
                }
            });
        });
        match choice {
            Some(0) => {
                self.pending = None;
                if self.save(false) {
                    self.run(ctx, action);
                }
            }
            Some(1) => {
                self.pending = None;
                self.run(ctx, action);
            }
            Some(_) => self.pending = None,
            None => {}
        }
    }
}

impl Open {
    fn page_scale_label(&self) -> String {
        self.doc.pages[self.viewer.page]
            .scale
            .as_ref()
            .map_or("No scale".into(), |s| s.label.clone())
    }

    fn scale_pages(&self) -> Vec<usize> {
        if self.scale_all {
            (0..self.doc.pages.len()).collect()
        } else {
            vec![self.viewer.page]
        }
    }

    fn go_to(&mut self, page: usize) {
        self.viewer.go_to(page);
        self.tools.reset();
    }

    /// Back or Forward through hot link and find jumps. OST-08-036.
    fn nav_step(&mut self, back: bool) {
        let moved = if back {
            self.nav.back(&self.doc, &mut self.viewer)
        } else {
            self.nav.forward(&self.doc, &mut self.viewer)
        };
        if moved {
            self.tools.reset();
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if ui
                .selectable_label(self.tools.tool == Tool::Select, "Select (V)")
                .clicked()
            {
                self.tools.set(Tool::Select);
            }
            if ui.selectable_label(self.markup.open, "Markup").clicked() {
                self.markup.open = !self.markup.open;
            }
            if ui
                .add_enabled(self.nav.can_back(), egui::Button::new("Back"))
                .on_hover_text("Return from a hot link or find jump (Alt+Left)")
                .clicked()
            {
                self.nav_step(true);
            }
            if ui
                .add_enabled(self.nav.can_forward(), egui::Button::new("Forward"))
                .on_hover_text("Alt+Right")
                .clicked()
            {
                self.nav_step(false);
            }
            if ui
                .selectable_label(self.find.open, "Find")
                .on_hover_text("Find text on the plans (Ctrl+F)")
                .clicked()
            {
                self.find.open = !self.find.open;
            }
            ui.separator();
            ui.label("Page scale");
            let mut picked = None;
            egui::ComboBox::from_id_salt("scale")
                .selected_text(self.page_scale_label())
                .height(500.0)
                .show_ui(ui, |ui| {
                    for s in presets() {
                        if ui.selectable_label(false, &s.label).clicked() {
                            picked = Some(s);
                        }
                    }
                });
            if let Some(s) = picked {
                let pages = self.scale_pages();
                self.doc.set_scale(&pages, s);
                self.tools.message = None;
            }
            ui.checkbox(&mut self.scale_all, "All pages");
            if ui
                .selectable_label(self.tools.tool == Tool::Calibrate, "Calibrate")
                .on_hover_text("Click two points a known distance apart, then type the length")
                .clicked()
            {
                self.tools.set(Tool::Calibrate);
            }
            ui.separator();
            if ui
                .selectable_label(self.tools.tool == Tool::Zone, "Zone")
                .on_hover_text("Click the corners of a zone, double-click or Enter to close")
                .clicked()
            {
                self.tools.set(Tool::Zone);
            }
            if ui
                .button("Attach (A)")
                .on_hover_text("Attach a condition to the one selected takeoff")
                .clicked()
            {
                self.tools.open_attach(&self.doc, self.viewer.page);
            }
            ui.separator();
            let page = self.viewer.page;
            self.revs.controls(ui, &mut self.doc, &mut self.tools, page);
            if let Some(m) = self.revs.message.take() {
                self.tools.message = Some(m);
            }
            ui.separator();
            if ui
                .add_enabled(self.doc.can_undo(), egui::Button::new("Undo"))
                .clicked()
            {
                self.doc.undo();
            }
            if ui
                .add_enabled(self.doc.can_redo(), egui::Button::new("Redo"))
                .clicked()
            {
                self.doc.redo();
            }
        });
    }

    fn calibration_dialog(&mut self, ctx: &egui::Context) {
        if let Some((a, b)) = self.tools.calibrated.take() {
            self.calibration = Some(Calibration {
                a,
                b,
                length: String::new(),
                all_pages: self.scale_all,
            });
        }
        let Some(cal) = &mut self.calibration else {
            return;
        };
        let mut done = None;
        egui::Modal::new(egui::Id::new("calibrate")).show(ctx, |ui| {
            ui.heading("Calibrate scale");
            ui.label("Real length between the two points, in feet and inches (2500 is 25' 0\"):");
            let r = ui.text_edit_singleline(&mut cal.length);
            r.request_focus();
            let parsed = parse_packed_imperial(&cal.length);
            ui.weak(match &parsed {
                Ok(v) => format_feet_inches(*v, 2),
                Err(e) => e.to_string(),
            });
            ui.checkbox(&mut cal.all_pages, "Apply to all pages");
            ui.horizontal(|ui| {
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if (ui.button("Apply").clicked() || enter) && parsed.is_ok() {
                    done = Some(parsed.clone().ok());
                }
                if ui.button("Cancel").clicked() {
                    done = Some(None);
                }
            });
        });
        match done {
            Some(Some(inches)) => {
                let (a, b, all) = (cal.a, cal.b, cal.all_pages);
                self.calibration = None;
                match cs::Scale::from_known_length(
                    (a.x, a.y),
                    (b.x, b.y),
                    inches,
                    cs::ScaleStyle::Custom,
                ) {
                    Ok(s) => {
                        let mut s = model_scale(s);
                        s.label = format!(
                            "1\" = {} (calibrated)",
                            format_feet_inches(s.real_per_page_unit * 72.0, 2)
                        );
                        let pages = if all {
                            (0..self.doc.pages.len()).collect()
                        } else {
                            vec![self.viewer.page]
                        };
                        self.doc.set_scale(&pages, s);
                        self.tools.message = None;
                    }
                    Err(e) => self.tools.message = Some(format!("Calibration failed: {e}")),
                }
            }
            Some(None) => self.calibration = None,
            None => {}
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

        // Closing the window with unsaved changes asks first.
        if ctx.input(|i| i.viewport().close_requested())
            && !self.allow_close
            && self.open.as_ref().is_some_and(|o| o.doc.modified())
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.pending = Some(Pending::Close);
        }

        let dialog =
            self.pending.is_some() || self.open.as_ref().is_some_and(|o| o.calibration.is_some());
        if !dialog {
            // Page rotate (OST-11-030) is consumed first: egui ignores an extra Shift when
            // matching, so Ctrl+Shift+R would otherwise reach the takeoff rotate on Ctrl+R.
            let (turn_left, turn_right) = ctx.input_mut(|i| {
                use egui::{Key, Modifiers as M};
                (
                    i.consume_key(M::COMMAND | M::SHIFT, Key::L),
                    i.consume_key(M::COMMAND | M::SHIFT, Key::R),
                )
            });
            if let Some(o) = &mut self.open {
                if turn_left || turn_right {
                    o.doc.rotate_page(o.viewer.page, turn_right);
                }
            }
            let (new, open, save, undo, redo) = ctx.input_mut(|i| {
                use egui::{Key, Modifiers as M};
                (
                    i.consume_key(M::COMMAND, Key::N),
                    i.consume_key(M::COMMAND, Key::O),
                    i.consume_key(M::COMMAND, Key::S),
                    i.consume_key(M::COMMAND, Key::Z),
                    i.consume_key(M::COMMAND, Key::Y)
                        || i.consume_key(M::COMMAND | M::SHIFT, Key::Z),
                )
            });
            if new {
                self.request(&ctx, Pending::New);
            }
            if open {
                self.request(&ctx, Pending::Open);
            }
            if save {
                self.save(false);
            }
            if let Some(o) = &mut self.open {
                if undo || redo {
                    // A Bid window edit still being typed becomes its own step first.
                    self.bid.sync(&mut o.doc, true);
                }
                if undo {
                    o.doc.undo();
                }
                if redo {
                    o.doc.redo();
                }
            }
        }

        egui::Panel::top("menu").show(ui, |ui| {
            egui::MenuBar::new().ui(ui, |ui| {
                ui.menu_button("File", |ui| {
                    if ui.button("New project from PDF...  Ctrl+N").clicked() {
                        ui.close();
                        self.request(&ctx, Pending::New);
                    }
                    if ui.button("Open...  Ctrl+O").clicked() {
                        ui.close();
                        self.request(&ctx, Pending::Open);
                    }
                    let has = self.open.is_some();
                    if ui
                        .add_enabled(has, egui::Button::new("Save  Ctrl+S"))
                        .clicked()
                    {
                        ui.close();
                        self.save(false);
                    }
                    if ui
                        .add_enabled(has, egui::Button::new("Save As..."))
                        .clicked()
                    {
                        ui.close();
                        self.save(true);
                    }
                    ui.separator();
                    if ui
                        .add_enabled(has, egui::Button::new("Export Summary to Excel..."))
                        .clicked()
                    {
                        ui.close();
                        self.export_excel();
                    }
                    let print = ui.add_enabled(has, egui::Button::new("Print..."));
                    let to_pdf = ui.add_enabled(has, egui::Button::new("Print to PDF..."));
                    if print.clicked() || to_pdf.clicked() {
                        ui.close();
                        self.print.open = true;
                    }
                    if ui.button("Masters...").clicked() {
                        ui.close();
                        self.masters.open = true;
                    }
                    ui.add_enabled_ui(self.open.is_some(), |ui| {
                        ui.menu_button("Packages", |ui| {
                            if ui
                                .button("Save selected conditions as package...")
                                .clicked()
                            {
                                ui.close();
                                let cur = self.open.as_ref().and_then(|o| o.conds.current);
                                self.packages.start_save(cur);
                            }
                            if ui.button("Insert package...").clicked() {
                                ui.close();
                                let r = self
                                    .open
                                    .as_mut()
                                    .and_then(|o| packages_ui::PackagesUi::insert(&mut o.doc));
                                match r {
                                    Some(Ok(info)) => (self.info, self.error) = (Some(info), None),
                                    Some(Err(e)) => self.error = Some(e),
                                    None => {}
                                }
                            }
                        });
                    });
                    ui.separator();
                    if ui.button("Exit").clicked() {
                        ui.close();
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                });
                ui.menu_button("Bid", |ui| {
                    if ui.button("Bid panel...").clicked() {
                        ui.close();
                        self.bid.open = true;
                    }
                });
                if let Some(o) = &mut self.open {
                    ui.menu_button("Edit", |ui| {
                        if ui
                            .add_enabled(o.doc.can_undo(), egui::Button::new("Undo  Ctrl+Z"))
                            .clicked()
                        {
                            self.bid.sync(&mut o.doc, true);
                            o.doc.undo();
                        }
                        if ui
                            .add_enabled(o.doc.can_redo(), egui::Button::new("Redo  Ctrl+Y"))
                            .clicked()
                        {
                            self.bid.sync(&mut o.doc, true);
                            o.doc.redo();
                        }
                        ui.separator();
                        let page = o.viewer.page;
                        if ui.button("Join selected linears").clicked() {
                            o.tools.join_selected(&mut o.doc, page, o.viewer.zoom);
                        }
                        if ui.button("Simplify selected").clicked() {
                            o.tools.simplify_selected(&mut o.doc, page);
                        }
                    });
                    ui.menu_button("Page", |ui| {
                        if ui.button("Rotate page left  Ctrl+Shift+L").clicked() {
                            o.doc.rotate_page(o.viewer.page, false);
                        }
                        if ui.button("Rotate page right  Ctrl+Shift+R").clicked() {
                            o.doc.rotate_page(o.viewer.page, true);
                        }
                        ui.separator();
                        if ui.button("Deskew").clicked() {
                            o.tools.message =
                                Some(page_deskew::deskew(&mut o.doc, &o.viewer, true));
                        }
                        if ui.button("Clear deskew").clicked() {
                            o.tools.message =
                                Some(page_deskew::deskew(&mut o.doc, &o.viewer, false));
                        }
                    });
                }
            });
        });

        if let Some(o) = &mut self.open {
            egui::Panel::top("toolbar").show(ui, |ui| o.toolbar(ui));
            if o.summary_rev != Some(o.doc.rev) {
                o.summary = o.doc.summary();
                o.summary_rev = Some(o.doc.rev);
            }
        }

        egui::Panel::bottom("status").show(ui, |ui| {
            ui.horizontal(|ui| {
                if let Some(o) = &self.open {
                    ui.label(format!(
                        "{}{}   Page {} of {}   {}   Scale: {}   Zoom {:.0}%",
                        o.doc.project.name,
                        if o.doc.modified() { " *" } else { "" },
                        o.viewer.page + 1,
                        o.doc.pages.len(),
                        page_label(&o.doc, o.viewer.page),
                        o.page_scale_label(),
                        o.viewer.zoom * 100.0,
                    ));
                    let tool = match o.tools.tool {
                        Tool::Select => "Select".to_string(),
                        Tool::Calibrate => "Calibrate".to_string(),
                        Tool::AlignOverlay => "Align overlay".to_string(),
                        Tool::Zone => "Draw zone".to_string(),
                        Tool::Backout(_) => "Draw backout".to_string(),
                        Tool::PlaceMarker(g) => o.tools.marker_label(&o.doc, g),
                        Tool::Draw(id) => o.tools.draw_label(&o.doc, id),
                    };
                    ui.separator();
                    ui.label(tool);
                    if let Some(s) = o.tools.snap_text(&o.doc) {
                        ui.separator();
                        ui.label(s);
                    }
                    if let Some(r) = &o.tools.running_text {
                        ui.separator();
                        ui.strong(r);
                    }
                    if let Some(m) = &o.tools.message {
                        ui.separator();
                        ui.colored_label(Color32::from_rgb(220, 60, 40), m);
                    }
                } else {
                    ui.label("No project open");
                }
                if let Some(e) = &self.error {
                    ui.separator();
                    ui.colored_label(Color32::RED, e);
                } else if let Some(i) = &self.info {
                    ui.separator();
                    ui.label(i);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(format!("OpenTakeoff {}", rea_core::VERSION));
                });
            });
        });

        let mut export = false;
        if let Some(o) = &mut self.open {
            egui::Panel::left("side")
                .default_size(260.0)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut o.tab, Tab::Pages, "Pages");
                        ui.selectable_value(&mut o.tab, Tab::Conditions, "Conditions");
                    });
                    ui.separator();
                    match o.tab {
                        Tab::Pages => {
                            let mut counts: HashMap<Id, usize> = HashMap::new();
                            for t in &o.doc.takeoffs {
                                *counts.entry(t.page_id).or_default() += 1;
                            }
                            let mut go = None;
                            egui::ScrollArea::vertical().show(ui, |ui| {
                                for i in 0..o.doc.pages.len() {
                                    let mut text = page_label(&o.doc, i);
                                    if let Some(n) = counts.get(&o.doc.pages[i].id) {
                                        text = format!("{text}   ({n})");
                                    }
                                    if o.doc.pages[i].scale.is_none() {
                                        text = format!("{text}   no scale");
                                    }
                                    if ui.selectable_label(i == o.viewer.page, text).clicked() {
                                        go = Some(i);
                                    }
                                }
                            });
                            if let Some(i) = go {
                                o.go_to(i);
                            }
                        }
                        Tab::Conditions => {
                            let page = o.viewer.page;
                            o.conds
                                .panel(ui, &mut o.doc, &o.summary, &mut o.tools, page);
                        }
                    }
                });

            egui::Panel::right("summary")
                .default_size(420.0)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.heading("Summary");
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            export = ui
                                .button("Export to Excel...")
                                .on_hover_text("Write the Summary totals to an .xlsx file")
                                .clicked();
                        });
                    });
                    let page = o.viewer.page;
                    o.summary_ui
                        .typical
                        .show(ui, &mut o.doc, &mut o.tools, page);
                    o.summary_ui.show(ui, &mut o.doc, &o.summary, page);
                });
        }

        if export {
            self.export_excel();
        }

        let printed = self.print.show(
            &ctx,
            self.open.as_ref().map(|o| &o.doc),
            self.open.as_ref().map(|o| &o.viewer),
            self.open.as_ref().and_then(|o| o.path.as_deref()),
        );
        if let Some(msg) = printed {
            match msg {
                Ok(info) => {
                    self.info = Some(info);
                    self.error = None;
                }
                Err(e) => self.error = Some(e),
            }
        }

        // A Bid window edit is one undo step once no field has focus and nothing is dragged.
        let idle = ctx.memory(|m| m.focused().is_none()) && ctx.dragged_id().is_none();
        match &mut self.open {
            Some(o) => self.bid.sync(&mut o.doc, idle),
            None => {
                self.bid.take_changed();
                self.bid.take_commit(true);
            }
        }
        if let Some(msg) = self.bid.show(&ctx, self.open.as_ref().map(|o| &o.doc)) {
            match msg {
                Ok(info) => {
                    self.info = Some(info);
                    self.error = None;
                }
                Err(e) => self.error = Some(e),
            }
        }
        match &mut self.open {
            Some(o) => self.bid.sync(&mut o.doc, idle),
            None => {
                self.bid.take_changed();
                self.bid.take_commit(true);
            }
        }
        if let Some(msg) = self.packages.show(&ctx, self.open.as_ref().map(|o| &o.doc)) {
            match msg {
                Ok(info) => (self.info, self.error) = (Some(info), None),
                Err(e) => self.error = Some(e),
            }
        }
        if let Some(r) = self
            .masters
            .show(&ctx, self.open.as_mut().map(|o| &mut o.doc))
        {
            if r.estimate_changed {
                self.bid
                    .adopt(self.open.as_ref().and_then(|o| o.doc.estimate.clone()));
            }
            match r.message {
                Ok(info) => {
                    self.info = Some(info);
                    self.error = None;
                }
                Err(e) => self.error = Some(e),
            }
        }

        let mut failed = None;
        let mut start_open = false;
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(Color32::from_gray(90)))
            .show(ui, |ui| {
                let Some(o) = &mut self.open else {
                    ui.vertical_centered(|ui| {
                        ui.add_space(ui.available_height() * 0.35);
                        ui.heading("Open a project, an OST job or a plan PDF to begin");
                        if ui.button("Open...").clicked() {
                            start_open = true;
                        }
                    });
                    return;
                };
                let (view, resp) =
                    ui.allocate_exact_size(ui.available_size(), egui::Sense::click_and_drag());
                let ppp = ctx.pixels_per_point();

                // Find (Ctrl+F) and Back/Forward (Alt+Left/Right), taken before the
                // arrow keys reach the takeoff tools. OST-01-056, OST-08-036.
                if !dialog {
                    if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::F)) {
                        o.find.show_and_focus();
                    }
                    if !ctx.egui_wants_keyboard_input() {
                        let (b, f) = ctx.input_mut(|i| {
                            (
                                i.consume_key(egui::Modifiers::ALT, egui::Key::ArrowLeft),
                                i.consume_key(egui::Modifiers::ALT, egui::Key::ArrowRight),
                            )
                        });
                        if b || f {
                            o.nav_step(b);
                        }
                    }
                }

                // Keys work anywhere in the window unless a text box or dialog has focus.
                let mut keys = Keys::default();
                if !ctx.egui_wants_keyboard_input() && !dialog {
                    let (pg_up, pg_down, typed, k, v_key) = ctx.input(|i| {
                        let typed: String = i
                            .events
                            .iter()
                            .filter_map(|e| match e {
                                egui::Event::Text(t) => Some(t.as_str()),
                                _ => None,
                            })
                            .collect();
                        let none = i.modifiers.is_none();
                        (
                            i.key_pressed(egui::Key::PageUp),
                            i.key_pressed(egui::Key::PageDown),
                            typed,
                            Keys {
                                enter: i.key_pressed(egui::Key::Enter),
                                escape: i.key_pressed(egui::Key::Escape),
                                backspace: i.key_pressed(egui::Key::Backspace),
                                delete: i.key_pressed(egui::Key::Delete),
                                arrows: (
                                    i8::from(i.key_pressed(egui::Key::ArrowRight))
                                        - i8::from(i.key_pressed(egui::Key::ArrowLeft)),
                                    i8::from(i.key_pressed(egui::Key::ArrowDown))
                                        - i8::from(i.key_pressed(egui::Key::ArrowUp)),
                                ),
                                // Ctrl+C and Ctrl+V reach egui as copy and paste events,
                                // not key presses.
                                copy: i.events.iter().any(|e| matches!(e, egui::Event::Copy)),
                                paste: i.events.iter().any(|e| matches!(e, egui::Event::Paste(_))),
                                rotate: i.modifiers.command && i.key_pressed(egui::Key::R),
                                backout: none && i.key_pressed(egui::Key::B),
                                snap_toggle: none && i.key_pressed(egui::Key::S),
                                attach: none && i.key_pressed(egui::Key::A),
                            },
                            none && i.key_pressed(egui::Key::V),
                        )
                    });
                    keys = k;
                    if keys.copy {
                        // shortcut: egui only sends a paste event when the system
                        // clipboard holds text, so a copy puts a marker there. Upgrade if
                        // takeoff should go to the system clipboard for other programs.
                        ctx.copy_text("REA takeoff".into());
                    }
                    if pg_up {
                        o.go_to(o.viewer.page.saturating_sub(1));
                    }
                    if pg_down {
                        o.go_to(o.viewer.page + 1);
                    }
                    if v_key {
                        o.tools.set(Tool::Select);
                    }
                    let v = &mut o.viewer;
                    for c in typed.chars() {
                        match c {
                            '*' => v.fit_pending = true,
                            '+' | '=' => v.zoom_at(view, view.center(), 1.25),
                            '-' => v.zoom_at(view, view.center(), 0.8),
                            '/' => v.zoom_at(view, view.center(), 1.0 / v.zoom),
                            _ => continue,
                        }
                        v.last_input = Instant::now();
                    }
                }
                let v = &mut o.viewer;
                v.set_quarters(o.doc.page_quarters(v.page));
                if v.fit_pending {
                    v.fit(view);
                    v.fit_pending = false;
                }

                // Pan: right or middle drag, wheel, Shift+wheel. Zoom: Ctrl+wheel at the cursor.
                if resp.dragged_by(egui::PointerButton::Secondary)
                    || resp.dragged_by(egui::PointerButton::Middle)
                {
                    v.offset += resp.drag_delta();
                    v.last_input = Instant::now();
                }
                if resp.hovered() {
                    let (zoom, scroll, cursor) = ctx
                        .input(|i| (i.zoom_delta(), i.smooth_scroll_delta, i.pointer.hover_pos()));
                    if zoom != 1.0 {
                        v.zoom_at(view, cursor.unwrap_or(view.center()), zoom);
                        v.last_input = Instant::now();
                    }
                    if scroll != Vec2::ZERO {
                        v.offset += scroll;
                        v.last_input = Instant::now();
                    }
                }

                // Hot links follow on click with Select, Ctrl+click with any takeoff tool,
                // while no markup tool is on. OST-08-038.
                let plain = o.tools.tool == Tool::Select;
                if o.markup.tool == annotations::MarkTool::Off
                    && o.nav.handle(&o.doc, &mut o.viewer, view, &resp, plain)
                {
                    o.tools.reset();
                } else if !o.markup.handle(&mut o.doc, &o.viewer, view, &resp) {
                    o.tools.handle(&mut o.doc, &o.viewer, view, &resp, keys);
                }
                if let Some(n) = o.nav.note.take() {
                    o.tools.message = Some(n);
                }
                let hover = resp.hover_pos();
                o.tools.running_text = o.tools.running(
                    &o.doc,
                    o.viewer.page,
                    hover.map(|h| o.viewer.to_page(view, h)),
                );
                if matches!(
                    o.tools.tool,
                    Tool::Draw(_)
                        | Tool::Calibrate
                        | Tool::AlignOverlay
                        | Tool::Zone
                        | Tool::Backout(_)
                        | Tool::PlaceMarker(_)
                ) && resp.hovered()
                {
                    ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
                }

                // Again here: markup and tools may have changed the page this frame.
                o.viewer.set_quarters(o.doc.page_quarters(o.viewer.page));
                o.viewer.set_skew(o.doc.page_skew_deg(o.viewer.page));
                let file_page = o.doc.pages[o.viewer.page].file_page_index as usize;
                if let Err(e) = o.viewer.refresh(&ctx, view, ppp, file_page) {
                    failed = Some(e.to_string());
                }
                let painter = ui.painter_at(view);
                o.viewer.paint_plan(&painter, view);
                if let Some(ov) = o
                    .doc
                    .overlay(o.viewer.page)
                    .copied()
                    .filter(|ov| ov.visible)
                {
                    if let Some(oi) = o.doc.pages.iter().position(|p| p.id == ov.page_id) {
                        let ofp = o.doc.pages[oi].file_page_index as usize;
                        let compare = o.revs.compare_colors.then_some(viewer::OverlayCompare {
                            base_page: o.viewer.page,
                            base_file_page: file_page,
                            align: ov.align,
                        });
                        if let Err(e) = o.viewer.refresh_overlay(
                            &ctx,
                            oi,
                            ofp,
                            o.doc.page_skew_deg(oi),
                            compare,
                        ) {
                            failed = Some(e.to_string());
                        }
                        o.viewer.paint_overlay(&painter, view, oi, &ov.align);
                    }
                }
                tools::paint_zones(&painter, &o.viewer, view, &o.doc);
                o.viewer
                    .paint_takeoffs(&painter, view, &o.doc, o.tools.selected);
                o.tools.paint_selection(&painter, &o.viewer, view, &o.doc);
                tools::paint_attachments(&painter, &o.viewer, view, &o.doc);
                tools::paint_typical_markers(&painter, &o.viewer, view, &o.doc);
                o.tools.paint(&painter, &o.viewer, view, &o.doc, hover);
                o.markup.paint(&painter, &o.viewer, view, &o.doc, hover);
                o.find.paint(&painter, &o.viewer, view);
            });
        if let Some(e) = failed {
            self.error = Some(e);
        }
        if start_open {
            self.request(&ctx, Pending::Open);
        }

        if let Some(o) = &mut self.open {
            o.conds.windows(&ctx, &mut o.doc, &mut o.tools);
            o.calibration_dialog(&ctx);
            o.summary_ui.zone_dialog(&ctx, &mut o.doc, &mut o.tools);
            let page = o.viewer.page;
            o.tools.rotate_dialog(&ctx, &mut o.doc, page);
            o.tools.attach_dialog(&ctx, &mut o.doc);
            o.revs.window(&ctx, &o.doc, page);
            o.markup.window(&ctx, &mut o.doc, &mut o.viewer);
            o.find.window(&ctx, &o.doc, &mut o.viewer, &mut o.nav);
        }
        self.unsaved_prompt(&ctx);
    }
}
