//! Zones: polygons on a page that split takeoff for the Summary tab (OST-07-015 to
//! OST-07-024).
//!
//! Zones may touch but may not overlap or nest (OST-07-016, OST-07-023). Linear and area
//! takeoff is split geometrically, each part going to exactly one zone (OST-07-016,
//! OST-07-024); counts go whole to one zone (OST-07-017). Parts outside every zone are
//! Unassigned (OST-07-020). A negative zone reports what lies inside it as negative
//! (OST-07-018).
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
    /// See the shortcut note on [`Zones::new`].
    #[error("zone {0} is concave; only convex zones are supported")]
    Concave(usize),
    /// OST-07-016: zones may touch but not overlap or nest.
    #[error("zones {0} and {1} overlap")]
    Overlap(usize, usize),
    #[error("takeoff has too few points or a coordinate that is not finite")]
    BadTakeoff,
}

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

/// Convex test: every turn has the sign of the ring's orientation (collinear turns allowed).
fn is_convex(ring: &[Point], orientation: f64) -> bool {
    let n = ring.len();
    (0..n).all(|i| {
        let c = cross(ring[i], ring[(i + 1) % n], ring[(i + 2) % n]);
        c * orientation >= -EPS
    })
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

/// Parameter t in (0, 1) where segment p-q properly crosses segment a-b, if any.
fn segment_cross_t(p: Point, q: Point, a: Point, b: Point) -> Option<f64> {
    let r = (q.0 - p.0, q.1 - p.1);
    let s = (b.0 - a.0, b.1 - a.1);
    let denom = r.0 * s.1 - r.1 * s.0;
    if denom == 0.0 {
        return None;
    }
    let w = (a.0 - p.0, a.1 - p.1);
    let t = (w.0 * s.1 - w.1 * s.0) / denom;
    let u = (w.0 * r.1 - w.1 * r.0) / denom;
    if (0.0..=1.0).contains(&t) && (-EPS..=1.0 + EPS).contains(&u) {
        Some(t)
    } else {
        None
    }
}

impl Zones {
    /// Validates zone outlines (OST-07-016, OST-07-023).
    ///
    /// Rings are stored counter-clockwise. Zones that share an edge are fine; any overlap of
    /// positive area is an error.
    // shortcut: convex zones only (Sutherland-Hodgman clipping and the overlap check need a
    // convex clip ring); concave zones return ZoneError::Concave. Upgrade to general polygon
    // clipping (Weiler-Atherton or Greiner-Hormann) when an L-shaped zone shows up in a job.
    pub fn new(zones: Vec<Zone>) -> Result<Zones, ZoneError> {
        let mut out = Vec::with_capacity(zones.len());
        for (i, mut z) in zones.into_iter().enumerate() {
            if z.ring.len() < 3 {
                return Err(ZoneError::TooFewPoints(i));
            }
            if !finite_pts(&z.ring) {
                return Err(ZoneError::NotFinite(i));
            }
            let a = signed_area(&z.ring);
            if a.abs() <= EPS {
                return Err(ZoneError::ZeroArea(i));
            }
            if a < 0.0 {
                z.ring.reverse();
            }
            if !is_convex(&z.ring, 1.0) {
                return Err(ZoneError::Concave(i));
            }
            out.push(z);
        }
        for i in 0..out.len() {
            for j in i + 1..out.len() {
                let common = signed_area(&clip_convex(&out[i].ring, &out[j].ring)).abs();
                let smaller = signed_area(&out[i].ring).min(signed_area(&out[j].ring));
                if common > 1e-9 * smaller.max(1.0) {
                    return Err(ZoneError::Overlap(i, j));
                }
            }
        }
        Ok(Zones { zones: out })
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
    /// two zones gives 10 ft to each. Each segment is cut where it crosses any zone edge and
    /// every piece goes to the zone holding its midpoint. A piece running along an edge two
    /// zones share goes to the first of them, so no length is counted twice.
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
                    let (a, b) = (z.ring[k], z.ring[(k + 1) % n]);
                    if let Some(t) = segment_cross_t(p, q, a, b) {
                        ts.push(t);
                    }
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
    /// item U-08). Backouts are clipped the same way and subtracted. The Unassigned part is
    /// the net area minus what the zones took, since zones never overlap.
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
        for z in &self.zones {
            let a = net(&|r| signed_area(&clip_convex(r, &z.ring)).abs());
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

    /// Zone of a count placed at `p` (OST-07-017).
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
        assert_eq!(Zones::new(vec![zone(l)]), Err(ZoneError::Concave(0)));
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
