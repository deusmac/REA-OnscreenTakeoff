//! Page view rotation in quarter turns (OST-11-030). Takeoff and markup stay in unrotated
//! page points; the viewer draws through `to_view` and reads clicks through `to_page`, so
//! takeoff keeps its spot on the sheet when the page is turned.
//!
//! "View" coordinates are points on the turned page with the origin at its top-left
//! corner, so a 90 or 270 degree turn swaps width and height.

use rea_core::model::Point;

/// The quarter-turn mapping for one page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageTurn {
    /// Unrotated page width and height in points.
    pub size: (f64, f64),
    /// Clockwise quarter turns, 0 to 3.
    pub quarters: u32,
}

impl PageTurn {
    pub fn new(size: (f64, f64), quarters: u32) -> Self {
        Self {
            size,
            quarters: quarters % 4,
        }
    }

    /// Width and height of the turned page.
    pub fn view_size(self) -> (f64, f64) {
        if self.quarters % 2 == 1 {
            (self.size.1, self.size.0)
        } else {
            self.size
        }
    }

    /// Unrotated page point to the turned view.
    pub fn to_view(self, p: Point) -> Point {
        let (x, y) = rea_image::rotate_point((p.x, p.y), self.size, self.quarters);
        Point { x, y }
    }

    /// Point on the turned view back to unrotated page points.
    pub fn to_page(self, v: Point) -> Point {
        let (x, y) = rea_image::unrotate_point((v.x, v.y), self.size, self.quarters);
        Point { x, y }
    }

    /// The unrotated page rectangle `(min, max)` that a view rectangle covers. Quarter turns
    /// keep rectangles axis aligned, so mapping two corners is enough.
    pub fn view_rect_to_page(self, min: Point, max: Point) -> (Point, Point) {
        corners(self.to_page(min), self.to_page(max))
    }

    /// The view rectangle `(min, max)` that an unrotated page rectangle covers.
    pub fn page_rect_to_view(self, min: Point, max: Point) -> (Point, Point) {
        corners(self.to_view(min), self.to_view(max))
    }
}

fn corners(a: Point, b: Point) -> (Point, Point) {
    (
        Point {
            x: a.x.min(b.x),
            y: a.y.min(b.y),
        },
        Point {
            x: a.x.max(b.x),
            y: a.y.max(b.y),
        },
    )
}

/// One quarter turn further in the given direction: `clockwise` adds a turn, otherwise
/// one is taken away.
pub fn step(quarters: u32, clockwise: bool) -> u32 {
    if clockwise {
        (quarters + 1) % 4
    } else {
        (quarters + 3) % 4
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pt(x: f64, y: f64) -> Point {
        Point { x, y }
    }

    fn close(a: Point, b: Point) -> bool {
        (a.x - b.x).abs() < 1e-9 && (a.y - b.y).abs() < 1e-9
    }

    const SIZES: [(f64, f64); 3] = [(100.0, 100.0), (2592.0, 1728.0), (612.0, 1008.0)];

    #[test]
    fn round_trips_every_turn_and_page_shape() {
        let samples = [pt(0.0, 0.0), pt(13.5, 7.25), pt(99.0, 1.0), pt(50.0, 80.0)];
        for size in SIZES {
            for q in 0..4 {
                let t = PageTurn::new(size, q);
                for p in samples {
                    assert!(close(t.to_page(t.to_view(p)), p), "{size:?} q{q} {p:?}");
                    assert!(close(t.to_view(t.to_page(p)), p), "{size:?} q{q} {p:?}");
                }
            }
        }
    }

    #[test]
    fn corners_land_on_the_turned_page() {
        // A 300 x 100 page: top-left goes to top-right after one clockwise turn, and so on.
        let size = (300.0, 100.0);
        let tl = pt(0.0, 0.0);
        let want = [
            pt(0.0, 0.0),
            pt(100.0, 0.0),
            pt(300.0, 100.0),
            pt(0.0, 300.0),
        ];
        for (q, w) in want.into_iter().enumerate() {
            let t = PageTurn::new(size, q as u32);
            assert!(close(t.to_view(tl), w), "q{q}");
            let (vw, vh) = t.view_size();
            let v = t.to_view(pt(300.0, 100.0));
            assert!((0.0..=vw).contains(&v.x) && (0.0..=vh).contains(&v.y));
        }
        assert_eq!(PageTurn::new(size, 1).view_size(), (100.0, 300.0));
        assert_eq!(PageTurn::new(size, 2).view_size(), (300.0, 100.0));
        assert_eq!(PageTurn::new(size, 7).quarters, 3);
    }

    #[test]
    fn rects_map_both_ways() {
        let size = (400.0, 200.0);
        for q in 0..4 {
            let t = PageTurn::new(size, q);
            let (a, b) = (pt(10.0, 20.0), pt(110.0, 70.0));
            let (vmin, vmax) = t.page_rect_to_view(a, b);
            assert!(vmin.x <= vmax.x && vmin.y <= vmax.y);
            let (pmin, pmax) = t.view_rect_to_page(vmin, vmax);
            assert!(close(pmin, a) && close(pmax, b), "q{q}");
            // The whole page maps to the whole view.
            let (vw, vh) = t.view_size();
            let (m0, m1) = t.page_rect_to_view(pt(0.0, 0.0), pt(size.0, size.1));
            assert!(close(m0, pt(0.0, 0.0)) && close(m1, pt(vw, vh)), "q{q}");
        }
    }

    #[test]
    fn step_wraps_both_ways() {
        assert_eq!(step(0, true), 1);
        assert_eq!(step(3, true), 0);
        assert_eq!(step(0, false), 3);
        assert_eq!(step(2, false), 1);
    }
}
