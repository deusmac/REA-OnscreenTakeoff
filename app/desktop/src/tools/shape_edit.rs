//! Edit menu commands on the selection: join linears and simplify (OST-09-014,
//! OST-09-023). The Doc mutators hold the rules; this file picks the selection and
//! reports in the status bar.

use super::{Tools, HIT_PX};
use crate::doc::Doc;

/// Simplify tolerance in page points (1/144 inch on paper).
// shortcut: fixed tolerance, no Options entry (OST-09-024 leaves OST's unknown); make it
// editable when the program options window is built.
pub const SIMPLIFY_TOL_PT: f64 = 0.5;

/// Widest gap Join bridges, in screen pixels at the current zoom.
const JOIN_GAP_PX: f64 = 3.0 * HIT_PX;

impl Tools {
    /// Joins the selected linears on `page` into one (no ledger ID).
    pub fn join_selected(&mut self, doc: &mut Doc, page: usize, zoom: f32) {
        let mut ids = self.selected_ids(doc, page);
        // The primary selection leads, so it keeps its id.
        if let Some(p) = self.selected {
            ids.retain(|id| *id != p);
            ids.insert(0, p);
        }
        let gap = JOIN_GAP_PX / f64::from(zoom.max(1e-6));
        match doc.join_takeoffs(&ids, gap) {
            Ok(id) => {
                self.selection = vec![id];
                self.selected = Some(id);
                self.message = Some(format!("Joined {} linears into one.", ids.len()));
            }
            Err(e) => self.message = Some(e),
        }
    }

    /// Simplifies the selected linears and areas on `page`.
    pub fn simplify_selected(&mut self, doc: &mut Doc, page: usize) {
        let ids = self.selected_ids(doc, page);
        if ids.is_empty() {
            self.message = Some("Select linear or area takeoff to simplify.".into());
            return;
        }
        self.message = Some(match doc.simplify_takeoffs(&ids, SIMPLIFY_TOL_PT) {
            Ok(0) => "Nothing to simplify: no collinear or duplicate vertices.".into(),
            Ok(n) => format!("Simplify removed {n} vertices."),
            Err(e) => e,
        });
    }
}
