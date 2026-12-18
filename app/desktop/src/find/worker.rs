//! Page text for Find Text read off the UI thread (OST-01-056). A search hands the pages
//! whose text is not cached yet to one background thread, which opens its own copy of each
//! plan file (Pdfium calls take turns through the lock in `rea-pdf`) and sends each page's
//! words back over a channel as it finishes. A new search drops the old run, which tells
//! its thread to stop. Page text stays cached per plan file for the rest of the session.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;

use rea_core::text_find::TextRect;

use crate::plan::PlanSource;

/// What one plan page holds for searching.
#[derive(Debug, Clone, PartialEq)]
pub enum PageText {
    /// Words with their boxes in page points as displayed.
    Words(Vec<(String, TextRect)>),
    /// A raster plan page (TIFF, PNG, JPEG): no text layer.
    Image,
    /// A PDF page with no text layer (a scan saved as PDF).
    Empty,
}

/// One page of one plan file.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TextKey {
    pub path: PathBuf,
    pub file_page: usize,
}

/// Page text read so far, per plan file.
// shortcut: kept for the whole session and keyed by path only, so a plan file replaced
// on disk under the same name keeps its old text until restart; add the file's modified
// time to the key if replaced plans turn up.
#[derive(Default)]
pub struct TextStore {
    files: HashMap<PathBuf, HashMap<usize, PageText>>,
}

impl TextStore {
    pub fn get(&self, key: &TextKey) -> Option<&PageText> {
        self.files.get(&key.path)?.get(&key.file_page)
    }

    pub fn insert(&mut self, key: TextKey, text: PageText) {
        self.files
            .entry(key.path)
            .or_default()
            .insert(key.file_page, text);
    }
}

/// A page the worker should read: project page index and where its text lives.
#[derive(Debug, Clone)]
pub struct Job {
    pub page: usize,
    pub key: TextKey,
}

/// One finished page from the worker; `text` is `None` when the page could not be read.
#[derive(Debug)]
pub struct PageDone {
    pub page: usize,
    pub key: TextKey,
    pub text: Option<PageText>,
}

/// Count of pages done in one search, and the flag that stops its worker. Dropping it (a
/// new search replaces it, or the window goes away) cancels the worker.
#[derive(Debug)]
pub struct Progress {
    pub total: usize,
    pub done: usize,
    cancel: Arc<AtomicBool>,
}

impl Progress {
    pub fn new(total: usize) -> (Progress, Arc<AtomicBool>) {
        let cancel = Arc::new(AtomicBool::new(false));
        (
            Progress {
                total,
                done: 0,
                cancel: cancel.clone(),
            },
            cancel,
        )
    }

    pub fn finished(&self) -> bool {
        self.done >= self.total
    }

    /// Status line while pages are still being read.
    pub fn label(&self) -> Option<String> {
        (!self.finished()).then(|| {
            format!(
                "Searching page {} of {}...",
                (self.done + 1).min(self.total),
                self.total
            )
        })
    }
}

impl Drop for Progress {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// A running search: its progress and the channel its pages arrive on.
pub struct Run {
    pub progress: Progress,
    pub rx: Receiver<PageDone>,
}

/// Reads `jobs` in order with `read`, sending each page as it finishes. Stops early when
/// `cancel` is set or the receiver is gone.
pub fn work(
    jobs: Vec<Job>,
    cancel: &AtomicBool,
    tx: &Sender<PageDone>,
    mut read: impl FnMut(&TextKey) -> Option<PageText>,
    mut wake: impl FnMut(),
) {
    for job in jobs {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        let text = read(&job.key);
        let sent = tx.send(PageDone {
            page: job.page,
            key: job.key,
            text,
        });
        if sent.is_err() {
            return;
        }
        wake();
    }
}

/// Reads a page from a plan file, opening each file once per run.
fn read_page(files: &mut HashMap<PathBuf, Option<PlanSource>>, key: &TextKey) -> Option<PageText> {
    if rea_image::is_image_path(&key.path) {
        return Some(PageText::Image);
    }
    let file = files
        .entry(key.path.clone())
        .or_insert_with(|| PlanSource::open(&key.path).ok())
        .as_ref()?;
    match file.page_words(key.file_page) {
        Ok(None) => Some(PageText::Image),
        Ok(Some(w)) if w.is_empty() => Some(PageText::Empty),
        Ok(Some(w)) => Some(PageText::Words(w)),
        Err(_) => None,
    }
}

/// Starts a background run over `jobs`; `ctx` is asked to repaint as pages finish.
pub fn spawn(jobs: Vec<Job>, ctx: eframe::egui::Context) -> Run {
    let (progress, cancel) = Progress::new(jobs.len());
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        // The thread's own plan files, opened and closed here only.
        let mut files = HashMap::new();
        work(
            jobs,
            &cancel,
            &tx,
            |k| read_page(&mut files, k),
            || ctx.request_repaint(),
        );
    });
    Run { progress, rx }
}

/// Whether `path` is a raster plan, which has no text to read.
pub fn is_image(path: &Path) -> bool {
    rea_image::is_image_path(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(n: usize) -> TextKey {
        TextKey {
            path: PathBuf::from("a.pdf"),
            file_page: n,
        }
    }

    fn jobs(n: usize) -> Vec<Job> {
        (0..n)
            .map(|i| Job {
                page: i,
                key: key(i),
            })
            .collect()
    }

    #[test]
    fn progress_label_counts_up_and_ends() {
        let (mut p, _) = Progress::new(3);
        assert_eq!(p.label().as_deref(), Some("Searching page 1 of 3..."));
        p.done = 2;
        assert_eq!(p.label().as_deref(), Some("Searching page 3 of 3..."));
        p.done = 3;
        assert!(p.finished() && p.label().is_none());
        let (empty, _) = Progress::new(0);
        assert!(empty.finished());
    }

    #[test]
    fn replacing_a_run_cancels_the_old_worker() {
        let (first, flag) = Progress::new(5);
        assert!(!flag.load(Ordering::Relaxed));
        let mut current = Some(first);
        assert_eq!(current.as_ref().map(|p| p.total), Some(5));
        current.replace(Progress::new(2).0);
        assert!(flag.load(Ordering::Relaxed));
        assert_eq!(current.map(|p| p.total), Some(2));
    }

    #[test]
    fn worker_sends_pages_in_order_and_stops_on_cancel() {
        let (tx, rx) = mpsc::channel();
        let cancel = AtomicBool::new(false);
        let mut wakes = 0;
        work(
            jobs(3),
            &cancel,
            &tx,
            |k| {
                (k.file_page != 1)
                    .then(|| PageText::Words(vec![("A".into(), TextRect::new(0.0, 0.0, 1.0, 1.0))]))
            },
            || wakes += 1,
        );
        let got: Vec<_> = rx.try_iter().collect();
        assert_eq!(got.iter().map(|d| d.page).collect::<Vec<_>>(), [0, 1, 2]);
        assert!(got[1].text.is_none(), "an unreadable page arrives as None");
        assert_eq!(wakes, 3);

        // Cancel after the first page: nothing more is read.
        let mut reads = 0;
        work(
            jobs(4),
            &cancel,
            &tx,
            |_| {
                reads += 1;
                cancel.store(true, Ordering::Relaxed);
                Some(PageText::Empty)
            },
            || {},
        );
        assert_eq!(reads, 1);
        assert_eq!(rx.try_iter().count(), 1);
    }

    #[test]
    fn worker_stops_when_the_search_is_gone() {
        let (tx, rx) = mpsc::channel();
        drop(rx);
        let mut reads = 0;
        work(
            jobs(4),
            &AtomicBool::new(false),
            &tx,
            |_| {
                reads += 1;
                Some(PageText::Empty)
            },
            || {},
        );
        assert_eq!(reads, 1);
    }

    #[test]
    fn store_keeps_text_per_file_and_page() {
        let mut s = TextStore::default();
        s.insert(key(2), PageText::Empty);
        let other = TextKey {
            path: PathBuf::from("b.pdf"),
            file_page: 2,
        };
        s.insert(other.clone(), PageText::Image);
        assert_eq!(s.get(&key(2)), Some(&PageText::Empty));
        assert_eq!(s.get(&other), Some(&PageText::Image));
        assert_eq!(s.get(&key(1)), None);
    }
}
