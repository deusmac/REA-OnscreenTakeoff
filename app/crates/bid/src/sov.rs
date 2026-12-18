//! Schedule of values (spec section 15, QB-13-010 to QB-13-016).
//!
//! Splits a bid total across Conditions or CSI sections in proportion to selling price,
//! in whole dollars. Rounding leftovers go on the largest line so the lines add up to the
//! rounded total exactly (the variance target of zero, QB-13-014).

use serde::{Deserialize, Serialize};

use crate::estimate::Priced;
use crate::BidError;

/// How the schedule is grouped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum SovGroup {
    /// One line per Condition, plus one for subs, equipment and other rows.
    #[default]
    Condition,
    /// One line per CSI section.
    Section,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SovLine {
    pub label: String,
    /// Whole dollars.
    pub amount: i64,
    /// Fraction of the contract, 0 to 1 (QB-13-015).
    pub pct: f64,
}

/// Label of the line that carries non-Condition cost when grouping by Condition.
pub const OTHER_LINE: &str = "Subs, equipment and other";

/// Splits `total` across weighted lines in whole dollars, summing exactly.
pub fn split_whole_dollars(
    weights: &[(String, f64)],
    total: f64,
) -> Result<Vec<SovLine>, BidError> {
    if !total.is_finite() || weights.iter().any(|(_, w)| !w.is_finite()) {
        return Err(BidError::NotANumber("schedule of values amount"));
    }
    if weights.iter().any(|(_, w)| *w < 0.0) {
        return Err(BidError::NegativeScheduleLine);
    }
    let sum: f64 = weights.iter().map(|(_, w)| w).sum();
    if sum <= 0.0 {
        return Err(BidError::EmptySchedule);
    }
    let target = total.round() as i64;
    let mut lines: Vec<SovLine> = weights
        .iter()
        .map(|(label, w)| SovLine {
            label: label.clone(),
            amount: (total * w / sum).round() as i64,
            pct: 0.0,
        })
        .collect();
    let rest = target - lines.iter().map(|l| l.amount).sum::<i64>();
    // Largest by weight; the first one wins a tie so the result is stable.
    let big = weights
        .iter()
        .enumerate()
        .fold(0, |b, (i, (_, w))| if *w > weights[b].1 { i } else { b });
    lines[big].amount += rest;
    for l in &mut lines {
        l.pct = if target != 0 {
            l.amount as f64 / target as f64
        } else {
            0.0
        };
    }
    Ok(lines)
}

/// Builds a schedule of values for a priced bid (QB-13-010 to QB-13-016). The bid total
/// includes additional markups, which spread across lines with the selling price.
pub fn schedule_of_values(p: &Priced, group: SovGroup) -> Result<Vec<SovLine>, BidError> {
    // shortcut: grouping by cost code type or description (QB-13-011) and per-line
    // overhead, profit and percent edits (QB-13-015) wait for a billing screen.
    let weights: Vec<(String, f64)> = match group {
        SovGroup::Section => p
            .sections
            .iter()
            .map(|s| (s.section.clone(), s.total))
            .collect(),
        SovGroup::Condition => {
            let mut w: Vec<(String, f64)> = p
                .conditions
                .iter()
                .map(|c| (c.name.clone(), c.selling))
                .collect();
            let rest = p.selling_subtotal - w.iter().map(|(_, v)| v).sum::<f64>();
            if rest > 0.005 {
                w.push((OTHER_LINE.to_string(), rest));
            }
            w
        }
    };
    split_whole_dollars(&weights, p.bid_total)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::alternates::tests::two_walls;
    use crate::estimate::{Charge, Sub};

    fn w(v: &[f64]) -> Vec<(String, f64)> {
        v.iter()
            .enumerate()
            .map(|(i, x)| (format!("L{i}"), *x))
            .collect()
    }

    /// QB-13-014: lines sum exactly to the rounded total; the remainder sits on the
    /// largest line.
    #[test]
    fn sums_exactly_with_remainder_on_largest() {
        let lines = split_whole_dollars(&w(&[1.0, 1.0, 1.0]), 100.0).unwrap();
        assert_eq!(lines.iter().map(|l| l.amount).sum::<i64>(), 100);
        // 33.33 each rounds to 33; the extra dollar goes to the first largest line.
        assert_eq!(
            lines.iter().map(|l| l.amount).collect::<Vec<_>>(),
            vec![34, 33, 33]
        );
        let lines = split_whole_dollars(&w(&[1.0, 5.0, 1.0, 1.0]), 1001.0).unwrap();
        assert_eq!(lines.iter().map(|l| l.amount).sum::<i64>(), 1001);
        assert_eq!(lines[1].amount, 626);
        let pct: f64 = lines.iter().map(|l| l.pct).sum();
        assert!((pct - 1.0).abs() < 1e-9);
    }

    /// QB-13-010: by Condition the bid total, subs and equipment included, is covered.
    #[test]
    fn by_condition_covers_bid_total() {
        let mut e = two_walls();
        e.subs.push(Sub {
            name: "Insulation sub".into(),
            section: "07 21 00".into(),
            amount: 1234.56,
            net_adjust_pct: 0.0,
            accepted: true,
        });
        e.equipment.push(Charge {
            description: "Lift".into(),
            section: "09 22 16".into(),
            qty: 2.0,
            rate: 150.0,
            labor_rate: 0.0,
        });
        let p = e.price().unwrap();
        let sov = schedule_of_values(&p, SovGroup::Condition).unwrap();
        assert_eq!(sov.len(), 3);
        assert_eq!(sov[2].label, OTHER_LINE);
        assert_eq!(
            sov.iter().map(|l| l.amount).sum::<i64>(),
            p.bid_total.round() as i64
        );
        let by_section = schedule_of_values(&p, SovGroup::Section).unwrap();
        assert_eq!(by_section.len(), p.sections.len());
        assert_eq!(
            by_section.iter().map(|l| l.amount).sum::<i64>(),
            p.bid_total.round() as i64
        );
    }

    #[test]
    fn bad_input_is_an_error() {
        assert_eq!(
            split_whole_dollars(&w(&[]), 100.0).unwrap_err(),
            BidError::EmptySchedule
        );
        assert_eq!(
            split_whole_dollars(&w(&[0.0, 0.0]), 100.0).unwrap_err(),
            BidError::EmptySchedule
        );
        assert_eq!(
            split_whole_dollars(&w(&[1.0, -2.0]), 100.0).unwrap_err(),
            BidError::NegativeScheduleLine
        );
        assert!(matches!(
            split_whole_dollars(&w(&[1.0]), f64::INFINITY).unwrap_err(),
            BidError::NotANumber(_)
        ));
    }
}
