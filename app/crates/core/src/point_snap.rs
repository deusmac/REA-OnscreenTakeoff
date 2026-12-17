//! Point snap while drawing: pull the cursor onto nearby takeoff geometry.
//!
//! no ledger ID yet: the spec (section 8) lists the angle snap (OST-06-072, OST-19-006) and
//! snapping counts onto vertices or segments in multi-condition takeoff, but gives no order
//! for a general point snap. We pick a vertex first, then a segment midpoint, then the
//! closest point on a segment, each only within the radius. Within one kind the nearest
//! wins.

use crate::model::{Geometry, Point};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapKind {
    Vertex,
    Midpoint,
    OnLine,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SnapHit {
    pub point: Point,
    pub kind: SnapKind,
}

#[derive(Debug, Clone, Copy, PartialEq, thiserror::Error)]
pub enum PointSnapError {
    #[error("snap radius must be a finite number of 0 or more, got {0}")]
    BadRadius(f64),
    #[error("cursor position must be finite")]
    BadCursor,
}

fn dist(a: Point, b: Point) -> f64 {
    (a.x - b.x).hypot(a.y - b.y)
}

/// Closest point to `p` on segment `a-b`.
pub fn closest_on_segment(p: Point, a: Point, b: Point) -> Point {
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

/// Vertices and segments of one geometry. Polygon rings (outer and backouts) are closed.
fn parts(g: &Geometry) -> (Vec<Point>, Vec<(Point, Point)>) {
    fn closed(ring: &[Point], segs: &mut Vec<(Point, Point)>) {
        let n = ring.len();
        if n >= 2 {
            segs.extend((0..n).map(|i| (ring[i], ring[(i + 1) % n])));
        }
    }
    match g {
        Geometry::Point(p) => (vec![*p], Vec::new()),
        Geometry::Polyline(pts) => (pts.clone(), pts.windows(2).map(|w| (w[0], w[1])).collect()),
        Geometry::Polygon { outer, backouts } => {
            let mut verts = outer.clone();
            let mut segs = Vec::new();
            closed(outer, &mut segs);
            for b in backouts {
                verts.extend_from_slice(b);
                closed(b, &mut segs);
            }
            (verts, segs)
        }
    }
}

/// Snaps `cursor` onto `candidates` within `radius` (page units). Vertices win over
/// midpoints, which win over the closest point on a segment; the nearest of the winning
/// kind is returned. A radius of 0 only snaps exact hits. Non-finite candidate points are
/// skipped.
pub fn snap_to_geometry<'a>(
    cursor: Point,
    candidates: impl IntoIterator<Item = &'a Geometry>,
    radius: f64,
) -> Result<Option<SnapHit>, PointSnapError> {
    if !radius.is_finite() || radius < 0.0 {
        return Err(PointSnapError::BadRadius(radius));
    }
    if !cursor.x.is_finite() || !cursor.y.is_finite() {
        return Err(PointSnapError::BadCursor);
    }
    let finite = |p: &Point| p.x.is_finite() && p.y.is_finite();
    let mut best: [Option<(f64, Point)>; 3] = [None; 3];
    let mut offer = |slot: usize, p: Point| {
        let d = dist(cursor, p);
        if d <= radius && best[slot].is_none_or(|(bd, _)| d < bd) {
            best[slot] = Some((d, p));
        }
    };
    for g in candidates {
        let (verts, segs) = parts(g);
        for v in verts.iter().filter(|p| finite(p)) {
            offer(0, *v);
        }
        for (a, b) in segs.into_iter().filter(|(a, b)| finite(a) && finite(b)) {
            offer(
                1,
                Point {
                    x: (a.x + b.x) / 2.0,
                    y: (a.y + b.y) / 2.0,
                },
            );
            offer(2, closest_on_segment(cursor, a, b));
        }
    }
    let kinds = [SnapKind::Vertex, SnapKind::Midpoint, SnapKind::OnLine];
    Ok(best
        .iter()
        .zip(kinds)
        .find_map(|(b, kind)| b.map(|(_, point)| SnapHit { point, kind })))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pt(x: f64, y: f64) -> Point {
        Point { x, y }
    }

    fn wall() -> Geometry {
        Geometry::Polyline(vec![pt(0.0, 0.0), pt(100.0, 0.0)])
    }

    #[test]
    fn nearby_vertex_snaps() {
        let hit = snap_to_geometry(pt(98.0, 3.0), [&wall()], 5.0)
            .unwrap()
            .unwrap();
        assert_eq!(hit.kind, SnapKind::Vertex);
        assert_eq!(hit.point, pt(100.0, 0.0));
    }

    #[test]
    fn vertex_beats_a_nearer_line_point() {
        // The line is 1 away, the vertex 4 away; the vertex wins inside the radius.
        let hit = snap_to_geometry(pt(96.0, 1.0), [&wall()], 5.0)
            .unwrap()
            .unwrap();
        assert_eq!(hit.kind, SnapKind::Vertex);
    }

    #[test]
    fn midpoint_when_no_vertex_is_near() {
        let hit = snap_to_geometry(pt(52.0, 2.0), [&wall()], 5.0)
            .unwrap()
            .unwrap();
        assert_eq!(hit.kind, SnapKind::Midpoint);
        assert_eq!(hit.point, pt(50.0, 0.0));
    }

    #[test]
    fn on_line_projects_onto_the_segment() {
        let hit = snap_to_geometry(pt(30.0, 4.0), [&wall()], 5.0)
            .unwrap()
            .unwrap();
        assert_eq!(hit.kind, SnapKind::OnLine);
        assert_eq!(hit.point, pt(30.0, 0.0));
    }

    #[test]
    fn nothing_within_radius_is_none() {
        assert_eq!(
            snap_to_geometry(pt(30.0, 9.0), [&wall()], 5.0).unwrap(),
            None
        );
        let none: [&Geometry; 0] = [];
        assert_eq!(snap_to_geometry(pt(0.0, 0.0), none, 5.0).unwrap(), None);
    }

    #[test]
    fn polygon_closing_edge_and_backouts_count() {
        let g = Geometry::Polygon {
            outer: vec![pt(0.0, 0.0), pt(10.0, 0.0), pt(10.0, 10.0), pt(0.0, 10.0)],
            backouts: vec![vec![pt(4.0, 4.0), pt(6.0, 4.0), pt(6.0, 6.0), pt(4.0, 6.0)]],
        };
        // Closing edge (0,10)-(0,0) midpoint.
        let hit = snap_to_geometry(pt(0.5, 5.0), [&g], 1.0).unwrap().unwrap();
        assert_eq!((hit.kind, hit.point), (SnapKind::Midpoint, pt(0.0, 5.0)));
        // Backout vertex.
        let hit = snap_to_geometry(pt(4.2, 4.2), [&g], 1.0).unwrap().unwrap();
        assert_eq!((hit.kind, hit.point), (SnapKind::Vertex, pt(4.0, 4.0)));
    }

    #[test]
    fn nearest_of_the_same_kind_wins_across_candidates() {
        let a = Geometry::Point(pt(0.0, 0.0));
        let b = Geometry::Point(pt(3.0, 0.0));
        let hit = snap_to_geometry(pt(2.0, 0.0), [&a, &b], 5.0)
            .unwrap()
            .unwrap();
        assert_eq!(hit.point, pt(3.0, 0.0));
    }

    #[test]
    fn bad_input_is_an_error() {
        assert_eq!(
            snap_to_geometry(pt(0.0, 0.0), [&wall()], -1.0),
            Err(PointSnapError::BadRadius(-1.0))
        );
        assert!(snap_to_geometry(pt(0.0, 0.0), [&wall()], f64::NAN).is_err());
        assert_eq!(
            snap_to_geometry(pt(f64::INFINITY, 0.0), [&wall()], 1.0),
            Err(PointSnapError::BadCursor)
        );
    }
}
