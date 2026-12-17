//! CSV exports of the priced bid for accounting and job costing. Columns are generic so
//! any accounting or job cost system can map them; no product-specific layout.
//!
//! Cost code budget (`budget_csv`), one row per cost code plus a TOTAL row:
//! - `cost_code`: the CSI section, or with `BudgetKey::LaborCode` the item's labor code
//!   (lines whose item has none, subs, equipment and other fall back to their section)
//! - `material`, `labor_hours` (man-hours), `labor_cost` (unburdened wages),
//!   `labor_burden`, `sub`, `equipment`, `other`: direct cost in dollars
//! - `total`: material + labor_cost + sub + equipment + other, the direct cost before
//!   burden, indirects and markups. The TOTAL row's `total` equals the bid's direct cost.
//!
//! Payroll hours (`payroll_csv`), one row per payroll class plus a TOTAL row:
//! - `class`, `hours` (man-hours), `rate` (base wage per hour), `burden_pct`,
//!   `labor_cost` (hours * rate), `burden_cost` (labor_cost * burden_pct / 100),
//!   `total_cost`. Labor typed on equipment and other rows has no class or hours and is
//!   one `(no class)` row, so the TOTAL row's `labor_cost` equals the bid's labor.
//!
//! Numbers are plain decimals with a dot and no thousands separator; text is quoted when
//! it holds a comma, quote or line break.

use std::fmt::Write as _;
use std::path::Path;

use crate::estimate::{Estimate, Priced};
use crate::markup::Category;
use crate::BidError;

/// What the budget rows are keyed by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BudgetKey {
    #[default]
    Section,
    LaborCode,
}

impl BudgetKey {
    pub const ALL: [BudgetKey; 2] = [BudgetKey::Section, BudgetKey::LaborCode];

    pub fn label(self) -> &'static str {
        match self {
            BudgetKey::Section => "Section",
            BudgetKey::LaborCode => "Labor code",
        }
    }
}

/// One budget row.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct BudgetRow {
    pub cost_code: String,
    pub material: f64,
    pub labor_hours: f64,
    pub labor_cost: f64,
    pub labor_burden: f64,
    pub sub: f64,
    pub equipment: f64,
    pub other: f64,
}

impl BudgetRow {
    pub fn total(&self) -> f64 {
        self.material + self.labor_cost + self.sub + self.equipment + self.other
    }
}

/// One payroll row.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PayrollRow {
    pub class: String,
    pub hours: f64,
    pub rate: f64,
    pub burden_pct: f64,
    pub labor_cost: f64,
    pub burden_cost: f64,
}

fn budget_slot<'a>(v: &'a mut Vec<BudgetRow>, key: &str) -> &'a mut BudgetRow {
    match v.iter().position(|r| r.cost_code == key) {
        Some(i) => &mut v[i],
        None => {
            v.push(BudgetRow {
                cost_code: key.into(),
                ..Default::default()
            });
            v.last_mut().expect("just pushed")
        }
    }
}

/// Budget rows in first-use order.
pub fn budget(est: &Estimate, p: &Priced, key: BudgetKey) -> Vec<BudgetRow> {
    let mut out: Vec<BudgetRow> = Vec::new();
    for l in p.conditions.iter().flat_map(|c| &c.lines) {
        let code = match key {
            BudgetKey::LaborCode => est
                .item(&l.item)
                .map(|i| i.labor_code.trim())
                .filter(|c| !c.is_empty())
                .unwrap_or(&l.section),
            BudgetKey::Section => &l.section,
        };
        let r = budget_slot(&mut out, code);
        r.material += l.material;
        r.labor_hours += l.man_hours;
        r.labor_cost += l.labor;
        r.labor_burden += l.burden;
    }
    for s in est.subs.iter().filter(|s| s.accepted) {
        budget_slot(&mut out, &s.section).sub += s.adjusted();
    }
    for (cat, rows) in [
        (Category::Equipment, &est.equipment),
        (Category::Other, &est.other),
    ] {
        for ch in rows {
            let r = budget_slot(&mut out, &ch.section);
            match cat {
                Category::Equipment => r.equipment += ch.qty * ch.rate,
                _ => r.other += ch.qty * ch.rate,
            }
            r.labor_cost += ch.qty * ch.labor_rate;
        }
    }
    out
}

/// Payroll rows by class, in payroll order, then `(no class)` when charges carry labor.
pub fn payroll(est: &Estimate, p: &Priced) -> Result<Vec<PayrollRow>, BidError> {
    let mut out: Vec<PayrollRow> = Vec::new();
    for c in &est.payroll {
        out.push(PayrollRow {
            class: c.name.clone(),
            rate: c.base_wage,
            burden_pct: c.burden_pct()?,
            ..Default::default()
        });
    }
    for l in p.conditions.iter().flat_map(|c| &c.lines) {
        let Some(spec) = est.item(&l.item).and_then(|i| i.labor.as_ref()) else {
            continue;
        };
        for m in &spec.crew {
            let r = out
                .iter_mut()
                .find(|r| r.class == m.class)
                .ok_or_else(|| BidError::UnknownPayrollClass(m.class.clone()))?;
            r.hours += l.crew_hours * m.count;
        }
    }
    for r in &mut out {
        r.labor_cost = r.hours * r.rate;
        r.burden_cost = r.labor_cost * r.burden_pct / 100.0;
    }
    let charge_labor: f64 = est
        .equipment
        .iter()
        .chain(&est.other)
        .map(|c| c.qty * c.labor_rate)
        .sum();
    if charge_labor != 0.0 {
        out.push(PayrollRow {
            class: "(no class)".into(),
            labor_cost: charge_labor,
            ..Default::default()
        });
    }
    out.retain(|r| r.hours != 0.0 || r.labor_cost != 0.0);
    Ok(out)
}

/// A CSV field: quoted when it holds a comma, quote or line break.
pub fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

fn num(v: f64) -> String {
    let v = if v.abs() < 5e-7 { 0.0 } else { v };
    format!("{v:.2}")
}

/// The cost code budget as CSV text.
pub fn budget_csv(est: &Estimate, key: BudgetKey) -> Result<String, BidError> {
    let p = est.price()?;
    let rows = budget(est, &p, key);
    let mut s = String::from(
        "cost_code,material,labor_hours,labor_cost,labor_burden,sub,equipment,other,total\n",
    );
    let line = |s: &mut String, r: &BudgetRow| {
        let _ = writeln!(
            s,
            "{},{},{},{},{},{},{},{},{}",
            csv_field(&r.cost_code),
            num(r.material),
            num(r.labor_hours),
            num(r.labor_cost),
            num(r.labor_burden),
            num(r.sub),
            num(r.equipment),
            num(r.other),
            num(r.total())
        );
    };
    let mut t = BudgetRow {
        cost_code: "TOTAL".into(),
        ..Default::default()
    };
    for r in &rows {
        line(&mut s, r);
        t.material += r.material;
        t.labor_hours += r.labor_hours;
        t.labor_cost += r.labor_cost;
        t.labor_burden += r.labor_burden;
        t.sub += r.sub;
        t.equipment += r.equipment;
        t.other += r.other;
    }
    line(&mut s, &t);
    Ok(s)
}

/// The payroll hours export as CSV text.
pub fn payroll_csv(est: &Estimate) -> Result<String, BidError> {
    let p = est.price()?;
    let rows = payroll(est, &p)?;
    let mut s = String::from("class,hours,rate,burden_pct,labor_cost,burden_cost,total_cost\n");
    let line = |s: &mut String, r: &PayrollRow| {
        let _ = writeln!(
            s,
            "{},{},{},{},{},{},{}",
            csv_field(&r.class),
            num(r.hours),
            num(r.rate),
            num(r.burden_pct),
            num(r.labor_cost),
            num(r.burden_cost),
            num(r.labor_cost + r.burden_cost)
        );
    };
    for r in &rows {
        line(&mut s, r);
    }
    let total = PayrollRow {
        class: "TOTAL".into(),
        hours: rows.iter().map(|r| r.hours).sum(),
        labor_cost: rows.iter().map(|r| r.labor_cost).sum(),
        burden_cost: rows.iter().map(|r| r.burden_cost).sum(),
        ..Default::default()
    };
    line(&mut s, &total);
    Ok(s)
}

/// Writes CSV text to a file.
pub fn write_csv(path: &Path, text: &str) -> Result<(), BidError> {
    std::fs::write(path, text).map_err(|e| BidError::Export(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::estimate::tests::sample;

    fn close(a: f64, b: f64) {
        assert!((a - b).abs() < 0.011, "{a} != {b}");
    }

    /// Parses a CSV with no quoted fields into header and rows.
    fn parse(text: &str) -> (Vec<String>, Vec<Vec<String>>) {
        let mut lines = text.lines();
        let head = lines.next().unwrap().split(',').map(String::from).collect();
        let rows = lines
            .map(|l| l.split(',').map(String::from).collect())
            .collect();
        (head, rows)
    }

    fn col(head: &[String], name: &str) -> usize {
        head.iter().position(|h| h == name).unwrap()
    }

    fn sample_json() -> Estimate {
        Estimate::from_json(include_str!("../examples/sample-estimate.json")).unwrap()
    }

    #[test]
    fn budget_totals_equal_estimate() {
        for e in [sample(), sample_json()] {
            let p = e.price().unwrap();
            for key in BudgetKey::ALL {
                let (head, rows) = parse(&budget_csv(&e, key).unwrap());
                let last = rows.last().unwrap();
                assert_eq!(last[0], "TOTAL");
                let get = |r: &Vec<String>, n: &str| r[col(&head, n)].parse::<f64>().unwrap();
                close(get(last, "total"), p.direct.total());
                close(get(last, "material"), p.direct.get(Category::Material));
                close(get(last, "labor_cost"), p.direct.get(Category::Labor));
                close(get(last, "sub"), p.direct.get(Category::Sub));
                close(get(last, "equipment"), p.direct.get(Category::Equipment));
                close(get(last, "other"), p.direct.get(Category::Other));
                close(get(last, "labor_hours"), p.man_hours);
                close(get(last, "labor_burden"), p.labor_burden);
                let body: f64 = rows[..rows.len() - 1].iter().map(|r| get(r, "total")).sum();
                close(body, p.direct.total());
            }
        }
    }

    #[test]
    fn payroll_totals_equal_estimate_labor() {
        for e in [sample(), sample_json()] {
            let p = e.price().unwrap();
            let (head, rows) = parse(&payroll_csv(&e).unwrap());
            let last = rows.last().unwrap();
            let get = |r: &Vec<String>, n: &str| r[col(&head, n)].parse::<f64>().unwrap();
            close(get(last, "labor_cost"), p.direct.get(Category::Labor));
            close(get(last, "hours"), p.man_hours);
            // Burden on classed labor matches the priced burden.
            close(get(last, "burden_cost"), p.labor_burden);
        }
    }

    #[test]
    fn csv_field_quotes_when_needed() {
        assert_eq!(csv_field("09 21 16"), "09 21 16");
        assert_eq!(csv_field("a,b"), "\"a,b\"");
        assert_eq!(csv_field("say \"hi\""), "\"say \"\"hi\"\"\"");
    }

    #[test]
    fn bad_input_is_an_error() {
        let mut e = sample();
        e.payroll.clear();
        assert!(budget_csv(&e, BudgetKey::Section).is_err());
        assert!(payroll_csv(&e).is_err());
        let dir = tempfile::tempdir().unwrap();
        assert!(write_csv(&dir.path().join("no/such/dir/x.csv"), "a").is_err());
    }
}
