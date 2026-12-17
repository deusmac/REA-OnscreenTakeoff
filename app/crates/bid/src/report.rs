//! Bid reports as an Excel workbook (spec section 14, QB-12-001 to QB-12-029): bid
//! summary with unit selling prices, line detail, section markups, and bid totals with
//! cost percentages and labor risk.

use std::path::Path;

use rea_export::{write_book, Book, Cell, Sheet};

use crate::estimate::Priced;
use crate::markup::Category;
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
}
