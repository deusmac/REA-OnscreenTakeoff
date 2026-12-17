//! Indirect expenses, section markups, additional markups and selling price back-solve
//! (spec section 11, QB-08-003 to QB-08-070, QB-11-005 to QB-11-013).

use serde::{Deserialize, Serialize};

use crate::BidError;

/// The five direct cost categories (QB-08-003).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Category {
    Material,
    Labor,
    Sub,
    Equipment,
    Other,
}

impl Category {
    pub const ALL: [Category; 5] = [
        Category::Material,
        Category::Labor,
        Category::Sub,
        Category::Equipment,
        Category::Other,
    ];

    pub fn index(self) -> usize {
        self as usize
    }

    pub fn label(self) -> &'static str {
        match self {
            Category::Material => "Material",
            Category::Labor => "Labor",
            Category::Sub => "Subs",
            Category::Equipment => "Equipment",
            Category::Other => "Other",
        }
    }
}

/// One value per category, indexed by `Category::index`.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct PerCategory(pub [f64; 5]);

impl PerCategory {
    pub fn get(&self, c: Category) -> f64 {
        self.0[c.index()]
    }
    pub fn add(&mut self, c: Category, v: f64) {
        self.0[c.index()] += v;
    }
    pub fn total(&self) -> f64 {
        self.0.iter().sum()
    }
    pub fn uniform(v: f64) -> Self {
        PerCategory([v; 5])
    }
    pub fn add_all(&mut self, other: &PerCategory) {
        for i in 0..5 {
            self.0[i] += other.0[i];
        }
    }
}

/// Straight or gross markup, chosen per bid (QB-08-015, QB-08-016).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum MarkupMethod {
    /// added = base * pct.
    #[default]
    Straight,
    /// marked = base / (1 - pct).
    Gross,
}

/// Markup amount on `base` at `pct` percent.
pub fn markup_amount(base: f64, pct: f64, method: MarkupMethod) -> Result<f64, BidError> {
    match method {
        MarkupMethod::Straight => Ok(base * pct / 100.0),
        MarkupMethod::Gross => {
            if pct >= 100.0 {
                return Err(BidError::GrossMarkupTooHigh(pct));
            }
            Ok(base / (1.0 - pct / 100.0) - base)
        }
    }
}

/// How an indirect expense is computed (QB-08-019 to QB-08-053, simplified).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum IndirectMethod {
    /// Percent of the section's material dollars (stock, clean by material cost).
    PctOfMaterial(f64),
    /// Percent of the section's labor wages (supervision by labor cost).
    PctOfLabor(f64),
    /// Percent of the section's man-hours, costed at an hourly rate (stock, clean or
    /// supervision by labor hours).
    PctOfHours { pct: f64, rate: f64 },
    /// A fixed amount.
    Amount(f64),
}

/// An indirect expense row (Stock, Clean, Supervision). Posts to material or labor; the
/// markup flag decides whether overhead and profit apply to it (QB-08-019).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Indirect {
    pub name: String,
    pub method: IndirectMethod,
    pub posts_to: Category,
    #[serde(default = "yes")]
    pub marked_up: bool,
}

fn yes() -> bool {
    true
}

/// Markups for one CSI section (QB-08-055 to QB-08-063).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct SectionMarkup {
    pub section: String,
    #[serde(default)]
    pub indirects: Vec<Indirect>,
    /// Percent per category; can be negative (QB-08-056).
    #[serde(default)]
    pub escalation_pct: PerCategory,
    /// Sales tax on material, subs, equipment, other. The labor slot is ignored: labor
    /// burden comes from payroll (QB-08-058).
    #[serde(default)]
    pub tax_pct: PerCategory,
    #[serde(default)]
    pub overhead_pct: PerCategory,
    #[serde(default)]
    pub profit_pct: PerCategory,
    /// Per diem dollars per man-hour, added after markups (QB-08-004).
    #[serde(default)]
    pub per_diem_per_hour: f64,
}

/// Direct inputs to a section's markup.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct SectionCost {
    pub direct: PerCategory,
    /// Payroll burden dollars on the section's labor.
    pub labor_burden: f64,
    pub man_hours: f64,
}

/// A section priced through every markup step.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct SectionPrice {
    pub section: String,
    pub direct: PerCategory,
    pub indirect: PerCategory,
    pub escalation: PerCategory,
    pub tax: PerCategory,
    pub overhead: PerCategory,
    pub profit: PerCategory,
    pub per_diem: f64,
    pub man_hours: f64,
    /// Payroll burden dollars the labor tax line was built from.
    pub labor_burden: f64,
    /// Selling price per category before per diem.
    pub selling: PerCategory,
    /// Section selling price including per diem.
    pub total: f64,
}

impl SectionPrice {
    /// Selling price over direct cost for a category; 1 when there is no cost.
    pub fn factor(&self, c: Category) -> f64 {
        let d = self.direct.get(c);
        if d == 0.0 {
            1.0
        } else {
            self.selling.get(c) / d
        }
    }
}

/// Order per category (QB-08-003, QB-08-054): direct, indirects, escalation, tax (labor:
/// burden), overhead, profit; per diem last.
///
/// unknown QB-U-04: whether escalation and tax come before overhead. We put them first so
/// overhead and profit are earned on them; change here once a real export settles it.
/// unknown QB-U-07: supervision posted to labor gets no burden here (only payroll burden
/// of the drawn labor does).
pub fn price_section(
    m: &SectionMarkup,
    cost: &SectionCost,
    method: MarkupMethod,
) -> Result<SectionPrice, BidError> {
    let mut p = SectionPrice {
        section: m.section.clone(),
        direct: cost.direct,
        man_hours: cost.man_hours,
        labor_burden: cost.labor_burden,
        ..Default::default()
    };
    // Indirects that are not marked up are added after overhead and profit.
    let mut unmarked = PerCategory::default();
    for ind in &m.indirects {
        if !matches!(ind.posts_to, Category::Material | Category::Labor) {
            return Err(BidError::IndirectCategory(ind.name.clone()));
        }
        let v = indirect_value(ind.method, &cost.direct, cost.man_hours);
        p.indirect.add(ind.posts_to, v);
        if !ind.marked_up {
            unmarked.add(ind.posts_to, v);
        }
    }
    for c in Category::ALL {
        let cost_c = p.direct.get(c) + p.indirect.get(c) - unmarked.get(c);
        let esc = cost_c * m.escalation_pct.get(c) / 100.0;
        let tax = match c {
            Category::Labor => {
                // Burden scales with escalation like the wages it sits on.
                cost.labor_burden * (1.0 + m.escalation_pct.get(c) / 100.0)
            }
            _ => (cost_c + esc) * m.tax_pct.get(c) / 100.0,
        };
        let base = cost_c + esc + tax;
        let oh = markup_amount(base, m.overhead_pct.get(c), method)?;
        let pr = markup_amount(base + oh, m.profit_pct.get(c), method)?;
        p.escalation.add(c, esc);
        p.tax.add(c, tax);
        p.overhead.add(c, oh);
        p.profit.add(c, pr);
        p.selling.add(c, base + oh + pr + unmarked.get(c));
    }
    p.per_diem = cost.man_hours * m.per_diem_per_hour;
    p.total = p.selling.total() + p.per_diem;
    Ok(p)
}

/// What an additional markup row is computed on (QB-08-066).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum ApplyTo {
    /// Sum of section selling prices.
    SellingSubtotal,
    /// Sum of direct costs.
    DirectCost,
    /// Selling subtotal plus every earlier row.
    RunningTotal,
    /// An earlier row's value (index into the rows), so rows can stack.
    Row(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum AdditionalMethod {
    Amount(f64),
    /// value * base / 1000 (QB-08-067).
    PerThousand(f64),
    Percent {
        pct: f64,
        gross: bool,
    },
    /// Shows the running total; adds nothing.
    Subtotal,
}

/// A bid-level markup row (QB-08-064 to QB-08-070).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AdditionalMarkup {
    pub description: String,
    pub method: AdditionalMethod,
    pub apply_to: ApplyTo,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AdditionalResult {
    pub description: String,
    /// Dollars added to the bid (0 for subtotal rows).
    pub amount: f64,
    /// Shown value: the amount, or the running total for subtotal rows.
    pub shown: f64,
}

/// Applies additional markup rows in order. Returns the rows and the bid total.
pub fn apply_additional(
    rows: &[AdditionalMarkup],
    selling_subtotal: f64,
    direct_cost: f64,
) -> Result<(Vec<AdditionalResult>, f64), BidError> {
    let mut out: Vec<AdditionalResult> = Vec::with_capacity(rows.len());
    let mut running = selling_subtotal;
    for (i, r) in rows.iter().enumerate() {
        let base = match r.apply_to {
            ApplyTo::SellingSubtotal => selling_subtotal,
            ApplyTo::DirectCost => direct_cost,
            ApplyTo::RunningTotal => running,
            ApplyTo::Row(j) => {
                if j >= i {
                    return Err(BidError::ForwardMarkupRow { row: i, target: j });
                }
                out[j].shown
            }
        };
        let amount = match r.method {
            AdditionalMethod::Amount(v) => v,
            AdditionalMethod::PerThousand(v) => v * base / 1000.0,
            AdditionalMethod::Percent { pct, gross } => markup_amount(
                base,
                pct,
                if gross {
                    MarkupMethod::Gross
                } else {
                    MarkupMethod::Straight
                },
            )?,
            AdditionalMethod::Subtotal => 0.0,
        };
        running += amount;
        let shown = if matches!(r.method, AdditionalMethod::Subtotal) {
            running
        } else {
            amount
        };
        out.push(AdditionalResult {
            description: r.description.clone(),
            amount,
            shown,
        });
    }
    Ok((out, running))
}

/// One common profit percent across every section and category that makes the sum of
/// section selling prices equal `target` (QB-11-005 to QB-11-009). Escalation, tax and
/// overhead stay. Additional markups are not part of the target (QB-08-070).
///
/// unknown QB-U-05: rounding of the solved percent; we return it unrounded.
pub fn solve_common_profit(
    sections: &[(SectionMarkup, SectionCost)],
    method: MarkupMethod,
    target: f64,
) -> Result<f64, BidError> {
    // Price with zero profit: selling = fixed + marked, where `marked` is the part profit
    // applies to (base + overhead per category).
    let mut fixed = 0.0;
    let mut marked = 0.0;
    for (m, cost) in sections {
        let mut zero = m.clone();
        zero.profit_pct = PerCategory::default();
        let p = price_section(&zero, cost, method)?;
        let unmarked = unmarked_total(m, &p);
        marked += p.selling.total() - unmarked;
        fixed += p.per_diem + unmarked;
    }
    if marked <= 0.0 {
        return Err(BidError::NothingToMarkUp);
    }
    let pct = match method {
        MarkupMethod::Straight => ((target - fixed) / marked - 1.0) * 100.0,
        MarkupMethod::Gross => (1.0 - marked / (target - fixed)) * 100.0,
    };
    if !pct.is_finite() || pct < 0.0 {
        return Err(BidError::NegativeProfit);
    }
    Ok(pct)
}

fn indirect_value(method: IndirectMethod, direct: &PerCategory, man_hours: f64) -> f64 {
    match method {
        IndirectMethod::PctOfMaterial(pct) => direct.get(Category::Material) * pct / 100.0,
        IndirectMethod::PctOfLabor(pct) => direct.get(Category::Labor) * pct / 100.0,
        IndirectMethod::PctOfHours { pct, rate } => man_hours * pct / 100.0 * rate,
        IndirectMethod::Amount(a) => a,
    }
}

/// Dollars of indirects that are not marked up in a priced section.
fn unmarked_total(m: &SectionMarkup, p: &SectionPrice) -> f64 {
    let mut sum = 0.0;
    for ind in &m.indirects {
        if ind.marked_up {
            continue;
        }
        sum += indirect_value(ind.method, &p.direct, p.man_hours);
    }
    sum
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-6, "{a} != {b}");
    }

    fn material_only(cost: f64, oh: f64, profit: f64) -> (SectionMarkup, SectionCost) {
        let mut m = SectionMarkup {
            section: "09 21 16".into(),
            ..Default::default()
        };
        m.overhead_pct = PerCategory::uniform(oh);
        m.profit_pct = PerCategory::uniform(profit);
        let mut c = SectionCost::default();
        c.direct.add(Category::Material, cost);
        (m, c)
    }

    /// QB-08-015: 2,000 at 20/20 straight = 2,880.
    #[test]
    fn straight_markup_example() {
        let (m, c) = material_only(2000.0, 20.0, 20.0);
        let p = price_section(&m, &c, MarkupMethod::Straight).unwrap();
        close(p.overhead.total(), 400.0);
        close(p.profit.total(), 480.0);
        close(p.total, 2880.0);
    }

    /// QB-08-016: 2,000 at 20/20 gross: OH 500, profit 625, total 3,125.
    #[test]
    fn gross_markup_example() {
        let (m, c) = material_only(2000.0, 20.0, 20.0);
        let p = price_section(&m, &c, MarkupMethod::Gross).unwrap();
        close(p.overhead.total(), 500.0);
        close(p.profit.total(), 625.0);
        close(p.total, 3125.0);
    }

    /// QB-08-056 to QB-08-058: escalation, sales tax, labor burden; per diem after markups.
    #[test]
    fn escalation_tax_burden_per_diem() {
        let mut m = SectionMarkup {
            section: "09".into(),
            ..Default::default()
        };
        m.escalation_pct = PerCategory::uniform(10.0);
        m.tax_pct = PerCategory::uniform(5.0);
        m.overhead_pct = PerCategory::uniform(10.0);
        m.per_diem_per_hour = 2.0;
        let mut c = SectionCost {
            labor_burden: 100.0,
            man_hours: 10.0,
            ..Default::default()
        };
        c.direct.add(Category::Material, 1000.0);
        c.direct.add(Category::Labor, 500.0);
        let p = price_section(&m, &c, MarkupMethod::Straight).unwrap();
        // Material: 1000 + 100 esc + 55 tax = 1155, OH 115.5 -> 1270.5
        close(p.selling.get(Category::Material), 1270.5);
        // Labor: 500 + 50 esc + burden 110 (no sales tax) = 660, OH 66 -> 726
        close(p.tax.get(Category::Labor), 110.0);
        close(p.selling.get(Category::Labor), 726.0);
        close(p.per_diem, 20.0);
        close(p.total, 1270.5 + 726.0 + 20.0);
    }

    /// QB-08-019: indirects post to material or labor; the M/U flag controls markup.
    #[test]
    fn indirects_and_markup_flag() {
        let (mut m, c) = material_only(1000.0, 10.0, 0.0);
        m.indirects = vec![
            Indirect {
                name: "Stock".into(),
                method: IndirectMethod::PctOfMaterial(2.0),
                posts_to: Category::Material,
                marked_up: true,
            },
            Indirect {
                name: "Clean".into(),
                method: IndirectMethod::Amount(50.0),
                posts_to: Category::Material,
                marked_up: false,
            },
        ];
        let p = price_section(&m, &c, MarkupMethod::Straight).unwrap();
        close(p.indirect.get(Category::Material), 70.0);
        // (1000 + 20) * 1.1 + 50
        close(p.total, 1172.0);
    }

    /// QB-08-064 to QB-08-069: amount, per thousand, percent, stacking, subtotal.
    #[test]
    fn additional_markups_stack() {
        let rows = vec![
            AdditionalMarkup {
                description: "Bond".into(),
                method: AdditionalMethod::PerThousand(12.0),
                apply_to: ApplyTo::SellingSubtotal,
            },
            AdditionalMarkup {
                description: "Permit".into(),
                method: AdditionalMethod::Amount(250.0),
                apply_to: ApplyTo::SellingSubtotal,
            },
            AdditionalMarkup {
                description: "Subtotal".into(),
                method: AdditionalMethod::Subtotal,
                apply_to: ApplyTo::RunningTotal,
            },
            AdditionalMarkup {
                description: "Insurance".into(),
                method: AdditionalMethod::Percent {
                    pct: 1.0,
                    gross: false,
                },
                apply_to: ApplyTo::Row(2),
            },
        ];
        let (out, total) = apply_additional(&rows, 10_000.0, 7_000.0).unwrap();
        close(out[0].amount, 120.0);
        close(out[2].shown, 10_370.0);
        close(out[3].amount, 103.7);
        close(total, 10_473.7);
    }

    /// QB-11-005 to QB-11-009: one profit percent hits the typed selling price.
    #[test]
    fn back_solve_profit() {
        for method in [MarkupMethod::Straight, MarkupMethod::Gross] {
            let (m, c) = material_only(2000.0, 20.0, 0.0);
            let (m2, mut c2) = material_only(0.0, 10.0, 0.0);
            c2.direct.add(Category::Labor, 800.0);
            let secs = vec![(m.clone(), c), (m2.clone(), c2)];
            let pct = solve_common_profit(&secs, method, 5000.0).unwrap();
            let mut total = 0.0;
            for (mut sm, sc) in secs {
                sm.profit_pct = PerCategory::uniform(pct);
                total += price_section(&sm, &sc, method).unwrap().total;
            }
            close(total, 5000.0);
            // Below cost plus overhead needs a negative profit: rejected.
            let (m, c) = material_only(2000.0, 20.0, 0.0);
            assert_eq!(
                solve_common_profit(&[(m, c)], method, 1000.0),
                Err(BidError::NegativeProfit)
            );
        }
    }

    #[test]
    fn bad_input_is_an_error() {
        assert!(markup_amount(1.0, 100.0, MarkupMethod::Gross).is_err());
        let rows = vec![AdditionalMarkup {
            description: "x".into(),
            method: AdditionalMethod::Amount(1.0),
            apply_to: ApplyTo::Row(0),
        }];
        assert!(apply_additional(&rows, 1.0, 1.0).is_err());
        let (mut m, c) = material_only(1.0, 0.0, 0.0);
        m.indirects = vec![Indirect {
            name: "Bad".into(),
            method: IndirectMethod::Amount(1.0),
            posts_to: Category::Sub,
            marked_up: true,
        }];
        assert!(price_section(&m, &c, MarkupMethod::Straight).is_err());
    }
}
