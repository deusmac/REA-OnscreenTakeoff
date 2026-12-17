//! Bid reports as an Excel workbook (spec section 14, QB-12-001 to QB-12-029): bid
//! summary with unit selling prices, line detail with mixture and chain parts, section
//! markups, bid totals with cost percentages and labor risk, and the material bill with
//! whole containers and extra quantity.

use std::path::Path;

use rea_export::{write_book, Book, Cell, Sheet};

use crate::alternates::{
    contract_estimate, price_with_alternates, AlternateKind, AlternatesResult,
};
use crate::estimate::{Estimate, Priced};
use crate::markup::Category;
use crate::materials::{MaterialTotal, UseKind};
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
            // Mixture components and chained items show under their line (QB-05-075).
            for u in l.materials.iter().filter(|u| u.kind != UseKind::Own) {
                let tag = if u.kind == UseKind::Part {
                    "part"
                } else {
                    "adds"
                };
                detail.rows.push(vec![
                    Cell::Empty,
                    Cell::Empty,
                    Cell::text(&u.item),
                    Cell::text(format!("  {tag}: {}", u.description)),
                    Cell::num(u.qty, 2),
                    Cell::text(u.uom.label()),
                    Cell::Empty,
                    Cell::Money(u.cost),
                    Cell::Empty,
                    Cell::Empty,
                    Cell::Empty,
                    Cell::Empty,
                ]);
            }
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
        sheets: vec![
            summary,
            detail,
            sections,
            totals,
            materials_sheet(&p.name, &p.bill),
        ],
    }
}

/// The "Materials" sheet: one row per item and size or style, mixtures exploded, with
/// containers bought and the extra quantity whole containers add (QB-09-011, QB-14-232).
pub fn materials_sheet(name: &str, bill: &[MaterialTotal]) -> Sheet {
    let mut s = Sheet {
        name: "Materials".into(),
        title: vec![format!("Materials: {name}")],
        headers: [
            "Item",
            "Description",
            "Qty needed",
            "UOM",
            "Containers",
            "Qty bought",
            "Extra",
            "Material",
        ]
        .map(String::from)
        .to_vec(),
        rows: vec![],
    };
    for t in bill {
        s.rows.push(vec![
            Cell::text(&t.item),
            Cell::text(&t.description),
            Cell::num(t.qty, 2),
            Cell::text(t.uom.label()),
            t.containers.map_or(Cell::Empty, |c| Cell::num(c, 2)),
            Cell::num(t.bought_qty, 2),
            Cell::num(t.extra_qty, 2),
            Cell::Money(t.cost),
        ]);
    }
    s.rows.push(vec![
        Cell::Bold("Total".into()),
        Cell::Empty,
        Cell::Empty,
        Cell::Empty,
        Cell::Empty,
        Cell::Empty,
        Cell::Empty,
        Cell::Money(bill.iter().map(|t| t.cost).sum()),
    ]);
    s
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

/// An optional cover letter ahead of the proposal. Every field is the user's own text and
/// starts blank; a blank project line falls back to the estimate name.
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct CoverLetter {
    /// Name, company and address, one per line.
    #[serde(default)]
    pub addressee: String,
    #[serde(default)]
    pub project: String,
    /// Opening paragraph(s); blank lines separate paragraphs.
    #[serde(default)]
    pub intro: String,
    #[serde(default)]
    pub signature_name: String,
    #[serde(default)]
    pub signature_title: String,
}

/// The "Cover Letter" sheet: addressee, project line, intro, closing and signature, one
/// line per row in the first column.
pub fn cover_letter_sheet(est: &Estimate, c: &CoverLetter) -> Sheet {
    let mut s = Sheet {
        name: "Cover Letter".into(),
        title: vec![],
        headers: vec![],
        rows: vec![],
    };
    let mut put = |t: &str| s.rows.push(vec![Cell::text(t)]);
    for l in c.addressee.lines().map(str::trim).filter(|l| !l.is_empty()) {
        put(l);
    }
    put("");
    let project = if c.project.trim().is_empty() {
        est.name.as_str()
    } else {
        c.project.trim()
    };
    s.rows.push(vec![Cell::Bold(format!("Re: {project}"))]);
    let mut put = |t: &str| s.rows.push(vec![Cell::text(t)]);
    put("");
    for l in c.intro.lines() {
        put(l.trim_end());
    }
    if !c.intro.trim().is_empty() {
        put("");
    }
    put("Sincerely,");
    put("");
    for l in [&c.signature_name, &c.signature_title] {
        if !l.trim().is_empty() {
            put(l.trim());
        }
    }
    s
}

/// The base bid report plus the Proposal and Schedule of Values sheets. The schedule is
/// built from the contract estimate (base bid with accepted alternates), by Condition.
pub fn proposal_book(est: &Estimate) -> Result<Book, BidError> {
    let r = price_with_alternates(est)?;
    let mut b = book(&r.base);
    if let Some(c) = &est.cover_letter {
        b.sheets.push(cover_letter_sheet(est, c));
    }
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
            vec![
                "Bid Summary",
                "Detail",
                "Section Markup",
                "Totals",
                "Materials"
            ]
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

    /// QB-09-011: the Materials sheet shows whole containers and the extra quantity.
    #[test]
    fn materials_sheet_shows_containers() {
        let mut e = crate::estimate::tests::sample();
        e.items[1].material = Some(crate::MaterialPrice::PerContainer {
            price: 19.2,
            units: 32.0,
        });
        e.options.container_round = crate::ContainerRound::PerItem;
        let p = e.price().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bid.xlsx");
        write(&path, &p).unwrap();
        let mut wb: Xlsx<_> = open_workbook(&path).unwrap();
        let m = rows(&mut wb, "Materials");
        let board = m
            .iter()
            .find(|r| r[0] == Data::String("GWB-58X".into()))
            .unwrap();
        // 2,100 SF in 32 SF sheets = 65.625, so 66 sheets and 12 SF extra.
        assert_eq!(board[4], Data::Float(66.0));
        assert_eq!(board[6], Data::Float(12.0));
        assert_eq!(board[7], Data::Float(66.0 * 19.2));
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
                "Materials",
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

    #[test]
    fn cover_letter_sheet_comes_before_proposal() {
        let mut e = crate::alternates::tests::two_walls();
        e.cover_letter = Some(CoverLetter {
            addressee: "Pat Lee\nAcme Builders\n\n12 Main St".into(),
            intro: "Thank you for the chance to bid.\nPricing holds 30 days.".into(),
            signature_name: "Sam Ray".into(),
            signature_title: "Estimator".into(),
            ..Default::default()
        });
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("proposal.xlsx");
        write_proposal(&path, &e).unwrap();
        let mut wb: Xlsx<_> = open_workbook(&path).unwrap();
        let names = wb.sheet_names();
        let at = names.iter().position(|n| n == "Cover Letter").unwrap();
        assert_eq!(names[at + 1], "Proposal");
        let text: Vec<String> = rows(&mut wb, "Cover Letter")
            .iter()
            .map(|r| r[0].to_string())
            .collect();
        assert_eq!(&text[..3], ["Pat Lee", "Acme Builders", "12 Main St"]);
        assert!(text.contains(&format!("Re: {}", e.name)));
        assert!(text.contains(&"Pricing holds 30 days.".to_string()));
        assert_eq!(text.last().unwrap(), "Estimator");
    }

    #[test]
    fn blank_cover_letter_keeps_defaults_blank() {
        let mut e = crate::alternates::tests::two_walls();
        let c = CoverLetter::default();
        let s = cover_letter_sheet(&e, &c);
        let text: Vec<String> = s
            .rows
            .iter()
            .map(|r| match &r[0] {
                Cell::Text(t) | Cell::Bold(t) => t.clone(),
                _ => String::new(),
            })
            .collect();
        assert_eq!(
            text,
            vec!["", &format!("Re: {}", e.name), "", "Sincerely,", ""]
        );
        // No cover letter: the proposal book has no such sheet, and it round-trips.
        assert!(proposal_book(&e)
            .unwrap()
            .sheets
            .iter()
            .all(|s| s.name != "Cover Letter"));
        e.cover_letter = Some(c);
        let back = Estimate::from_json(&e.to_json().unwrap()).unwrap();
        assert_eq!(back.cover_letter, Some(CoverLetter::default()));
    }
}
