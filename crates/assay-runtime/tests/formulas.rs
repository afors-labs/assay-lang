//! The pricing example's formula checks, written as the Rust emitter will write them,
//! against a binomial tree and a Monte Carlo pricer with Black–Scholes as the reference:
//!
//! ```text
//! formula Binomial.price {
//!     matches_closed_form: reference(BlackScholes.price, at: { steps: 2000 }) tol rel(5e-3), abs(2e-3)
//!     first_order: converges(steps, order: 1, over: [50, 100, 200, 400, 800, 1600])
//!         where market.vol >= 0.05 && option.expiry >= 0.1
//! }
//! formula MonteCarlo.price {
//!     within_3_stderr: reference(BlackScholes.price, at: { paths: 20_000 }, stderr: 3, seeds: 32)
//!         where market.vol * sqrt(option.expiry) <= 1.0
//!         tol abs(1e-3)
//!     half_order: converges(paths, order: 0.5, over: [1_000, 4_000, 16_000, 64_000])
//! }
//! ```
//!
//! Debug builds are slow for 2000-step trees, so these run fewer cases than the default 256.

mod common;

use assay_runtime::source::Rng;
use assay_runtime::tol::Tol;
use assay_runtime::{assume, check, stat, Config, Status, Verdict};
use common::*;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Fault {
    None,
    /// Binomial: forgets to discount each step.
    TreeNoDiscount,
    /// Binomial: up factor e^(σ·dt) instead of e^(σ·√dt).
    TreeWrongUp,
    /// Monte Carlo: drift r - σ² instead of r - σ²/2.
    McWrongDrift,
    /// Monte Carlo: ignores its seed.
    McIgnoresSeed,
}

/// A Cox–Ross–Rubinstein tree.
fn binomial(f: Fault, steps: u32, o: &OptionSpec, m: &Market) -> Result<f64, Expired> {
    if o.expiry <= 0.0 {
        return Err(Expired);
    }
    let n = steps as usize;
    let dt = o.expiry / steps as f64;
    if m.vol * dt.sqrt() == 0.0 {
        return black_scholes(o, m); // no volatility: the discounted payoff
    }
    let u = if f == Fault::TreeWrongUp { (m.vol * dt).exp() } else { (m.vol * dt.sqrt()).exp() };
    let d = 1.0 / u;
    if u == d {
        return black_scholes(o, m); // σ√dt so small that the tree doesn't branch
    }
    let p = ((m.rate * dt).exp() - d) / (u - d);
    let disc = if f == Fault::TreeNoDiscount { 1.0 } else { (-m.rate * dt).exp() };
    let payoff = |s: f64| match o.right {
        Right::Call => (s - o.strike).max(0.0),
        Right::Put => (o.strike - s).max(0.0),
    };
    let mut v: Vec<f64> = (0..=n).map(|j| payoff(m.spot * u.powi(j as i32) * d.powi((n - j) as i32))).collect();
    for i in (0..n).rev() {
        for j in 0..=i {
            v[j] = disc * (p * v[j + 1] + (1.0 - p) * v[j]);
        }
    }
    Ok(v[0])
}

fn normal(r: &mut Rng) -> f64 {
    let u1 = (r.next_u64() >> 11) as f64 / (1u64 << 53) as f64;
    let u2 = (r.next_u64() >> 11) as f64 / (1u64 << 53) as f64;
    (-2.0 * (1.0 - u1).ln()).sqrt() * (2.0 * std::f64::consts::PI * u2).cos()
}

fn monte_carlo(f: Fault, paths: u32, seed: u64, o: &OptionSpec, m: &Market) -> Result<f64, Expired> {
    if o.expiry <= 0.0 {
        return Err(Expired);
    }
    let mut r = Rng::new(if f == Fault::McIgnoresSeed { 42 } else { seed });
    let half = if f == Fault::McWrongDrift { 1.0 } else { 0.5 };
    let drift = (m.rate - half * m.vol * m.vol) * o.expiry;
    let sd = m.vol * o.expiry.sqrt();
    let mut sum = 0.0;
    for _ in 0..paths {
        let s = m.spot * (drift + sd * normal(&mut r)).exp();
        sum += match o.right {
            Right::Call => (s - o.strike).max(0.0),
            Right::Put => (o.strike - s).max(0.0),
        };
    }
    Ok((-m.rate * o.expiry).exp() * sum / paths as f64)
}

// ---------------------------------------------------------------- what the emitter writes

fn cfg(entry: &str, cases: u32) -> Config {
    let mut c = Config::gate("examples::pricing::options", entry, "rust");
    c.cases = cases;
    c
}

fn matches_closed_form(f: Fault) -> Verdict {
    let tol = Tol::rel(5e-3).with_abs(2e-3);
    check("matches_closed_form", &cfg("matches_closed_form", 24), |c| {
        let o = c.input("option", &option(0.0, false, None))?;
        let m = c.input("market", &market(0.0))?;
        match stat::outcomes(binomial(f, 2000, &o, &m), black_scholes(&o, &m))? {
            Some((s, r)) => stat::reference(s, r, &tol),
            None => Ok(()),
        }
    })
}

fn first_order(f: Fault) -> Verdict {
    let over = [50u32, 100, 200, 400, 800, 1600];
    check("first_order", &cfg("first_order", 64), |c| {
        let o = c.input("option", &option(0.1, false, None))?;
        let m = c.input("market", &market(0.05))?;
        let Ok(r) = black_scholes(&o, &m) else { return Err(assay_runtime::Stop::Inconclusive) };
        let mut errors = Vec::new();
        for n in over {
            let v = binomial(f, n, &o, &m).map_err(|e| assay_runtime::fail(format!("Err({e:?}) at steps = {n}")))?;
            errors.push((v - r).abs());
        }
        let params: Vec<f64> = over.iter().map(|n| *n as f64).collect();
        stat::converges(c, &params, &errors, 1.0, None, r)
    })
}

fn within_3_stderr(f: Fault) -> Verdict {
    let tol = Tol::abs(1e-3);
    check("within_3_stderr", &cfg("within_3_stderr", 32), |c| {
        let o = c.input("option", &option(0.0, false, None))?;
        let m = c.input("market", &market(0.0))?;
        assume(m.vol * o.expiry.sqrt() <= 1.0)?;
        let seeds = stat::seeds(c.entry_seed(), 32);
        let runs: Result<Vec<f64>, Expired> = seeds.iter().map(|s| monte_carlo(f, 20_000, *s, &o, &m)).collect();
        match stat::outcomes(runs, black_scholes(&o, &m).map(|r| vec![r]))? {
            Some((est, r)) => stat::reference_stderr(c, &est, r[0], 3.0, &tol),
            None => Ok(()),
        }
    })
}

fn half_order(f: Fault) -> Verdict {
    let over = [1_000u32, 4_000, 16_000, 64_000];
    check("half_order", &cfg("half_order", 32), |c| {
        let o = c.input("option", &option(0.0, false, None))?;
        let m = c.input("market", &market(0.0))?;
        let Ok(r) = black_scholes(&o, &m) else { return Err(assay_runtime::Stop::Inconclusive) };
        let seeds = stat::seeds(c.entry_seed(), 8);
        let mut errors = Vec::new();
        for n in over {
            let runs: Vec<f64> = seeds.iter().map(|s| monte_carlo(f, n, *s, &o, &m).unwrap()).collect();
            errors.push(stat::rms_error(&runs, r));
        }
        let params: Vec<f64> = over.iter().map(|n| *n as f64).collect();
        stat::converges(c, &params, &errors, 0.5, None, r)
    })
}

fn report(name: &str, v: &Verdict) {
    eprintln!(
        "{name}: {:?}, {} cases, {} inconclusive, {} soft misses (limit {:?})",
        v.status, v.cases, v.inconclusive, v.soft_failures, v.soft_limit
    );
}

#[test]
fn the_correct_pricers_pass_their_formulas() {
    for (name, v) in [
        ("matches_closed_form", matches_closed_form(Fault::None)),
        ("first_order", first_order(Fault::None)),
        ("within_3_stderr", within_3_stderr(Fault::None)),
        ("half_order", half_order(Fault::None)),
    ] {
        report(name, &v);
        assert_eq!(v.status, Status::Holds, "{v}");
    }
}

#[test]
fn planted_tree_faults_are_caught() {
    for f in [Fault::TreeNoDiscount, Fault::TreeWrongUp] {
        let (a, b) = (matches_closed_form(f), first_order(f));
        eprintln!("{f:?}:\n{a}\n{b}\n");
        assert_eq!(a.status, Status::Violated, "{f:?}: {a}");
        assert_eq!(b.status, Status::Violated, "{f:?}: {b}");
    }
}

#[test]
fn planted_monte_carlo_faults_are_caught() {
    let v = within_3_stderr(Fault::McWrongDrift);
    eprintln!("{v}\n");
    assert_eq!(v.status, Status::Violated, "{v}");
    let v = half_order(Fault::McWrongDrift);
    eprintln!("{v}\n");
    assert_eq!(v.status, Status::Violated, "{v}");
    // A subject that ignores its seed shows no spread: every case is inconclusive.
    let v = within_3_stderr(Fault::McIgnoresSeed);
    eprintln!("{v}\n");
    assert_eq!(v.status, Status::Vacuous, "{v}");
}
