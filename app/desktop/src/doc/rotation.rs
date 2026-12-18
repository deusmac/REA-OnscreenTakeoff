//! Page view rotation (OST-11-030): rotate the current page left or right by a quarter
//! turn. Only the view turns; takeoff stays in unrotated page points (see `page_turn`).

use super::Doc;

impl Doc {
    /// Clockwise quarter turns of page `page` (index into `pages`), 0 to 3.
    pub fn page_quarters(&self, page: usize) -> u32 {
        self.pages
            .get(page)
            .and_then(|p| self.page_turns.get(&p.id))
            .map_or(0, |q| q % 4)
    }

    /// Turns page `page` a quarter turn clockwise (rotate right) or counterclockwise
    /// (rotate left). Undoable. Returns false when the page does not exist.
    pub fn rotate_page(&mut self, page: usize, clockwise: bool) -> bool {
        let Some(id) = self.pages.get(page).map(|p| p.id) else {
            return false;
        };
        let next = crate::page_turn::step(self.page_quarters(page), clockwise);
        self.checkpoint();
        if next == 0 {
            self.page_turns.remove(&id);
        } else {
            self.page_turns.insert(id, next);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use rea_core::model::{Measure, Page, Project};

    use super::Doc;

    fn doc() -> Doc {
        let page = |i: i64| Page {
            id: 10 + i,
            project_id: 1,
            index: i as u32,
            sheet_no: String::new(),
            sheet_name: format!("Page {i}"),
            file_path: String::new(),
            file_page_index: i as u32,
            width: 300.0,
            height: 100.0,
            scale: None,
            rotation: 0,
            complete: false,
        };
        Doc::new(
            Project {
                id: 1,
                name: "t".into(),
                bid_no: String::new(),
                job_no: String::new(),
                estimator: String::new(),
                notes: String::new(),
                measure: Measure::Imperial,
                created: String::new(),
                origin_id: None,
            },
            vec![page(0), page(1)],
        )
    }

    #[test]
    fn rotate_left_and_right_wrap_and_stay_per_page() {
        let mut d = doc();
        assert!(d.rotate_page(0, true));
        assert_eq!(d.page_quarters(0), 1);
        assert_eq!(d.page_quarters(1), 0);
        assert!(d.rotate_page(1, false));
        assert_eq!(d.page_quarters(1), 3);
        d.rotate_page(0, false);
        assert_eq!(d.page_quarters(0), 0);
        assert!(
            !d.page_turns.contains_key(&10),
            "unturned pages are not stored"
        );
        assert!(!d.rotate_page(5, true));
    }

    #[test]
    fn rotation_is_undoable() {
        let mut d = doc();
        let rev = d.rev;
        d.rotate_page(0, true);
        d.rotate_page(0, true);
        assert!(d.rev > rev);
        assert_eq!(d.page_quarters(0), 2);
        assert!(d.undo());
        assert_eq!(d.page_quarters(0), 1);
        assert!(d.undo());
        assert_eq!(d.page_quarters(0), 0);
        assert!(d.redo());
        assert_eq!(d.page_quarters(0), 1);
    }
}
