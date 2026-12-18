//! The Print dialog (File menu Print and Print to PDF): plan pages with takeoff and markup,
//! or the quantity report. Thin glue: it picks the pages and a save path (or a temp file
//! for the printer, see `os_print`), renders each plan image through the viewer's opened
//! plan files, and hands the drawing to `print`. The printer list is read once per dialog
//! opening on a worker thread so the window does not wait on PowerShell.

use std::path::Path;
use std::sync::mpsc;

use eframe::egui;

use crate::doc::Doc;
use crate::print::{self, PageChoice, Paper, PlanRaster, PrintOptions};
use crate::viewer::Viewer;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum What {
    #[default]
    Pages,
    Report,
}

pub struct PrintUi {
    pub open: bool,
    what: What,
    pages: PageChoice,
    range: String,
    opts: PrintOptions,
    report_by_zone: bool,
    /// Set from the doc's legend switch when the dialog opens.
    synced: bool,
    /// Chosen printer; `None` is the default printer.
    printer: Option<String>,
    copies: u32,
    /// Installed printers, or why they could not be listed; `None` until read.
    printers: Option<Result<Vec<String>, String>>,
    printers_rx: Option<mpsc::Receiver<Result<Vec<String>, String>>>,
}

impl Default for PrintUi {
    fn default() -> Self {
        Self {
            open: false,
            what: What::Pages,
            pages: PageChoice::Current,
            range: "1".into(),
            opts: PrintOptions::default(),
            report_by_zone: false,
            synced: false,
            printer: None,
            copies: 1,
            printers: None,
            printers_rx: None,
        }
    }
}

impl PrintUi {
    /// The dialog. Returns a message for the status line once a print ran.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        doc: Option<&Doc>,
        viewer: Option<&Viewer>,
        project_path: Option<&Path>,
    ) -> Option<Result<String, String>> {
        if !self.open {
            self.synced = false;
            return None;
        }
        let (Some(doc), Some(viewer)) = (doc, viewer) else {
            self.open = false;
            return None;
        };
        if !self.synced {
            self.opts.legend = doc.markup.legend.visible;
            self.synced = true;
            self.refresh_printers();
        }
        self.poll_printers(ctx);
        let mut open = self.open;
        let mut go = false;
        let mut to_printer = false;
        egui::Window::new("Print")
            .open(&mut open)
            .default_width(340.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.radio_value(&mut self.what, What::Pages, "Plan pages");
                    ui.radio_value(&mut self.what, What::Report, "Quantity report");
                });
                ui.separator();
                match self.what {
                    What::Pages => self.page_controls(ui),
                    What::Report => {
                        ui.checkbox(&mut self.report_by_zone, "Group by zone");
                        ui.label("Letter pages: condition, name and Qty 1 to 3.");
                    }
                }
                ui.separator();
                self.printer_controls(ui);
                ui.horizontal(|ui| {
                    go = ui.button("Save PDF...").clicked();
                    to_printer = ui
                        .button("Print...")
                        .on_hover_text("Chosen printer, through the PDF program (Windows)")
                        .clicked();
                });
            });
        self.open = open;
        let report = self.what == What::Report;
        if to_printer {
            let path = crate::os_print::temp_pdf_path(&doc.project.name);
            return Some(self.write(doc, viewer, &path, report).and_then(|_| {
                self.open = false;
                crate::os_print::send(&path, self.printer.as_deref(), self.copies)
            }));
        }
        if !go {
            return None;
        }
        let mut dialog = rfd::FileDialog::new()
            .set_title("Print to PDF")
            .add_filter("PDF document", &["pdf"])
            .set_file_name(print::file_name(&doc.project.name, report));
        if let Some(dir) = project_path.and_then(Path::parent) {
            dialog = dialog.set_directory(dir);
        }
        let path = dialog.save_file()?.with_extension("pdf");
        let result = self.write(doc, viewer, &path, report);
        if result.is_ok() {
            self.open = false;
        }
        Some(result)
    }

    /// Writes the chosen pages or the report to the PDF at `path`.
    fn write(
        &mut self,
        doc: &Doc,
        viewer: &Viewer,
        path: &Path,
        report: bool,
    ) -> Result<String, String> {
        self.opts.date = crate::excel::today();
        if report {
            self.print_report(doc, path)
        } else {
            self.print_pages(doc, viewer, path)
        }
    }

    /// Starts reading the installed printers on a worker thread.
    fn refresh_printers(&mut self) {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(crate::os_print::list_printers());
        });
        self.printers = None;
        self.printers_rx = Some(rx);
    }

    /// Picks up the printer list once the worker has it.
    fn poll_printers(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.printers_rx else {
            return;
        };
        match rx.try_recv() {
            Ok(list) => {
                // A printer that went away falls back to the default.
                if let (Some(p), Ok(names)) = (&self.printer, &list) {
                    if !names.contains(p) {
                        self.printer = None;
                    }
                }
                self.printers = Some(list);
                self.printers_rx = None;
            }
            Err(mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(200));
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                self.printers = Some(Err("Could not list printers.".into()));
                self.printers_rx = None;
            }
        }
    }

    fn printer_controls(&mut self, ui: &mut egui::Ui) {
        const DEFAULT: &str = "Default printer";
        ui.horizontal(|ui| {
            egui::ComboBox::from_label("Printer")
                .selected_text(self.printer.as_deref().unwrap_or(DEFAULT))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.printer, None, DEFAULT);
                    if let Some(Ok(names)) = &self.printers {
                        for name in names {
                            ui.selectable_value(&mut self.printer, Some(name.clone()), name);
                        }
                    }
                });
            if ui
                .add_enabled(self.printers_rx.is_none(), egui::Button::new("Refresh"))
                .on_hover_text("Read the installed printers again")
                .clicked()
            {
                self.refresh_printers();
            }
        });
        match &self.printers {
            None => {
                ui.weak("Reading printers...");
            }
            Some(Err(e)) => {
                ui.weak(e.as_str());
            }
            Some(Ok(_)) => {}
        }
        ui.horizontal(|ui| {
            ui.label("Copies");
            ui.add(egui::DragValue::new(&mut self.copies).range(1..=crate::os_print::MAX_COPIES));
        });
        self.copies = crate::os_print::clamp_copies(self.copies);
    }

    fn page_controls(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.radio_value(&mut self.pages, PageChoice::Current, "Current page");
            ui.radio_value(&mut self.pages, PageChoice::All, "All pages");
        });
        ui.horizontal(|ui| {
            ui.radio_value(&mut self.pages, PageChoice::Range, "Pages");
            ui.add_enabled(
                self.pages == PageChoice::Range,
                egui::TextEdit::singleline(&mut self.range).hint_text("1-3, 5"),
            );
        });
        egui::ComboBox::from_label("Paper")
            .selected_text(self.opts.paper.label())
            .show_ui(ui, |ui| {
                for p in Paper::ALL {
                    ui.selectable_value(&mut self.opts.paper, p, p.label());
                }
            });
        ui.add(egui::Slider::new(&mut self.opts.dpi, 72.0..=300.0).text("Plan DPI"));
        ui.add(egui::Slider::new(&mut self.opts.fill_alpha, 0.0..=1.0).text("Area fill"));
        ui.add(egui::Slider::new(&mut self.opts.line_width, 0.25..=6.0).text("Line width pt"));
        ui.add(egui::Slider::new(&mut self.opts.marker_size, 3.0..=24.0).text("Count marker pt"));
        ui.checkbox(&mut self.opts.annotations, "Annotations");
        ui.checkbox(&mut self.opts.legend, "Legend");
        ui.checkbox(&mut self.opts.header_footer, "Header and footer");
    }

    fn print_report(&self, doc: &Doc, path: &Path) -> Result<String, String> {
        let rows = doc.summary();
        let zones = if self.report_by_zone {
            Some(doc.zone_summary()?)
        } else {
            None
        };
        let pdf = print::report_pdf(&doc.project.name, &self.opts.date, &rows, zones.as_deref())
            .map_err(|e| e.to_string())?;
        pdf.save(path)
            .map_err(|e| format!("Could not print {}: {e}", path.display()))?;
        Ok(format!("Printed the quantity report to {}", path.display()))
    }

    // shortcut: renders on the UI thread, so the window waits while a large set prints;
    // move to a worker thread with progress if long jobs become common.
    fn print_pages(&self, doc: &Doc, viewer: &Viewer, path: &Path) -> Result<String, String> {
        let pages = print::chosen_pages(self.pages, &self.range, viewer.page, doc.pages.len())
            .map_err(|e| e.to_string())?;
        let mut pdf = rea_export::pdf_out::PdfDoc::new();
        pdf.title = Some(format!("{} Plans", doc.project.name));
        let mut blank = Vec::new();
        for (n, &i) in pages.iter().enumerate() {
            let page = &doc.pages[i];
            let file_page = page.file_page_index as usize;
            let plan = viewer.plan_for(i);
            let size = plan
                .and_then(|f| f.page_size(file_page))
                .map_or((page.width, page.height), |(w, h)| {
                    (f64::from(w), f64::from(h))
                });
            let q = doc.page_quarters(i);
            let turn = crate::page_turn::PageTurn::new(size, q);
            let l = print::layout(turn.view_size(), self.opts.paper, self.opts.header_footer);
            let raster = plan.and_then(|f| {
                let img = f
                    .render_page_deskewed(
                        file_page,
                        print::render_scale(&l, self.opts.dpi),
                        doc.page_skew_deg(i),
                    )
                    .ok()?;
                let img = crate::plan::turn(img, q);
                Some(PlanRaster {
                    width: img.width as u32,
                    height: img.height as u32,
                    rgb: rea_export::pdf_out::rgba_on_white(&img.rgba),
                })
            });
            if raster.is_none() {
                blank.push(i + 1);
            }
            print::draw_page(
                &mut pdf,
                doc,
                i,
                size,
                raster.as_ref(),
                &self.opts,
                n + 1,
                pages.len(),
            )
            .map_err(|e| e.to_string())?;
        }
        pdf.save(path)
            .map_err(|e| format!("Could not print {}: {e}", path.display()))?;
        let mut msg = format!("Printed {} page(s) to {}", pages.len(), path.display());
        if !blank.is_empty() {
            let list: Vec<String> = blank.iter().map(|p| p.to_string()).collect();
            msg.push_str(&format!(
                " (no plan image on page {}; takeoff only)",
                list.join(", ")
            ));
        }
        Ok(msg)
    }
}
