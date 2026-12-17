//! Find Text on plans (OST-01-056, Ctrl+F): the page words that the PDF reader extracts,
//! moved into page points as displayed, and the search over them. No PDF code here, so the
//! search is testable everywhere; `rea-pdf` only hands over characters and their boxes.
//!
//! Page points as displayed: origin at the top-left of the page after its rotation, y down,
//! the same space as takeoff and markup.

/// An axis-aligned box in page points as displayed, `x0 <= x1` and `y0 <= y1`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextRect {
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
}

impl TextRect {
    /// Box spanned by two corners in any order.
    pub fn new(ax: f64, ay: f64, bx: f64, by: f64) -> Self {
        TextRect {
            x0: ax.min(bx),
            y0: ay.min(by),
            x1: ax.max(bx),
            y1: ay.max(by),
        }
    }

    pub fn width(&self) -> f64 {
        self.x1 - self.x0
    }

    pub fn height(&self) -> f64 {
        self.y1 - self.y0
    }

    /// Smaller side: the line height of horizontal text, the line width of vertical text.
    fn thickness(&self) -> f64 {
        self.width().min(self.height())
    }

    pub fn union(&self, o: &TextRect) -> TextRect {
        TextRect {
            x0: self.x0.min(o.x0),
            y0: self.y0.min(o.y0),
            x1: self.x1.max(o.x1),
            y1: self.y1.max(o.y1),
        }
    }

    fn is_finite(&self) -> bool {
        [self.x0, self.y0, self.x1, self.y1]
            .iter()
            .all(|v| v.is_finite())
    }

    /// Horizontal and vertical gaps to `o`; zero where they overlap on that axis.
    fn gaps(&self, o: &TextRect) -> (f64, f64) {
        let dx = (o.x0 - self.x1).max(self.x0 - o.x1).max(0.0);
        let dy = (o.y0 - self.y1).max(self.y0 - o.y1).max(0.0);
        (dx, dy)
    }
}

/// How one PDF page maps onto the page as displayed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PdfPageFrame {
    /// Clockwise quarter turns the page is shown at (PDF /Rotate divided by 90).
    pub quarter_turns: u8,
    /// Lower-left corner of the visible (crop) box in PDF user space.
    pub origin: (f64, f64),
    /// Width and height as displayed, rotation applied.
    pub display_size: (f64, f64),
}

impl PdfPageFrame {
    /// Maps a PDF user-space box (origin bottom-left, y up, before page rotation) to page
    /// points as displayed.
    pub fn to_display(&self, left: f64, bottom: f64, right: f64, top: f64) -> TextRect {
        let (dw, dh) = self.display_size;
        let q = self.quarter_turns % 4;
        // Size before rotation.
        let (w0, h0) = if q % 2 == 1 { (dh, dw) } else { (dw, dh) };
        let map = |px: f64, py: f64| {
            let (x, y) = (px - self.origin.0, py - self.origin.1);
            match q {
                0 => (x, h0 - y),
                1 => (y, x),
                2 => (w0 - x, y),
                _ => (h0 - y, w0 - x),
            }
        };
        let (ax, ay) = map(left, bottom);
        let (bx, by) = map(right, top);
        TextRect::new(ax, ay, bx, by)
    }
}

/// Groups page characters, in reader order and already in display points, into words.
/// A word ends at whitespace, at a control character, or where the next character is not
/// next to the previous one (a new line or a far column).
// shortcut: proximity is a fixed one-character-height gap; tune with real plan sets that
// set letters with wide tracking.
pub fn words_from_chars(chars: &[(char, TextRect)]) -> Vec<(String, TextRect)> {
    let mut out = Vec::new();
    let mut word = String::new();
    let mut rect: Option<TextRect> = None;
    let mut last: Option<TextRect> = None;
    let flush = |word: &mut String, rect: &mut Option<TextRect>, out: &mut Vec<_>| {
        if let Some(r) = rect.take() {
            if !word.is_empty() {
                out.push((std::mem::take(word), r));
            }
        }
        word.clear();
    };
    for (c, r) in chars {
        if c.is_whitespace() || c.is_control() || !r.is_finite() {
            flush(&mut word, &mut rect, &mut out);
            last = None;
            continue;
        }
        if let Some(prev) = last {
            let (dx, dy) = prev.gaps(r);
            let size = prev.width().max(prev.height()).max(r.thickness());
            if dx > size || dy > size {
                flush(&mut word, &mut rect, &mut out);
            }
        }
        word.push(*c);
        rect = Some(rect.map_or(*r, |w| w.union(r)));
        last = Some(*r);
    }
    flush(&mut word, &mut rect, &mut out);
    out
}

/// One piece of page text: a word or a run of words, with its box.
#[derive(Debug, Clone, PartialEq)]
pub struct TextRun {
    /// Project page index.
    pub page: usize,
    pub text: String,
    pub rect: TextRect,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FindOptions {
    /// Match whole words only; otherwise a query word may sit inside a page word ("door"
    /// finds "DOORS").
    pub whole_word: bool,
}

/// One match: the page words it covers.
#[derive(Debug, Clone, PartialEq)]
pub struct TextHit {
    pub page: usize,
    /// Box around the whole match, to zoom to.
    pub rect: TextRect,
    /// One box per matched word, to highlight.
    pub boxes: Vec<TextRect>,
    /// The matched words as printed on the page.
    pub text: String,
    /// The match with up to three words either side, for the hit list.
    pub context: String,
}

struct Word {
    page: usize,
    text: String,
    lower: String,
    rect: TextRect,
}

/// Splits a run into words, sharing its box out by character count along its long side.
fn split_run(run: &TextRun, out: &mut Vec<Word>) {
    let total = run.text.chars().count().max(1) as f64;
    let r = run.rect;
    let along_x = r.width() >= r.height();
    let mut pos = 0usize;
    let mut start: Option<usize> = None;
    let mut cur = String::new();
    let push = |cur: &mut String, from: usize, to: usize, out: &mut Vec<Word>| {
        let (t0, t1) = (from as f64 / total, to as f64 / total);
        let rect = if along_x {
            TextRect::new(r.x0 + r.width() * t0, r.y0, r.x0 + r.width() * t1, r.y1)
        } else {
            TextRect::new(r.x0, r.y0 + r.height() * t0, r.x1, r.y0 + r.height() * t1)
        };
        let text = std::mem::take(cur);
        out.push(Word {
            page: run.page,
            lower: text.to_lowercase(),
            text,
            rect,
        });
    };
    for c in run.text.chars() {
        if c.is_whitespace() {
            if let Some(s) = start.take() {
                push(&mut cur, s, pos, out);
            }
        } else {
            start.get_or_insert(pos);
            cur.push(c);
        }
        pos += 1;
    }
    if let Some(s) = start {
        push(&mut cur, s, pos, out);
    }
}

fn trim_punct(s: &str) -> &str {
    s.trim_matches(|c: char| !c.is_alphanumeric())
}

/// Whether consecutive words `a` then `b` read as one phrase: side by side on a line, or
/// `b` starting the next line.
// shortcut: no column detection; a phrase may join the end of one column to a word just
// below it in the next. Upgrade with a layout pass when plans show false phrase hits.
fn adjacent(a: &Word, b: &Word) -> bool {
    if a.page != b.page {
        return false;
    }
    let t = a.rect.thickness().max(b.rect.thickness());
    let (dx, dy) = a.rect.gaps(&b.rect);
    (dx <= 2.0 * t && dy <= 2.0 * t) || (b.rect.y0 > a.rect.y0 && dy <= t)
}

/// Finds `query` in the page text, ignoring case. A query of several words matches the
/// same words in a row, even across runs and line breaks; without `whole_word` the first
/// query word may end a page word and the last may start one. Hits come in page order,
/// then reading order. A blank query finds nothing.
pub fn find_text(runs: &[TextRun], query: &str, opts: FindOptions) -> Vec<TextHit> {
    let q: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    if q.is_empty() {
        return Vec::new();
    }
    let mut words = Vec::new();
    for r in runs.iter().filter(|r| r.rect.is_finite()) {
        split_run(r, &mut words);
    }
    // Stable, so reading order holds within a page.
    words.sort_by_key(|w| w.page);
    let n = q.len();
    let matches = |i: usize, w: &Word| -> bool {
        let qw = q[i].as_str();
        if opts.whole_word {
            return w.lower == qw || trim_punct(&w.lower) == trim_punct(qw);
        }
        if n == 1 {
            w.lower.contains(qw)
        } else if i == 0 {
            w.lower.ends_with(qw)
        } else if i == n - 1 {
            w.lower.starts_with(qw)
        } else {
            w.lower == qw || trim_punct(&w.lower) == trim_punct(qw)
        }
    };
    let mut hits = Vec::new();
    if words.len() < n {
        return hits;
    }
    for s in 0..=words.len() - n {
        let span = &words[s..s + n];
        let ok = span.iter().enumerate().all(|(i, w)| matches(i, w))
            && span.windows(2).all(|p| adjacent(&p[0], &p[1]));
        if !ok {
            continue;
        }
        let page = span[0].page;
        let boxes: Vec<TextRect> = span.iter().map(|w| w.rect).collect();
        let rect = boxes.iter().skip(1).fold(boxes[0], |a, b| a.union(b));
        let text = span
            .iter()
            .map(|w| w.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        let lo = (s.saturating_sub(3)..s)
            .filter(|&i| words[i].page == page)
            .map(|i| words[i].text.as_str());
        let hi = (s + n..(s + n + 3).min(words.len()))
            .filter(|&i| words[i].page == page)
            .map(|i| words[i].text.as_str());
        let context = lo
            .chain(std::iter::once(text.as_str()))
            .chain(hi)
            .collect::<Vec<_>>()
            .join(" ");
        hits.push(TextHit {
            page,
            rect,
            boxes,
            text,
            context,
        });
    }
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(page: usize, text: &str, x: f64, y: f64) -> TextRun {
        // 6 points per character, 10 points tall.
        let w = 6.0 * text.chars().count() as f64;
        TextRun {
            page,
            text: text.into(),
            rect: TextRect::new(x, y, x + w, y + 10.0),
        }
    }

    fn texts(h: &[TextHit]) -> Vec<(usize, &str)> {
        h.iter().map(|h| (h.page, h.text.as_str())).collect()
    }

    /// OST-01-056: Find Text ignores case and finds part words unless whole word is on.
    #[test]
    fn case_insensitive_and_whole_word() {
        let runs = vec![
            run(0, "DOOR SCHEDULE", 0.0, 0.0),
            run(0, "doors", 0.0, 100.0),
            run(1, "See Door 3,", 0.0, 0.0),
        ];
        let all = find_text(&runs, "door", FindOptions::default());
        assert_eq!(texts(&all), [(0, "DOOR"), (0, "doors"), (1, "Door")]);
        let whole = find_text(&runs, "Door", FindOptions { whole_word: true });
        assert_eq!(texts(&whole), [(0, "DOOR"), (1, "Door")]);
        // Punctuation around a word does not stop a whole-word match.
        let three = find_text(&runs, "3", FindOptions { whole_word: true });
        assert_eq!(texts(&three), [(1, "3,")]);
    }

    /// OST-01-056: a word inside a run gets its share of the run's box.
    #[test]
    fn word_box_inside_run() {
        let runs = vec![run(0, "DOOR SCHEDULE", 10.0, 20.0)];
        let h = find_text(&runs, "schedule", FindOptions::default());
        assert_eq!(h.len(), 1);
        let r = h[0].rect;
        assert!((r.x0 - (10.0 + 5.0 * 6.0)).abs() < 1e-9);
        assert!((r.x1 - (10.0 + 13.0 * 6.0)).abs() < 1e-9);
        assert_eq!((r.y0, r.y1), (20.0, 30.0));
    }

    /// OST-01-056: phrases match across runs on one line and across a line break, but not
    /// across far apart words or pages.
    #[test]
    fn phrases_span_adjacent_runs() {
        let runs = vec![
            run(0, "TYPE X", 0.0, 0.0),
            run(0, "GYPSUM", 40.0, 0.0),
            run(0, "BOARD", 0.0, 12.0),
            run(0, "WALL", 500.0, 500.0),
            run(1, "TYPE", 0.0, 0.0),
        ];
        let o = FindOptions::default();
        let h = find_text(&runs, "x gypsum board", o);
        assert_eq!(texts(&h), [(0, "X GYPSUM BOARD")]);
        assert_eq!(h[0].boxes.len(), 3);
        assert_eq!(h[0].rect.y1, 22.0);
        assert!(find_text(&runs, "board wall", o).is_empty());
        assert!(find_text(&runs, "wall type", o).is_empty());
        // Partial ends without whole word, exact with it.
        assert_eq!(find_text(&runs, "pe x gyp", o).len(), 1);
        assert!(find_text(&runs, "pe x gyp", FindOptions { whole_word: true }).is_empty());
        assert_eq!(h[0].context, "TYPE X GYPSUM BOARD WALL");
    }

    /// Characters group into words at spaces and at gaps; rotated pages map to display.
    #[test]
    fn chars_to_words_and_page_rotation() {
        let c = |ch: char, x: f64, y: f64| (ch, TextRect::new(x, y, x + 5.0, y + 8.0));
        let chars = vec![
            c('A', 0.0, 0.0),
            c('-', 5.0, 0.0),
            c('1', 10.0, 0.0),
            c(' ', 15.0, 0.0),
            c('B', 20.0, 0.0),
            // Next line, no space between: still a new word.
            c('C', 0.0, 30.0),
            ('\n', TextRect::new(0.0, 0.0, 0.0, 0.0)),
            c('D', 0.0, 40.0),
        ];
        let w = words_from_chars(&chars);
        let t: Vec<&str> = w.iter().map(|(s, _)| s.as_str()).collect();
        assert_eq!(t, ["A-1", "B", "C", "D"]);
        assert_eq!(w[0].1, TextRect::new(0.0, 0.0, 15.0, 8.0));

        // 200 x 100 page; a box near its top-left corner.
        let mut f = PdfPageFrame {
            quarter_turns: 0,
            origin: (0.0, 0.0),
            display_size: (200.0, 100.0),
        };
        assert_eq!(
            f.to_display(10.0, 80.0, 30.0, 90.0),
            TextRect::new(10.0, 10.0, 30.0, 20.0)
        );
        // Shown turned a quarter clockwise: the corner moves to the top-right.
        f.quarter_turns = 1;
        f.display_size = (100.0, 200.0);
        assert_eq!(
            f.to_display(10.0, 80.0, 30.0, 90.0),
            TextRect::new(80.0, 10.0, 90.0, 30.0)
        );
        f.quarter_turns = 2;
        f.display_size = (200.0, 100.0);
        assert_eq!(
            f.to_display(10.0, 80.0, 30.0, 90.0),
            TextRect::new(170.0, 80.0, 190.0, 90.0)
        );
        f.quarter_turns = 3;
        f.display_size = (100.0, 200.0);
        assert_eq!(
            f.to_display(10.0, 80.0, 30.0, 90.0),
            TextRect::new(10.0, 170.0, 20.0, 190.0)
        );
        // A crop box that does not start at zero shifts everything.
        f.quarter_turns = 0;
        f.origin = (18.0, 18.0);
        f.display_size = (200.0, 100.0);
        assert_eq!(
            f.to_display(28.0, 98.0, 48.0, 108.0),
            TextRect::new(10.0, 10.0, 30.0, 20.0)
        );
    }

    /// Blank queries, empty pages and broken boxes find nothing and never panic.
    #[test]
    fn bad_input_is_an_error() {
        let runs = vec![
            run(0, "WALL", 0.0, 0.0),
            TextRun {
                page: 0,
                text: "WALL".into(),
                rect: TextRect {
                    x0: f64::NAN,
                    y0: 0.0,
                    x1: 1.0,
                    y1: 1.0,
                },
            },
            run(0, "", 0.0, 0.0),
            run(0, "   ", 0.0, 0.0),
        ];
        let o = FindOptions::default();
        assert!(find_text(&runs, "", o).is_empty());
        assert!(find_text(&runs, "  \t ", o).is_empty());
        assert!(find_text(&[], "wall", o).is_empty());
        assert!(find_text(&runs, "wall wall wall wall wall", o).is_empty());
        assert_eq!(find_text(&runs, "wall", o).len(), 1);
        assert!(words_from_chars(&[]).is_empty());
        let nan = (
            'x',
            TextRect {
                x0: 0.0,
                y0: f64::INFINITY,
                x1: 1.0,
                y1: 1.0,
            },
        );
        assert!(words_from_chars(&[nan]).is_empty());
    }
}
