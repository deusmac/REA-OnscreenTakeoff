//! Item quantity math on a Condition line (spec section 4, QB-05-037 to QB-05-066).
//!
//! All lengths (height, on-center spacing) are in feet; the Condition quantity is in the
//! Condition's own unit (LF, SF, EA). The caller converts feet-inches entry first.

use serde::{Deserialize, Serialize};

use crate::BidError;

/// Units of measure (QB-01-036 to QB-01-039).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum Uom {
    #[default]
    EA,
    IN,
    LF,
    LY,
    IN2,
    SF,
    SY,
    /// 100 SF.
    SQ,
    CF,
    CY,
    MM,
    M,
    MM2,
    M2,
    MM3,
    M3,
}

impl Uom {
    pub fn label(self) -> &'static str {
        match self {
            Uom::EA => "EA",
            Uom::IN => "IN",
            Uom::LF => "LF",
            Uom::LY => "LY",
            Uom::IN2 => "IN2",
            Uom::SF => "SF",
            Uom::SY => "SY",
            Uom::SQ => "SQ",
            Uom::CF => "CF",
            Uom::CY => "CY",
            Uom::MM => "mm",
            Uom::M => "m",
            Uom::MM2 => "mm2",
            Uom::M2 => "m2",
            Uom::MM3 => "mm3",
            Uom::M3 => "m3",
        }
    }

    /// Item UOMs allowed with the Quantity x Height method (QB-05-044).
    pub fn allows_qty_times_height(self) -> bool {
        matches!(self, Uom::EA | Uom::IN | Uom::LF | Uom::LY)
    }
}

/// Which Condition quantity a line calculates from; Qty 1 by default (QB-05-037).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum QtySource {
    #[default]
    Q1,
    Q2,
    Q3,
}

impl QtySource {
    pub fn index(self) -> usize {
        match self {
            QtySource::Q1 => 0,
            QtySource::Q2 => 1,
            QtySource::Q3 => 2,
        }
    }
}

/// How a line turns the Condition quantity into an item quantity.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum QtyMethod {
    /// item = cond * height / oc * layers, then waste (QB-05-041). The installation flags
    /// remove terms, they do not zero them (QB-05-056 to QB-05-061):
    /// horizontal drops height (grid, channel), continuous drops the OC term (board,
    /// insulation, paint), both drop both (flooring).
    Standard { horizontal: bool, continuous: bool },
    /// item = cond * height * layers, then waste; item UOM EA, IN, LF or LY only (QB-05-044).
    QtyTimesHeight,
    /// item = cond, no waste (QB-05-043).
    ConditionQty,
}

impl Default for QtyMethod {
    fn default() -> Self {
        QtyMethod::Standard {
            horizontal: false,
            continuous: false,
        }
    }
}

/// Factors that replace the OC term when a line is exactly 16 in or 24 in on center
/// (400 or 600 mm); waste is then ignored too (QB-05-063 to QB-05-066).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct OcFactors {
    pub at_16: f64,
    pub at_24: f64,
}

/// A typed quantity that keeps its ratio to the Condition quantity (QB-05-042, QB-07-059).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DirectQty {
    pub entered: f64,
    /// Condition quantity at the moment the value was typed.
    pub cond_qty_at_entry: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QtyInput {
    pub cond_qty: f64,
    /// Feet.
    pub height: f64,
    /// Feet; 0 is only valid when the method drops the OC term.
    pub on_center: f64,
    pub layers: f64,
    pub waste_pct: f64,
    pub item_uom: Uom,
    pub oc_factors: Option<OcFactors>,
    pub direct: Option<DirectQty>,
}

/// Quantity before and after waste. Labor uses `base` unless labor-on-waste is on
/// (QB-05-047).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ItemQty {
    pub base: f64,
    pub with_waste: f64,
    /// True when the value came from a typed quantity.
    pub manual: bool,
}

const OC_EPS_IN: f64 = 1e-6;

fn oc_factor(oc_feet: f64, f: Option<OcFactors>) -> Option<f64> {
    let f = f?;
    let inches = oc_feet * 12.0;
    if (inches - 16.0).abs() < OC_EPS_IN {
        Some(f.at_16)
    } else if (inches - 24.0).abs() < OC_EPS_IN {
        Some(f.at_24)
    } else {
        None
    }
}

/// Item quantity for one line.
pub fn item_qty(method: QtyMethod, i: &QtyInput) -> Result<ItemQty, BidError> {
    for (name, v) in [
        ("condition quantity", i.cond_qty),
        ("height", i.height),
        ("on center", i.on_center),
        ("layers", i.layers),
        ("waste", i.waste_pct),
    ] {
        if !v.is_finite() {
            return Err(BidError::NotANumber(name));
        }
    }
    // unknown QB-U-02: whether negative waste is allowed. Container rounding never takes
    // waste below 0 (QB-09-013), so we reject it.
    if i.waste_pct < 0.0 {
        return Err(BidError::NegativeWaste);
    }
    // QB-05-042: a typed quantity rescales with the Condition quantity; typing 0 returns
    // to the calculated value, so 0 is treated as "not typed".
    if let Some(d) = i.direct.filter(|d| d.entered != 0.0) {
        let q = if d.cond_qty_at_entry != 0.0 {
            d.entered * i.cond_qty / d.cond_qty_at_entry
        } else {
            d.entered
        };
        return Ok(ItemQty {
            base: q,
            with_waste: q,
            manual: true,
        });
    }
    let waste = 1.0 + i.waste_pct / 100.0;
    match method {
        QtyMethod::ConditionQty => Ok(ItemQty {
            base: i.cond_qty,
            with_waste: i.cond_qty,
            manual: false,
        }),
        QtyMethod::QtyTimesHeight => {
            if !i.item_uom.allows_qty_times_height() {
                return Err(BidError::QtyTimesHeightUom(i.item_uom));
            }
            let base = i.cond_qty * i.height * i.layers;
            Ok(ItemQty {
                base,
                with_waste: base * waste,
                manual: false,
            })
        }
        QtyMethod::Standard {
            horizontal,
            continuous,
        } => {
            // QB-05-063: the stated formula keeps height and drops OC, so it applies to the
            // full formula only (inferred: not to Horizontal or Continuous lines).
            if !continuous && !horizontal {
                if let Some(f) = oc_factor(i.on_center, i.oc_factors) {
                    // OC term and waste both ignored.
                    let q = i.cond_qty * i.height * f * i.layers;
                    return Ok(ItemQty {
                        base: q,
                        with_waste: q,
                        manual: false,
                    });
                }
            }
            let mut q = i.cond_qty * i.layers;
            if !horizontal {
                q *= i.height;
            }
            if !continuous {
                if i.on_center <= 0.0 {
                    return Err(BidError::ZeroOnCenter);
                }
                q /= i.on_center;
            }
            Ok(ItemQty {
                base: q,
                with_waste: q * waste,
                manual: false,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(cond: f64, h: f64, oc_in: f64, layers: f64, waste: f64) -> QtyInput {
        QtyInput {
            cond_qty: cond,
            height: h,
            on_center: oc_in / 12.0,
            layers,
            waste_pct: waste,
            item_uom: Uom::LF,
            oc_factors: None,
            direct: None,
        }
    }

    fn close(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-9, "{a} != {b}");
    }

    /// QB-05-041, QB-05-056: full formula, studs as LF of stud material.
    #[test]
    fn standard_full_formula() {
        let q = item_qty(QtyMethod::default(), &input(100.0, 10.0, 16.0, 1.0, 10.0)).unwrap();
        close(q.base, 100.0 * 10.0 / (16.0 / 12.0));
        close(q.with_waste, q.base * 1.1);
    }

    /// QB-05-057 to QB-05-061: installation flags drop terms.
    #[test]
    fn installation_methods_drop_terms() {
        let i = input(100.0, 10.0, 24.0, 2.0, 0.0);
        let horiz = QtyMethod::Standard {
            horizontal: true,
            continuous: false,
        };
        close(item_qty(horiz, &i).unwrap().base, 100.0 / 2.0 * 2.0);
        let cont = QtyMethod::Standard {
            horizontal: false,
            continuous: true,
        };
        close(item_qty(cont, &i).unwrap().base, 100.0 * 10.0 * 2.0);
        let both = QtyMethod::Standard {
            horizontal: true,
            continuous: true,
        };
        close(item_qty(both, &i).unwrap().base, 200.0);
    }

    /// Continuous needs no OC, so 0 OC is fine there and an error otherwise.
    #[test]
    fn zero_on_center() {
        let i = input(100.0, 10.0, 0.0, 1.0, 0.0);
        assert_eq!(
            item_qty(QtyMethod::default(), &i),
            Err(BidError::ZeroOnCenter)
        );
        let cont = QtyMethod::Standard {
            horizontal: false,
            continuous: true,
        };
        close(item_qty(cont, &i).unwrap().base, 1000.0);
    }

    /// QB-05-044: quantity x height, LF items only family.
    #[test]
    fn qty_times_height() {
        let mut i = input(12.0, 9.0, 0.0, 1.0, 5.0);
        let q = item_qty(QtyMethod::QtyTimesHeight, &i).unwrap();
        close(q.base, 108.0);
        close(q.with_waste, 113.4);
        i.item_uom = Uom::SF;
        assert_eq!(
            item_qty(QtyMethod::QtyTimesHeight, &i),
            Err(BidError::QtyTimesHeightUom(Uom::SF))
        );
    }

    /// QB-05-043: condition quantity, no waste.
    #[test]
    fn condition_qty_ignores_waste() {
        let q = item_qty(QtyMethod::ConditionQty, &input(7.0, 9.0, 16.0, 3.0, 10.0)).unwrap();
        close(q.base, 7.0);
        close(q.with_waste, 7.0);
    }

    /// QB-05-063 to QB-05-066: 16 and 24 in OC use the factor and skip waste.
    #[test]
    fn on_center_exception_factors() {
        let mut i = input(100.0, 10.0, 16.0, 1.0, 10.0);
        i.oc_factors = Some(OcFactors {
            at_16: 0.75,
            at_24: 0.5,
        });
        let q = item_qty(QtyMethod::default(), &i).unwrap();
        close(q.base, 750.0);
        close(q.with_waste, 750.0);
        i.on_center = 2.0;
        close(item_qty(QtyMethod::default(), &i).unwrap().base, 500.0);
        i.on_center = 1.0; // 12 in: normal formula with waste
        close(
            item_qty(QtyMethod::default(), &i).unwrap().with_waste,
            1100.0,
        );
    }

    /// QB-05-042, QB-07-059: a typed quantity keeps its ratio; 0 means calculated.
    #[test]
    fn direct_quantity_rescales() {
        let mut i = input(200.0, 10.0, 16.0, 1.0, 0.0);
        i.direct = Some(DirectQty {
            entered: 50.0,
            cond_qty_at_entry: 100.0,
        });
        let q = item_qty(QtyMethod::default(), &i).unwrap();
        close(q.base, 100.0);
        assert!(q.manual);
        i.direct = Some(DirectQty {
            entered: 0.0,
            cond_qty_at_entry: 100.0,
        });
        assert!(!item_qty(QtyMethod::default(), &i).unwrap().manual);
    }

    #[test]
    fn bad_input_is_an_error() {
        let mut i = input(f64::NAN, 10.0, 16.0, 1.0, 0.0);
        assert!(item_qty(QtyMethod::default(), &i).is_err());
        i.cond_qty = 1.0;
        i.waste_pct = -5.0;
        assert_eq!(
            item_qty(QtyMethod::default(), &i),
            Err(BidError::NegativeWaste)
        );
    }
}
