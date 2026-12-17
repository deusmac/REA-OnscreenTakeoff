//! Alternates (spec section 2, QB-06-040 to QB-06-043; project price rule in section 12).
//!
//! An alternate is a named group of base Conditions marked Add or Deduct. An Add
//! alternate is scope left out of the base bid and offered on top of it, so its
//! Conditions are taken out of the base price. A Deduct alternate is scope that stays in
//! the base bid and is offered as a credit, so its amount is negative. Each alternate is
//! priced on its own with the base section markups, unless it carries its own markup rows
//! (alternates keep their own markups and indirects, QB-06-041).

use serde::{Deserialize, Serialize};

use crate::estimate::{Estimate, Priced};
use crate::BidError;

/// Whether an alternate adds to or deducts from the base bid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum AlternateKind {
    #[default]
    Add,
    Deduct,
}

impl AlternateKind {
    pub fn label(self) -> &'static str {
        match self {
            AlternateKind::Add => "Add",
            AlternateKind::Deduct => "Deduct",
        }
    }
}

/// A named alternate: a group of Conditions by number.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Alternate {
    pub name: String,
    #[serde(default)]
    pub kind: AlternateKind,
    /// Condition numbers in `Estimate::conditions`.
    #[serde(default)]
    pub conditions: Vec<i64>,
    /// Accepted by the owner; counts toward the project price (spec section 12).
    #[serde(default)]
    pub accepted: bool,
    /// Markup rows for this alternate only. A section with no row here uses the base
    /// bid's row (QB-06-041).
    #[serde(default)]
    pub sections: Vec<crate::markup::SectionMarkup>,
}

/// One alternate's price. `amount` is signed: positive for Add, negative for Deduct.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AlternatePrice {
    pub name: String,
    pub kind: AlternateKind,
    pub amount: f64,
    pub accepted: bool,
}

/// The base bid without Add alternate scope, and every alternate priced apart.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AlternatesResult {
    pub base: Priced,
    pub alternates: Vec<AlternatePrice>,
    /// Base bid total plus accepted alternates (spec section 12).
    pub project_total: f64,
}

/// Checks names and condition numbers, and that no Condition sits in two alternates.
pub(crate) fn validate(est: &Estimate) -> Result<(), BidError> {
    let mut seen: Vec<i64> = Vec::new();
    for a in &est.alternates {
        if a.name.trim().is_empty() {
            return Err(BidError::BlankName("alternate"));
        }
        for &n in &a.conditions {
            if !est.conditions.iter().any(|c| c.number == n) {
                return Err(BidError::UnknownCondition(n));
            }
            if seen.contains(&n) {
                return Err(BidError::ConditionInTwoAlternates(n));
            }
            seen.push(n);
        }
    }
    Ok(())
}

/// The estimate without the Conditions of Add alternates: the base bid.
pub fn base_estimate(est: &Estimate) -> Result<Estimate, BidError> {
    validate(est)?;
    let mut base = est.clone();
    base.conditions.retain(|c| {
        !est.alternates
            .iter()
            .any(|a| a.kind == AlternateKind::Add && a.conditions.contains(&c.number))
    });
    Ok(base)
}

/// The estimate the contract is built from: the base bid, plus accepted Add alternates,
/// less accepted Deduct alternates. Change orders and the schedule of values start here.
pub fn contract_estimate(est: &Estimate) -> Result<Estimate, BidError> {
    validate(est)?;
    let mut c = est.clone();
    c.conditions.retain(|cond| {
        !est.alternates.iter().any(|a| {
            a.conditions.contains(&cond.number)
                && match a.kind {
                    AlternateKind::Add => !a.accepted,
                    AlternateKind::Deduct => a.accepted,
                }
        })
    });
    Ok(c)
}

/// Prices one alternate's Conditions alone.
fn price_alternate(est: &Estimate, a: &Alternate) -> Result<f64, BidError> {
    let mut alt = Estimate {
        name: a.name.clone(),
        options: est.options.clone(),
        payroll: est.payroll.clone(),
        items: est.items.clone(),
        assemblies: Vec::new(),
        additional: est.additional.clone(),
        ..Default::default()
    };
    alt.conditions = est
        .conditions
        .iter()
        .filter(|c| a.conditions.contains(&c.number))
        .cloned()
        .collect();
    alt.sections = est.sections.clone();
    for own in &a.sections {
        match alt.sections.iter_mut().find(|s| s.section == own.section) {
            Some(s) => *s = own.clone(),
            None => alt.sections.push(own.clone()),
        }
    }
    // shortcut: subs, equipment and other rows always stay with the base bid; give them
    // an alternate tag when a job needs an alternate sub price.
    let p = alt.price()?;
    Ok(p.bid_total)
}

/// Prices the base bid and each alternate (QB-06-040 to QB-06-043).
pub fn price_with_alternates(est: &Estimate) -> Result<AlternatesResult, BidError> {
    let base = base_estimate(est)?.price()?;
    let mut alternates = Vec::with_capacity(est.alternates.len());
    for a in &est.alternates {
        let total = price_alternate(est, a)?;
        let amount = match a.kind {
            AlternateKind::Add => total,
            AlternateKind::Deduct => -total,
        };
        alternates.push(AlternatePrice {
            name: a.name.clone(),
            kind: a.kind,
            amount,
            accepted: a.accepted,
        });
    }
    let project_total = base.bid_total
        + alternates
            .iter()
            .filter(|a| a.accepted)
            .map(|a| a.amount)
            .sum::<f64>();
    Ok(AlternatesResult {
        base,
        alternates,
        project_total,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::estimate::tests::sample;
    use crate::markup::{PerCategory, SectionMarkup};

    fn close(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-6, "{a} != {b}");
    }

    /// The sample bid with a second wall (number 2) at half the length.
    pub(crate) fn two_walls() -> Estimate {
        let mut e = sample();
        let mut c = e.conditions[0].clone();
        c.number = 2;
        c.name = "Wall type A corridor".into();
        c.quantities[0] = 50.0;
        e.conditions.push(c);
        e
    }

    /// QB-06-040: an Add alternate leaves the base and is priced on its own.
    #[test]
    fn add_alternate_leaves_base() {
        let mut e = two_walls();
        let whole = e.price().unwrap().bid_total;
        e.alternates.push(Alternate {
            name: "Corridor walls".into(),
            kind: AlternateKind::Add,
            conditions: vec![2],
            ..Default::default()
        });
        let r = price_with_alternates(&e).unwrap();
        assert_eq!(r.base.conditions.len(), 1);
        assert_eq!(r.alternates.len(), 1);
        assert!(r.alternates[0].amount > 0.0);
        // No markups and linear math: base plus alternate is the whole bid.
        close(r.base.bid_total + r.alternates[0].amount, whole);
        // Not accepted, so the project price is the base.
        close(r.project_total, r.base.bid_total);
    }

    /// QB-06-040 with the project price rule: a Deduct alternate stays in the base and
    /// is a credit; accepted, it lowers the project price.
    #[test]
    fn deduct_alternate_is_a_credit() {
        let mut e = two_walls();
        let whole = e.price().unwrap().bid_total;
        e.alternates.push(Alternate {
            name: "Delete corridor walls".into(),
            kind: AlternateKind::Deduct,
            conditions: vec![2],
            accepted: true,
            ..Default::default()
        });
        let r = price_with_alternates(&e).unwrap();
        close(r.base.bid_total, whole);
        assert!(r.alternates[0].amount < 0.0);
        close(r.project_total, whole + r.alternates[0].amount);
        let c = contract_estimate(&e).unwrap();
        assert_eq!(c.conditions.len(), 1);
    }

    /// QB-06-041: an alternate's own markup row replaces the base row for its price.
    #[test]
    fn alternate_uses_own_markups() {
        let mut e = two_walls();
        let mut a = Alternate {
            name: "Corridor walls".into(),
            conditions: vec![2],
            ..Default::default()
        };
        let plain = {
            e.alternates = vec![a.clone()];
            price_with_alternates(&e).unwrap().alternates[0].amount
        };
        a.sections = vec![SectionMarkup {
            section: "09 29 00".into(),
            profit_pct: PerCategory::uniform(10.0),
            ..Default::default()
        }];
        e.alternates = vec![a];
        let r = price_with_alternates(&e).unwrap();
        assert!(r.alternates[0].amount > plain);
        // The base bid keeps its own (empty) markups.
        let base_plain = base_estimate(&e).unwrap().price().unwrap().bid_total;
        close(r.base.bid_total, base_plain);
    }

    /// Old estimate files with no alternates still load and price the same.
    #[test]
    fn old_json_loads_without_alternates() {
        let e = sample();
        let mut v: serde_json::Value = serde_json::from_str(&e.to_json().unwrap()).unwrap();
        let o = v.as_object_mut().unwrap();
        o.remove("alternates");
        o.remove("change_orders");
        o.remove("exclusions");
        let back = Estimate::from_json(&v.to_string()).unwrap();
        assert!(back.alternates.is_empty());
        let r = price_with_alternates(&back).unwrap();
        close(r.base.bid_total, e.price().unwrap().bid_total);
    }

    #[test]
    fn bad_input_is_an_error() {
        let mut e = two_walls();
        e.alternates = vec![Alternate {
            name: "Ghost".into(),
            conditions: vec![99],
            ..Default::default()
        }];
        assert_eq!(
            price_with_alternates(&e).unwrap_err(),
            BidError::UnknownCondition(99)
        );
        e.alternates = vec![
            Alternate {
                name: "One".into(),
                conditions: vec![2],
                ..Default::default()
            },
            Alternate {
                name: "Two".into(),
                conditions: vec![2],
                ..Default::default()
            },
        ];
        assert_eq!(
            price_with_alternates(&e).unwrap_err(),
            BidError::ConditionInTwoAlternates(2)
        );
        e.alternates = vec![Alternate {
            name: "  ".into(),
            ..Default::default()
        }];
        assert_eq!(
            price_with_alternates(&e).unwrap_err(),
            BidError::BlankName("alternate")
        );
    }
}
