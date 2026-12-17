//! Estimate tab: rough unit cost per Condition (OST-13-001 to OST-13-010).
//!
//! Every Condition in the bid gets one set of unit prices (material, labor, subcontractor),
//! used or not (OST-13-001). The line total is Quantity 1 times the sum of the three unit
//! prices (OST-13-002, inferred; open item U-10). To price on another measure the user picks
//! a different Result 1 in Condition Properties, so this module only ever sees Q1.
//!
//! The spec names no markup, tax or overhead fields on the Estimate tab, so none are modeled;
//! those belong to the bidding side (OST-14-009). Values are full precision; decimals are a
//! display setting only (OST-13-008).

use std::collections::{BTreeMap, BTreeSet};

use crate::model::Id;

/// Errors for bad Estimate tab input.
#[derive(Debug, Clone, Copy, PartialEq, thiserror::Error)]
pub enum EstimateError {
    /// A quantity or unit price is NaN or infinite.
    #[error("condition {condition}: {field} is not a finite number")]
    NotFinite { condition: Id, field: &'static str },
    /// The same Condition appears twice; OST keeps one set of prices per Condition (OST-13-002).
    #[error("condition {0} is listed more than once")]
    DuplicateCondition(Id),
}

/// Unit prices typed in the green columns, per unit of Quantity 1 (OST-13-002).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct UnitPrices {
    pub material: f64,
    pub labor: f64,
    pub subcontract: f64,
}

impl UnitPrices {
    /// Sum of the three unit prices.
    pub fn unit_total(&self) -> f64 {
        self.material + self.labor + self.subcontract
    }
}

/// Extended cost split by price column.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CostSplit {
    pub material: f64,
    pub labor: f64,
    pub subcontract: f64,
}

impl CostSplit {
    /// Q1 times each unit price (OST-13-002).
    pub fn of(q1: f64, p: UnitPrices) -> Self {
        CostSplit {
            material: q1 * p.material,
            labor: q1 * p.labor,
            subcontract: q1 * p.subcontract,
        }
    }

    /// Material plus labor plus subcontract.
    pub fn total(&self) -> f64 {
        self.material + self.labor + self.subcontract
    }

    fn add(&mut self, o: CostSplit) {
        self.material += o.material;
        self.labor += o.labor;
        self.subcontract += o.subcontract;
    }
}

/// One Estimate tab row as input: a Condition, its Quantity 1 and its prices.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EstimateRow {
    pub condition: Id,
    /// Quantity 1, drawn or typed in manually for a Condition with no takeoff (OST-13-001).
    pub q1: f64,
    pub prices: UnitPrices,
}

/// One priced line of the breakdown.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EstimateLine {
    pub condition: Id,
    pub q1: f64,
    pub prices: UnitPrices,
    pub cost: CostSplit,
    /// Q1 * (material + labor + subcontract) (OST-13-002).
    pub total: f64,
}

/// The whole tab: one line per Condition in input order, plus column and grand totals.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EstimateBreakdown {
    pub lines: Vec<EstimateLine>,
    pub totals: CostSplit,
    pub grand_total: f64,
}

impl EstimateBreakdown {
    /// Lines left when "hide conditions with no quantity" is ticked (OST-13-003).
    pub fn visible_lines(&self, hide_zero: bool) -> impl Iterator<Item = &EstimateLine> {
        self.lines.iter().filter(move |l| !hide_zero || l.q1 != 0.0)
    }
}

fn finite(condition: Id, field: &'static str, v: f64) -> Result<f64, EstimateError> {
    if v.is_finite() {
        Ok(v)
    } else {
        Err(EstimateError::NotFinite { condition, field })
    }
}

fn check_prices(condition: Id, p: &UnitPrices) -> Result<(), EstimateError> {
    finite(condition, "material", p.material)?;
    finite(condition, "labor", p.labor)?;
    finite(condition, "subcontract", p.subcontract)?;
    Ok(())
}

/// Prices every row: total = Q1 * (material + labor + sub) (OST-13-002, inferred, U-10).
///
/// A negative Q1 (negative takeoff) gives a negative line; no clamping is applied.
// unknown: rounding of the stored total (U-10); full precision kept, rounding is display.
pub fn estimate(rows: &[EstimateRow]) -> Result<EstimateBreakdown, EstimateError> {
    let mut seen = BTreeSet::new();
    let mut out = EstimateBreakdown::default();
    for r in rows {
        if !seen.insert(r.condition) {
            return Err(EstimateError::DuplicateCondition(r.condition));
        }
        finite(r.condition, "quantity 1", r.q1)?;
        check_prices(r.condition, &r.prices)?;
        let cost = CostSplit::of(r.q1, r.prices);
        let total = r.q1 * r.prices.unit_total();
        out.totals.add(cost);
        out.grand_total += total;
        out.lines.push(EstimateLine {
            condition: r.condition,
            q1: r.q1,
            prices: r.prices,
            cost,
            total,
        });
    }
    Ok(out)
}

/// Quantity 1 of one Condition inside one group (a page, a type, or page then type).
#[derive(Debug, Clone, PartialEq)]
pub struct GroupedQty<K> {
    pub group: K,
    pub condition: Id,
    pub q1: f64,
}

/// Totals per group when the tab is grouped by page and/or type (OST-13-009). Prices come
/// from the one set per Condition (OST-13-002); a Condition with no prices costs zero.
pub fn group_totals<K: Ord + Clone>(
    rows: &[GroupedQty<K>],
    prices: &BTreeMap<Id, UnitPrices>,
) -> Result<BTreeMap<K, CostSplit>, EstimateError> {
    for (id, p) in prices {
        check_prices(*id, p)?;
    }
    let mut out: BTreeMap<K, CostSplit> = BTreeMap::new();
    for r in rows {
        finite(r.condition, "quantity 1", r.q1)?;
        let p = prices.get(&r.condition).copied().unwrap_or_default();
        out.entry(r.group.clone())
            .or_default()
            .add(CostSplit::of(r.q1, p));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(condition: Id, q1: f64, m: f64, l: f64, s: f64) -> EstimateRow {
        EstimateRow {
            condition,
            q1,
            prices: UnitPrices {
                material: m,
                labor: l,
                subcontract: s,
            },
        }
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    /// OST-13-002: total = Q1 * (material + labor + sub).
    #[test]
    fn line_total_is_q1_times_unit_sum() {
        let b = estimate(&[row(1, 120.0, 1.5, 2.25, 0.25)]).unwrap();
        let l = b.lines[0];
        assert!(close(l.total, 480.0));
        assert!(close(l.cost.material, 180.0));
        assert!(close(l.cost.labor, 270.0));
        assert!(close(l.cost.subcontract, 30.0));
        assert!(close(l.cost.total(), l.total));
    }

    /// OST-13-001, OST-13-002: grand and column totals sum every Condition.
    #[test]
    fn grand_total_sums_lines() {
        let b = estimate(&[row(1, 10.0, 1.0, 2.0, 0.0), row(2, 4.0, 0.0, 0.0, 5.0)]).unwrap();
        assert!(close(b.grand_total, 50.0));
        assert!(close(b.totals.material, 10.0));
        assert!(close(b.totals.labor, 20.0));
        assert!(close(b.totals.subcontract, 20.0));
        assert!(close(b.totals.total(), b.grand_total));
    }

    /// OST-13-001, OST-13-003: unused Conditions are listed; the hide box drops zero rows.
    #[test]
    fn zero_quantity_rows_listed_and_hideable() {
        let b = estimate(&[row(1, 0.0, 9.0, 9.0, 9.0), row(2, 3.0, 1.0, 0.0, 0.0)]).unwrap();
        assert_eq!(b.lines.len(), 2);
        assert_eq!(b.visible_lines(false).count(), 2);
        let shown: Vec<Id> = b.visible_lines(true).map(|l| l.condition).collect();
        assert_eq!(shown, vec![2]);
    }

    /// OST-13-002 with negative takeoff (OST-07-018): a negative Q1 gives a negative line.
    #[test]
    fn negative_quantity_gives_credit() {
        let b = estimate(&[row(1, 10.0, 2.0, 0.0, 0.0), row(2, -4.0, 2.0, 0.0, 0.0)]).unwrap();
        assert!(close(b.lines[1].total, -8.0));
        assert!(close(b.grand_total, 12.0));
    }

    /// OST-13-009, OST-13-002: grouped by page, one price set per Condition.
    #[test]
    fn grouping_uses_one_price_set_per_condition() {
        let mut prices = BTreeMap::new();
        prices.insert(
            7,
            UnitPrices {
                material: 1.0,
                labor: 1.0,
                subcontract: 0.0,
            },
        );
        let rows = vec![
            GroupedQty {
                group: "A1.1",
                condition: 7,
                q1: 5.0,
            },
            GroupedQty {
                group: "A1.2",
                condition: 7,
                q1: 2.5,
            },
            GroupedQty {
                group: "A1.2",
                condition: 8,
                q1: 100.0,
            },
        ];
        let g = group_totals(&rows, &prices).unwrap();
        assert!(close(g["A1.1"].total(), 10.0));
        // Condition 8 has no prices: it costs zero.
        assert!(close(g["A1.2"].total(), 5.0));
    }

    /// No ledger ID yet: bad numbers and duplicate Conditions are errors, never panics.
    #[test]
    fn bad_input_is_an_error() {
        assert_eq!(
            estimate(&[row(3, f64::NAN, 1.0, 1.0, 1.0)]),
            Err(EstimateError::NotFinite {
                condition: 3,
                field: "quantity 1"
            })
        );
        assert_eq!(
            estimate(&[row(3, 1.0, 1.0, f64::INFINITY, 1.0)]),
            Err(EstimateError::NotFinite {
                condition: 3,
                field: "labor"
            })
        );
        assert_eq!(
            estimate(&[row(1, 1.0, 1.0, 1.0, 1.0), row(1, 2.0, 1.0, 1.0, 1.0)]),
            Err(EstimateError::DuplicateCondition(1))
        );
        let mut prices = BTreeMap::new();
        prices.insert(
            1,
            UnitPrices {
                material: f64::NAN,
                ..Default::default()
            },
        );
        let rows: Vec<GroupedQty<u8>> = vec![];
        assert!(group_totals(&rows, &prices).is_err());
    }

    #[test]
    fn empty_tab_is_zero() {
        let b = estimate(&[]).unwrap();
        assert!(b.lines.is_empty());
        assert_eq!(b.grand_total, 0.0);
    }
}
