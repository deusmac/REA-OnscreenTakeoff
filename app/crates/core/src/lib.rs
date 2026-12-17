//! Core takeoff model and math. No I/O and no UI, so every formula is unit-testable.
//!
//! Formulas cite ledger IDs from `docs/study/` (for example OST-01-038).

pub mod annotations;
pub mod area;
pub mod attachments;
pub mod backout;
pub mod count;
pub mod edit;
pub mod estimate_tab;
pub mod linear;
pub mod model;
pub mod nav_history;
pub mod ost_totals;
pub mod point_snap;
pub mod revisions;
pub mod rollup;
pub mod scale;
pub mod shape_edit;
pub mod sheet_compare;
pub mod snap;
pub mod summary;
pub mod text_find;
pub mod typicals;
pub mod units;
pub mod zones;

/// Crate version, shown in the app status bar.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
