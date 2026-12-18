//! Snap angle while drawing takeoff (OST-06-072, OST-06-087, OST-19-006).
//!
//! While a linear or area takeoff is drawn, the next segment is turned to the nearest
//! multiple of the snap angle, measured from the page's horizontal axis, and keeps the
//! length the user drew. A snap angle of 0 means free drawing (OST-19-006). The default for
//! the mouse is 15 degrees with Shift up and 0 (free) with Shift held, so holding Shift
//! turns snapping off (OST-06-072, OST-19-006). Rotate Takeoff uses the same option
//! (OST-09-035); that tool is not built yet.
//!
//! The math does not care which way the y axis points: page space in the app is y-down,
//! and multiples of the increment are symmetric about both axes, so the snapped direction
//! is the same either way.

use crate::model::Point;

/// Default snap angle for the mouse with Shift up, in degrees (OST-06-072, OST-19-006).
pub const DEFAULT_SNAP_DEGREES: f64 = 15.0;

/// Default snap angle for the mouse with Shift held: 0, free drawing (OST-19-006).
pub const DEFAULT_SHIFT_SNAP_DEGREES: f64 = 0.0;

/// Largest accepted snap angle, in degrees. no ledger ID yet: the guide gives 90 as an
/// example (only 0, 90, 180 and 270) but no upper bound, so we accept up to a full turn.
pub const MAX_SNAP_DEGREES: f64 = 360.0;

#[derive(Debug, Clone, Copy, PartialEq, thiserror::Error)]
pub enum SnapError {
    #[error("snap angle must be a number from 0 to 360 degrees, got {0}")]
    BadIncrement(f64),
}

/// Checks a snap angle option value: finite, from 0 (free) to `MAX_SNAP_DEGREES`
/// (OST-19-006).
pub fn validate_increment(degrees: f64) -> Result<f64, SnapError> {
    if degrees.is_finite() && (0.0..=MAX_SNAP_DEGREES).contains(&degrees) {
        Ok(degrees)
    } else {
        Err(SnapError::BadIncrement(degrees))
    }
}

/// Returns `to` turned about `from` to the nearest multiple of `increment_degrees`, keeping
/// the distance from `from` (OST-06-072, OST-06-087, OST-19-006). An increment of 0, or a
/// zero-length segment, returns `to` unchanged. A direction exactly halfway between two
/// multiples goes to the one further from 0 degrees.
///
/// Directions on the axes (0, 90, 180, 270) come out exact, so a snapped horizontal or
/// vertical wall has no stray 1e-16 offset.
pub fn snap_point(from: Point, to: Point, increment_degrees: f64) -> Result<Point, SnapError> {
    let inc = validate_increment(increment_degrees)?;
    let (dx, dy) = (to.x - from.x, to.y - from.y);
    let len = dx.hypot(dy);
    if inc == 0.0 || len == 0.0 || !len.is_finite() {
        return Ok(to);
    }
    let angle = dy.atan2(dx).to_degrees();
    let snapped = ((angle / inc).round() * inc).rem_euclid(360.0);
    let (cos, sin) = if snapped % 90.0 == 0.0 {
        match (snapped / 90.0) as u8 {
            0 | 4 => (1.0, 0.0),
            1 => (0.0, 1.0),
            2 => (-1.0, 0.0),
            _ => (0.0, -1.0),
        }
    } else {
        let r = snapped.to_radians();
        (r.cos(), r.sin())
    };
    Ok(Point {
        x: from.x + len * cos,
        y: from.y + len * sin,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pt(x: f64, y: f64) -> Point {
        Point { x, y }
    }

    /// A point `len` away from `from` at `deg` degrees.
    fn polar(from: Point, len: f64, deg: f64) -> Point {
        let r = deg.to_radians();
        pt(from.x + len * r.cos(), from.y + len * r.sin())
    }

    fn near(a: Point, b: Point) -> bool {
        (a.x - b.x).abs() < 1e-9 && (a.y - b.y).abs() < 1e-9
    }

    const O: Point = Point { x: 10.0, y: 20.0 };

    // OST-06-072, OST-19-006: default 15 degree snap.
    #[test]
    fn zero_degrees_stays_exact() {
        let p = snap_point(O, polar(O, 100.0, 0.0), 15.0).unwrap();
        assert_eq!(p, pt(110.0, 20.0));
    }

    // OST-06-072: 7 degrees is nearer 0 than 15.
    #[test]
    fn seven_degrees_snaps_to_zero_keeping_length() {
        let p = snap_point(O, polar(O, 100.0, 7.0), 15.0).unwrap();
        assert_eq!(p, pt(110.0, 20.0));
    }

    // OST-06-072: 8 degrees is nearer 15 than 0.
    #[test]
    fn eight_degrees_snaps_to_fifteen() {
        let p = snap_point(O, polar(O, 100.0, 8.0), 15.0).unwrap();
        assert!(near(p, polar(O, 100.0, 15.0)));
    }

    // OST-06-072: 352 is 7 from 345 and 8 from 360, so it goes to 345; 353 wraps to 0.
    #[test]
    fn near_full_turn_snaps_across_the_wrap() {
        let p = snap_point(O, polar(O, 50.0, 352.0), 15.0).unwrap();
        assert!(near(p, polar(O, 50.0, 345.0)));
        let p = snap_point(O, polar(O, 50.0, 353.0), 15.0).unwrap();
        assert_eq!(p, pt(60.0, 20.0));
    }

    // OST-06-072: 180 is a multiple and comes out exact.
    #[test]
    fn one_eighty_stays_exact() {
        let p = snap_point(O, polar(O, 40.0, 180.0), 15.0).unwrap();
        assert_eq!(p, pt(-30.0, 20.0));
        let p = snap_point(O, polar(O, 40.0, 268.0), 15.0).unwrap();
        assert_eq!(p, pt(10.0, -20.0));
    }

    // OST-06-087: area polygons use the same snap; length is kept.
    #[test]
    fn length_is_kept() {
        let to = polar(O, 123.456, 41.0);
        let p = snap_point(O, to, 15.0).unwrap();
        assert!(((p.x - O.x).hypot(p.y - O.y) - 123.456).abs() < 1e-9);
        assert!(near(p, polar(O, 123.456, 45.0)));
    }

    // OST-19-006: 0 means free, so the point is not moved (Shift held by default).
    #[test]
    fn zero_increment_is_free() {
        let to = polar(O, 10.0, 7.0);
        assert_eq!(snap_point(O, to, DEFAULT_SHIFT_SNAP_DEGREES).unwrap(), to);
    }

    // OST-19-006: 90 allows only 0, 90, 180 and 270.
    #[test]
    fn ninety_allows_only_the_axes() {
        let p = snap_point(O, polar(O, 10.0, 50.0), 90.0).unwrap();
        assert_eq!(p, pt(10.0, 30.0));
    }

    // OST-06-072: a zero-length segment has no direction and is returned as is.
    #[test]
    fn zero_length_segment_is_unchanged() {
        assert_eq!(snap_point(O, O, 15.0).unwrap(), O);
    }

    // OST-19-006: the option must be a real angle from 0 to a full turn.
    #[test]
    fn bad_increment_is_an_error() {
        for bad in [-1.0, 360.5, f64::NAN, f64::INFINITY] {
            assert!(matches!(
                snap_point(O, pt(1.0, 1.0), bad),
                Err(SnapError::BadIncrement(_))
            ));
        }
        assert_eq!(validate_increment(0.0), Ok(0.0));
        assert_eq!(validate_increment(360.0), Ok(360.0));
        assert_eq!(validate_increment(DEFAULT_SNAP_DEGREES), Ok(15.0));
    }
}
