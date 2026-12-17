//! Material rules on top of line quantities (spec section 5): sizes and styles with their
//! own prices, mixtures that explode into component items, chained items added at a
//! ratio, rounding to whole containers, and the material swap command.
//!
//! Each priced line carries a list of material uses. A plain item is one use of itself; a
//! mixture is one use per component; a chain adds uses after the lead. The bid's material
//! bill sums the uses by item and size or style.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::estimate::{Estimate, LineResult, MaterialPrice};
use crate::qty::Uom;
use crate::BidError;

/// A size or style of an item, priced on its own (QB-05-069 to QB-05-081). A variant does
/// not change the quantity, only the price and, when set, the labor production
/// (QB-05-079).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Variant {
    /// Shown after the item description, for example `25 ga` or `10 ft`.
    pub name: String,
    /// None uses the item's own price.
    #[serde(default)]
    pub material: Option<MaterialPrice>,
    /// Units per crew hour; None uses the item's production.
    #[serde(default)]
    pub per_hour: Option<f64>,
}

/// One component of a mixture or one chained item.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Component {
    pub item: String,
    #[serde(default)]
    pub variant: Option<String>,
    /// In the component's own UOM: per mixture yield for a mixture, per one unit of the
    /// lead item for a chain.
    pub qty: f64,
}

/// An item made of other items in fixed amounts per yield (QB-05-075, QB-05-083 to
/// QB-05-085). Its material cost is the cost of its components; its own price is not
/// used. Labor stays on the mixture item.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Mixture {
    /// Mixture quantity, in the mixture item's UOM, that the component amounts make.
    pub yield_qty: f64,
    pub parts: Vec<Component>,
}

impl Default for Mixture {
    fn default() -> Self {
        Mixture {
            yield_qty: 1.0,
            parts: Vec::new(),
        }
    }
}

/// Whole-container rounding for items priced by container (QB-09-011 to QB-09-013,
/// QB-U-03). Our own rule: the bid buys whole containers and shows the extra quantity,
/// instead of changing the waste factor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ContainerRound {
    /// Price the exact fraction of a container.
    #[default]
    Off,
    /// Each line (and each mixture or chain use on it) buys whole containers.
    PerLine,
    /// Each item and size or style buys whole containers once across the whole bid; the
    /// rounded cost is shared back to lines by quantity.
    PerItem,
}

impl ContainerRound {
    pub const ALL: [ContainerRound; 3] = [
        ContainerRound::Off,
        ContainerRound::PerLine,
        ContainerRound::PerItem,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ContainerRound::Off => "Exact (no rounding)",
            ContainerRound::PerLine => "Whole containers per line",
            ContainerRound::PerItem => "Whole containers per item, whole bid",
        }
    }
}

/// An item and, optionally, one of its sizes or styles.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub struct MaterialRef {
    pub item: String,
    #[serde(default)]
    pub variant: Option<String>,
}

impl MaterialRef {
    pub fn new(item: &str, variant: Option<&str>) -> Self {
        MaterialRef {
            item: item.into(),
            variant: variant.map(str::to_string),
        }
    }
}

impl fmt::Display for MaterialRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.variant {
            Some(v) => write!(f, "{} ({v})", self.item),
            None => write!(f, "{}", self.item),
        }
    }
}

/// Where a material use came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum UseKind {
    /// The line's own item.
    Own,
    /// A component of a mixture.
    Part,
    /// Added by a chain.
    Chained,
}

/// One material bought for a line.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MaterialUse {
    pub item: String,
    pub variant: Option<String>,
    pub description: String,
    pub uom: Uom,
    pub kind: UseKind,
    /// Quantity needed, in the item's UOM.
    pub qty: f64,
    #[serde(skip)]
    pub price: Option<MaterialPrice>,
    /// Containers bought (whole when rounded); None when not priced by container.
    pub containers: Option<f64>,
    /// Quantity paid for; above `qty` when containers round up.
    pub bought_qty: f64,
    /// bought_qty - qty.
    pub extra_qty: f64,
    pub cost: f64,
}

/// One row of the bid's material bill: an item and size or style across all lines.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MaterialTotal {
    pub item: String,
    pub variant: Option<String>,
    pub description: String,
    pub uom: Uom,
    pub qty: f64,
    pub containers: Option<f64>,
    pub bought_qty: f64,
    pub extra_qty: f64,
    pub cost: f64,
}

/// Nesting depth past which a mixture or chain is taken as a loop.
const MAX_DEPTH: usize = 8;
/// A container count within this of a whole number is that whole number, so float noise
/// never buys an extra box.
const WHOLE_EPS: f64 = 1e-9;

/// Whole containers needed for `exact` containers.
pub fn whole_containers(exact: f64) -> f64 {
    let r = exact.round();
    if (exact - r).abs() < WHOLE_EPS {
        r
    } else {
        exact.ceil()
    }
}

/// Sets cost, containers, bought and extra quantity on a use. With `whole`, a container
/// priced use buys whole containers (QB-09-011, QB-05-093).
pub(crate) fn cost_use(u: &mut MaterialUse, whole: bool) -> Result<(), BidError> {
    match u.price {
        None => {
            u.containers = None;
            u.bought_qty = u.qty;
            u.cost = 0.0;
        }
        Some(MaterialPrice::PerUnit { price, per }) => {
            if per <= 0.0 {
                return Err(BidError::BadPricePer(u.item.clone()));
            }
            u.containers = None;
            u.bought_qty = u.qty;
            u.cost = u.qty * price / per;
        }
        Some(MaterialPrice::PerContainer { price, units }) => {
            if units <= 0.0 {
                return Err(BidError::BadPricePer(u.item.clone()));
            }
            if whole {
                let c = whole_containers(u.qty / units);
                u.containers = Some(c);
                u.bought_qty = c * units;
                u.cost = c * price;
            } else {
                u.containers = Some(u.qty / units);
                u.bought_qty = u.qty;
                u.cost = u.qty / units * price;
            }
        }
    }
    u.extra_qty = u.bought_qty - u.qty;
    Ok(())
}

impl Estimate {
    /// The named size or style of an item, or None for the item itself.
    pub fn variant(&self, item: &str, variant: Option<&str>) -> Result<Option<&Variant>, BidError> {
        let it = self
            .item(item)
            .ok_or_else(|| BidError::UnknownItem(item.to_string()))?;
        match variant {
            None => Ok(None),
            Some(v) => it
                .variants
                .iter()
                .find(|x| x.name == v)
                .map(Some)
                .ok_or_else(|| BidError::UnknownVariant {
                    item: item.to_string(),
                    variant: v.to_string(),
                }),
        }
    }

    /// Material uses for `qty` of an item: itself or its mixture components, then its
    /// chained items (QB-05-032 to QB-05-034, QB-05-083 to QB-05-085). Costs are not set.
    pub(crate) fn material_uses(
        &self,
        r: &MaterialRef,
        qty: f64,
        kind: UseKind,
        depth: usize,
        out: &mut Vec<MaterialUse>,
    ) -> Result<(), BidError> {
        if depth > MAX_DEPTH {
            return Err(BidError::MixtureLoop(r.item.clone()));
        }
        let it = self
            .item(&r.item)
            .ok_or_else(|| BidError::UnknownItem(r.item.clone()))?;
        let v = self.variant(&r.item, r.variant.as_deref())?;
        match &it.mixture {
            Some(m) if !m.parts.is_empty() => {
                if m.yield_qty <= 0.0 || !m.yield_qty.is_finite() {
                    return Err(BidError::ZeroYield(it.code.clone()));
                }
                for p in &m.parts {
                    let pr = MaterialRef {
                        item: p.item.clone(),
                        variant: p.variant.clone(),
                    };
                    self.material_uses(
                        &pr,
                        qty / m.yield_qty * p.qty,
                        UseKind::Part,
                        depth + 1,
                        out,
                    )?;
                }
            }
            _ => {
                let price = v.and_then(|v| v.material).or(it.material);
                if price.is_some() {
                    out.push(MaterialUse {
                        item: it.code.clone(),
                        variant: r.variant.clone(),
                        description: match &r.variant {
                            Some(n) => format!("{} {n}", it.description),
                            None => it.description.clone(),
                        },
                        uom: it.uom,
                        kind,
                        qty,
                        price,
                        containers: None,
                        bought_qty: qty,
                        extra_qty: 0.0,
                        cost: 0.0,
                    });
                }
            }
        }
        // shortcut: chained items add material only, their labor is taken as part of the
        // lead's production; add chained labor when a real bid needs it.
        for c in &it.chain {
            let cr = MaterialRef {
                item: c.item.clone(),
                variant: c.variant.clone(),
            };
            self.material_uses(&cr, qty * c.qty, UseKind::Chained, depth + 1, out)?;
        }
        Ok(())
    }
}

/// Whole containers per item and size or style across the whole bid (QB-09-014: the
/// rounding belongs to the item across the bid, not to one area). The rounded cost goes
/// back to each use by its share of the quantity; line material and total follow.
pub(crate) fn round_per_item<'a>(lines: impl Iterator<Item = &'a mut LineResult>) {
    let mut lines: Vec<&mut LineResult> = lines.collect();
    let mut groups: Vec<(String, Option<String>, f64)> = Vec::new();
    for l in lines.iter() {
        for u in &l.materials {
            if matches!(u.price, Some(MaterialPrice::PerContainer { .. })) {
                match groups
                    .iter_mut()
                    .find(|g| g.0 == u.item && g.1 == u.variant)
                {
                    Some(g) => g.2 += u.qty,
                    None => groups.push((u.item.clone(), u.variant.clone(), u.qty)),
                }
            }
        }
    }
    for l in lines.iter_mut() {
        for u in &mut l.materials {
            let Some(MaterialPrice::PerContainer { price, units }) = u.price else {
                continue;
            };
            let total = groups
                .iter()
                .find(|g| g.0 == u.item && g.1 == u.variant)
                .map_or(0.0, |g| g.2);
            if total == 0.0 || units <= 0.0 {
                continue;
            }
            let whole = whole_containers(total / units);
            let share = u.qty / total;
            u.containers = Some(whole * share);
            u.bought_qty = whole * units * share;
            u.extra_qty = u.bought_qty - u.qty;
            u.cost = whole * price * share;
        }
        l.material = l.materials.iter().map(|u| u.cost).sum();
        l.total = l.material + l.labor;
    }
}

/// The bid's material bill: one row per item and size or style, in first-use order.
pub fn material_bill<'a>(
    lines: impl Iterator<Item = &'a LineResult>,
    round: ContainerRound,
) -> Vec<MaterialTotal> {
    let mut out: Vec<MaterialTotal> = Vec::new();
    for u in lines.flat_map(|l| &l.materials) {
        let row = match out
            .iter_mut()
            .position(|t| t.item == u.item && t.variant == u.variant)
        {
            Some(i) => &mut out[i],
            None => {
                out.push(MaterialTotal {
                    item: u.item.clone(),
                    variant: u.variant.clone(),
                    description: u.description.clone(),
                    uom: u.uom,
                    qty: 0.0,
                    containers: None,
                    bought_qty: 0.0,
                    extra_qty: 0.0,
                    cost: 0.0,
                });
                out.last_mut().expect("just pushed")
            }
        };
        row.qty += u.qty;
        row.bought_qty += u.bought_qty;
        row.extra_qty += u.extra_qty;
        row.cost += u.cost;
        if let Some(c) = u.containers {
            *row.containers.get_or_insert(0.0) += c;
        }
    }
    if round == ContainerRound::PerItem {
        // Shares add back to whole numbers up to float noise; show the whole count.
        for t in &mut out {
            if let Some(c) = &mut t.containers {
                *c = c.round();
            }
        }
    }
    out
}

/// Which Conditions a swap touches.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum SwapScope {
    #[default]
    All,
    /// Condition numbers.
    Conditions(Vec<i64>),
}

/// One line a swap changed.
#[derive(Debug, Clone, PartialEq)]
pub struct SwapChange {
    pub condition: i64,
    pub condition_name: String,
    pub line: usize,
    pub from: MaterialRef,
    pub to: MaterialRef,
    pub material_before: f64,
    pub material_after: f64,
}

/// What a material swap did.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SwapReport {
    pub changes: Vec<SwapChange>,
    pub bid_before: f64,
    pub bid_after: f64,
}

impl SwapReport {
    /// Plain-text report, one line per changed line plus the bid change.
    pub fn lines(&self) -> Vec<String> {
        if self.changes.is_empty() {
            return vec!["Nothing to swap: no line in scope uses that material.".into()];
        }
        let mut v: Vec<String> = self
            .changes
            .iter()
            .map(|c| {
                format!(
                    "{} {}, line {}: {} to {}, material {:.2} to {:.2}",
                    c.condition,
                    c.condition_name,
                    c.line + 1,
                    c.from,
                    c.to,
                    c.material_before,
                    c.material_after
                )
            })
            .collect();
        v.push(format!(
            "{} line(s) changed. Bid total {:.2} to {:.2} ({:+.2})",
            self.changes.len(),
            self.bid_before,
            self.bid_after,
            self.bid_after - self.bid_before
        ));
        v
    }
}

/// Replaces one material (an item, or one size or style of it when `from.variant` is set)
/// with another on every line in scope, then reprices (QB-09-002 to QB-09-008,
/// QB-02-052). Quantity, method and production stay; the line keeps its old section
/// (QB-09-006). Both items must share a UOM (QB-09-004). Nothing changes on error.
pub fn swap_material(
    est: &mut Estimate,
    from: &MaterialRef,
    to: &MaterialRef,
    scope: &SwapScope,
) -> Result<SwapReport, BidError> {
    let a = est
        .item(&from.item)
        .ok_or_else(|| BidError::UnknownItem(from.item.clone()))?;
    est.variant(&from.item, from.variant.as_deref())?;
    let b = est
        .item(&to.item)
        .ok_or_else(|| BidError::UnknownItem(to.item.clone()))?;
    est.variant(&to.item, to.variant.as_deref())?;
    if a.uom != b.uom {
        return Err(BidError::SwapIncompatible(format!(
            "{} is {} and {} is {}",
            a.code,
            a.uom.label(),
            b.code,
            b.uom.label()
        )));
    }
    if let SwapScope::Conditions(nums) = scope {
        for n in nums {
            if !est.conditions.iter().any(|c| c.number == *n) {
                return Err(BidError::UnknownCondition(*n));
            }
        }
    }
    let old_section = a.section.clone();
    let before = est.price()?;
    let mut next = est.clone();
    let mut hits = Vec::new();
    for (ci, c) in next.conditions.iter_mut().enumerate() {
        if let SwapScope::Conditions(nums) = scope {
            if !nums.contains(&c.number) {
                continue;
            }
        }
        for (li, l) in c.lines.iter_mut().enumerate() {
            let matches =
                l.item == from.item && (from.variant.is_none() || l.variant == from.variant);
            if !matches || (l.item == to.item && l.variant == to.variant) {
                continue;
            }
            let was = MaterialRef {
                item: l.item.clone(),
                variant: l.variant.clone(),
            };
            if l.section.is_none() && b.section != old_section {
                l.section = Some(old_section.clone());
            }
            l.item = to.item.clone();
            l.variant = to.variant.clone();
            hits.push((ci, li, was));
        }
    }
    let after = next.price()?;
    let changes = hits
        .into_iter()
        .map(|(ci, li, was)| SwapChange {
            condition: next.conditions[ci].number,
            condition_name: next.conditions[ci].name.clone(),
            line: li,
            from: was,
            to: to.clone(),
            material_before: before.conditions[ci].lines[li].material,
            material_after: after.conditions[ci].lines[li].material,
        })
        .collect();
    *est = next;
    Ok(SwapReport {
        changes,
        bid_before: before.bid_total,
        bid_after: after.bid_total,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::estimate::tests::sample;
    use crate::estimate::{Condition, Item, Line};
    use crate::qty::QtyMethod;

    fn close(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-6, "{a} != {b}");
    }

    /// Screws by the box of 1,000 at 12.00 a box, one line per Condition.
    fn screws(qtys: &[f64]) -> Estimate {
        let mut e = Estimate {
            name: "Screws".into(),
            ..Default::default()
        };
        e.items.push(Item {
            code: "SCR".into(),
            description: "Drywall screw".into(),
            uom: Uom::EA,
            section: "09 29 00".into(),
            material: Some(MaterialPrice::PerContainer {
                price: 12.0,
                units: 1000.0,
            }),
            ..Default::default()
        });
        for (i, q) in qtys.iter().enumerate() {
            e.conditions.push(Condition {
                number: i as i64 + 1,
                name: format!("Area {}", i + 1),
                quantities: [*q, 0.0, 0.0],
                uoms: [Some(Uom::EA), None, None],
                height: 0.0,
                lines: vec![Line {
                    method: QtyMethod::ConditionQty,
                    ..Line::new("SCR")
                }],
            });
        }
        e
    }

    /// QB-05-093, QB-U-03: exact containers when rounding is off.
    #[test]
    fn containers_exact_by_default() {
        let p = screws(&[1500.0, 700.0]).price().unwrap();
        close(p.conditions[0].lines[0].material, 18.0);
        close(p.direct.get(crate::Category::Material), 26.4);
        let bill = &p.bill[0];
        close(bill.containers.unwrap(), 2.2);
        close(bill.extra_qty, 0.0);
    }

    /// QB-09-011: whole containers per line, extra shown.
    #[test]
    fn containers_round_per_line() {
        let mut e = screws(&[1500.0, 700.0]);
        e.options.container_round = ContainerRound::PerLine;
        let p = e.price().unwrap();
        let a = &p.conditions[0].lines[0];
        close(a.material, 24.0);
        close(a.materials[0].containers.unwrap(), 2.0);
        close(a.materials[0].extra_qty, 500.0);
        close(p.conditions[1].lines[0].material, 12.0);
        let bill = &p.bill[0];
        close(bill.containers.unwrap(), 3.0);
        close(bill.bought_qty, 3000.0);
        close(bill.extra_qty, 800.0);
        close(bill.cost, 36.0);
    }

    /// QB-09-014: whole containers once per item across the bid, cost shared by quantity.
    #[test]
    fn containers_round_per_item() {
        let mut e = screws(&[1500.0, 700.0]);
        e.options.container_round = ContainerRound::PerItem;
        let p = e.price().unwrap();
        // 2,200 needed, 3 boxes = 36.00, shared 15/22 and 7/22.
        close(p.conditions[0].lines[0].material, 36.0 * 1500.0 / 2200.0);
        close(p.conditions[1].lines[0].material, 36.0 * 700.0 / 2200.0);
        close(p.direct.get(crate::Category::Material), 36.0);
        let bill = &p.bill[0];
        assert_eq!(bill.containers, Some(3.0));
        close(bill.extra_qty, 800.0);
        close(bill.cost, 36.0);
    }

    /// Float noise does not buy an extra box: 3.0000000001 boxes is 3.
    #[test]
    fn whole_containers_ignore_noise() {
        assert_eq!(whole_containers(3.0 + 1e-12), 3.0);
        assert_eq!(whole_containers(3.01), 4.0);
        assert_eq!(whole_containers(0.0), 0.0);
    }

    fn studs_with_gauges() -> Estimate {
        let mut e = sample();
        e.items[0].variants = vec![
            Variant {
                name: "25 ga".into(),
                material: Some(MaterialPrice::PerUnit {
                    price: 0.50,
                    per: 1.0,
                }),
                per_hour: Some(125.0),
            },
            Variant {
                name: "18 ga".into(),
                material: Some(MaterialPrice::PerUnit {
                    price: 1.20,
                    per: 1.0,
                }),
                per_hour: None,
            },
        ];
        e
    }

    /// QB-05-072, QB-05-079: a style changes price and production, not quantity.
    #[test]
    fn variant_prices_line() {
        let mut e = studs_with_gauges();
        e.conditions[0].lines[0].variant = Some("25 ga".into());
        let p = e.price().unwrap();
        let l = &p.conditions[0].lines[0];
        close(l.qty, 825.0);
        close(l.material, 825.0 * 0.5);
        close(l.crew_hours, 750.0 / 125.0);
        assert_eq!(l.variant.as_deref(), Some("25 ga"));
        assert_eq!(p.bill[0].description, "3-5/8 in 20 ga stud 25 ga");
        e.conditions[0].lines[0].variant = Some("18 ga".into());
        let p = e.price().unwrap();
        close(p.conditions[0].lines[0].material, 825.0 * 1.2);
        close(p.conditions[0].lines[0].crew_hours, 7.5);
    }

    /// QB-09-002 to QB-09-008: swap one size bid-wide, quantities stay, report the change.
    #[test]
    fn swap_variant_whole_bid() {
        let mut e = studs_with_gauges();
        let mut c2 = e.conditions[0].clone();
        c2.number = 2;
        c2.name = "Wall type A 12 ft".into();
        c2.height = 12.0;
        e.conditions.push(c2);
        let r = swap_material(
            &mut e,
            &MaterialRef::new("STUD-358-20", None),
            &MaterialRef::new("STUD-358-20", Some("18 ga")),
            &SwapScope::All,
        )
        .unwrap();
        assert_eq!(r.changes.len(), 2);
        close(r.changes[0].material_before, 660.0);
        close(r.changes[0].material_after, 990.0);
        assert!(r.bid_after > r.bid_before);
        assert!(e
            .conditions
            .iter()
            .all(|c| c.lines[0].variant.as_deref() == Some("18 ga")));
        close(e.price().unwrap().bid_total, r.bid_after);
        assert!(r.lines().last().unwrap().contains("2 line(s) changed"));
        // Swapping only the 18 ga size back in Condition 2 leaves Condition 1 alone.
        let r = swap_material(
            &mut e,
            &MaterialRef::new("STUD-358-20", Some("18 ga")),
            &MaterialRef::new("STUD-358-20", Some("25 ga")),
            &SwapScope::Conditions(vec![2]),
        )
        .unwrap();
        assert_eq!(r.changes.len(), 1);
        assert_eq!(e.conditions[0].lines[0].variant.as_deref(), Some("18 ga"));
        assert_eq!(e.conditions[1].lines[0].variant.as_deref(), Some("25 ga"));
    }

    /// QB-09-004, QB-09-006: another item of the same UOM keeps the line's section; a UOM
    /// mismatch is refused and changes nothing.
    #[test]
    fn swap_item_keeps_section_and_checks_uom() {
        let mut e = sample();
        let mut alt = e.items[0].clone();
        alt.code = "STUD-358-25".into();
        alt.section = "09 99 99".into();
        alt.material = Some(MaterialPrice::PerUnit {
            price: 0.40,
            per: 1.0,
        });
        e.items.push(alt);
        let r = swap_material(
            &mut e,
            &MaterialRef::new("STUD-358-20", None),
            &MaterialRef::new("STUD-358-25", None),
            &SwapScope::All,
        )
        .unwrap();
        assert_eq!(r.changes.len(), 1);
        close(r.changes[0].material_after, 825.0 * 0.4);
        let l = &e.conditions[0].lines[0];
        assert_eq!(l.item, "STUD-358-25");
        assert_eq!(l.section.as_deref(), Some("09 22 16"));
        let before = e.clone();
        let err = swap_material(
            &mut e,
            &MaterialRef::new("STUD-358-25", None),
            &MaterialRef::new("GWB-58X", None),
            &SwapScope::All,
        );
        assert!(matches!(err, Err(BidError::SwapIncompatible(_))));
        assert_eq!(e, before);
        let none = swap_material(
            &mut e,
            &MaterialRef::new("GWB-58X", None),
            &MaterialRef::new("GWB-58X", None),
            &SwapScope::All,
        )
        .unwrap();
        assert!(none.changes.is_empty());
        assert!(none.lines()[0].starts_with("Nothing to swap"));
    }

    /// Board finish as a mixture: per 1,000 SF, 2 buckets of mud and 1.5 rolls of tape.
    fn with_finish_mixture() -> Estimate {
        let mut e = sample();
        e.items.push(Item {
            code: "MUD".into(),
            description: "Joint compound, 5 gal".into(),
            uom: Uom::EA,
            section: "09 29 00".into(),
            material: Some(MaterialPrice::PerUnit {
                price: 18.0,
                per: 1.0,
            }),
            ..Default::default()
        });
        e.items.push(Item {
            code: "TAPE".into(),
            description: "Paper tape, 500 ft roll".into(),
            uom: Uom::EA,
            section: "09 29 00".into(),
            material: Some(MaterialPrice::PerUnit {
                price: 4.0,
                per: 1.0,
            }),
            ..Default::default()
        });
        e.items.push(Item {
            code: "FIN".into(),
            description: "Level 4 finish".into(),
            uom: Uom::SF,
            section: "09 29 00".into(),
            mixture: Some(Mixture {
                yield_qty: 1000.0,
                parts: vec![
                    Component {
                        item: "MUD".into(),
                        variant: None,
                        qty: 2.0,
                    },
                    Component {
                        item: "TAPE".into(),
                        variant: None,
                        qty: 1.5,
                    },
                ],
            }),
            ..Default::default()
        });
        e.conditions[0].lines.push(Line {
            method: QtyMethod::Standard {
                horizontal: false,
                continuous: true,
            },
            layers: 2.0,
            ..Line::new("FIN")
        });
        e
    }

    /// QB-05-083 to QB-05-085, QB-U-11: a mixture explodes into components per yield.
    #[test]
    fn mixture_explodes_into_components() {
        let p = with_finish_mixture().price().unwrap();
        let l = &p.conditions[0].lines[2];
        // 2,000 SF of finish = 4 buckets and 3 rolls.
        assert_eq!(l.materials.len(), 2);
        assert_eq!(l.materials[0].kind, UseKind::Part);
        close(l.materials[0].qty, 4.0);
        close(l.materials[1].qty, 3.0);
        close(l.material, 4.0 * 18.0 + 3.0 * 4.0);
        let mud = p.bill.iter().find(|t| t.item == "MUD").unwrap();
        close(mud.qty, 4.0);
        assert!(p.bill.iter().all(|t| t.item != "FIN"));
    }

    /// Mixture components priced by container round like any other use.
    #[test]
    fn mixture_components_round_to_containers() {
        let mut e = with_finish_mixture();
        let tape = e.items.iter_mut().find(|i| i.code == "TAPE").unwrap();
        tape.material = Some(MaterialPrice::PerContainer {
            price: 40.0,
            units: 12.0,
        });
        e.options.container_round = ContainerRound::PerLine;
        let p = e.price().unwrap();
        let t = &p.conditions[0].lines[2].materials[1];
        close(t.containers.unwrap(), 1.0);
        close(t.extra_qty, 9.0);
        close(t.cost, 40.0);
    }

    /// QB-05-032 to QB-05-034: each stud LF adds track at a ratio; chains stack on
    /// mixtures and on themselves.
    #[test]
    fn chain_adds_items_at_ratio() {
        let mut e = sample();
        let mut track = e.items[0].clone();
        track.code = "TRK".into();
        track.description = "Track".into();
        track.chain.clear();
        track.material = Some(MaterialPrice::PerUnit {
            price: 0.60,
            per: 1.0,
        });
        e.items.push(track);
        e.items[0].chain = vec![Component {
            item: "TRK".into(),
            variant: None,
            qty: 0.25,
        }];
        let p = e.price().unwrap();
        let l = &p.conditions[0].lines[0];
        assert_eq!(l.materials.len(), 2);
        assert_eq!(l.materials[1].kind, UseKind::Chained);
        close(l.materials[1].qty, 825.0 * 0.25);
        close(l.material, 660.0 + 825.0 * 0.25 * 0.6);
        // Labor stays on the lead.
        close(l.crew_hours, 7.5);
    }

    #[test]
    fn bad_input_is_an_error() {
        let mut e = sample();
        e.conditions[0].lines[0].variant = Some("nope".into());
        assert!(matches!(e.price(), Err(BidError::UnknownVariant { .. })));
        // A mixture that contains itself is a loop.
        let mut e = with_finish_mixture();
        let fin = e.items.iter_mut().find(|i| i.code == "FIN").unwrap();
        fin.mixture.as_mut().unwrap().parts.push(Component {
            item: "FIN".into(),
            variant: None,
            qty: 1.0,
        });
        assert!(matches!(e.price(), Err(BidError::MixtureLoop(_))));
        let mut e = with_finish_mixture();
        let fin = e.items.iter_mut().find(|i| i.code == "FIN").unwrap();
        fin.mixture.as_mut().unwrap().yield_qty = 0.0;
        assert!(matches!(e.price(), Err(BidError::ZeroYield(_))));
        let mut e = sample();
        e.items[0].chain = vec![Component {
            item: "GONE".into(),
            variant: None,
            qty: 1.0,
        }];
        assert!(matches!(e.price(), Err(BidError::UnknownItem(_))));
        let mut e = sample();
        assert!(matches!(
            swap_material(
                &mut e,
                &MaterialRef::new("STUD-358-20", None),
                &MaterialRef::new("STUD-358-20", None),
                &SwapScope::Conditions(vec![99]),
            ),
            Err(BidError::UnknownCondition(99))
        ));
        let mut u = MaterialUse {
            item: "X".into(),
            variant: None,
            description: String::new(),
            uom: Uom::EA,
            kind: UseKind::Own,
            qty: 1.0,
            price: Some(MaterialPrice::PerContainer {
                price: 1.0,
                units: 0.0,
            }),
            containers: None,
            bought_qty: 0.0,
            extra_qty: 0.0,
            cost: 0.0,
        };
        assert!(matches!(
            cost_use(&mut u, true),
            Err(BidError::BadPricePer(_))
        ));
    }

    /// Old estimates without the new fields still load and price the same.
    #[test]
    fn old_json_loads() {
        let mut v: serde_json::Value = serde_json::from_str(&sample().to_json().unwrap()).unwrap();
        for it in v["items"].as_array_mut().unwrap() {
            let o = it.as_object_mut().unwrap();
            o.remove("variants");
            o.remove("mixture");
            o.remove("chain");
        }
        v["options"]
            .as_object_mut()
            .unwrap()
            .remove("container_round");
        let e = Estimate::from_json(&v.to_string()).unwrap();
        assert_eq!(e, sample());
    }
}
