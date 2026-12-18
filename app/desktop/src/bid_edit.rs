//! Pure edit helpers for the Bid window: add, delete and validate items, Condition lines,
//! additional markups and payroll classes on a `rea_bid::Estimate`. No egui here, so every
//! rule is unit tested; `bid_ui` only draws and calls these.

use rea_bid::labor::PayrollClass;
use rea_bid::markup::{AdditionalMarkup, AdditionalMethod, ApplyTo};
use rea_bid::{
    Alternate, ChangeOrder, Estimate, InsertMode, Item, LaborSpec, Line, MaterialPrice, QtyDelta,
    QtyMethod, SectionMarkup, Uom,
};

/// Every unit an item can carry, in combo order (QB-01-036 to QB-01-039).
pub const UOMS: [Uom; 16] = [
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
    Uom::MM,
    Uom::M,
    Uom::MM2,
    Uom::M2,
    Uom::MM3,
    Uom::M3,
];

/// First free code of the form `ITEM-n`.
pub fn next_item_code(est: &Estimate) -> String {
    (1..)
        .map(|n| format!("ITEM-{n}"))
        .find(|c| est.item(c).is_none())
        .unwrap_or_default()
}

/// Appends a blank material item with a unique code and returns its index (QB-05-001).
pub fn add_item(est: &mut Estimate) -> usize {
    let code = next_item_code(est);
    est.items.push(Item {
        code,
        description: "New item".into(),
        uom: Uom::EA,
        section: est
            .items
            .last()
            .map_or_else(String::new, |i| i.section.clone()),
        labor_code: String::new(),
        waste_pct: 0.0,
        material: Some(MaterialPrice::PerUnit {
            price: 0.0,
            per: 1.0,
        }),
        labor: None,
        oc_factors: None,
        default_height: None,
        ..Default::default()
    });
    est.items.len() - 1
}

/// How many Condition and assembly lines use item `code`.
pub fn item_uses(est: &Estimate, code: &str) -> usize {
    let conds = est.conditions.iter().flat_map(|c| &c.lines);
    let asms = est.assemblies.iter().flat_map(|a| &a.lines);
    conds.chain(asms).filter(|l| l.item == code).count()
}

/// Deletes item `idx`. Lines that use it, in Conditions and assemblies, are removed too,
/// because a line without its item cannot be priced (the bid would fail with
/// UnknownItem). Returns how many lines went. The UI shows that count before the click.
pub fn delete_item(est: &mut Estimate, idx: usize) -> Result<usize, String> {
    if idx >= est.items.len() {
        return Err("no such item".into());
    }
    let code = est.items.remove(idx).code;
    let before = item_uses(est, &code);
    for c in &mut est.conditions {
        c.lines.retain(|l| l.item != code);
    }
    for a in &mut est.assemblies {
        a.lines.retain(|l| l.item != code);
    }
    // Mixture parts and chained items that named it go too (QB-05-004).
    for it in &mut est.items {
        if let Some(m) = &mut it.mixture {
            m.parts.retain(|p| p.item != code);
        }
        it.chain.retain(|p| p.item != code);
    }
    Ok(before)
}

/// Renames item `idx` to `new`, carrying every line that uses it along (QB-05-016: one
/// code per item in the bid). Refuses an empty or duplicate code.
pub fn rename_item(est: &mut Estimate, idx: usize, new: &str) -> Result<(), String> {
    let new = new.trim();
    if new.is_empty() {
        return Err("item code cannot be empty".into());
    }
    let old = est.items.get(idx).ok_or("no such item")?.code.clone();
    if old == new {
        return Ok(());
    }
    if est.item(new).is_some() {
        return Err(format!("item code {new} is already used"));
    }
    est.items[idx].code = new.into();
    let lines = est
        .conditions
        .iter_mut()
        .flat_map(|c| c.lines.iter_mut())
        .chain(est.assemblies.iter_mut().flat_map(|a| a.lines.iter_mut()));
    for l in lines {
        if l.item == old {
            l.item = new.into();
        }
    }
    for it in &mut est.items {
        let mix = it.mixture.iter_mut().flat_map(|m| m.parts.iter_mut());
        for p in mix.chain(it.chain.iter_mut()) {
            if p.item == old {
                p.item = new.into();
            }
        }
    }
    Ok(())
}

/// Turns labor on or off for an item. On gives a one-person crew of the first payroll
/// class at 1 unit per hour, so the item prices at once (QB-05-098).
pub fn set_labor(est: &mut Estimate, idx: usize, on: bool) {
    let first = est.payroll.first().map(|p| p.name.clone());
    let Some(item) = est.items.get_mut(idx) else {
        return;
    };
    item.labor = match (on, first) {
        (false, _) => None,
        (true, class) => Some(LaborSpec {
            per_hour: 1.0,
            crew: class
                .map(|class| rea_bid::labor::CrewMember { class, count: 1.0 })
                .into_iter()
                .collect(),
        }),
    };
}

/// Adds a line for item `code` to Condition `cond` and returns the line index
/// (QB-07-051). The method is a guess the user can change:
/// same unit as the Condition's chosen quantity takes it as is (QB-05-043); otherwise a
/// continuous standard line, which needs no on-center spacing.
// shortcut: QuickBid fills the line from the item's own defaults; we only pick a method.
pub fn add_line(est: &mut Estimate, cond: usize, code: &str) -> Result<usize, String> {
    let item = est
        .item(code)
        .ok_or_else(|| format!("unknown item {code}"))?;
    let uom = item.uom;
    let c = est.conditions.get_mut(cond).ok_or("no such Condition")?;
    let mut line = Line::new(code);
    line.method = if c.uoms[line.qty_source.index()] == Some(uom) {
        QtyMethod::ConditionQty
    } else {
        QtyMethod::Standard {
            horizontal: false,
            continuous: true,
        }
    };
    c.lines.push(line);
    Ok(c.lines.len() - 1)
}

/// Removes line `line` of Condition `cond`.
pub fn delete_line(est: &mut Estimate, cond: usize, line: usize) -> Result<(), String> {
    let c = est.conditions.get_mut(cond).ok_or("no such Condition")?;
    if line >= c.lines.len() {
        return Err("no such line".into());
    }
    c.lines.remove(line);
    Ok(())
}

/// Inserts assembly `asm` into Condition `cond` (QB-07-066 to QB-07-073). Returns the
/// line count after.
pub fn insert_assembly(
    est: &mut Estimate,
    cond: usize,
    asm: usize,
    mode: InsertMode,
) -> Result<usize, String> {
    let a = est.assemblies.get(asm).ok_or("no such assembly")?.clone();
    let c = est.conditions.get_mut(cond).ok_or("no such Condition")?;
    c.insert_assembly(&a, mode);
    Ok(c.lines.len())
}

/// Every CSI section the bid uses or marks up, sorted, no blanks (QB-08-055).
pub fn sections(est: &Estimate) -> Vec<String> {
    let mut out: Vec<String> = est
        .items
        .iter()
        .map(|i| i.section.clone())
        .chain(
            est.conditions
                .iter()
                .flat_map(|c| &c.lines)
                .filter_map(|l| l.section.clone()),
        )
        .chain(est.subs.iter().map(|s| s.section.clone()))
        .chain(est.equipment.iter().map(|s| s.section.clone()))
        .chain(est.other.iter().map(|s| s.section.clone()))
        .chain(est.sections.iter().map(|s| s.section.clone()))
        .filter(|s| !s.trim().is_empty())
        .collect();
    out.sort();
    out.dedup();
    out
}

/// The markup row for `section`, made on first use (QB-08-055).
pub fn section_markup<'a>(est: &'a mut Estimate, section: &str) -> &'a mut SectionMarkup {
    let i = match est.sections.iter().position(|m| m.section == section) {
        Some(i) => i,
        None => {
            est.sections.push(SectionMarkup {
                section: section.into(),
                ..Default::default()
            });
            est.sections.len() - 1
        }
    };
    &mut est.sections[i]
}

/// Appends a 0 % additional markup on the running total (QB-08-064).
pub fn add_additional(est: &mut Estimate) -> usize {
    est.additional.push(AdditionalMarkup {
        description: "Markup".into(),
        method: AdditionalMethod::Percent {
            pct: 0.0,
            gross: false,
        },
        apply_to: ApplyTo::RunningTotal,
    });
    est.additional.len() - 1
}

/// Deletes additional markup row `idx`. Later rows that pointed at it fall back to the
/// running total; rows that pointed further down shift up by one, so they keep their
/// target (QB-08-066).
pub fn delete_additional(est: &mut Estimate, idx: usize) -> Result<(), String> {
    if idx >= est.additional.len() {
        return Err("no such markup row".into());
    }
    est.additional.remove(idx);
    for a in &mut est.additional {
        if let ApplyTo::Row(t) = a.apply_to {
            a.apply_to = match t.cmp(&idx) {
                std::cmp::Ordering::Less => ApplyTo::Row(t),
                std::cmp::Ordering::Equal => ApplyTo::RunningTotal,
                std::cmp::Ordering::Greater => ApplyTo::Row(t - 1),
            };
        }
    }
    Ok(())
}

/// Parses a typed dollar amount: commas, a leading `$` and spaces are allowed.
pub fn parse_money(text: &str) -> Result<f64, String> {
    let clean: String = text
        .chars()
        .filter(|c| !matches!(c, ',' | '$' | ' '))
        .collect();
    let v: f64 = clean
        .parse()
        .map_err(|_| format!("{} is not an amount", text.trim()))?;
    if !v.is_finite() || v <= 0.0 {
        return Err("target selling price must be more than zero".into());
    }
    Ok(v)
}

/// Back-solves one profit percent for the typed target selling price (QB-11-005 to
/// QB-11-009). Leaves the estimate unchanged on error.
pub fn solve_target(est: &mut Estimate, text: &str) -> Result<f64, String> {
    let target = parse_money(text)?;
    let mut trial = est.clone();
    let pct = trial.set_selling_price(target).map_err(|e| e.to_string())?;
    *est = trial;
    Ok(pct)
}

/// Appends a payroll class with a unique name (QB-03-013).
pub fn add_class(est: &mut Estimate) -> usize {
    let name = (1..)
        .map(|n| format!("Class {n}"))
        .find(|n| !est.payroll.iter().any(|p| &p.name == n))
        .unwrap_or_default();
    est.payroll.push(PayrollClass {
        name,
        base_wage: 0.0,
        burdens: vec![],
    });
    est.payroll.len() - 1
}

/// How many crew rows use payroll class `name`.
pub fn class_uses(est: &Estimate, name: &str) -> usize {
    est.items
        .iter()
        .filter_map(|i| i.labor.as_ref())
        .flat_map(|l| &l.crew)
        .filter(|m| m.class == name)
        .count()
}

/// Deletes payroll class `idx`. Refused while an item crew uses it, since that item
/// could no longer be priced (UnknownPayrollClass); the message names the count.
pub fn delete_class(est: &mut Estimate, idx: usize) -> Result<(), String> {
    let name = &est.payroll.get(idx).ok_or("no such payroll class")?.name;
    let n = class_uses(est, name);
    if n > 0 {
        return Err(format!("{name} is used by {n} crew row(s)"));
    }
    est.payroll.remove(idx);
    Ok(())
}

/// Renames payroll class `idx`, carrying crews along. Refuses empty or duplicate names.
pub fn rename_class(est: &mut Estimate, idx: usize, new: &str) -> Result<(), String> {
    let new = new.trim();
    if new.is_empty() {
        return Err("class name cannot be empty".into());
    }
    let old = est
        .payroll
        .get(idx)
        .ok_or("no such payroll class")?
        .name
        .clone();
    if old == new {
        return Ok(());
    }
    if est.payroll.iter().any(|p| p.name == new) {
        return Err(format!("payroll class {new} already exists"));
    }
    est.payroll[idx].name = new.into();
    for l in est.items.iter_mut().filter_map(|i| i.labor.as_mut()) {
        for m in &mut l.crew {
            if m.class == old {
                m.class = new.into();
            }
        }
    }
    Ok(())
}

/// What `merge_library` did: names added, and names already present that were left as
/// they were.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MergeReport {
    pub items_added: Vec<String>,
    /// Item codes already in the target; the target's item is kept unchanged.
    pub items_kept: Vec<String>,
    pub assemblies_added: Vec<String>,
    /// Assembly names already in the target; the target's assembly is kept unchanged.
    pub assemblies_kept: Vec<String>,
    pub payroll_added: Vec<String>,
}

impl MergeReport {
    /// One status-bar line.
    pub fn text(&self) -> String {
        format!(
            "Merged {} item(s), {} assembly(ies), {} payroll class(es); kept {} duplicate item(s) and {} duplicate assembly(ies) unchanged",
            self.items_added.len(),
            self.assemblies_added.len(),
            self.payroll_added.len(),
            self.items_kept.len(),
            self.assemblies_kept.len()
        )
    }
}

/// Copies the library of `source` (items, assemblies, payroll classes) into `target`,
/// the way QuickBid's Synchronize Databases copies master tables from one database to
/// another (QB-01-044). Items match by code, assemblies and payroll classes by name; a
/// match is never overwritten, so the open bid's prices stay as they are. Conditions,
/// markups and charges of `source` are not touched: they belong to its own job.
// shortcut: duplicates are reported, never compared field by field or offered for update
// (QB-02-050 "may prompt to update master" is not modelled).
pub fn merge_library(target: &mut Estimate, source: &Estimate) -> MergeReport {
    let mut r = MergeReport::default();
    for i in &source.items {
        if target.item(&i.code).is_some() {
            r.items_kept.push(i.code.clone());
        } else {
            target.items.push(i.clone());
            r.items_added.push(i.code.clone());
        }
    }
    for a in &source.assemblies {
        if target.assemblies.iter().any(|t| t.name == a.name) {
            r.assemblies_kept.push(a.name.clone());
        } else {
            target.assemblies.push(a.clone());
            r.assemblies_added.push(a.name.clone());
        }
    }
    for p in &source.payroll {
        if !target.payroll.iter().any(|t| t.name == p.name) {
            target.payroll.push(p.clone());
            r.payroll_added.push(p.name.clone());
        }
    }
    r
}

// Alternates, change orders and proposal exclusions (QB-06-040 to QB-06-043, QB-13-010).

/// Adds an Add alternate named `Alternate n` with the first free n. Returns its index.
pub fn add_alternate(est: &mut Estimate) -> usize {
    let mut n = est.alternates.len() + 1;
    while est
        .alternates
        .iter()
        .any(|a| a.name == format!("Alternate {n}"))
    {
        n += 1;
    }
    est.alternates.push(Alternate {
        name: format!("Alternate {n}"),
        ..Default::default()
    });
    est.alternates.len() - 1
}

/// Deletes an alternate; its Conditions go back to the base bid.
pub fn delete_alternate(est: &mut Estimate, idx: usize) -> Result<String, String> {
    if idx >= est.alternates.len() {
        return Err("No such alternate".into());
    }
    Ok(est.alternates.remove(idx).name)
}

/// Puts Condition `number` in alternate `alt` (taking it out of any other alternate, since
/// a Condition sits in one alternate at most, QB-06-040) or takes it out.
pub fn set_alternate_condition(est: &mut Estimate, alt: usize, number: i64, on: bool) {
    if alt >= est.alternates.len() {
        return;
    }
    for (i, a) in est.alternates.iter_mut().enumerate() {
        if i != alt || !on {
            a.conditions.retain(|&n| n != number);
        }
    }
    let a = &mut est.alternates[alt];
    if on && !a.conditions.contains(&number) {
        a.conditions.push(number);
        a.conditions.sort_unstable();
    }
}

/// Next change order number: one past the highest, or 1 (QB-06-040).
pub fn next_co_number(est: &Estimate) -> u32 {
    est.change_orders
        .iter()
        .map(|c| c.number)
        .max()
        .map_or(1, |n| n + 1)
}

/// Adds a pending change order with the next number. Returns its index.
pub fn add_change_order(est: &mut Estimate) -> usize {
    let number = next_co_number(est);
    est.change_orders.push(ChangeOrder {
        number,
        description: format!("Change order {number}"),
        ..Default::default()
    });
    est.change_orders.len() - 1
}

pub fn delete_change_order(est: &mut Estimate, idx: usize) -> Result<u32, String> {
    if idx >= est.change_orders.len() {
        return Err("No such change order".into());
    }
    Ok(est.change_orders.remove(idx).number)
}

/// The three quantity changes a change order makes on Condition `number` (zeros if none).
pub fn co_delta(co: &ChangeOrder, number: i64) -> [f64; 3] {
    co.deltas
        .iter()
        .find(|d| d.condition == number)
        .map_or([0.0; 3], |d| d.delta)
}

/// Sets a change order's quantity changes on one Condition; all zeros drops the row.
pub fn set_co_delta(co: &mut ChangeOrder, number: i64, delta: [f64; 3]) {
    co.deltas.retain(|d| d.condition != number);
    if delta.iter().any(|v| *v != 0.0) {
        co.deltas.push(QtyDelta {
            condition: number,
            delta,
        });
        co.deltas.sort_by_key(|d| d.condition);
    }
}

/// Exclusions from a text area: one per line, trimmed, blank lines dropped.
pub fn parse_exclusions(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect()
}

pub fn exclusions_text(ex: &[String]) -> String {
    ex.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bid_ui::tests::tiny;
    use rea_bid::{Assembly, Category};

    fn close(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-6, "{a} != {b}");
    }

    /// A source library: TRK (duplicate of tiny's), STUD (new), two assemblies, two classes.
    fn library() -> Estimate {
        let mut src = tiny();
        src.name = "Other job".into();
        src.items[0].description = "Track from other job".into();
        let mut stud = src.items[0].clone();
        stud.code = "STUD".into();
        stud.description = "Stud".into();
        stud.labor.as_mut().unwrap().crew[0].class = "Taper".into();
        src.items.push(stud);
        src.assemblies = vec![
            Assembly {
                name: "Wall A".into(),
                lines: vec![Line::new("TRK"), Line::new("STUD")],
            },
            Assembly {
                name: "Wall B".into(),
                lines: vec![Line::new("STUD")],
            },
        ];
        src.payroll.push(PayrollClass {
            name: "Taper".into(),
            base_wage: 28.0,
            burdens: vec![],
        });
        src
    }

    /// QB-01-044: new item codes are copied in and the merged bid still prices.
    #[test]
    fn merge_adds_new_items() {
        let mut e = tiny();
        let r = merge_library(&mut e, &library());
        assert_eq!(r.items_added, vec!["STUD".to_string()]);
        assert!(e.item("STUD").is_some());
        assert_eq!(e.items.len(), 2);
        assert!(e.price().is_ok());
    }

    /// A code already in the bid keeps the bid's own item, unchanged, and is reported.
    #[test]
    fn merge_keeps_duplicate_codes() {
        let mut e = tiny();
        let before = e.item("TRK").cloned();
        let r = merge_library(&mut e, &library());
        assert_eq!(r.items_kept, vec!["TRK".to_string()]);
        assert_eq!(e.item("TRK").cloned(), before);
        assert_eq!(e.item("TRK").unwrap().description, "Track");
        assert!(r.text().contains("kept 1 duplicate item"));
    }

    /// Assemblies with new names are added; a name already present is kept as it was.
    #[test]
    fn merge_assemblies_by_name() {
        let mut e = tiny();
        e.assemblies.push(Assembly {
            name: "Wall B".into(),
            lines: vec![Line::new("TRK")],
        });
        let r = merge_library(&mut e, &library());
        assert_eq!(r.assemblies_added, vec!["Wall A".to_string()]);
        assert_eq!(r.assemblies_kept, vec!["Wall B".to_string()]);
        assert_eq!(e.assemblies.len(), 2);
        let b = e.assemblies.iter().find(|a| a.name == "Wall B").unwrap();
        assert_eq!(b.lines[0].item, "TRK");
    }

    /// Payroll classes are added only when their name is missing; Framer keeps its wage.
    #[test]
    fn merge_adds_missing_payroll_only() {
        let mut e = tiny();
        let mut src = library();
        src.payroll[0].base_wage = 99.0;
        let r = merge_library(&mut e, &src);
        assert_eq!(r.payroll_added, vec!["Taper".to_string()]);
        assert_eq!(e.payroll.len(), 2);
        close(e.payroll[0].base_wage, 30.0);
        let again = merge_library(&mut e, &src);
        assert!(again.payroll_added.is_empty());
        assert!(again.items_added.is_empty());
        assert_eq!(again.items_kept.len(), 2);
    }

    /// QB-05-001: new items get unique codes and price with no lines.
    #[test]
    fn add_item_makes_unique_codes() {
        let mut e = tiny();
        let a = add_item(&mut e);
        let b = add_item(&mut e);
        assert_eq!(e.items[a].code, "ITEM-1");
        assert_eq!(e.items[b].code, "ITEM-2");
        assert_eq!(e.items[b].section, "09 22 16");
        assert!(e.price().is_ok());
    }

    /// Deleting an item used by lines removes those lines, so the bid still prices.
    #[test]
    fn delete_item_removes_its_lines() {
        let mut e = tiny();
        e.assemblies.push(Assembly {
            name: "Wall".into(),
            lines: vec![Line::new("TRK")],
        });
        assert_eq!(item_uses(&e, "TRK"), 2);
        assert_eq!(delete_item(&mut e, 0), Ok(2));
        assert!(e.items.is_empty());
        assert!(e.conditions[0].lines.is_empty());
        assert!(e.assemblies[0].lines.is_empty());
        assert!(e.price().is_ok());
        assert!(delete_item(&mut e, 0).is_err());
    }

    /// QB-05-016: a code change carries lines along; duplicates and blanks are refused.
    #[test]
    fn rename_item_carries_lines() {
        let mut e = tiny();
        let i = add_item(&mut e);
        assert!(rename_item(&mut e, 0, "  ").is_err());
        let dup = e.items[i].code.clone();
        assert!(rename_item(&mut e, 0, &dup).is_err());
        rename_item(&mut e, 0, "TRACK").unwrap();
        assert_eq!(e.conditions[0].lines[0].item, "TRACK");
        assert!(e.price().is_ok());
    }

    /// QB-07-051, QB-05-043: a line from a same-unit item takes the Condition quantity;
    /// another unit gets a continuous line that needs no spacing.
    #[test]
    fn add_line_from_item_prices() {
        let mut e = tiny();
        e.conditions[0].quantities = [50.0, 400.0, 0.0];
        e.conditions[0].uoms = [Some(Uom::LF), Some(Uom::SF), None];
        e.conditions[0].height = 8.0;
        e.conditions[0].lines.clear();
        let l = add_line(&mut e, 0, "TRK").unwrap();
        assert_eq!(e.conditions[0].lines[l].method, QtyMethod::ConditionQty);
        close(e.price().unwrap().direct.get(Category::Material), 50.0);
        e.items[0].uom = Uom::SF;
        let l = add_line(&mut e, 0, "TRK").unwrap();
        assert!(matches!(
            e.conditions[0].lines[l].method,
            QtyMethod::Standard {
                continuous: true,
                ..
            }
        ));
        assert!(e.price().is_ok());
        assert!(add_line(&mut e, 0, "NOPE").is_err());
        assert!(add_line(&mut e, 9, "TRK").is_err());
        delete_line(&mut e, 0, 0).unwrap();
        assert_eq!(e.conditions[0].lines.len(), 1);
        assert!(delete_line(&mut e, 0, 5).is_err());
    }

    /// QB-07-066 to QB-07-073: append keeps lines, replace drops them.
    #[test]
    fn assembly_append_and_replace() {
        let mut e = tiny();
        e.assemblies.push(Assembly {
            name: "Two".into(),
            lines: vec![Line::new("TRK"), Line::new("TRK")],
        });
        assert_eq!(insert_assembly(&mut e, 0, 0, InsertMode::Append), Ok(3));
        assert_eq!(insert_assembly(&mut e, 0, 0, InsertMode::Replace), Ok(2));
        assert!(insert_assembly(&mut e, 0, 1, InsertMode::Append).is_err());
    }

    /// QB-11-005 to QB-11-009: Solve hits the target; bad text leaves the bid alone.
    #[test]
    fn solve_target_hits_price() {
        let mut e = tiny();
        e.conditions[0].quantities = [100.0, 0.0, 0.0];
        assert_eq!(e.price().unwrap().selling_subtotal, 130.0);
        let before = e.clone();
        assert!(solve_target(&mut e, "abc").is_err());
        assert!(solve_target(&mut e, "0").is_err());
        assert_eq!(e, before);
        let pct = solve_target(&mut e, "$1,300").unwrap();
        close(pct, 900.0);
        close(e.price().unwrap().selling_subtotal, 1300.0);
        assert!(solve_target(&mut e, "10").is_err());
    }

    /// QB-08-066: deleting a row retargets rows that pointed at or below it.
    #[test]
    fn delete_additional_retargets_rows() {
        let mut e = tiny();
        for _ in 0..4 {
            add_additional(&mut e);
        }
        e.additional[2].apply_to = ApplyTo::Row(1);
        e.additional[3].apply_to = ApplyTo::Row(2);
        delete_additional(&mut e, 1).unwrap();
        assert_eq!(e.additional.len(), 3);
        assert_eq!(e.additional[1].apply_to, ApplyTo::RunningTotal);
        assert_eq!(e.additional[2].apply_to, ApplyTo::Row(1));
        assert!(delete_additional(&mut e, 3).is_err());
    }

    /// QB-03-013: a class used by a crew cannot be deleted; renaming carries crews.
    #[test]
    fn payroll_class_guards() {
        let mut e = tiny();
        assert!(delete_class(&mut e, 0).is_err());
        let n = add_class(&mut e);
        assert_eq!(e.payroll[n].name, "Class 1");
        assert!(rename_class(&mut e, 0, "Class 1").is_err());
        rename_class(&mut e, 0, "Carpenter").unwrap();
        assert_eq!(
            e.items[0].labor.as_ref().unwrap().crew[0].class,
            "Carpenter"
        );
        delete_class(&mut e, n).unwrap();
        assert_eq!(e.payroll.len(), 1);
    }

    /// QB-08-055: sections come from items and markups, sorted, once each.
    #[test]
    fn sections_are_listed_once() {
        let mut e = tiny();
        section_markup(&mut e, "09 29 00").overhead_pct.0[0] = 5.0;
        section_markup(&mut e, "09 29 00").profit_pct.0[0] = 3.0;
        assert_eq!(e.sections.len(), 1);
        assert_eq!(sections(&e), vec!["09 22 16", "09 29 00"]);
    }

    /// QB-05-098: turning labor on uses the first payroll class so the item prices.
    #[test]
    fn labor_toggle_prices() {
        let mut e = tiny();
        set_labor(&mut e, 0, false);
        assert!(e.items[0].labor.is_none());
        set_labor(&mut e, 0, true);
        assert_eq!(e.items[0].labor.as_ref().unwrap().crew[0].class, "Framer");
        assert!(e.price().is_ok());
    }
    /// QB-06-040: a Condition sits in one alternate; assigning it moves it.
    #[test]
    fn assigning_condition_moves_it_between_alternates() {
        let mut e = tiny();
        let a = add_alternate(&mut e);
        let b = add_alternate(&mut e);
        assert_eq!(e.alternates[b].name, "Alternate 2");
        set_alternate_condition(&mut e, a, 1, true);
        assert_eq!(e.alternates[a].conditions, vec![1]);
        set_alternate_condition(&mut e, b, 1, true);
        assert!(e.alternates[a].conditions.is_empty());
        assert_eq!(e.alternates[b].conditions, vec![1]);
        set_alternate_condition(&mut e, b, 1, false);
        assert!(e.alternates.iter().all(|x| x.conditions.is_empty()));
        assert!(rea_bid::price_with_alternates(&e).is_ok());
    }

    #[test]
    fn deleting_alternate_returns_scope_to_base() {
        let mut e = tiny();
        e.conditions[0].quantities = [100.0, 0.0, 0.0];
        let base_all = e.price().unwrap().bid_total;
        let a = add_alternate(&mut e);
        set_alternate_condition(&mut e, a, 1, true);
        let r = rea_bid::price_with_alternates(&e).unwrap();
        close(r.base.bid_total, 0.0);
        close(r.alternates[0].amount, base_all);
        assert_eq!(delete_alternate(&mut e, a).unwrap(), "Alternate 1");
        assert!(delete_alternate(&mut e, 0).is_err());
        close(
            rea_bid::price_with_alternates(&e).unwrap().project_total,
            base_all,
        );
        // A deleted name is reused by the next add.
        add_alternate(&mut e);
        assert_eq!(e.alternates[0].name, "Alternate 1");
    }

    #[test]
    fn next_co_number_follows_highest() {
        let mut e = tiny();
        assert_eq!(next_co_number(&e), 1);
        add_change_order(&mut e);
        add_change_order(&mut e);
        e.change_orders[0].number = 7;
        assert_eq!(next_co_number(&e), 8);
        assert_eq!(delete_change_order(&mut e, 0).unwrap(), 7);
        assert_eq!(next_co_number(&e), 3);
        assert!(delete_change_order(&mut e, 5).is_err());
    }

    #[test]
    fn co_deltas_set_and_clear() {
        let mut e = tiny();
        let i = add_change_order(&mut e);
        set_co_delta(&mut e.change_orders[i], 1, [10.0, 0.0, 0.0]);
        assert_eq!(co_delta(&e.change_orders[i], 1), [10.0, 0.0, 0.0]);
        e.change_orders[i].status = rea_bid::CoStatus::Approved;
        let log = rea_bid::price_change_orders(&e).unwrap();
        assert!(log.orders[0].amount > 0.0);
        close(
            log.revised_contract,
            log.original_contract + log.orders[0].amount,
        );
        set_co_delta(&mut e.change_orders[i], 1, [0.0; 3]);
        assert!(e.change_orders[i].deltas.is_empty());
    }

    #[test]
    fn exclusions_parse_one_per_line() {
        let ex = parse_exclusions("  Fire caulking \n\n\tPermits\r\n");
        assert_eq!(ex, vec!["Fire caulking".to_string(), "Permits".to_string()]);
        assert_eq!(parse_exclusions(&exclusions_text(&ex)), ex);
        assert!(parse_exclusions(" \n ").is_empty());
    }
}
