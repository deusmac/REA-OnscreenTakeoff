//! Find Text window (Ctrl+F): searches the text layer of every plan page, lists hits by
//! page, jumps and zooms to a picked hit and highlights the hits on the shown page.
//! Search logic lives in `rea_core::text_find`; PDF text comes through `plan.rs`.
//! OST-01-056.

use std::cell::Cell;

use eframe::egui::{self, Color32, Rect, Stroke};
use rea_core::model::Point;
use rea_core::text_find::{find_text, FindOptions, TextHit, TextRect, TextRun};

use crate::doc::Doc;
use crate::links::{self, Nav};
use crate::viewer::Viewer;

/// Page text read once per opened project.
// shortcut: reads every page on the first search, on the UI thread (Pdfium is single
// threaded here); move to a worker with progress if large sets feel slow.
struct TextCache {
    runs: Vec<TextRun>,
    /// Pages from raster plans, which have no text.
    image_pages: usize,
    /// PDF pages with no text layer (scans saved as PDF).
    empty_pages: usize,
    /// Pages whose plan file is missing or failed to read.
    unread_pages: usize,
    /// Project page count when read; pages added later (new revisions) trigger a re-read.
    page_count: usize,
}

fn read_text(doc: &Doc, viewer: &Viewer) -> TextCache {
    let mut c = TextCache {
        runs: Vec::new(),
        image_pages: 0,
        empty_pages: 0,
        unread_pages: 0,
        page_count: doc.pages.len(),
    };
    for (i, p) in doc.pages.iter().enumerate() {
        let Some(plan) = viewer.plan_for(i) else {
            c.unread_pages += 1;
            continue;
        };
        match plan.page_words(p.file_page_index as usize) {
            Ok(None) => c.image_pages += 1,
            Ok(Some(words)) if words.is_empty() => c.empty_pages += 1,
            Ok(Some(words)) => c.runs.extend(words.into_iter().map(|(text, rect)| TextRun {
                page: i,
                text,
                rect,
            })),
            Err(_) => c.unread_pages += 1,
        }
    }
    c
}

#[derive(Default)]
pub struct FindUi {
    pub open: bool,
    query: String,
    whole_word: bool,
    cache: Option<TextCache>,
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

    fn search(&mut self, doc: &Doc, viewer: &Viewer) {
        if self
            .cache
            .as_ref()
            .is_some_and(|c| c.page_count != doc.pages.len())
        {
            self.cache = None;
        }
        let cache = self.cache.get_or_insert_with(|| read_text(doc, viewer));
        self.hits = find_text(
            &cache.runs,
            &self.query,
            FindOptions {
                whole_word: self.whole_word,
            },
        );
        self.picked = None;
        self.searched = true;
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
                    self.search(doc, viewer);
                }
                if let Some(c) = &self.cache {
                    if c.image_pages > 0 {
                        ui.label(format!(
                            "{} page(s) are images (TIFF, PNG, JPEG) and have no text to search.",
                            c.image_pages
                        ));
                    }
                    if c.empty_pages > 0 {
                        ui.label(format!(
                            "{} PDF page(s) have no text layer (scanned sheets).",
                            c.empty_pages
                        ));
                    }
                    if c.unread_pages > 0 {
                        ui.label(format!(
                            "{} page(s) could not be read (plan file missing).",
                            c.unread_pages
                        ));
                    }
                }
                if self.searched {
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
