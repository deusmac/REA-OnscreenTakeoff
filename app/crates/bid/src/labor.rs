//! Payroll classes, burdens, crews and production (spec section 7, QB-03-013 to
//! QB-03-016, QB-05-098 to QB-05-104).

use serde::{Deserialize, Serialize};

use crate::BidError;

/// One burden line on base wage only, never compounded (QB-03-013, QB-03-014).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum Burden {
    Percent(f64),
    /// Dollars per hour; counts as amount / base * 100 percent (QB-03-015).
    Amount(f64),
}

/// Up to eight burden lines (QB-03-013).
pub const MAX_BURDENS: usize = 8;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PayrollClass {
    pub name: String,
    /// Base hourly wage.
    pub base_wage: f64,
    #[serde(default)]
    pub burdens: Vec<Burden>,
}

impl PayrollClass {
    /// Total burden percent = sum of all lines (QB-03-016).
    pub fn burden_pct(&self) -> Result<f64, BidError> {
        if self.burdens.len() > MAX_BURDENS {
            return Err(BidError::TooManyBurdens(self.name.clone()));
        }
        let mut pct = 0.0;
        for b in &self.burdens {
            pct += match *b {
                Burden::Percent(p) => p,
                Burden::Amount(a) => {
                    if self.base_wage == 0.0 {
                        return Err(BidError::ZeroBaseWage(self.name.clone()));
                    }
                    a / self.base_wage * 100.0
                }
            };
        }
        Ok(pct)
    }
}

/// One crew row: a payroll class and how many people (QB-05-098). Fractions that add to
/// one make a single blended person (QB-05-100).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CrewMember {
    pub class: String,
    pub count: f64,
}

/// Hourly cost of a crew.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CrewRate {
    /// Sum of count * base wage.
    pub base_hourly: f64,
    /// Sum of count * base wage * burden pct.
    pub burden_hourly: f64,
    /// Sum of counts (people).
    pub size: f64,
}

/// Rates for a crew against the bid's payroll classes.
pub fn crew_rate(crew: &[CrewMember], classes: &[PayrollClass]) -> Result<CrewRate, BidError> {
    let mut r = CrewRate::default();
    for m in crew {
        let c = classes
            .iter()
            .find(|c| c.name == m.class)
            .ok_or_else(|| BidError::UnknownPayrollClass(m.class.clone()))?;
        if !m.count.is_finite() || m.count < 0.0 {
            return Err(BidError::NotANumber("crew count"));
        }
        r.base_hourly += m.count * c.base_wage;
        r.burden_hourly += m.count * c.base_wage * c.burden_pct()? / 100.0;
        r.size += m.count;
    }
    Ok(r)
}

/// Labor result for one quantity.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct LaborCost {
    /// Hours the crew works.
    pub crew_hours: f64,
    /// crew_hours * crew size.
    pub man_hours: f64,
    /// Unburdened labor dollars; the line's labor total (QB-05-103: price excludes
    /// burdens, markups and indirects).
    pub wages: f64,
    /// Burden dollars, applied at section markup time as the labor tax/burden.
    pub burden: f64,
    /// Unit labor price = crew base hourly / production per hour (QB-10-006).
    pub unit_price: f64,
}

/// Production linked forms (QB-05-103): per hour, per day and unit price.
pub fn per_day(per_hour: f64, hours_per_day: f64) -> f64 {
    per_hour * hours_per_day
}

/// Production per hour that gives a chosen unit labor price for a crew.
pub fn per_hour_from_unit_price(unit_price: f64, crew: &CrewRate) -> Result<f64, BidError> {
    if unit_price <= 0.0 {
        return Err(BidError::ZeroProduction);
    }
    Ok(crew.base_hourly / unit_price)
}

/// Labor for `qty` at `per_hour` production adjusted by `pct_base` (100 = master rate,
/// QB-10-007). hours = qty / production (QB-05-104, inferred).
pub fn labor_cost(
    qty: f64,
    per_hour: f64,
    pct_base: f64,
    crew: &CrewRate,
) -> Result<LaborCost, BidError> {
    let prod = per_hour * pct_base / 100.0;
    if !prod.is_finite() || prod <= 0.0 {
        return Err(BidError::ZeroProduction);
    }
    let crew_hours = qty / prod;
    Ok(LaborCost {
        crew_hours,
        man_hours: crew_hours * crew.size,
        wages: crew_hours * crew.base_hourly,
        burden: crew_hours * crew.burden_hourly,
        unit_price: crew.base_hourly / prod,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-9, "{a} != {b}");
    }

    fn carpenter() -> PayrollClass {
        PayrollClass {
            name: "Carpenter".into(),
            base_wage: 25.0,
            burdens: vec![Burden::Percent(10.0), Burden::Amount(2.5)],
        }
    }

    /// QB-03-015, QB-03-016: amount converts to percent of base, lines add.
    #[test]
    fn burden_percent_adds_amounts() {
        close(carpenter().burden_pct().unwrap(), 20.0);
    }

    /// QB-05-100: fractional crew is a blended single person.
    #[test]
    fn blended_crew() {
        let classes = vec![
            carpenter(),
            PayrollClass {
                name: "Helper".into(),
                base_wage: 15.0,
                burdens: vec![],
            },
        ];
        let crew = vec![
            CrewMember {
                class: "Carpenter".into(),
                count: 0.5,
            },
            CrewMember {
                class: "Helper".into(),
                count: 0.5,
            },
        ];
        let r = crew_rate(&crew, &classes).unwrap();
        close(r.base_hourly, 20.0);
        close(r.burden_hourly, 2.5);
        close(r.size, 1.0);
    }

    /// QB-05-103, QB-10-005, QB-10-006: hours, wages and unit price.
    #[test]
    fn labor_from_production() {
        let r = CrewRate {
            base_hourly: 50.0,
            burden_hourly: 10.0,
            size: 2.0,
        };
        let l = labor_cost(1000.0, 100.0, 100.0, &r).unwrap();
        close(l.crew_hours, 10.0);
        close(l.man_hours, 20.0);
        close(l.wages, 500.0);
        close(l.burden, 100.0);
        close(l.unit_price, 0.5);
        // 80% of base production: slower, more hours.
        close(
            labor_cost(1000.0, 100.0, 80.0, &r).unwrap().crew_hours,
            12.5,
        );
        close(per_hour_from_unit_price(0.5, &r).unwrap(), 100.0);
        close(per_day(100.0, 8.0), 800.0);
    }

    #[test]
    fn bad_input_is_an_error() {
        let r = CrewRate::default();
        assert_eq!(
            labor_cost(1.0, 0.0, 100.0, &r),
            Err(BidError::ZeroProduction)
        );
        assert!(crew_rate(
            &[CrewMember {
                class: "Nobody".into(),
                count: 1.0
            }],
            &[]
        )
        .is_err());
        let mut c = carpenter();
        c.base_wage = 0.0;
        assert!(c.burden_pct().is_err());
        c.burdens = vec![Burden::Percent(1.0); 9];
        assert!(c.burden_pct().is_err());
    }
}
