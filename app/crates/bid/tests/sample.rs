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
}
