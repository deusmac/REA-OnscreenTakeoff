//! Summary totals with typicals and zones: joins `ost_totals` (single-instance rows) to
//! `typicals::roll_up` (page repeats, typical area counts) and `zones` (split by zone).
//!
//! - Page repeats: a typical page with N repeats counts N times (OST-10-049, OST-10-051,
//!   OST-12-018). 0 or 1 counts it once.
//! - Typical areas: a typical area's own row is multiplied by each bid area's copy count
//!   (OST-10-010, OST-12-015). A typical area with no counts keeps its own row once, as
//!   `ost_totals::condition_totals` does.
//! - Zones: each condition's cumulative total is split by zone and Unassigned
//!   (OST-07-016, OST-07-017, OST-07-020); a negative zone reports its part negative
//!   (OST-07-018).

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::model::{Id, PageZone};
use crate::ost_totals::{bid_totals, OstJob, AREA, ATTACHED_COUNT, COUNT, COUNT_POINT, LINEAR};
use crate::typicals::{
    roll_up, Owner, Piece, Qty, RepeatingPage, TypicalArea, TypicalAreaCount, TypicalsError,
    TypicalsInput,
};
use crate::zones::{Zone, ZoneError, Zones};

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
    Ok(roll_up(&input)?
        .into_iter()
        .map(|t| (t.condition, t.total))
        .collect())
}

/// Each condition's total from [`condition_totals`] split by zone, plus Unassigned.
///
/// Every takeoff is split geometrically by the zones of its page (length for linear, area
/// for area, whole for counts), weighted by its page's repeats and its sign; a condition's
/// total is shared out in proportion. Rows come zone by zone in `zones` order, Unassigned
/// last, conditions ascending inside each; parts of 0 are left out.
// shortcut: results that do not scale with the base quantity (segment count, drops, tile
// counts) are shared by base quantity too; split each result on its own when a real job
// shows the difference.
pub fn zone_breakdown(
    job: &OstJob,
    page_repeats: &BTreeMap<Id, u32>,
    zones: &[RealZone],
) -> Result<Vec<ZoneRow>, RollupError> {
    let totals = condition_totals(job, page_repeats)?;
    let mut by_page: BTreeMap<Id, Vec<&RealZone>> = BTreeMap::new();
    for z in zones {
        by_page.entry(z.page).or_default().push(z);
    }
    let mut page_zones: HashMap<Id, (Zones, Vec<Id>)> = HashMap::new();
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
        page_zones.insert(page, (set, zs.iter().map(|z| z.id).collect()));
    }

    let empty = Zones::new(Vec::new()).map_err(|source| RollupError::Zone { page: 0, source })?;
    let kinds: HashMap<Id, i64> = job.conditions.iter().map(|c| (c.uid, c.kind)).collect();
    // Per condition: total weight and weight per zone (None is Unassigned).
    let mut weight: HashMap<Id, f64> = HashMap::new();
    let mut share: HashMap<(Id, Option<Id>), f64> = HashMap::new();
    for t in job.takeoffs.iter().filter(|t| t.typ_group.is_none()) {
        let Some(&kind) = kinds.get(&t.condition) else {
            continue;
        };
        let pts = t.placed_points(kind);
        let w = f64::from(repeats(page_repeats, t.page)) * if t.negative { -1.0 } else { 1.0 };
        let (set, ids) = page_zones
            .get(&t.page)
            .map_or((&empty, &[][..]), |(z, ids)| (z, ids.as_slice()));
        let Some(s) = split(set, kind, &pts) else {
            continue;
        };
        let base = s.unzoned + s.per_zone.iter().map(|v| v.abs()).sum::<f64>();
        *weight.entry(t.condition).or_default() += w * base;
        *share.entry((t.condition, None)).or_default() += w * s.unzoned;
        for (i, v) in s.per_zone.iter().enumerate() {
            *share.entry((t.condition, Some(ids[i]))).or_default() += w * v;
        }
    }

    let mut order: Vec<(Option<Id>, String)> =
        zones.iter().map(|z| (Some(z.id), z.name.clone())).collect();
    order.push((None, "Unassigned".into()));
    let mut rows = Vec::new();
    for (zone, name) in order {
        for (&condition, total) in &totals {
            let w = weight.get(&condition).copied().unwrap_or(0.0);
            let frac = if w.abs() > 0.0 {
                share.get(&(condition, zone)).copied().unwrap_or(0.0) / w
            } else if zone.is_none() {
                1.0
            } else {
                0.0
            };
            if frac == 0.0 {
                continue;
            }
            rows.push(ZoneRow {
                zone,
                name: name.clone(),
                condition,
                quantities: total.map(|q| q.map(|q| q * frac)),
            });
        }
    }
    Ok(rows)
}

fn split(z: &Zones, kind: i64, pts: &[(f64, f64)]) -> Option<crate::zones::ZoneSplit> {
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

    /// OST-07-016: overlapping zones are an error, not a panic.
    #[test]
    fn bad_input_is_an_error() {
        let zones = vec![square(7, 1, 0.0, 100.0), square(8, 1, 50.0, 150.0)];
        assert!(matches!(
            zone_breakdown(&job(), &BTreeMap::new(), &zones),
            Err(RollupError::Zone { page: 1, .. })
        ));
    }
}
