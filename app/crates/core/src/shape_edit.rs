//! Vertex level takeoff edits: join linears end to end, simplify (OST-09-014, OST-09-023,
//! OST-09-024), add a vertex by breaking an edge (OST-09-012) and remove a vertex
//! (OST-09-013).
//!
//! Coordinates and tolerances are in page points, like all takeoff geometry. Join has no
//! ledger ID yet; it is a convenience for linears drawn in pieces.

use crate::model::Point;

/// Errors for bad shape edit input.
#[derive(Debug, Clone, Copy, PartialEq, thiserror::Error)]
pub enum ShapeEditError {
    #[error("nothing to edit")]
    Empty,
    #[error("a shape has too few points")]
    TooFewPoints,
    #[error("a coordinate or value is not a finite number")]
    NotFinite,
    #[error("tolerance must be a finite number of zero or more")]
    BadTolerance,
    #[error("the nearest ends are {0:.2} points apart, more than the allowed gap")]
    GapTooWide(f64),
    #[error("there is no vertex {0}")]
    NoVertex(usize),
    #[error("removing the vertex would leave too few points")]
    WouldDegenerate,
    #[error("the point is {0:.2} away from the shape, beyond the tolerance")]
    TooFar(f64),
    #[error("the point is on an existing vertex")]
    AtVertex,
}

const EPS: f64 = 1e-9;

fn finite(p: &Point) -> bool {
    p.x.is_finite() && p.y.is_finite()
}

fn dist(a: Point, b: Point) -> f64 {
    (b.x - a.x).hypot(b.y - a.y)
}

fn check_tol(tolerance: f64) -> Result<(), ShapeEditError> {
    if tolerance.is_finite() && tolerance >= 0.0 {
        Ok(())
    } else {
        Err(ShapeEditError::BadTolerance)
    }
}

fn check_points(points: &[Point]) -> Result<(), ShapeEditError> {
    if points.iter().all(finite) {
        Ok(())
    } else {
        Err(ShapeEditError::NotFinite)
    }
}

/// Length of an open polyline.
pub fn polyline_length(points: &[Point]) -> f64 {
    points.windows(2).map(|w| dist(w[0], w[1])).sum()
}

/// Perimeter of a closed ring.
pub fn ring_perimeter(ring: &[Point]) -> f64 {
    if ring.len() < 2 {
        return 0.0;
    }
    polyline_length(ring) + dist(ring[ring.len() - 1], ring[0])
}

/// Unsigned area of a closed ring (shoelace).
pub fn ring_area(ring: &[Point]) -> f64 {
    let n = ring.len();
    let twice: f64 = (0..n)
        .map(|i| {
            let (a, b) = (ring[i], ring[(i + 1) % n]);
            a.x * b.y - b.x * a.y
        })
        .sum();
    twice.abs() / 2.0
}

/// Nearest point to `p` on segment `a`-`b` and its parameter along the segment.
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

fn segment_distance(a: Point, b: Point, p: Point) -> f64 {
    dist(nearest_on_segment(a, b, p), p)
}

/// Joins linears end to end into one polyline. Starting from the first, it keeps adding
/// the remaining linear whose end is nearest to either end of the chain, reversing it when
/// needed. Ends closer than a tiny epsilon merge into one vertex; a wider gap up to
/// `max_gap` is bridged by a straight segment, which adds its length to the result.
///
/// Errors when there are fewer than two linears, a linear has fewer than 2 points, a value
/// is not finite, or the nearest ends of the next piece are more than `max_gap` apart.
pub fn join_polylines(lines: &[Vec<Point>], max_gap: f64) -> Result<Vec<Point>, ShapeEditError> {
    check_tol(max_gap)?;
    if lines.len() < 2 {
        return Err(ShapeEditError::Empty);
    }
    for l in lines {
        if l.len() < 2 {
            return Err(ShapeEditError::TooFewPoints);
        }
        check_points(l)?;
    }
    let mut chain = lines[0].clone();
    let mut rest: Vec<&Vec<Point>> = lines[1..].iter().collect();
    while !rest.is_empty() {
        // (index in rest, attach at chain end, reverse the piece, gap)
        let mut best: Option<(usize, bool, bool, f64)> = None;
        let (head, tail) = (chain[0], chain[chain.len() - 1]);
        for (i, l) in rest.iter().enumerate() {
            let (s, e) = (l[0], l[l.len() - 1]);
            for (at_end, rev, d) in [
                (true, false, dist(tail, s)),
                (true, true, dist(tail, e)),
                (false, true, dist(head, s)),
                (false, false, dist(head, e)),
            ] {
                if best.is_none_or(|b| d < b.3) {
                    best = Some((i, at_end, rev, d));
                }
            }
        }
        let (i, at_end, rev, gap) = best.ok_or(ShapeEditError::Empty)?;
        if gap > max_gap {
            return Err(ShapeEditError::GapTooWide(gap));
        }
        let mut piece = rest.remove(i).clone();
        if rev {
            piece.reverse();
        }
        if at_end {
            if gap <= EPS {
                piece.remove(0);
            }
            chain.extend(piece);
        } else {
            if gap <= EPS {
                piece.pop();
            }
            piece.extend(chain);
            chain = piece;
        }
    }
    Ok(chain)
}

/// Drops consecutive points closer than `tol` (and the closing duplicate of a ring).
fn dedupe(points: &[Point], tol: f64, closed: bool) -> Vec<Point> {
    let mut out: Vec<Point> = Vec::with_capacity(points.len());
    for &p in points {
        if out.last().is_none_or(|q| dist(*q, p) > tol) {
            out.push(p);
        }
    }
    if closed {
        while out.len() > 1 && dist(out[0], out[out.len() - 1]) <= tol {
            out.pop();
        }
    }
    out
}

/// Douglas-Peucker on an open chain; always keeps both ends.
fn douglas_peucker(points: &[Point], tol: f64) -> Vec<Point> {
    let n = points.len();
    if n < 3 {
        return points.to_vec();
    }
    let mut keep = vec![false; n];
    keep[0] = true;
    keep[n - 1] = true;
    let mut stack = vec![(0usize, n - 1)];
    while let Some((a, b)) = stack.pop() {
        let mut far = (0usize, -1.0f64);
        for (i, p) in points.iter().enumerate().take(b).skip(a + 1) {
            let d = segment_distance(points[a], points[b], *p);
            if d > far.1 {
                far = (i, d);
            }
        }
        if far.1 > tol {
            keep[far.0] = true;
            stack.push((a, far.0));
            stack.push((far.0, b));
        }
    }
    points
        .iter()
        .zip(keep)
        .filter_map(|(p, k)| k.then_some(*p))
        .collect()
}

fn simplify_once(points: &[Point], tol: f64, closed: bool) -> Vec<Point> {
    let pts = dedupe(points, tol, closed);
    if !closed {
        return douglas_peucker(&pts, tol);
    }
    if pts.len() <= 3 {
        return pts;
    }
    // Split the ring at vertex 0 and the vertex farthest from it, simplify both halves.
    let far = (1..pts.len())
        .max_by(|&i, &j| dist(pts[0], pts[i]).total_cmp(&dist(pts[0], pts[j])))
        .unwrap_or(1);
    let first = douglas_peucker(&pts[..=far], tol);
    let mut second_in: Vec<Point> = pts[far..].to_vec();
    second_in.push(pts[0]);
    let second = douglas_peucker(&second_in, tol);
    let mut ring = first;
    ring.extend(&second[1..second.len() - 1]);
    // Vertex 0 was an anchor; drop it too when it sits on the line of its neighbors.
    if ring.len() > 3 && segment_distance(ring[ring.len() - 1], ring[1], ring[0]) <= tol {
        ring.remove(0);
    }
    if ring.len() < 3 {
        return pts;
    }
    ring
}

/// Removes near-duplicate and collinear vertices (OST-09-014, OST-09-023). `tolerance` is
/// the largest distance in page points a removed vertex may sit off the kept line
/// (Douglas-Peucker). OST-09-024 leaves the tolerance and whether the quantity moves
/// unknown, so this rule is ours: the measured quantity never moves by more than
/// `tolerance` (length of a linear, perimeter of a ring) or `tolerance` times the
/// perimeter (area of a ring). When a pass would move it more, the tolerance halves and
/// the pass reruns; if nothing passes, the shape comes back unchanged. A ring keeps at
/// least 3 points.
pub fn simplify(
    points: &[Point],
    tolerance: f64,
    closed: bool,
) -> Result<Vec<Point>, ShapeEditError> {
    check_tol(tolerance)?;
    check_points(points)?;
    let min = if closed { 3 } else { 2 };
    if points.len() < min {
        return Err(ShapeEditError::TooFewPoints);
    }
    let ok = |cand: &[Point]| -> bool {
        if cand.len() < min {
            return false;
        }
        if closed {
            (ring_perimeter(cand) - ring_perimeter(points)).abs() <= tolerance
                && (ring_area(cand) - ring_area(points)).abs() <= tolerance * ring_perimeter(points)
        } else {
            (polyline_length(cand) - polyline_length(points)).abs() <= tolerance
        }
    };
    let mut tol = tolerance;
    for _ in 0..24 {
        let cand = simplify_once(points, tol, closed);
        if ok(&cand) {
            return Ok(cand);
        }
        tol /= 2.0;
    }
    Ok(points.to_vec())
}

/// Index of the vertex nearest to `at` within `tolerance`, if any.
pub fn nearest_vertex(points: &[Point], at: Point, tolerance: f64) -> Option<usize> {
    points
        .iter()
        .enumerate()
        .map(|(i, p)| (i, dist(*p, at)))
        .filter(|(_, d)| *d <= tolerance)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _)| i)
}

/// Removes vertex `index` (OST-09-013: two segments become one). A linear keeps at least 2
/// points and a ring at least 3.
pub fn delete_vertex(
    points: &[Point],
    index: usize,
    closed: bool,
) -> Result<Vec<Point>, ShapeEditError> {
    check_points(points)?;
    if index >= points.len() {
        return Err(ShapeEditError::NoVertex(index));
    }
    let min = if closed { 3 } else { 2 };
    if points.len() <= min {
        return Err(ShapeEditError::WouldDegenerate);
    }
    let mut out = points.to_vec();
    out.remove(index);
    Ok(out)
}

/// Adds a vertex where `at` falls on the nearest edge (OST-09-012: add vertex on a
/// segment); a ring's closing edge counts. Returns the new points and the new vertex's
/// index. The shape and its quantity do not change; the new vertex can then be dragged.
pub fn break_edge(
    points: &[Point],
    at: Point,
    tolerance: f64,
    closed: bool,
) -> Result<(Vec<Point>, usize), ShapeEditError> {
    check_tol(tolerance)?;
    check_points(points)?;
    if !finite(&at) {
        return Err(ShapeEditError::NotFinite);
    }
    if points.len() < 2 {
        return Err(ShapeEditError::TooFewPoints);
    }
    let n = points.len();
    let edges = if closed { n } else { n - 1 };
    let mut best: Option<(usize, Point, f64)> = None;
    for i in 0..edges {
        let q = nearest_on_segment(points[i], points[(i + 1) % n], at);
        let d = dist(q, at);
        if best.is_none_or(|b| d < b.2) {
            best = Some((i, q, d));
        }
    }
    let (i, q, d) = best.ok_or(ShapeEditError::TooFewPoints)?;
    if d > tolerance {
        return Err(ShapeEditError::TooFar(d));
    }
    if dist(q, points[i]) <= EPS || dist(q, points[(i + 1) % n]) <= EPS {
        return Err(ShapeEditError::AtVertex);
    }
    let mut out = points.to_vec();
    out.insert(i + 1, q);
    Ok((out, i + 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pt(x: f64, y: f64) -> Point {
        Point { x, y }
    }

    #[test]
    fn join_chains_touching_pieces_in_any_order_and_direction() {
        let a = vec![pt(0.0, 0.0), pt(10.0, 0.0)];
        let b = vec![pt(20.0, 0.0), pt(10.0, 0.0)]; // reversed, touches a's end
        let c = vec![pt(0.0, 10.0), pt(0.0, 0.0)]; // touches a's start
        let j = join_polylines(&[a, b, c], 0.5).unwrap();
        assert_eq!(
            j,
            vec![pt(0.0, 10.0), pt(0.0, 0.0), pt(10.0, 0.0), pt(20.0, 0.0)]
        );
        assert!((polyline_length(&j) - 30.0).abs() < 1e-9);
    }

    #[test]
    fn join_bridges_a_small_gap_and_refuses_a_wide_one() {
        let a = vec![pt(0.0, 0.0), pt(10.0, 0.0)];
        let b = vec![pt(11.0, 0.0), pt(20.0, 0.0)];
        let j = join_polylines(&[a.clone(), b.clone()], 2.0).unwrap();
        assert_eq!(j.len(), 4);
        assert!((polyline_length(&j) - 20.0).abs() < 1e-9);
        assert_eq!(
            join_polylines(&[a, b], 0.5),
            Err(ShapeEditError::GapTooWide(1.0))
        );
    }

    #[test]
    fn simplify_drops_collinear_and_duplicate_points_keeping_length() {
        let line = vec![
            pt(0.0, 0.0),
            pt(5.0, 0.0),
            pt(5.0, 0.0),
            pt(10.0, 0.01),
            pt(20.0, 0.0),
            pt(20.0, 10.0),
        ];
        let s = simplify(&line, 0.1, false).unwrap();
        assert_eq!(s, vec![pt(0.0, 0.0), pt(20.0, 0.0), pt(20.0, 10.0)]);
        assert!((polyline_length(&s) - polyline_length(&line)).abs() <= 0.1);
    }

    #[test]
    fn simplify_never_moves_the_quantity_more_than_the_tolerance() {
        // A fine zigzag: each tooth is inside the tolerance, but together they add length.
        let line: Vec<Point> = (0..=200)
            .map(|i| pt(f64::from(i), if i % 2 == 0 { 0.0 } else { 0.4 }))
            .collect();
        let s = simplify(&line, 0.5, false).unwrap();
        assert!((polyline_length(&s) - polyline_length(&line)).abs() <= 0.5);
    }

    #[test]
    fn simplify_ring_keeps_three_points_and_area() {
        let ring = vec![
            pt(0.0, 0.0),
            pt(5.0, 0.0),
            pt(10.0, 0.0),
            pt(10.0, 5.0),
            pt(10.0, 10.0),
            pt(0.0, 10.0),
            pt(0.0, 5.0),
        ];
        let s = simplify(&ring, 0.1, true).unwrap();
        assert_eq!(s.len(), 4);
        assert!((ring_area(&s) - 100.0).abs() < 1e-9);
        let tri = vec![pt(0.0, 0.0), pt(10.0, 0.0), pt(5.0, 0.01)];
        assert_eq!(simplify(&tri, 1.0, true).unwrap().len(), 3);
    }

    #[test]
    fn delete_vertex_respects_minimum_points() {
        let ring = vec![pt(0.0, 0.0), pt(10.0, 0.0), pt(10.0, 10.0), pt(0.0, 10.0)];
        let r = delete_vertex(&ring, 2, true).unwrap();
        assert_eq!(r, vec![pt(0.0, 0.0), pt(10.0, 0.0), pt(0.0, 10.0)]);
        assert_eq!(
            delete_vertex(&r, 0, true),
            Err(ShapeEditError::WouldDegenerate)
        );
        assert_eq!(
            delete_vertex(&ring, 9, true),
            Err(ShapeEditError::NoVertex(9))
        );
        let line = vec![pt(0.0, 0.0), pt(5.0, 0.0)];
        assert_eq!(
            delete_vertex(&line, 0, false),
            Err(ShapeEditError::WouldDegenerate)
        );
        assert_eq!(nearest_vertex(&ring, pt(9.0, 9.5), 2.0), Some(2));
        assert_eq!(nearest_vertex(&ring, pt(5.0, 5.0), 2.0), None);
    }

    #[test]
    fn break_edge_adds_a_vertex_on_the_closing_edge_without_changing_area() {
        let ring = vec![pt(0.0, 0.0), pt(10.0, 0.0), pt(10.0, 10.0), pt(0.0, 10.0)];
        let (r, i) = break_edge(&ring, pt(0.2, 5.0), 1.0, true).unwrap();
        assert_eq!(i, 4);
        assert_eq!(r[4], pt(0.0, 5.0));
        assert!((ring_area(&r) - 100.0).abs() < 1e-9);
        assert_eq!(
            break_edge(&ring, pt(0.0, 0.0), 1.0, true),
            Err(ShapeEditError::AtVertex)
        );
        assert!(matches!(
            break_edge(&ring, pt(5.0, 5.0), 1.0, true),
            Err(ShapeEditError::TooFar(_))
        ));
    }

    #[test]
    fn bad_input_is_an_error() {
        let nan = vec![pt(f64::NAN, 0.0), pt(1.0, 1.0)];
        let ok = vec![pt(0.0, 0.0), pt(1.0, 1.0)];
        assert_eq!(
            join_polylines(std::slice::from_ref(&ok), 1.0),
            Err(ShapeEditError::Empty)
        );
        assert_eq!(
            join_polylines(&[ok.clone(), nan.clone()], 1.0),
            Err(ShapeEditError::NotFinite)
        );
        assert_eq!(
            join_polylines(&[ok.clone(), vec![pt(0.0, 0.0)]], 1.0),
            Err(ShapeEditError::TooFewPoints)
        );
        assert_eq!(
            join_polylines(&[ok.clone(), ok.clone()], -1.0),
            Err(ShapeEditError::BadTolerance)
        );
        assert_eq!(simplify(&nan, 0.1, false), Err(ShapeEditError::NotFinite));
        assert_eq!(
            simplify(&ok, f64::NAN, false),
            Err(ShapeEditError::BadTolerance)
        );
        assert_eq!(simplify(&ok, 0.1, true), Err(ShapeEditError::TooFewPoints));
        assert_eq!(
            delete_vertex(&nan, 0, false),
            Err(ShapeEditError::NotFinite)
        );
        assert_eq!(
            break_edge(&ok, pt(f64::INFINITY, 0.0), 1.0, false),
            Err(ShapeEditError::NotFinite)
        );
    }
}
