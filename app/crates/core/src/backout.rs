//! Backouts: holes drawn inside one selected area takeoff (OST-06-098 to OST-06-100).
//!
//! A backout is a ring that lies wholly inside the outer polygon of its parent area. The
//! area math already subtracts backouts (Area = A - BA, section 6 of the spec); this module
//! only checks that a new ring may be added as a backout.

use crate::model::Point;

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum BackoutError {
    #[error("a backout needs at least 3 points, got {0}")]
    TooFewPoints(usize),
    #[error("backout points must be finite numbers")]
    NotFinite,
    #[error("a backout must enclose some area")]
    ZeroArea,
    #[error("the parent area needs at least 3 points")]
    BadParent,
    #[error("the backout must lie inside the selected area")]
    Outside,
    #[error("the backout crosses itself")]
    SelfCrossing,
    #[error("the backout overlaps an existing backout")]
    Overlaps,
}

/// Twice the signed area of a ring (shoelace).
fn twice_area(ring: &[Point]) -> f64 {
    let n = ring.len();
    (0..n)
        .map(|i| {
            let (a, b) = (ring[i], ring[(i + 1) % n]);
            a.x * b.y - b.x * a.y
        })
        .sum()
}

/// Even-odd test: true when `p` is strictly inside `ring` (points on an edge may go either
/// way, which is why edges are also tested for crossings).
pub fn point_in_ring(p: Point, ring: &[Point]) -> bool {
    let n = ring.len();
    let mut inside = false;
    let mut j = n.wrapping_sub(1);
    for i in 0..n {
        let (a, b) = (ring[i], ring[j]);
        if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn cross(o: Point, a: Point, b: Point) -> f64 {
    (a.x - o.x) * (b.y - o.y) - (a.y - o.y) * (b.x - o.x)
}

fn on_segment(p: Point, a: Point, b: Point) -> bool {
    p.x >= a.x.min(b.x) && p.x <= a.x.max(b.x) && p.y >= a.y.min(b.y) && p.y <= a.y.max(b.y)
}

/// True when segments `a1-a2` and `b1-b2` touch or cross.
fn segments_touch(a1: Point, a2: Point, b1: Point, b2: Point) -> bool {
    let d1 = cross(b1, b2, a1);
    let d2 = cross(b1, b2, a2);
    let d3 = cross(a1, a2, b1);
    let d4 = cross(a1, a2, b2);
    if ((d1 > 0.0 && d2 < 0.0) || (d1 < 0.0 && d2 > 0.0))
        && ((d3 > 0.0 && d4 < 0.0) || (d3 < 0.0 && d4 > 0.0))
    {
        return true;
    }
    (d1 == 0.0 && on_segment(a1, b1, b2))
        || (d2 == 0.0 && on_segment(a2, b1, b2))
        || (d3 == 0.0 && on_segment(b1, a1, a2))
        || (d4 == 0.0 && on_segment(b2, a1, a2))
}

fn edges(ring: &[Point]) -> impl Iterator<Item = (Point, Point)> + '_ {
    (0..ring.len()).map(move |i| (ring[i], ring[(i + 1) % ring.len()]))
}

fn rings_touch(a: &[Point], b: &[Point]) -> bool {
    edges(a).any(|(p, q)| edges(b).any(|(r, s)| segments_touch(p, q, r, s)))
}

fn self_crossing(ring: &[Point]) -> bool {
    let n = ring.len();
    for i in 0..n {
        for j in i + 1..n {
            // Skip edges that share a vertex.
            if j == i + 1 || (i == 0 && j == n - 1) {
                continue;
            }
            let (a1, a2) = (ring[i], ring[(i + 1) % n]);
            let (b1, b2) = (ring[j], ring[(j + 1) % n]);
            if segments_touch(a1, a2, b1, b2) {
                return true;
            }
        }
    }
    false
}

/// Checks that `hole` may be added as a backout of the area with outer ring `outer` and
/// existing backouts `existing`: at least 3 finite points, some area, no self-crossing,
/// every vertex inside `outer`, no edge touching `outer`, and no overlap with an existing
/// backout (OST-06-098 to OST-06-100).
pub fn validate_backout(
    outer: &[Point],
    existing: &[Vec<Point>],
    hole: &[Point],
) -> Result<(), BackoutError> {
    if hole.len() < 3 {
        return Err(BackoutError::TooFewPoints(hole.len()));
    }
    if hole.iter().any(|p| !p.x.is_finite() || !p.y.is_finite()) {
        return Err(BackoutError::NotFinite);
    }
    if twice_area(hole).abs() <= f64::EPSILON {
        return Err(BackoutError::ZeroArea);
    }
    if outer.len() < 3 {
        return Err(BackoutError::BadParent);
    }
    if self_crossing(hole) {
        return Err(BackoutError::SelfCrossing);
    }
    if !hole.iter().all(|p| point_in_ring(*p, outer)) || rings_touch(hole, outer) {
        return Err(BackoutError::Outside);
    }
    for other in existing.iter().filter(|r| r.len() >= 3) {
        if rings_touch(hole, other)
            || hole.iter().any(|p| point_in_ring(*p, other))
            || other.iter().any(|p| point_in_ring(*p, hole))
        {
            return Err(BackoutError::Overlaps);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pt(x: f64, y: f64) -> Point {
        Point { x, y }
    }

    fn square(x: f64, y: f64, s: f64) -> Vec<Point> {
        vec![pt(x, y), pt(x + s, y), pt(x + s, y + s), pt(x, y + s)]
    }

    #[test]
    fn hole_inside_is_accepted() {
        assert_eq!(
            validate_backout(&square(0.0, 0.0, 10.0), &[], &square(2.0, 2.0, 3.0)),
            Ok(())
        );
    }

    #[test]
    fn hole_outside_or_crossing_is_refused() {
        let outer = square(0.0, 0.0, 10.0);
        assert_eq!(
            validate_backout(&outer, &[], &square(20.0, 20.0, 3.0)),
            Err(BackoutError::Outside)
        );
        assert_eq!(
            validate_backout(&outer, &[], &square(8.0, 8.0, 5.0)),
            Err(BackoutError::Outside)
        );
        // Every vertex inside a concave outer, but an edge leaves through the notch.
        let u = vec![
            pt(0.0, 0.0),
            pt(10.0, 0.0),
            pt(10.0, 10.0),
            pt(6.0, 10.0),
            pt(6.0, 2.0),
            pt(4.0, 2.0),
            pt(4.0, 10.0),
            pt(0.0, 10.0),
        ];
        let hole = vec![pt(1.0, 5.0), pt(9.0, 5.0), pt(9.0, 6.0), pt(1.0, 6.0)];
        assert_eq!(validate_backout(&u, &[], &hole), Err(BackoutError::Outside));
    }

    #[test]
    fn overlapping_backouts_are_refused() {
        let outer = square(0.0, 0.0, 10.0);
        let first = vec![square(1.0, 1.0, 4.0)];
        assert_eq!(
            validate_backout(&outer, &first, &square(2.0, 2.0, 1.0)),
            Err(BackoutError::Overlaps)
        );
        assert_eq!(
            validate_backout(&outer, &first, &square(3.0, 3.0, 4.0)),
            Err(BackoutError::Overlaps)
        );
        assert_eq!(
            validate_backout(&outer, &first, &square(6.0, 6.0, 2.0)),
            Ok(())
        );
    }

    #[test]
    fn bad_input_is_an_error() {
        let outer = square(0.0, 0.0, 10.0);
        assert_eq!(
            validate_backout(&outer, &[], &[pt(1.0, 1.0), pt(2.0, 2.0)]),
            Err(BackoutError::TooFewPoints(2))
        );
        assert_eq!(
            validate_backout(
                &outer,
                &[],
                &[pt(1.0, 1.0), pt(f64::NAN, 2.0), pt(3.0, 1.0)]
            ),
            Err(BackoutError::NotFinite)
        );
        assert_eq!(
            validate_backout(&outer, &[], &[pt(1.0, 1.0), pt(2.0, 2.0), pt(3.0, 3.0)]),
            Err(BackoutError::ZeroArea)
        );
        assert_eq!(
            validate_backout(&outer[..2], &[], &square(2.0, 2.0, 1.0)),
            Err(BackoutError::BadParent)
        );
        let bow = vec![pt(2.0, 2.0), pt(6.0, 6.0), pt(6.0, 2.0), pt(2.0, 4.0)];
        assert_eq!(
            validate_backout(&outer, &[], &bow),
            Err(BackoutError::SelfCrossing)
        );
    }
}
