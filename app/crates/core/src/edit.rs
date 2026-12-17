//! Geometry edits on takeoff shapes: split a linear at a clicked point (OST-09-015),
//! move (OST-09-025 to OST-09-034 nudge and paste offsets) and rotate about a center
//! (OST-09-035).
//!
//! All coordinates are in the takeoff's own units (PDF points); the caller picks the
//! tolerance in the same units.

use crate::model::{Geometry, Point};

/// Errors for bad edit input.
#[derive(Debug, Clone, Copy, PartialEq, thiserror::Error)]
pub enum EditError {
    #[error("polyline has fewer than 2 points")]
    TooFewPoints,
    #[error("a coordinate or value is not a finite number")]
    NotFinite,
    #[error("tolerance must be a finite number of zero or more")]
    BadTolerance,
    #[error("the point is {0} away from the polyline, beyond the tolerance")]
    TooFar(f64),
    #[error("the split point is at an end of the polyline")]
    AtEnd,
}

/// Distance under which two points count as the same, in input units.
const EPS: f64 = 1e-9;

fn finite(p: Point) -> bool {
    p.x.is_finite() && p.y.is_finite()
}

fn dist(a: Point, b: Point) -> f64 {
    (b.x - a.x).hypot(b.y - a.y)
}

/// Nearest point to `p` on segment `a`-`b`.
fn nearest_on_segment(a: Point, b: Point, p: Point) -> Point {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let len2 = dx * dx + dy * dy;
    if len2 == 0.0 {
        return a;
    }
    let t = (((p.x - a.x) * dx + (p.y - a.y) * dy) / len2).clamp(0.0, 1.0);
    Point {
        x: a.x + t * dx,
        y: a.y + t * dy,
    }
}

/// Split a linear takeoff at the point on it nearest to `at` (OST-09-015: split a linear
/// at clicked points). Returns the two halves; both share the split point, so their
/// lengths add up to the original length.
///
/// Errors when the polyline has fewer than 2 points, any value is not finite, the
/// nearest point is farther than `tolerance`, or the nearest point is an end.
// shortcut: one split point per call; a multi-click split calls this repeatedly on the
// half that holds the next click. Upgrade if the UI needs a single batched call.
pub fn split_polyline(
    points: &[Point],
    at: Point,
    tolerance: f64,
) -> Result<(Vec<Point>, Vec<Point>), EditError> {
    if points.len() < 2 {
        return Err(EditError::TooFewPoints);
    }
    if !tolerance.is_finite() || tolerance < 0.0 {
        return Err(EditError::BadTolerance);
    }
    if !finite(at) || !points.iter().all(|p| finite(*p)) {
        return Err(EditError::NotFinite);
    }
    // Segment index and nearest point on it; first segment wins on ties.
    let mut best: Option<(usize, Point, f64)> = None;
    for (i, w) in points.windows(2).enumerate() {
        let q = nearest_on_segment(w[0], w[1], at);
        let d = dist(q, at);
        if best.is_none_or(|(_, _, bd)| d < bd) {
            best = Some((i, q, d));
        }
    }
    let (seg, q, d) = best.ok_or(EditError::TooFewPoints)?;
    if d > tolerance {
        return Err(EditError::TooFar(d));
    }
    let first = points[0];
    let last = points[points.len() - 1];
    if dist(q, first) <= EPS || dist(q, last) <= EPS {
        return Err(EditError::AtEnd);
    }
    let mut a: Vec<Point> = points[..=seg].to_vec();
    let mut b: Vec<Point> = points[seg + 1..].to_vec();
    // Snap onto an existing vertex instead of duplicating it.
    if dist(q, points[seg + 1]) <= EPS {
        a.push(points[seg + 1]);
    } else if dist(q, points[seg]) <= EPS {
        b.insert(0, points[seg]);
    } else {
        a.push(q);
        b.insert(0, q);
    }
    Ok((a, b))
}

fn map_geometry(geometry: &Geometry, f: impl Fn(Point) -> Point) -> Geometry {
    match geometry {
        Geometry::Polyline(pts) => Geometry::Polyline(pts.iter().map(|p| f(*p)).collect()),
        Geometry::Polygon { outer, backouts } => Geometry::Polygon {
            outer: outer.iter().map(|p| f(*p)).collect(),
            backouts: backouts
                .iter()
                .map(|ring| ring.iter().map(|p| f(*p)).collect())
                .collect(),
        },
        Geometry::Point(p) => Geometry::Point(f(*p)),
    }
}

/// Move a shape by (`dx`, `dy`); backouts move with their area (OST-09-025 to
/// OST-09-034: paste offsets and arrow-key nudge are plain moves).
pub fn translate(geometry: &Geometry, dx: f64, dy: f64) -> Result<Geometry, EditError> {
    if !dx.is_finite() || !dy.is_finite() {
        return Err(EditError::NotFinite);
    }
    Ok(map_geometry(geometry, |p| Point {
        x: p.x + dx,
        y: p.y + dy,
    }))
}

/// Rotate a shape by `degrees` about `center` (OST-09-035: rotate selection about a
/// shared center). Positive degrees turn from +x toward +y. Backouts turn with their area.
// shortcut: no snap angle and no "leaves the page" block here; the caller snaps the
// angle and checks page bounds. Upgrade when the rotate tool lands in the desktop.
pub fn rotate(geometry: &Geometry, center: Point, degrees: f64) -> Result<Geometry, EditError> {
    if !degrees.is_finite() || !finite(center) {
        return Err(EditError::NotFinite);
    }
    let (s, c) = degrees.to_radians().sin_cos();
    Ok(map_geometry(geometry, |p| {
        let (x, y) = (p.x - center.x, p.y - center.y);
        Point {
            x: center.x + x * c - y * s,
            y: center.y + x * s + y * c,
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(x: f64, y: f64) -> Point {
        Point { x, y }
    }

    fn len(pts: &[Point]) -> f64 {
        pts.windows(2).map(|w| dist(w[0], w[1])).sum()
    }

    fn close(a: Point, b: Point) -> bool {
        dist(a, b) < 1e-9
    }

    // OST-09-015
    #[test]
    fn split_mid_segment_keeps_total_length() {
        let pts = vec![p(0.0, 0.0), p(10.0, 0.0), p(10.0, 10.0)];
        let (a, b) = split_polyline(&pts, p(4.0, 0.5), 1.0).unwrap();
        assert_eq!(a, vec![p(0.0, 0.0), p(4.0, 0.0)]);
        assert_eq!(b, vec![p(4.0, 0.0), p(10.0, 0.0), p(10.0, 10.0)]);
        assert!((len(&a) + len(&b) - len(&pts)).abs() < 1e-9);
    }

    // OST-09-015
    #[test]
    fn split_at_inner_vertex_does_not_duplicate() {
        let pts = vec![p(0.0, 0.0), p(10.0, 0.0), p(10.0, 10.0)];
        let (a, b) = split_polyline(&pts, p(10.0, 0.0), 0.1).unwrap();
        assert_eq!(a, vec![p(0.0, 0.0), p(10.0, 0.0)]);
        assert_eq!(b, vec![p(10.0, 0.0), p(10.0, 10.0)]);
    }

    // OST-09-015
    #[test]
    fn split_on_second_segment() {
        let pts = vec![p(0.0, 0.0), p(10.0, 0.0), p(10.0, 10.0)];
        let (a, b) = split_polyline(&pts, p(10.2, 6.0), 0.5).unwrap();
        assert_eq!(a.len(), 3);
        assert!(close(a[2], p(10.0, 6.0)));
        assert_eq!(b, vec![p(10.0, 6.0), p(10.0, 10.0)]);
    }

    // OST-09-015
    #[test]
    fn split_too_far_or_at_end_is_an_error() {
        let pts = vec![p(0.0, 0.0), p(10.0, 0.0)];
        assert!(matches!(
            split_polyline(&pts, p(5.0, 3.0), 1.0),
            Err(EditError::TooFar(_))
        ));
        assert_eq!(
            split_polyline(&pts, p(0.0, 0.0), 1.0),
            Err(EditError::AtEnd)
        );
        assert_eq!(
            split_polyline(&pts, p(10.5, 0.0), 1.0),
            Err(EditError::AtEnd)
        );
    }

    // OST-09-025
    #[test]
    fn translate_moves_every_ring() {
        let g = Geometry::Polygon {
            outer: vec![p(0.0, 0.0), p(4.0, 0.0), p(4.0, 4.0)],
            backouts: vec![vec![p(1.0, 1.0), p(2.0, 1.0), p(2.0, 2.0)]],
        };
        let moved = translate(&g, 3.0, -2.0).unwrap();
        let Geometry::Polygon { outer, backouts } = moved else {
            panic!("shape kind changed");
        };
        assert_eq!(outer[2], p(7.0, 2.0));
        assert_eq!(backouts[0][0], p(4.0, -1.0));
        assert_eq!(
            translate(&Geometry::Point(p(1.0, 1.0)), 1.0, 1.0).unwrap(),
            Geometry::Point(p(2.0, 2.0))
        );
    }

    // OST-09-035
    #[test]
    fn rotate_quarter_turn_about_center() {
        let g = Geometry::Polyline(vec![p(2.0, 1.0), p(3.0, 1.0)]);
        let Geometry::Polyline(r) = rotate(&g, p(1.0, 1.0), 90.0).unwrap() else {
            panic!("shape kind changed");
        };
        assert!(close(r[0], p(1.0, 2.0)));
        assert!(close(r[1], p(1.0, 3.0)));
    }

    // OST-09-035
    #[test]
    fn rotate_full_turn_and_keeps_length() {
        let pts = vec![p(0.0, 0.0), p(3.0, 4.0), p(6.0, 0.0)];
        let g = Geometry::Polyline(pts.clone());
        let Geometry::Polyline(r) = rotate(&g, p(5.0, -2.0), 37.0).unwrap() else {
            panic!("shape kind changed");
        };
        assert!((len(&r) - len(&pts)).abs() < 1e-9);
        let Geometry::Polyline(full) = rotate(&g, p(5.0, -2.0), 360.0).unwrap() else {
            panic!("shape kind changed");
        };
        for (a, b) in full.iter().zip(&pts) {
            assert!(close(*a, *b));
        }
    }

    #[test]
    fn bad_input_is_an_error() {
        let pts = vec![p(0.0, 0.0), p(10.0, 0.0)];
        assert_eq!(
            split_polyline(&pts[..1], p(0.0, 0.0), 1.0),
            Err(EditError::TooFewPoints)
        );
        assert_eq!(
            split_polyline(&pts, p(f64::NAN, 0.0), 1.0),
            Err(EditError::NotFinite)
        );
        assert_eq!(
            split_polyline(&pts, p(5.0, 0.0), -1.0),
            Err(EditError::BadTolerance)
        );
        assert_eq!(
            split_polyline(&[p(0.0, 0.0), p(f64::INFINITY, 0.0)], p(5.0, 0.0), 1.0),
            Err(EditError::NotFinite)
        );
        let g = Geometry::Point(p(0.0, 0.0));
        assert_eq!(translate(&g, f64::NAN, 0.0), Err(EditError::NotFinite));
        assert_eq!(
            rotate(&g, p(0.0, 0.0), f64::INFINITY),
            Err(EditError::NotFinite)
        );
    }
}
