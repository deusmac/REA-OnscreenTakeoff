//! The bid: items, Conditions with line grids, assemblies, subs, equipment, other and
//! markups, and `price` that turns it into totals (spec sections 2, 6, 8, 10, 11).

use serde::{Deserialize, Serialize};

use crate::labor::{crew_rate, labor_cost, CrewMember, PayrollClass};
use crate::markup::{
    apply_additional, price_section, AdditionalMarkup, AdditionalResult, Category, MarkupMethod,
    PerCategory, SectionCost, SectionMarkup, SectionPrice,
};
use crate::materials::{
    cost_use, material_bill, round_per_item, Component, ContainerRound, MaterialRef, MaterialTotal,
    MaterialUse, Mixture, UseKind, Variant,
};
use crate::qty::{item_qty, DirectQty, OcFactors, QtyInput, QtyMethod, QtySource, Uom};
use crate::BidError;

/// Bid options that change the math (QB-03-005).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Options {
    /// Labor uses the quantity with waste (QB-05-047, QB-03-006).
    #[serde(default)]
    pub labor_on_waste: bool,
    #[serde(default = "eight")]
    pub hours_per_day: f64,
    #[serde(default)]
    pub markup_method: MarkupMethod,
    /// Whole-container rounding for items priced by container (QB-09-011).
    #[serde(default)]
    pub container_round: ContainerRound,
}

fn eight() -> f64 {
    8.0
}

impl Default for Options {
    fn default() -> Self {
        Options {
            labor_on_waste: false,
            hours_per_day: 8.0,
            markup_method: MarkupMethod::Straight,
            container_round: ContainerRound::Off,
        }
    }
}

/// How material is priced (QB-05-089 to QB-05-093).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum MaterialPrice {
    /// price per `per` units (1, 100 or 1000): total = qty * price / per (QB-07-058).
    PerUnit { price: f64, per: f64 },
    /// price per container of `units` item units: total = qty / units * price.
    /// unknown QB-U-03: whether containers round up first; `Options::container_round`
    /// chooses (exact by default).
    PerContainer { price: f64, units: f64 },
}

/// Labor side of an item: production per hour for its crew (QB-05-098 to QB-05-104).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LaborSpec {
    pub per_hour: f64,
    pub crew: Vec<CrewMember>,
}

/// A bid-level item: material, labor or both, one UOM, one price and one waste factor
/// for the whole bid (QB-05-001, QB-05-016).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Item {
    pub code: String,
    pub description: String,
    pub uom: Uom,
    /// Default CSI section for lines that do not set one.
    pub section: String,
    #[serde(default)]
    pub labor_code: String,
    #[serde(default)]
    pub waste_pct: f64,
    #[serde(default)]
    pub material: Option<MaterialPrice>,
    #[serde(default)]
    pub labor: Option<LaborSpec>,
    #[serde(default)]
    pub oc_factors: Option<OcFactors>,
    /// Item default height in feet; overrides the Condition height (QB-05-054).
    #[serde(default)]
    pub default_height: Option<f64>,
    /// Sizes and styles, each with its own price (QB-05-069 to QB-05-081).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub variants: Vec<Variant>,
    /// Made of other items per a yield; replaces the item's own price (QB-05-083).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mixture: Option<Mixture>,
    /// Items added at a ratio per unit of this item (QB-05-032 to QB-05-034).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub chain: Vec<Component>,
}

/// One row of a Condition's item grid (QB-05-015, QB-07-051 to QB-07-053).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Line {
    pub item: String,
    #[serde(default)]
    pub qty_source: QtySource,
    #[serde(default)]
    pub method: QtyMethod,
    /// Feet. None means the item default height, then the Condition height.
    #[serde(default)]
    pub height: Option<f64>,
    /// Feet.
    #[serde(default)]
    pub on_center: f64,
    #[serde(default = "one")]
    pub layers: f64,
    #[serde(default)]
    pub direct: Option<DirectQty>,
    /// Production adjust, 100 = item rate (QB-10-007).
    #[serde(default = "hundred")]
    pub pct_base: f64,
    /// Section override for this line.
    #[serde(default)]
    pub section: Option<String>,
    /// Size or style of the item; None is the item's own price (QB-05-015, QB-05-073).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
}

fn one() -> f64 {
    1.0
}
fn hundred() -> f64 {
    100.0
}

impl Line {
    pub fn new(item: &str) -> Self {
        Line {
            item: item.into(),
            qty_source: QtySource::Q1,
            method: QtyMethod::default(),
            height: None,
            on_center: 0.0,
            layers: 1.0,
            direct: None,
            pct_base: 100.0,
            section: None,
            variant: None,
        }
    }
}

/// A priced building object (QB-07-001). Quantities come from takeoff (QB-06-019).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Condition {
    pub number: i64,
    pub name: String,
    #[serde(default)]
    pub quantities: [f64; 3],
    #[serde(default)]
    pub uoms: [Option<Uom>; 3],
    /// Feet.
    #[serde(default)]
    pub height: f64,
    #[serde(default)]
    pub lines: Vec<Line>,
}

/// A saved group of lines that keeps production and ratios, not costs (QB-04-032 to
/// QB-04-037). Lines without a height take the Condition height on insert.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Assembly {
    pub name: String,
    pub lines: Vec<Line>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum InsertMode {
    Append,
    Replace,
}

impl Condition {
    /// Inserts an assembly (QB-07-066 to QB-07-073). Prices come from the bid's items at
    /// pricing time, so nothing is copied but the lines.
    pub fn insert_assembly(&mut self, a: &Assembly, mode: InsertMode) {
        if mode == InsertMode::Replace {
            self.lines.clear();
        }
        self.lines.extend(a.lines.iter().cloned());
    }
}

/// A subcontractor quote; only accepted ones count (QB-02-023 to QB-02-027).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sub {
    pub name: String,
    pub section: String,
    pub amount: f64,
    #[serde(default)]
    pub net_adjust_pct: f64,
    #[serde(default)]
    pub accepted: bool,
}

impl Sub {
    /// adjusted = amount * (1 + net_adjust / 100).
    pub fn adjusted(&self) -> f64 {
        self.amount * (1.0 + self.net_adjust_pct / 100.0)
    }
}

/// An equipment or other-cost row: total = qty * rate, labor = qty * labor rate
/// (QB-02-029 to QB-02-032).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Charge {
    pub description: String,
    pub section: String,
    pub qty: f64,
    pub rate: f64,
    #[serde(default)]
    pub labor_rate: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Estimate {
    pub name: String,
    #[serde(default)]
    pub options: Options,
    #[serde(default)]
    pub payroll: Vec<PayrollClass>,
    #[serde(default)]
    pub items: Vec<Item>,
    #[serde(default)]
    pub conditions: Vec<Condition>,
    #[serde(default)]
    pub assemblies: Vec<Assembly>,
    #[serde(default)]
    pub subs: Vec<Sub>,
    #[serde(default)]
    pub equipment: Vec<Charge>,
    #[serde(default)]
    pub other: Vec<Charge>,
    #[serde(default)]
    pub sections: Vec<SectionMarkup>,
    #[serde(default)]
    pub additional: Vec<AdditionalMarkup>,
    /// Alternates priced apart from the base bid (QB-06-040 to QB-06-043).
    #[serde(default)]
    pub alternates: Vec<crate::alternates::Alternate>,
    /// Change orders priced against the contract (QB-06-040 to QB-06-043).
    #[serde(default)]
    pub change_orders: Vec<crate::change_orders::ChangeOrder>,
    /// Exclusions listed on the proposal (QB-13-001 to QB-13-009).
    #[serde(default)]
    pub exclusions: Vec<String>,
    /// Supplier quotes and item vendor categories (`supplier` module).
    #[serde(default, skip_serializing_if = "crate::supplier::QuoteBook::is_empty")]
    pub quotes: crate::supplier::QuoteBook,
    /// Optional cover letter printed ahead of the proposal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover_letter: Option<crate::report::CoverLetter>,
}

/// One priced line.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LineResult {
    pub item: String,
    pub description: String,
    /// Size or style priced on this line.
    pub variant: Option<String>,
    pub section: String,
    pub uom: Uom,
    /// Quantity with waste (what the grid shows).
    pub qty: f64,
    /// Quantity labor is figured on.
    pub labor_qty: f64,
    pub manual_qty: bool,
    pub material: f64,
    pub labor: f64,
    pub burden: f64,
    pub crew_hours: f64,
    pub man_hours: f64,
    /// material + labor, raw cost with no markups (QB-07-058).
    pub total: f64,
    /// Selling price share after section markups (allocated by category).
    pub selling: f64,
    /// Materials this line buys: its item, or its mixture components, then chained items.
    pub materials: Vec<MaterialUse>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ConditionResult {
    pub number: i64,
    pub name: String,
    pub quantities: [f64; 3],
    pub uoms: [Option<Uom>; 3],
    pub lines: Vec<LineResult>,
    pub material: f64,
    pub labor: f64,
    pub man_hours: f64,
    pub cost: f64,
    pub selling: f64,
    /// Selling / Qty 1 (QB-07-048); None when Qty 1 is zero.
    pub unit_price: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Priced {
    pub name: String,
    pub conditions: Vec<ConditionResult>,
    pub sections: Vec<SectionPrice>,
    pub direct: PerCategory,
    pub labor_burden: f64,
    pub man_hours: f64,
    pub selling_subtotal: f64,
    pub additional: Vec<AdditionalResult>,
    pub bid_total: f64,
    /// Material bill by item and size or style, with containers and extra quantity.
    pub bill: Vec<MaterialTotal>,
}

impl Priced {
    /// (overhead + profit) / burdened labor, the labor risk ratio (QB-12-xxx analysis).
    pub fn labor_risk(&self) -> Option<f64> {
        let burdened = self.direct.get(Category::Labor) + self.labor_burden;
        if burdened == 0.0 {
            return None;
        }
        let op: f64 = self
            .sections
            .iter()
            .map(|s| s.overhead.total() + s.profit.total())
            .sum();
        Some(op / burdened)
    }
}

impl Estimate {
    pub fn item(&self, code: &str) -> Option<&Item> {
        self.items.iter().find(|i| i.code == code)
    }

    pub fn from_json(text: &str) -> Result<Estimate, BidError> {
        serde_json::from_str(text).map_err(|e| BidError::Json(e.to_string()))
    }

    pub fn to_json(&self) -> Result<String, BidError> {
        serde_json::to_string_pretty(self).map_err(|e| BidError::Json(e.to_string()))
    }

    /// Prices one line of a Condition.
    pub fn price_line(&self, c: &Condition, l: &Line) -> Result<LineResult, BidError> {
        let item = self
            .item(&l.item)
            .ok_or_else(|| BidError::UnknownItem(l.item.clone()))?;
        let height = l.height.or(item.default_height).unwrap_or(c.height);
        let q = item_qty(
            l.method,
            &QtyInput {
                cond_qty: c.quantities[l.qty_source.index()],
                height,
                on_center: l.on_center,
                layers: l.layers,
                waste_pct: item.waste_pct,
                item_uom: item.uom,
                oc_factors: item.oc_factors,
                direct: l.direct,
            },
        )
        .map_err(|e| BidError::Line {
            condition: c.name.clone(),
            item: l.item.clone(),
            source: Box::new(e),
        })?;
        let variant = self.variant(&item.code, l.variant.as_deref())?;
        let mut materials = Vec::new();
        self.material_uses(
            &MaterialRef {
                item: item.code.clone(),
                variant: l.variant.clone(),
            },
            q.with_waste,
            UseKind::Own,
            0,
            &mut materials,
        )?;
        let whole = self.options.container_round == ContainerRound::PerLine;
        for u in &mut materials {
            cost_use(u, whole)?;
        }
        let material: f64 = materials.iter().map(|u| u.cost).sum();
        let labor_qty = if self.options.labor_on_waste {
            q.with_waste
        } else {
            q.base
        };
        let lab = match &item.labor {
            None => Default::default(),
            Some(spec) => {
                let crew = crew_rate(&spec.crew, &self.payroll)?;
                let per_hour = variant.and_then(|v| v.per_hour).unwrap_or(spec.per_hour);
                labor_cost(labor_qty, per_hour, l.pct_base, &crew)?
            }
        };
        Ok(LineResult {
            item: item.code.clone(),
            description: item.description.clone(),
            variant: l.variant.clone(),
            section: l.section.clone().unwrap_or_else(|| item.section.clone()),
            uom: item.uom,
            qty: q.with_waste,
            labor_qty,
            manual_qty: q.manual,
            material,
            labor: lab.wages,
            burden: lab.burden,
            crew_hours: lab.crew_hours,
            man_hours: lab.man_hours,
            total: material + lab.wages,
            selling: 0.0,
            materials,
        })
    }

    /// Prices the whole bid.
    pub fn price(&self) -> Result<Priced, BidError> {
        let mut costs: Vec<(String, SectionCost)> = Vec::new();
        fn slot<'a>(v: &'a mut Vec<(String, SectionCost)>, s: &str) -> &'a mut SectionCost {
            if let Some(i) = v.iter().position(|(n, _)| n == s) {
                &mut v[i].1
            } else {
                v.push((s.to_string(), SectionCost::default()));
                &mut v.last_mut().expect("just pushed").1
            }
        }
        let mut conditions = Vec::with_capacity(self.conditions.len());
        for c in &self.conditions {
            let mut lines = Vec::with_capacity(c.lines.len());
            for l in &c.lines {
                lines.push(self.price_line(c, l)?);
            }
            conditions.push((c, lines));
        }
        if self.options.container_round == ContainerRound::PerItem {
            round_per_item(conditions.iter_mut().flat_map(|(_, ls)| ls.iter_mut()));
        }
        for r in conditions.iter().flat_map(|(_, ls)| ls) {
            let s = slot(&mut costs, &r.section);
            s.direct.add(Category::Material, r.material);
            s.direct.add(Category::Labor, r.labor);
            s.labor_burden += r.burden;
            s.man_hours += r.man_hours;
        }
        let bill = material_bill(
            conditions.iter().flat_map(|(_, ls)| ls),
            self.options.container_round,
        );
        for sub in self.subs.iter().filter(|s| s.accepted) {
            slot(&mut costs, &sub.section)
                .direct
                .add(Category::Sub, sub.adjusted());
        }
        for (cat, rows) in [
            (Category::Equipment, &self.equipment),
            (Category::Other, &self.other),
        ] {
            for ch in rows {
                let s = slot(&mut costs, &ch.section);
                s.direct.add(cat, ch.qty * ch.rate);
                // shortcut: charge labor carries no burden or hours; add a payroll class
                // per row (QB-02-031) when JC needs it.
                s.direct.add(Category::Labor, ch.qty * ch.labor_rate);
            }
        }
        let mut sections = Vec::with_capacity(costs.len());
        for (name, cost) in &costs {
            let m = self
                .sections
                .iter()
                .find(|m| &m.section == name)
                .cloned()
                .unwrap_or_else(|| SectionMarkup {
                    section: name.clone(),
                    ..Default::default()
                });
            sections.push(price_section(&m, cost, self.options.markup_method)?);
        }
        // Allocate each section's selling price back to lines by category factor, so a
        // Condition shows a selling price and unit price (QB-07-047, QB-07-048).
        let mut out = Vec::with_capacity(conditions.len());
        for (c, mut lines) in conditions {
            for r in &mut lines {
                let sp = sections
                    .iter()
                    .find(|s| s.section == r.section)
                    .expect("every line section was priced");
                r.selling = r.material * sp.factor(Category::Material)
                    + r.labor * sp.factor(Category::Labor);
            }
            let material: f64 = lines.iter().map(|r| r.material).sum();
            let labor: f64 = lines.iter().map(|r| r.labor).sum();
            let selling: f64 = lines.iter().map(|r| r.selling).sum();
            out.push(ConditionResult {
                number: c.number,
                name: c.name.clone(),
                quantities: c.quantities,
                uoms: c.uoms,
                man_hours: lines.iter().map(|r| r.man_hours).sum(),
                material,
                labor,
                cost: material + labor,
                selling,
                unit_price: (c.quantities[0] != 0.0).then(|| selling / c.quantities[0]),
                lines,
            });
        }
        let mut direct = PerCategory::default();
        let mut labor_burden = 0.0;
        let mut man_hours = 0.0;
        for (_, c) in &costs {
            direct.add_all(&c.direct);
            labor_burden += c.labor_burden;
            man_hours += c.man_hours;
        }
        let selling_subtotal: f64 = sections.iter().map(|s| s.total).sum();
        let (additional, bid_total) =
            apply_additional(&self.additional, selling_subtotal, direct.total())?;
        Ok(Priced {
            name: self.name.clone(),
            conditions: out,
            sections,
            direct,
            labor_burden,
            man_hours,
            selling_subtotal,
            additional,
            bid_total,
            bill,
        })
    }

    /// Sets one profit percent on every section and category so the selling subtotal
    /// equals `target` (QB-11-005 to QB-11-009). Returns the percent.
    pub fn set_selling_price(&mut self, target: f64) -> Result<f64, BidError> {
        let priced = self.price()?;
        let mut pairs = Vec::new();
        for s in &priced.sections {
            let m = self
                .sections
                .iter()
                .find(|m| m.section == s.section)
                .cloned()
                .unwrap_or_else(|| SectionMarkup {
                    section: s.section.clone(),
                    ..Default::default()
                });
            let cost = SectionCost {
                direct: s.direct,
                labor_burden: s.labor_burden,
                man_hours: s.man_hours,
            };
            pairs.push((m, cost));
        }
        let pct = crate::markup::solve_common_profit(&pairs, self.options.markup_method, target)?;
        for (m, _) in pairs {
            let mut m = m;
            m.profit_pct = PerCategory::uniform(pct);
            match self.sections.iter_mut().find(|x| x.section == m.section) {
                Some(x) => *x = m,
                None => self.sections.push(m),
            }
        }
        Ok(pct)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::labor::Burden;
    use crate::markup::{AdditionalMethod, ApplyTo};

    fn close(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-6, "{a} != {b}");
    }

    /// A small interior partition bid with made-up prices.
    pub(crate) fn sample() -> Estimate {
        let mut e = Estimate {
            name: "Sample partitions".into(),
            payroll: vec![PayrollClass {
                name: "Framer".into(),
                base_wage: 30.0,
                burdens: vec![Burden::Percent(25.0)],
            }],
            ..Default::default()
        };
        e.items = vec![
            Item {
                code: "STUD-358-20".into(),
                description: "3-5/8 in 20 ga stud".into(),
                uom: Uom::LF,
                section: "09 22 16".into(),
                labor_code: "FRM".into(),
                waste_pct: 10.0,
                material: Some(MaterialPrice::PerUnit {
                    price: 0.80,
                    per: 1.0,
                }),
                labor: Some(LaborSpec {
                    per_hour: 100.0,
                    crew: vec![CrewMember {
                        class: "Framer".into(),
                        count: 1.0,
                    }],
                }),
                oc_factors: None,
                default_height: None,
                ..Default::default()
            },
            Item {
                code: "GWB-58X".into(),
                description: "5/8 in type X board".into(),
                uom: Uom::SF,
                section: "09 29 00".into(),
                labor_code: "HNG".into(),
                waste_pct: 5.0,
                material: Some(MaterialPrice::PerUnit {
                    price: 600.0,
                    per: 1000.0,
                }),
                labor: Some(LaborSpec {
                    per_hour: 60.0,
                    crew: vec![CrewMember {
                        class: "Framer".into(),
                        count: 1.0,
                    }],
                }),
                oc_factors: None,
                default_height: None,
                ..Default::default()
            },
        ];
        let stud = Line {
            on_center: 16.0 / 12.0,
            ..Line::new("STUD-358-20")
        };
        let board = Line {
            method: QtyMethod::Standard {
                horizontal: false,
                continuous: true,
            },
            layers: 2.0, // both sides
            ..Line::new("GWB-58X")
        };
        e.assemblies = vec![Assembly {
            name: "Wall type A".into(),
            lines: vec![stud, board],
        }];
        let mut c = Condition {
            number: 1,
            name: "Wall type A 10 ft".into(),
            quantities: [100.0, 0.0, 0.0],
            uoms: [Some(Uom::LF), None, None],
            height: 10.0,
            lines: vec![],
        };
        c.insert_assembly(&e.assemblies[0], InsertMode::Append);
        e.conditions = vec![c];
        e
    }

    /// QB-07-058 line math through quantity, material and labor.
    #[test]
    fn prices_line_grid() {
        let p = sample().price().unwrap();
        let c = &p.conditions[0];
        let stud = &c.lines[0];
        // 100 LF * 10 ft / 1.333 ft = 750 LF, +10% = 825
        close(stud.qty, 825.0);
        close(stud.labor_qty, 750.0);
        close(stud.material, 660.0);
        close(stud.crew_hours, 7.5);
        close(stud.labor, 225.0);
        close(stud.burden, 56.25);
        let board = &c.lines[1];
        // 100 * 10 * 2 = 2000 SF, +5% = 2100
        close(board.qty, 2100.0);
        close(board.material, 1260.0);
        close(board.labor, 2000.0 / 60.0 * 30.0);
        close(c.cost, 660.0 + 225.0 + 1260.0 + 1000.0);
        // No markups: selling = cost + burden only on labor.
        close(p.selling_subtotal, c.cost + 56.25 + 250.0);
    }

    /// QB-05-047: labor on waste.
    #[test]
    fn labor_on_waste_option() {
        let mut e = sample();
        e.options.labor_on_waste = true;
        let p = e.price().unwrap();
        close(p.conditions[0].lines[0].labor_qty, 825.0);
    }

    /// QB-05-054: item default height wins over the Condition height.
    #[test]
    fn item_default_height() {
        let mut e = sample();
        e.items[1].default_height = Some(8.0);
        let p = e.price().unwrap();
        close(p.conditions[0].lines[1].qty, 100.0 * 8.0 * 2.0 * 1.05);
    }

    /// QB-02-023 to QB-02-032, QB-08-064: subs, equipment, other, additional markups,
    /// and the condition unit price (QB-07-048).
    #[test]
    fn whole_bid_totals() {
        let mut e = sample();
        e.subs = vec![
            Sub {
                name: "Acoustical Co".into(),
                section: "09 51 00".into(),
                amount: 5000.0,
                net_adjust_pct: -2.0,
                accepted: true,
            },
            Sub {
                name: "Other bidder".into(),
                section: "09 51 00".into(),
                amount: 4000.0,
                net_adjust_pct: 0.0,
                accepted: false,
            },
        ];
        e.equipment = vec![Charge {
            description: "Scissor lift".into(),
            section: "09 29 00".into(),
            qty: 2.0,
            rate: 450.0,
            labor_rate: 0.0,
        }];
        e.sections = vec![SectionMarkup {
            section: "09 29 00".into(),
            overhead_pct: PerCategory::uniform(10.0),
            profit_pct: PerCategory::uniform(10.0),
            tax_pct: PerCategory::uniform(7.0),
            ..Default::default()
        }];
        e.additional = vec![AdditionalMarkup {
            description: "Bond".into(),
            method: AdditionalMethod::PerThousand(10.0),
            apply_to: ApplyTo::SellingSubtotal,
        }];
        let p = e.price().unwrap();
        close(p.direct.get(Category::Sub), 4900.0);
        close(p.direct.get(Category::Equipment), 900.0);
        let gwb = p.sections.iter().find(|s| s.section == "09 29 00").unwrap();
        // Material 1260 taxed 7% = 1348.2, * 1.1 * 1.1
        close(gwb.selling.get(Category::Material), 1348.2 * 1.21);
        close(p.bid_total, p.selling_subtotal * 1.01);
        let c = &p.conditions[0];
        close(c.unit_price.unwrap(), c.selling / 100.0);
        assert!(c.selling > c.cost);
        // Condition selling + subs + equipment selling = selling subtotal.
        let others: f64 = p
            .sections
            .iter()
            .map(|s| {
                s.selling.get(Category::Sub)
                    + s.selling.get(Category::Equipment)
                    + s.selling.get(Category::Other)
            })
            .sum();
        close(c.selling + others, p.selling_subtotal);
    }

    /// QB-11-005: typing a selling price back-solves one profit percent.
    #[test]
    fn set_selling_price() {
        let mut e = sample();
        e.sections = vec![SectionMarkup {
            section: "09 22 16".into(),
            overhead_pct: PerCategory::uniform(10.0),
            escalation_pct: PerCategory::uniform(3.0),
            ..Default::default()
        }];
        for method in [MarkupMethod::Straight, MarkupMethod::Gross] {
            e.options.markup_method = method;
            let pct = e.set_selling_price(6000.0).unwrap();
            assert!(pct > 0.0);
            close(e.price().unwrap().selling_subtotal, 6000.0);
        }
    }

    #[test]
    fn json_round_trip() {
        let e = sample();
        let back = Estimate::from_json(&e.to_json().unwrap()).unwrap();
        assert_eq!(back, e);
    }

    #[test]
    fn bad_input_is_an_error() {
        let mut e = sample();
        e.conditions[0].lines.push(Line::new("NOPE"));
        assert!(matches!(e.price(), Err(BidError::UnknownItem(_))));
        assert!(Estimate::from_json("{not json").is_err());
        let mut e = sample();
        e.conditions[0].lines[0].on_center = 0.0;
        assert!(matches!(e.price(), Err(BidError::Line { .. })));
    }
}
