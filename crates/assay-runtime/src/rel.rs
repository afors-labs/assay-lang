//! The relational law forms, as the IR gives them: functions of the one input they vary.
//!
//! - `increasing(f, along x)`: for the case's `x` and a second value `y` drawn from `x`'s own
//!   generator, `x < y` implies `f(x) <= f(y)` (tolerance as slack). `decreasing` mirrors it.
//! - `convex(f, along x)`: at the midpoint `m` of `x` and `y`, `f(m) <= (f(x) + f(y)) / 2`.
//!   `concave` mirrors it.
//! - `homogeneous(f, x, y, …)`: scaling every listed input by a drawn `k > 0` scales the
//!   result by `k`: `f(k) == k · f(1)`.
//! - `slope(f, x)`: a central difference with step `cbrt(ε) · max(|x|, 1)`, one-sided at a
//!   bound of `x`'s range.
//!
//! `f` returns `Err(Stop)` when the subject fails, which fails or abandons the case as usual.

use crate::check::{fail, Stop};
use crate::tol::Tol;

pub type F<'a> = dyn FnMut(f64) -> Result<f64, Stop> + 'a;

fn ordered(x: f64, y: f64) -> (f64, f64) {
    if x <= y {
        (x, y)
    } else {
        (y, x)
    }
}

pub fn increasing(f: &mut F, x: f64, y: f64, tol: &Tol) -> Result<(), Stop> {
    monotone(f, x, y, tol, true)
}

pub fn decreasing(f: &mut F, x: f64, y: f64, tol: &Tol) -> Result<(), Stop> {
    monotone(f, x, y, tol, false)
}

fn monotone(f: &mut F, x: f64, y: f64, tol: &Tol, up: bool) -> Result<(), Stop> {
    if x == y {
        return Ok(());
    }
    let (a, b) = ordered(x, y);
    let (fa, fb) = (f(a)?, f(b)?);
    let ok = if up { tol.le(fa, fb) } else { tol.ge(fa, fb) };
    if ok {
        return Ok(());
    }
    let word = if up { "increasing" } else { "decreasing" };
    Err(fail(format!("not {word}: f({a:?}) = {fa:?} but f({b:?}) = {fb:?} ({})", tol.explain(fa, fb))))
}

pub fn convex(f: &mut F, x: f64, y: f64, tol: &Tol) -> Result<(), Stop> {
    curvature(f, x, y, tol, true)
}

pub fn concave(f: &mut F, x: f64, y: f64, tol: &Tol) -> Result<(), Stop> {
    curvature(f, x, y, tol, false)
}

fn curvature(f: &mut F, x: f64, y: f64, tol: &Tol, convex: bool) -> Result<(), Stop> {
    let (a, b) = ordered(x, y);
    let m = a / 2.0 + b / 2.0;
    if m <= a || m >= b {
        return Ok(()); // no point strictly between
    }
    let (fa, fm, fb) = (f(a)?, f(m)?, f(b)?);
    let chord = fa / 2.0 + fb / 2.0;
    let ok = if convex { tol.le(fm, chord) } else { tol.ge(fm, chord) };
    if ok {
        return Ok(());
    }
    let word = if convex { "convex" } else { "concave" };
    Err(fail(format!(
        "not {word}: f({a:?}) = {fa:?}, f({m:?}) = {fm:?}, f({b:?}) = {fb:?}; the chord's midpoint is {chord:?} ({})",
        tol.explain(fm, chord)
    )))
}

/// `f(k)` evaluates the expression with every listed input scaled by `k`.
pub fn homogeneous(f: &mut F, k: f64, tol: &Tol) -> Result<(), Stop> {
    let (f1, fk) = (f(1.0)?, f(k)?);
    if tol.eq(fk, k * f1) {
        return Ok(());
    }
    Err(fail(format!(
        "not homogeneous: scaling the inputs by {k:?} gives {fk:?}, not {k:?} × {f1:?} = {:?} ({})",
        k * f1,
        tol.explain(fk, k * f1)
    )))
}

/// The derivative of `f` at `x`, which lies in `lo..=hi`.
pub fn slope(f: &mut F, x: f64, lo: f64, hi: f64) -> Result<f64, Stop> {
    let h = f64::EPSILON.cbrt() * x.abs().max(1.0);
    let (a, b) = match (x - h >= lo, x + h <= hi) {
        (true, true) => (x - h, x + h),
        (false, true) => (x, x + h),
        (true, false) => (x - h, x),
        (false, false) => return Err(Stop::Reject),
    };
    Ok((f(b)? - f(a)?) / (b - a))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forms() {
        let t = Tol::rel(1e-9).with_abs(1e-12);
        assert!(increasing(&mut |x| Ok(x * x * x), -2.0, 3.0, &t).is_ok());
        assert!(increasing(&mut |x| Ok(x * x), -2.0, 1.0, &t).is_err());
        assert!(decreasing(&mut |x| Ok(-x), 1.0, 2.0, &t).is_ok());
        assert!(convex(&mut |x| Ok(x * x), -1.0, 3.0, &t).is_ok());
        assert!(convex(&mut |x| Ok(x.sqrt()), 1.0, 9.0, &t).is_err());
        assert!(concave(&mut |x| Ok(x.sqrt()), 1.0, 9.0, &t).is_ok());
        assert!(homogeneous(&mut |k| Ok(3.0 * k), 7.5, &t).is_ok());
        assert!(homogeneous(&mut |k| Ok(3.0 * k + 1.0), 7.5, &t).is_err());
        let d = slope(&mut |x| Ok(x * x), 3.0, f64::MIN, f64::MAX).unwrap();
        assert!((d - 6.0).abs() < 1e-6, "{d}");
        let d = slope(&mut |x| Ok(x * x), 0.0, 0.0, 10.0).unwrap(); // one-sided at the bound
        assert!(d.abs() < 1e-4, "{d}");
    }
}
