//! Summary totals with typicals and zones: joins `ost_totals` (single-instance rows) to
//! `typicals::roll_up` (page repeats, typical area counts) and `zones` (split by zone).
//!
//! - Page repeats: a typical page with N repeats counts N times (OST-10-049, OST-10-051,
//!   OST-12-018). 0 or 1 counts it once.
//! - Typical areas: a typical area's own row is multiplied by each bid area's copy count
//!   (OST-10-010, OST-12-015). A typical area with no counts keeps its own row once, as
//!   `ost_totals::condition_totals` does.
//! - Typical groups (OST-10-019, OST-10-040, OST-10-043): a named set of takeoffs drawn
//!   once, placed elsewhere by markers. The drawn original counts once where it is, and each
//!   marker adds its count of copies on the marker's page (so a marker on a repeated page
//!   counts once per repeat). This differs from OST, where frame content counts only
//!   through markers (OST-10-025): here the original is real takeoff of the first instance
//!   (no ledger ID yet: our rule, chosen so drawing a unit and marking the others never
//!   loses the first unit). Attachments and backouts of a group takeoff go with it.
//! - Zones: each condition's cumulative total is split by zone and Unassigned
//!   (OST-07-016, OST-07-017, OST-07-020); a negative zone reports its part negative
//!   (OST-07-018). Area perimeter results (codes 14, 15, 33) are shared by the outline's
//!   split (`Zones::split_perimeter`), everything else by the base quantity. Group copies
//!   land in the zone holding their marker.

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::model::{Id, PageZone};
use crate::ost_totals::{bid_totals, OstJob, AREA, ATTACHED_COUNT, COUNT, COUNT_POINT, LINEAR};
use crate::typicals::{
    roll_up, GroupMarker, Owner, Piece, Qty, RepeatingPage, TypicalArea, TypicalAreaCount,
    TypicalGroup, TypicalsError, TypicalsInput,
};
use crate::zones::{CountZone, Zone, ZoneError, ZoneSplit, Zones};

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum RollupError {
    #[error(transparent)]
    Typicals(#[from] TypicalsError),
    #[error("zones on page {page}: {source}")]
    Zone { page: Id, source: ZoneError },
}

/// A zone in real inches, the unit of `OstJob` positions.
#[derive(Debug, Clone, PartialEq)]
pub struct RealZone {
    pub id: Id,
    pub name: String,
    pub page: Id,
    pub ring: Vec<(f64, f64)>,
    pub negative: bool,
}

impl RealZone {
    /// `zone` with its PDF point ring scaled by `real_per_point` (the page scale).
    pub fn from_page(zone: &PageZone, real_per_point: f64) -> RealZone {
        RealZone {
            id: zone.id,
            name: zone.name.clone(),
            page: zone.page_id,
            ring: zone
                .ring
                .iter()
                .map(|p| (p.x * real_per_point, p.y * real_per_point))
                .collect(),
            negative: zone.negative,
        }
    }
}

/// One Summary row grouped by zone. `zone` `None` is Unassigned.
#[derive(Debug, Clone, PartialEq)]
pub struct ZoneRow {
    pub zone: Option<Id>,
    pub name: String,
    pub condition: Id,
    pub quantities: Qty,
}

/// A typical group as the totals see it: the job uids of the takeoffs drawn once, and the
/// markers that place copies of them (module docs).
#[derive(Debug, Clone, PartialEq)]
pub struct GroupSpec {
    pub id: Id,
    pub name: String,
    /// Job takeoff uids of the original; their attachments and backouts come along.
    pub takeoffs: Vec<Id>,
    pub markers: Vec<MarkerSpec>,
}

/// One placement of a group: `count` copies (OST-10-043) on `page`, at `at` in real inches.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MarkerSpec {
    pub id: Id,
    pub page: Id,
    pub at: (f64, f64),
    pub count: u32,
}

/// The uids of a group's takeoffs plus every takeoff hanging from them by `parent`.
fn group_content(job: &OstJob, g: &GroupSpec) -> HashSet<Id> {
    let mut set: HashSet<Id> = g.takeoffs.iter().copied().collect();
    loop {
        let before = set.len();
        for t in &job.takeoffs {
            if t.parent.is_some_and(|p| set.contains(&p)) {
                set.insert(t.uid);
            }
        }
        if set.len() == before {
            return set;
        }
    }
}

fn repeats(page_repeats: &BTreeMap<Id, u32>, page: Id) -> u32 {
    page_repeats.get(&page).copied().unwrap_or(0).max(1)
}

/// Whole-job totals per condition with page repeats and typical area counts applied
/// through `typicals::roll_up` (module docs). With no repeats this equals
/// `ost_totals::condition_totals`.
pub fn condition_totals(
    job: &OstJob,
    page_repeats: &BTreeMap<Id, u32>,
) -> Result<BTreeMap<Id, Qty>, RollupError> {
    condition_totals_with(job, page_repeats, &[])
}

/// [`condition_totals`] plus typical groups: each group's original counts once and each
/// marker adds `count` copies (module docs). A group's takeoff must all be on one page.
pub fn condition_totals_with(
    job: &OstJob,
    page_repeats: &BTreeMap<Id, u32>,
    groups: &[GroupSpec],
) -> Result<BTreeMap<Id, Qty>, RollupError> {
    let copied: HashSet<Id> = job.typ_area_counts.iter().map(|t| t.typ_area).collect();
    let mut input = TypicalsInput::default();
    for r in bid_totals(job) {
        let k = r.key;
        // Multiplied rows are rebuilt by roll_up from the typical area's own row.
        if k.area.is_some() && k.typ_area.is_some_and(|t| copied.contains(&t)) {
            continue;
        }
        let owner = match k.typ_area {
            Some(t) if k.area.is_none() && copied.contains(&t) => Owner::TypicalArea(t),
            _ => Owner::Direct,
        };
        input.pieces.push(Piece {
            condition: k.condition,
            page: k.page,
            bid_area: k.area,
            owner,
            quantities: r.quantities,
        });
    }
    let mut ids: Vec<Id> = copied.into_iter().collect();
    ids.sort_unstable();
    input.typical_areas = ids
        .iter()
        .map(|&id| TypicalArea {
            id,
            name: format!("Typical area {id}"),
        })
        .collect();
    input.typical_area_counts = job
        .typ_area_counts
        .iter()
        .map(|t| TypicalAreaCount {
            typical_area: t.typ_area,
            bid_area: t.area,
            count: t.count,
        })
        .collect();
    // Virtual page ids only need to be unique inside this call.
    let mut next: Id = Id::MIN / 2;
    for (&page, &n) in page_repeats.iter().filter(|(_, &n)| n > 1) {
        input
            .repeating_pages
            .push(RepeatingPage::uniform(page, next, n));
        next += Id::from(n);
    }
    for g in groups {
        let content = group_content(job, g);
        let sub = OstJob {
            takeoffs: job
                .takeoffs
                .iter()
                .filter(|t| content.contains(&t.uid))
                .cloned()
                .collect(),
            typ_area_counts: Vec::new(),
            ..job.clone()
        };
        for r in bid_totals(&sub) {
            input.pieces.push(Piece {
                condition: r.key.condition,
                page: r.key.page,
                bid_area: r.key.area,
                owner: Owner::Group(g.id),
                quantities: r.quantities,
            });
        }
        input.groups.push(TypicalGroup {
            id: g.id,
            name: g.name.clone(),
        });
        input.markers.extend(g.markers.iter().map(|m| GroupMarker {
            id: m.id,
            group: g.id,
            page: m.page,
            bid_area: None,
            count: m.count,
            inside_frame_of: None,
        }));
    }
    Ok(roll_up(&input)?
        .into_iter()
        .map(|t| (t.condition, t.total))
        .collect())
}

/// Each condition's total from [`condition_totals`] split by zone, plus Unassigned.
///
/// Every takeoff is split geometrically by the zones of its page (length for linear, area
/// for area, whole for counts), weighted by its page's repeats and its sign; a condition's
/// total is shared out in proportion. Area perimeter results are shared by the split of the
/// outline instead (module docs). Rows come zone by zone in `zones` order, Unassigned last,
/// conditions ascending inside each; rows whose every part is 0 are left out.
// shortcut: results that do not scale with the base quantity (segment count, drops, tile
// counts) are shared by base quantity too; split each result on its own when a real job
// shows the difference.
pub fn zone_breakdown(
    job: &OstJob,
    page_repeats: &BTreeMap<Id, u32>,
    zones: &[RealZone],
) -> Result<Vec<ZoneRow>, RollupError> {
    zone_breakdown_with(job, page_repeats, zones, &[])
}

/// What a result slot is shared by in the zone split.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Share {
    /// Length, area or count of the takeoff.
    Base,
    /// Area outline plus backout outlines (codes 15 and 33).
    Perimeter,
    /// Area outline alone (code 14).
    OuterPerimeter,
}

fn share_of(kind: i64, code: u32) -> Share {
    match (kind, code) {
        (AREA, 15 | 33) => Share::Perimeter,
        (AREA, 14) => Share::OuterPerimeter,
        _ => Share::Base,
    }
}

/// One takeoff's part of its condition's weights: (condition, share, sign, split).
type Part = (Id, Share, f64, ZoneSplit);

/// [`zone_breakdown`] with typical groups (see [`condition_totals_with`]).
pub fn zone_breakdown_with(
    job: &OstJob,
    page_repeats: &BTreeMap<Id, u32>,
    zones: &[RealZone],
    groups: &[GroupSpec],
) -> Result<Vec<ZoneRow>, RollupError> {
    let totals = condition_totals_with(job, page_repeats, groups)?;
    let mut by_page: BTreeMap<Id, Vec<&RealZone>> = BTreeMap::new();
    for z in zones {
        by_page.entry(z.page).or_default().push(z);
    }
    let mut page_zones: HashMap<Id, (Zones, Vec<&RealZone>)> = HashMap::new();
    for (&page, zs) in &by_page {
        let set = Zones::new(
            zs.iter()
                .map(|z| Zone {
                    ring: z.ring.clone(),
                    negative: z.negative,
                })
                .collect(),
        )
        .map_err(|source| RollupError::Zone { page, source })?;
        page_zones.insert(page, (set, zs.clone()));
    }

    let empty = Zones::new(Vec::new()).map_err(|source| RollupError::Zone { page: 0, source })?;
    let kinds: HashMap<Id, i64> = job.conditions.iter().map(|c| (c.uid, c.kind)).collect();
    let owner: HashMap<Id, Id> = job.takeoffs.iter().map(|t| (t.uid, t.condition)).collect();
    let results: HashMap<Id, [u32; 3]> =
        job.conditions.iter().map(|c| (c.uid, c.results)).collect();
    // The parts one takeoff adds to the weights, split by the zones in `set`.
    let parts = |t: &crate::ost_totals::OstTakeoff, set: &Zones| -> Vec<Part> {
        let Some(&kind) = kinds.get(&t.condition) else {
            return Vec::new();
        };
        let pts = t.placed_points(kind);
        let sign = if t.negative { -1.0 } else { 1.0 };
        let child = t.parent.is_some() && !t.attachment;
        match kind {
            // A linear child that is not an attachment is out of the totals.
            LINEAR if child => Vec::new(),
            // A backout: it cuts its parent's area and adds to its perimeter.
            AREA if child => {
                let cond = t.parent.and_then(|p| owner.get(&p)).copied();
                let cond = cond.unwrap_or(t.condition);
                let mut out = Vec::new();
                if let Ok(s) = set.split_area(&pts, &[]) {
                    out.push((cond, Share::Base, -sign, s));
                }
                if let Ok(s) = set.split_perimeter(&pts, &[]) {
                    out.push((cond, Share::Perimeter, sign, s));
                }
                out
            }
            AREA => {
                let mut out = Vec::new();
                if let Ok(s) = set.split_area(&pts, &[]) {
                    out.push((t.condition, Share::Base, sign, s));
                }
                if let Ok(s) = set.split_perimeter(&pts, &[]) {
                    out.push((t.condition, Share::Perimeter, sign, s.clone()));
                    out.push((t.condition, Share::OuterPerimeter, sign, s));
                }
                out
            }
            _ => split(set, kind, &pts)
                .map(|s| vec![(t.condition, Share::Base, sign, s)])
                .unwrap_or_default(),
        }
    };
    // Per (condition, share): total weight and weight per zone (None is Unassigned).
    let mut weight: HashMap<(Id, Share), f64> = HashMap::new();
    let mut share: HashMap<(Id, Share, Option<Id>), f64> = HashMap::new();
    for t in job.takeoffs.iter().filter(|t| t.typ_group.is_none()) {
        let r = f64::from(repeats(page_repeats, t.page));
        let (set, zs) = page_zones
            .get(&t.page)
            .map_or((&empty, &[][..]), |(z, zs)| (z, zs.as_slice()));
        for (cond, sh, sign, s) in parts(t, set) {
            let w = r * sign;
            let base = s.unzoned + s.per_zone.iter().map(|v| v.abs()).sum::<f64>();
            *weight.entry((cond, sh)).or_default() += w * base;
            *share.entry((cond, sh, None)).or_default() += w * s.unzoned;
            for (i, v) in s.per_zone.iter().enumerate() {
                *share.entry((cond, sh, Some(zs[i].id))).or_default() += w * v;
            }
        }
    }
    // Group copies land whole in the zone that holds their marker (OST-07-017 for a point).
    for g in groups {
        let content = group_content(job, g);
        for t in job.takeoffs.iter().filter(|t| content.contains(&t.uid)) {
            for (cond, sh, sign, s) in parts(t, &empty) {
                let amount = sign * s.unzoned;
                for m in &g.markers {
                    let w = f64::from(m.count) * f64::from(repeats(page_repeats, m.page));
                    *weight.entry((cond, sh)).or_default() += w * amount;
                    let zone = page_zones.get(&m.page).and_then(|(set, zs)| {
                        match set.assign_count(m.at).ok()? {
                            CountZone::Zone(i) => Some(zs[i]),
                            CountZone::Unzoned => None,
                        }
                    });
                    let (key, k) = match zone {
                        Some(z) => (Some(z.id), if z.negative { -1.0 } else { 1.0 }),
                        None => (None, 1.0),
                    };
                    *share.entry((cond, sh, key)).or_default() += k * w * amount;
                }
            }
        }
    }

    let mut order: Vec<(Option<Id>, String)> =
        zones.iter().map(|z| (Some(z.id), z.name.clone())).collect();
    order.push((None, "Unassigned".into()));
    let mut rows = Vec::new();
    for (zone, name) in order {
        for (&condition, total) in &totals {
            let kind = kinds.get(&condition).copied().unwrap_or(-1);
            let codes = results.get(&condition).copied().unwrap_or_default();
            let frac = |sh: Share| {
                let w = weight.get(&(condition, sh)).copied().unwrap_or(0.0);
                if w.abs() > 0.0 {
                    share.get(&(condition, sh, zone)).copied().unwrap_or(0.0) / w
                } else if zone.is_none() {
                    1.0
                } else {
                    0.0
                }
            };
            let fracs: [f64; 3] = std::array::from_fn(|i| frac(share_of(kind, codes[i])));
            if fracs
                .iter()
                .zip(total)
                .all(|(f, q)| *f == 0.0 || q.is_none())
            {
                continue;
            }
            rows.push(ZoneRow {
                zone,
                name: name.clone(),
                condition,
                quantities: std::array::from_fn(|i| total[i].map(|q| q * fracs[i])),
            });
        }
    }
    Ok(rows)
}

fn split(z: &Zones, kind: i64, pts: &[(f64, f64)]) -> Option<ZoneSplit> {
    match kind {
        LINEAR => z.split_linear(pts).ok(),
        AREA => z.split_area(pts, &[]).ok(),
        COUNT | COUNT_POINT | ATTACHED_COUNT => z.split_counts(pts.get(..1)?).ok(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ost_totals::{condition_totals as plain_totals, OstCondition, OstTakeoff};

    fn job() -> OstJob {
        OstJob {
            conditions: vec![
                OstCondition {
                    uid: 1,
                    kind: LINEAR,
                    results: [1, 0, 0],
                    uoms: [2, -1, -1],
                    height: 96.0,
                    ..Default::default()
                },
                OstCondition {
                    uid: 2,
                    kind: COUNT_POINT,
                    results: [23, 0, 0],
                    uoms: [0, -1, -1],
                    ..Default::default()
                },
            ],
            takeoffs: vec![
                OstTakeoff {
                    uid: 10,
                    page: 1,
                    condition: 1,
                    position: vec![0.0, 0.0, 200.0, 0.0, 0.0],
                    ..Default::default()
                },
                OstTakeoff {
                    uid: 11,
                    page: 2,
                    condition: 1,
                    position: vec![0.0, 0.0, 50.0, 0.0, 0.0],
                    ..Default::default()
                },
                OstTakeoff {
                    uid: 20,
                    page: 1,
                    condition: 2,
                    position: vec![150.0, 10.0],
                    ..Default::default()
                },
            ],
            ..Default::default()
        }
    }

    fn q1(m: &BTreeMap<Id, Qty>, c: Id) -> f64 {
        m[&c][0].unwrap()
    }

    /// OST-10-049, OST-10-051: no repeats equals the plain totals.
    #[test]
    fn no_repeats_matches_plain_totals() {
        let j = job();
        let t = condition_totals(&j, &BTreeMap::new()).unwrap();
        assert_eq!(t, plain_totals(&j, &bid_totals(&j)));
    }

    /// OST-10-049, OST-12-018: a page repeated 3 times counts 3 times.
    #[test]
    fn page_repeat_of_three_triples() {
        let mut j = job();
        j.takeoffs.retain(|t| t.page == 1);
        let once = condition_totals(&j, &BTreeMap::new()).unwrap();
        let rep = BTreeMap::from([(1, 3)]);
        let three = condition_totals(&j, &rep).unwrap();
        for c in [1, 2] {
            assert!((q1(&three, c) - 3.0 * q1(&once, c)).abs() < 1e-9);
        }
        // Only the repeated page is multiplied.
        let all = condition_totals(&job(), &rep).unwrap();
        assert!((q1(&all, 1) - (3.0 * 200.0 + 50.0)).abs() < 1e-9);
    }

    fn square(id: Id, page: Id, x0: f64, x1: f64) -> RealZone {
        RealZone {
            id,
            name: format!("Z{id}"),
            page,
            ring: vec![(x0, -100.0), (x1, -100.0), (x1, 100.0), (x0, 100.0)],
            negative: false,
        }
    }

    /// OST-07-016, OST-07-017, OST-07-020: zone rows and Unassigned sum back to the total.
    #[test]
    fn zone_breakdown_sums_back() {
        let j = job();
        let rep = BTreeMap::from([(1, 2)]);
        let zones = vec![square(7, 1, 0.0, 100.0), square(8, 1, 100.0, 180.0)];
        let rows = zone_breakdown(&j, &rep, &zones).unwrap();
        let total = condition_totals(&j, &rep).unwrap();
        for c in [1, 2] {
            let sum: f64 = rows
                .iter()
                .filter(|r| r.condition == c)
                .map(|r| r.quantities[0].unwrap())
                .sum();
            assert!((sum - q1(&total, c)).abs() < 1e-9, "condition {c}");
        }
        let get = |z: Option<Id>, c: Id| {
            rows.iter()
                .find(|r| r.zone == z && r.condition == c)
                .map(|r| r.quantities[0].unwrap())
        };
        // Page 1 run of 200 twice: 100 in Z7, 80 in Z8, 20 outside; page 2 adds 50 outside.
        assert!((get(Some(7), 1).unwrap() - 200.0).abs() < 1e-9);
        assert!((get(Some(8), 1).unwrap() - 160.0).abs() < 1e-9);
        assert!((get(None, 1).unwrap() - 90.0).abs() < 1e-9);
        // The count at x 150 is in Z8, counted twice.
        assert!((get(Some(8), 2).unwrap() - 2.0).abs() < 1e-9);
        assert_eq!(get(None, 2), None);
        assert_eq!(rows.last().unwrap().name, "Unassigned");
    }

    fn area_job() -> OstJob {
        OstJob {
            conditions: vec![OstCondition {
                uid: 3,
                kind: AREA,
                results: [11, 15, 14],
                uoms: [5, 2, 2],
                ..Default::default()
            }],
            takeoffs: vec![
                // A 200 x 100 room with a 20 x 20 backout at x 10..30.
                OstTakeoff {
                    uid: 30,
                    page: 1,
                    condition: 3,
                    position: vec![0.0, 0.0, 200.0, 0.0, 200.0, 100.0, 0.0, 100.0],
                    ..Default::default()
                },
                OstTakeoff {
                    uid: 31,
                    page: 1,
                    condition: 3,
                    parent: Some(30),
                    position: vec![10.0, 10.0, 30.0, 10.0, 30.0, 30.0, 10.0, 30.0],
                    ..Default::default()
                },
            ],
            ..Default::default()
        }
    }

    /// OST-07-016 on the outline: an area's perimeter is split by zone along its outline,
    /// area by area of intersection. Z7 holds x 0..100 (with the backout), Z8 x 100..200.
    #[test]
    fn zone_breakdown_splits_area_perimeter() {
        let j = area_job();
        let zones = vec![square(7, 1, 0.0, 100.0), square(8, 1, 100.0, 200.0)];
        let rows = zone_breakdown(&j, &BTreeMap::new(), &zones).unwrap();
        let get = |z: Option<Id>, i: usize| {
            rows.iter()
                .find(|r| r.zone == z && r.condition == 3)
                .and_then(|r| r.quantities[i])
                .unwrap_or(0.0)
        };
        let near = |a: f64, b: f64| (a - b).abs() < 1e-6;
        // Area: 10000 - 400 in Z7, 10000 in Z8.
        assert!(near(get(Some(7), 0), 9600.0) && near(get(Some(8), 0), 10000.0));
        // Perimeter with backouts (15): 300 + 80 in Z7, 300 in Z8.
        assert!(near(get(Some(7), 1), 380.0) && near(get(Some(8), 1), 300.0));
        // Outline only (14): 300 and 300.
        assert!(near(get(Some(7), 2), 300.0) && near(get(Some(8), 2), 300.0));
        assert!(near(get(None, 1), 0.0));
    }

    fn group(takeoffs: Vec<Id>, markers: Vec<MarkerSpec>) -> GroupSpec {
        GroupSpec {
            id: 1,
            name: "Unit A".into(),
            takeoffs,
            markers,
        }
    }

    fn mk(id: Id, page: Id, at: (f64, f64), count: u32) -> MarkerSpec {
        MarkerSpec {
            id,
            page,
            at,
            count,
        }
    }

    /// OST-10-040, OST-10-043: the original counts once and each marker adds its count of
    /// copies; a marker of 0 adds nothing; a marker on a page repeated twice counts twice
    /// (OST-10-049); no markers leaves the original alone. Loose takeoff is untouched.
    #[test]
    fn typical_group_counts_original_plus_markers() {
        let j = job();
        let plain = condition_totals(&j, &BTreeMap::new()).unwrap();
        // Group: the 200 in run and the count on page 1. Loose: the 50 in run on page 2.
        let g = group(vec![10, 20], vec![]);
        let t = condition_totals_with(&j, &BTreeMap::new(), &[g]).unwrap();
        assert_eq!(t, plain);
        let g = group(
            vec![10, 20],
            vec![
                mk(1, 2, (0.0, 0.0), 3),
                mk(2, 3, (0.0, 0.0), 1),
                mk(3, 2, (0.0, 0.0), 0),
            ],
        );
        let t = condition_totals_with(&j, &BTreeMap::new(), std::slice::from_ref(&g)).unwrap();
        assert!((q1(&t, 1) - (200.0 * 5.0 + 50.0)).abs() < 1e-9);
        assert!((q1(&t, 2) - 5.0).abs() < 1e-9);
        let rep = BTreeMap::from([(3, 2)]);
        let t = condition_totals_with(&j, &rep, &[g]).unwrap();
        assert!((q1(&t, 1) - (200.0 * 6.0 + 50.0)).abs() < 1e-9);
        assert!((q1(&t, 2) - 6.0).abs() < 1e-9);
    }

    /// OST-10-040 with OST-05-040: an area's backout goes with it into the group copies.
    #[test]
    fn typical_group_takes_backouts_along() {
        let j = area_job();
        let g = group(vec![30], vec![mk(1, 1, (500.0, 500.0), 2)]);
        let t = condition_totals_with(&j, &BTreeMap::new(), &[g]).unwrap();
        assert!((q1(&t, 3) - 3.0 * 19600.0).abs() < 1e-6);
    }

    /// Group copies land in the zone holding their marker (OST-07-017 for a point).
    #[test]
    fn zone_breakdown_puts_group_copies_at_the_marker() {
        let j = job();
        let zones = vec![square(7, 1, 0.0, 100.0), square(8, 2, 0.0, 100.0)];
        let g = group(vec![20], vec![mk(1, 2, (50.0, 0.0), 2)]);
        let rows = zone_breakdown_with(&j, &BTreeMap::new(), &zones, &[g]).unwrap();
        let get = |z: Option<Id>| {
            rows.iter()
                .find(|r| r.zone == z && r.condition == 2)
                .map(|r| r.quantities[0].unwrap())
        };
        // The original count at x 150 on page 1 is outside Z7; its copies are in Z8.
        assert!((get(Some(8)).unwrap() - 2.0).abs() < 1e-9);
        assert!((get(None).unwrap() - 1.0).abs() < 1e-9);
        assert_eq!(get(Some(7)), None);
    }

    /// OST-07-016: overlapping zones are an error, not a panic; so is a typical group whose
    /// takeoff sits on two pages (OST-10-023).
    #[test]
    fn bad_input_is_an_error() {
        let g = group(vec![10, 11], vec![mk(1, 1, (0.0, 0.0), 1)]);
        assert!(matches!(
            condition_totals_with(&job(), &BTreeMap::new(), &[g]),
            Err(RollupError::Typicals(TypicalsError::FrameSpansPages {
                group: 1
            }))
        ));
        let zones = vec![square(7, 1, 0.0, 100.0), square(8, 1, 50.0, 150.0)];
        assert!(matches!(
            zone_breakdown(&job(), &BTreeMap::new(), &zones),
            Err(RollupError::Zone { page: 1, .. })
        ));
    }
}
