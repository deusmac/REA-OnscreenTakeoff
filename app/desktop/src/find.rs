//! Find Text window (Ctrl+F): searches the text layer of every plan page, lists hits by
//! page, jumps and zooms to a picked hit and highlights the hits on the shown page.
//! Search logic lives in `rea_core::text_find`; PDF text comes through `plan.rs`, read by
//! a background worker (`find::worker`) with progress, cached per plan file.
//! OST-01-056.

use std::cell::Cell;

use eframe::egui::{self, Color32, Rect, Stroke};
use rea_core::model::Point;
use rea_core::text_find::{find_text, FindOptions, TextHit, TextRect, TextRun};

use crate::doc::Doc;
use crate::links::{self, Nav};
use crate::viewer::Viewer;

mod worker;

use std::path::PathBuf;

use worker::{Job, PageText, Run, TextKey, TextStore};

/// Pages a search could not look in, by reason.
#[derive(Default)]
struct Skipped {
    /// Pages from raster plans, which have no text.
    image: usize,
    /// PDF pages with no text layer (scans saved as PDF).
    empty: usize,
    /// Pages whose plan file is missing or failed to read.
    unread: usize,
}

#[derive(Default)]
pub struct FindUi {
    pub open: bool,
    query: String,
    whole_word: bool,
    /// Page text read so far, per plan file; reused by later searches.
    store: TextStore,
    /// The search still reading pages in the background, if any.
    run: Option<Run>,
    skipped: Skipped,
    hits: Vec<TextHit>,
    picked: Option<usize>,
    focus: bool,
    searched: bool,
    view_rect: Cell<Option<Rect>>,
}

impl FindUi {
    /// Opens the window with the query box focused (Ctrl+F).
    pub fn show_and_focus(&mut self) {
        self.open = true;
        self.focus = true;
    }

    /// Starts a search: cached pages are searched at once, the rest are read by a worker
    /// and searched as they arrive (see `poll`). Replacing `run` cancels an older search.
    fn search(&mut self, ctx: &egui::Context, doc: &Doc, viewer: &Viewer) {
        self.run = None;
        self.hits.clear();
        self.skipped = Skipped::default();
        self.picked = None;
        self.searched = true;
        let mut jobs = Vec::new();
        for (i, p) in doc.pages.iter().enumerate() {
            if viewer.plan_for(i).is_none() {
                self.skipped.unread += 1;
                continue;
            }
            let key = TextKey {
                path: PathBuf::from(&p.file_path),
                file_page: p.file_page_index as usize,
            };
            if worker::is_image(&key.path) {
                self.skipped.image += 1;
            } else if let Some(text) = self.store.get(&key) {
                let text = text.clone();
                self.add_page(i, Some(&text));
            } else {
                jobs.push(Job { page: i, key });
            }
        }
        if !jobs.is_empty() {
            self.run = Some(worker::spawn(jobs, ctx.clone()));
        }
    }

    /// Takes in the pages the worker has finished since the last frame.
    fn poll(&mut self) {
        let Some(run) = &mut self.run else {
            return;
        };
        let done: Vec<_> = run.rx.try_iter().collect();
        run.progress.done += done.len();
        let finished = run.progress.finished();
        for d in done {
            if let Some(text) = &d.text {
                self.store.insert(d.key, text.clone());
            }
            self.add_page(d.page, d.text.as_ref());
        }
        if finished {
            self.run = None;
        }
    }

    /// Counts or searches one page's text and files its hits in page order.
    fn add_page(&mut self, page: usize, text: Option<&PageText>) {
        let words = match text {
            None => {
                self.skipped.unread += 1;
                return;
            }
            Some(PageText::Image) => {
                self.skipped.image += 1;
                return;
            }
            Some(PageText::Empty) => {
                self.skipped.empty += 1;
                return;
            }
            Some(PageText::Words(w)) => w,
        };
        let runs: Vec<TextRun> = words
            .iter()
            .map(|(text, rect)| TextRun {
                page,
                text: text.clone(),
                rect: *rect,
            })
            .collect();
        let found = find_text(
            &runs,
            &self.query,
            FindOptions {
                whole_word: self.whole_word,
            },
        );
        let at = self.hits.partition_point(|h| h.page <= page);
        if let Some(p) = &mut self.picked {
            if *p >= at {
                *p += found.len();
            }
        }
        self.hits.splice(at..at, found);
    }

    fn jump(&mut self, i: usize, doc: &Doc, viewer: &mut Viewer, nav: &mut Nav) {
        let (Some(h), Some(view)) = (self.hits.get(i), self.view_rect.get()) else {
            return;
        };
        // Zoom out around the word so a little of the sheet shows.
        let pad = h.rect.height().max(h.rect.width() / 4.0) * 6.0;
        let region = [
            Point {
                x: h.rect.x0 - pad,
                y: h.rect.y0 - pad,
            },
            Point {
                x: h.rect.x1 + pad,
                y: h.rect.y1 + pad,
            },
        ];
        nav.record_jump(doc, viewer);
        links::show(viewer, doc, view, h.page, Some(region));
        self.picked = Some(i);
    }

    /// The Find Text window.
    pub fn window(&mut self, ctx: &egui::Context, doc: &Doc, viewer: &mut Viewer, nav: &mut Nav) {
        self.poll();
        if !self.open {
            return;
        }
        let mut open = self.open;
        let mut go = None;
        egui::Window::new("Find text")
            .open(&mut open)
            .default_width(320.0)
            .show(ctx, |ui| {
                let mut run = false;
                ui.horizontal(|ui| {
                    let r = ui.text_edit_singleline(&mut self.query);
                    if self.focus {
                        r.request_focus();
                        self.focus = false;
                    }
                    run |= r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    run |= ui.button("Find").clicked();
                });
                run |= ui
                    .checkbox(&mut self.whole_word, "Whole words only")
                    .changed()
                    && self.searched;
                if run {
                    self.search(ctx, doc, viewer);
                }
                if let Some(l) = self.run.as_ref().and_then(|r| r.progress.label()) {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(l);
                    });
                }
                let c = &self.skipped;
                if c.image > 0 {
                    ui.label(format!(
                        "{} page(s) are images (TIFF, PNG, JPEG) and have no text to search.",
                        c.image
                    ));
                }
                if c.empty > 0 {
                    ui.label(format!(
                        "{} PDF page(s) have no text layer (scanned sheets).",
                        c.empty
                    ));
                }
                if c.unread > 0 {
                    ui.label(format!(
                        "{} page(s) could not be read (plan file missing).",
                        c.unread
                    ));
                }
                if self.searched && self.run.is_some() {
                    ui.label(format!("{} match(es) so far.", self.hits.len()));
                } else if self.searched {
                    ui.label(match self.hits.len() {
                        0 => "No matches.".to_string(),
                        1 => "1 match.".to_string(),
                        n => format!("{n} matches."),
                    });
                }
                egui::ScrollArea::vertical()
                    .max_height(360.0)
                    .show(ui, |ui| {
                        let mut last_page = None;
                        for (i, h) in self.hits.iter().enumerate() {
                            if last_page != Some(h.page) {
                                let count = self.hits.iter().filter(|x| x.page == h.page).count();
                                let name = doc
                                    .pages
                                    .get(h.page)
                                    .map_or_else(String::new, |p| links::page_name(doc, p.id));
                                ui.strong(format!("{name} ({count})"));
                                last_page = Some(h.page);
                            }
                            if ui
                                .selectable_label(
                                    self.picked == Some(i),
                                    format!("  {}", h.context),
                                )
                                .clicked()
                            {
                                go = Some(i);
                            }
                        }
                    });
            });
        if let Some(i) = go {
            self.jump(i, doc, viewer, nav);
        }
        self.open = open;
    }

    /// Highlights the hits on the shown page; the picked one stronger.
    pub fn paint(&self, painter: &egui::Painter, viewer: &Viewer, view: Rect) {
        self.view_rect.set(Some(view));
        if !self.open {
            return;
        }
        let sc = |r: &TextRect| {
            Rect::from_two_pos(
                viewer.to_screen(view, Point { x: r.x0, y: r.y0 }),
                viewer.to_screen(view, Point { x: r.x1, y: r.y1 }),
            )
            .expand(2.0)
        };
        for (i, h) in self.hits.iter().enumerate() {
            if h.page != viewer.page {
                continue;
            }
            let strong = self.picked == Some(i);
            let fill = Color32::from_rgba_unmultiplied(255, 230, 0, if strong { 110 } else { 60 });
            let edge = if strong {
                Color32::from_rgb(230, 120, 0)
            } else {
                Color32::from_rgb(200, 170, 0)
            };
            for b in &h.boxes {
                let r = sc(b);
                painter.rect_filled(r, 1.0, fill);
                painter.rect_stroke(r, 1.0, Stroke::new(1.5, edge), egui::StrokeKind::Outside);
            }
        }
    }
}
