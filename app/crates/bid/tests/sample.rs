//! The bundled example estimate parses and prices.

use rea_bid::Estimate;

#[test]
fn sample_estimate_prices() {
    let e = Estimate::from_json(include_str!("../examples/sample-estimate.json")).unwrap();
    let p = e.price().unwrap();
    assert_eq!(p.conditions.len(), 3);
    assert!(p.bid_total > 0.0);
    assert!(p.bid_total > p.selling_subtotal);
    assert!(p.conditions.iter().all(|c| c.selling > 0.0));
    // The material rules (sizes, mixtures, chains, container rounding) default off, so
    // the bundled bid prices exactly as before.
    assert_eq!((p.bid_total * 100.0).round() / 100.0, 45_740.59);
    assert!(!p.bill.is_empty());
}
