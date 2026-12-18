//! Takeoff to bid link (spec section 17, QB-06-019 to QB-06-039). Takeoff owns
//! Conditions and quantities; the bid owns items, labor and costs. In one app both sides
//! share data, so the link is a sync by Condition number.

use serde::{Deserialize, Serialize};

use crate::estimate::{Condition, Estimate};
use crate::qty::Uom;

/// Quantities of one takeoff Condition, already in display units (LF, SF, EA; height in
/// feet). The desktop builds these from `rea_core::ost_totals`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TakeoffQty {
    pub number: i64,
    pub name: String,
    pub quantities: [f64; 3],
    pub uoms: [Option<Uom>; 3],
    pub height: f64,
}

/// What a sync changed.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SyncReport {
    pub updated: Vec<i64>,
    pub added: Vec<i64>,
    /// Bid Conditions with no takeoff match. Kept, not deleted (the reference product
    /// deletes them on "update from takeoff file", QB-06-039; we leave that to the user).
    pub orphaned: Vec<i64>,
}

/// Rounds a takeoff quantity to `decimals` places (QB-06-037: 0 to 4, default 0).
/// unknown QB-U-15: when the reference product applies it; we apply it on sync.
pub fn round_qty(v: f64, decimals: u8) -> f64 {
    let p = 10f64.powi(i32::from(decimals.min(4)));
    (v * p).round() / p
}

/// Copies takeoff quantities, names and heights into the bid. New takeoff Conditions are
/// added with an empty line grid. `skip_zero` leaves out new Conditions whose quantities
/// are all zero (QB-06-035).
pub fn sync(
    est: &mut Estimate,
    takeoff: &[TakeoffQty],
    decimals: Option<u8>,
    skip_zero: bool,
) -> SyncReport {
    let mut report = SyncReport::default();
    let round = |q: [f64; 3]| match decimals {
        Some(d) => q.map(|v| round_qty(v, d)),
        None => q,
    };
    for t in takeoff {
        let q = round(t.quantities);
        match est.conditions.iter_mut().find(|c| c.number == t.number) {
            Some(c) => {
                c.name = t.name.clone();
                c.quantities = q;
                c.uoms = t.uoms;
                c.height = t.height;
                report.updated.push(t.number);
            }
            None => {
                if skip_zero && q.iter().all(|v| *v == 0.0) {
                    continue;
                }
                est.conditions.push(Condition {
                    number: t.number,
                    name: t.name.clone(),
                    quantities: q,
                    uoms: t.uoms,
                    height: t.height,
                    lines: vec![],
                });
                report.added.push(t.number);
            }
        }
    }
    for c in &est.conditions {
        if !takeoff.iter().any(|t| t.number == c.number) {
            report.orphaned.push(c.number);
        }
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(number: i64, q: f64) -> TakeoffQty {
        TakeoffQty {
            number,
            name: format!("Cond {number}"),
            quantities: [q, 0.0, 0.0],
            uoms: [Some(Uom::LF), None, None],
            height: 10.0,
        }
    }

    /// QB-06-019, QB-06-034 to QB-06-039.
    #[test]
    fn sync_updates_adds_and_reports() {
        let mut e = Estimate::default();
        e.conditions.push(Condition {
            number: 1,
            name: "old".into(),
            quantities: [1.0, 0.0, 0.0],
            uoms: [None; 3],
            height: 8.0,
            lines: vec![crate::estimate::Line::new("X")],
        });
        e.conditions.push(Condition {
            number: 9,
            name: "gone".into(),
            quantities: [1.0, 0.0, 0.0],
            uoms: [None; 3],
            height: 8.0,
            lines: vec![],
        });
        let r = sync(
            &mut e,
            &[t(1, 123.456), t(2, 0.0), t(3, 5.0)],
            Some(1),
            true,
        );
        assert_eq!(r.updated, vec![1]);
        assert_eq!(r.added, vec![3]);
        assert_eq!(r.orphaned, vec![9]);
        let c1 = &e.conditions[0];
        assert_eq!(c1.quantities[0], 123.5);
        assert_eq!(c1.lines.len(), 1, "lines are kept");
        assert_eq!(c1.name, "Cond 1");
    }

    #[test]
    fn rounding_is_capped_at_four() {
        assert_eq!(round_qty(1.234_567, 9), 1.2346);
        assert_eq!(round_qty(2.5, 0), 3.0);
    }
}
