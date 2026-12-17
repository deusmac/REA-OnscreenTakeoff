//! Page deskew for scanned plans, image files or scanned PDF pages (OST-11-039 to
//! OST-11-041). The angle comes from `rea_image::deskew::estimate_skew` and is applied when
//! the page is rendered (viewer, overlay and print alike).
//!
//! Coordinate choice: takeoff is stored in deskewed page points, the points of the page as
//! shown after deskew. Quantities need no correction and takeoff drawn after a deskew
//! lines up with the straightened plan. The cost: changing the deskew of a page that
//! already has takeoff turns the plan under that takeoff, so the takeoff no longer sits on
//! the linework it was drawn on. The setters report whether the page has takeoff so the
//! UI can warn; Undo puts the old angle back.

use rea_image::deskew::MAX_SKEW_DEG;

use super::Doc;

impl Doc {
    /// Deskew of page `page` (index into `pages`) in degrees; 0 when square.
    pub fn page_skew_deg(&self, page: usize) -> f64 {
        self.pages
            .get(page)
            .and_then(|p| self.page_skew.get(&p.id))
            .copied()
            .unwrap_or(0.0)
    }

    /// True when page `page` has any takeoff on it.
    pub fn page_has_takeoff(&self, page: usize) -> bool {
        let Some(id) = self.pages.get(page).map(|p| p.id) else {
            return false;
        };
        self.takeoffs.iter().any(|t| t.page_id == id)
    }

    /// Sets the deskew of page `page` to `degrees` (0 clears it). Undoable. Returns true
    /// when the page already has takeoff, which the plan now moves under (see the module
    /// doc). Errors on a missing page or an angle that is not finite or beyond
    /// `MAX_SKEW_DEG`; no change then.
    pub fn set_page_skew(&mut self, page: usize, degrees: f64) -> Result<bool, String> {
        let id = self
            .pages
            .get(page)
            .map(|p| p.id)
            .ok_or("That page no longer exists.")?;
        if !degrees.is_finite() || degrees.abs() > MAX_SKEW_DEG {
            return Err(format!(
                "Deskew must be a number of degrees within {MAX_SKEW_DEG} either way."
            ));
        }
        if degrees == self.page_skew_deg(page) {
            return Ok(self.page_has_takeoff(page));
        }
        self.checkpoint();
        if degrees == 0.0 {
            self.page_skew.remove(&id);
        } else {
            self.page_skew.insert(id, degrees);
        }
        Ok(self.page_has_takeoff(page))
    }
}

#[cfg(test)]
mod tests {
    use crate::doc::tests::filled;

    #[test]
    fn deskew_is_per_page_undoable_and_reports_takeoff() {
        let mut d = filled();
        assert_eq!(d.page_skew_deg(0), 0.0);
        assert!(d.set_page_skew(0, 1.25).unwrap(), "page 0 has takeoff");
        assert!(!d.set_page_skew(1, -0.5).unwrap(), "page 1 has none");
        assert_eq!(d.page_skew_deg(0), 1.25);
        assert_eq!(d.page_skew_deg(1), -0.5);
        let undo = d.undo.len();
        d.set_page_skew(1, -0.5).unwrap();
        assert_eq!(d.undo.len(), undo, "same angle, no undo step");
        d.set_page_skew(0, 0.0).unwrap();
        assert!(
            !d.page_skew.contains_key(&d.pages[0].id),
            "square pages are not stored"
        );
        assert!(d.undo());
        assert_eq!(d.page_skew_deg(0), 1.25);
    }

    #[test]
    fn bad_input_is_an_error() {
        let mut d = filled();
        let undo = d.undo.len();
        assert!(d.set_page_skew(0, f64::NAN).is_err());
        assert!(d.set_page_skew(0, 12.0).is_err());
        assert!(d.set_page_skew(9, 1.0).is_err());
        assert_eq!(d.undo.len(), undo);
    }
}
