//! Page menu Deskew and Clear deskew (OST-11-039). The angle is estimated from the plan
//! (`rea_image::deskew`; image plans and scanned PDF pages alike) and stored per page by
//! `Doc::set_page_skew`.
// shortcut: automatic estimate only, no OST-style "drag along a known horizontal" dialog;
// add the manual line when an estimate reads wrong on a real scan.

use crate::doc::Doc;
use crate::viewer::Viewer;

/// Estimates and applies the current page's deskew (`apply`), or clears it. Returns the
/// status bar text, with a warning when the page already has takeoff (see `doc/deskew.rs`).
pub fn deskew(doc: &mut Doc, viewer: &Viewer, apply: bool) -> String {
    let page = viewer.page;
    let degrees = if apply {
        let Some(plan) = viewer.plan_for(page) else {
            return "This page has no plan file to deskew.".into();
        };
        let file_page = doc
            .pages
            .get(page)
            .map_or(0, |p| p.file_page_index as usize);
        match plan.estimate_skew(file_page) {
            Ok(d) => d,
            Err(e) => return e,
        }
    } else {
        0.0
    };
    match doc.set_page_skew(page, degrees) {
        Ok(has_takeoff) => {
            let done = if apply {
                format!("Deskewed the page by {degrees:.1} degrees.")
            } else {
                "Deskew cleared.".to_string()
            };
            if has_takeoff {
                format!(
                    "{done} Warning: this page has takeoff, which stays where it was while \
                     the plan turns under it. Check it, or Undo."
                )
            } else {
                done
            }
        }
        Err(e) => e,
    }
}
