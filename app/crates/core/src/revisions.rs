//! Sheet revisions and overlays: two-point alignment, quantity deltas between revisions,
//! and carrying takeoff onto a replaced sheet.
//!
//! The spec describes one overlay per page with a two-point resize and an align step
//! (move and rotate), OST-11-049 to OST-11-063, and lists the resize math as open item U-14
//! (OST-11-059). This module models the uniform case: a similarity transform (one scale,
//! one rotation, one translation) fixed by two reference point pairs.
//!
//! All coordinates are page points (PDF points), as in [`crate::model::Point`].

use std::collections::BTreeMap;

use crate::model::{Geometry, Point, Takeoff};

/// Errors for bad revision input.
#[derive(Debug, Clone, Copy, PartialEq, thiserror::Error)]
pub enum RevisionError {
    #[error("a coordinate or quantity is not a finite number")]
    NotFinite,
    #[error("the two reference points on the old sheet coincide")]
    CoincidentOld,
    #[error("the two reference points on the new sheet coincide")]
    CoincidentNew,
    #[error("condition key appears twice in one quantity list (index {0})")]
    DuplicateKey(usize),
    #[error("tolerance must be a finite number of zero or more")]
    BadTolerance,
    #[error("page size must be finite and greater than zero")]
    BadPageSize,
    #[error("takeoff {0} has no points")]
    EmptyGeometry(usize),
}

/// Points closer than this (in page points) count as the same point.
const COINCIDENT_EPS: f64 = 1e-9;

fn finite(p: Point) -> bool {
    p.x.is_finite() && p.y.is_finite()
}

/// Similarity transform: uniform scale, rotation about the origin, then translation.
///
/// `x' = s*cos(r)*x - s*sin(r)*y + tx`, `y' = s*sin(r)*x + s*cos(r)*y + ty`.
/// OST-11-059 (two-point resize with rotation, uniform case).
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Similarity {
    pub scale: f64,
    /// Radians, counterclockwise in page coordinates.
    pub rotation: f64,
    pub tx: f64,
    pub ty: f64,
}

impl Similarity {
    /// The transform that leaves every point where it is.
    pub const IDENTITY: Similarity = Similarity {
        scale: 1.0,
        rotation: 0.0,
        tx: 0.0,
        ty: 0.0,
    };

    /// Map one point from the old sheet onto the new sheet. OST-11-059.
    pub fn apply(&self, p: Point) -> Point {
        let (sin, cos) = self.rotation.sin_cos();
        let a = self.scale * cos;
        let b = self.scale * sin;
        Point {
            x: a * p.x - b * p.y + self.tx,
            y: b * p.x + a * p.y + self.ty,
        }
    }

    /// The transform that undoes this one, `None` for a zero or non-finite scale.
    /// OST-11-059 (used to turn a click on the aligned overlay back into overlay points).
    pub fn inverse(&self) -> Option<Similarity> {
        if !(self.scale.is_finite() && self.scale.abs() > COINCIDENT_EPS) {
            return None;
        }
        let back = Similarity {
            scale: 1.0 / self.scale,
            rotation: -self.rotation,
            tx: 0.0,
            ty: 0.0,
        };
        let t = back.apply(Point {
            x: self.tx,
            y: self.ty,
        });
        Some(Similarity {
            tx: -t.x,
            ty: -t.y,
            ..back
        })
    }

    /// Map every point of a geometry. OST-11-059.
    pub fn apply_geometry(&self, g: &Geometry) -> Geometry {
        let map = |pts: &[Point]| pts.iter().map(|p| self.apply(*p)).collect::<Vec<_>>();
        match g {
            Geometry::Polyline(pts) => Geometry::Polyline(map(pts)),
            Geometry::Polygon { outer, backouts } => Geometry::Polygon {
                outer: map(outer),
                backouts: backouts.iter().map(|b| map(b)).collect(),
            },
            Geometry::Point(p) => Geometry::Point(self.apply(*p)),
        }
    }
}

/// Two-point alignment: the similarity transform that sends `old[0]` to `new[0]` and
/// `old[1]` to `new[1]`.
///
/// Treats points as complex numbers: `z' = c*z + t` with `c = (n1 - n0) / (o1 - o0)` and
/// `t = n0 - c*o0`. The scale is `|c|` and the rotation is `arg(c)`.
/// OST-11-059 (two-point resize), OST-11-049 to OST-11-063 (overlay align).
// shortcut: uniform scale only; the spec also mentions a non-uniform resize (U-14), add an
// affine variant when that behavior is pinned down.
pub fn align_two_point(old: [Point; 2], new: [Point; 2]) -> Result<Similarity, RevisionError> {
    if !old.iter().chain(new.iter()).all(|p| finite(*p)) {
        return Err(RevisionError::NotFinite);
    }
    let (odx, ody) = (old[1].x - old[0].x, old[1].y - old[0].y);
    let (ndx, ndy) = (new[1].x - new[0].x, new[1].y - new[0].y);
    let old_len = odx.hypot(ody);
    let new_len = ndx.hypot(ndy);
    if old_len <= COINCIDENT_EPS {
        return Err(RevisionError::CoincidentOld);
    }
    if new_len <= COINCIDENT_EPS {
        return Err(RevisionError::CoincidentNew);
    }
    let scale = new_len / old_len;
    let rotation = ndy.atan2(ndx) - ody.atan2(odx);
    let partial = Similarity {
        scale,
        rotation,
        tx: 0.0,
        ty: 0.0,
    };
    let moved = partial.apply(old[0]);
    let t = Similarity {
        tx: new[0].x - moved.x,
        ty: new[0].y - moved.y,
        ..partial
    };
    if !(t.scale.is_finite() && t.rotation.is_finite() && t.tx.is_finite() && t.ty.is_finite()) {
        return Err(RevisionError::NotFinite);
    }
    Ok(t)
}

/// How one condition's quantity moved between two revisions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeltaKind {
    /// Present only after the revision.
    Added,
    /// Present only before the revision.
    Removed,
    /// Present in both with a difference larger than the tolerance.
    Changed,
}

/// One row of a revision quantity delta.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QuantityDelta<K> {
    pub key: K,
    pub kind: DeltaKind,
    /// Zero for an added condition.
    pub before: f64,
    /// Zero for a removed condition.
    pub after: f64,
    /// `after - before`.
    pub delta: f64,
}

fn to_map<K: Ord + Copy>(rows: &[(K, f64)]) -> Result<BTreeMap<K, f64>, RevisionError> {
    let mut map = BTreeMap::new();
    for (i, (k, q)) in rows.iter().enumerate() {
        if !q.is_finite() {
            return Err(RevisionError::NotFinite);
        }
        if map.insert(*k, *q).is_some() {
            return Err(RevisionError::DuplicateKey(i));
        }
    }
    Ok(map)
}

/// Revision quantity delta: compare per-condition quantities before and after a sheet
/// revision and return the added, removed and changed rows, sorted by key.
///
/// The key is generic so callers can pass a condition id for a whole-sheet comparison or a
/// `(page_id, condition_id)` pair for a per-page one. Unchanged rows (difference at or
/// under `tolerance`) are left out. No ledger ID yet (the spec covers overlay comparison,
/// OST-11-049 to OST-11-063, but not a quantity report).
pub fn quantity_delta<K: Ord + Copy>(
    before: &[(K, f64)],
    after: &[(K, f64)],
    tolerance: f64,
) -> Result<Vec<QuantityDelta<K>>, RevisionError> {
    if !tolerance.is_finite() || tolerance < 0.0 {
        return Err(RevisionError::BadTolerance);
    }
    let b = to_map(before)?;
    let a = to_map(after)?;
    let mut keys: Vec<K> = b.keys().chain(a.keys()).copied().collect();
    keys.sort();
    keys.dedup();
    let mut out = Vec::new();
    for key in keys {
        let row = match (b.get(&key), a.get(&key)) {
            (Some(&bq), Some(&aq)) => {
                if (aq - bq).abs() <= tolerance {
                    continue;
                }
                (DeltaKind::Changed, bq, aq)
            }
            (None, Some(&aq)) => (DeltaKind::Added, 0.0, aq),
            (Some(&bq), None) => (DeltaKind::Removed, bq, 0.0),
            (None, None) => continue,
        };
        out.push(QuantityDelta {
            key,
            kind: row.0,
            before: row.1,
            after: row.2,
            delta: row.2 - row.1,
        });
    }
    Ok(out)
}

/// Where a carried takeoff sits relative to the new page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fit {
    /// Every point is on the page.
    Inside,
    /// Some points are off the page.
    Partly,
    /// Every point is off the page.
    Outside,
}

/// A takeoff moved onto the replacement sheet, with its fit flag.
#[derive(Debug, Clone, PartialEq)]
pub struct CarriedTakeoff {
    pub takeoff: Takeoff,
    pub fit: Fit,
}

fn geometry_points(g: &Geometry) -> Vec<Point> {
    match g {
        Geometry::Polyline(pts) => pts.clone(),
        Geometry::Polygon { outer, backouts } => outer
            .iter()
            .chain(backouts.iter().flatten())
            .copied()
            .collect(),
        Geometry::Point(p) => vec![*p],
    }
}

/// Carry takeoff to a replaced sheet: transform each takeoff with the alignment transform
/// and flag any that land partly or fully outside the new page (`0..=width`, `0..=height`).
///
/// Ids, condition, bid area and the negative flag are kept; only the geometry moves.
/// OST-11-049 to OST-11-063 (overlay align), no ledger ID yet for the carry itself.
// shortcut: the fit test checks vertices only, so a segment that crosses off the page and
// back between two on-page vertices reads as Inside; clip segments when trimming is added.
pub fn carry_takeoffs(
    takeoffs: &[Takeoff],
    transform: &Similarity,
    page_width: f64,
    page_height: f64,
) -> Result<Vec<CarriedTakeoff>, RevisionError> {
    if !(page_width.is_finite() && page_height.is_finite())
        || page_width <= 0.0
        || page_height <= 0.0
    {
        return Err(RevisionError::BadPageSize);
    }
    let mut out = Vec::with_capacity(takeoffs.len());
    for (i, t) in takeoffs.iter().enumerate() {
        let pts = geometry_points(&t.geometry);
        if pts.is_empty() {
            return Err(RevisionError::EmptyGeometry(i));
        }
        if !pts.iter().all(|p| finite(*p)) {
            return Err(RevisionError::NotFinite);
        }
        let geometry = transform.apply_geometry(&t.geometry);
        let moved = geometry_points(&geometry);
        let on_page =
            |p: &Point| (0.0..=page_width).contains(&p.x) && (0.0..=page_height).contains(&p.y);
        let inside = moved.iter().filter(|p| on_page(p)).count();
        let fit = if inside == moved.len() {
            Fit::Inside
        } else if inside == 0 {
            Fit::Outside
        } else {
            Fit::Partly
        };
        out.push(CarriedTakeoff {
            takeoff: Takeoff {
                geometry,
                ..t.clone()
            },
            fit,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::FRAC_PI_2;

    fn p(x: f64, y: f64) -> Point {
        Point { x, y }
    }

    fn close(a: Point, b: Point) -> bool {
        (a.x - b.x).abs() < 1e-9 && (a.y - b.y).abs() < 1e-9
    }

    fn takeoff(id: i64, geometry: Geometry) -> Takeoff {
        Takeoff {
            id,
            page_id: 1,
            condition_id: 10 + id,
            bid_area_id: None,
            negative: false,
            geometry,
        }
    }

    // OST-11-059
    #[test]
    fn inverse_round_trips() {
        let t = align_two_point(
            [p(100.0, 50.0), p(300.0, 50.0)],
            [p(20.0, 30.0), p(20.0, 430.0)],
        )
        .unwrap();
        let inv = t.inverse().unwrap();
        for q in [p(0.0, 0.0), p(12.5, -7.0), p(300.0, 50.0)] {
            assert!(close(inv.apply(t.apply(q)), q));
        }
        let zero = Similarity {
            scale: 0.0,
            ..Similarity::IDENTITY
        };
        assert!(zero.inverse().is_none());
    }

    // OST-11-059
    #[test]
    fn align_pure_translation() {
        let t = align_two_point([p(0.0, 0.0), p(10.0, 0.0)], [p(5.0, 7.0), p(15.0, 7.0)]).unwrap();
        assert!((t.scale - 1.0).abs() < 1e-12);
        assert!(t.rotation.abs() < 1e-12);
        assert!(close(t.apply(p(3.0, 4.0)), p(8.0, 11.0)));
    }

    // OST-11-059
    #[test]
    fn align_scale_rotation_translation_maps_both_pairs() {
        let old = [p(100.0, 50.0), p(300.0, 50.0)];
        let new = [p(20.0, 30.0), p(20.0, 430.0)];
        let t = align_two_point(old, new).unwrap();
        assert!((t.scale - 2.0).abs() < 1e-12);
        assert!((t.rotation - FRAC_PI_2).abs() < 1e-12);
        assert!(close(t.apply(old[0]), new[0]));
        assert!(close(t.apply(old[1]), new[1]));
        // A third point keeps its relation: 10 up from old[0] lands 20 left of new[0].
        assert!(close(t.apply(p(100.0, 60.0)), p(0.0, 30.0)));
    }

    // OST-11-059
    #[test]
    fn identity_alignment_is_identity() {
        let pts = [p(1.0, 2.0), p(8.0, -3.0)];
        let t = align_two_point(pts, pts).unwrap();
        assert!(close(t.apply(p(42.0, 17.0)), p(42.0, 17.0)));
        assert!(close(Similarity::IDENTITY.apply(p(4.0, 5.0)), p(4.0, 5.0)));
    }

    #[test]
    fn bad_input_is_an_error() {
        let a = p(1.0, 1.0);
        assert_eq!(
            align_two_point([a, a], [p(0.0, 0.0), p(1.0, 0.0)]),
            Err(RevisionError::CoincidentOld)
        );
        assert_eq!(
            align_two_point([p(0.0, 0.0), p(1.0, 0.0)], [a, a]),
            Err(RevisionError::CoincidentNew)
        );
        assert_eq!(
            align_two_point([p(f64::NAN, 0.0), a], [p(0.0, 0.0), a]),
            Err(RevisionError::NotFinite)
        );
        assert_eq!(
            quantity_delta(&[(1, 1.0), (1, 2.0)], &[], 0.0),
            Err(RevisionError::DuplicateKey(1))
        );
        assert_eq!(
            quantity_delta(&[(1, f64::INFINITY)], &[], 0.0),
            Err(RevisionError::NotFinite)
        );
        assert_eq!(
            quantity_delta::<i64>(&[], &[], -1.0),
            Err(RevisionError::BadTolerance)
        );
        let t = Similarity::IDENTITY;
        assert_eq!(
            carry_takeoffs(&[], &t, 0.0, 10.0),
            Err(RevisionError::BadPageSize)
        );
        assert_eq!(
            carry_takeoffs(&[takeoff(1, Geometry::Polyline(vec![]))], &t, 10.0, 10.0),
            Err(RevisionError::EmptyGeometry(0))
        );
        assert_eq!(
            carry_takeoffs(
                &[takeoff(1, Geometry::Point(p(f64::NAN, 1.0)))],
                &t,
                10.0,
                10.0
            ),
            Err(RevisionError::NotFinite)
        );
    }

    #[test]
    fn delta_reports_added_removed_changed_in_key_order() {
        let before = [(30, 5.0), (10, 100.0), (20, 7.0), (40, 2.0)];
        let after = [(50, 9.0), (10, 120.0), (40, 2.0), (20, 7.0)];
        let d = quantity_delta(&before, &after, 0.0).unwrap();
        let keys: Vec<i64> = d.iter().map(|r| r.key).collect();
        assert_eq!(keys, vec![10, 30, 50]);
        assert_eq!(d[0].kind, DeltaKind::Changed);
        assert!((d[0].delta - 20.0).abs() < 1e-12);
        assert_eq!(d[1].kind, DeltaKind::Removed);
        assert_eq!((d[1].before, d[1].after, d[1].delta), (5.0, 0.0, -5.0));
        assert_eq!(d[2].kind, DeltaKind::Added);
        assert_eq!((d[2].before, d[2].after, d[2].delta), (0.0, 9.0, 9.0));
    }

    #[test]
    fn delta_tolerance_hides_small_changes() {
        let d = quantity_delta(&[(1, 10.0), (2, 10.0)], &[(1, 10.0004), (2, 11.0)], 0.001).unwrap();
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].key, 2);
    }

    #[test]
    fn delta_per_page_keys() {
        let before = [((2, 7), 4.0), ((1, 7), 3.0)];
        let after = [((1, 7), 3.0), ((2, 7), 6.0), ((1, 8), 1.0)];
        let d = quantity_delta(&before, &after, 0.0).unwrap();
        let keys: Vec<(i64, i64)> = d.iter().map(|r| r.key).collect();
        assert_eq!(keys, vec![(1, 8), (2, 7)]);
        assert_eq!(d[0].kind, DeltaKind::Added);
        assert_eq!(d[1].kind, DeltaKind::Changed);
    }

    #[test]
    fn carry_moves_all_geometry_kinds_and_keeps_ids() {
        let t = align_two_point([p(0.0, 0.0), p(10.0, 0.0)], [p(1.0, 1.0), p(11.0, 1.0)]).unwrap();
        let input = vec![
            takeoff(1, Geometry::Polyline(vec![p(0.0, 0.0), p(5.0, 0.0)])),
            takeoff(
                2,
                Geometry::Polygon {
                    outer: vec![p(0.0, 0.0), p(4.0, 0.0), p(4.0, 4.0)],
                    backouts: vec![vec![p(1.0, 1.0), p(2.0, 1.0), p(2.0, 2.0)]],
                },
            ),
            takeoff(3, Geometry::Point(p(3.0, 3.0))),
        ];
        let out = carry_takeoffs(&input, &t, 100.0, 100.0).unwrap();
        assert_eq!(out.len(), 3);
        assert!(out.iter().all(|c| c.fit == Fit::Inside));
        assert_eq!(out[1].takeoff.id, 2);
        assert_eq!(out[1].takeoff.condition_id, 12);
        match &out[1].takeoff.geometry {
            Geometry::Polygon { outer, backouts } => {
                assert!(close(outer[2], p(5.0, 5.0)));
                assert!(close(backouts[0][0], p(2.0, 2.0)));
            }
            other => panic!("expected polygon, got {other:?}"),
        }
        assert_eq!(out[2].takeoff.geometry, Geometry::Point(p(4.0, 4.0)));
    }

    #[test]
    fn carry_flags_takeoff_off_the_new_page() {
        // New sheet is half the size: everything scales by 0.5.
        let t = align_two_point([p(0.0, 0.0), p(100.0, 0.0)], [p(0.0, 0.0), p(50.0, 0.0)]).unwrap();
        let input = vec![
            takeoff(1, Geometry::Point(p(100.0, 100.0))),
            takeoff(
                2,
                Geometry::Polyline(vec![p(100.0, 100.0), p(300.0, 100.0)]),
            ),
            takeoff(3, Geometry::Point(p(-10.0, 50.0))),
        ];
        let out = carry_takeoffs(&input, &t, 100.0, 100.0).unwrap();
        assert_eq!(out[0].fit, Fit::Inside);
        assert_eq!(out[1].fit, Fit::Partly);
        assert_eq!(out[2].fit, Fit::Outside);
    }
}
