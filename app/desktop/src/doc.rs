//! The open project: plain model data, every edit the UI makes, undo and redo, and the
//! quantity totals (through `rea_core::ost_totals`, the same path the OST parity uses).

use std::collections::{HashMap, HashSet};

use rea_core::model::{
    BidArea, Condition, ConditionStyle, CountShape, Geometry, Id, Page, Point, Project, ResultKind,
    Scale, Takeoff,
};
use rea_core::ost_totals::{
    OstCondition, OstJob, OstTakeoff, TypAreaCount, ZoneOutline, AREA, COUNT, LINEAR,
};
use rea_core::revisions::{self, DeltaKind, Fit, Similarity};

use crate::quantities::{self, SummaryRow, ZoneSummaryRow};
use rea_core::model::{PageZone, TypicalSetup};
use rea_core::rollup::{self, RealZone};
use rea_core::zones::{Zone, ZoneError, Zones};

const UNDO_LIMIT: usize = 200;

/// Result choices per style: model kind, OST result code, label.
pub const RESULTS: &[(ConditionStyle, ResultKind, u32, &str)] = &[
    (ConditionStyle::Linear, ResultKind::Length, 1, "Length"),
    (
        ConditionStyle::Linear,
        ResultKind::SegmentCount,
        2,
        "Segments",
    ),
    (
        ConditionStyle::Linear,
        ResultKind::SurfaceOneSide,
        3,
        "Wall area one side",
    ),
    (
        ConditionStyle::Linear,
        ResultKind::SurfaceBothSides,
        4,
        "Wall area both sides",
    ),
    (
        ConditionStyle::Linear,
        ResultKind::SurfaceTopOrBottom,
        5,
        "Top or bottom",
    ),
    (
        ConditionStyle::Linear,
        ResultKind::SurfaceTopAndBottom,
        6,
        "Top and bottom",
    ),
    (
        ConditionStyle::Linear,
        ResultKind::SurfaceOneEnd,
        7,
        "One end",
    ),
    (
        ConditionStyle::Linear,
        ResultKind::SurfaceBothEnds,
        8,
        "Both ends",
    ),
    (
        ConditionStyle::Linear,
        ResultKind::SurfaceAllSides,
        9,
        "All sides",
    ),
    (ConditionStyle::Linear, ResultKind::Volume, 20, "Volume"),
    (ConditionStyle::Area, ResultKind::Area, 11, "Area"),
    (
        ConditionStyle::Area,
        ResultKind::AreaMinusAttachments,
        12,
        "Area minus attachments",
    ),
    (ConditionStyle::Area, ResultKind::Perimeter, 15, "Perimeter"),
    (
        ConditionStyle::Area,
        ResultKind::PerimeterPlusAttachments,
        33,
        "Perimeter plus attachments",
    ),
    (
        ConditionStyle::Area,
        ResultKind::GridLength,
        16,
        "Grid length",
    ),
    (
        ConditionStyle::Area,
        ResultKind::TileCountAverage,
        17,
        "Tile count (average)",
    ),
    (
        ConditionStyle::Area,
        ResultKind::TileCountVisible,
        18,
        "Tile count (visible)",
    ),
    (
        ConditionStyle::Area,
        ResultKind::AreaCount,
        19,
        "Number of areas",
    ),
    (ConditionStyle::Area, ResultKind::Volume, 21, "Volume"),
    (
        ConditionStyle::Area,
        ResultKind::AreaIgnoringBackouts,
        34,
        "Area ignoring backouts",
    ),
    (ConditionStyle::Count, ResultKind::Count, 23, "Count"),
    (
        ConditionStyle::Count,
        ResultKind::TotalHeight,
        24,
        "Total height",
    ),
    (
        ConditionStyle::Count,
        ResultKind::CountTopOrBottom,
        5,
        "Top or bottom",
    ),
    (
        ConditionStyle::Count,
        ResultKind::CountPerimeter,
        13,
        "Perimeter",
    ),
    (
        ConditionStyle::Count,
        ResultKind::CountOneWidthSide,
        25,
        "One width side",
    ),
    (
        ConditionStyle::Count,
        ResultKind::CountBothWidthSides,
        26,
        "Both width sides",
    ),
    (ConditionStyle::Count, ResultKind::CountVolume, 20, "Volume"),
];

fn result_code(style: ConditionStyle, k: ResultKind) -> Option<u32> {
    RESULTS
        .iter()
        .find(|r| r.0 == style && r.1 == k)
        .map(|r| r.2)
}

/// The model result for an OST result code, when we have one.
pub fn result_from_code(style: ConditionStyle, code: u32) -> Option<ResultKind> {
    RESULTS
        .iter()
        .find(|r| r.0 == style && r.2 == code)
        .map(|r| r.1)
}

pub fn result_label(style: ConditionStyle, k: ResultKind) -> &'static str {
    RESULTS
        .iter()
        .find(|r| r.0 == style && r.1 == k)
        .map_or("?", |r| r.3)
}

/// Results a new condition starts with.
pub fn default_results(style: ConditionStyle) -> [Option<ResultKind>; 3] {
    match style {
        ConditionStyle::Linear => [
            Some(ResultKind::Length),
            Some(ResultKind::SurfaceOneSide),
            None,
        ],
        ConditionStyle::Area => [Some(ResultKind::Area), Some(ResultKind::Perimeter), None],
        ConditionStyle::Count => [Some(ResultKind::Count), None, None],
    }
}

const PALETTE: [[u8; 3]; 8] = [
    [220, 50, 47],
    [38, 139, 210],
    [133, 153, 0],
    [211, 54, 130],
    [203, 75, 22],
    [42, 161, 152],
    [108, 113, 196],
    [181, 137, 0],
];

/// OST fields of an imported job. While a takeoff's geometry and a condition's results are
/// what was imported, totals use OST's stored positions and codes, so an opened OST job
/// shows OST's own numbers; after an edit they come from our geometry.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct OstSource {
    pub conditions: HashMap<Id, ([Option<ResultKind>; 3], OstCondition)>,
    pub takeoffs: HashMap<Id, (Geometry, OstTakeoff)>,
    pub zone_outlines: Vec<ZoneOutline>,
    pub negative_zones: HashSet<Id>,
    pub typ_area_counts: Vec<TypAreaCount>,
}

/// One page shown under or over another for comparison. OST-11-049 to OST-11-063: one
/// single-page overlay per page, aligned to the base page by a two-point resize and align.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Overlay {
    /// The page drawn as the overlay.
    pub page_id: Id,
    /// Maps overlay page points onto base page points. OST-11-059.
    pub align: Similarity,
    pub visible: bool,
}

/// What a sheet replacement did: how many takeoffs moved and how they fit the new page.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CarryReport {
    pub moved: usize,
    pub partly_outside: usize,
    pub outside: usize,
}

/// One row of the revision delta window: a condition's primary quantity on two pages.
#[derive(Debug, Clone, PartialEq)]
pub struct DeltaRow {
    pub condition_id: Id,
    pub number: i64,
    pub name: String,
    pub unit: &'static str,
    pub kind: DeltaKind,
    pub before: f64,
    pub after: f64,
    pub delta: f64,
}

#[derive(Clone)]
struct Snapshot {
    pages: Vec<Page>,
    conditions: Vec<Condition>,
    takeoffs: Vec<Takeoff>,
    typicals: TypicalSetup,
    overlays: HashMap<Id, Overlay>,
    markup: rea_core::annotations::Markup,
    page_turns: HashMap<Id, u32>,
    page_skew: HashMap<Id, f64>,
    estimate: Option<rea_bid::Estimate>,
}

mod attach;
mod bid_undo;
mod deskew;
mod masters;
mod packages;
mod rotation;
mod shape_edit;
mod typical_groups;

pub struct Doc {
    pub project: Project,
    pub pages: Vec<Page>,
    pub conditions: Vec<Condition>,
    pub takeoffs: Vec<Takeoff>,
    pub bid_areas: Vec<BidArea>,
    pub ost: OstSource,
    /// Page repeats and named zones (saved as a project extra, part of undo).
    pub typicals: TypicalSetup,
    /// The Bid window's estimate, saved in the `.reaproj`. In undo history: the Bid window
    /// records each committed edit with `commit_estimate` (see `doc/bid_undo.rs`).
    pub estimate: Option<rea_bid::Estimate>,
    /// Overlay per base page id (OST-11-049). In undo history; saved as a project extra.
    pub overlays: HashMap<Id, Overlay>,
    /// Annotations, legend and named views (OST-08-001 to OST-08-060). In undo history;
    /// saved as a project extra. Mutators live in `annotations.rs`.
    pub markup: rea_core::annotations::Markup,
    /// Clockwise quarter turns of the page view per page id (OST-11-030); pages not listed
    /// are unturned. In undo history; saved as a project extra. Mutators in `doc/rotation.rs`.
    pub page_turns: HashMap<Id, u32>,
    /// Deskew of image plan pages in degrees per page id (OST-11-039, OST-11-040); pages
    /// not listed are square. In undo history; saved as a project extra. See `doc/deskew.rs`.
    pub page_skew: HashMap<Id, f64>,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    /// Set when an undo or redo changed the estimate (read by `take_estimate_restored`).
    estimate_restored: bool,
    /// Bumped on every change; totals are recomputed when it moves.
    pub rev: u64,
    pub saved_rev: u64,
}

impl Doc {
    pub fn new(project: Project, pages: Vec<Page>) -> Doc {
        Doc {
            project,
            pages,
            conditions: Vec::new(),
            takeoffs: Vec::new(),
            bid_areas: Vec::new(),
            ost: OstSource::default(),
            typicals: TypicalSetup::default(),
            estimate: None,
            overlays: HashMap::new(),
            markup: Default::default(),
            page_turns: HashMap::new(),
            page_skew: HashMap::new(),
            undo: Vec::new(),
            redo: Vec::new(),
            estimate_restored: false,
            rev: 0,
            saved_rev: 0,
        }
    }

    pub fn modified(&self) -> bool {
        self.rev != self.saved_rev
    }

    fn next_id(&self) -> Id {
        let ids = self.pages.iter().map(|p| p.id);
        let ids = ids.chain(self.conditions.iter().map(|c| c.id));
        let ids = ids.chain(self.takeoffs.iter().map(|t| t.id));
        let ids = ids.chain(self.bid_areas.iter().map(|a| a.id));
        ids.chain([self.project.id]).max().unwrap_or(0) + 1
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            pages: self.pages.clone(),
            conditions: self.conditions.clone(),
            takeoffs: self.takeoffs.clone(),
            typicals: self.typicals.clone(),
            overlays: self.overlays.clone(),
            markup: self.markup.clone(),
            page_turns: self.page_turns.clone(),
            page_skew: self.page_skew.clone(),
            estimate: self.estimate.clone(),
        }
    }

    fn restore(&mut self, s: Snapshot) {
        self.pages = s.pages;
        self.conditions = s.conditions;
        self.takeoffs = s.takeoffs;
        self.typicals = s.typicals;
        self.overlays = s.overlays;
        self.markup = s.markup;
        self.page_turns = s.page_turns;
        self.page_skew = s.page_skew;
        if self.estimate != s.estimate {
            self.estimate_restored = true;
        }
        self.estimate = s.estimate;
        self.rev += 1;
    }

    /// Records the state before an edit. Every edit calls it first.
    pub fn checkpoint(&mut self) {
        self.undo.push(self.snapshot());
        if self.undo.len() > UNDO_LIMIT {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.rev += 1;
    }

    /// Marks a change inside an edit already checkpointed (a vertex drag in progress).
    pub fn touch(&mut self) {
        self.rev += 1;
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self) -> bool {
        let Some(s) = self.undo.pop() else {
            return false;
        };
        self.redo.push(self.snapshot());
        self.restore(s);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(s) = self.redo.pop() else {
            return false;
        };
        self.undo.push(self.snapshot());
        self.restore(s);
        true
    }

    /// Rewrites plan file paths everywhere, history included (plans moved on Save As).
    pub fn relink(&mut self, moved: &HashMap<String, String>) {
        let fix = |pages: &mut Vec<Page>| {
            for p in pages {
                if let Some(n) = moved.get(&p.file_path) {
                    p.file_path = n.clone();
                }
            }
        };
        fix(&mut self.pages);
        self.undo.iter_mut().for_each(|s| fix(&mut s.pages));
        self.redo.iter_mut().for_each(|s| fix(&mut s.pages));
    }

    pub fn condition(&self, id: Id) -> Option<&Condition> {
        self.conditions.iter().find(|c| c.id == id)
    }

    pub fn takeoff_mut(&mut self, id: Id) -> Option<&mut Takeoff> {
        self.takeoffs.iter_mut().find(|t| t.id == id)
    }

    /// Takeoff is only possible on a page with a scale.
    pub fn can_draw(&self, page: usize) -> Result<(), String> {
        match self.pages.get(page) {
            None => Err("No page is open.".into()),
            Some(p) if p.scale.is_none() => Err(
                "This page has no scale. Pick a scale or use Calibrate on the toolbar first."
                    .into(),
            ),
            Some(_) => Ok(()),
        }
    }

    pub fn set_scale(&mut self, pages: &[usize], scale: Scale) {
        self.checkpoint();
        for &i in pages {
            if let Some(p) = self.pages.get_mut(i) {
                p.scale = Some(scale.clone());
            }
        }
    }

    pub fn add_takeoff(
        &mut self,
        page: usize,
        condition_id: Id,
        geometry: Geometry,
    ) -> Result<Id, String> {
        self.can_draw(page)?;
        let id = self.next_id();
        let page_id = self.pages[page].id;
        self.checkpoint();
        self.takeoffs.push(Takeoff {
            id,
            page_id,
            condition_id,
            bid_area_id: None,
            negative: false,
            geometry,
        });
        Ok(id)
    }

    /// Delete every listed takeoff in one undo step (OST-09-001 multi-select, OST-09-005).
    /// Returns how many went.
    pub fn delete_takeoffs(&mut self, ids: &[Id]) -> usize {
        let n = self.takeoffs.iter().filter(|t| ids.contains(&t.id)).count();
        if n > 0 {
            self.checkpoint();
            self.takeoffs.retain(|t| !ids.contains(&t.id));
            self.prune_attachments();
            self.prune_typical_groups();
        }
        n
    }

    /// Move the listed takeoffs by (`dx`, `dy`) page points in one undo step (OST-09-025
    /// to OST-09-034: arrow keys nudge).
    pub fn move_takeoffs(&mut self, ids: &[Id], dx: f64, dy: f64) -> Result<(), String> {
        let moved = self.translated(ids, dx, dy)?;
        if !moved.is_empty() {
            self.checkpoint();
            self.put_geometry(moved);
        }
        Ok(())
    }

    /// Like [`Doc::move_takeoffs`] without a checkpoint, for a mouse drag in progress: the
    /// caller checkpoints once when the drag starts, so the drag is one undo step.
    pub fn drag_takeoffs(&mut self, ids: &[Id], dx: f64, dy: f64) -> Result<(), String> {
        let moved = self.translated(ids, dx, dy)?;
        if !moved.is_empty() {
            self.put_geometry(moved);
            self.touch();
        }
        Ok(())
    }

    fn translated(&self, ids: &[Id], dx: f64, dy: f64) -> Result<Vec<(Id, Geometry)>, String> {
        self.takeoffs
            .iter()
            .filter(|t| ids.contains(&t.id))
            .map(|t| {
                rea_core::edit::translate(&t.geometry, dx, dy)
                    .map(|g| (t.id, g))
                    .map_err(|e| format!("Cannot move: {e}."))
            })
            .collect()
    }

    fn put_geometry(&mut self, shapes: Vec<(Id, Geometry)>) {
        for (id, g) in shapes {
            if let Some(t) = self.takeoff_mut(id) {
                t.geometry = g;
            }
        }
    }

    /// Rotate the listed takeoffs by `degrees` about the middle of the box around them all
    /// (OST-09-035), one undo step. Blocked when any vertex would leave its page
    /// (OST-04-037).
    // shortcut: no snap angle; the user types the angle. Spin each about its own center
    // (OST-09-036) is not built yet.
    pub fn rotate_takeoffs(&mut self, ids: &[Id], degrees: f64) -> Result<(), String> {
        let chosen: Vec<&Takeoff> = self
            .takeoffs
            .iter()
            .filter(|t| ids.contains(&t.id))
            .collect();
        let center = rea_core::edit::center(chosen.iter().map(|t| &t.geometry))
            .ok_or("Select takeoff to rotate first.")?;
        let mut turned = Vec::new();
        for t in &chosen {
            let g = rea_core::edit::rotate(&t.geometry, center, degrees)
                .map_err(|e| format!("Cannot rotate: {e}."))?;
            let page = self.pages.iter().find(|p| p.id == t.page_id);
            let fits = match (page, rea_core::edit::bounds([&g])) {
                (Some(p), Some((lo, hi))) => {
                    lo.x >= 0.0 && lo.y >= 0.0 && hi.x <= p.width && hi.y <= p.height
                }
                _ => true,
            };
            if !fits {
                return Err("Cannot rotate: the result would leave the page.".into());
            }
            turned.push((t.id, g));
        }
        self.checkpoint();
        self.put_geometry(turned);
        Ok(())
    }

    /// Paste copies of `items` onto `page`, each moved by (`dx`, `dy`), keeping their
    /// conditions, bid area and sign (OST-09-025 to OST-09-034). One undo step; returns
    /// the new ids. Refused on an unscaled page, or when `scale` (the copied page's
    /// scale, real units per page point) differs from the target page's, because the
    /// pasted quantities would change.
    // shortcut: same-bid paste only, so conditions always exist; cross-bid paste that
    // creates missing conditions (OST-09-025) waits for multi-bid projects.
    pub fn paste_takeoffs(
        &mut self,
        page: usize,
        items: &[Takeoff],
        scale: f64,
        dx: f64,
        dy: f64,
    ) -> Result<Vec<Id>, String> {
        self.can_draw(page)?;
        let target = &self.pages[page];
        let page_id = target.id;
        let here = target.scale.as_ref().map_or(0.0, |s| s.real_per_page_unit);
        if (here - scale).abs() > scale.abs() * 1e-6 {
            return Err("Cannot paste: this page's scale differs from the copied page's.".into());
        }
        if items.is_empty() {
            return Err("Nothing copied yet. Select takeoff and press Ctrl+C.".into());
        }
        let mut copies = Vec::new();
        let mut id = self.next_id();
        for t in items {
            if self.condition(t.condition_id).is_none() {
                continue;
            }
            let geometry = rea_core::edit::translate(&t.geometry, dx, dy)
                .map_err(|e| format!("Cannot paste: {e}."))?;
            copies.push(Takeoff {
                id,
                page_id,
                geometry,
                ..t.clone()
            });
            id += 1;
        }
        if copies.is_empty() {
            return Err("Cannot paste: the copied takeoff's conditions were deleted.".into());
        }
        let ids = copies.iter().map(|t| t.id).collect();
        self.checkpoint();
        self.takeoffs.extend(copies);
        Ok(ids)
    }

    /// Split a linear takeoff at the point on it nearest to `at` (OST-09-015). The first
    /// half keeps the takeoff's id; the second half is a new takeoff with the same page,
    /// condition, bid area and sign. Returns the new takeoff's id.
    pub fn split_takeoff(&mut self, id: Id, at: Point, tolerance: f64) -> Result<Id, String> {
        let t = self
            .takeoffs
            .iter()
            .find(|t| t.id == id)
            .ok_or("That takeoff no longer exists.")?;
        let Geometry::Polyline(points) = &t.geometry else {
            return Err("Only a linear takeoff can be split at a point.".into());
        };
        let (a, b) = rea_core::edit::split_polyline(points, at, tolerance)
            .map_err(|e| format!("Cannot split here: {e}."))?;
        let mut second = t.clone();
        let new_id = self.next_id();
        second.id = new_id;
        second.geometry = Geometry::Polyline(b);
        self.checkpoint();
        if let Some(first) = self.takeoff_mut(id) {
            first.geometry = Geometry::Polyline(a);
        }
        self.takeoffs.push(second);
        Ok(new_id)
    }

    /// Adds `ring` as a backout (hole) of the area takeoff `id` (OST-06-098 to
    /// OST-06-100). The ring must lie inside the area and clear its other backouts; the
    /// area quantity then drops by the hole (Area = A - BA).
    // shortcut: the backout is stored inside its parent polygon, not as its own takeoff
    // object; moving, copying or filling a backout with another Condition (OST-06-099,
    // OST-06-100, OST-09-032) waits for backouts as separate objects.
    pub fn add_backout(&mut self, id: Id, ring: Vec<Point>) -> Result<(), String> {
        let t = self
            .takeoffs
            .iter()
            .find(|t| t.id == id)
            .ok_or("That takeoff no longer exists.")?;
        let Geometry::Polygon { outer, backouts } = &t.geometry else {
            return Err("A backout can only be drawn inside an area takeoff.".into());
        };
        rea_core::backout::validate_backout(outer, backouts, &ring)
            .map_err(|e| format!("Cannot add the backout: {e}."))?;
        self.checkpoint();
        if let Some(Geometry::Polygon { backouts, .. }) =
            self.takeoff_mut(id).map(|t| &mut t.geometry)
        {
            backouts.push(ring);
        }
        Ok(())
    }

    pub fn new_condition(&self, style: ConditionStyle) -> Condition {
        let number = self.conditions.iter().map(|c| c.number).max().unwrap_or(0) + 1;
        let style_name = match style {
            ConditionStyle::Linear => "Linear",
            ConditionStyle::Area => "Area",
            ConditionStyle::Count => "Count",
        };
        Condition {
            id: self.next_id(),
            project_id: self.project.id,
            number,
            name: format!("{style_name} {number}"),
            style,
            ctype: String::new(),
            layer: String::new(),
            color: PALETTE[number as usize % PALETTE.len()],
            pattern: String::new(),
            height: if style == ConditionStyle::Area {
                0.0
            } else {
                96.0
            },
            thickness: 0.0,
            width: if style == ConditionStyle::Count {
                12.0
            } else {
                0.0
            },
            depth: 0.0,
            slope: None,
            count_shape: (style == ConditionStyle::Count).then_some(CountShape::Square),
            results: default_results(style),
        }
    }

    /// Adds a new condition or replaces the one with the same id.
    pub fn put_condition(&mut self, c: Condition) {
        self.checkpoint();
        match self.conditions.iter_mut().find(|x| x.id == c.id) {
            Some(x) => *x = c,
            None => self.conditions.push(c),
        }
    }

    /// A copy with a new number, id and color.
    pub fn duplicate_condition(&self, id: Id) -> Option<Condition> {
        let src = self.condition(id)?;
        let mut c = self.new_condition(src.style);
        let (nid, number, color) = (c.id, c.number, c.color);
        c.clone_from(src);
        c.id = nid;
        c.number = number;
        c.color = color;
        c.name = format!("{} copy", src.name);
        Some(c)
    }

    pub fn takeoff_count(&self, condition: Id) -> usize {
        self.takeoffs
            .iter()
            .filter(|t| t.condition_id == condition)
            .count()
    }

    /// Deletes the condition and all its takeoffs on every page.
    pub fn delete_condition(&mut self, id: Id) {
        self.checkpoint();
        self.conditions.retain(|c| c.id != id);
        self.takeoffs.retain(|t| t.condition_id != id);
        self.prune_attachments();
        self.prune_typical_groups();
    }

    /// Checks a condition before it is stored: name, unique number, finite sizes.
    pub fn validate_condition(&self, c: &Condition) -> Result<(), String> {
        if c.name.trim().is_empty() {
            return Err("Enter a name.".into());
        }
        if self
            .conditions
            .iter()
            .any(|x| x.id != c.id && x.number == c.number)
        {
            return Err(format!("Condition number {} is already used.", c.number));
        }
        if let Some((_, run)) = c.slope {
            if run == 0.0 {
                return Err("Slope run must not be zero.".into());
            }
        }
        if c.results[0].is_none() {
            return Err("Pick the first result.".into());
        }
        Ok(())
    }

    /// The OST condition fields that drive totals.
    fn ost_condition(&self, c: &Condition) -> OstCondition {
        let (rise, run) = c.slope.unwrap_or((0.0, 0.0));
        let kind = match c.style {
            ConditionStyle::Linear => LINEAR,
            ConditionStyle::Area => AREA,
            ConditionStyle::Count => COUNT,
        };
        let mut o = match self.ost.conditions.get(&c.id) {
            Some((results, o)) if *results == c.results && style_of(o.kind) == c.style => o.clone(),
            _ => OstCondition {
                kind,
                shape: match c.count_shape {
                    Some(CountShape::Circle) => 1,
                    Some(CountShape::Rectangle) => 3,
                    _ => 0,
                },
                results: c
                    .results
                    .map(|r| r.and_then(|k| result_code(c.style, k)).unwrap_or(0)),
                // 0 is "the usual unit" for the result's dimension; -1 marks an unused slot.
                uoms: c.results.map(|r| if r.is_some() { 0 } else { -1 }),
                ..Default::default()
            },
        };
        o.uid = c.id;
        o.width = c.width;
        o.height = c.height;
        o.thickness = c.thickness;
        o.depth = c.depth;
        o.rise = rise;
        o.run = run;
        o
    }

    /// Everything `ost_totals` needs, positions in real inches.
    pub fn job(&self) -> OstJob {
        let scales: HashMap<Id, f64> = self
            .pages
            .iter()
            .filter_map(|p| Some((p.id, p.scale.as_ref()?.real_per_page_unit)))
            .collect();
        let mut takeoffs = Vec::with_capacity(self.takeoffs.len());
        let mut next_backout_uid: Id = 0;
        for t in &self.takeoffs {
            let tpl = self.ost.takeoffs.get(&t.id);
            if let Some((_, o)) = tpl.filter(|(g, _)| *g == t.geometry) {
                takeoffs.push(OstTakeoff {
                    page: t.page_id,
                    condition: t.condition_id,
                    negative: t.negative,
                    ..o.clone()
                });
                continue;
            }
            let Some(&s) = scales.get(&t.page_id) else {
                continue; // unscaled page: nothing to measure
            };
            let base = match tpl {
                Some((_, o)) => OstTakeoff {
                    page: t.page_id,
                    condition: t.condition_id,
                    negative: t.negative,
                    ..o.clone()
                },
                None => OstTakeoff {
                    uid: t.id,
                    page: t.page_id,
                    condition: t.condition_id,
                    area: t.bid_area_id,
                    negative: t.negative,
                    parent: self.job_parent(t),
                    attachment: self.job_attachment(t),
                    ..Default::default()
                },
            };
            match &t.geometry {
                // OST keeps one straight segment per linear takeoff: x1;y1;x2;y2;arc.
                Geometry::Polyline(v) => {
                    for w in v.windows(2) {
                        takeoffs.push(OstTakeoff {
                            position: vec![w[0].x * s, w[0].y * s, w[1].x * s, w[1].y * s, 0.0],
                            ..base.clone()
                        });
                    }
                }
                // Backout rings drawn in our geometry go as child area takeoffs of their
                // parent, the way OST stores them (OST-06-098). They get negative ids, which
                // never clash with the positive ids of real takeoffs.
                Geometry::Polygon { outer, backouts } => {
                    for ring in backouts {
                        next_backout_uid -= 1;
                        takeoffs.push(OstTakeoff {
                            uid: next_backout_uid,
                            parent: Some(base.uid),
                            typ_group: None,
                            attachment: false,
                            position: ring.iter().flat_map(|p| [p.x * s, p.y * s]).collect(),
                            ..base.clone()
                        });
                    }
                    takeoffs.push(OstTakeoff {
                        position: outer.iter().flat_map(|p| [p.x * s, p.y * s]).collect(),
                        ..base
                    });
                }
                Geometry::Point(p) => {
                    // An attached count keeps its distance and side in front of the point.
                    let mut position = if base.position.len() == 4 {
                        base.position[..2].to_vec()
                    } else {
                        Vec::new()
                    };
                    position.extend([p.x * s, p.y * s]);
                    takeoffs.push(OstTakeoff { position, ..base });
                }
            }
        }
        OstJob {
            conditions: self
                .conditions
                .iter()
                .map(|c| self.ost_condition(c))
                .collect(),
            takeoffs,
            zone_outlines: self.ost.zone_outlines.clone(),
            negative_zones: self.ost.negative_zones.clone(),
            typ_area_counts: self.ost.typ_area_counts.clone(),
        }
    }

    /// Summary rows with page repeats and typical area counts (`rea_core::rollup`). A setup
    /// the roll-up rejects falls back to plain totals; `zone_summary` reports the error.
    pub fn summary(&self) -> Vec<SummaryRow> {
        let job = self.job();
        let groups = self.group_specs();
        match rollup::condition_totals_with(&job, &self.typicals.page_repeats, &groups) {
            Ok(t) => quantities::summary_from(&self.conditions, &job, &t),
            Err(_) => quantities::summary(&self.conditions, &job),
        }
    }

    /// Summary rows grouped by zone, Unassigned last (OST-07-020). Zones on unscaled pages
    /// are left out, their takeoff is not measured either.
    ///
    /// Only zones drawn here (`typicals.zones`) are used. OST-imported outlines
    /// (`ost.zone_outlines`) do not map cleanly onto `PageZone`: the import carries no zone
    /// name, OST gives each takeoff whole to one zone (its stored `BidZoneUID`, or the outline
    /// holding all its points, as `ost_totals` already does for the plain Summary) while
    /// `rollup::zone_breakdown` splits linear and area takeoff at zone edges (OST-07-016), and
    /// OST outlines are not checked for self-crossing or overlapping rings, which
    /// `Zones::new` refuses. Feeding them in would make the zone rows disagree with OST's own totals or
    /// fail the whole breakdown, so they stay with `ost_totals`.
    pub fn zone_summary(&self) -> Result<Vec<ZoneSummaryRow>, String> {
        let job = self.job();
        let scales: HashMap<Id, f64> = self
            .pages
            .iter()
            .filter_map(|p| Some((p.id, p.scale.as_ref()?.real_per_page_unit)))
            .collect();
        let zones: Vec<RealZone> = self
            .typicals
            .zones
            .iter()
            .filter_map(|z| Some(RealZone::from_page(z, *scales.get(&z.page_id)?)))
            .collect();
        let groups = self.group_specs();
        let rows = rollup::zone_breakdown_with(&job, &self.typicals.page_repeats, &zones, &groups)
            .map_err(|e| e.to_string())?;
        Ok(quantities::zone_summary(&self.conditions, &job, &rows))
    }

    /// Sets how often a page repeats (OST-10-051); 0 or 1 counts it once.
    pub fn set_page_repeat(&mut self, page: Id, repeats: u32) {
        self.checkpoint();
        if repeats <= 1 {
            self.typicals.page_repeats.remove(&page);
        } else {
            self.typicals.page_repeats.insert(page, repeats);
        }
    }

    /// Adds a named zone outline on page id `page`, in PDF points (OST-07-015). Returns its
    /// id. Concave rings (L, U) are fine. Rejects a ring that `rea_core::zones` refuses
    /// (fewer than 3 points, zero area, crossing itself) or one that overlaps another zone on the page (OST-07-016, OST-07-023); the
    /// error names the zone it clashes with. A blank name becomes "Zone N".
    pub fn add_zone(&mut self, page: Id, name: &str, ring: Vec<Point>) -> Result<Id, String> {
        let name = match name.trim() {
            "" => self.next_zone_name(),
            n => n.to_string(),
        };
        let on_page: Vec<&PageZone> = self
            .typicals
            .zones
            .iter()
            .filter(|z| z.page_id == page)
            .collect();
        let mut set: Vec<Zone> = on_page
            .iter()
            .map(|z| Zone {
                ring: z.ring.iter().map(|p| (p.x, p.y)).collect(),
                negative: z.negative,
            })
            .collect();
        set.push(Zone {
            ring: ring.iter().map(|p| (p.x, p.y)).collect(),
            negative: false,
        });
        if let Err(e) = Zones::new(set) {
            let label = |i: usize| on_page.get(i).map_or(name.as_str(), |z| z.name.as_str());
            return Err(match e {
                ZoneError::Overlap(i, j) => {
                    format!("Zone not added: {} overlaps {}.", label(j), label(i))
                }
                ZoneError::SelfIntersecting(_) => {
                    format!("Zone not added: {name} crosses itself.")
                }
                ZoneError::TooFewPoints(_) => {
                    format!("Zone not added: {name} needs at least 3 points.")
                }
                ZoneError::ZeroArea(_) => format!("Zone not added: {name} has zero area."),
                e => format!("Zone not added: {e}."),
            });
        }
        self.checkpoint();
        let id = self.typicals.zones.iter().map(|z| z.id).max().unwrap_or(0) + 1;
        self.typicals.zones.push(PageZone {
            id,
            name,
            page_id: page,
            ring,
            negative: false,
        });
        Ok(id)
    }

    /// The default name of the next zone: "Zone N", the first N not taken (OST-07-015).
    pub fn next_zone_name(&self) -> String {
        (1..)
            .map(|n| format!("Zone {n}"))
            .find(|n| !self.typicals.zones.iter().any(|z| &z.name == n))
            .unwrap_or_default()
    }

    /// Removes a zone; its takeoff goes back to Unassigned (OST-07-020). False if no such
    /// zone (nothing is recorded for undo then).
    pub fn delete_zone(&mut self, id: Id) -> bool {
        if !self.typicals.zones.iter().any(|z| z.id == id) {
            return false;
        }
        self.checkpoint();
        self.typicals.zones.retain(|z| z.id != id);
        true
    }

    /// Renames a zone (OST-07-015). A blank name is refused.
    pub fn rename_zone(&mut self, id: Id, name: &str) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("A zone needs a name.".into());
        }
        let Some(i) = self.typicals.zones.iter().position(|z| z.id == id) else {
            return Err("That zone no longer exists.".into());
        };
        if self.typicals.zones[i].name != name {
            self.checkpoint();
            self.typicals.zones[i].name = name.to_string();
        }
        Ok(())
    }

    fn page_id(&self, page: usize) -> Result<Id, String> {
        self.pages
            .get(page)
            .map(|p| p.id)
            .ok_or_else(|| "That page no longer exists.".to_string())
    }

    /// The overlay on page index `page`, if any.
    pub fn overlay(&self, page: usize) -> Option<&Overlay> {
        self.overlays.get(&self.pages.get(page)?.id)
    }

    /// Show page `overlay` over page `page`, starting unaligned (identity). Replaces any
    /// overlay the page had: one overlay per page. OST-11-049.
    pub fn set_overlay(&mut self, page: usize, overlay: usize) -> Result<(), String> {
        let base = self.page_id(page)?;
        let over = self.page_id(overlay)?;
        if base == over {
            return Err("A page cannot overlay itself.".into());
        }
        self.checkpoint();
        self.overlays.insert(
            base,
            Overlay {
                page_id: over,
                align: Similarity::IDENTITY,
                visible: true,
            },
        );
        Ok(())
    }

    /// Remove the overlay from page `page`. OST-11-049.
    pub fn clear_overlay(&mut self, page: usize) {
        let Ok(base) = self.page_id(page) else {
            return;
        };
        if self.overlays.contains_key(&base) {
            self.checkpoint();
            self.overlays.remove(&base);
        }
    }

    /// Turn the overlay on page `page` on or off. OST-11-049.
    pub fn set_overlay_visible(&mut self, page: usize, visible: bool) {
        let Ok(base) = self.page_id(page) else {
            return;
        };
        if self
            .overlays
            .get(&base)
            .is_some_and(|o| o.visible != visible)
        {
            self.checkpoint();
            if let Some(o) = self.overlays.get_mut(&base) {
                o.visible = visible;
            }
        }
    }

    /// Align the overlay on page `page`: two points picked on the overlay and the two
    /// matching points on the base page. OST-11-059 (two-point resize), OST-11-049 to
    /// OST-11-063 (align).
    pub fn align_overlay(
        &mut self,
        page: usize,
        on_overlay: [Point; 2],
        on_page: [Point; 2],
    ) -> Result<Similarity, String> {
        let base = self.page_id(page)?;
        if !self.overlays.contains_key(&base) {
            return Err("This page has no overlay to align.".into());
        }
        let t = revisions::align_two_point(on_overlay, on_page)
            .map_err(|e| format!("Cannot align: {e}."))?;
        self.checkpoint();
        if let Some(o) = self.overlays.get_mut(&base) {
            o.align = t;
        }
        Ok(t)
    }

    /// Replace sheet: move every takeoff on page `old` onto page `new`, mapping each point
    /// with `transform` (old page points to new page points), and report how many land
    /// partly or fully off the new page. Takeoff ids, conditions and bid areas are kept.
    /// OST-11-049 to OST-11-063 (overlay align), carry rule in `rea_core::revisions`.
    // shortcut: off-page takeoffs are kept as they land, not trimmed or dropped; add a
    // choice when the trim rule is specced.
    pub fn replace_sheet(
        &mut self,
        old: usize,
        new: usize,
        transform: &Similarity,
    ) -> Result<CarryReport, String> {
        let old_id = self.page_id(old)?;
        let new_id = self.page_id(new)?;
        if old_id == new_id {
            return Err("Pick a different page to replace this sheet with.".into());
        }
        self.can_draw(new)?;
        let (w, h) = (self.pages[new].width, self.pages[new].height);
        let moving: Vec<Takeoff> = self
            .takeoffs
            .iter()
            .filter(|t| t.page_id == old_id)
            .cloned()
            .collect();
        let carried = revisions::carry_takeoffs(&moving, transform, w, h)
            .map_err(|e| format!("Cannot carry the takeoff: {e}."))?;
        let mut report = CarryReport {
            moved: carried.len(),
            ..CarryReport::default()
        };
        if carried.is_empty() {
            return Ok(report);
        }
        self.checkpoint();
        let by_id: HashMap<Id, Geometry> = carried
            .into_iter()
            .map(|c| {
                match c.fit {
                    Fit::Inside => {}
                    Fit::Partly => report.partly_outside += 1,
                    Fit::Outside => report.outside += 1,
                }
                (c.takeoff.id, c.takeoff.geometry)
            })
            .collect();
        for t in &mut self.takeoffs {
            if let Some(g) = by_id.get(&t.id) {
                t.page_id = new_id;
                t.geometry = g.clone();
            }
        }
        Ok(report)
    }

    /// Primary quantity (first result column) per condition on one page, in display units,
    /// with the unit. Conditions with no takeoff on the page are left out.
    fn page_quantities(&self, page_id: Id) -> Vec<(Id, f64, &'static str)> {
        let mut job = self.job();
        job.takeoffs.retain(|t| t.page == page_id);
        let used: HashSet<Id> = job.takeoffs.iter().map(|t| t.condition).collect();
        quantities::summary(&self.conditions, &job)
            .into_iter()
            .filter(|r| used.contains(&r.id))
            .filter_map(|r| r.qty[0].map(|(q, u)| (r.id, q, u)))
            .collect()
    }

    /// Revision delta: per-condition change of the primary quantity from page `before` to
    /// page `after`, unchanged rows (within `tolerance`) left out. Uses
    /// `rea_core::revisions::quantity_delta`; no ledger ID yet for the report itself.
    pub fn revision_delta(
        &self,
        before: usize,
        after: usize,
        tolerance: f64,
    ) -> Result<Vec<DeltaRow>, String> {
        let b = self.page_quantities(self.page_id(before)?);
        let a = self.page_quantities(self.page_id(after)?);
        let units: HashMap<Id, &'static str> = b
            .iter()
            .chain(a.iter())
            .map(|(id, _, u)| (*id, *u))
            .collect();
        let pairs = |v: &[(Id, f64, &'static str)]| -> Vec<(Id, f64)> {
            v.iter().map(|(id, q, _)| (*id, *q)).collect()
        };
        let rows = revisions::quantity_delta(&pairs(&b), &pairs(&a), tolerance)
            .map_err(|e| format!("Cannot compare: {e}."))?;
        Ok(rows
            .into_iter()
            .map(|r| {
                let c = self.condition(r.key);
                DeltaRow {
                    condition_id: r.key,
                    number: c.map_or(0, |c| c.number),
                    name: c.map_or_else(String::new, |c| c.name.clone()),
                    unit: units.get(&r.key).copied().unwrap_or(""),
                    kind: r.kind,
                    before: r.before,
                    after: r.after,
                    delta: r.delta,
                }
            })
            .collect())
    }
}

fn style_of(kind: i64) -> ConditionStyle {
    match kind {
        LINEAR => ConditionStyle::Linear,
        AREA => ConditionStyle::Area,
        _ => ConditionStyle::Count,
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use rea_core::model::{Measure, Point, ScaleStyle};

    pub fn pt(x: f64, y: f64) -> Point {
        Point { x, y }
    }

    /// A two-page project; page 0 at 1/4" = 1'-0" (48 real inches per paper inch), page 1
    /// unscaled.
    pub fn sample() -> Doc {
        let page = |id: Id, index: u32, scale: Option<Scale>| Page {
            id,
            project_id: 1,
            index,
            sheet_no: format!("A{index}"),
            sheet_name: "Plan".into(),
            file_path: "C:\\plans\\set.pdf".into(),
            file_page_index: index,
            width: 2592.0,
            height: 1728.0,
            scale,
            rotation: 0,
            complete: false,
        };
        let quarter = Scale {
            real_per_page_unit: 48.0 / 72.0,
            style: ScaleStyle::Architectural,
            label: "1/4\" = 1'-0\"".into(),
        };
        Doc::new(
            Project {
                id: 1,
                name: "Sample".into(),
                bid_no: String::new(),
                job_no: String::new(),
                estimator: String::new(),
                notes: String::new(),
                measure: Measure::Imperial,
                created: "2026-10-20".into(),
                origin_id: None,
            },
            vec![page(2, 0, Some(quarter)), page(3, 1, None)],
        )
    }

    /// One condition and one takeoff of each style on page 0.
    pub fn filled() -> Doc {
        let mut d = sample();
        for style in [
            ConditionStyle::Linear,
            ConditionStyle::Area,
            ConditionStyle::Count,
        ] {
            let c = d.new_condition(style);
            d.put_condition(c);
        }
        let ids: Vec<Id> = d.conditions.iter().map(|c| c.id).collect();
        // 72 pt at 48/72 in per pt = 48 in = 4 ft per paper inch.
        d.add_takeoff(
            0,
            ids[0],
            Geometry::Polyline(vec![pt(0.0, 0.0), pt(72.0, 0.0), pt(72.0, 36.0)]),
        )
        .unwrap();
        d.add_takeoff(
            0,
            ids[1],
            Geometry::Polygon {
                outer: vec![pt(0.0, 0.0), pt(72.0, 0.0), pt(72.0, 72.0), pt(0.0, 72.0)],
                backouts: vec![],
            },
        )
        .unwrap();
        d.add_takeoff(0, ids[2], Geometry::Point(pt(10.0, 10.0)))
            .unwrap();
        d.add_takeoff(0, ids[2], Geometry::Point(pt(20.0, 10.0)))
            .unwrap();
        d
    }

    fn q(rows: &[SummaryRow], i: usize, slot: usize) -> f64 {
        rows[i].qty[slot].unwrap().0
    }

    #[test]
    fn native_totals_per_style() {
        let rows = filled().summary();
        // Linear: 4 ft + 2 ft = 6 LF; wall one side at 8 ft high = 48 SF.
        assert!((q(&rows, 0, 0) - 6.0).abs() < 1e-9);
        assert!((q(&rows, 0, 1) - 48.0).abs() < 1e-9);
        assert!(rows[0].qty[2].is_none());
        // Area: 4 ft square = 16 SF, perimeter 16 LF.
        assert!((q(&rows, 1, 0) - 16.0).abs() < 1e-9);
        assert!((q(&rows, 1, 1) - 16.0).abs() < 1e-9);
        // Count: 2 EA.
        assert!((q(&rows, 2, 0) - 2.0).abs() < 1e-9);
    }

    fn ids(d: &Doc) -> Vec<Id> {
        d.takeoffs.iter().map(|t| t.id).collect()
    }

    fn quarter(d: &Doc) -> f64 {
        d.pages[0].scale.as_ref().unwrap().real_per_page_unit
    }

    // OST-09-001, OST-09-005
    #[test]
    fn multi_delete_is_one_undo_step() {
        let mut d = filled();
        let all = ids(&d);
        assert_eq!(d.delete_takeoffs(&all[..3]), 3);
        assert_eq!(d.takeoffs.len(), 1);
        assert!(d.undo());
        assert_eq!(ids(&d), all);
        assert_eq!(d.delete_takeoffs(&[9999]), 0);
    }

    // OST-09-025, OST-09-005
    #[test]
    fn move_and_drag_undo_in_one_step() {
        let mut d = filled();
        let all = ids(&d);
        let before = d.takeoffs.clone();
        d.move_takeoffs(&all, 5.0, -2.0).unwrap();
        assert_eq!(d.takeoffs[3].geometry, Geometry::Point(pt(25.0, 8.0)));
        assert!(d.undo());
        assert_eq!(d.takeoffs, before);
        // A drag: one checkpoint when it starts, many live steps.
        d.checkpoint();
        for _ in 0..4 {
            d.drag_takeoffs(&all[3..], 1.0, 1.0).unwrap();
        }
        assert_eq!(d.takeoffs[3].geometry, Geometry::Point(pt(24.0, 14.0)));
        assert!(d.undo());
        assert_eq!(d.takeoffs, before);
        assert!(d.move_takeoffs(&all, f64::NAN, 0.0).is_err());
    }

    // OST-09-025
    #[test]
    fn paste_makes_new_ids_with_same_conditions() {
        let mut d = filled();
        let src: Vec<Takeoff> = d.takeoffs[..2].to_vec();
        let new = d.paste_takeoffs(0, &src, quarter(&d), 10.0, 10.0).unwrap();
        assert_eq!(new.len(), 2);
        assert!(new.iter().all(|id| !src.iter().any(|t| t.id == *id)));
        let pasted = d.takeoffs.iter().find(|t| t.id == new[0]).unwrap();
        assert_eq!(pasted.condition_id, src[0].condition_id);
        assert_eq!(
            pasted.geometry,
            rea_core::edit::translate(&src[0].geometry, 10.0, 10.0).unwrap()
        );
        assert_eq!(d.takeoffs.len(), 6);
        assert!(d.undo());
        assert_eq!(d.takeoffs.len(), 4);
    }

    // OST-09-025
    #[test]
    fn paste_refused_on_unscaled_or_other_scale_page() {
        let mut d = filled();
        let src: Vec<Takeoff> = d.takeoffs.clone();
        let s = quarter(&d);
        assert!(d.paste_takeoffs(1, &src, s, 0.0, 0.0).is_err());
        assert!(d.paste_takeoffs(0, &src, s * 2.0, 0.0, 0.0).is_err());
        assert!(d.paste_takeoffs(0, &[], s, 0.0, 0.0).is_err());
        assert_eq!(d.takeoffs.len(), 4);
    }

    // OST-09-035, OST-04-037
    #[test]
    fn rotate_keeps_length_and_blocks_leaving_the_page() {
        let mut d = filled();
        let line = d.takeoffs[0].id;
        let len = |d: &Doc| match &d.takeoffs[0].geometry {
            Geometry::Polyline(v) => crate::geom::polyline_len(v),
            _ => panic!("not a line"),
        };
        d.move_takeoffs(&[line], 500.0, 500.0).unwrap();
        let before = len(&d);
        d.rotate_takeoffs(&[line], 33.0).unwrap();
        assert!((len(&d) - before).abs() < 1e-9);
        assert!(d.undo());
        // The area at the page corner would turn off the page.
        let area = d.takeoffs[1].id;
        let shape = d.takeoffs[1].geometry.clone();
        assert!(d.rotate_takeoffs(&[area], 45.0).is_err());
        assert_eq!(d.takeoffs[1].geometry, shape);
        assert!(d.rotate_takeoffs(&[], 45.0).is_err());
    }

    // OST-06-098: a backout inside the area lowers its total; undo restores it.
    #[test]
    fn backout_lowers_area_and_undoes() {
        let mut d = filled();
        let area_id = d.takeoffs[1].id;
        // 36 pt square = 2 ft square = 4 SF out of 16 SF.
        let hole = vec![
            pt(18.0, 18.0),
            pt(54.0, 18.0),
            pt(54.0, 54.0),
            pt(18.0, 54.0),
        ];
        d.add_backout(area_id, hole).unwrap();
        assert!((q(&d.summary(), 1, 0) - 12.0).abs() < 1e-9);
        assert!(d.undo());
        assert!((q(&d.summary(), 1, 0) - 16.0).abs() < 1e-9);
    }

    // OST-06-098: a backout outside the area, or on a linear, is refused with no change.
    #[test]
    fn backout_outside_or_on_linear_is_refused() {
        let mut d = filled();
        let (lin, area) = (d.takeoffs[0].id, d.takeoffs[1].id);
        let before = d.undo.len();
        let far = vec![pt(100.0, 100.0), pt(120.0, 100.0), pt(120.0, 120.0)];
        assert!(d.add_backout(area, far.clone()).is_err());
        assert!(d.add_backout(lin, far).is_err());
        assert!(d.add_backout(999, vec![]).is_err());
        assert_eq!(d.undo.len(), before);
        assert!((q(&d.summary(), 1, 0) - 16.0).abs() < 1e-9);
    }

    // OST-09-015
    #[test]
    fn split_linear_keeps_length_and_undoes() {
        let mut d = filled();
        let before = d.summary();
        let id = d.takeoffs[0].id;
        let n = d.takeoffs.len();
        let new_id = d.split_takeoff(id, pt(36.0, 1.0), 2.0).unwrap();
        assert_eq!(d.takeoffs.len(), n + 1);
        let second = d.takeoffs.iter().find(|t| t.id == new_id).unwrap();
        assert_eq!(second.condition_id, d.takeoffs[0].condition_id);
        assert!((q(&d.summary(), 0, 0) - q(&before, 0, 0)).abs() < 1e-9);
        assert!(d.undo());
        assert_eq!(d.takeoffs.len(), n);
        // Not linear, too far, or at an end: an error and no change.
        let area = d.takeoffs[1].id;
        assert!(d.split_takeoff(area, pt(36.0, 0.0), 2.0).is_err());
        assert!(d.split_takeoff(id, pt(36.0, 30.0), 2.0).is_err());
        assert!(d.split_takeoff(id, pt(0.0, 0.0), 2.0).is_err());
        assert_eq!(d.takeoffs.len(), n);
    }

    #[test]
    fn unscaled_page_blocks_takeoff() {
        let mut d = filled();
        let c = d.conditions[0].id;
        let n = d.takeoffs.len();
        let err = d
            .add_takeoff(1, c, Geometry::Point(pt(1.0, 1.0)))
            .unwrap_err();
        assert!(err.contains("no scale"));
        assert_eq!(d.takeoffs.len(), n);
        assert!(d.can_draw(0).is_ok());
    }

    #[test]
    fn undo_redo_takeoffs_and_conditions() {
        let mut d = filled();
        let before = d.takeoffs.clone();
        let wall = d.conditions[0].id;
        d.delete_condition(wall);
        assert_eq!(d.conditions.len(), 2);
        assert_eq!(d.takeoffs.len(), before.len() - 1);
        assert!(d.undo());
        assert_eq!(d.conditions.len(), 3);
        assert_eq!(d.takeoffs, before);
        assert!(d.redo());
        assert_eq!(d.conditions.len(), 2);
        assert!(d.undo());
        // A new edit clears redo.
        let first = d.takeoffs[0].id;
        d.delete_takeoffs(&[first]);
        assert!(!d.can_redo());
        assert!(d.undo());
        assert_eq!(d.takeoffs, before);
        // Undo all the way back to an empty project.
        while d.undo() {}
        assert!(d.conditions.is_empty() && d.takeoffs.is_empty());
        assert!(d.modified());
    }

    #[test]
    fn vertex_drag_updates_totals_and_undoes() {
        let mut d = filled();
        let area = d.takeoffs[1].id;
        d.checkpoint();
        let t = d.takeoff_mut(area).unwrap();
        crate::geom::move_vertex(&mut t.geometry, 2, pt(144.0, 72.0));
        d.touch();
        // Trapezoid 0..72 top, 0..144 at y=72: (72 + 144) / 2 * 72 pt^2, at 48/72 in per pt.
        let sf = (72.0 + 144.0) / 2.0 * 72.0 * (48.0f64 / 72.0).powi(2) / 144.0;
        assert!((q(&d.summary(), 1, 0) - sf).abs() < 1e-9);
        d.undo();
        assert!((q(&d.summary(), 1, 0) - 16.0).abs() < 1e-9);
    }

    #[test]
    fn duplicate_gets_new_number_and_id() {
        let mut d = filled();
        let c = d.duplicate_condition(d.conditions[0].id).unwrap();
        assert_eq!(c.number, 4);
        assert!(d.validate_condition(&c).is_ok());
        d.put_condition(c.clone());
        let mut clash = c;
        clash.number = 1;
        assert!(d.validate_condition(&clash).is_err());
    }

    /// OST-10-049, OST-10-051: a page repeated 3 times triples every total; undo restores.
    #[test]
    fn page_repeat_of_three_triples_summary() {
        let mut d = filled();
        let once = d.summary();
        d.set_page_repeat(2, 3);
        let three = d.summary();
        for (a, b) in once.iter().zip(&three) {
            for (qa, qb) in a.qty.iter().zip(&b.qty) {
                match (qa, qb) {
                    (Some((x, ux)), Some((y, uy))) => {
                        assert!((3.0 * x - y).abs() < 1e-9 && ux == uy)
                    }
                    (None, None) => {}
                    _ => panic!("slot changed"),
                }
            }
        }
        assert!(d.undo());
        assert_eq!(d.summary()[0].qty, once[0].qty);
    }

    /// OST-07-016, OST-07-020: zone rows plus Unassigned sum back to each Summary total.
    #[test]
    fn zone_summary_sums_back() {
        let mut d = filled();
        d.set_page_repeat(2, 2);
        d.add_zone(
            2,
            "Wing A",
            vec![
                pt(-1.0, -1.0),
                pt(36.0, -1.0),
                pt(36.0, 100.0),
                pt(-1.0, 100.0),
            ],
        )
        .unwrap();
        let total = d.summary();
        let zones = d.zone_summary().unwrap();
        assert!(zones.iter().any(|z| z.zone == "Wing A"));
        assert!(zones.iter().any(|z| z.zone == "Unassigned"));
        for t in &total {
            for slot in 0..3 {
                let Some((want, _)) = t.qty[slot] else {
                    continue;
                };
                let got: f64 = zones
                    .iter()
                    .filter(|z| z.row.id == t.id)
                    .filter_map(|z| z.row.qty[slot].map(|q| q.0))
                    .sum();
                assert!((got - want).abs() < 1e-6, "{} slot {slot}", t.name);
            }
        }
    }

    fn square(x: f64, y: f64, side: f64) -> Vec<Point> {
        vec![
            pt(x, y),
            pt(x + side, y),
            pt(x + side, y + side),
            pt(x, y + side),
        ]
    }

    /// OST-07-015: a drawn zone gets the default name, is part of undo, and redo puts it back.
    #[test]
    fn add_zone_default_name_and_undo() {
        let mut d = filled();
        let rev = d.rev;
        let id = d.add_zone(2, "  ", square(0.0, 0.0, 10.0)).unwrap();
        assert!(d.rev > rev);
        assert_eq!(d.typicals.zones[0].name, "Zone 1");
        assert_eq!(d.next_zone_name(), "Zone 2");
        d.undo();
        assert!(d.typicals.zones.is_empty());
        d.redo();
        assert_eq!(d.typicals.zones[0].id, id);
    }

    /// OST-07-016, OST-07-023: an overlapping or self-crossing zone is refused with the
    /// reason and nothing changes; touching zones, concave zones and the same ring on another
    /// page are fine.
    #[test]
    fn add_zone_rejects_overlap_and_self_crossing() {
        let mut d = filled();
        d.add_zone(2, "Core", square(0.0, 0.0, 10.0)).unwrap();
        let rev = d.rev;
        let undo = d.can_undo();
        let e = d.add_zone(2, "East", square(5.0, 5.0, 10.0)).unwrap_err();
        assert!(e.contains("East overlaps Core"), "{e}");
        let bow_tie = vec![pt(20.0, 0.0), pt(30.0, 10.0), pt(30.0, 0.0), pt(20.0, 20.0)];
        let e = d.add_zone(2, "Bow", bow_tie).unwrap_err();
        assert!(e.contains("Bow crosses itself"), "{e}");
        let e = d
            .add_zone(2, "Thin", vec![pt(50.0, 0.0), pt(60.0, 0.0)])
            .unwrap_err();
        assert!(e.contains("3 points"), "{e}");
        assert_eq!(d.rev, rev);
        assert_eq!(d.can_undo(), undo);
        assert_eq!(d.typicals.zones.len(), 1);
        d.add_zone(2, "Touching", square(10.0, 0.0, 10.0)).unwrap();
        d.add_zone(1, "Other page", square(5.0, 5.0, 10.0)).unwrap();
        let l_shape = vec![
            pt(20.0, 0.0),
            pt(40.0, 0.0),
            pt(40.0, 10.0),
            pt(30.0, 10.0),
            pt(30.0, 20.0),
            pt(20.0, 20.0),
        ];
        d.add_zone(2, "L", l_shape).unwrap();
        assert_eq!(d.typicals.zones.len(), 4);
    }

    /// OST-07-015, OST-07-020: deleting a zone returns its takeoff to Unassigned; undo restores.
    #[test]
    fn delete_zone_with_undo() {
        let mut d = filled();
        let id = d.add_zone(2, "Wing A", square(-1.0, -1.0, 200.0)).unwrap();
        assert!(d.zone_summary().unwrap().iter().any(|z| z.zone == "Wing A"));
        assert!(d.delete_zone(id));
        assert!(!d.delete_zone(id));
        assert!(d.typicals.zones.is_empty());
        assert!(d
            .zone_summary()
            .unwrap()
            .iter()
            .all(|z| z.zone == "Unassigned"));
        d.undo();
        assert_eq!(d.typicals.zones.len(), 1);
    }

    /// OST-07-015: rename is undoable, blank names and unknown zones are refused.
    #[test]
    fn rename_zone_checks_name() {
        let mut d = filled();
        let id = d.add_zone(2, "Core", square(0.0, 0.0, 10.0)).unwrap();
        assert!(d.rename_zone(id, "   ").is_err());
        assert!(d.rename_zone(id + 99, "X").is_err());
        let rev = d.rev;
        d.rename_zone(id, "Core").unwrap();
        assert_eq!(d.rev, rev, "same name records nothing");
        d.rename_zone(id, " Lobby ").unwrap();
        assert_eq!(d.typicals.zones[0].name, "Lobby");
        d.undo();
        assert_eq!(d.typicals.zones[0].name, "Core");
    }

    /// `filled()` with page 1 given the same scale as page 0.
    fn two_scaled() -> Doc {
        let mut d = filled();
        let s = d.pages[0].scale.clone().unwrap();
        d.pages[1].scale = Some(s);
        d
    }

    fn shift(tx: f64, ty: f64) -> Similarity {
        Similarity {
            tx,
            ty,
            ..Similarity::IDENTITY
        }
    }

    // OST-11-049, OST-11-059
    #[test]
    fn overlay_set_align_toggle_and_undo() {
        let mut d = filled();
        assert!(d.set_overlay(0, 0).is_err());
        assert!(d
            .align_overlay(
                0,
                [pt(0.0, 0.0), pt(1.0, 0.0)],
                [pt(0.0, 0.0), pt(2.0, 0.0)]
            )
            .is_err());
        d.set_overlay(0, 1).unwrap();
        let o = *d.overlay(0).unwrap();
        assert_eq!(o.page_id, d.pages[1].id);
        assert_eq!(o.align, Similarity::IDENTITY);
        assert!(o.visible);
        let t = d
            .align_overlay(
                0,
                [pt(0.0, 0.0), pt(10.0, 0.0)],
                [pt(5.0, 5.0), pt(25.0, 5.0)],
            )
            .unwrap();
        assert!((t.scale - 2.0).abs() < 1e-12);
        assert_eq!(d.overlay(0).unwrap().align, t);
        // Coincident points are refused and change nothing.
        assert!(d
            .align_overlay(
                0,
                [pt(1.0, 1.0), pt(1.0, 1.0)],
                [pt(0.0, 0.0), pt(1.0, 0.0)]
            )
            .is_err());
        assert_eq!(d.overlay(0).unwrap().align, t);
        d.set_overlay_visible(0, false);
        assert!(!d.overlay(0).unwrap().visible);
        assert!(d.undo());
        assert!(d.overlay(0).unwrap().visible);
        assert!(d.undo());
        assert_eq!(d.overlay(0).unwrap().align, Similarity::IDENTITY);
        d.clear_overlay(0);
        assert!(d.overlay(0).is_none());
        assert!(d.undo());
        assert!(d.overlay(0).is_some());
    }

    // OST-11-049 to OST-11-063
    #[test]
    fn replace_sheet_moves_takeoff_and_keeps_totals() {
        let mut d = two_scaled();
        let before = d.summary();
        let n = d.takeoffs.len();
        let r = d.replace_sheet(0, 1, &shift(100.0, 100.0)).unwrap();
        assert_eq!(
            r,
            CarryReport {
                moved: n,
                partly_outside: 0,
                outside: 0
            }
        );
        let new_id = d.pages[1].id;
        assert!(d.takeoffs.iter().all(|t| t.page_id == new_id));
        assert_eq!(d.takeoffs[3].geometry, Geometry::Point(pt(120.0, 110.0)));
        // Same scale, translation only: totals unchanged.
        let after = d.summary();
        for i in 0..3 {
            assert!((q(&after, i, 0) - q(&before, i, 0)).abs() < 1e-9);
        }
        assert!(d.undo());
        assert!(d.takeoffs.iter().all(|t| t.page_id == d.pages[0].id));
    }

    // OST-11-049 to OST-11-063
    #[test]
    fn replace_sheet_reports_off_page_and_refuses_bad_targets() {
        let mut d = two_scaled();
        // Shift left by 50: the count at x=10 and x=20 go off the page; the 0..72 shapes
        // straddle the edge.
        let r = d.replace_sheet(0, 1, &shift(-50.0, 0.0)).unwrap();
        assert_eq!(r.moved, 4);
        assert_eq!(r.outside, 2);
        assert_eq!(r.partly_outside, 2);
        // Same page, unscaled target, missing page: errors, no change.
        let mut d = filled();
        let snapshot = d.takeoffs.clone();
        assert!(d.replace_sheet(0, 0, &Similarity::IDENTITY).is_err());
        assert!(d.replace_sheet(0, 1, &Similarity::IDENTITY).is_err());
        assert!(d.replace_sheet(0, 9, &Similarity::IDENTITY).is_err());
        assert_eq!(d.takeoffs, snapshot);
        // Nothing on the old page: zero moved and no undo step.
        let mut d = two_scaled();
        let undo_before = d.can_undo();
        let r = d.replace_sheet(1, 0, &Similarity::IDENTITY).unwrap();
        assert_eq!(r, CarryReport::default());
        assert_eq!(d.can_undo(), undo_before);
    }

    #[test]
    fn revision_delta_reports_added_removed_changed() {
        let mut d = two_scaled();
        let ids: Vec<Id> = d.conditions.iter().map(|c| c.id).collect();
        // Page 1: the linear at double length, one count, no area.
        d.add_takeoff(
            1,
            ids[0],
            Geometry::Polyline(vec![pt(0.0, 0.0), pt(144.0, 0.0), pt(144.0, 72.0)]),
        )
        .unwrap();
        d.add_takeoff(1, ids[2], Geometry::Point(pt(5.0, 5.0)))
            .unwrap();
        let rows = d.revision_delta(0, 1, 1e-6).unwrap();
        let row = |id: Id| rows.iter().find(|r| r.condition_id == id).unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(row(ids[0]).kind, DeltaKind::Changed);
        assert!((row(ids[0]).delta - 6.0).abs() < 1e-9);
        assert_eq!(row(ids[0]).unit, "LF");
        assert_eq!(row(ids[1]).kind, DeltaKind::Removed);
        assert!((row(ids[1]).before - 16.0).abs() < 1e-9);
        assert_eq!(row(ids[2]).kind, DeltaKind::Changed);
        assert!((row(ids[2]).delta + 1.0).abs() < 1e-9);
        // Reversed: the area is added.
        let back = d.revision_delta(1, 0, 1e-6).unwrap();
        assert!(back
            .iter()
            .any(|r| r.condition_id == ids[1] && r.kind == DeltaKind::Added));
        // A page against itself: no rows. Bad tolerance or page: an error.
        assert!(d.revision_delta(0, 0, 0.0).unwrap().is_empty());
        assert!(d.revision_delta(0, 1, -1.0).is_err());
        assert!(d.revision_delta(0, 9, 0.0).is_err());
    }
}
