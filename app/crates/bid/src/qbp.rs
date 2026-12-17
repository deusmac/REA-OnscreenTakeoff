//! Converts a QuickBid bid package read by `rea-quickbid` into a rea-bid [`Estimate`]
//! (bid package import, QB-14-010 to QB-14-021; import always makes a new bid).
//!
//! What maps:
//! - `BidItems` to [`Item`]: code, description, UOM, waste (QB-05-016), material price per
//!   1, 100 or 1000 units (QB-05-089, QB-07-058), labor production per hour (QB-05-104).
//! - `BidItemSizes` used by a detail become their own item `"<code> <size>"` with the
//!   size's price, production and waste (QB-05-089 "per piece").
//! - `BidConditions` with `BidDetails` to [`Condition`] lines (QB-07-001, QB-07-051);
//!   quantities are the sum of `BidAreaConditions` (QB-06-019).
//! - Template conditions to [`Assembly`] (QB-04-032 to QB-04-037).
//! - `BidWages` to [`PayrollClass`] with up to eight burdens (QB-03-013 to QB-03-016).
//! - `BidItemInstallers` rows to an item's crew (QB-05-098).
//! - `BidMarkups` percentage columns to [`SectionMarkup`] (QB-08-055 to QB-08-063).
//! - `BidEquipment` and `BidOthers` to [`Charge`] (QB-02-029 to QB-02-032).
//! - Bid hours per day, markup method and labor-on-waste to [`Options`] (QB-03-005).
//!
//! Gaps (listed in every [`ImportReport`]): enumeration labels are not in the package, so
//! UOM, quantity method and markup method codes go through a guessed [`QbpMapping`] the
//! caller can replace; section names live in masters, so sections are named by UID;
//! container pricing, chains, mixtures, stock/clean/supervision indirects, subs, typed
//! quantities and alternates are not imported.

use std::collections::{BTreeMap, BTreeSet};

use rea_quickbid::{BidItem, BidPackage, Detail, Extras, ItemSize};

use crate::estimate::{Assembly, Charge, Condition, Item, LaborSpec, Line, MaterialPrice, Options};
use crate::labor::{Burden, CrewMember, PayrollClass, MAX_BURDENS};
use crate::markup::{Category, MarkupMethod, PerCategory, SectionMarkup};
use crate::qty::{QtyMethod, Uom};
use crate::Estimate;

/// Package lengths are tenths of a millimetre; feet = value / 3048.
// shortcut: unit taken from the format notes (one sample job); a job-level unit setting,
// if one exists, is not read.
pub const TENTHS_MM_PER_FOOT: f64 = 3048.0;

/// Errors that stop an import: values no estimate can hold.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum QbpError {
    #[error("{table} row {uid}: {field} is not a number")]
    NotANumber {
        table: &'static str,
        uid: String,
        field: &'static str,
    },
    #[error("item {0} has negative waste")]
    NegativeWaste(String),
    #[error("item code {0} appears twice")]
    DuplicateItemCode(String),
    #[error("item {0} has an empty code")]
    EmptyItemCode(String),
}

/// One thing left out of the estimate, and why.
#[derive(Debug, Clone, PartialEq)]
pub struct Skipped {
    /// Table name, for example `BidItems`.
    pub table: &'static str,
    pub uid: String,
    pub reason: String,
}

/// What the import kept, guessed and left out.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ImportReport {
    pub skipped: Vec<Skipped>,
    /// Package features the converter does not map at all.
    pub gaps: Vec<String>,
    /// Raw tables present in the package that were not imported.
    pub unread_tables: Vec<String>,
}

impl ImportReport {
    fn skip(&mut self, table: &'static str, uid: &str, reason: impl Into<String>) {
        self.skipped.push(Skipped {
            table,
            uid: uid.to_string(),
            reason: reason.into(),
        });
    }
}

/// Meaning of QuickBid enumeration codes. The labels are not in the package, so the
/// defaults are guesses; replace them once a code is confirmed against the program.
#[derive(Debug, Clone, PartialEq)]
pub struct QbpMapping {
    pub uom: BTreeMap<i64, Uom>,
    pub qty_method: BTreeMap<i64, QtyMethod>,
    pub markup_method: BTreeMap<i64, MarkupMethod>,
}

impl Default for QbpMapping {
    fn default() -> Self {
        // shortcut: UOM codes guessed as positions in the QB-01-036 unit list.
        let uom = [
            Uom::EA,
            Uom::IN,
            Uom::LF,
            Uom::LY,
            Uom::IN2,
            Uom::SF,
            Uom::SY,
            Uom::SQ,
            Uom::CF,
            Uom::CY,
        ]
        .into_iter()
        .enumerate()
        .map(|(i, u)| (i as i64, u))
        .collect();
        // shortcut: quantity method codes guessed in the order the help lists them
        // (QB-05-041, QB-05-056 to QB-05-061, QB-05-044, QB-05-043).
        let std = |horizontal, continuous| QtyMethod::Standard {
            horizontal,
            continuous,
        };
        let qty_method = BTreeMap::from([
            (0, std(false, false)),
            (1, std(true, false)),
            (2, std(false, true)),
            (3, std(true, true)),
            (4, QtyMethod::QtyTimesHeight),
            (5, QtyMethod::ConditionQty),
        ]);
        // shortcut: 0 straight, 1 gross (QB-08-015, QB-08-016).
        let markup_method = BTreeMap::from([(0, MarkupMethod::Straight), (1, MarkupMethod::Gross)]);
        QbpMapping {
            uom,
            qty_method,
            markup_method,
        }
    }
}

/// QuickBid stores condition quantities in base units: tenths of a millimetre for length,
/// their square for area and cube for volume, plain counts for EA. Checked on a real bid:
/// 639670.806 stored for 209.87 LF, the length REA measures for the same takeoff.
fn base_units_per(uom: Option<Uom>) -> f64 {
    let ft = TENTHS_MM_PER_FOOT;
    match uom {
        None | Some(Uom::EA) => 1.0,
        Some(Uom::IN) => ft / 12.0,
        Some(Uom::LF) => ft,
        Some(Uom::LY) => ft * 3.0,
        Some(Uom::IN2) => (ft / 12.0).powi(2),
        Some(Uom::SF) => ft * ft,
        Some(Uom::SY) => ft * ft * 9.0,
        Some(Uom::SQ) => ft * ft * 100.0,
        Some(Uom::CF) => ft.powi(3),
        Some(Uom::CY) => ft.powi(3) * 27.0,
        Some(Uom::MM) => 10.0,
        Some(Uom::M) => 10_000.0,
        Some(Uom::MM2) => 100.0,
        Some(Uom::M2) => 1e8,
        Some(Uom::MM3) => 1_000.0,
        Some(Uom::M3) => 1e12,
    }
}

/// `code`, or `code (2)`, `code (3)`, ... when it is already taken.
fn unique_code(code: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(code) {
        return code.to_string();
    }
    (2..)
        .map(|n| format!("{code} ({n})"))
        .find(|c| !taken(c))
        .expect("an unused number exists")
}

/// Converts a package with the default (guessed) code mapping.
pub fn from_qbp(model: &BidPackage) -> Result<(Estimate, ImportReport), QbpError> {
    from_qbp_with(model, &QbpMapping::default())
}

/// Converts a package with a caller-supplied code mapping.
pub fn from_qbp_with(
    model: &BidPackage,
    map: &QbpMapping,
) -> Result<(Estimate, ImportReport), QbpError> {
    let mut rep = ImportReport {
        skipped: Vec::new(),
        gaps: GAPS.iter().map(|g| g.to_string()).collect(),
        unread_tables: model
            .other_tables
            .iter()
            .filter(|(name, rows)| name.as_str() != "BidItemInstallers" && !rows.is_empty())
            .map(|(name, _)| name.clone())
            .collect(),
    };

    let options = options(model, map, &mut rep);
    let payroll = payroll(model, &mut rep)?;
    let mut conv = ItemConv {
        model,
        map,
        payroll_names: payroll.iter().map(|p| p.name.clone()).collect(),
        items: Vec::new(),
        by_uid: BTreeMap::new(),
        by_size: BTreeMap::new(),
    };
    conv.base_items(&mut rep)?;

    let mut conditions = Vec::new();
    let mut assemblies = Vec::new();
    for (n, c) in model.conditions.iter().enumerate() {
        let mut details: Vec<&Detail> = model.details_for(&c.uid).collect();
        details.sort_by_key(|d| d.sequence.unwrap_or(i64::MAX));
        let mut lines = Vec::new();
        for d in details {
            if let Some(l) = conv.line(d, &mut rep)? {
                lines.push(l);
            }
        }
        if c.is_template {
            assemblies.push(Assembly {
                name: c.name.clone(),
                lines,
            });
            continue;
        }
        let mut uoms = [None; 3];
        for (slot, code) in c.uom.iter().enumerate() {
            // -1 is QuickBid's "no unit" for an unused quantity slot.
            if let Some(code) = code.filter(|c| *c >= 0) {
                uoms[slot] = map.uom.get(&code).copied();
                if uoms[slot].is_none() {
                    rep.skip(
                        "BidConditions",
                        &c.uid,
                        format!("quantity {} unit: unknown UOM code {code}", slot + 1),
                    );
                }
            }
        }
        let mut quantities = [0.0; 3];
        for a in model
            .area_conditions
            .iter()
            .filter(|a| a.bid_condition_uid == c.uid)
        {
            // shortcut: an area row's quantity is multiplied by its Count (typical areas);
            // a Count of 0 or less (every row of a real bid) means no multiplier.
            let count = num("BidAreaConditions", &a.uid, "Count", a.count)?
                .filter(|c| *c > 0.0)
                .unwrap_or(1.0);
            for (slot, q) in a.quantity.iter().enumerate() {
                let q = num("BidAreaConditions", &a.uid, "Quantity", *q)?.unwrap_or(0.0);
                quantities[slot] += q * count / base_units_per(uoms[slot]);
            }
        }
        let height = num("BidConditions", &c.uid, "Height", c.height)?.unwrap_or(0.0);
        conditions.push(Condition {
            number: c.ref_no.unwrap_or(n as i64 + 1),
            name: c.name.clone(),
            quantities,
            uoms,
            height: height / TENTHS_MM_PER_FOOT,
            lines,
        });
    }

    let sections = markups(model, &mut rep)?;
    let equipment = charges("BidEquipment", &model.equipment)?;
    let other = charges("BidOthers", &model.others)?;

    let name = if model.bid.job_name.is_empty() {
        model.db_bid_name.clone()
    } else {
        model.bid.job_name.clone()
    };
    let est = Estimate {
        name,
        options,
        payroll,
        items: conv.items,
        conditions,
        assemblies,
        subs: Vec::new(),
        equipment,
        other,
        sections,
        additional: Vec::new(),
        ..Default::default()
    };
    Ok((est, rep))
}

const GAPS: &[&str] = &[
    "enumeration labels are not in the package; UOM, quantity method and markup method codes use a guessed mapping",
    "section names live in masters; sections are named by their UID",
    "material price-by codes are not decoded; every price is per unit (per 1, 100 or 1000), never per container",
    "typed (manual) line quantities are not imported; lines recalculate from the condition",
    "stock, clean and supervision indirects, per diem and bid-level additional markups are not imported",
    "item chains, mixtures, suppliers, quote requests and subcontractor quotes are not imported",
    "bid areas and alternates are not in the package; area quantities are summed per condition",
];

fn num(
    table: &'static str,
    uid: &str,
    field: &'static str,
    v: Option<f64>,
) -> Result<Option<f64>, QbpError> {
    match v {
        Some(x) if !x.is_finite() => Err(QbpError::NotANumber {
            table,
            uid: uid.to_string(),
            field,
        }),
        other => Ok(other),
    }
}

/// Section name for a section UID (names are in masters, which the reader skips).
pub fn section_name(uid: &str) -> String {
    if uid.is_empty() {
        String::new()
    } else {
        format!("QB section {uid}")
    }
}

/// Payroll class name for a `BidWages` UID.
pub fn wage_name(uid: &str) -> String {
    format!("QB wage {uid}")
}

fn is_true(v: Option<&String>) -> bool {
    matches!(
        v.map(|s| s.trim()),
        Some("1") | Some("-1") | Some("true") | Some("True")
    )
}

fn options(model: &BidPackage, map: &QbpMapping, rep: &mut ImportReport) -> Options {
    let mut o = Options {
        labor_on_waste: is_true(model.bid.extras.get("ApplyLaborToWaste")),
        ..Options::default()
    };
    if let Some(h) = model
        .bid
        .hours_per_day
        .filter(|h| h.is_finite() && *h > 0.0)
    {
        o.hours_per_day = h;
    }
    if let Some(code) = model.bid.markup_method {
        match map.markup_method.get(&code) {
            Some(m) => o.markup_method = *m,
            None => rep.skip(
                "Bid",
                &model.bid.uid,
                format!("unknown markup method code {code}; using straight markup"),
            ),
        }
    }
    o
}

fn payroll(model: &BidPackage, rep: &mut ImportReport) -> Result<Vec<PayrollClass>, QbpError> {
    let mut out = Vec::new();
    for w in &model.wages {
        let Some(base) = num("BidWages", &w.uid, "BaseWage", w.base_wage)? else {
            rep.skip("BidWages", &w.uid, "no base wage");
            continue;
        };
        let mut burdens = Vec::new();
        for b in w.burden.iter() {
            if let Some(p) = num("BidWages", &w.uid, "Burden", *b)? {
                if p != 0.0 {
                    // shortcut: burden columns read as percents; amount-type burdens
                    // (QB-03-015) cannot be told apart in the package.
                    burdens.push(Burden::Percent(p));
                }
            }
        }
        debug_assert!(burdens.len() <= MAX_BURDENS);
        out.push(PayrollClass {
            name: wage_name(&w.uid),
            base_wage: base,
            burdens,
        });
    }
    Ok(out)
}

struct ItemConv<'a> {
    model: &'a BidPackage,
    map: &'a QbpMapping,
    payroll_names: BTreeSet<String>,
    items: Vec<Item>,
    /// BidItems UID to index in `items`.
    by_uid: BTreeMap<String, usize>,
    /// BidItemSizes UID to index in `items`.
    by_size: BTreeMap<String, usize>,
}

impl ItemConv<'_> {
    fn base_items(&mut self, rep: &mut ImportReport) -> Result<(), QbpError> {
        let mut codes = BTreeSet::new();
        for it in &self.model.items {
            if it.code.trim().is_empty() {
                return Err(QbpError::EmptyItemCode(it.uid.clone()));
            }
            let Some(mut item) = self.item(it, None, rep)? else {
                continue;
            };
            // QuickBid does not keep item codes unique; a repeat gets a number (" (2)").
            item.code = unique_code(&item.code, |c| codes.contains(c));
            codes.insert(item.code.clone());
            self.by_uid.insert(it.uid.clone(), self.items.len());
            self.items.push(item);
        }
        Ok(())
    }

    /// Builds an item from a `BidItems` row and an optional size that overrides price,
    /// production and waste. None (with a report entry) when the UOM is unknown.
    fn item(
        &self,
        it: &BidItem,
        size: Option<&ItemSize>,
        rep: &mut ImportReport,
    ) -> Result<Option<Item>, QbpError> {
        let t = "BidItems";
        let uom = match it.uom {
            None => {
                rep.skip(t, &it.uid, format!("item {}: no UOM", it.code));
                return Ok(None);
            }
            Some(code) => match self.map.uom.get(&code) {
                Some(u) => *u,
                None => {
                    rep.skip(
                        t,
                        &it.uid,
                        format!("item {}: unknown UOM code {code}", it.code),
                    );
                    return Ok(None);
                }
            },
        };
        let mut waste = num(t, &it.uid, "Waste", it.waste)?;
        let mut price = num(t, &it.uid, "MatPrice", it.mat_price)?;
        let mut prod = num(t, &it.uid, "LabProd", it.lab_prod)?;
        let mut code = it.code.clone();
        if let Some(s) = size {
            let st = "BidItemSizes";
            if let Some(w) = num(st, &s.uid, "Waste", s.waste)? {
                waste = Some(w);
            }
            if let Some(p) = num(st, &s.uid, "MatPrice", s.mat_price)? {
                price = Some(p);
            }
            if let Some(p) = num(st, &s.uid, "LabProd", s.lab_prod)? {
                prod = Some(p);
            }
            // A blank size name (common: 89 of 150 sizes in one real bid) leaves the code
            // bare; `item_code` numbers it when it repeats another code.
            code = format!("{} {}", it.code, s.name).trim().to_string();
        }
        let waste_pct = waste.unwrap_or(0.0);
        if waste_pct < 0.0 {
            return Err(QbpError::NegativeWaste(code));
        }
        let per = num(t, &it.uid, "MatPricePer", it.mat_price_per)?
            .filter(|p| *p > 0.0)
            .unwrap_or(1.0);
        let material = price.map(|price| MaterialPrice::PerUnit { price, per });
        let labor = match prod.filter(|p| *p > 0.0) {
            None => None,
            Some(per_hour) => {
                let crew = self.crew(it);
                if crew.is_empty() {
                    rep.skip(
                        t,
                        &it.uid,
                        format!("item {code}: labor left off, no installer crew row"),
                    );
                    None
                } else {
                    // shortcut: LabProd read as units per crew hour (QB-05-104); the
                    // LabPriceBy code is not decoded.
                    Some(LaborSpec { per_hour, crew })
                }
            }
        };
        let default_height = num(t, &it.uid, "Height", it.height)?;
        Ok(Some(Item {
            code,
            description: it.description.clone(),
            uom,
            section: section_name(&it.section_uid),
            labor_code: String::new(),
            waste_pct,
            material,
            labor,
            oc_factors: None,
            default_height: default_height
                .filter(|h| *h > 0.0)
                .map(|h| h / TENTHS_MM_PER_FOOT),
            ..Default::default()
        }))
    }

    /// Crew from `BidItemInstallers` raw rows for an item.
    // Real packages (QuickBid 4.x): a row names `PayClassUID` and a `Crew` count; the wage is
    // the `BidWages` row with that pay class and the item's `WageTypeUID`. Older guessed
    // columns (`BidWageUID`, count in `Quantity` or `Count`) are still read. Rows naming an
    // unknown wage are dropped.
    fn crew(&self, it: &BidItem) -> Vec<CrewMember> {
        let Some(rows) = self.model.other_tables.get("BidItemInstallers") else {
            return Vec::new();
        };
        let wage_type = it.extras.get("WageTypeUID").map(|v| v.trim());
        rows.iter()
            .filter(|r| r.get("BidItemUID").map(String::as_str) == Some(it.uid.as_str()))
            .filter_map(|r: &Extras| {
                let wage_uid = match r.get("BidWageUID") {
                    Some(w) => w.clone(),
                    None => {
                        let class = r.get("PayClassUID")?.trim();
                        let mut same_class = self
                            .model
                            .wages
                            .iter()
                            .filter(|w| w.pay_class_uid.trim() == class);
                        let w = match wage_type {
                            Some(t) => same_class.find(|w| w.wage_type_uid.trim() == t),
                            None => same_class.next(),
                        }?;
                        w.uid.clone()
                    }
                };
                let class = wage_name(&wage_uid);
                if !self.payroll_names.contains(&class) {
                    return None;
                }
                let count = r
                    .get("Crew")
                    .or_else(|| r.get("Quantity"))
                    .or_else(|| r.get("Count"))
                    .and_then(|v| v.trim().parse::<f64>().ok())
                    .filter(|c| c.is_finite() && *c > 0.0)
                    .unwrap_or(1.0);
                Some(CrewMember { class, count })
            })
            .collect()
    }

    /// Item code for a detail, making the size item on first use.
    fn item_code(
        &mut self,
        d: &Detail,
        rep: &mut ImportReport,
    ) -> Result<Option<String>, QbpError> {
        let Some(&base) = self.by_uid.get(&d.bid_item_uid) else {
            let why = if self.model.item(&d.bid_item_uid).is_some() {
                "its item was skipped"
            } else {
                "item not in package"
            };
            rep.skip("BidDetails", &d.uid, why);
            return Ok(None);
        };
        if d.bid_item_size_uid.is_empty() {
            return Ok(Some(self.items[base].code.clone()));
        }
        if let Some(&i) = self.by_size.get(&d.bid_item_size_uid) {
            return Ok(Some(self.items[i].code.clone()));
        }
        let Some(size) = self.model.size(&d.bid_item_size_uid) else {
            rep.skip("BidDetails", &d.uid, "size not in package; base item used");
            return Ok(Some(self.items[base].code.clone()));
        };
        let it = self
            .model
            .item(&d.bid_item_uid)
            .expect("indexed item exists");
        let Some(mut item) = self.item(it, Some(size), rep)? else {
            return Ok(None);
        };
        item.code = unique_code(&item.code, |c| self.items.iter().any(|i| i.code == c));
        let code = item.code.clone();
        self.by_size
            .insert(d.bid_item_size_uid.clone(), self.items.len());
        self.items.push(item);
        Ok(Some(code))
    }

    fn line(&mut self, d: &Detail, rep: &mut ImportReport) -> Result<Option<Line>, QbpError> {
        let t = "BidDetails";
        let Some(code) = self.item_code(d, rep)? else {
            return Ok(None);
        };
        let raw = self.model.item(&d.bid_item_uid);
        let method_code = d.qty_method.or(raw.and_then(|i| i.qty_method));
        let method = match method_code {
            None => QtyMethod::default(),
            Some(m) => match self.map.qty_method.get(&m) {
                Some(q) => *q,
                None => {
                    rep.skip(t, &d.uid, format!("unsupported quantity method code {m}"));
                    return Ok(None);
                }
            },
        };
        let mut line = Line::new(&code);
        line.method = method;
        let oc = num(t, &d.uid, "OnCenter", d.on_center)?
            .or(raw.and_then(|i| i.on_center))
            .unwrap_or(0.0);
        line.on_center = oc / TENTHS_MM_PER_FOOT;
        // shortcut: QuickBid keeps an on-center of 0 on plain per-unit lines (a real bid's
        // blocking line); read it as no spacing division, not as an error (QB-05-040).
        if let QtyMethod::Standard {
            horizontal,
            continuous: false,
        } = line.method
        {
            if line.on_center <= 0.0 {
                line.method = QtyMethod::Standard {
                    horizontal,
                    continuous: true,
                };
            }
        }
        if let Some(l) = num(t, &d.uid, "Layers", d.layers)?
            .or(raw.and_then(|i| i.layers))
            .filter(|l| *l > 0.0)
        {
            line.layers = l;
        }
        line.height = num(t, &d.uid, "Height", d.height)?
            .filter(|h| *h > 0.0)
            .map(|h| h / TENTHS_MM_PER_FOOT);
        // shortcut: a detail production that differs from the item's becomes a production
        // adjust percent on the line (QB-10-007).
        let item_prod = self
            .items
            .iter()
            .find(|i| i.code == code)
            .and_then(|i| i.labor.as_ref())
            .map(|l| l.per_hour);
        if let (Some(dp), Some(ip)) = (num(t, &d.uid, "LabProd", d.lab_prod)?, item_prod) {
            if dp > 0.0 && ip > 0.0 {
                line.pct_base = dp / ip * 100.0;
            }
        }
        if !d.section_uid.is_empty() {
            line.section = Some(section_name(&d.section_uid));
        }
        Ok(Some(line))
    }
}

/// Category prefixes in `BidMarkups` column names.
const CATEGORY_PREFIX: [(Category, &str); 5] = [
    (Category::Material, "Mat"),
    (Category::Labor, "Lab"),
    (Category::Sub, "Subs"),
    (Category::Equipment, "Equip"),
    (Category::Other, "Other"),
];

fn markups(model: &BidPackage, rep: &mut ImportReport) -> Result<Vec<SectionMarkup>, QbpError> {
    let mut out: Vec<SectionMarkup> = Vec::new();
    for m in &model.markups {
        let mut s = SectionMarkup {
            section: section_name(&m.section_uid),
            ..Default::default()
        };
        let read = |kind: &'static str| -> Result<PerCategory, QbpError> {
            let mut pc = PerCategory::default();
            for (cat, prefix) in CATEGORY_PREFIX {
                let key = format!("{prefix}{kind}Pct");
                if let Some(v) = m.extras.get(&key) {
                    let x: f64 = v.trim().parse().map_err(|_| QbpError::NotANumber {
                        table: "BidMarkups",
                        uid: m.uid.clone(),
                        field: kind,
                    })?;
                    if !x.is_finite() {
                        return Err(QbpError::NotANumber {
                            table: "BidMarkups",
                            uid: m.uid.clone(),
                            field: kind,
                        });
                    }
                    pc.0[cat.index()] = x;
                }
            }
            Ok(pc)
        };
        s.escalation_pct = read("Escalation")?;
        s.tax_pct = read("Tax")?;
        s.overhead_pct = read("Overhead")?;
        s.profit_pct = read("Profit")?;
        if out.iter().any(|o| o.section == s.section) {
            rep.skip(
                "BidMarkups",
                &m.uid,
                format!("second markup row for {:?}; first one kept", s.section),
            );
            continue;
        }
        out.push(s);
    }
    Ok(out)
}

fn charges(table: &'static str, rows: &[rea_quickbid::Charge]) -> Result<Vec<Charge>, QbpError> {
    let mut v: Vec<&rea_quickbid::Charge> = rows.iter().collect();
    v.sort_by_key(|c| c.sequence.unwrap_or(i64::MAX));
    v.into_iter()
        .map(|c| {
            Ok(Charge {
                description: c.description.clone(),
                section: section_name(&c.section_uid),
                qty: num(table, &c.uid, "Quantity", c.quantity)?.unwrap_or(0.0),
                rate: num(table, &c.uid, "Rate", c.rate)?.unwrap_or(0.0),
                labor_rate: num(table, &c.uid, "LabRate", c.lab_rate)?.unwrap_or(0.0),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rea_quickbid::{AreaCondition, Bid, BidItem, Condition as QbCondition, Markup, Wage};

    fn close(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-6, "{a} != {b}");
    }

    fn item(uid: &str, code: &str, uom: i64) -> BidItem {
        BidItem {
            uid: uid.into(),
            code: code.into(),
            description: format!("{code} desc"),
            uom: Some(uom),
            section_uid: "9".into(),
            ..Default::default()
        }
    }

    fn detail(uid: &str, cond: &str, item: &str, seq: i64) -> Detail {
        Detail {
            uid: uid.into(),
            bid_condition_uid: cond.into(),
            bid_item_uid: item.into(),
            sequence: Some(seq),
            ..Default::default()
        }
    }

    /// A small invented wall: studs (EA, 16 in OC), board (SF) with labor, one area.
    fn wall() -> BidPackage {
        let mut stud = item("1", "STUD", 0);
        stud.mat_price = Some(350.0);
        stud.mat_price_per = Some(100.0);
        stud.waste = Some(5.0);
        let mut board = item("2", "GWB", 5);
        board.mat_price = Some(0.5);
        board.lab_prod = Some(100.0);
        let mut oc = detail("10", "100", "1", 1);
        oc.on_center = Some(4064.0); // 16 in
        let mut bd = detail("11", "100", "2", 2);
        bd.qty_method = Some(2); // continuous
        bd.layers = Some(2.0);
        let mut installers = BTreeMap::new();
        installers.insert(
            "BidItemInstallers".to_string(),
            vec![Extras::from([
                ("BidItemUID".to_string(), "2".to_string()),
                ("BidWageUID".to_string(), "50".to_string()),
                ("Quantity".to_string(), "2".to_string()),
            ])],
        );
        BidPackage {
            bid: Bid {
                uid: "1".into(),
                job_name: "Test wall".into(),
                hours_per_day: Some(10.0),
                markup_method: Some(0),
                ..Default::default()
            },
            conditions: vec![QbCondition {
                uid: "100".into(),
                name: "Wall A".into(),
                ref_no: Some(7),
                height: Some(33528.0), // 11 ft
                uom: [Some(2), Some(5), None],
                ..Default::default()
            }],
            area_conditions: vec![
                AreaCondition {
                    uid: "200".into(),
                    bid_condition_uid: "100".into(),
                    count: Some(2.0),
                    // 50 LF and 550 SF in QuickBid's base units (tenths of a millimetre).
                    quantity: [Some(50.0 * 3048.0), Some(550.0 * 3048.0 * 3048.0), None],
                    ..Default::default()
                },
                AreaCondition {
                    uid: "201".into(),
                    bid_condition_uid: "100".into(),
                    count: Some(0.0),
                    quantity: [Some(10.0 * 3048.0), None, None],
                    ..Default::default()
                },
            ],
            items: vec![stud, board],
            details: vec![bd, oc],
            wages: vec![Wage {
                uid: "50".into(),
                base_wage: Some(30.0),
                burden: [Some(10.0), Some(5.0), None, None, None, None, None, None],
                ..Default::default()
            }],
            other_tables: installers,
            ..Default::default()
        }
    }

    // QB-14-010, QB-07-001, QB-06-019: condition, quantities and line order map.
    #[test]
    fn maps_condition_quantities_and_lines() {
        let (e, rep) = from_qbp(&wall()).unwrap();
        assert_eq!(e.name, "Test wall");
        let c = &e.conditions[0];
        assert_eq!(c.number, 7);
        close(c.height, 11.0);
        close(c.quantities[0], 110.0);
        close(c.quantities[1], 1100.0);
        assert_eq!(c.uoms, [Some(Uom::LF), Some(Uom::SF), None]);
        assert_eq!(c.lines.len(), 2);
        assert_eq!(c.lines[0].item, "STUD");
        close(c.lines[0].on_center, 16.0 / 12.0);
        assert_eq!(c.lines[1].item, "GWB");
        assert_eq!(
            c.lines[1].method,
            QtyMethod::Standard {
                horizontal: false,
                continuous: true
            }
        );
        close(c.lines[1].layers, 2.0);
        assert!(rep.skipped.is_empty(), "{:?}", rep.skipped);
        assert!(!rep.gaps.is_empty());
    }

    // QB-05-016, QB-05-089, QB-07-058, QB-05-098, QB-03-013: items, crew and payroll.
    #[test]
    fn maps_items_payroll_and_crew() {
        let (e, _) = from_qbp(&wall()).unwrap();
        let stud = e.item("STUD").unwrap();
        assert_eq!(stud.uom, Uom::EA);
        close(stud.waste_pct, 5.0);
        assert_eq!(
            stud.material,
            Some(MaterialPrice::PerUnit {
                price: 350.0,
                per: 100.0
            })
        );
        assert!(stud.labor.is_none());
        assert_eq!(stud.section, "QB section 9");
        let gwb = e.item("GWB").unwrap();
        let lab = gwb.labor.as_ref().unwrap();
        close(lab.per_hour, 100.0);
        assert_eq!(lab.crew[0].class, "QB wage 50");
        close(lab.crew[0].count, 2.0);
        assert_eq!(e.payroll.len(), 1);
        close(e.payroll[0].burden_pct().unwrap(), 15.0);
        close(e.options.hours_per_day, 10.0);
        // The imported estimate prices.
        let p = e.price().unwrap();
        assert!(p.bid_total > 0.0);
    }

    // QB-05-098, QB-03-013: real packages name the installer by pay class and crew size;
    // the wage is that pay class's row for the item's wage type.
    #[test]
    fn crew_by_pay_class_and_wage_type() {
        let mut pkg = wall();
        pkg.wages = vec![
            Wage {
                uid: "60".into(),
                pay_class_uid: "7".into(),
                wage_type_uid: "4".into(),
                base_wage: Some(20.0),
                ..Default::default()
            },
            Wage {
                uid: "61".into(),
                pay_class_uid: "7".into(),
                wage_type_uid: "6".into(),
                base_wage: Some(30.0),
                ..Default::default()
            },
        ];
        pkg.items[1]
            .extras
            .insert("WageTypeUID".to_string(), "6".to_string());
        pkg.other_tables.insert(
            "BidItemInstallers".to_string(),
            vec![Extras::from([
                ("BidItemUID".to_string(), "2".to_string()),
                ("PayClassUID".to_string(), "7".to_string()),
                ("Crew".to_string(), "3".to_string()),
            ])],
        );
        let (e, rep) = from_qbp(&pkg).unwrap();
        let lab = e.item("GWB").unwrap().labor.as_ref().unwrap();
        assert_eq!(lab.crew[0].class, "QB wage 61");
        close(lab.crew[0].count, 3.0);
        assert!(rep
            .skipped
            .iter()
            .all(|s| !s.reason.contains("no installer")));
    }

    // QB-05-040: an on-center of 0 on a per-unit line prices the condition quantity as is.
    #[test]
    fn zero_on_center_line_prices_without_spacing() {
        let mut pkg = wall();
        pkg.details[1].on_center = Some(0.0);
        let (e, _) = from_qbp(&pkg).unwrap();
        let stud = &e.conditions[0].lines[0];
        assert_eq!(
            stud.method,
            QtyMethod::Standard {
                horizontal: false,
                continuous: true
            }
        );
        assert!(e.price().is_ok());
    }

    // QB-01-036, QB-05-041: unknown UOM and method codes are reported, not guessed.
    #[test]
    fn unknown_codes_are_reported() {
        let mut pkg = wall();
        pkg.items.push(item("3", "ODD", 99));
        pkg.details.push(detail("12", "100", "3", 3));
        pkg.details[0].qty_method = Some(42);
        let (e, rep) = from_qbp(&pkg).unwrap();
        assert!(e.item("ODD").is_none());
        assert_eq!(e.conditions[0].lines.len(), 1);
        let reasons: Vec<&str> = rep.skipped.iter().map(|s| s.reason.as_str()).collect();
        assert!(reasons.iter().any(|r| r.contains("unknown UOM code 99")));
        assert!(reasons.iter().any(|r| r.contains("its item was skipped")));
        assert!(reasons
            .iter()
            .any(|r| r.contains("unsupported quantity method code 42")));
    }

    // QB-04-032 to QB-04-037: template conditions become assemblies.
    #[test]
    fn templates_become_assemblies() {
        let mut pkg = wall();
        pkg.conditions[0].is_template = true;
        let (e, _) = from_qbp(&pkg).unwrap();
        assert!(e.conditions.is_empty());
        assert_eq!(e.assemblies.len(), 1);
        assert_eq!(e.assemblies[0].name, "Wall A");
        assert_eq!(e.assemblies[0].lines.len(), 2);
    }

    // QB-05-089 (per piece): a detail size becomes its own item with the size price.
    #[test]
    fn sizes_become_items() {
        let mut pkg = wall();
        pkg.item_sizes.push(ItemSize {
            uid: "300".into(),
            bid_item_uid: "1".into(),
            name: "3-5/8".into(),
            mat_price: Some(420.0),
            ..Default::default()
        });
        pkg.details[1].bid_item_size_uid = "300".into();
        let (e, _) = from_qbp(&pkg).unwrap();
        let sized = e.item("STUD 3-5/8").unwrap();
        assert_eq!(
            sized.material,
            Some(MaterialPrice::PerUnit {
                price: 420.0,
                per: 100.0
            })
        );
        assert_eq!(e.conditions[0].lines[0].item, "STUD 3-5/8");
    }

    // QB-05-089: QuickBid allows two sizes of one item with blank names and different
    // prices (seen in a real bid); each keeps its own price under a numbered code.
    #[test]
    fn blank_named_sizes_of_one_item_import_side_by_side() {
        let mut pkg = wall();
        for (uid, price) in [("300", 525.0), ("301", 0.0)] {
            pkg.item_sizes.push(ItemSize {
                uid: uid.into(),
                bid_item_uid: "1".into(),
                name: String::new(),
                mat_price: Some(price),
                ..Default::default()
            });
        }
        let mut second = pkg.details[1].clone();
        second.uid = "12".into();
        second.bid_item_size_uid = "301".into();
        pkg.details[1].bid_item_size_uid = "300".into();
        pkg.details.push(second);
        let (e, _) = from_qbp(&pkg).unwrap();
        let price = |code: &str| match e.item(code).unwrap().material {
            Some(MaterialPrice::PerUnit { price, .. }) => price,
            ref other => panic!("{other:?}"),
        };
        assert_eq!(price("STUD"), 350.0);
        assert_eq!(price("STUD (2)"), 525.0);
        assert_eq!(price("STUD (3)"), 0.0);
        let mut lines: Vec<&str> = e.conditions[0]
            .lines
            .iter()
            .map(|l| l.item.as_str())
            .collect();
        lines.sort_unstable();
        assert_eq!(lines, ["GWB", "STUD (2)", "STUD (3)"]);
    }

    // QB-08-055 to QB-08-063, QB-02-029: markups, equipment and unread tables.
    #[test]
    fn maps_markups_charges_and_lists_unread_tables() {
        let mut pkg = wall();
        pkg.markups.push(Markup {
            uid: "1".into(),
            section_uid: "9".into(),
            extras: Extras::from([
                ("MatProfitPct".to_string(), "10".to_string()),
                ("LabOverheadPct".to_string(), "12.5".to_string()),
                ("SubsTaxPct".to_string(), "7".to_string()),
            ]),
            ..Default::default()
        });
        pkg.equipment.push(rea_quickbid::Charge {
            uid: "1".into(),
            description: "Lift".into(),
            quantity: Some(2.0),
            rate: Some(450.0),
            ..Default::default()
        });
        pkg.other_tables
            .insert("BidItemChains".into(), vec![Extras::new()]);
        let (e, rep) = from_qbp(&pkg).unwrap();
        let s = &e.sections[0];
        assert_eq!(s.section, "QB section 9");
        close(s.profit_pct.get(Category::Material), 10.0);
        close(s.overhead_pct.get(Category::Labor), 12.5);
        close(s.tax_pct.get(Category::Sub), 7.0);
        close(e.equipment[0].qty * e.equipment[0].rate, 900.0);
        assert_eq!(rep.unread_tables, vec!["BidItemChains".to_string()]);
    }

    #[test]
    fn bad_input_is_an_error() {
        let mut pkg = wall();
        pkg.items[0].mat_price = Some(f64::NAN);
        assert!(matches!(
            from_qbp(&pkg),
            Err(QbpError::NotANumber {
                field: "MatPrice",
                ..
            })
        ));
        let mut pkg = wall();
        pkg.items[0].waste = Some(-1.0);
        assert_eq!(
            from_qbp(&pkg).unwrap_err(),
            QbpError::NegativeWaste("STUD".into())
        );
        let mut pkg = wall();
        pkg.items[1].code = "STUD".into();
        let (est, _) = from_qbp(&pkg).unwrap();
        let codes: Vec<&str> = est.items.iter().map(|i| i.code.as_str()).collect();
        assert!(
            codes.contains(&"STUD") && codes.contains(&"STUD (2)"),
            "{codes:?}"
        );
        let mut pkg = wall();
        pkg.markups.push(Markup {
            uid: "1".into(),
            extras: Extras::from([("MatProfitPct".to_string(), "ten".to_string())]),
            ..Default::default()
        });
        assert!(from_qbp(&pkg).is_err());
    }
}
