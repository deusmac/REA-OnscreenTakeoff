//! Bid reports as an Excel workbook (spec section 14, QB-12-001 to QB-12-029): bid
//! summary with unit selling prices, line detail, section markups, and bid totals with
//! cost percentages and labor risk.

use std::path::Path;

use rea_export::{write_book, Book, Cell, Sheet};

use crate::alternates::{
    contract_estimate, price_with_alternates, AlternateKind, AlternatesResult,
};
use crate::estimate::{Estimate, Priced};
use crate::markup::Category;
use crate::sov::{schedule_of_values, SovGroup, SovLine};
use crate::BidError;

fn uom_label(u: Option<crate::Uom>) -> String {
    u.map(|u| u.label().to_string()).unwrap_or_default()
}

/// Builds the report workbook.
pub fn book(p: &Priced) -> Book {
    let title = vec![format!("Bid: {}", p.name)];

    let mut summary = Sheet {
        name: "Bid Summary".into(),
        title: title.clone(),
        headers: [
            "No.",
            "Condition",
            "Qty 1",
            "UOM",
            "Material",
            "Labor",
            "Man-hours",
            "Cost",
            "Selling",
            "Unit price",
        ]
        .map(String::from)
        .to_vec(),
        rows: vec![],
    };
    for c in &p.conditions {
        summary.rows.push(vec![
            Cell::num(c.number as f64, 0),
            Cell::text(&c.name),
            Cell::num(c.quantities[0], 2),
            Cell::text(uom_label(c.uoms[0])),
            Cell::Money(c.material),
            Cell::Money(c.labor),
            Cell::num(c.man_hours, 2),
            Cell::Money(c.cost),
            Cell::Money(c.selling),
            c.unit_price.map(Cell::Money).unwrap_or(Cell::Empty),
        ]);
    }

    let mut detail = Sheet {
        name: "Detail".into(),
        title: title.clone(),
        headers: [
            "Condition",
            "Section",
            "Item",
            "Description",
            "Qty",
            "UOM",
            "Labor qty",
            "Material",
            "Labor",
            "Crew hours",
            "Man-hours",
            "Total cost",
        ]
        .map(String::from)
        .to_vec(),
        rows: vec![],
    };
    for c in &p.conditions {
        for l in &c.lines {
            detail.rows.push(vec![
                Cell::text(&c.name),
                Cell::text(&l.section),
                Cell::text(&l.item),
                Cell::text(&l.description),
                Cell::num(l.qty, 2),
                Cell::text(l.uom.label()),
                Cell::num(l.labor_qty, 2),
                Cell::Money(l.material),
                Cell::Money(l.labor),
                Cell::num(l.crew_hours, 2),
                Cell::num(l.man_hours, 2),
                Cell::Money(l.total),
            ]);
        }
    }

    let mut sections = Sheet {
        name: "Section Markup".into(),
        title: title.clone(),
        headers: [
            "Section",
            "Category",
            "Direct",
            "Indirect",
            "Escalation",
            "Tax/Burden",
            "Overhead",
            "Profit",
            "Selling",
        ]
        .map(String::from)
        .to_vec(),
        rows: vec![],
    };
    for s in &p.sections {
        for c in Category::ALL {
            if s.direct.get(c) == 0.0 && s.indirect.get(c) == 0.0 {
                continue;
            }
            sections.rows.push(vec![
                Cell::text(&s.section),
                Cell::text(c.label()),
                Cell::Money(s.direct.get(c)),
                Cell::Money(s.indirect.get(c)),
                Cell::Money(s.escalation.get(c)),
                Cell::Money(s.tax.get(c)),
                Cell::Money(s.overhead.get(c)),
                Cell::Money(s.profit.get(c)),
                Cell::Money(s.selling.get(c)),
            ]);
        }
        if s.per_diem != 0.0 {
            sections.rows.push(vec![
                Cell::text(&s.section),
                Cell::text("Per diem"),
                Cell::Empty,
                Cell::Empty,
                Cell::Empty,
                Cell::Empty,
                Cell::Empty,
                Cell::Empty,
                Cell::Money(s.per_diem),
            ]);
        }
        sections.rows.push(vec![
            Cell::Bold(format!("{} total", s.section)),
            Cell::Empty,
            Cell::Empty,
            Cell::Empty,
            Cell::Empty,
            Cell::Empty,
            Cell::Empty,
            Cell::Empty,
            Cell::Money(s.total),
        ]);
    }

    let direct_total = p.direct.total();
    let mut totals = Sheet {
        name: "Totals".into(),
        title,
        headers: ["Line", "Amount", "Percent of cost"]
            .map(String::from)
            .to_vec(),
        rows: vec![],
    };
    for c in Category::ALL {
        let v = p.direct.get(c);
        totals.rows.push(vec![
            Cell::text(c.label()),
            Cell::Money(v),
            if direct_total == 0.0 {
                Cell::Empty
            } else {
                Cell::Percent(v / direct_total)
            },
        ]);
    }
    totals.rows.push(vec![
        Cell::Bold("Direct cost".into()),
        Cell::Money(direct_total),
        Cell::Empty,
    ]);
    totals.rows.push(vec![
        Cell::text("Labor burden"),
        Cell::Money(p.labor_burden),
        Cell::Empty,
    ]);
    totals.rows.push(vec![
        Cell::text("Man-hours"),
        Cell::num(p.man_hours, 2),
        Cell::Empty,
    ]);
    totals.rows.push(vec![
        Cell::Bold("Selling subtotal".into()),
        Cell::Money(p.selling_subtotal),
        Cell::Empty,
    ]);
    for a in &p.additional {
        totals.rows.push(vec![
            Cell::text(&a.description),
            Cell::Money(a.shown),
            Cell::Empty,
        ]);
    }
    totals.rows.push(vec![
        Cell::Bold("Bid total".into()),
        Cell::Money(p.bid_total),
        Cell::Empty,
    ]);
    if let Some(r) = p.labor_risk() {
        totals.rows.push(vec![
            Cell::text("Labor risk (OH + profit / burdened labor)"),
            Cell::Empty,
            Cell::Percent(r),
        ]);
    }

    Book {
        sheets: vec![summary, detail, sections, totals],
    }
}

/// Writes the report workbook.
pub fn write(path: &Path, p: &Priced) -> Result<(), BidError> {
    write_book(path, &book(p)).map_err(|e| BidError::Export(e.to_string()))
}

/// The "Proposal" sheet: base bid, alternates, inclusions and exclusions in plain words
/// (QB-13-001 to QB-13-009).
pub fn proposal_sheet(est: &Estimate, r: &AlternatesResult) -> Sheet {
    // shortcut: one fixed layout; merge-field templates and one document per recipient
    // (QB-13-001 to QB-13-009) come later.
    let mut s = Sheet {
        name: "Proposal".into(),
        title: vec![format!("Proposal: {}", est.name)],
        headers: ["Item", "Amount"].map(String::from).to_vec(),
        rows: vec![],
    };
    s.rows
        .push(vec![Cell::text("Project"), Cell::text(&est.name)]);
    s.rows.push(vec![
        Cell::Bold("Base bid".into()),
        Cell::Money(r.base.bid_total),
    ]);
    if !r.alternates.is_empty() {
        s.rows
            .push(vec![Cell::Bold("Alternates".into()), Cell::Empty]);
        for a in &r.alternates {
            let verb = match a.kind {
                AlternateKind::Add => "add",
                AlternateKind::Deduct => "deduct",
            };
            s.rows.push(vec![
                Cell::text(format!("{} ({verb})", a.name)),
                Cell::Money(a.amount),
            ]);
        }
    }
    s.rows
        .push(vec![Cell::Bold("Included".into()), Cell::Empty]);
    for c in &r.base.conditions {
        s.rows.push(vec![Cell::text(&c.name), Cell::Empty]);
    }
    if !est.exclusions.is_empty() {
        s.rows
            .push(vec![Cell::Bold("Not included".into()), Cell::Empty]);
        for x in &est.exclusions {
            s.rows.push(vec![Cell::text(x), Cell::Empty]);
        }
    }
    s
}

/// The "Schedule of Values" sheet in whole dollars (QB-13-010 to QB-13-016).
pub fn sov_sheet(name: &str, lines: &[SovLine]) -> Sheet {
    let mut s = Sheet {
        name: "Schedule of Values".into(),
        title: vec![format!("Schedule of values: {name}")],
        headers: ["Line", "Description", "Scheduled value", "% of contract"]
            .map(String::from)
            .to_vec(),
        rows: vec![],
    };
    for (i, l) in lines.iter().enumerate() {
        s.rows.push(vec![
            Cell::num((i + 1) as f64, 0),
            Cell::text(&l.label),
            Cell::Money(l.amount as f64),
            Cell::Percent(l.pct),
        ]);
    }
    s.rows.push(vec![
        Cell::Empty,
        Cell::Bold("Total".into()),
        Cell::Money(lines.iter().map(|l| l.amount).sum::<i64>() as f64),
        Cell::Empty,
    ]);
    s
}

/// The base bid report plus the Proposal and Schedule of Values sheets. The schedule is
/// built from the contract estimate (base bid with accepted alternates), by Condition.
pub fn proposal_book(est: &Estimate) -> Result<Book, BidError> {
    let r = price_with_alternates(est)?;
    let mut b = book(&r.base);
    b.sheets.push(proposal_sheet(est, &r));
    let contract = contract_estimate(est)?.price()?;
    let lines = schedule_of_values(&contract, SovGroup::Condition)?;
    b.sheets.push(sov_sheet(&est.name, &lines));
    Ok(b)
}

/// Writes the proposal workbook.
pub fn write_proposal(path: &Path, est: &Estimate) -> Result<(), BidError> {
    write_book(path, &proposal_book(est)?).map_err(|e| BidError::Export(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use calamine::{open_workbook, Data, Reader, Xlsx};

    #[test]
    fn writes_four_sheets_with_bid_total() {
        let p = crate::estimate::tests::sample().price().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bid.xlsx");
        write(&path, &p).unwrap();
        let mut wb: Xlsx<_> = open_workbook(&path).unwrap();
        assert_eq!(
            wb.sheet_names(),
            vec!["Bid Summary", "Detail", "Section Markup", "Totals"]
        );
        let rows: Vec<Vec<Data>> = wb
            .worksheet_range("Totals")
            .unwrap()
            .rows()
            .map(|r| r.to_vec())
            .collect();
        let bid = rows
            .iter()
            .find(|r| r[0] == Data::String("Bid total".into()))
            .unwrap();
        assert_eq!(bid[1], Data::Float(p.bid_total));
        let summary: Vec<Vec<Data>> = wb
            .worksheet_range("Bid Summary")
            .unwrap()
            .rows()
            .map(|r| r.to_vec())
            .collect();
        assert_eq!(summary[3][1], Data::String("Wall type A 10 ft".into()));
    }

    fn rows(wb: &mut Xlsx<std::io::BufReader<std::fs::File>>, name: &str) -> Vec<Vec<Data>> {
        wb.worksheet_range(name)
            .unwrap()
            .rows()
            .map(|r| r.to_vec())
            .collect()
    }

    /// QB-13-001 to QB-13-016: proposal and schedule of values sheets.
    #[test]
    fn writes_proposal_and_schedule() {
        let mut e = crate::alternates::tests::two_walls();
        e.alternates = vec![crate::alternates::Alternate {
            name: "Corridor walls".into(),
            conditions: vec![2],
            accepted: true,
            ..Default::default()
        }];
        e.exclusions = vec!["Fire caulking".into()];
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("proposal.xlsx");
        write_proposal(&path, &e).unwrap();
        let mut wb: Xlsx<_> = open_workbook(&path).unwrap();
        assert_eq!(
            wb.sheet_names(),
            vec![
                "Bid Summary",
                "Detail",
                "Section Markup",
                "Totals",
                "Proposal",
                "Schedule of Values"
            ]
        );
        let prop = rows(&mut wb, "Proposal");
        let text: Vec<String> = prop.iter().map(|r| r[0].to_string()).collect();
        assert!(text.contains(&"Corridor walls (add)".to_string()));
        assert!(text.contains(&"Wall type A 10 ft".to_string()));
        assert!(text.contains(&"Fire caulking".to_string()));
        let r = price_with_alternates(&e).unwrap();
        let base = prop
            .iter()
            .find(|r| r[0] == Data::String("Base bid".into()))
            .unwrap();
        assert_eq!(base[1], Data::Float(r.base.bid_total));
        let sov = rows(&mut wb, "Schedule of Values");
        let total = sov
            .iter()
            .find(|r| r[1] == Data::String("Total".into()))
            .unwrap();
        assert_eq!(total[2], Data::Float(r.project_total.round()));
    }
}
