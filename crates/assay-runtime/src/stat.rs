//! The formula checks (reference §9): `reference(op, at: {…}[, stderr: k, seeds: n])` and
//! `converges(param, order: p, over: […][, tol: t])`.
//!
//! - `reference` without `stderr`: the subject and the reference agree within the tolerance.
//! - `reference` with `stderr: k, seeds: n`: the subject runs once per seed; the mean of the
//!   `n` estimates must lie within `k` standard errors (`s / √n`) of the reference, or within
//!   the tolerance. A case outside `k` is a **soft failure**: some are expected by chance (with
//!   Student's t on `n - 1` degrees of freedom), so the entry fails only when more cases are
//!   outside than a binomial bound allows at one in a million, or when one case is so far out
//!   that it is improbable even once across every case of the entry.
//! - `converges`: the error against the reference at each value of `param`, made monotone
//!   (its envelope), is fitted on log–log axes; the observed order is minus the slope. The
//!   entry fails when more than half its cases are slower than `p - t` (`t` defaults to 0.2).
//!   For a seeded subject the error is the root mean square over seeds, so both bias and
//!   spread count. Errors at rounding level carry no information; a case with fewer than three
//!   informative points is inconclusive.
//! - Outcomes are compared first ([`outcomes`]): a subject and reference that both return the
//!   same `Err` agree; one `Err` alone fails the case.
//! - A case whose seeds all give the same estimate is inconclusive: its standard error is 0.
//!
//! Seeds are fixed per entry ([`seeds`]), never drawn from the case's choices, so shrinking
//! can't go looking for lucky seeds.

use crate::check::{fail, Case, SoftLimit, Stop};
use crate::source::Rng;
use crate::tol::Tol;

/// The family-wise false-alarm rate for statistical verdicts.
pub const ALPHA: f64 = 1e-6;

/// `n` seeds for a stochastic subject, fixed by the entry's seed.
pub fn seeds(entry_seed: u64, n: usize) -> Vec<u64> {
    let mut r = Rng::new(entry_seed ^ 0x5EED_5EED_5EED_5EED);
    (0..n).map(|_| r.next_u64()).collect()
}

/// Mean and sample standard deviation (scaled Welford's algorithm, avoiding overflow on
/// large magnitudes).
pub fn mean_sd(xs: &[f64]) -> (f64, f64) {
    if xs.is_empty() {
        return (f64::NAN, 0.0);
    }
    if xs.iter().any(|x| !x.is_finite()) {
        let mean = xs.iter().sum::<f64>() / xs.len() as f64;
        return (mean, f64::NAN);
    }
    let max_abs = xs.iter().fold(0.0f64, |m, &x| m.max(x.abs()));
    if max_abs == 0.0 {
        return (0.0, 0.0);
    }
    let mut mean_s = 0.0f64;
    let mut m2 = 0.0f64;
    for (i, &x) in xs.iter().enumerate() {
        let y = x / max_abs;
        let delta = y - mean_s;
        mean_s += delta / (i + 1) as f64;
        let delta2 = y - mean_s;
        m2 += delta * delta2;
    }
    let mean = mean_s * max_abs;
    if xs.len() < 2 {
        return (mean, 0.0);
    }
    let sd = (m2 / (xs.len() - 1) as f64).sqrt() * max_abs;
    (mean, sd)
}

/// Compares the outcomes of the subject and the reference before their values: both `Ok`
/// gives the two values; both `Err` with the same error agrees (`None`: nothing more to
/// compare); anything else fails the case.
pub fn outcomes<T, E: PartialEq + std::fmt::Debug>(
    subject: Result<T, E>,
    reference: Result<T, E>,
) -> Result<Option<(T, T)>, Stop> {
    match (subject, reference) {
        (Ok(s), Ok(r)) => Ok(Some((s, r))),
        (Err(a), Err(b)) if a == b => Ok(None),
        (Err(a), Err(b)) => Err(fail(format!("the subject returned Err({a:?}) but the reference Err({b:?})"))),
        (Err(a), Ok(_)) => Err(fail(format!("the subject returned Err({a:?}) but the reference succeeded"))),
        (Ok(_), Err(b)) => Err(fail(format!("the subject succeeded but the reference returned Err({b:?})"))),
    }
}

/// `reference(…)` without `stderr`.
pub fn reference(subject: f64, reference: f64, tol: &Tol) -> Result<(), Stop> {
    if tol.close(subject, reference) {
        return Ok(());
    }
    Err(fail(format!(
        "the subject gives {subject:?} but the reference gives {reference:?} ({})",
        tol.explain(subject, reference)
    )))
}

/// `reference(…, stderr: k, seeds: n)`: `estimates` holds one result per seed.
pub fn reference_stderr(case: &mut Case, estimates: &[f64], reference: f64, k: f64, tol: &Tol) -> Result<(), Stop> {
    if !reference.is_finite() {
        return Err(fail(format!("the reference isn't finite: {reference:?}")));
    }
    let n = estimates.len();
    let (mean, sd) = mean_sd(estimates);
    if !mean.is_finite() || !sd.is_finite() {
        return Err(fail(format!("the estimates aren't finite: mean {mean:?}, sd {sd:?}")));
    }
    let se = sd / (n as f64).sqrt();
    if se == 0.0 || estimates.iter().all(|x| *x == estimates[0]) {
        // Every seed gave the same estimate, so there is no spread to judge the distance
        // by. Only an answer that is right to rounding passes (nothing was random, as at
        // zero volatility). Landing inside the entry's own tolerance isn't enough: a subject
        // that ignores its seed would pass wherever the values are small. Those cases are
        // inconclusive, and an entry whose seeds never disagree is vacuous.
        if Tol::rel(1e-9).with_abs(1e-12).close(mean, reference) {
            return Ok(());
        }
        case.set_spread(false);
        return Err(Stop::Inconclusive);
    }
    case.set_spread(true);
    if tol.close(mean, reference) {
        return Ok(());
    }
    let off = (mean - reference).abs();
    let t = off / se;
    if t <= k {
        return Ok(());
    }
    let nu = (n - 1).max(1) as f64;
    let p = t_two_sided(t, nu);
    let cases = case.planned_cases().max(1);
    let msg = format!(
        "the mean of {n} seeds is {mean:?}, {t:.2} standard errors (se {se:e}) from the reference {reference:?}; allowed {k}"
    );
    if p < ALPHA / cases as f64 {
        return Err(fail(format!("{msg}, and p = {p:.1e} is improbable even once in {cases} cases")));
    }
    let limit = outlier_limit(t_two_sided(k, nu), cases);
    case.soft_fail(t, SoftLimit::Count(limit), msg);
    Ok(())
}

/// How many of `cases` cases may fall outside a bound each one exceeds with probability `p`
/// before chance is no longer a credible explanation (at [`ALPHA`]).
pub fn outlier_limit(p: f64, cases: u32) -> u32 {
    let mut tail = 1.0; // P(X >= m)
    for m in 0..=cases {
        if tail < ALPHA {
            return m.saturating_sub(1);
        }
        tail -= binom_pmf(m, cases, p);
    }
    cases
}

fn binom_pmf(m: u32, n: u32, p: f64) -> f64 {
    if p <= 0.0 {
        return if m == 0 { 1.0 } else { 0.0 };
    }
    if p >= 1.0 {
        return if m == n { 1.0 } else { 0.0 };
    }
    let (m, n) = (m as f64, n as f64);
    (ln_gamma(n + 1.0) - ln_gamma(m + 1.0) - ln_gamma(n - m + 1.0) + m * p.ln() + (n - m) * (1.0 - p).ln()).exp()
}

/// The observed order of convergence: minus the least-squares slope of `ln error` against
/// `ln param`, over the points whose error is above `floor`. `None` with fewer than three.
pub fn observed_order(params: &[f64], errors: &[f64], floor: f64) -> Option<f64> {
    let pts: Vec<(f64, f64)> = params
        .iter()
        .zip(errors)
        .filter(|(p, e)| **p > 0.0 && e.is_finite() && **e > floor)
        .map(|(p, e)| (p.ln(), e.ln()))
        .collect();
    if pts.len() < 3 {
        return None;
    }
    let n = pts.len() as f64;
    let (mx, my) = (pts.iter().map(|p| p.0).sum::<f64>() / n, pts.iter().map(|p| p.1).sum::<f64>() / n);
    let sxx: f64 = pts.iter().map(|p| (p.0 - mx).powi(2)).sum();
    if sxx == 0.0 || !sxx.is_finite() {
        return None;
    }
    let sxy: f64 = pts.iter().map(|p| (p.0 - mx) * (p.1 - my)).sum();
    let slope = -sxy / sxx;
    slope.is_finite().then_some(slope)
}

/// `converges(param, order: p, over: …, tol: t)`. `errors[i]` is the error at `params[i]`
/// (for a seeded subject, the root mean square over seeds). `scale` is the size of the
/// values compared, for the rounding floor.
///
/// Errors of real methods oscillate (a binomial tree's depends on where the strike falls
/// between nodes), so the case fits the **envelope**: at each point, the largest error at that
/// parameter or beyond, which is the bound `C · param^-p` the order describes. Even so, one
/// case's fit is noisy, so a case slower than `p - t` is a soft miss, and the entry fails
/// when more than half its cases miss: when the median order is too low.
pub fn converges(
    case: &mut Case,
    params: &[f64],
    errors: &[f64],
    order: f64,
    tol: Option<f64>,
    scale: f64,
) -> Result<(), Stop> {
    if params.len() != errors.len() {
        return Err(fail(format!("converges: {} parameter values but {} errors", params.len(), errors.len())));
    }
    if let Some(e) = errors.iter().find(|e| !e.is_finite()) {
        return Err(fail(format!("an error isn't finite: {e:?}")));
    }
    let scale = if scale.is_finite() { scale.abs().max(1.0) } else { 1.0 };
    let floor = 1e-12 * scale;
    let t = tol.unwrap_or(0.2);
    let mut envelope = errors.to_vec();
    for i in (0..envelope.len().saturating_sub(1)).rev() {
        envelope[i] = envelope[i].max(envelope[i + 1]);
    }
    match observed_order(params, &envelope, floor) {
        None => Err(Stop::Inconclusive),
        Some(q) if q >= order - t => Ok(()),
        Some(q) => {
            let pts = params.iter().zip(errors).map(|(p, e)| format!("{p}: {e:.3e}")).collect::<Vec<_>>().join(", ");
            case.soft_fail(
                order - t - q,
                SoftLimit::Fraction(0.5),
                format!("observed order {q:.3} < {order} - {t}: errors {pts}"),
            );
            Ok(())
        }
    }
}

/// Root mean square of `xs - reference`.
pub fn rms_error(xs: &[f64], reference: f64) -> f64 {
    (xs.iter().map(|x| (x - reference).powi(2)).sum::<f64>() / xs.len() as f64).sqrt()
}

// ---------------------------------------------------------------- distributions

/// `ln Γ(x)` for `x > 0` (Lanczos, g = 7, n = 9).
pub fn ln_gamma(x: f64) -> f64 {
    const G: [f64; 9] = [
        0.999_999_999_999_809_9,
        676.520_368_121_885_1,
        -1_259.139_216_722_402_8,
        771.323_428_777_653_1,
        -176.615_029_162_140_6,
        12.507_343_278_686_905,
        -0.138_571_095_265_720_12,
        9.984_369_578_019_572e-6,
        1.505_632_735_149_311_6e-7,
    ];
    if x < 0.5 {
        let pi = std::f64::consts::PI;
        return (pi / (pi * x).sin()).ln() - ln_gamma(1.0 - x);
    }
    let x = x - 1.0;
    let mut a = G[0];
    let t = x + 7.5;
    for (i, g) in G.iter().enumerate().skip(1) {
        a += g / (x + i as f64);
    }
    0.5 * (2.0 * std::f64::consts::PI).ln() + (x + 0.5) * t.ln() - t + a.ln()
}

/// The regularised incomplete beta function `I_x(a, b)` (continued fraction).
pub fn inc_beta(x: f64, a: f64, b: f64) -> f64 {
    if x <= 0.0 {
        return 0.0;
    }
    if x >= 1.0 {
        return 1.0;
    }
    let front = (ln_gamma(a + b) - ln_gamma(a) - ln_gamma(b) + a * x.ln() + b * (1.0 - x).ln()).exp();
    if x < (a + 1.0) / (a + b + 2.0) {
        front * beta_cf(x, a, b) / a
    } else {
        1.0 - front * beta_cf(1.0 - x, b, a) / b
    }
}

fn beta_cf(x: f64, a: f64, b: f64) -> f64 {
    const TINY: f64 = 1e-300;
    let (qab, qap, qam) = (a + b, a + 1.0, a - 1.0);
    let mut c = 1.0;
    let mut d = 1.0 - qab * x / qap;
    if d.abs() < TINY {
        d = TINY;
    }
    d = 1.0 / d;
    let mut h = d;
    for m in 1..300 {
        let m = m as f64;
        let m2 = 2.0 * m;
        let aa = m * (b - m) * x / ((qam + m2) * (a + m2));
        d = 1.0 + aa * d;
        d = if d.abs() < TINY { TINY } else { d };
        c = 1.0 + aa / c;
        c = if c.abs() < TINY { TINY } else { c };
        d = 1.0 / d;
        h *= d * c;
        let aa = -(a + m) * (qab + m) * x / ((a + m2) * (qap + m2));
        d = 1.0 + aa * d;
        d = if d.abs() < TINY { TINY } else { d };
        c = 1.0 + aa / c;
        c = if c.abs() < TINY { TINY } else { c };
        d = 1.0 / d;
        let del = d * c;
        h *= del;
        if (del - 1.0).abs() < 1e-15 {
            break;
        }
    }
    h
}

/// `P(|T| > t)` for Student's t with `nu` degrees of freedom.
pub fn t_two_sided(t: f64, nu: f64) -> f64 {
    inc_beta(nu / (nu + t * t), nu / 2.0, 0.5)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distributions() {
        assert!((ln_gamma(5.0) - 24f64.ln()).abs() < 1e-12);
        assert!((ln_gamma(0.5) - std::f64::consts::PI.sqrt().ln()).abs() < 1e-12);
        // Known two-sided t tail values.
        assert!((t_two_sided(2.0, 1e9) - 0.0455).abs() < 1e-4, "{}", t_two_sided(2.0, 1e9));
        assert!((t_two_sided(3.0, 31.0) - 0.00527).abs() < 2e-4, "{}", t_two_sided(3.0, 31.0));
        assert!((t_two_sided(2.228, 10.0) - 0.05).abs() < 1e-3);
    }

    #[test]
    fn outlier_limits() {
        // p = 0.5% over 256 cases: about 1.3 expected, a handful allowed.
        let m = outlier_limit(0.005, 256);
        assert!((5..=12).contains(&m), "{m}");
        assert_eq!(outlier_limit(0.0, 256), 0);
    }

    #[test]
    fn orders() {
        let ps = [50.0, 100.0, 200.0, 400.0];
        let first: Vec<f64> = ps.iter().map(|p| 3.0 / p).collect();
        assert!((observed_order(&ps, &first, 0.0).unwrap() - 1.0).abs() < 1e-12);
        // A lucky small error mid-way makes the raw fit meaningless; the envelope (the largest
        // error at that parameter or beyond) is steadier.
        let raw = observed_order(&ps, &[1e-2, 1e-4, 5e-3, 2.5e-3], 0.0).unwrap();
        let env = observed_order(&ps, &[1e-2, 5e-3, 5e-3, 2.5e-3], 0.0).unwrap();
        assert!(raw < 0.3 && env > 0.5, "{raw} {env}");
        // Identical params give sxx == 0 -> None instead of NaN.
        assert_eq!(observed_order(&[100.0, 100.0, 100.0], &[1e-2, 5e-3, 2e-3], 0.0), None);
    }

    #[test]
    fn mean_sd_handles_large_values_without_overflow() {
        let (mean, sd) = mean_sd(&[1e200, 2e200, 3e200]);
        assert!((mean - 2e200).abs() / 2e200 < 1e-12, "{mean}");
        assert!((sd - 1e200).abs() / 1e200 < 1e-12, "{sd}");
        assert!(mean.is_finite() && sd.is_finite());
    }
}
