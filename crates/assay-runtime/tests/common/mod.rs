//! Shared by the pricing tests: the example's records and the normal CDF.
#![allow(dead_code)]

use assay_runtime::gen::{Float, Gen, Variant};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Right {
    Call,
    Put,
}

#[derive(Clone, Copy, Debug)]
pub struct OptionSpec {
    pub right: Right,
    pub strike: f64,
    pub expiry: f64,
}

#[derive(Clone, Copy, Debug)]
pub struct Market {
    pub spot: f64,
    pub rate: f64,
    pub vol: f64,
}

/// The standard normal CDF to double precision (Hart 1968, as given by West 2005).
pub fn cnd(x: f64) -> f64 {
    let a = x.abs();
    let c = if a > 37.0 {
        0.0
    } else {
        let e = (-a * a / 2.0).exp();
        if a < 7.071_067_811_865_47 {
            let mut b = 3.526_249_659_989_11e-2 * a + 0.700_383_064_443_688;
            for k in [
                6.373_962_203_531_65,
                33.912_866_078_383,
                112.079_291_497_871,
                221.213_596_169_931,
                220.206_867_912_376,
            ] {
                b = b * a + k;
            }
            let num = e * b;
            let mut b = 8.838_834_764_831_84e-2 * a + 1.755_667_163_182_64;
            for k in [
                16.064_177_579_207,
                86.780_732_202_946_1,
                296.564_248_779_674,
                637.333_633_378_831,
                793.826_512_519_948,
                440.413_735_824_752,
            ] {
                b = b * a + k;
            }
            num / b
        } else {
            let mut b = a + 0.65;
            for k in [4.0, 3.0, 2.0, 1.0] {
                b = a + k / b;
            }
            e / b / 2.506_628_274_631
        }
    };
    if x > 0.0 {
        1.0 - c
    } else {
        c
    }
}

pub fn d1d2(o: &OptionSpec, m: &Market) -> (f64, f64) {
    let sd = m.vol * o.expiry.sqrt();
    let d1 = ((m.spot / o.strike).ln() + (m.rate + m.vol * m.vol / 2.0) * o.expiry) / sd;
    (d1, d1 - sd)
}

/// The closed form, correct: the reference for the formula checks.
pub fn black_scholes(o: &OptionSpec, m: &Market) -> Result<f64, Expired> {
    if o.expiry <= 0.0 {
        return Err(Expired);
    }
    let df = (-m.rate * o.expiry).exp();
    let k = o.strike * df;
    if m.vol * o.expiry.sqrt() == 0.0 {
        return Ok(match o.right {
            Right::Call => (m.spot - k).max(0.0),
            Right::Put => (k - m.spot).max(0.0),
        });
    }
    let (d1, d2) = d1d2(o, m);
    Ok(match o.right {
        Right::Call => m.spot * cnd(d1) - k * cnd(d2),
        Right::Put => k * cnd(-d2) - m.spot * cnd(-d1),
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Expired;

// The spec's ranges: Money 1..=1000, Rate -0.02..=0.15, Vol 0..=1.5, Years 0..=10.
pub fn money() -> Float {
    Float::new(1.0, 1000.0)
}

/// `OptionSpec`, with expiry from `min_expiry` (open or closed) to 10 years.
pub fn option(min_expiry: f64, open: bool, right: Option<Right>) -> impl Gen<Value = OptionSpec> {
    assay_runtime::gen::from_fn(move |s| {
        let right = match right {
            Some(r) => r,
            None => [Right::Call, Right::Put][Variant(2).draw(s)?],
        };
        Ok(OptionSpec { right, strike: money().draw(s)?, expiry: Float::range(min_expiry, open, 10.0, false).draw(s)? })
    })
}

pub fn market(min_vol: f64) -> impl Gen<Value = Market> {
    assay_runtime::gen::from_fn(move |s| {
        Ok(Market {
            spot: money().draw(s)?,
            rate: Float::new(-0.02, 0.15).draw(s)?,
            vol: Float::new(min_vol, 1.5).draw(s)?,
        })
    })
}
