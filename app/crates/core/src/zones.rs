//! Zones: polygons on a page that split takeoff for the Summary tab (OST-07-015 to
//! OST-07-024).
//!
//! Zones may touch but may not overlap or nest (OST-07-016, OST-07-023). Linear and area
//! takeoff is split geometrically, each part going to exactly one zone (OST-07-016,
//! OST-07-024); counts go whole to one zone (OST-07-017). Parts outside every zone are
//! Unassigned (OST-07-020). A negative zone reports what lies inside it as negative
//! (OST-07-018).
//!
//! Zones may be any simple polygon: convex, L-shaped, U-shaped or otherwise concave. A ring
//! that crosses or touches itself is refused.
//!
//! Coordinates are whatever the caller uses (page points or real inches); lengths come back
//! in that unit and areas in its square. Slope, height and other result factors are applied
//! by the caller to the split base quantity.

use crate::area::Point;
use crate::linear::polyline_points;

/// Distance under which a point counts as lying on a zone edge, in input units.
const EPS: f64 = 1e-9;

/// Errors for bad zone or takeoff input.
#[derive(Debug, Clone, Copy, PartialEq, thiserror::Error)]
pub enum ZoneError {
    #[error("zone {0} has fewer than 3 points")]
    TooFewPoints(usize),
    #[error("zone {0} has a coordinate that is not a finite number")]
    NotFinite(usize),
    #[error("zone {0} has zero area")]
    ZeroArea(usize),
    /// The outline crosses itself, touches itself, or doubles back along an edge.
    #[error("zone {0} crosses itself")]
    SelfIntersecting(usize),
    /// OST-07-016: zones may touch but not overlap or nest.
    #[error("zones {0} and {1} overlap")]
    Overlap(usize, usize),
    #[error("takeoff has too few points or a coordinate that is not finite")]
    BadTakeoff,
}

/// A triangle of a zone's signed fan: counter-clockwise corners and +1 or -1.
type FanTri = ([Point; 3], f64);

/// One zone outline.
#[derive(Debug, Clone, PartialEq)]
pub struct Zone {
    pub ring: Vec<Point>,
    /// "Count quantities as negative values" (OST-07-018).
    pub negative: bool,
}

/// A quantity split across zones: `per_zone[i]` belongs to zone `i` (already negated for a
/// negative zone), `unzoned` is the Unassigned part (OST-07-020).
#[derive(Debug, Clone, PartialEq)]
pub struct ZoneSplit {
    pub per_zone: Vec<f64>,
    pub unzoned: f64,
}

/// Where a count landed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CountZone {
    Zone(usize),
    Unzoned,
}

/// A validated set of zones on one page.
#[derive(Debug, Clone, PartialEq)]
pub struct Zones {
    zones: Vec<Zone>,
    /// Signed fan of each zone, see [`signed_fan`].
    fans: Vec<Vec<FanTri>>,
}

fn cross(o: Point, a: Point, b: Point) -> f64 {
    (a.0 - o.0) * (b.1 - o.1) - (a.1 - o.1) * (b.0 - o.0)
}

fn signed_area(ring: &[Point]) -> f64 {
    let n = ring.len();
    (0..n)
        .map(|i| {
            let (x1, y1) = ring[i];
            let (x2, y2) = ring[(i + 1) % n];
            x1 * y2 - x2 * y1
        })
        .sum::<f64>()
        / 2.0
}

fn finite_pts(pts: &[Point]) -> bool {
    pts.iter().all(|p| p.0.is_finite() && p.1.is_finite())
}

/// Drops repeated points (a double click, or a closing point equal to the first).
fn dedupe(ring: &[Point]) -> Vec<Point> {
    let mut out: Vec<Point> = Vec::with_capacity(ring.len());
    for &p in ring {
        if out
            .last()
            .is_none_or(|&q| (p.0 - q.0).hypot(p.1 - q.1) > EPS)
        {
            out.push(p);
        }
    }
    while out.len() > 1 {
        let (f, l) = (out[0], out[out.len() - 1]);
        if (f.0 - l.0).hypot(f.1 - l.1) > EPS {
            break;
        }
        out.pop();
    }
    out
}

/// Closed segment intersection: true when a-b and c-d share any point, touching included.
fn segments_meet(a: Point, b: Point, c: Point, d: Point) -> bool {
    let d1 = cross(c, d, a);
    let d2 = cross(c, d, b);
    let d3 = cross(a, b, c);
    let d4 = cross(a, b, d);
    if ((d1 > 0.0 && d2 < 0.0) || (d1 < 0.0 && d2 > 0.0))
        && ((d3 > 0.0 && d4 < 0.0) || (d3 < 0.0 && d4 > 0.0))
    {
        return true;
    }
    on_segment(a, c, d) || on_segment(b, c, d) || on_segment(c, a, b) || on_segment(d, a, b)
}

/// Simple ring test: no two edges meet except neighbours at their shared corner, and no
/// edge folds back along its neighbour. Straight-through corners (collinear) are fine.
/// O(n^2) in the corner count, which is small for a hand-drawn zone.
fn is_simple(ring: &[Point]) -> bool {
    let n = ring.len();
    for i in 0..n {
        let (a, b, c) = (ring[i], ring[(i + 1) % n], ring[(i + 2) % n]);
        // Neighbours a-b and b-c overlap when one far end lies on the other edge.
        if on_segment(c, a, b) || on_segment(a, b, c) {
            return false;
        }
        for j in i + 2..n {
            if i == 0 && j == n - 1 {
                continue; // neighbours through the closing corner, checked above
            }
            if segments_meet(a, b, ring[j], ring[(j + 1) % n]) {
                return false;
            }
        }
    }
    true
}

/// Signed fan of a simple ring: triangles (r0, rk, rk+1), each stored counter-clockwise
/// with sign +1 if it already was and -1 if it had to be turned round. Their signed
/// indicators sum to the ring's winding number almost everywhere, so for any subject
/// `area(subject inside ring) = sum(sign * area(subject inside triangle))`. This works for
/// every simple ring, convex or not, with no ear search and no degenerate cases; the price
/// is that for a concave ring some triangles stick out and cancel, costing a little round
/// off (about 1e-15 of the zone's bounding area).
fn signed_fan(ring: &[Point]) -> Vec<FanTri> {
    let n = ring.len();
    (1..n.saturating_sub(1))
        .filter_map(|k| {
            let (a, b, c) = (ring[0], ring[k], ring[k + 1]);
            let s = cross(a, b, c);
            if s > 0.0 {
                Some(([a, b, c], 1.0))
            } else if s < 0.0 {
                Some(([a, c, b], -1.0))
            } else {
                None
            }
        })
        .collect()
}

/// Signed area of `subject` inside the zone whose fan is `fan`: positive for a
/// counter-clockwise subject, negative for a clockwise one.
///
/// Sutherland-Hodgman against one half-plane keeps the subject's winding number inside the
/// half-plane and gives zero outside (the parts outside are folded onto the clip line), so
/// the signed area of a clip by a convex triangle is the subject's area inside it even when
/// the subject is concave; the zero-width bridges S-H leaves add no area. Summing over the
/// signed fan then handles a concave zone.
fn area_in_fan(subject: &[Point], fan: &[FanTri]) -> f64 {
    fan.iter()
        .map(|(tri, sign)| sign * signed_area(&clip_convex(subject, tri)))
        .sum()
}

/// Distance from `p` to segment `a`-`b` is within EPS.
fn on_segment(p: Point, a: Point, b: Point) -> bool {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len2 = dx * dx + dy * dy;
    let t = if len2 == 0.0 {
        0.0
    } else {
        (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len2).clamp(0.0, 1.0)
    };
    let (qx, qy) = (a.0 + t * dx, a.1 + t * dy);
    (p.0 - qx).hypot(p.1 - qy) <= EPS
}

/// Closed point in polygon: a point on the outline is inside.
fn inside_closed(p: Point, ring: &[Point]) -> bool {
    let n = ring.len();
    if (0..n).any(|i| on_segment(p, ring[i], ring[(i + 1) % n])) {
        return true;
    }
    let mut c = false;
    for i in 0..n {
        let (x1, y1) = ring[i];
        let (x2, y2) = ring[(i + 1) % n];
        if (y1 > p.1) != (y2 > p.1) && p.0 < (x2 - x1) * (p.1 - y1) / (y2 - y1) + x1 {
            c = !c;
        }
    }
    c
}

/// Sutherland-Hodgman: clips `subject` (any simple ring) to the convex counter-clockwise
/// ring `clip`. The result's area is the area of the intersection.
fn clip_convex(subject: &[Point], clip: &[Point]) -> Vec<Point> {
    let mut out = subject.to_vec();
    let n = clip.len();
    for i in 0..n {
        if out.is_empty() {
            break;
        }
        let (a, b) = (clip[i], clip[(i + 1) % n]);
        let input = std::mem::take(&mut out);
        let m = input.len();
        for j in 0..m {
            let cur = input[j];
            let prev = input[(j + m - 1) % m];
            let cur_in = cross(a, b, cur) >= 0.0;
            let prev_in = cross(a, b, prev) >= 0.0;
            if cur_in != prev_in {
                out.push(line_hit(prev, cur, a, b));
            }
            if cur_in {
                out.push(cur);
            }
        }
    }
    out
}

/// Intersection of segment p-q with the infinite line a-b (caller ensures they cross).
fn line_hit(p: Point, q: Point, a: Point, b: Point) -> Point {
    let dp = cross(a, b, p);
    let dq = cross(a, b, q);
    let t = dp / (dp - dq);
    (p.0 + t * (q.0 - p.0), p.1 + t * (q.1 - p.1))
}

/// Pushes onto `ts` every parameter along p-q (0 = p, 1 = q) where the segment meets the
/// zone edge a-b: the crossing point, or, when the two run along the same line, where the
/// shared stretch starts and ends.
fn segment_cuts(p: Point, q: Point, a: Point, b: Point, ts: &mut Vec<f64>) {
    let r = (q.0 - p.0, q.1 - p.1);
    let s = (b.0 - a.0, b.1 - a.1);
    let len2 = r.0 * r.0 + r.1 * r.1;
    if len2 == 0.0 {
        return;
    }
    let len = len2.sqrt();
    // Collinear: both ends of a-b within EPS of the line through p-q.
    if (cross(p, q, a) / len).abs() <= EPS && (cross(p, q, b) / len).abs() <= EPS {
        for e in [a, b] {
            let t = ((e.0 - p.0) * r.0 + (e.1 - p.1) * r.1) / len2;
            if t > 0.0 && t < 1.0 {
                ts.push(t);
            }
        }
        return;
    }
    let denom = r.0 * s.1 - r.1 * s.0;
    if denom == 0.0 {
        return;
    }
    let w = (a.0 - p.0, a.1 - p.1);
    let t = (w.0 * s.1 - w.1 * s.0) / denom;
    let u = (w.0 * r.1 - w.1 * r.0) / denom;
    let slack = EPS / s.0.hypot(s.1);
    if (0.0..=1.0).contains(&t) && (-slack..=1.0 + slack).contains(&u) {
        ts.push(t);
    }
}

/// A point inside a simple ring, for placing its label: the area centroid when that is
/// inside, otherwise the middle of the widest inside stretch of the horizontal line through
/// the centroid (the centroid of a U sits in its notch). `None` for a ring with fewer than 3
/// points, zero area or a coordinate that is not finite.
pub fn label_point(ring: &[Point]) -> Option<Point> {
    let n = ring.len();
    let a = signed_area(ring);
    if n < 3 || !finite_pts(ring) || a.abs() <= EPS {
        return None;
    }
    let (mut cx, mut cy) = (0.0, 0.0);
    for i in 0..n {
        let (p, q) = (ring[i], ring[(i + 1) % n]);
        let c = p.0 * q.1 - q.0 * p.1;
        cx += (p.0 + q.0) * c;
        cy += (p.1 + q.1) * c;
    }
    let c = (cx / (6.0 * a), cy / (6.0 * a));
    if inside_closed(c, ring) {
        return Some(c);
    }
    let mut xs: Vec<f64> = (0..n)
        .filter_map(|i| {
            let ((x1, y1), (x2, y2)) = (ring[i], ring[(i + 1) % n]);
            ((y1 > c.1) != (y2 > c.1)).then(|| x1 + (c.1 - y1) * (x2 - x1) / (y2 - y1))
        })
        .collect();
    xs.sort_by(f64::total_cmp);
    xs.chunks_exact(2)
        .max_by(|u, v| (u[1] - u[0]).total_cmp(&(v[1] - v[0])))
        .map(|w| ((w[0] + w[1]) / 2.0, c.1))
}

impl Zones {
    /// Validates zone outlines (OST-07-016, OST-07-023).
    ///
    /// A zone may be any simple polygon, convex or concave (L, U, and so on). Repeated
    /// points are dropped and rings are stored counter-clockwise. A ring that crosses or
    /// touches itself is [`ZoneError::SelfIntersecting`]. Zones that share an edge or a
    /// corner are fine; any overlap of positive area (nesting included) is an error.
    pub fn new(zones: Vec<Zone>) -> Result<Zones, ZoneError> {
        let mut out = Vec::with_capacity(zones.len());
        for (i, mut z) in zones.into_iter().enumerate() {
            if z.ring.len() < 3 {
                return Err(ZoneError::TooFewPoints(i));
            }
            if !finite_pts(&z.ring) {
                return Err(ZoneError::NotFinite(i));
            }
            z.ring = dedupe(&z.ring);
            let a = signed_area(&z.ring);
            if z.ring.len() < 3 || a.abs() <= EPS {
                return Err(ZoneError::ZeroArea(i));
            }
            if !is_simple(&z.ring) {
                return Err(ZoneError::SelfIntersecting(i));
            }
            if a < 0.0 {
                z.ring.reverse();
            }
            out.push(z);
        }
        let fans: Vec<Vec<FanTri>> = out.iter().map(|z| signed_fan(&z.ring)).collect();
        for i in 0..out.len() {
            for j in i + 1..out.len() {
                let common = area_in_fan(&out[i].ring, &fans[j]).abs();
                let smaller = signed_area(&out[i].ring).min(signed_area(&out[j].ring));
                // Round off from the fan grows with the zones' size, so the tolerance is
                // relative; a real overlap of 1e-9 of the smaller zone is far below any
                // drawing precision.
                if common > 1e-9 * smaller.max(1.0) {
                    return Err(ZoneError::Overlap(i, j));
                }
            }
        }
        Ok(Zones { zones: out, fans })
    }

    /// The validated zones, counter-clockwise.
    pub fn zones(&self) -> &[Zone] {
        &self.zones
    }

    fn sign(&self, i: usize) -> f64 {
        if self.zones[i].negative {
            -1.0
        } else {
            1.0
        }
    }

    /// First zone that holds `p`, outline included.
    fn zone_of(&self, p: Point) -> Option<usize> {
        self.zones.iter().position(|z| inside_closed(p, &z.ring))
    }

    /// Splits a polyline by length (OST-07-016, OST-07-024): a 20 ft wall half in each of
    /// two zones gives 10 ft to each. Each segment is cut wherever it meets any zone edge
    /// (crossings, plus the ends of any stretch running along an edge), the cuts are sorted,
    /// and every piece goes to the zone holding its midpoint, so a line that leaves and
    /// re-enters a concave zone through its notch is counted only where it is inside.
    ///
    /// Edge rule: a zone's outline is part of the zone, as for counts. A piece running along
    /// a zone edge belongs to that zone; along an edge two zones share it goes to the first
    /// of them, so no length is counted twice and none is lost.
    pub fn split_linear(&self, points: &[Point]) -> Result<ZoneSplit, ZoneError> {
        if points.len() < 2 || !finite_pts(points) {
            return Err(ZoneError::BadTakeoff);
        }
        let mut split = ZoneSplit {
            per_zone: vec![0.0; self.zones.len()],
            unzoned: 0.0,
        };
        for w in points.windows(2) {
            let (p, q) = (w[0], w[1]);
            let mut ts = vec![0.0, 1.0];
            for z in &self.zones {
                let n = z.ring.len();
                for k in 0..n {
                    segment_cuts(p, q, z.ring[k], z.ring[(k + 1) % n], &mut ts);
                }
            }
            ts.sort_by(f64::total_cmp);
            let seg_len = polyline_points(&[p, q]);
            for pair in ts.windows(2) {
                let piece = (pair[1] - pair[0]) * seg_len;
                if piece <= 0.0 {
                    continue;
                }
                let tm = (pair[0] + pair[1]) / 2.0;
                let mid = (p.0 + tm * (q.0 - p.0), p.1 + tm * (q.1 - p.1));
                match self.zone_of(mid) {
                    Some(i) => split.per_zone[i] += piece,
                    None => split.unzoned += piece,
                }
            }
        }
        for i in 0..self.zones.len() {
            split.per_zone[i] *= self.sign(i);
        }
        Ok(split)
    }

    /// Splits an area takeoff by area of intersection (OST-07-016; exact border math is open
    /// item U-08). The outer ring may be concave and the zone may be concave (see
    /// [`area_in_fan`]). Backouts are clipped the same way and subtracted. The Unassigned
    /// part is the net area minus what the zones took, since zones never overlap. Perimeter
    /// is split by [`Zones::split_perimeter`].
    pub fn split_area(
        &self,
        outer: &[Point],
        backouts: &[Vec<Point>],
    ) -> Result<ZoneSplit, ZoneError> {
        let rings = std::iter::once(outer).chain(backouts.iter().map(Vec::as_slice));
        for r in rings {
            if r.len() < 3 || !finite_pts(r) {
                return Err(ZoneError::BadTakeoff);
            }
        }
        let net =
            |f: &dyn Fn(&[Point]) -> f64| f(outer) - backouts.iter().map(|b| f(b)).sum::<f64>();
        let total = net(&|r| signed_area(r).abs());
        let mut split = ZoneSplit {
            per_zone: Vec::with_capacity(self.zones.len()),
            unzoned: 0.0,
        };
        let mut taken = 0.0;
        for fan in &self.fans {
            let a = net(&|r| area_in_fan(r, fan).abs());
            taken += a;
            split.per_zone.push(a);
        }
        // Clip round-off can leave a sliver; OST shows such a zero Unassigned row too
        // (OST-07-024), so tiny negatives are cleaned to zero.
        let rest = total - taken;
        split.unzoned = if rest.abs() <= 1e-9 * total.abs().max(1.0) {
            0.0
        } else {
            rest
        };
        for i in 0..self.zones.len() {
            split.per_zone[i] *= self.sign(i);
        }
        Ok(split)
    }

    /// Splits an area takeoff's perimeter by zone (OST-07-016 applied to the outline): each
    /// ring is closed and split as a polyline by [`Zones::split_linear`], so an outline edge
    /// running along a zone edge belongs to that zone and nothing is counted twice. Backout
    /// outlines add to the perimeter, as the plain Perimeter result does (OST-05-023); pass
    /// no backouts for the perimeter without them.
    pub fn split_perimeter(
        &self,
        outer: &[Point],
        backouts: &[Vec<Point>],
    ) -> Result<ZoneSplit, ZoneError> {
        let mut split = ZoneSplit {
            per_zone: vec![0.0; self.zones.len()],
            unzoned: 0.0,
        };
        for ring in std::iter::once(outer).chain(backouts.iter().map(Vec::as_slice)) {
            if ring.len() < 3 || !finite_pts(ring) {
                return Err(ZoneError::BadTakeoff);
            }
            let mut closed = ring.to_vec();
            closed.push(ring[0]);
            let s = self.split_linear(&closed)?;
            for (a, b) in split.per_zone.iter_mut().zip(&s.per_zone) {
                *a += b;
            }
            split.unzoned += s.unzoned;
        }
        Ok(split)
    }

    /// Zone of a count placed at `p` (OST-07-017). Point in polygon is even-odd ray casting,
    /// which holds for concave zones.
    ///
    /// OST assigns a count when at least 50 percent of its selection box is inside a zone.
    /// A count here is a point, so the rule becomes closed point in polygon: a point on the
    /// outline has exactly half of a small box inside, which meets "50% or more", so it
    /// belongs to the zone. On an edge two zones share it goes to the first zone listed.
    // shortcut: point only, no selection box; upgrade to box-overlap fraction when count
    // symbols with a real size are split by zone.
    pub fn assign_count(&self, p: Point) -> Result<CountZone, ZoneError> {
        if !finite_pts(&[p]) {
            return Err(ZoneError::BadTakeoff);
        }
        Ok(match self.zone_of(p) {
            Some(i) => CountZone::Zone(i),
            None => CountZone::Unzoned,
        })
    }

    /// Splits a number of counts placed at `points` (each worth 1), negative zones negated.
    pub fn split_counts(&self, points: &[Point]) -> Result<ZoneSplit, ZoneError> {
        let mut split = ZoneSplit {
            per_zone: vec![0.0; self.zones.len()],
            unzoned: 0.0,
        };
        for &p in points {
            match self.assign_count(p)? {
                CountZone::Zone(i) => split.per_zone[i] += self.sign(i),
                CountZone::Unzoned => split.unzoned += 1.0,
            }
        }
        Ok(split)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<Point> {
        vec![(x0, y0), (x1, y0), (x1, y1), (x0, y1)]
    }

    fn zone(ring: Vec<Point>) -> Zone {
        Zone {
            ring,
            negative: false,
        }
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    /// Two zones sharing the edge x = 10.
    fn two() -> Zones {
        Zones::new(vec![
            zone(rect(0.0, 0.0, 10.0, 10.0)),
            zone(rect(10.0, 0.0, 20.0, 10.0)),
        ])
        .unwrap()
    }

    /// OST-07-024: a 20 ft wall half in each zone reports 10 ft per zone.
    #[test]
    fn wall_across_two_zones_splits_by_length() {
        let s = two().split_linear(&[(0.0, 5.0), (20.0, 5.0)]).unwrap();
        assert!(close(s.per_zone[0], 10.0));
        assert!(close(s.per_zone[1], 10.0));
        assert!(close(s.unzoned, 0.0));
    }

    /// OST-07-016, OST-07-020: a line crossing a zone edge; the outside part is Unassigned.
    #[test]
    fn line_crossing_zone_edge() {
        let z = Zones::new(vec![zone(rect(0.0, 0.0, 10.0, 10.0))]).unwrap();
        // From inside (5,5) out through x = 10, then a leg fully outside.
        let s = z
            .split_linear(&[(5.0, 5.0), (15.0, 5.0), (15.0, 20.0)])
            .unwrap();
        assert!(close(s.per_zone[0], 5.0));
        assert!(close(s.unzoned, 5.0 + 15.0));
        // Diagonal through the zone.
        let d = z.split_linear(&[(-5.0, -5.0), (15.0, 15.0)]).unwrap();
        let full = 20.0 * 2f64.sqrt();
        assert!(close(d.per_zone[0], full / 2.0));
        assert!(close(d.unzoned, full / 2.0));
    }

    /// OST-07-016: a line along an edge two zones share is counted once, in the first zone.
    #[test]
    fn line_on_shared_edge_counted_once() {
        let s = two().split_linear(&[(10.0, 0.0), (10.0, 10.0)]).unwrap();
        assert!(close(s.per_zone[0], 10.0));
        assert!(close(s.per_zone[1], 0.0));
        assert!(close(s.unzoned, 0.0));
    }

    /// OST-07-016, U-08: an area half inside a zone.
    #[test]
    fn area_half_inside() {
        let z = Zones::new(vec![zone(rect(0.0, 0.0, 10.0, 10.0))]).unwrap();
        let s = z.split_area(&rect(5.0, 0.0, 15.0, 10.0), &[]).unwrap();
        assert!(close(s.per_zone[0], 50.0));
        assert!(close(s.unzoned, 50.0));
    }

    /// OST-07-016, U-08: an area spanning two zones, with a backout in one of them.
    #[test]
    fn area_with_backout_across_two_zones() {
        let backout = rect(6.0, 2.0, 8.0, 4.0);
        let s = two()
            .split_area(&rect(5.0, 0.0, 25.0, 10.0), &[backout])
            .unwrap();
        // Zone 0 holds 5 x 10 of the area and the whole 2 x 2 backout.
        assert!(close(s.per_zone[0], 50.0 - 4.0));
        assert!(close(s.per_zone[1], 100.0));
        assert!(close(s.unzoned, 50.0));
    }

    /// OST-07-016: a concave area (L shape) clipped by a convex zone.
    #[test]
    fn concave_area_in_convex_zone() {
        let z = Zones::new(vec![zone(rect(0.0, 0.0, 10.0, 10.0))]).unwrap();
        let l = vec![
            (0.0, 0.0),
            (20.0, 0.0),
            (20.0, 5.0),
            (5.0, 5.0),
            (5.0, 20.0),
            (0.0, 20.0),
        ];
        let s = z.split_area(&l, &[]).unwrap();
        // Inside the zone: 10 x 5 strip plus 5 x 5 above it.
        assert!(close(s.per_zone[0], 75.0));
        assert!(close(s.unzoned, 175.0 - 75.0));
    }

    /// OST-07-017: a count on the outline is in the zone (half its box is inside);
    /// on a shared edge it goes to the first zone listed.
    #[test]
    fn count_on_boundary() {
        let z = two();
        assert_eq!(z.assign_count((5.0, 5.0)).unwrap(), CountZone::Zone(0));
        assert_eq!(z.assign_count((15.0, 5.0)).unwrap(), CountZone::Zone(1));
        assert_eq!(z.assign_count((0.0, 5.0)).unwrap(), CountZone::Zone(0));
        assert_eq!(z.assign_count((10.0, 5.0)).unwrap(), CountZone::Zone(0));
        assert_eq!(z.assign_count((20.0, 10.0)).unwrap(), CountZone::Zone(1));
        assert_eq!(z.assign_count((30.0, 5.0)).unwrap(), CountZone::Unzoned);
        let s = z
            .split_counts(&[(1.0, 1.0), (11.0, 1.0), (50.0, 50.0)])
            .unwrap();
        assert_eq!(s.per_zone, vec![1.0, 1.0]);
        assert_eq!(s.unzoned, 1.0);
    }

    /// OST-07-018: a negative zone reports its contents as negative.
    #[test]
    fn negative_zone_negates() {
        let z = Zones::new(vec![Zone {
            ring: rect(0.0, 0.0, 10.0, 10.0),
            negative: true,
        }])
        .unwrap();
        let s = z.split_linear(&[(0.0, 5.0), (20.0, 5.0)]).unwrap();
        assert!(close(s.per_zone[0], -10.0));
        assert!(close(s.unzoned, 10.0));
        assert_eq!(z.split_counts(&[(1.0, 1.0)]).unwrap().per_zone, vec![-1.0]);
    }

    /// OST-07-016, OST-07-023: overlapping or nested zones are rejected; touching is fine.
    #[test]
    fn overlapping_zones_rejected() {
        assert_eq!(
            Zones::new(vec![
                zone(rect(0.0, 0.0, 10.0, 10.0)),
                zone(rect(5.0, 5.0, 15.0, 15.0))
            ]),
            Err(ZoneError::Overlap(0, 1))
        );
        assert_eq!(
            Zones::new(vec![
                zone(rect(0.0, 0.0, 10.0, 10.0)),
                zone(rect(2.0, 2.0, 4.0, 4.0))
            ]),
            Err(ZoneError::Overlap(0, 1))
        );
        // Clockwise ring is accepted and touches at a corner only.
        let cw: Vec<Point> = rect(10.0, 10.0, 20.0, 20.0).into_iter().rev().collect();
        assert!(Zones::new(vec![zone(rect(0.0, 0.0, 10.0, 10.0)), zone(cw)]).is_ok());
    }

    /// OST-07-016 on the outline: a 20 x 10 room half in each of two zones splits its 60
    /// perimeter 30 and 30; the shared edge is not counted twice; a backout inside the left
    /// zone adds its 8 there; a negative zone reports its part negative (OST-07-018).
    #[test]
    fn perimeter_splits_by_zone() {
        let zs = Zones::new(vec![
            zone(rect(0.0, 0.0, 10.0, 10.0)),
            zone(rect(10.0, 0.0, 20.0, 10.0)),
        ])
        .unwrap();
        let room = rect(0.0, 0.0, 20.0, 10.0);
        let s = zs.split_perimeter(&room, &[]).unwrap();
        assert!((s.per_zone[0] - 30.0).abs() < 1e-9 && (s.per_zone[1] - 30.0).abs() < 1e-9);
        assert!(s.unzoned.abs() < 1e-9);
        let s = zs
            .split_perimeter(&room, &[rect(2.0, 2.0, 4.0, 4.0)])
            .unwrap();
        assert!((s.per_zone[0] - 38.0).abs() < 1e-9);
        // Half outside: a room from x -10 to 10 leaves 30 Unassigned.
        let s = zs
            .split_perimeter(&rect(-10.0, 0.0, 10.0, 10.0), &[])
            .unwrap();
        assert!((s.per_zone[0] - 30.0).abs() < 1e-9 && (s.unzoned - 30.0).abs() < 1e-9);
        let neg = Zones::new(vec![Zone {
            ring: rect(0.0, 0.0, 10.0, 10.0),
            negative: true,
        }])
        .unwrap();
        let s = neg.split_perimeter(&room, &[]).unwrap();
        assert!((s.per_zone[0] + 30.0).abs() < 1e-9 && (s.unzoned - 30.0).abs() < 1e-9);
        assert_eq!(
            zs.split_perimeter(&[(0.0, 0.0), (1.0, 0.0)], &[]),
            Err(ZoneError::BadTakeoff)
        );
    }

    /// No ledger ID yet: bad zones and bad takeoff are errors, never panics.
    #[test]
    fn bad_input_is_an_error() {
        assert_eq!(
            Zones::new(vec![zone(vec![(0.0, 0.0), (1.0, 1.0)])]),
            Err(ZoneError::TooFewPoints(0))
        );
        assert_eq!(
            Zones::new(vec![zone(vec![(0.0, 0.0), (f64::NAN, 1.0), (1.0, 0.0)])]),
            Err(ZoneError::NotFinite(0))
        );
        assert_eq!(
            Zones::new(vec![zone(vec![(0.0, 0.0), (1.0, 1.0), (2.0, 2.0)])]),
            Err(ZoneError::ZeroArea(0))
        );
        let l = vec![
            (0.0, 0.0),
            (20.0, 0.0),
            (20.0, 5.0),
            (5.0, 5.0),
            (5.0, 20.0),
            (0.0, 20.0),
        ];
        assert!(
            Zones::new(vec![zone(l)]).is_ok(),
            "concave zones are allowed"
        );
        // Crossing ring: the last edge cuts through the first.
        let crossing = vec![
            (0.0, 0.0),
            (10.0, 0.0),
            (10.0, 10.0),
            (0.0, 10.0),
            (5.0, -5.0),
        ];
        assert_eq!(
            Zones::new(vec![zone(crossing)]),
            Err(ZoneError::SelfIntersecting(0))
        );
        let z = two();
        assert_eq!(z.split_linear(&[(0.0, 0.0)]), Err(ZoneError::BadTakeoff));
        assert_eq!(
            z.split_linear(&[(0.0, 0.0), (f64::INFINITY, 0.0)]),
            Err(ZoneError::BadTakeoff)
        );
        assert_eq!(
            z.split_area(&[(0.0, 0.0), (1.0, 0.0)], &[]),
            Err(ZoneError::BadTakeoff)
        );
        assert_eq!(z.assign_count((f64::NAN, 0.0)), Err(ZoneError::BadTakeoff));
    }

    fn l_zone() -> Vec<Point> {
        vec![
            (0.0, 0.0),
            (20.0, 0.0),
            (20.0, 10.0),
            (10.0, 10.0),
            (10.0, 20.0),
            (0.0, 20.0),
        ]
    }

    /// The square that fills the L's notch, so the two tile the 20 x 20 square.
    fn notch() -> Vec<Point> {
        rect(10.0, 10.0, 20.0, 20.0)
    }

    /// U opening upward: a 30 x 5 base with two 10 wide arms up to y = 20.
    fn u_zone() -> Vec<Point> {
        vec![
            (0.0, 0.0),
            (30.0, 0.0),
            (30.0, 20.0),
            (20.0, 20.0),
            (20.0, 5.0),
            (10.0, 5.0),
            (10.0, 20.0),
            (0.0, 20.0),
        ]
    }

    /// OST-07-016: an L-shaped zone and the square in its notch split area, length and
    /// counts, and the parts add up to the unsplit totals.
    #[test]
    fn l_shaped_zone_splits() {
        let z = Zones::new(vec![zone(l_zone()), zone(notch())]).unwrap();
        let s = z.split_area(&rect(5.0, 5.0, 15.0, 15.0), &[]).unwrap();
        assert!(close(s.per_zone[0], 75.0), "{s:?}");
        assert!(close(s.per_zone[1], 25.0), "{s:?}");
        assert!(close(s.unzoned, 0.0));
        // Wall from (5,15) to (25,15): 5 in the L's leg, 10 in the notch zone, 5 outside.
        let w = z.split_linear(&[(5.0, 15.0), (25.0, 15.0)]).unwrap();
        assert!(close(w.per_zone[0], 5.0), "{w:?}");
        assert!(close(w.per_zone[1], 10.0), "{w:?}");
        assert!(close(w.unzoned, 5.0));
        assert_eq!(z.assign_count((15.0, 5.0)).unwrap(), CountZone::Zone(0));
        assert_eq!(z.assign_count((15.0, 15.0)).unwrap(), CountZone::Zone(1));
        assert_eq!(z.assign_count((5.0, 15.0)).unwrap(), CountZone::Zone(0));
        // The notch corner is on both outlines; it goes to the first zone listed.
        assert_eq!(z.assign_count((10.0, 10.0)).unwrap(), CountZone::Zone(0));
        // With the notch zone gone, the notch is outside the L.
        let l = Zones::new(vec![zone(l_zone())]).unwrap();
        assert_eq!(l.assign_count((15.0, 15.0)).unwrap(), CountZone::Unzoned);
        let s = l.split_area(&rect(5.0, 5.0, 15.0, 15.0), &[]).unwrap();
        assert!(close(s.per_zone[0], 75.0));
        assert!(close(s.unzoned, 25.0));
    }

    /// OST-07-016, OST-07-020: a wall and an area crossing the notch of a U-shaped zone are
    /// counted only where they are inside the arms and base.
    #[test]
    fn takeoff_crossing_u_notch() {
        let z = Zones::new(vec![zone(u_zone())]).unwrap();
        let w = z.split_linear(&[(-5.0, 10.0), (35.0, 10.0)]).unwrap();
        assert!(close(w.per_zone[0], 20.0), "{w:?}");
        assert!(close(w.unzoned, 20.0));
        // A clockwise subject gives the same result.
        let sub: Vec<Point> = rect(5.0, 0.0, 25.0, 15.0).into_iter().rev().collect();
        let s = z.split_area(&sub, &[]).unwrap();
        // Base 20 x 5 = 100, left arm 5 x 10 = 50, right arm 5 x 10 = 50.
        assert!(close(s.per_zone[0], 200.0), "{s:?}");
        assert!(close(s.unzoned, 100.0));
        // A concave subject with a backout in the notch: the backout is outside the zone.
        let backout = rect(12.0, 8.0, 18.0, 12.0);
        let s = z.split_area(&l_zone(), &[backout]).unwrap();
        let total = 300.0 - 24.0;
        assert!(close(s.per_zone[0] + s.unzoned, total), "{s:?}");
        // L inside U: base 20 x 5 = 100, left arm 10 x 15 = 150, right arm 0 (the L's
        // bottom bar stops at y = 10 and x = 20, the right arm starts at x = 20).
        assert!(close(s.per_zone[0], 250.0), "{s:?}");
    }

    /// Edge rule for linear: a wall running along a concave zone's notch edge belongs to
    /// that zone; with the notch zone also present it goes to the first zone listed.
    #[test]
    fn line_along_notch_edge() {
        let l = Zones::new(vec![zone(l_zone())]).unwrap();
        // (0,10) to (20,10): 10 inside the L, then 10 along its notch edge y = 10.
        let s = l.split_linear(&[(0.0, 10.0), (20.0, 10.0)]).unwrap();
        assert!(close(s.per_zone[0], 20.0), "{s:?}");
        // Along a longer line that only partly runs on the edge: the edge stretch is cut
        // out exactly, the rest is outside.
        let s = l.split_linear(&[(10.0, 10.0), (30.0, 10.0)]).unwrap();
        assert!(close(s.per_zone[0], 10.0), "{s:?}");
        assert!(close(s.unzoned, 10.0), "{s:?}");
        let two = Zones::new(vec![zone(notch()), zone(l_zone())]).unwrap();
        let s = two.split_linear(&[(10.0, 10.0), (30.0, 10.0)]).unwrap();
        assert!(close(s.per_zone[0], 10.0), "{s:?}");
        assert!(close(s.per_zone[1], 0.0), "{s:?}");
        assert!(close(s.unzoned, 10.0), "{s:?}");
    }

    /// OST-07-016, OST-07-023: concave zones that overlap or nest are refused; ones that
    /// only interlock or touch are fine even though their bounding boxes overlap.
    #[test]
    fn overlapping_concave_zones_rejected() {
        // Square poking into the L's corner.
        assert_eq!(
            Zones::new(vec![zone(l_zone()), zone(rect(8.0, 8.0, 18.0, 18.0))]),
            Err(ZoneError::Overlap(0, 1))
        );
        // Square nested inside the U's base.
        assert_eq!(
            Zones::new(vec![zone(rect(1.0, 1.0, 3.0, 3.0)), zone(u_zone())]),
            Err(ZoneError::Overlap(0, 1))
        );
        // Two U shapes, one upside down, interlocking with an overlap in the arms.
        let flipped: Vec<Point> = u_zone()
            .into_iter()
            .map(|(x, y)| (x + 15.0, 24.0 - y))
            .collect();
        assert_eq!(
            Zones::new(vec![zone(u_zone()), zone(flipped)]),
            Err(ZoneError::Overlap(0, 1))
        );
        // A block sitting in the U's notch without touching, and one filling it exactly.
        assert!(Zones::new(vec![zone(u_zone()), zone(rect(12.0, 8.0, 18.0, 25.0))]).is_ok());
        assert!(Zones::new(vec![zone(u_zone()), zone(rect(10.0, 5.0, 20.0, 20.0))]).is_ok());
        assert!(Zones::new(vec![zone(l_zone()), zone(notch())]).is_ok());
    }

    /// No ledger ID: rings that cross, touch or fold back on themselves are refused;
    /// repeated points and straight-through corners are fine.
    #[test]
    fn self_intersecting_zone_is_an_error() {
        let bad = [
            // Bow tie with unequal lobes (non-zero signed area).
            vec![(0.0, 0.0), (10.0, 10.0), (10.0, 0.0), (0.0, 20.0)],
            // A corner touching a far edge (pinched).
            vec![
                (0.0, 0.0),
                (10.0, 0.0),
                (10.0, 10.0),
                (5.0, 0.0),
                (0.0, 10.0),
            ],
            // An edge doubling back along its neighbour.
            vec![(0.0, 0.0), (10.0, 0.0), (5.0, 0.0), (5.0, 5.0)],
        ];
        for ring in bad {
            assert_eq!(
                Zones::new(vec![zone(rect(50.0, 50.0, 60.0, 60.0)), zone(ring.clone())]),
                Err(ZoneError::SelfIntersecting(1)),
                "{ring:?}"
            );
        }
        let ok = vec![
            (0.0, 0.0),
            (0.0, 0.0),
            (5.0, 0.0),
            (10.0, 0.0),
            (10.0, 10.0),
            (0.0, 10.0),
            (0.0, 0.0),
        ];
        let z = Zones::new(vec![zone(ok)]).unwrap();
        assert_eq!(z.zones()[0].ring.len(), 5);
        let s = z.split_area(&rect(0.0, 0.0, 10.0, 10.0), &[]).unwrap();
        assert!(close(s.per_zone[0], 100.0));
    }

    /// Small fixed-seed generator so the property test needs no extra crate.
    struct Lcg(u64);

    impl Lcg {
        fn next(&mut self) -> f64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (self.0 >> 11) as f64 / (1u64 << 53) as f64
        }
        fn range(&mut self, lo: f64, hi: f64) -> f64 {
            lo + (hi - lo) * self.next()
        }
    }

    /// A random star-shaped (usually concave) ring around `c`, radii in [r0, r1]. Angles are
    /// jittered steps of at most 1.6 / n of a turn, so `c` stays well inside.
    fn star(rng: &mut Lcg, c: Point, r0: f64, r1: f64) -> Vec<Point> {
        let n = 5 + (rng.next() * 8.0) as usize;
        let step = std::f64::consts::TAU / n as f64;
        (0..n)
            .map(|k| {
                let a = (k as f64 + rng.range(0.0, 0.8)) * step;
                let r = rng.range(r0, r1);
                (c.0 + r * a.cos(), c.1 + r * a.sin())
            })
            .collect()
    }

    /// No ledger ID: property test. A 100 x 60 rectangle is cut into 4 concave zones by
    /// random zigzag boundaries. For random concave takeoffs (some with backouts, some
    /// partly outside), the zones' shares plus Unassigned equal the unsplit total, and the
    /// zones' shares equal the part inside the rectangle (clipped as a single convex zone).
    #[test]
    fn random_partition_sums_to_total() {
        let mut rng = Lcg(0x5eed_2026_1217);
        for _round in 0..20 {
            // Boundaries 0..=4: outer ones straight, inner ones zigzag in a band of +-8
            // around x = 25 i, with 4 to 9 random heights.
            let mut bounds: Vec<Vec<Point>> = Vec::new();
            for i in 0..=4 {
                let cx = 25.0 * i as f64;
                if i == 0 || i == 4 {
                    bounds.push(vec![(cx, 0.0), (cx, 60.0)]);
                    continue;
                }
                let m = 4 + (rng.next() * 6.0) as usize;
                let mut ys: Vec<f64> = (0..m).map(|_| rng.range(1.0, 59.0)).collect();
                ys.sort_by(f64::total_cmp);
                let mut b = vec![(rng.range(cx - 8.0, cx + 8.0), 0.0)];
                b.extend(ys.into_iter().map(|y| (rng.range(cx - 8.0, cx + 8.0), y)));
                b.push((rng.range(cx - 8.0, cx + 8.0), 60.0));
                bounds.push(b);
            }
            let zs: Vec<Zone> = (0..4)
                .map(|i| {
                    let mut ring = bounds[i + 1].clone();
                    ring.extend(bounds[i].iter().rev());
                    Zone {
                        ring,
                        negative: false,
                    }
                })
                .collect();
            let zones = Zones::new(zs).expect("zigzag partition is valid");
            let frame = Zones::new(vec![zone(rect(0.0, 0.0, 100.0, 60.0))]).unwrap();
            for _ in 0..10 {
                let c = (rng.range(-10.0, 110.0), rng.range(-10.0, 70.0));
                let outer = star(&mut rng, c, 5.0, 30.0);
                let backouts = if rng.next() < 0.5 {
                    vec![rect(c.0 - 1.5, c.1 - 1.5, c.0 + 1.5, c.1 + 1.5)]
                } else {
                    vec![]
                };
                let s = zones.split_area(&outer, &backouts).unwrap();
                let f = frame.split_area(&outer, &backouts).unwrap();
                let total = f.per_zone[0] + f.unzoned;
                let tol = 1e-8 * total.max(1.0);
                let zoned: f64 = s.per_zone.iter().sum();
                assert!(s.per_zone.iter().all(|&a| a >= -tol), "{s:?}");
                assert!((zoned + s.unzoned - total).abs() <= tol, "{s:?} {f:?}");
                assert!((zoned - f.per_zone[0]).abs() <= tol, "{s:?} {f:?}");

                let line: Vec<Point> = (0..4)
                    .map(|_| (rng.range(-10.0, 110.0), rng.range(-10.0, 70.0)))
                    .collect();
                let s = zones.split_linear(&line).unwrap();
                let f = frame.split_linear(&line).unwrap();
                let len = polyline_points(&line);
                let zoned: f64 = s.per_zone.iter().sum();
                assert!((zoned + s.unzoned - len).abs() <= 1e-8 * len, "{s:?}");
                assert!((zoned - f.per_zone[0]).abs() <= 1e-8 * len, "{s:?} {f:?}");

                let p = (rng.range(0.5, 99.5), rng.range(0.5, 59.5));
                assert_ne!(zones.assign_count(p).unwrap(), CountZone::Unzoned);
            }
        }
    }

    /// OST-07-015: a zone's label sits inside it, also for a U whose centroid is in the notch.
    #[test]
    fn label_point_is_inside() {
        assert_eq!(label_point(&rect(0.0, 0.0, 10.0, 4.0)), Some((5.0, 2.0)));
        let p = label_point(&u_zone()).unwrap();
        assert!(inside_closed(p, &u_zone()), "{p:?}");
        assert!(close(p.0, 5.0) || close(p.0, 25.0), "{p:?}");
        let cw: Vec<Point> = l_zone().into_iter().rev().collect();
        assert!(inside_closed(label_point(&cw).unwrap(), &l_zone()));
        assert_eq!(label_point(&[(0.0, 0.0), (1.0, 1.0)]), None);
        assert_eq!(label_point(&[(0.0, 0.0), (1.0, 1.0), (2.0, 2.0)]), None);
        assert_eq!(
            label_point(&[(0.0, 0.0), (f64::NAN, 1.0), (2.0, 0.0)]),
            None
        );
    }

    /// OST-07-020: with no zones everything is Unassigned.
    #[test]
    fn no_zones_all_unzoned() {
        let z = Zones::new(vec![]).unwrap();
        let s = z.split_linear(&[(0.0, 0.0), (3.0, 4.0)]).unwrap();
        assert!(s.per_zone.is_empty());
        assert!(close(s.unzoned, 5.0));
        assert!(close(
            z.split_area(&rect(0.0, 0.0, 2.0, 3.0), &[])
                .unwrap()
                .unzoned,
            6.0
        ));
    }
}
