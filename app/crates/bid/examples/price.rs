//! Prices an estimate JSON file and prints a plain-text summary.
//!
//! Usage: `cargo run -p rea-bid --example price -- <estimate.json> [out.xlsx]`

use std::path::Path;
use std::process::ExitCode;

use rea_bid::{report, Category, Estimate, Priced};

fn money(v: f64) -> String {
    format!("{v:>14.2}")
}

fn summary(p: &Priced) -> String {
    let mut out = format!("Estimate: {}\n\nConditions\n", p.name);
    out.push_str(&format!(
        "{:<4} {:<34} {:>12} {:>4} {:>14} {:>12}\n",
        "No", "Name", "Q1", "UOM", "Selling", "Unit price"
    ));
    for c in &p.conditions {
        let uom = c.uoms[0].map(|u| format!("{u:?}")).unwrap_or_default();
        let unit = c
            .unit_price
            .map(|u| format!("{u:>12.2}"))
            .unwrap_or_else(|| format!("{:>12}", "-"));
        out.push_str(&format!(
            "{:<4} {:<34} {:>12.2} {:>4} {} {}\n",
            c.number,
            c.name,
            c.quantities[0],
            uom,
            money(c.selling),
            unit
        ));
    }
    out.push_str("\nDirect cost by category\n");
    for cat in Category::ALL {
        out.push_str(&format!(
            "  {:<22}{}\n",
            cat.label(),
            money(p.direct.get(cat))
        ));
    }
    out.push_str(&format!(
        "  {:<22}{}\n",
        "Total direct",
        money(p.direct.total())
    ));
    out.push_str(&format!(
        "  {:<22}{}\n",
        "Labor burden",
        money(p.labor_burden)
    ));
    out.push_str(&format!("  {:<22}{:>14.2}\n", "Man-hours", p.man_hours));
    out.push_str(&format!(
        "\n{:<24}{}\n",
        "Selling subtotal",
        money(p.selling_subtotal)
    ));
    for a in &p.additional {
        out.push_str(&format!("{:<24}{}\n", a.description, money(a.shown)));
    }
    out.push_str(&format!("{:<24}{}\n", "Bid total", money(p.bid_total)));
    out
}

fn run(args: &[String]) -> Result<(), String> {
    let input = args
        .first()
        .ok_or("usage: price <estimate.json> [out.xlsx]")?;
    let text = std::fs::read_to_string(input).map_err(|e| format!("cannot read {input}: {e}"))?;
    let estimate = Estimate::from_json(&text).map_err(|e| format!("{input}: {e}"))?;
    let priced = estimate
        .price()
        .map_err(|e| format!("cannot price {input}: {e}"))?;
    print!("{}", summary(&priced));
    if let Some(out) = args.get(1) {
        report::write(Path::new(out), &priced).map_err(|e| format!("cannot write {out}: {e}"))?;
        println!("\nWrote {out}");
    }
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("error: {msg}");
            ExitCode::FAILURE
        }
    }
}
