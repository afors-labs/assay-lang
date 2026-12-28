//! Tolerances (reference §8.2): `abs`, `rel`, `ulps` and `exact`. A comparison passes if any
//! stated mode passes; for `<`, `<=`, `>`, `>=` the tolerance is slack in the permissive
//! direction. No mode at all means exact.

use crate::dec::Dec;

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
pub struct Tol {
    pub abs: Option<f64>,
    pub rel: Option<f64>,
    pub ulps: Option<u64>,
    /// Bitwise equality, stated explicitly.
    pub exact: bool,
    /// `abs` for `decimal` comparisons (currency rounding).
    pub dec_abs: Option<Dec>,
}

impl Tol {
    pub fn exact() -> Tol {
        Tol { exact: true, ..Tol::default() }
    }
    pub fn abs(x: f64) -> Tol {
        Tol { abs: Some(x), ..Tol::default() }
    }
    pub fn rel(x: f64) -> Tol {
        Tol { rel: Some(x), ..Tol::default() }
    }
    pub fn ulps(n: u64) -> Tol {
        Tol { ulps: Some(n), ..Tol::default() }
    }
    pub fn with_abs(mut self, x: f64) -> Tol {
        self.abs = Some(x);
        self
    }
    pub fn with_rel(mut self, x: f64) -> Tol {
        self.rel = Some(x);
        self
    }
    pub fn with_ulps(mut self, n: u64) -> Tol {
        self.ulps = Some(n);
        self
    }
    pub fn dec(x: Dec) -> Tol {
        Tol { dec_abs: Some(x), ..Tol::default() }
    }

    /// `a` and `b` are equal within the tolerance.
    pub fn close(&self, a: f64, b: f64) -> bool {
        if a.is_nan() || b.is_nan() {
            return false;
        }
        if a.to_bits() == b.to_bits() {
            return true;
        }
        if self.exact {
            return false;
        }
        if a.is_infinite() || b.is_infinite() {
            return a == b;
        }
        let d = (a - b).abs();
        self.abs.is_some_and(|t| d <= t)
            || self.rel.is_some_and(|t| d <= t * a.abs().max(b.abs()))
            || self.ulps.is_some_and(|n| ulps_between(a, b) <= n)
            || (self.abs.is_none() && self.rel.is_none() && self.ulps.is_none() && a == b)
    }

    /// Whether any non-zero tolerance slack is enabled.
    pub fn has_slack(&self) -> bool {
        !self.exact
            && (self.abs.is_some_and(|t| t > 0.0)
                || self.rel.is_some_and(|t| t > 0.0)
                || self.ulps.is_some_and(|n| n > 0))
    }

    pub fn eq(&self, a: f64, b: f64) -> bool {
        self.close(a, b)
    }
    pub fn ne(&self, a: f64, b: f64) -> bool {
        !self.close(a, b)
    }
    pub fn le(&self, a: f64, b: f64) -> bool {
        a <= b || self.close(a, b)
    }
    pub fn lt(&self, a: f64, b: f64) -> bool {
        a < b || (self.has_slack() && self.close(a, b))
    }
    pub fn ge(&self, a: f64, b: f64) -> bool {
        self.le(b, a)
    }
    pub fn gt(&self, a: f64, b: f64) -> bool {
        self.lt(b, a)
    }

    pub fn dec_close(&self, a: Dec, b: Dec) -> bool {
        match (self.dec_abs, a.checked_sub(b)) {
            (_, _) if a == b => true,
            (Some(t), Some(d)) => d.units.checked_abs().is_some_and(|u| Dec::new(u, d.scale) <= t),
            _ => false,
        }
    }

    /// Why `a op b` failed, for the report: the difference against each stated mode.
    pub fn explain(&self, a: f64, b: f64) -> String {
        let d = (a - b).abs();
        let mut parts = vec![format!("differ by {d:e}")];
        if let Some(t) = self.abs {
            parts.push(format!("abs {t:e}"));
        }
        if let Some(t) = self.rel {
            parts.push(format!("rel {:e} > {t:e}", d / a.abs().max(b.abs())));
        }
        if let Some(n) = self.ulps {
            parts.push(format!("{} ulps > {n}", ulps_between(a, b)));
        }
        if self.exact || parts.len() == 1 {
            parts.push("exact".into());
        }
        parts.join(", ")
    }
}

/// How many representable `f64`s lie between `a` and `b` (0 when equal, `u64::MAX` for NaN).
pub fn ulps_between(a: f64, b: f64) -> u64 {
    if a.is_nan() || b.is_nan() {
        return u64::MAX;
    }
    // Map the bit patterns onto a line where adjacent floats are adjacent integers.
    fn key(x: f64) -> i128 {
        let b = x.to_bits() as i64;
        (if b < 0 { i64::MIN - b } else { b }) as i128
    }
    (key(a) - key(b)).unsigned_abs().min(u64::MAX as u128) as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes() {
        let t = Tol::rel(1e-9).with_abs(1e-12);
        assert!(t.eq(1.0, 1.0 + 1e-10));
        assert!(!t.eq(1.0, 1.0 + 1e-8));
        assert!(t.eq(0.0, 1e-13)); // abs carries near zero
        assert!(Tol::ulps(1).eq(1.0, 1.0f64.next_up()));
        assert!(!Tol::ulps(1).eq(1.0, 1.0f64.next_up().next_up()));
        assert_eq!(ulps_between(-0.0, 0.0), 0);
        assert_eq!(ulps_between(f64::from_bits(1), -f64::from_bits(1)), 2);
        assert!(!Tol::exact().eq(0.1 + 0.2, 0.3));
        assert!(!Tol::abs(1.0).eq(f64::NAN, f64::NAN));
        assert!(Tol::default().eq(2.0, 2.0));
    }

    #[test]
    fn slack_is_in_the_permissive_direction() {
        let t = Tol::abs(1e-6);
        assert!(t.has_slack());
        assert!(t.le(1.0 + 1e-7, 1.0));
        assert!(!t.le(1.0 + 1e-5, 1.0));
        assert!(t.lt(1.0, 1.0));
        assert!(t.ge(1.0 - 1e-7, 1.0));
    }

    #[test]
    fn strict_inequalities_without_slack() {
        for t in [Tol::exact(), Tol::default(), Tol::abs(0.0), Tol::rel(0.0), Tol::ulps(0)] {
            assert!(!t.has_slack(), "{t:?}");
            assert!(!t.lt(1.0, 1.0), "{t:?}");
            assert!(!t.gt(1.0, 1.0), "{t:?}");
            assert!(t.lt(0.9, 1.0), "{t:?}");
            assert!(t.gt(1.1, 1.0), "{t:?}");
            assert!(t.le(1.0, 1.0), "{t:?}");
            assert!(t.ge(1.0, 1.0), "{t:?}");
        }
        // Explicit `exact` overrides any slack fields.
        let mut ex = Tol::abs(1e-3);
        ex.exact = true;
        assert!(!ex.has_slack());
        assert!(!ex.lt(1.0, 1.0));
    }

    #[test]
    fn decimals() {
        let t = Tol::dec(Dec::parse("0.01").unwrap());
        assert!(t.dec_close(Dec::parse("1.005").unwrap(), Dec::parse("1.00").unwrap()));
        assert!(!t.dec_close(Dec::parse("1.02").unwrap(), Dec::parse("1.00").unwrap()));
        assert!(Tol::default().dec_close(Dec::parse("1.0").unwrap(), Dec::parse("1.00").unwrap()));
    }
}
