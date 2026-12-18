//! Typical areas, typical groups and repeating pages: how one drawn instance of takeoff
//! becomes many in the totals (spec section 11, OST-10-001 to OST-10-062, Summary options
//! OST-12-012 to OST-12-018).
//!
//! The input is already measured: each [`Piece`] carries the single-instance quantities of
//! one condition (Q1 to Q3, signed, so negative takeoff subtracts, OST-10-026). This module
//! only decides how often each piece counts and in which bid area, and records every
//! multiplier on the way so the Summary can show single-instance and cumulative numbers.
//!
//! The three methods (OST-10-001):
//! - Typical areas (OST-10-007 to OST-10-018): a piece assigned to a typical area counts
//!   `count(typical area, bid area)` times in each bid area of the count grid. Its own bid
//!   area is ignored. result(condition, bid area) = direct takeoff + sum over typical areas
//!   of (single instance qty * count in that bid area). [inferred] OST-10-010, OST-12-015
//! - Typical groups (OST-10-019 to OST-10-047): pieces inside a group frame count only
//!   through markers. Each marker adds its count (1 unless set to N, OST-10-043) copies of
//!   the frame content in the marker's own page and bid area (OST-10-047). No markers, no
//!   quantity (OST-10-025). total = outside frames + sum over markers (frame qty * marker
//!   count). [inferred] OST-10-026
//! - Repeating pages (OST-10-048 to OST-10-062): a page with N virtual pages counts N times,
//!   never once more for the typical page itself (OST-10-049). Each virtual page may move a
//!   master bid area to another bid area (OST-10-058); an unmapped area keeps its own.
//!   total(condition, area A) = sum over virtual pages p of qty(master area m) where
//!   map(p, m) = A. [inferred] OST-10-062, OST-12-018
//!
//! Typical areas cannot be combined with typical groups or repeating pages in one bid
//! (OST-10-005); this is an error here. Groups and repeating pages combine (OST-10-049): a
//! marker placed on a typical page counts once per virtual page.
//!
//! Nesting: OST does not nest groups. A marker placed inside another group's frame acts as
//! regular takeoff, not as frame content (OST-10-042). That is the default here
//! (`nest_groups: false`). With `nest_groups: true` a marker inside a frame becomes part of
//! that frame, so it is multiplied by the outer group's markers and allocated to their
//! pages and bid areas (no ledger ID yet: our extension beyond OST, for Pantheon).
//!
//! unknown: rounding of multiplied results (U-09). Nothing is rounded here. A typical area
//! with no count rows counts zero times here, while `ost_totals::condition_totals` keeps an
//! uncopied typical area's own row once; which one OST's Summary does is not known yet.

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::model::Id;

/// Q1 to Q3 of one condition. `None` is an unused slot and stays `None` when multiplied.
pub type Qty = [Option<f64>; 3];

/// Longest typical area name (OST-10-012).
pub const TYPICAL_AREA_NAME_MAX: usize = 50;
/// Longest typical group name; groups share the condition name limit (OST-05-012).
pub const GROUP_NAME_MAX: usize = 255;

/// What a piece of takeoff belongs to besides its page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Owner {
    /// Ordinary takeoff, counted once on its page and in its bid area.
    Direct,
    /// Assigned to a typical area: multiplied by the count grid (OST-10-010).
    TypicalArea(Id),
    /// Inside a typical group frame: counted only through markers (OST-10-025).
    Group(Id),
}

/// The single-instance quantities of one condition from one takeoff (or one summed row).
#[derive(Debug, Clone, PartialEq)]
pub struct Piece {
    pub condition: Id,
    pub page: Id,
    /// Ignored for typical-area and group pieces (OST-10-010, OST-10-047).
    pub bid_area: Option<Id>,
    pub owner: Owner,
    pub quantities: Qty,
}

/// A typical area, such as one apartment type at one height (OST-10-007, OST-10-008).
#[derive(Debug, Clone, PartialEq)]
pub struct TypicalArea {
    pub id: Id,
    pub name: String,
}

/// One cell of the count grid: how often a typical area occurs in a bid area (OST-10-013).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TypicalAreaCount {
    pub typical_area: Id,
    pub bid_area: Id,
    /// Whole or not, but finite and not negative.
    pub count: f64,
}

/// A typical group: a frame of takeoff repeated at markers (OST-10-019, OST-10-023).
#[derive(Debug, Clone, PartialEq)]
pub struct TypicalGroup {
    pub id: Id,
    pub name: String,
}

/// A marker (instance) of a typical group (OST-10-038 to OST-10-047).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GroupMarker {
    pub id: Id,
    pub group: Id,
    pub page: Id,
    /// Only the marker's bid area counts for the frame content (OST-10-047).
    pub bid_area: Option<Id>,
    /// Copies this marker stands for: 1 for a plain marker, N after "set marker count"
    /// (OST-10-043). 0 adds nothing.
    pub count: u32,
    /// The group whose frame this marker sits in, if any. Only used with `nest_groups`.
    pub inside_frame_of: Option<Id>,
}

/// One row of a virtual page's area assignments (OST-10-058). `None` is unassigned.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AreaMap {
    pub from: Option<Id>,
    pub to: Option<Id>,
}

/// A virtual copy of a typical page (OST-10-051, OST-10-052).
#[derive(Debug, Clone, PartialEq)]
pub struct VirtualPage {
    pub id: Id,
    pub areas: Vec<AreaMap>,
}

/// A typical page and its virtual copies. No virtual pages means an ordinary page that
/// counts once (OST-10-051: Repeats 0 creates nothing).
#[derive(Debug, Clone, PartialEq)]
pub struct RepeatingPage {
    pub page: Id,
    pub virtual_pages: Vec<VirtualPage>,
}

impl RepeatingPage {
    /// `repeats` virtual pages with ids `first_virtual_id..`, keeping every bid area as is.
    pub fn uniform(page: Id, first_virtual_id: Id, repeats: u32) -> Self {
        Self {
            page,
            virtual_pages: (0..Id::from(repeats))
                .map(|i| VirtualPage {
                    id: first_virtual_id + i,
                    areas: Vec::new(),
                })
                .collect(),
        }
    }

    /// The Repeats number shown for the page (OST-10-051).
    pub fn repeats(&self) -> usize {
        self.virtual_pages.len()
    }
}

/// Everything one bid needs for its typical math.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TypicalsInput {
    pub pieces: Vec<Piece>,
    pub typical_areas: Vec<TypicalArea>,
    pub typical_area_counts: Vec<TypicalAreaCount>,
    pub groups: Vec<TypicalGroup>,
    pub markers: Vec<GroupMarker>,
    pub repeating_pages: Vec<RepeatingPage>,
    /// Off: OST behavior, a marker inside a frame counts as regular takeoff (OST-10-042).
    /// On: it is frame content and is multiplied by the outer group (see module docs).
    pub nest_groups: bool,
}

/// One multiplier applied to a piece, in order from outermost to innermost.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Factor {
    /// Count grid cell (OST-10-010).
    TypicalArea {
        typical_area: Id,
        bid_area: Id,
        count: f64,
    },
    /// A group marker and its count (OST-10-040, OST-10-043).
    GroupMarker { group: Id, marker: Id, count: u32 },
    /// One virtual copy of a typical page; it counts once (OST-10-049).
    VirtualPage { page: Id, virtual_page: Id },
}

/// One piece placed once in the totals, with where its multiplier came from.
#[derive(Debug, Clone, PartialEq)]
pub struct Contribution {
    pub condition: Id,
    /// Page the takeoff is drawn on (the frame's page for group content).
    pub source_page: Id,
    /// Page the quantity lands on: the source page, or the marker's page for group content.
    pub page: Id,
    /// Set when the quantity lands on a virtual copy of `page`.
    pub virtual_page: Option<Id>,
    /// Bid area the quantity is allocated to.
    pub bid_area: Option<Id>,
    pub owner: Owner,
    /// Single-instance quantity (OST-12-013, OST-12-016).
    pub base: Qty,
    /// Product of every factor's count; 1 with no factors.
    pub multiplier: f64,
    pub factors: Vec<Factor>,
    /// `base * multiplier`.
    pub total: Qty,
}

/// Cumulative totals of one condition and every contribution behind them.
#[derive(Debug, Clone, PartialEq)]
pub struct ConditionTotal {
    pub condition: Id,
    /// Sum of the contributions. A slot any piece uses is `Some`, even when it sums to 0.
    pub total: Qty,
    pub contributions: Vec<Contribution>,
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum TypicalsError {
    #[error("{what} is not a finite number")]
    NotFinite { what: String },
    #[error("typical area {typical_area} has a negative count ({count}) in bid area {bid_area}")]
    NegativeCount {
        typical_area: Id,
        bid_area: Id,
        count: f64,
    },
    #[error("{kind} id {id} is used twice")]
    Duplicate { kind: &'static str, id: Id },
    #[error("typical area {typical_area} has two counts for bid area {bid_area}")]
    DuplicateCount { typical_area: Id, bid_area: Id },
    #[error("{kind} {id} is not defined")]
    Unknown { kind: &'static str, id: Id },
    #[error("{kind} {id} name {reason}")]
    BadName {
        kind: &'static str,
        id: Id,
        reason: &'static str,
    },
    #[error("typical areas cannot be combined with typical groups or repeating pages")]
    MixedMethods,
    #[error("typical group {0} contains itself through nested markers")]
    GroupCycle(Id),
    #[error("takeoff of typical group {group} is on more than one page")]
    FrameSpansPages { group: Id },
    #[error("virtual page {virtual_page} maps bid area {from:?} twice")]
    DuplicateAreaMap { virtual_page: Id, from: Option<Id> },
}

pub type Result<T> = std::result::Result<T, TypicalsError>;

/// Where one copy of a piece lands before page repeats.
#[derive(Debug, Clone)]
struct Placement {
    page: Id,
    bid_area: Option<Id>,
    multiplier: f64,
    factors: Vec<Factor>,
}

fn scaled(q: &Qty, m: f64) -> Qty {
    q.map(|v| v.map(|v| v * m))
}

fn add_into(sum: &mut Qty, q: &Qty) {
    for (s, v) in sum.iter_mut().zip(q) {
        if let Some(v) = v {
            *s = Some(s.unwrap_or(0.0) + v);
        }
    }
}

fn check_name(kind: &'static str, id: Id, name: &str, max: usize) -> Result<()> {
    let reason = if name.trim().is_empty() {
        "must not be empty"
    } else if name.chars().count() > max {
        "is too long"
    } else {
        return Ok(());
    };
    Err(TypicalsError::BadName { kind, id, reason })
}

fn unique_ids(kind: &'static str, ids: impl Iterator<Item = Id>) -> Result<HashSet<Id>> {
    let mut seen = HashSet::new();
    for id in ids {
        if !seen.insert(id) {
            return Err(TypicalsError::Duplicate { kind, id });
        }
    }
    Ok(seen)
}

/// Checks every rule a bid's typical setup must meet; `roll_up` calls it first.
pub fn validate(input: &TypicalsInput) -> Result<()> {
    let areas = unique_ids("typical area", input.typical_areas.iter().map(|t| t.id))?;
    let groups = unique_ids("typical group", input.groups.iter().map(|g| g.id))?;
    unique_ids("group marker", input.markers.iter().map(|m| m.id))?;
    unique_ids(
        "repeating page",
        input.repeating_pages.iter().map(|r| r.page),
    )?;
    unique_ids(
        "virtual page",
        input
            .repeating_pages
            .iter()
            .flat_map(|r| r.virtual_pages.iter().map(|v| v.id)),
    )?;
    for t in &input.typical_areas {
        check_name("typical area", t.id, &t.name, TYPICAL_AREA_NAME_MAX)?;
    }
    for g in &input.groups {
        check_name("typical group", g.id, &g.name, GROUP_NAME_MAX)?;
    }
    let repeating = input
        .repeating_pages
        .iter()
        .any(|r| !r.virtual_pages.is_empty());
    if !input.typical_areas.is_empty() && (!input.groups.is_empty() || repeating) {
        return Err(TypicalsError::MixedMethods);
    }
    let mut cells = HashSet::new();
    for c in &input.typical_area_counts {
        if !areas.contains(&c.typical_area) {
            return Err(TypicalsError::Unknown {
                kind: "typical area",
                id: c.typical_area,
            });
        }
        if !c.count.is_finite() {
            return Err(TypicalsError::NotFinite {
                what: format!(
                    "count of typical area {} in bid area {}",
                    c.typical_area, c.bid_area
                ),
            });
        }
        if c.count < 0.0 {
            return Err(TypicalsError::NegativeCount {
                typical_area: c.typical_area,
                bid_area: c.bid_area,
                count: c.count,
            });
        }
        if !cells.insert((c.typical_area, c.bid_area)) {
            return Err(TypicalsError::DuplicateCount {
                typical_area: c.typical_area,
                bid_area: c.bid_area,
            });
        }
    }
    for m in &input.markers {
        for g in std::iter::once(m.group).chain(m.inside_frame_of) {
            if !groups.contains(&g) {
                return Err(TypicalsError::Unknown {
                    kind: "typical group",
                    id: g,
                });
            }
        }
    }
    for r in &input.repeating_pages {
        for v in &r.virtual_pages {
            let mut from = HashSet::new();
            for a in &v.areas {
                if !from.insert(a.from) {
                    return Err(TypicalsError::DuplicateAreaMap {
                        virtual_page: v.id,
                        from: a.from,
                    });
                }
            }
        }
    }
    let mut frame_page: HashMap<Id, Id> = HashMap::new();
    for p in &input.pieces {
        if p.quantities.iter().flatten().any(|v| !v.is_finite()) {
            return Err(TypicalsError::NotFinite {
                what: format!("quantity of condition {} on page {}", p.condition, p.page),
            });
        }
        match p.owner {
            Owner::Direct => {}
            Owner::TypicalArea(t) if !areas.contains(&t) => {
                return Err(TypicalsError::Unknown {
                    kind: "typical area",
                    id: t,
                })
            }
            Owner::TypicalArea(_) => {}
            Owner::Group(g) => {
                if !groups.contains(&g) {
                    return Err(TypicalsError::Unknown {
                        kind: "typical group",
                        id: g,
                    });
                }
                // One frame per group (OST-10-023), so its content sits on one page.
                if *frame_page.entry(g).or_insert(p.page) != p.page {
                    return Err(TypicalsError::FrameSpansPages { group: g });
                }
            }
        }
    }
    Ok(())
}

struct Ctx<'a> {
    input: &'a TypicalsInput,
    markers_of: HashMap<Id, Vec<&'a GroupMarker>>,
    repeats_of: HashMap<Id, &'a RepeatingPage>,
}

impl Ctx<'_> {
    /// Every place a group's frame content lands, before page repeats (OST-10-040,
    /// OST-10-047; nesting per module docs).
    fn placements(
        &self,
        group: Id,
        memo: &mut HashMap<Id, Vec<Placement>>,
        visiting: &mut HashSet<Id>,
    ) -> Result<Vec<Placement>> {
        if let Some(p) = memo.get(&group) {
            return Ok(p.clone());
        }
        if !visiting.insert(group) {
            return Err(TypicalsError::GroupCycle(group));
        }
        let mut out = Vec::new();
        for m in self.markers_of.get(&group).into_iter().flatten() {
            let factor = Factor::GroupMarker {
                group,
                marker: m.id,
                count: m.count,
            };
            let count = f64::from(m.count);
            match m.inside_frame_of.filter(|_| self.input.nest_groups) {
                Some(outer) => {
                    for p in self.placements(outer, memo, visiting)? {
                        let mut factors = p.factors;
                        factors.push(factor);
                        out.push(Placement {
                            page: p.page,
                            bid_area: p.bid_area,
                            multiplier: p.multiplier * count,
                            factors,
                        });
                    }
                }
                None => out.push(Placement {
                    page: m.page,
                    bid_area: m.bid_area,
                    multiplier: count,
                    factors: vec![factor],
                }),
            }
        }
        visiting.remove(&group);
        memo.insert(group, out.clone());
        Ok(out)
    }

    /// Applies the page's virtual copies: each counts once and may move the bid area
    /// (OST-10-049, OST-10-058, OST-10-062). An ordinary page passes through.
    fn repeat(&self, p: Placement) -> Vec<(Option<Id>, Placement)> {
        let Some(rp) = self
            .repeats_of
            .get(&p.page)
            .filter(|r| !r.virtual_pages.is_empty())
        else {
            return vec![(None, p)];
        };
        rp.virtual_pages
            .iter()
            .map(|v| {
                let bid_area = v
                    .areas
                    .iter()
                    .find(|a| a.from == p.bid_area)
                    .map_or(p.bid_area, |a| a.to);
                let mut factors = p.factors.clone();
                factors.push(Factor::VirtualPage {
                    page: p.page,
                    virtual_page: v.id,
                });
                (
                    Some(v.id),
                    Placement {
                        page: p.page,
                        bid_area,
                        multiplier: p.multiplier,
                        factors,
                    },
                )
            })
            .collect()
    }
}

/// Rolls single-instance pieces up into cumulative per-condition totals, sorted by
/// condition id, with one contribution per place each piece lands (module docs).
pub fn roll_up(input: &TypicalsInput) -> Result<Vec<ConditionTotal>> {
    validate(input)?;
    let mut markers_of: HashMap<Id, Vec<&GroupMarker>> = HashMap::new();
    for m in &input.markers {
        markers_of.entry(m.group).or_default().push(m);
    }
    let ctx = Ctx {
        input,
        markers_of,
        repeats_of: input.repeating_pages.iter().map(|r| (r.page, r)).collect(),
    };
    let mut memo = HashMap::new();
    let mut out: BTreeMap<Id, ConditionTotal> = BTreeMap::new();
    for piece in &input.pieces {
        let placements = match piece.owner {
            Owner::Direct => vec![Placement {
                page: piece.page,
                bid_area: piece.bid_area,
                multiplier: 1.0,
                factors: Vec::new(),
            }],
            Owner::TypicalArea(t) => input
                .typical_area_counts
                .iter()
                .filter(|c| c.typical_area == t)
                .map(|c| Placement {
                    page: piece.page,
                    bid_area: Some(c.bid_area),
                    multiplier: c.count,
                    factors: vec![Factor::TypicalArea {
                        typical_area: t,
                        bid_area: c.bid_area,
                        count: c.count,
                    }],
                })
                .collect(),
            Owner::Group(g) => ctx.placements(g, &mut memo, &mut HashSet::new())?,
        };
        let entry = out
            .entry(piece.condition)
            .or_insert_with(|| ConditionTotal {
                condition: piece.condition,
                total: [None; 3],
                contributions: Vec::new(),
            });
        // A used slot reads 0 even when nothing multiplies it yet (OST-10-025).
        add_into(&mut entry.total, &scaled(&piece.quantities, 0.0));
        for (virtual_page, p) in placements.into_iter().flat_map(|p| ctx.repeat(p)) {
            let total = scaled(&piece.quantities, p.multiplier);
            add_into(&mut entry.total, &total);
            entry.contributions.push(Contribution {
                condition: piece.condition,
                source_page: piece.page,
                page: p.page,
                virtual_page,
                bid_area: p.bid_area,
                owner: piece.owner,
                base: piece.quantities,
                multiplier: p.multiplier,
                factors: p.factors,
                total,
            });
        }
    }
    Ok(out.into_values().collect())
}

/// Cumulative totals split by (condition, bid area), as the Summary grouped by area shows
/// them (OST-12-013, OST-10-060).
pub fn totals_by_area(totals: &[ConditionTotal]) -> BTreeMap<(Id, Option<Id>), Qty> {
    let mut out: BTreeMap<(Id, Option<Id>), Qty> = BTreeMap::new();
    for c in totals.iter().flat_map(|t| &t.contributions) {
        add_into(
            out.entry((c.condition, c.bid_area)).or_insert([None; 3]),
            &c.total,
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(v: f64) -> Qty {
        [Some(v), None, None]
    }

    fn piece(condition: Id, page: Id, bid_area: Option<Id>, owner: Owner, v: f64) -> Piece {
        Piece {
            condition,
            page,
            bid_area,
            owner,
            quantities: q(v),
        }
    }

    fn group(id: Id) -> TypicalGroup {
        TypicalGroup {
            id,
            name: format!("Group {id}"),
        }
    }

    fn marker(id: Id, group: Id, page: Id, bid_area: Option<Id>, count: u32) -> GroupMarker {
        GroupMarker {
            id,
            group,
            page,
            bid_area,
            count,
            inside_frame_of: None,
        }
    }

    fn typ_area(id: Id) -> TypicalArea {
        TypicalArea {
            id,
            name: format!("Unit {id}"),
        }
    }

    fn cell(typical_area: Id, bid_area: Id, count: f64) -> TypicalAreaCount {
        TypicalAreaCount {
            typical_area,
            bid_area,
            count,
        }
    }

    fn total(totals: &[ConditionTotal], condition: Id) -> f64 {
        totals
            .iter()
            .find(|t| t.condition == condition)
            .and_then(|t| t.total[0])
            .unwrap()
    }

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    // OST-10-001: plain takeoff on an ordinary page counts once with no factors.
    #[test]
    fn direct_takeoff_counts_once() {
        let input = TypicalsInput {
            pieces: vec![piece(1, 10, Some(5), Owner::Direct, 12.5)],
            ..Default::default()
        };
        let t = roll_up(&input).unwrap();
        assert_eq!(t.len(), 1);
        let c = &t[0].contributions[0];
        assert!(near(c.multiplier, 1.0) && c.factors.is_empty());
        assert_eq!((c.page, c.bid_area, c.virtual_page), (10, Some(5), None));
        assert_eq!(t[0].total, q(12.5));
    }

    // OST-10-010, OST-10-014: 10 units per floor, 4 floors in 2 buildings gives 80 copies;
    // direct takeoff adds on top and the typical piece's own bid area is ignored.
    #[test]
    fn typical_area_multiplies_by_grid_count() {
        let mut counts = Vec::new();
        for floor in 0..8 {
            counts.push(cell(3, 100 + floor, 10.0));
        }
        let input = TypicalsInput {
            pieces: vec![
                piece(1, 10, Some(999), Owner::TypicalArea(3), 2.0),
                piece(1, 11, Some(100), Owner::Direct, 7.0),
            ],
            typical_areas: vec![typ_area(3)],
            typical_area_counts: counts,
            ..Default::default()
        };
        let t = roll_up(&input).unwrap();
        assert!(near(total(&t, 1), 80.0 * 2.0 + 7.0));
        let by_area = totals_by_area(&t);
        assert!(near(by_area[&(1, Some(100))][0].unwrap(), 20.0 + 7.0));
        assert!(near(by_area[&(1, Some(107))][0].unwrap(), 20.0));
        assert!(!by_area.contains_key(&(1, Some(999))));
        let c = &t[0].contributions[0];
        assert_eq!(
            c.factors,
            vec![Factor::TypicalArea {
                typical_area: 3,
                bid_area: 100,
                count: 10.0
            }]
        );
        assert_eq!(c.base, q(2.0));
    }

    // OST-10-010, OST-10-013: a count of 0 adds nothing, a count of 1 adds one copy, and a
    // typical area with no count cells counts zero times.
    #[test]
    fn typical_area_counts_zero_and_one() {
        let input = TypicalsInput {
            pieces: vec![
                piece(1, 10, None, Owner::TypicalArea(3), 5.0),
                piece(2, 10, None, Owner::TypicalArea(4), 9.0),
            ],
            typical_areas: vec![typ_area(3), typ_area(4)],
            typical_area_counts: vec![cell(3, 100, 0.0), cell(3, 101, 1.0)],
            ..Default::default()
        };
        let t = roll_up(&input).unwrap();
        assert!(near(total(&t, 1), 5.0));
        assert_eq!(t[0].contributions.len(), 2);
        assert!(near(t[0].contributions[0].total[0].unwrap(), 0.0));
        assert!(near(total(&t, 2), 0.0));
        assert!(t[1].contributions.is_empty());
    }

    // OST-10-025, OST-10-033: frame content is out of the totals until a marker exists.
    #[test]
    fn group_without_markers_counts_nothing() {
        let input = TypicalsInput {
            pieces: vec![
                piece(1, 10, Some(5), Owner::Group(7), 40.0),
                piece(1, 10, Some(5), Owner::Direct, 3.0),
            ],
            groups: vec![group(7)],
            ..Default::default()
        };
        let t = roll_up(&input).unwrap();
        assert!(near(total(&t, 1), 3.0));
        assert_eq!(t[0].contributions.len(), 1);
    }

    // OST-10-026, OST-10-040, OST-10-043, OST-10-044, OST-10-047: each marker adds its
    // count of frame copies in its own page and bid area; negative takeoff subtracts; a
    // marker set to 0 adds nothing; the frame content's own bid area is ignored.
    #[test]
    fn group_markers_multiply_frame_content() {
        let input = TypicalsInput {
            pieces: vec![
                piece(1, 10, Some(999), Owner::Group(7), 30.0),
                piece(1, 10, Some(999), Owner::Group(7), -5.0),
            ],
            groups: vec![group(7)],
            markers: vec![
                marker(70, 7, 20, Some(1), 1),
                marker(71, 7, 21, Some(2), 3),
                marker(72, 7, 21, Some(3), 0),
            ],
            ..Default::default()
        };
        let t = roll_up(&input).unwrap();
        assert!(near(total(&t, 1), 25.0 * 4.0));
        let by_area = totals_by_area(&t);
        assert!(near(by_area[&(1, Some(1))][0].unwrap(), 25.0));
        assert!(near(by_area[&(1, Some(2))][0].unwrap(), 75.0));
        assert!(near(by_area[&(1, Some(3))][0].unwrap(), 0.0));
        let c = &t[0].contributions[1];
        assert_eq!((c.source_page, c.page, c.bid_area), (10, 21, Some(2)));
        assert_eq!(
            c.factors,
            vec![Factor::GroupMarker {
                group: 7,
                marker: 71,
                count: 3
            }]
        );
    }

    // OST-10-042 (default) versus nesting (no ledger ID yet): group 8's marker sits in group
    // 7's frame; group 7 has markers of count 2 and 1.
    #[test]
    fn nested_groups_multiply_only_when_enabled() {
        let mut inner = marker(80, 8, 10, Some(99), 2);
        inner.inside_frame_of = Some(7);
        let mut input = TypicalsInput {
            pieces: vec![
                piece(1, 10, None, Owner::Group(7), 10.0),
                piece(2, 12, None, Owner::Group(8), 1.0),
            ],
            groups: vec![group(7), group(8)],
            markers: vec![
                marker(70, 7, 20, Some(1), 2),
                marker(71, 7, 21, Some(2), 1),
                inner,
            ],
            ..Default::default()
        };
        // OST: the inner marker is regular takeoff, counted twice where it sits.
        let t = roll_up(&input).unwrap();
        assert!(near(total(&t, 1), 30.0));
        assert!(near(total(&t, 2), 2.0));
        assert_eq!(t[1].contributions[0].bid_area, Some(99));

        input.nest_groups = true;
        let t = roll_up(&input).unwrap();
        assert!(near(total(&t, 1), 30.0));
        // 2 copies per outer frame copy, 3 outer copies.
        assert!(near(total(&t, 2), 6.0));
        let by_area = totals_by_area(&t);
        assert!(near(by_area[&(2, Some(1))][0].unwrap(), 4.0));
        assert!(near(by_area[&(2, Some(2))][0].unwrap(), 2.0));
        assert!(!by_area.contains_key(&(2, Some(99))));
        let c = &t[1].contributions[0];
        assert!(near(c.multiplier, 4.0));
        assert_eq!(
            c.factors,
            vec![
                Factor::GroupMarker {
                    group: 7,
                    marker: 70,
                    count: 2
                },
                Factor::GroupMarker {
                    group: 8,
                    marker: 80,
                    count: 2
                },
            ]
        );
    }

    // Nesting three deep (no ledger ID yet): 2 * 3 * 4 copies.
    #[test]
    fn nesting_three_levels_multiplies_through() {
        let mut m2 = marker(2, 2, 10, None, 3);
        m2.inside_frame_of = Some(1);
        let mut m3 = marker(3, 3, 11, None, 4);
        m3.inside_frame_of = Some(2);
        let input = TypicalsInput {
            pieces: vec![
                piece(1, 10, None, Owner::Group(1), 0.0),
                piece(1, 11, None, Owner::Group(2), 0.0),
                piece(5, 12, None, Owner::Group(3), 1.5),
            ],
            groups: vec![group(1), group(2), group(3)],
            markers: vec![marker(1, 1, 30, Some(8), 2), m2, m3],
            nest_groups: true,
            ..Default::default()
        };
        let t = roll_up(&input).unwrap();
        assert!(near(total(&t, 5), 1.5 * 24.0));
        let c = &t[1].contributions[0];
        assert_eq!((c.page, c.bid_area, c.factors.len()), (30, Some(8), 3));
    }

    // OST-10-049, OST-10-062, OST-12-018: 100 SF on a typical page repeated 5 times onto
    // floors 1 to 5 gives 500 SF, 100 per floor; the typical page itself is not counted.
    #[test]
    fn repeating_page_counts_each_virtual_page_once() {
        let rp = RepeatingPage {
            page: 10,
            virtual_pages: (1..=5)
                .map(|f| VirtualPage {
                    id: 200 + f,
                    areas: vec![AreaMap {
                        from: Some(1),
                        to: Some(f),
                    }],
                })
                .collect(),
        };
        let input = TypicalsInput {
            pieces: vec![
                piece(1, 10, Some(1), Owner::Direct, 100.0),
                // Unassigned takeoff has no mapping row, so it stays unassigned.
                piece(2, 10, None, Owner::Direct, 4.0),
                piece(1, 11, Some(1), Owner::Direct, 1.0),
            ],
            repeating_pages: vec![rp],
            ..Default::default()
        };
        let t = roll_up(&input).unwrap();
        assert!(near(total(&t, 1), 501.0));
        assert!(near(total(&t, 2), 20.0));
        let by_area = totals_by_area(&t);
        for f in 2..=5 {
            assert!(near(by_area[&(1, Some(f))][0].unwrap(), 100.0));
        }
        assert!(near(by_area[&(1, Some(1))][0].unwrap(), 101.0));
        assert!(near(by_area[&(2, None)][0].unwrap(), 20.0));
        let c = &t[0].contributions[2];
        assert_eq!((c.virtual_page, c.bid_area), (Some(203), Some(3)));
        assert_eq!(
            c.factors,
            vec![Factor::VirtualPage {
                page: 10,
                virtual_page: 203
            }]
        );
    }

    // OST-10-051, OST-10-049: Repeats 0 is an ordinary page (counts once); Repeats 1 is one
    // virtual page (also once, but on the virtual page).
    #[test]
    fn repeats_zero_and_one() {
        let input = TypicalsInput {
            pieces: vec![
                piece(1, 10, None, Owner::Direct, 6.0),
                piece(1, 11, None, Owner::Direct, 2.0),
            ],
            repeating_pages: vec![
                RepeatingPage::uniform(10, 100, 0),
                RepeatingPage::uniform(11, 110, 1),
            ],
            ..Default::default()
        };
        let t = roll_up(&input).unwrap();
        assert!(near(total(&t, 1), 8.0));
        assert_eq!(t[0].contributions[0].virtual_page, None);
        assert_eq!(t[0].contributions[1].virtual_page, Some(110));
        assert_eq!(RepeatingPage::uniform(11, 110, 4).repeats(), 4);
    }

    // OST-10-049: groups combine with repeating pages; a marker on a typical page with 4
    // repeats counts once per virtual page, times its own marker count.
    #[test]
    fn markers_on_repeating_page_combine() {
        let input = TypicalsInput {
            pieces: vec![piece(1, 10, None, Owner::Group(7), 12.0)],
            groups: vec![group(7)],
            markers: vec![marker(70, 7, 20, Some(1), 3), marker(71, 7, 21, None, 1)],
            repeating_pages: vec![RepeatingPage::uniform(20, 500, 4)],
            ..Default::default()
        };
        let t = roll_up(&input).unwrap();
        assert!(near(total(&t, 1), 12.0 * (3.0 * 4.0 + 1.0)));
        let c = &t[0].contributions[0];
        assert!(near(c.multiplier, 3.0));
        assert_eq!(c.factors.len(), 2);
        assert_eq!(t[0].contributions.len(), 5);
    }

    // Unused slots stay unused; used slots of frame-only content read 0 (OST-05-014,
    // OST-10-025).
    #[test]
    fn unused_slots_stay_none() {
        let input = TypicalsInput {
            pieces: vec![Piece {
                condition: 1,
                page: 10,
                bid_area: None,
                owner: Owner::Group(7),
                quantities: [Some(3.0), None, Some(-1.0)],
            }],
            groups: vec![group(7)],
            ..Default::default()
        };
        let t = roll_up(&input).unwrap();
        assert_eq!(t[0].total, [Some(0.0), None, Some(0.0)]);
    }

    // OST-10-005, OST-10-012, OST-10-023, OST-10-058 and plain bad numbers: every bad setup
    // is an error, never a panic.
    #[test]
    fn bad_input_is_an_error() {
        let ok = TypicalsInput {
            pieces: vec![piece(1, 10, None, Owner::Group(7), 1.0)],
            groups: vec![group(7)],
            markers: vec![marker(70, 7, 20, None, 1)],
            ..Default::default()
        };
        assert!(roll_up(&ok).is_ok());
        let check = |f: &dyn Fn(&mut TypicalsInput), want: &dyn Fn(&TypicalsError) -> bool| {
            let mut i = ok.clone();
            f(&mut i);
            let e = roll_up(&i).unwrap_err();
            assert!(want(&e), "unexpected error {e:?}");
        };
        check(&|i| i.pieces[0].quantities[0] = Some(f64::NAN), &|e| {
            matches!(e, TypicalsError::NotFinite { .. })
        });
        check(&|i| i.pieces[0].owner = Owner::Group(8), &|e| {
            matches!(e, TypicalsError::Unknown { id: 8, .. })
        });
        check(&|i| i.markers[0].group = 9, &|e| {
            matches!(e, TypicalsError::Unknown { id: 9, .. })
        });
        check(&|i| i.groups.push(group(7)), &|e| {
            matches!(e, TypicalsError::Duplicate { id: 7, .. })
        });
        check(&|i| i.markers.push(marker(70, 7, 21, None, 1)), &|e| {
            matches!(e, TypicalsError::Duplicate { id: 70, .. })
        });
        check(&|i| i.groups[0].name = " ".into(), &|e| {
            matches!(e, TypicalsError::BadName { .. })
        });
        check(
            &|i| i.groups[0].name = "x".repeat(GROUP_NAME_MAX + 1),
            &|e| matches!(e, TypicalsError::BadName { .. }),
        );
        check(
            &|i| i.pieces.push(piece(1, 11, None, Owner::Group(7), 1.0)),
            &|e| matches!(e, TypicalsError::FrameSpansPages { group: 7 }),
        );
        check(&|i| i.typical_areas.push(typ_area(3)), &|e| {
            matches!(e, TypicalsError::MixedMethods)
        });
        check(
            &|i| {
                i.nest_groups = true;
                i.markers[0].inside_frame_of = Some(7);
            },
            &|e| matches!(e, TypicalsError::GroupCycle(7)),
        );
        check(
            &|i| {
                let v = VirtualPage {
                    id: 1,
                    areas: vec![
                        AreaMap {
                            from: None,
                            to: Some(1),
                        },
                        AreaMap {
                            from: None,
                            to: Some(2),
                        },
                    ],
                };
                i.repeating_pages.push(RepeatingPage {
                    page: 20,
                    virtual_pages: vec![v],
                });
            },
            &|e| {
                matches!(
                    e,
                    TypicalsError::DuplicateAreaMap {
                        virtual_page: 1,
                        ..
                    }
                )
            },
        );
        check(
            &|i| {
                i.repeating_pages.push(RepeatingPage::uniform(20, 1, 1));
                i.repeating_pages.push(RepeatingPage::uniform(21, 1, 1));
            },
            &|e| matches!(e, TypicalsError::Duplicate { id: 1, .. }),
        );

        let areas = TypicalsInput {
            pieces: vec![piece(1, 10, None, Owner::TypicalArea(3), 1.0)],
            typical_areas: vec![typ_area(3)],
            typical_area_counts: vec![cell(3, 100, 2.0)],
            ..Default::default()
        };
        assert!(roll_up(&areas).is_ok());
        let check = |f: &dyn Fn(&mut TypicalsInput), want: &dyn Fn(&TypicalsError) -> bool| {
            let mut i = areas.clone();
            f(&mut i);
            let e = roll_up(&i).unwrap_err();
            assert!(want(&e), "unexpected error {e:?}");
        };
        check(&|i| i.typical_area_counts[0].count = -1.0, &|e| {
            matches!(e, TypicalsError::NegativeCount { .. })
        });
        check(&|i| i.typical_area_counts[0].count = f64::INFINITY, &|e| {
            matches!(e, TypicalsError::NotFinite { .. })
        });
        check(&|i| i.typical_area_counts.push(cell(3, 100, 1.0)), &|e| {
            matches!(e, TypicalsError::DuplicateCount { .. })
        });
        check(&|i| i.typical_area_counts.push(cell(4, 100, 1.0)), &|e| {
            matches!(e, TypicalsError::Unknown { id: 4, .. })
        });
        check(&|i| i.pieces[0].owner = Owner::TypicalArea(5), &|e| {
            matches!(e, TypicalsError::Unknown { id: 5, .. })
        });
        check(
            &|i| i.typical_areas[0].name = "x".repeat(TYPICAL_AREA_NAME_MAX + 1),
            &|e| matches!(e, TypicalsError::BadName { .. }),
        );
        check(
            &|i| i.repeating_pages.push(RepeatingPage::uniform(10, 1, 2)),
            &|e| matches!(e, TypicalsError::MixedMethods),
        );
        // A page entry with Repeats 0 is not a repeating page, so it does not clash.
        let mut i = areas.clone();
        i.repeating_pages.push(RepeatingPage::uniform(10, 1, 0));
        assert!(roll_up(&i).is_ok());
    }
}
