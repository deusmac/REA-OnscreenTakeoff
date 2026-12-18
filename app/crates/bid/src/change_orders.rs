//! Change orders (spec section 2, QB-06-040 to QB-06-043; project price rule in
//! section 12).
//!
//! A change order is a numbered set of quantity changes on contract Conditions, plus any
//! new Conditions, priced against the contract estimate (base bid with accepted
//! alternates). Its amount is the contract price with only that change order applied,
//! less the contract price. Only approved change orders move the revised contract.

use serde::{Deserialize, Serialize};

use crate::alternates::{contract_estimate, price_with_alternates};
use crate::estimate::{Condition, Estimate};
use crate::BidError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum CoStatus {
    #[default]
    Pending,
    Approved,
    Rejected,
}

impl CoStatus {
    pub fn label(self) -> &'static str {
        match self {
            CoStatus::Pending => "Pending",
            CoStatus::Approved => "Approved",
            CoStatus::Rejected => "Rejected",
        }
    }
}

/// A change to the three quantities of one contract Condition.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QtyDelta {
    pub condition: i64,
    #[serde(default)]
    pub delta: [f64; 3],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct ChangeOrder {
    pub number: u32,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub status: CoStatus,
    #[serde(default)]
    pub deltas: Vec<QtyDelta>,
    /// New Conditions this change order adds. Numbers must not clash with the bid's.
    #[serde(default)]
    pub added: Vec<Condition>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ChangeOrderPrice {
    pub number: u32,
    pub description: String,
    pub status: CoStatus,
    pub amount: f64,
    /// Contract total after this change order, counting approved ones only.
    pub contract_after: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ChangeOrderLog {
    /// Base bid plus accepted alternates.
    pub original_contract: f64,
    /// In change order number order.
    pub orders: Vec<ChangeOrderPrice>,
    pub approved_total: f64,
    pub revised_contract: f64,
}

/// Applies one change order to a copy of the contract estimate.
fn apply(contract: &Estimate, co: &ChangeOrder) -> Result<Estimate, BidError> {
    let mut e = contract.clone();
    for d in &co.deltas {
        if d.delta.iter().any(|v| !v.is_finite()) {
            return Err(BidError::NotANumber("change order quantity"));
        }
        let c = e
            .conditions
            .iter_mut()
            .find(|c| c.number == d.condition)
            .ok_or(BidError::UnknownCondition(d.condition))?;
        for (q, dq) in c.quantities.iter_mut().zip(d.delta) {
            *q += dq;
            if *q < -1e-9 {
                return Err(BidError::NegativeQuantity(d.condition));
            }
        }
    }
    for c in &co.added {
        if contract.conditions.iter().any(|x| x.number == c.number) {
            return Err(BidError::DuplicateCondition(c.number));
        }
        e.conditions.push(c.clone());
    }
    Ok(e)
}

/// Prices every change order on the estimate (QB-06-040 to QB-06-043).
pub fn price_change_orders(est: &Estimate) -> Result<ChangeOrderLog, BidError> {
    let original_contract = price_with_alternates(est)?.project_total;
    let contract = contract_estimate(est)?;
    let contract_total = contract.price()?.bid_total;
    let mut cos: Vec<&ChangeOrder> = est.change_orders.iter().collect();
    cos.sort_by_key(|c| c.number);
    for w in cos.windows(2) {
        if w[0].number == w[1].number {
            return Err(BidError::DuplicateChangeOrder(w[0].number));
        }
    }
    // shortcut: change orders reuse the contract's payroll, prices and markups; QuickBid
    // seeds its own copies (QB-06-042) that can then drift.
    let mut running = original_contract;
    let mut orders = Vec::with_capacity(cos.len());
    for co in cos {
        let amount = apply(&contract, co)?.price()?.bid_total - contract_total;
        if co.status == CoStatus::Approved {
            running += amount;
        }
        orders.push(ChangeOrderPrice {
            number: co.number,
            description: co.description.clone(),
            status: co.status,
            amount,
            contract_after: running,
        });
    }
    Ok(ChangeOrderLog {
        original_contract,
        approved_total: running - original_contract,
        revised_contract: running,
        orders,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::alternates::tests::two_walls;
    use crate::alternates::{Alternate, AlternateKind};

    fn close(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-6, "{a} != {b}");
    }

    fn co(number: u32, status: CoStatus, cond: i64, dq: f64) -> ChangeOrder {
        ChangeOrder {
            number,
            description: format!("CO {number}"),
            status,
            deltas: vec![QtyDelta {
                condition: cond,
                delta: [dq, 0.0, 0.0],
            }],
            added: vec![],
        }
    }

    /// QB-06-040 to QB-06-043: only approved change orders move the contract, and the
    /// running total follows number order.
    #[test]
    fn only_approved_count() {
        let mut e = two_walls();
        let base = e.price().unwrap().bid_total;
        e.change_orders = vec![
            co(2, CoStatus::Pending, 1, 10.0),
            co(1, CoStatus::Approved, 2, 50.0),
            co(3, CoStatus::Rejected, 1, 100.0),
        ];
        let log = price_change_orders(&e).unwrap();
        close(log.original_contract, base);
        assert_eq!(
            log.orders.iter().map(|o| o.number).collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
        let first = &log.orders[0];
        assert!(first.amount > 0.0);
        close(first.contract_after, base + first.amount);
        // Pending and rejected leave the running total alone.
        close(log.orders[1].contract_after, first.contract_after);
        close(log.orders[2].contract_after, first.contract_after);
        close(log.revised_contract, base + first.amount);
        close(log.approved_total, first.amount);
    }

    /// A deduct change order (negative delta) has a negative amount; doubling the
    /// corridor wall adds what the corridor wall costs.
    #[test]
    fn deltas_price_against_original() {
        let mut e = two_walls();
        let whole = e.price().unwrap().bid_total;
        let one = sample_one_wall();
        e.change_orders = vec![
            co(1, CoStatus::Approved, 1, -100.0),
            co(2, CoStatus::Approved, 2, 50.0),
        ];
        let log = price_change_orders(&e).unwrap();
        close(log.orders[0].amount, -one);
        close(log.orders[1].amount, whole - one);
    }

    fn sample_one_wall() -> f64 {
        crate::estimate::tests::sample().price().unwrap().bid_total
    }

    /// Added Conditions are priced, and accepted alternates are part of the contract.
    #[test]
    fn added_conditions_and_alternates() {
        let mut e = two_walls();
        e.alternates = vec![Alternate {
            name: "Corridor".into(),
            kind: AlternateKind::Add,
            conditions: vec![2],
            accepted: true,
            ..Default::default()
        }];
        let mut extra = e.conditions[0].clone();
        extra.number = 7;
        e.change_orders = vec![ChangeOrder {
            number: 1,
            status: CoStatus::Approved,
            added: vec![extra],
            ..Default::default()
        }];
        let log = price_change_orders(&e).unwrap();
        close(log.original_contract, e.price().unwrap().bid_total);
        close(log.orders[0].amount, sample_one_wall());
        // A delta on the accepted alternate's Condition is allowed.
        e.change_orders = vec![co(1, CoStatus::Pending, 2, 1.0)];
        assert!(price_change_orders(&e).is_ok());
    }

    #[test]
    fn bad_input_is_an_error() {
        let mut e = two_walls();
        e.change_orders = vec![co(1, CoStatus::Approved, 42, 1.0)];
        assert_eq!(
            price_change_orders(&e).unwrap_err(),
            BidError::UnknownCondition(42)
        );
        e.change_orders = vec![co(1, CoStatus::Approved, 1, -500.0)];
        assert_eq!(
            price_change_orders(&e).unwrap_err(),
            BidError::NegativeQuantity(1)
        );
        e.change_orders = vec![
            co(4, CoStatus::Approved, 1, 1.0),
            co(4, CoStatus::Pending, 1, 1.0),
        ];
        assert_eq!(
            price_change_orders(&e).unwrap_err(),
            BidError::DuplicateChangeOrder(4)
        );
        e.change_orders = vec![co(1, CoStatus::Approved, 1, f64::NAN)];
        assert!(matches!(
            price_change_orders(&e).unwrap_err(),
            BidError::NotANumber(_)
        ));
        let mut dup = e.conditions[0].clone();
        dup.number = 2;
        e.change_orders = vec![ChangeOrder {
            number: 1,
            added: vec![dup],
            ..Default::default()
        }];
        assert_eq!(
            price_change_orders(&e).unwrap_err(),
            BidError::DuplicateCondition(2)
        );
        // An Add alternate not accepted is outside the contract.
        e.alternates = vec![Alternate {
            name: "Corridor".into(),
            conditions: vec![2],
            ..Default::default()
        }];
        e.change_orders = vec![co(1, CoStatus::Approved, 2, 1.0)];
        assert_eq!(
            price_change_orders(&e).unwrap_err(),
            BidError::UnknownCondition(2)
        );
    }
}
