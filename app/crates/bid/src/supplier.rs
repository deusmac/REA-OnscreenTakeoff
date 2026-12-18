//! Supplier quotes on the bid's materials: a request list built from the material bill
//! (whole containers, mixtures exploded), several suppliers' unit prices per item, a side
//! by side comparison with the low price per item and the low total per supplier, and
//! applying one supplier (or the low price per item) back onto the estimate's material
//! prices with a change report.
//!
//! Nothing here sends anything: the request list is written as an Excel sheet that the
//! estimator sends to a supplier by hand.

use std::path::Path;

use rea_export::{write_book, Book, Cell, Sheet};
use serde::{Deserialize, Serialize};

use crate::estimate::{Charge, Estimate, MaterialPrice};
use crate::markup::Category;
use crate::materials::{whole_containers, MaterialRef};
use crate::qty::Uom;
use crate::BidError;

/// Group name for items with no vendor category.
pub const UNCATEGORIZED: &str = "Uncategorized";

/// One supplier's price for one material, in dollars per one unit of the item's UOM.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuotePrice {
    pub item: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
    pub unit_price: f64,
}

/// One supplier's quote. Dates are free text as printed on the quote.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct SupplierQuote {
    pub supplier: String,
    #[serde(default)]
    pub quote_date: String,
    #[serde(default)]
    pub valid_until: String,
    /// Flat freight in dollars.
    #[serde(default)]
    pub freight: f64,
    /// Sales tax percent on the quoted material.
    #[serde(default)]
    pub tax_pct: f64,
    #[serde(default)]
    pub prices: Vec<QuotePrice>,
}

impl SupplierQuote {
    /// The quoted unit price for a material, if any.
    pub fn price_of(&self, item: &str, variant: Option<&str>) -> Option<f64> {
        self.prices
            .iter()
            .find(|p| p.item == item && p.variant.as_deref() == variant)
            .map(|p| p.unit_price)
    }

    /// Sets (or clears with None) the unit price for a material.
    pub fn set_price(&mut self, item: &str, variant: Option<&str>, price: Option<f64>) {
        let at = self
            .prices
            .iter()
            .position(|p| p.item == item && p.variant.as_deref() == variant);
        match (at, price) {
            (Some(i), Some(v)) => self.prices[i].unit_price = v,
            (Some(i), None) => {
                self.prices.remove(i);
            }
            (None, Some(v)) => self.prices.push(QuotePrice {
                item: item.into(),
                variant: variant.map(String::from),
                unit_price: v,
            }),
            (None, None) => {}
        }
    }
}

/// A vendor category for an item, used to group the request list.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ItemCategory {
    pub item: String,
    pub category: String,
}

/// The estimate's supplier quotes and item vendor categories.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct QuoteBook {
    #[serde(default)]
    pub quotes: Vec<SupplierQuote>,
    #[serde(default)]
    pub categories: Vec<ItemCategory>,
}

impl QuoteBook {
    pub fn is_empty(&self) -> bool {
        self.quotes.is_empty() && self.categories.is_empty()
    }

    /// The vendor category of an item, or `UNCATEGORIZED`.
    pub fn category(&self, item: &str) -> &str {
        self.categories
            .iter()
            .find(|c| c.item == item && !c.category.trim().is_empty())
            .map_or(UNCATEGORIZED, |c| c.category.as_str())
    }

    /// Sets an item's vendor category; blank removes it.
    pub fn set_category(&mut self, item: &str, category: &str) {
        self.categories.retain(|c| c.item != item);
        if !category.trim().is_empty() {
            self.categories.push(ItemCategory {
                item: item.into(),
                category: category.trim().into(),
            });
        }
    }
}

/// How the request list is grouped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RequestGroup {
    /// By the item's CSI section.
    #[default]
    Section,
    /// By the item's vendor category in the quote book.
    Category,
}

impl RequestGroup {
    pub const ALL: [RequestGroup; 2] = [RequestGroup::Section, RequestGroup::Category];

    pub fn label(self) -> &'static str {
        match self {
            RequestGroup::Section => "Section",
            RequestGroup::Category => "Vendor category",
        }
    }
}

/// One material to ask a supplier to price.
#[derive(Debug, Clone, PartialEq)]
pub struct RequestLine {
    pub group: String,
    pub item: String,
    pub variant: Option<String>,
    pub description: String,
    pub uom: Uom,
    /// Quantity the takeoff needs, with waste.
    pub needed: f64,
    /// Whole containers to order; None when the item is not priced by container.
    pub containers: Option<f64>,
    /// Quantity to order: whole containers times container size, or `needed`.
    pub qty: f64,
}

impl RequestLine {
    pub fn material(&self) -> MaterialRef {
        MaterialRef::new(&self.item, self.variant.as_deref())
    }
}

/// The material request list: the priced bill with containers rounded up to whole ones,
/// grouped (groups in first-use order, items in bill order within a group).
pub fn request_list(est: &Estimate, group: RequestGroup) -> Result<Vec<RequestLine>, BidError> {
    let p = est.price()?;
    let mut lines: Vec<RequestLine> = Vec::with_capacity(p.bill.len());
    for t in &p.bill {
        let g = match group {
            RequestGroup::Section => est
                .item(&t.item)
                .map(|i| i.section.clone())
                .unwrap_or_default(),
            RequestGroup::Category => est.quotes.category(&t.item).to_string(),
        };
        let (containers, qty) = match t.containers {
            Some(c) if c > 0.0 => {
                let size = t.bought_qty / c;
                let whole = whole_containers(c);
                (Some(whole), whole * size)
            }
            Some(c) => (Some(c), t.bought_qty),
            None => (None, t.bought_qty),
        };
        lines.push(RequestLine {
            group: g,
            item: t.item.clone(),
            variant: t.variant.clone(),
            description: t.description.clone(),
            uom: t.uom,
            needed: t.qty,
            containers,
            qty,
        });
    }
    let mut order: Vec<String> = Vec::new();
    for l in &lines {
        if !order.contains(&l.group) {
            order.push(l.group.clone());
        }
    }
    lines.sort_by_key(|l| order.iter().position(|g| g == &l.group));
    Ok(lines)
}

/// Dollars per one item unit for a material price.
pub fn unit_of(mp: &MaterialPrice) -> f64 {
    match *mp {
        MaterialPrice::PerUnit { price, per } if per > 0.0 => price / per,
        MaterialPrice::PerContainer { price, units } if units > 0.0 => price / units,
        _ => 0.0,
    }
}

/// The same price form carrying a new per-unit price.
fn with_unit(mp: Option<MaterialPrice>, unit: f64) -> MaterialPrice {
    match mp {
        Some(MaterialPrice::PerUnit { per, .. }) if per > 0.0 => MaterialPrice::PerUnit {
            price: unit * per,
            per,
        },
        Some(MaterialPrice::PerContainer { units, .. }) if units > 0.0 => {
            MaterialPrice::PerContainer {
                price: unit * units,
                units,
            }
        }
        _ => MaterialPrice::PerUnit {
            price: unit,
            per: 1.0,
        },
    }
}

/// The estimate's current price for a material: its size or style price, else the item's.
fn current_price(est: &Estimate, r: &MaterialRef) -> Option<MaterialPrice> {
    let item = est.item(&r.item)?;
    let v = r
        .variant
        .as_deref()
        .and_then(|n| item.variants.iter().find(|v| v.name == n));
    v.and_then(|v| v.material).or(item.material)
}

/// One row of the comparison.
#[derive(Debug, Clone, PartialEq)]
pub struct CompareRow {
    pub line: RequestLine,
    /// The estimate's current dollars per unit, if priced.
    pub current: Option<f64>,
    /// One entry per supplier, in quote order.
    pub prices: Vec<Option<f64>>,
    /// Supplier with the low unit price (first on a tie); None when nobody priced it.
    pub low: Option<usize>,
}

/// One supplier's totals on the request list.
#[derive(Debug, Clone, PartialEq)]
pub struct SupplierTotal {
    pub supplier: String,
    /// Sum of order qty * unit price over the lines this supplier priced.
    pub material: f64,
    pub freight: f64,
    pub tax: f64,
    /// material + freight + tax.
    pub total: f64,
    /// Request lines this supplier did not price.
    pub missing: usize,
}

/// Side by side comparison of all quotes.
#[derive(Debug, Clone, PartialEq)]
pub struct Comparison {
    pub rows: Vec<CompareRow>,
    pub totals: Vec<SupplierTotal>,
    /// Supplier with the low total among those that priced every line; None when no quote
    /// is complete, since a partial quote's total is not comparable.
    pub low_total: Option<usize>,
    /// Sum over rows of order qty times the low unit price (lines nobody priced count zero).
    pub low_per_item_material: f64,
}

fn check_quotes(quotes: &[SupplierQuote]) -> Result<(), BidError> {
    for q in quotes {
        if q.supplier.trim().is_empty() {
            return Err(BidError::BlankName("supplier"));
        }
        let bad = |v: f64| !v.is_finite() || v < 0.0;
        if bad(q.freight) || bad(q.tax_pct) || q.prices.iter().any(|p| bad(p.unit_price)) {
            return Err(BidError::BadQuote(q.supplier.clone()));
        }
    }
    Ok(())
}

/// Compares every quote in the estimate's quote book against the request list.
pub fn compare(est: &Estimate) -> Result<Comparison, BidError> {
    let quotes = &est.quotes.quotes;
    check_quotes(quotes)?;
    let list = request_list(est, RequestGroup::Section)?;
    let mut totals: Vec<SupplierTotal> = quotes
        .iter()
        .map(|q| SupplierTotal {
            supplier: q.supplier.clone(),
            material: 0.0,
            freight: q.freight,
            tax: 0.0,
            total: 0.0,
            missing: 0,
        })
        .collect();
    let mut rows = Vec::with_capacity(list.len());
    let mut low_per_item_material = 0.0;
    for line in list {
        let prices: Vec<Option<f64>> = quotes
            .iter()
            .map(|q| q.price_of(&line.item, line.variant.as_deref()))
            .collect();
        let mut low: Option<usize> = None;
        for (i, p) in prices.iter().enumerate() {
            match (p, low) {
                (Some(_), None) => low = Some(i),
                (Some(v), Some(j)) if *v < prices[j].unwrap_or(f64::INFINITY) => low = Some(i),
                _ => {}
            }
            match p {
                Some(v) => totals[i].material += line.qty * v,
                None => totals[i].missing += 1,
            }
        }
        if let Some(j) = low {
            low_per_item_material += line.qty * prices[j].unwrap_or(0.0);
        }
        rows.push(CompareRow {
            current: current_price(est, &line.material()).map(|m| unit_of(&m)),
            line,
            prices,
            low,
        });
    }
    for (t, q) in totals.iter_mut().zip(quotes) {
        t.tax = t.material * q.tax_pct / 100.0;
        t.total = t.material + t.freight + t.tax;
    }
    let low_total = totals
        .iter()
        .enumerate()
        .filter(|(_, t)| t.missing == 0)
        .min_by(|a, b| a.1.total.total_cmp(&b.1.total))
        .map(|(i, _)| i);
    Ok(Comparison {
        rows,
        totals,
        low_total,
        low_per_item_material,
    })
}

/// Which prices to put on the estimate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApplyChoice {
    /// One supplier's quote, by index in the quote book.
    Supplier(usize),
    /// The low price per item across all quotes.
    LowPerItem,
}

/// One material whose price changed.
#[derive(Debug, Clone, PartialEq)]
pub struct PriceChange {
    pub material: MaterialRef,
    pub supplier: String,
    /// Dollars per unit before; None when it had no material price.
    pub before: Option<f64>,
    pub after: f64,
}

/// Description start of the other-cost row that carries a supplier's freight. Each apply
/// replaces every row starting with this or [`TAX_ROW`].
pub const FREIGHT_ROW: &str = "Supplier freight: ";
/// Description start of the other-cost row that carries a supplier's sales tax.
pub const TAX_ROW: &str = "Supplier sales tax: ";

/// What applying quotes did.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ApplyReport {
    pub changes: Vec<PriceChange>,
    /// Request lines left at their old price because the choice had no price for them.
    pub unpriced: Vec<MaterialRef>,
    /// Freight of the supplier(s) used, posted as other-cost rows.
    pub freight: f64,
    /// Sales tax on the material taken from each supplier used.
    pub tax: f64,
    /// Part of `tax` not posted because the section already taxes material.
    pub tax_left_to_section: f64,
    /// The other-cost rows posted, one line each.
    pub posted: Vec<String>,
    pub bid_before: f64,
    pub bid_after: f64,
}

impl ApplyReport {
    /// Plain-text change report.
    pub fn lines(&self) -> Vec<String> {
        let mut v: Vec<String> = self
            .changes
            .iter()
            .map(|c| {
                let before = c
                    .before
                    .map_or("no price".to_string(), |b| format!("{b:.4}"));
                format!(
                    "{}: {} to {:.4} per unit ({})",
                    c.material, before, c.after, c.supplier
                )
            })
            .collect();
        for m in &self.unpriced {
            v.push(format!("{m}: not quoted, price kept"));
        }
        v.extend(self.posted.iter().map(|p| format!("Posted other cost {p}")));
        if self.tax_left_to_section != 0.0 {
            v.push(format!(
                "Quote tax {:.2} not posted: the section's material sales tax already covers it.",
                self.tax_left_to_section
            ));
        }
        v.push(format!(
            "{} price(s) changed. Bid total {:.2} to {:.2} ({:+.2})",
            self.changes.len(),
            self.bid_before,
            self.bid_after,
            self.bid_after - self.bid_before
        ));
        v
    }
}

/// Puts quoted unit prices on the estimate's items (or their sizes and styles), keeping
/// each item's price form (per unit, per 100, per container). Only materials on the
/// request list change. Freight and sales tax of each supplier used are posted as other-cost
/// rows (at cost, in the section of that supplier's first material; section markups then
/// apply as to any other cost) replacing rows an earlier apply posted. Low price per item
/// posts each supplier's flat freight and the tax on the material taken from it. Tax is
/// not posted where that section already has a material sales tax. Nothing changes on
/// error.
pub fn apply_quotes(est: &mut Estimate, choice: ApplyChoice) -> Result<ApplyReport, BidError> {
    let cmp = compare(est)?;
    if let ApplyChoice::Supplier(i) = choice {
        if i >= est.quotes.quotes.len() {
            return Err(BidError::UnknownSupplier(i));
        }
    }
    let before = est.price()?.bid_total;
    let mut next = est.clone();
    let mut report = ApplyReport {
        bid_before: before,
        ..Default::default()
    };
    let mut used = vec![false; est.quotes.quotes.len()];
    // Per supplier: material taken from it and the section of its first material.
    let mut taken = vec![0.0; est.quotes.quotes.len()];
    let mut section: Vec<Option<String>> = vec![None; est.quotes.quotes.len()];
    for row in &cmp.rows {
        let pick = match choice {
            ApplyChoice::Supplier(i) => row.prices[i].map(|p| (i, p)),
            ApplyChoice::LowPerItem => row.low.and_then(|i| row.prices[i].map(|p| (i, p))),
        };
        let r = row.line.material();
        let Some((si, unit)) = pick else {
            report.unpriced.push(r);
            continue;
        };
        used[si] = true;
        taken[si] += row.line.qty * unit;
        section[si].get_or_insert_with(|| row.line.group.clone());
        let old = current_price(&next, &r);
        let new = with_unit(old, unit);
        if old == Some(new) {
            continue;
        }
        let item = next
            .items
            .iter_mut()
            .find(|i| i.code == r.item)
            .ok_or_else(|| BidError::UnknownItem(r.item.clone()))?;
        match r.variant.as_deref() {
            None => item.material = Some(new),
            Some(name) => {
                let v = item
                    .variants
                    .iter_mut()
                    .find(|v| v.name == name)
                    .ok_or_else(|| BidError::UnknownVariant {
                        item: r.item.clone(),
                        variant: name.into(),
                    })?;
                v.material = Some(new);
            }
        }
        report.changes.push(PriceChange {
            material: r,
            supplier: est.quotes.quotes[si].supplier.clone(),
            before: old.map(|m| unit_of(&m)),
            after: unit,
        });
    }
    next.other
        .retain(|c| !c.description.starts_with(FREIGHT_ROW) && !c.description.starts_with(TAX_ROW));
    for (i, q) in est.quotes.quotes.iter().enumerate() {
        if !used[i] {
            continue;
        }
        let sec = section[i].clone().unwrap_or_default();
        let tax = taken[i] * q.tax_pct / 100.0;
        report.freight += q.freight;
        report.tax += tax;
        let section_taxes = next
            .sections
            .iter()
            .any(|m| m.section == sec && m.tax_pct.get(Category::Material) != 0.0);
        let mut post = |description: String, amount: f64| {
            report
                .posted
                .push(format!("{description}  {amount:.2} ({sec})"));
            next.other.push(Charge {
                description,
                section: sec.clone(),
                qty: 1.0,
                rate: amount,
                labor_rate: 0.0,
            });
        };
        if q.freight != 0.0 {
            post(format!("{FREIGHT_ROW}{}", q.supplier), q.freight);
        }
        if tax != 0.0 {
            if section_taxes {
                report.tax_left_to_section += tax;
            } else {
                post(
                    format!(
                        "{TAX_ROW}{} ({}% on {:.2})",
                        q.supplier, q.tax_pct, taken[i]
                    ),
                    tax,
                );
            }
        }
    }
    report.bid_after = next.price()?.bid_total;
    *est = next;
    Ok(report)
}

/// The "Material Request" sheet: what to ask a supplier to price, by group, with blank
/// price columns for the supplier to fill in.
pub fn request_sheet(name: &str, lines: &[RequestLine], group: RequestGroup) -> Sheet {
    let mut s = Sheet {
        name: "Material Request".into(),
        title: vec![
            format!("Material request: {name}"),
            "Please quote a unit price per UOM, with freight, tax and how long the price holds."
                .into(),
        ],
        headers: [
            group.label(),
            "Item",
            "Size or style",
            "Description",
            "Qty",
            "UOM",
            "Containers",
            "Unit price",
            "Extended",
        ]
        .map(String::from)
        .to_vec(),
        rows: vec![],
    };
    let mut last: Option<&str> = None;
    for l in lines {
        let g = if last == Some(l.group.as_str()) {
            Cell::Empty
        } else {
            Cell::Bold(l.group.clone())
        };
        last = Some(&l.group);
        s.rows.push(vec![
            g,
            Cell::text(&l.item),
            Cell::text(l.variant.clone().unwrap_or_default()),
            Cell::text(&l.description),
            Cell::num(l.qty, 2),
            Cell::text(l.uom.label()),
            l.containers.map_or(Cell::Empty, |c| Cell::num(c, 0)),
            Cell::Empty,
            Cell::Empty,
        ]);
    }
    s
}

/// The "Quote Comparison" sheet: unit prices side by side, low per item, supplier totals.
pub fn compare_sheet(name: &str, quotes: &[SupplierQuote], c: &Comparison) -> Sheet {
    let mut headers: Vec<String> = ["Item", "Size or style", "Qty", "UOM", "Current"]
        .map(String::from)
        .to_vec();
    headers.extend(quotes.iter().map(|q| q.supplier.clone()));
    headers.push("Low".into());
    let mut s = Sheet {
        name: "Quote Comparison".into(),
        title: vec![format!("Quote comparison: {name}")],
        headers,
        rows: vec![],
    };
    for r in &c.rows {
        let mut row = vec![
            Cell::text(&r.line.item),
            Cell::text(r.line.variant.clone().unwrap_or_default()),
            Cell::num(r.line.qty, 2),
            Cell::text(r.line.uom.label()),
            r.current.map_or(Cell::Empty, |v| Cell::num(v, 4)),
        ];
        row.extend(
            r.prices
                .iter()
                .map(|p| p.map_or(Cell::Empty, |v| Cell::num(v, 4))),
        );
        row.push(
            r.low
                .map_or(Cell::Empty, |i| Cell::text(&quotes[i].supplier)),
        );
        s.rows.push(row);
    }
    let pad = || vec![Cell::Empty; 4];
    for (label, f) in [
        (
            "Material",
            (|t: &SupplierTotal| t.material) as fn(&SupplierTotal) -> f64,
        ),
        ("Freight", |t| t.freight),
        ("Tax", |t| t.tax),
        ("Total", |t| t.total),
    ] {
        let mut row = vec![Cell::Bold(label.into())];
        row.extend(pad());
        row.extend(c.totals.iter().map(|t| Cell::Money(f(t))));
        s.rows.push(row);
    }
    let mut row = vec![Cell::Bold("Lines not quoted".into())];
    row.extend(pad());
    row.extend(c.totals.iter().map(|t| Cell::num(t.missing as f64, 0)));
    s.rows.push(row);
    s
}

/// Writes the request list (and the comparison when there are quotes) as a workbook.
pub fn write_request(path: &Path, est: &Estimate, group: RequestGroup) -> Result<(), BidError> {
    let lines = request_list(est, group)?;
    let mut b = Book {
        sheets: vec![request_sheet(&est.name, &lines, group)],
    };
    if !est.quotes.quotes.is_empty() {
        let c = compare(est)?;
        b.sheets
            .push(compare_sheet(&est.name, &est.quotes.quotes, &c));
    }
    write_book(path, &b).map_err(|e| BidError::Export(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::estimate::tests::sample;

    fn close(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-6, "{a} != {b}");
    }

    /// Two suppliers on the sample bid: A prices everything, B everything but the last
    /// material and cheaper on the first.
    fn quoted() -> Estimate {
        let mut e = sample();
        let list = request_list(&e, RequestGroup::Section).unwrap();
        assert!(list.len() >= 2, "sample needs two materials");
        let mut a = SupplierQuote {
            supplier: "Supplier A".into(),
            freight: 50.0,
            tax_pct: 10.0,
            ..Default::default()
        };
        let mut b = SupplierQuote {
            supplier: "Supplier B".into(),
            ..Default::default()
        };
        for (i, l) in list.iter().enumerate() {
            a.set_price(&l.item, l.variant.as_deref(), Some(1.0 + i as f64));
            if i + 1 < list.len() {
                let p = if i == 0 { 0.5 } else { 2.0 + i as f64 };
                b.set_price(&l.item, l.variant.as_deref(), Some(p));
            }
        }
        e.quotes.quotes = vec![a, b];
        e
    }

    #[test]
    fn request_list_rounds_containers_and_groups() {
        let e = sample();
        let p = e.price().unwrap();
        let list = request_list(&e, RequestGroup::Section).unwrap();
        assert_eq!(list.len(), p.bill.len());
        for l in &list {
            assert!(l.qty + 1e-9 >= l.needed);
            if let Some(c) = l.containers {
                close(c, c.round());
            }
        }
        let mut e = sample();
        let first = list[0].item.clone();
        e.quotes.set_category(&first, "Board");
        let by_cat = request_list(&e, RequestGroup::Category).unwrap();
        assert_eq!(by_cat[0].group, "Board");
        assert!(by_cat[1..].iter().all(|l| l.group == UNCATEGORIZED));
    }

    #[test]
    fn compare_finds_low_per_item_and_low_complete_total() {
        let e = quoted();
        let c = compare(&e).unwrap();
        let n = c.rows.len();
        assert_eq!(c.rows[0].low, Some(1));
        assert_eq!(c.rows[n - 1].low, Some(0));
        assert_eq!(c.totals[1].missing, 1);
        assert_eq!(c.totals[0].missing, 0);
        // Only A is complete, so A has the low total even if B's partial total is lower.
        assert_eq!(c.low_total, Some(0));
        let a_mat: f64 = c
            .rows
            .iter()
            .enumerate()
            .map(|(i, r)| r.line.qty * (1.0 + i as f64))
            .sum();
        close(c.totals[0].material, a_mat);
        close(c.totals[0].tax, a_mat * 0.1);
        close(c.totals[0].total, a_mat * 1.1 + 50.0);
    }

    #[test]
    fn apply_supplier_sets_prices_and_reports() {
        let mut e = quoted();
        let list = request_list(&e, RequestGroup::Section).unwrap();
        let r = apply_quotes(&mut e, ApplyChoice::Supplier(0)).unwrap();
        assert!(r.unpriced.is_empty());
        close(r.freight, 50.0);
        for (i, l) in list.iter().enumerate() {
            let mp = current_price(&e, &l.material()).unwrap();
            close(unit_of(&mp), 1.0 + i as f64);
        }
        close(r.bid_after, e.price().unwrap().bid_total);
        assert!(r.lines().last().unwrap().contains("Bid total"));
        // Applying the same supplier again changes nothing.
        let again = apply_quotes(&mut e, ApplyChoice::Supplier(0)).unwrap();
        assert!(again.changes.is_empty());
        close(again.bid_before, again.bid_after);
    }

    /// No section or additional markups, so a posted other cost moves the bid by itself.
    fn quoted_at_cost() -> Estimate {
        let mut e = quoted();
        e.sections.clear();
        e.additional.clear();
        e
    }

    #[test]
    fn freight_and_tax_post_as_other_cost() {
        let mut bare = quoted_at_cost();
        for q in &mut bare.quotes.quotes {
            q.freight = 0.0;
            q.tax_pct = 0.0;
        }
        let r0 = apply_quotes(&mut bare, ApplyChoice::Supplier(0)).unwrap();
        assert!(r0.posted.is_empty());
        let mut e = quoted_at_cost();
        let r = apply_quotes(&mut e, ApplyChoice::Supplier(0)).unwrap();
        let a_mat = compare(&e).unwrap().totals[0].material;
        close(r.freight, 50.0);
        close(r.tax, a_mat * 0.1);
        assert_eq!(r.posted.len(), 2);
        close(r.bid_after - r0.bid_after, r.freight + r.tax);
        assert!(e
            .other
            .iter()
            .any(|c| c.description == "Supplier freight: Supplier A"));
        // Applying again replaces the rows instead of adding a second set.
        let again = apply_quotes(&mut e, ApplyChoice::Supplier(0)).unwrap();
        close(again.bid_after, r.bid_after);
        assert_eq!(e.other.len(), bare.other.len() + 2);
    }

    #[test]
    fn low_per_item_posts_each_suppliers_share() {
        let mut bare = quoted_at_cost();
        for q in &mut bare.quotes.quotes {
            q.freight = 0.0;
            q.tax_pct = 0.0;
        }
        let r0 = apply_quotes(&mut bare, ApplyChoice::LowPerItem).unwrap();
        let mut e = quoted_at_cost();
        e.quotes.quotes[1].freight = 20.0;
        e.quotes.quotes[1].tax_pct = 5.0;
        let c = compare(&e).unwrap();
        let mut share = [0.0, 0.0];
        for row in &c.rows {
            let i = row.low.unwrap();
            share[i] += row.line.qty * row.prices[i].unwrap();
        }
        let r = apply_quotes(&mut e, ApplyChoice::LowPerItem).unwrap();
        close(r.freight, 70.0);
        close(r.tax, share[0] * 0.1 + share[1] * 0.05);
        close(r.bid_after - r0.bid_after, r.freight + r.tax);
    }

    #[test]
    fn section_sales_tax_is_not_doubled() {
        let mut e = quoted_at_cost();
        let sec = request_list(&e, RequestGroup::Section).unwrap()[0]
            .group
            .clone();
        e.sections.push(crate::markup::SectionMarkup {
            section: sec,
            tax_pct: crate::markup::PerCategory::uniform(7.0),
            ..Default::default()
        });
        let r = apply_quotes(&mut e, ApplyChoice::Supplier(0)).unwrap();
        close(r.tax_left_to_section, r.tax);
        assert_eq!(r.posted.len(), 1);
        assert!(r.lines().iter().any(|l| l.contains("not posted")));
    }

    #[test]
    fn apply_low_per_item_mixes_suppliers() {
        let mut e = quoted();
        let r = apply_quotes(&mut e, ApplyChoice::LowPerItem).unwrap();
        assert_eq!(r.changes[0].supplier, "Supplier B");
        close(r.changes[0].after, 0.5);
        assert_eq!(r.changes.last().unwrap().supplier, "Supplier A");
        // Material cost on the bid is the low-per-item material when nothing rounds.
        let c = compare(&e).unwrap();
        let bill: f64 = e.price().unwrap().bill.iter().map(|t| t.cost).sum();
        close(bill, c.low_per_item_material);
    }

    #[test]
    fn container_items_keep_their_form() {
        let mp = with_unit(
            Some(MaterialPrice::PerContainer {
                price: 30.0,
                units: 10.0,
            }),
            2.5,
        );
        assert_eq!(
            mp,
            MaterialPrice::PerContainer {
                price: 25.0,
                units: 10.0
            }
        );
        let mp = with_unit(
            Some(MaterialPrice::PerUnit {
                price: 1.0,
                per: 100.0,
            }),
            0.25,
        );
        close(unit_of(&mp), 0.25);
    }

    #[test]
    fn writes_request_and_comparison_sheets() {
        use calamine::{open_workbook, Reader, Xlsx};
        let e = quoted();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("request.xlsx");
        write_request(&path, &e, RequestGroup::Category).unwrap();
        let wb: Xlsx<_> = open_workbook(&path).unwrap();
        assert_eq!(
            wb.sheet_names(),
            vec!["Material Request", "Quote Comparison"]
        );
    }

    #[test]
    fn quote_book_round_trips_and_defaults() {
        let e = quoted();
        let back = Estimate::from_json(&e.to_json().unwrap()).unwrap();
        assert_eq!(back.quotes, e.quotes);
        let plain = Estimate::from_json(r#"{"name":"x"}"#).unwrap();
        assert!(plain.quotes.is_empty());
    }

    #[test]
    fn bad_input_is_an_error() {
        let mut e = quoted();
        e.quotes.quotes[0].prices[0].unit_price = -1.0;
        assert!(matches!(compare(&e), Err(BidError::BadQuote(_))));
        let mut e = quoted();
        e.quotes.quotes[1].freight = f64::NAN;
        assert!(matches!(
            apply_quotes(&mut e, ApplyChoice::LowPerItem),
            Err(BidError::BadQuote(_))
        ));
        let mut e = quoted();
        e.quotes.quotes[0].supplier = " ".into();
        assert!(matches!(compare(&e), Err(BidError::BlankName(_))));
        let mut e = quoted();
        let snapshot = e.clone();
        assert!(matches!(
            apply_quotes(&mut e, ApplyChoice::Supplier(9)),
            Err(BidError::UnknownSupplier(9))
        ));
        assert_eq!(e, snapshot);
    }
}
