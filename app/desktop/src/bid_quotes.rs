//! Bid window supplier quotes tab, plus the proposal tab's cover letter block and CSV
//! exports. The math is in `rea_bid::supplier`, `rea_bid::exports` and
//! `rea_bid::report`; the pure helpers here are unit tested and the draw functions only
//! call them. Nothing is sent to a supplier: the request list is written to Excel for the
//! estimator to send by hand.

use eframe::egui;
use rea_bid::exports::{budget_csv, payroll_csv, write_csv, BudgetKey};
use rea_bid::supplier::{
    apply_quotes, compare, request_list, write_request, ApplyChoice, RequestGroup, SupplierQuote,
};
use rea_bid::{CoverLetter, Estimate};

use crate::bid_tabs::Edit;
use crate::bid_ui::{export_name, money};

/// UI-only state for the quotes tab and the proposal extras.
#[derive(Default)]
pub struct QuoteState {
    group: RequestGroup,
    /// Price cell being typed: ((supplier, row), text). Committed on focus loss.
    cell_buf: Option<((usize, usize), String)>,
    /// Vendor category being typed: (row, text).
    cat_buf: Option<(usize, String)>,
    /// None is low per item; Some(i) is supplier i.
    apply_to: Option<usize>,
    report: Vec<String>,
    budget_key: BudgetKey,
}

/// Parses a price cell: blank is no price, otherwise a non-negative number (a leading
/// dollar sign and thousands commas are allowed).
pub fn parse_price(s: &str) -> Result<Option<f64>, String> {
    let t: String = s
        .trim()
        .trim_start_matches('$')
        .chars()
        .filter(|c| *c != ',')
        .collect();
    if t.is_empty() {
        return Ok(None);
    }
    match t.parse::<f64>() {
        Ok(v) if v.is_finite() && v >= 0.0 => Ok(Some(v)),
        _ => Err(format!("{} is not a price", s.trim())),
    }
}

/// Adds a blank supplier quote with a numbered name and returns its index.
pub fn add_supplier(est: &mut Estimate) -> usize {
    let n = est.quotes.quotes.len() + 1;
    est.quotes.quotes.push(SupplierQuote {
        supplier: format!("Supplier {n}"),
        ..Default::default()
    });
    n - 1
}

/// A text box committed on focus loss; returns the new text when it differs.
fn committed<K: PartialEq + Copy>(
    ui: &mut egui::Ui,
    buf: &mut Option<(K, String)>,
    key: K,
    current: &str,
    width: f32,
) -> Option<String> {
    let mut s = match buf {
        Some((k, s)) if *k == key => s.clone(),
        _ => current.to_string(),
    };
    let r = ui.add(egui::TextEdit::singleline(&mut s).desired_width(width));
    if r.has_focus() {
        *buf = Some((key, s.clone()));
    }
    if r.lost_focus() {
        *buf = None;
        if s != current {
            return Some(s);
        }
    }
    None
}

fn price_text(v: Option<f64>) -> String {
    v.map(|v| format!("{v:.4}")).unwrap_or_default()
}

/// Supplier quotes: the request list, one price column per supplier, supplier totals,
/// apply to the estimate, and the request list export.
pub fn quotes_tab(ui: &mut egui::Ui, est: &mut Estimate, st: &mut QuoteState) -> Edit {
    let mut out = Edit::default();
    ui.horizontal(|ui| {
        ui.label("Group by");
        for g in RequestGroup::ALL {
            ui.selectable_value(&mut st.group, g, g.label());
        }
        ui.separator();
        if ui.button("Add supplier").clicked() {
            let i = add_supplier(est);
            out.changed = true;
            out.msg = Some(Ok(format!("Added {}", est.quotes.quotes[i].supplier)));
        }
        if ui.button("Export request to Excel...").clicked() {
            let path = rfd::FileDialog::new()
                .set_title("Export material request to Excel")
                .add_filter("Excel workbook", &["xlsx"])
                .set_file_name(export_name(&format!("{} material request", est.name)))
                .save_file()
                .map(|p| p.with_extension("xlsx"));
            if let Some(path) = path {
                out.msg = Some(
                    write_request(&path, est, st.group)
                        .map(|()| format!("Exported material request {}", path.display()))
                        .map_err(|e| format!("Could not export {}: {e}", path.display())),
                );
            }
        }
    });

    // Supplier headers: name, dates, freight, tax.
    let mut del = None;
    if !est.quotes.quotes.is_empty() {
        egui::Grid::new("bid_quote_heads")
            .striped(true)
            .show(ui, |ui| {
                for h in [
                    "Supplier",
                    "Quote date",
                    "Valid until",
                    "Freight",
                    "Tax %",
                    "",
                ] {
                    ui.strong(h);
                }
                ui.end_row();
                for (i, q) in est.quotes.quotes.iter_mut().enumerate() {
                    for (s, w) in [
                        (&mut q.supplier, 140.0),
                        (&mut q.quote_date, 90.0),
                        (&mut q.valid_until, 90.0),
                    ] {
                        out.changed |= ui
                            .add(egui::TextEdit::singleline(s).desired_width(w))
                            .changed();
                    }
                    out.changed |= ui
                        .add(
                            egui::DragValue::new(&mut q.freight)
                                .speed(1.0)
                                .range(0.0..=f64::MAX),
                        )
                        .changed();
                    out.changed |= ui
                        .add(
                            egui::DragValue::new(&mut q.tax_pct)
                                .speed(0.1)
                                .range(0.0..=100.0),
                        )
                        .changed();
                    if ui.small_button("Delete").clicked() {
                        del = Some(i);
                    }
                    ui.end_row();
                }
            });
    }
    if let Some(i) = del {
        let q = est.quotes.quotes.remove(i);
        st.apply_to = None;
        out.changed = true;
        out.msg = Some(Ok(format!("Deleted quote from {}", q.supplier)));
    }
    ui.separator();

    // shortcut: request list and comparison reprice the bid every frame; cache them on
    // the window's priced result if large bids get slow.
    let list = match request_list(est, st.group) {
        Ok(l) => l,
        Err(e) => {
            ui.colored_label(egui::Color32::from_rgb(220, 60, 40), e.to_string());
            return out;
        }
    };
    let cmp = compare(est).map_err(|e| e.to_string());
    let lows: Vec<Option<usize>> = match &cmp {
        Ok(c) => list
            .iter()
            .map(|l| {
                c.rows
                    .iter()
                    .find(|r| r.line.item == l.item && r.line.variant == l.variant)
                    .and_then(|r| r.low)
            })
            .collect(),
        Err(_) => vec![None; list.len()],
    };
    let mut set_price: Option<(usize, usize, Result<Option<f64>, String>)> = None;
    let mut set_cat: Option<(usize, String)> = None;
    egui::Grid::new("bid_quote_rows")
        .striped(true)
        .show(ui, |ui| {
            let mut heads: Vec<String> = [
                st.group.label(),
                "Item",
                "Size or style",
                "Description",
                "Qty",
                "UOM",
                "Containers",
                "Vendor category",
            ]
            .map(String::from)
            .to_vec();
            heads.extend(est.quotes.quotes.iter().map(|q| q.supplier.clone()));
            for h in &heads {
                ui.strong(h);
            }
            ui.end_row();
            for (ri, l) in list.iter().enumerate() {
                ui.label(&l.group);
                ui.label(&l.item);
                ui.label(l.variant.as_deref().unwrap_or(""));
                ui.label(&l.description);
                ui.label(format!("{:.2}", l.qty));
                ui.label(l.uom.label());
                ui.label(l.containers.map_or(String::new(), |c| format!("{c:.0}")));
                let cur = est.quotes.category(&l.item);
                let cur = if cur == rea_bid::supplier::UNCATEGORIZED {
                    ""
                } else {
                    cur
                };
                if let Some(s) = committed(ui, &mut st.cat_buf, ri, cur, 100.0) {
                    set_cat = Some((ri, s));
                }
                for (si, q) in est.quotes.quotes.iter().enumerate() {
                    let p = q.price_of(&l.item, l.variant.as_deref());
                    let low = lows[ri] == Some(si);
                    let txt = price_text(p);
                    let new = ui
                        .scope(|ui| {
                            if low {
                                ui.visuals_mut().override_text_color =
                                    Some(egui::Color32::from_rgb(40, 150, 60));
                            }
                            committed(ui, &mut st.cell_buf, (si, ri), &txt, 70.0)
                        })
                        .inner;
                    if let Some(s) = new {
                        set_price = Some((si, ri, parse_price(&s)));
                    }
                }
                ui.end_row();
            }
            if let Ok(c) = &cmp {
                let blanks = 8;
                for (label, f) in [
                    (
                        "Material",
                        (|t: &rea_bid::supplier::SupplierTotal| t.material) as fn(&_) -> f64,
                    ),
                    ("Freight", |t| t.freight),
                    ("Tax", |t| t.tax),
                    ("Total", |t| t.total),
                ] {
                    ui.strong(label);
                    for _ in 1..blanks {
                        ui.label("");
                    }
                    for (i, t) in c.totals.iter().enumerate() {
                        if label == "Total" && c.low_total == Some(i) {
                            ui.colored_label(
                                egui::Color32::from_rgb(40, 150, 60),
                                format!("{} low", money(f(t))),
                            );
                        } else {
                            ui.label(money(f(t)));
                        }
                    }
                    ui.end_row();
                }
                ui.strong("Not quoted");
                for _ in 1..blanks {
                    ui.label("");
                }
                for t in &c.totals {
                    ui.label(t.missing.to_string());
                }
                ui.end_row();
            }
        });
    if let Some((ri, s)) = set_cat {
        est.quotes.set_category(&list[ri].item, &s);
        out.changed = true;
    }
    if let Some((si, ri, p)) = set_price {
        match p {
            Ok(v) => {
                let l = &list[ri];
                est.quotes.quotes[si].set_price(&l.item, l.variant.as_deref(), v);
                out.changed = true;
            }
            Err(e) => out.msg = Some(Err(e)),
        }
    }
    match &cmp {
        Ok(c) => {
            ui.label(format!(
                "Low price per item, material only: {}. Green marks the low price on each line and the low total among complete quotes.",
                money(c.low_per_item_material)
            ));
        }
        Err(e) => {
            ui.colored_label(egui::Color32::from_rgb(220, 60, 40), e);
        }
    }

    if !est.quotes.quotes.is_empty() {
        ui.separator();
        ui.horizontal(|ui| {
            ui.label("Apply");
            let name = |i: Option<usize>| match i {
                None => "Low price per item".to_string(),
                Some(i) => est
                    .quotes
                    .quotes
                    .get(i)
                    .map_or(String::new(), |q| q.supplier.clone()),
            };
            egui::ComboBox::from_id_salt("bid_quote_apply")
                .selected_text(name(st.apply_to))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut st.apply_to, None, name(None));
                    for i in 0..est.quotes.quotes.len() {
                        ui.selectable_value(&mut st.apply_to, Some(i), name(Some(i)));
                    }
                });
            if ui.button("Apply prices to estimate").clicked() {
                let choice = st
                    .apply_to
                    .map_or(ApplyChoice::LowPerItem, ApplyChoice::Supplier);
                match apply_quotes(est, choice) {
                    Ok(r) => {
                        out.changed = true;
                        out.msg =
                            Some(Ok(format!("{} material price(s) changed", r.changes.len())));
                        st.report = r.lines();
                    }
                    Err(e) => out.msg = Some(Err(e.to_string())),
                }
            }
        });
        if !st.report.is_empty() {
            egui::CollapsingHeader::new("Last apply")
                .default_open(true)
                .show(ui, |ui| {
                    for l in &st.report {
                        ui.label(l);
                    }
                });
        }
    }
    out
}

/// Proposal tab extras: the optional cover letter block and the CSV exports.
pub fn proposal_extras(ui: &mut egui::Ui, est: &mut Estimate, st: &mut QuoteState) -> Edit {
    let mut out = Edit::default();
    let mut on = est.cover_letter.is_some();
    if ui.checkbox(&mut on, "Cover letter").changed() {
        est.cover_letter = on.then(CoverLetter::default);
        out.changed = true;
    }
    if let Some(c) = est.cover_letter.as_mut() {
        egui::Grid::new("bid_cover_letter").show(ui, |ui| {
            ui.label("Addressee");
            out.changed |= ui
                .add(
                    egui::TextEdit::multiline(&mut c.addressee)
                        .desired_rows(3)
                        .desired_width(320.0),
                )
                .changed();
            ui.end_row();
            ui.label("Project");
            out.changed |= ui
                .add(
                    egui::TextEdit::singleline(&mut c.project)
                        .hint_text(est.name.as_str())
                        .desired_width(320.0),
                )
                .changed();
            ui.end_row();
            ui.label("Intro");
            out.changed |= ui
                .add(
                    egui::TextEdit::multiline(&mut c.intro)
                        .desired_rows(4)
                        .desired_width(320.0),
                )
                .changed();
            ui.end_row();
            ui.label("Signature name");
            out.changed |= ui.text_edit_singleline(&mut c.signature_name).changed();
            ui.end_row();
            ui.label("Signature title");
            out.changed |= ui.text_edit_singleline(&mut c.signature_title).changed();
            ui.end_row();
        });
    }
    ui.separator();
    ui.horizontal(|ui| {
        ui.strong("CSV for accounting");
        egui::ComboBox::from_id_salt("bid_budget_key")
            .selected_text(format!("Cost code: {}", st.budget_key.label()))
            .show_ui(ui, |ui| {
                for k in BudgetKey::ALL {
                    ui.selectable_value(&mut st.budget_key, k, k.label());
                }
            });
        let mut save = |title: &str, suffix: &str, text: Result<String, rea_bid::BidError>| {
            let path = rfd::FileDialog::new()
                .set_title(title)
                .add_filter("CSV", &["csv"])
                .set_file_name(export_name(&format!("{} {suffix}", est.name)))
                .save_file()
                .map(|p| p.with_extension("csv"));
            if let Some(path) = path {
                out.msg = Some(
                    text.and_then(|t| write_csv(&path, &t))
                        .map(|()| format!("Exported {}", path.display()))
                        .map_err(|e| format!("Could not export {}: {e}", path.display())),
                );
            }
        };
        if ui.button("Cost code budget CSV...").clicked() {
            save(
                "Export cost code budget",
                "budget",
                budget_csv(est, st.budget_key),
            );
        }
        if ui.button("Payroll hours CSV...").clicked() {
            save("Export payroll hours", "payroll hours", payroll_csv(est));
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_price_accepts_blank_and_money() {
        assert_eq!(parse_price("  "), Ok(None));
        assert_eq!(parse_price("$1,250.50"), Ok(Some(1250.5)));
        assert_eq!(parse_price("0.42"), Ok(Some(0.42)));
        assert!(parse_price("-1").is_err());
        assert!(parse_price("abc").is_err());
    }

    #[test]
    fn add_supplier_numbers_names() {
        let mut e = Estimate::default();
        assert_eq!(add_supplier(&mut e), 0);
        assert_eq!(add_supplier(&mut e), 1);
        assert_eq!(e.quotes.quotes[1].supplier, "Supplier 2");
    }
}
