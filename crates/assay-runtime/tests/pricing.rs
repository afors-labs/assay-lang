//! The pricing example's laws, written as the Rust emitter will write them, against a
//! Black–Scholes pricer: the correct one must pass every law, and each planted fault must
//! be caught by the law aimed at it.
//!
//! ```text
//! laws for p: Pricer except { MonteCarlo }, o: OptionSpec, m: Market
//!     where o.expiry > 0.0 tol rel(1e-9), abs(1e-12) {
//!     let v = p.price(o, m)
//!     spot given o.right = Call: increasing(v, m.spot)
//!     scaling: homogeneous(v, o.strike, m.spot)
//!     butterfly: convex(v, o.strike)
//! }
//! laws for o: OptionSpec, m: Market where o.expiry >= 0.1 && m.vol >= 0.01 {
//!     delta: BlackScholes.greeks(o, m).delta == slope(BlackScholes.price(o, m), m.spot) tol abs(1e-3)
//! }
//! ```

mod common;

use assay_runtime::gen::Scale;
use assay_runtime::tol::Tol;
use assay_runtime::{check, ensure, rel, Config, Status, Stop, Verdict};
use common::*;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Fault {
    None,
    /// Prices a put when asked for a call.
    PutForCall,
    /// Forgets to discount the strike.
    NoDiscount,
    /// Reports N(d2) as delta.
    DeltaFromD2,
    /// Adds a fixed fee to every price.
    FlatFee,
}

fn price(f: Fault, o: &OptionSpec, m: &Market) -> Result<f64, String> {
    if o.expiry <= 0.0 {
        return Err("Expired".into());
    }
    let (d1, d2) = d1d2(o, m);
    let df = if f == Fault::NoDiscount { 1.0 } else { (-m.rate * o.expiry).exp() };
    let k = o.strike * df;
    let right = if f == Fault::PutForCall { Right::Put } else { o.right };
    let p = match right {
        // No volatility, or so little that σ√T underflows: the discounted payoff.
        _ if m.vol * o.expiry.sqrt() == 0.0 => match right {
            Right::Call => (m.spot - k).max(0.0),
            Right::Put => (k - m.spot).max(0.0),
        },
        Right::Call => m.spot * cnd(d1) - k * cnd(d2),
        Right::Put => k * cnd(-d2) - m.spot * cnd(-d1),
    };
    let p = if f == Fault::FlatFee { p + 0.01 } else { p };
    if p.is_finite() {
        Ok(p)
    } else {
        Err(format!("non-finite price {p}"))
    }
}

fn delta(f: Fault, o: &OptionSpec, m: &Market) -> f64 {
    let (d1, d2) = d1d2(o, m);
    let d = if f == Fault::DeltaFromD2 { d2 } else { d1 };
    // No volatility: a step at the discounted strike, one half on it.
    let d = if d.is_nan() { 0.0 } else { d };
    match o.right {
        Right::Call => cnd(d),
        Right::Put => cnd(d) - 1.0,
    }
}

// ---------------------------------------------------------------- what the emitter writes

fn tol() -> Tol {
    Tol::rel(1e-9).with_abs(1e-12)
}

fn cfg(entry: &str) -> Config {
    Config::gate("examples::pricing", entry, "rust")
}

fn spot(f: Fault) -> Verdict {
    check("spot", &cfg("spot"), |c| {
        let o = c.input("o", &option(0.0, true, Some(Right::Call)))?;
        let m = c.input("m", &market(0.0))?;
        let y = c.draw(&money())?;
        rel::increasing(&mut |x| price(f, &o, &Market { spot: x, ..m }).map_err(Stop::Fail), m.spot, y, &tol())
    })
}

fn scaling(f: Fault) -> Verdict {
    check("scaling", &cfg("scaling"), |c| {
        let o = c.input("o", &option(0.0, true, None))?;
        let m = c.input("m", &market(0.0))?;
        let k = c.input("k", &Scale::keeping(&[(o.strike, 1.0, 1000.0), (m.spot, 1.0, 1000.0)]))?;
        rel::homogeneous(
            &mut |k| {
                price(f, &OptionSpec { strike: o.strike * k, ..o }, &Market { spot: m.spot * k, ..m })
                    .map_err(Stop::Fail)
            },
            k,
            &tol(),
        )
    })
}

fn butterfly(f: Fault) -> Verdict {
    check("butterfly", &cfg("butterfly"), |c| {
        let o = c.input("o", &option(0.0, true, None))?;
        let m = c.input("m", &market(0.0))?;
        let y = c.draw(&money())?;
        rel::convex(&mut |x| price(f, &OptionSpec { strike: x, ..o }, &m).map_err(Stop::Fail), o.strike, y, &tol())
    })
}

/// `delta`, with `o.expiry >= 0.1 && m.vol >= min_vol`.
fn delta_law(f: Fault, min_vol: f64) -> Verdict {
    check("delta", &cfg("delta"), |c| {
        let o = c.input("o", &option(0.1, false, None))?;
        let m = c.input("m", &market(min_vol))?;
        let d = delta(f, &o, &m);
        let s = rel::slope(&mut |x| price(f, &o, &Market { spot: x, ..m }).map_err(Stop::Fail), m.spot, 1.0, 1000.0)?;
        ensure(Tol::abs(1e-3).eq(d, s), || format!("delta {d} but the price's slope is {s}"))
    })
}

fn all(f: Fault) -> [(&'static str, Verdict); 4] {
    [("spot", spot(f)), ("scaling", scaling(f)), ("butterfly", butterfly(f)), ("delta", delta_law(f, 0.01))]
}

#[test]
fn the_correct_pricer_passes_every_law() {
    for (name, v) in all(Fault::None) {
        assert_eq!(v.status, Status::Holds, "{name}:\n{v}");
    }
}

/// The spec's own `delta` law is wrong at zero volatility: the price is then the discounted
/// payoff, which has a kink at the money, so no delta equals its slope there. The runtime
/// finds the plainest such case.
#[test]
fn the_delta_law_as_written_fails_at_zero_volatility() {
    let v = delta_law(Fault::None, 0.0);
    assert_eq!(v.status, Status::Violated, "{v}");
    let ce = v.counterexample.unwrap();
    assert!(ce.inputs[1].1.contains("vol: 0.0"), "{ce:?}");
}

#[test]
fn each_planted_fault_is_caught_by_its_law() {
    let cases = [
        (Fault::PutForCall, "spot"),
        (Fault::NoDiscount, "delta"),
        (Fault::DeltaFromD2, "delta"),
        (Fault::FlatFee, "scaling"),
    ];
    for (fault, law) in cases {
        let verdicts = all(fault);
        let (_, v) = verdicts.iter().find(|(n, _)| *n == law).unwrap();
        assert_eq!(v.status, Status::Violated, "{fault:?} not caught by {law}:\n{v}");
        eprintln!("{fault:?}:\n{v}\n");
    }
}
