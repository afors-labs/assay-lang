//! A small exact decimal, for generating and comparing `decimal` values without tying the
//! runtime to one decimal library. Bindings convert through the text form.

use std::cmp::Ordering;
use std::fmt;

/// `units / 10^scale`, exactly.
#[derive(Clone, Copy, Debug)]
pub struct Dec {
    pub units: i128,
    pub scale: u32,
}

impl Dec {
    pub const ZERO: Dec = Dec { units: 0, scale: 0 };

    pub fn new(units: i128, scale: u32) -> Dec {
        Dec { units, scale }
    }

    /// Parses `-12.340`, `5`, `1_000.5`. `None` on anything else or on overflow.
    pub fn parse(s: &str) -> Option<Dec> {
        let owned;
        let s: &str = if s.contains('_') {
            owned = s.chars().filter(|c| *c != '_').collect::<String>();
            &owned
        } else {
            s
        };
        let (neg, body) = match s.strip_prefix('-') {
            Some(b) => (true, b),
            None => (false, s.strip_prefix('+').unwrap_or(s)),
        };
        let (int, frac) = body.split_once('.').unwrap_or((body, ""));
        if int.is_empty() && frac.is_empty() {
            return None;
        }
        if !int.bytes().chain(frac.bytes()).all(|b| b.is_ascii_digit()) {
            return None;
        }
        let scale = u32::try_from(frac.len()).ok()?;
        let mut units: i128 = 0;
        for b in int.bytes().chain(frac.bytes()) {
            let d = (b - b'0') as i128;
            units = units.checked_mul(10)?;
            units = if neg { units.checked_sub(d)? } else { units.checked_add(d)? };
        }
        Some(Dec { units, scale })
    }

    /// The same value with `scale` digits after the point; `None` if it would lose digits
    /// or overflow.
    pub fn rescale(self, scale: u32) -> Option<Dec> {
        match scale.cmp(&self.scale) {
            Ordering::Equal => Some(self),
            Ordering::Greater => {
                let f = 10i128.checked_pow(scale - self.scale)?;
                Some(Dec { units: self.units.checked_mul(f)?, scale })
            }
            Ordering::Less => {
                let f = 10i128.checked_pow(self.scale - scale)?;
                (self.units % f == 0).then_some(Dec { units: self.units / f, scale })
            }
        }
    }

    fn align(a: Dec, b: Dec) -> Option<(i128, i128, u32)> {
        let s = a.scale.max(b.scale);
        Some((a.rescale(s)?.units, b.rescale(s)?.units, s))
    }

    pub fn checked_sub(self, o: Dec) -> Option<Dec> {
        let (a, b, s) = Dec::align(self, o)?;
        Some(Dec { units: a.checked_sub(b)?, scale: s })
    }

    pub fn checked_add(self, o: Dec) -> Option<Dec> {
        let (a, b, s) = Dec::align(self, o)?;
        Some(Dec { units: a.checked_add(b)?, scale: s })
    }

    pub fn abs(self) -> Dec {
        Dec { units: self.units.checked_abs().expect("decimal overflow"), scale: self.scale }
    }

    pub fn to_f64(self) -> f64 {
        if self.units == 0 {
            return 0.0;
        }
        if self.scale <= 308 {
            self.units as f64 / 10f64.powi(self.scale as i32)
        } else if self.scale <= 350 {
            (self.units as f64 / 1e300) / 10f64.powi((self.scale - 300) as i32)
        } else {
            0.0
        }
    }

    fn normalize(self) -> (i128, u32) {
        if self.units == 0 {
            return (0, 0);
        }
        let (mut u, mut s) = (self.units, self.scale);
        while s > 0 && u % 10 == 0 {
            u /= 10;
            s -= 1;
        }
        (u, s)
    }
}

/// Formats `n` into the tail of `buf` and returns the ASCII digit slice.
fn format_u128(mut n: u128, buf: &mut [u8; 40]) -> &[u8] {
    let mut i = buf.len();
    if n == 0 {
        i -= 1;
        buf[i] = b'0';
        return &buf[i..];
    }
    while n > 0 {
        i -= 1;
        buf[i] = b'0' + (n % 10) as u8;
        n /= 10;
    }
    &buf[i..]
}

// Spec arithmetic on decimals is exact; overflow fails the case (a panic, reported as a
// failure by the runner).
impl std::ops::Add for Dec {
    type Output = Dec;
    fn add(self, o: Dec) -> Dec {
        self.checked_add(o).expect("decimal overflow")
    }
}

impl std::ops::Sub for Dec {
    type Output = Dec;
    fn sub(self, o: Dec) -> Dec {
        self.checked_sub(o).expect("decimal overflow")
    }
}

impl std::ops::Neg for Dec {
    type Output = Dec;
    fn neg(self) -> Dec {
        Dec { units: self.units.checked_neg().expect("decimal overflow"), scale: self.scale }
    }
}

impl std::ops::Mul for Dec {
    type Output = Dec;
    // The product of two fixed-point numbers carries both scales.
    #[allow(clippy::suspicious_arithmetic_impl)]
    fn mul(self, o: Dec) -> Dec {
        Dec {
            units: self.units.checked_mul(o.units).expect("decimal overflow"),
            scale: self.scale.checked_add(o.scale).expect("decimal overflow"),
        }
    }
}

impl std::iter::Sum for Dec {
    fn sum<I: Iterator<Item = Dec>>(it: I) -> Dec {
        it.fold(Dec::ZERO, |a, b| a + b)
    }
}

impl std::hash::Hash for Dec {
    fn hash<H: std::hash::Hasher>(&self, h: &mut H) {
        // Equal values hash alike: strip trailing zeros first.
        self.normalize().hash(h);
    }
}

impl PartialEq for Dec {
    fn eq(&self, o: &Dec) -> bool {
        self.cmp(o) == Ordering::Equal
    }
}
impl Eq for Dec {}

impl PartialOrd for Dec {
    fn partial_cmp(&self, o: &Dec) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}

impl Ord for Dec {
    fn cmp(&self, o: &Dec) -> Ordering {
        let (au, as_) = self.normalize();
        let (bu, bs) = o.normalize();
        if let Some((a, b, _)) = Dec::align(Dec::new(au, as_), Dec::new(bu, bs)) {
            return a.cmp(&b);
        }
        // Exact integer + fractional comparison when aligning scales overflows i128.
        let sign = au.signum().cmp(&bu.signum());
        if sign != Ordering::Equal || au == 0 {
            return sign;
        }
        let split = |mag: u128, scale: u32| -> (u128, u128) {
            if scale <= 38 {
                let d = 10u128.pow(scale);
                (mag / d, mag % d)
            } else {
                (0, mag)
            }
        };
        let (ai, af) = split(au.unsigned_abs(), as_);
        let (bi, bf) = split(bu.unsigned_abs(), bs);
        let mag_ord = ai.cmp(&bi).then_with(|| match (af == 0, bf == 0) {
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
            (false, false) => {
                // Neither af nor bf has trailing zeros (since inputs were normalized).
                let (mut abuf, mut bbuf) = ([0u8; 40], [0u8; 40]);
                let ad = format_u128(af, &mut abuf);
                let bd = format_u128(bf, &mut bbuf);
                let exp_a = ad.len() as i64 - as_ as i64;
                let exp_b = bd.len() as i64 - bs as i64;
                exp_a.cmp(&exp_b).then_with(|| ad.cmp(bd))
            }
        });
        if au < 0 {
            mag_ord.reverse()
        } else {
            mag_ord
        }
    }
}

/// As its text form on the wire (the driver protocol, verdict records).
impl serde::Serialize for Dec {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> serde::Deserialize<'de> for Dec {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = <std::borrow::Cow<'de, str>>::deserialize(d)?;
        Dec::parse(&s).ok_or_else(|| serde::de::Error::custom(format!("`{s}` isn't a decimal")))
    }
}

impl fmt::Display for Dec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut buf = [0u8; 40];
        let digits = std::str::from_utf8(format_u128(self.units.unsigned_abs(), &mut buf)).expect("ascii digits");
        let sign = if self.units < 0 { "-" } else { "" };
        let s = self.scale as usize;
        if s == 0 {
            return write!(f, "{sign}{digits}");
        }
        if digits.len() > s {
            let (int, frac) = digits.split_at(digits.len() - s);
            write!(f, "{sign}{int}.{frac}")
        } else {
            write!(f, "{sign}0.")?;
            for _ in 0..(s - digits.len()) {
                f.write_str("0")?;
            }
            f.write_str(digits)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_print_compare() {
        let a = Dec::parse("-12.340").unwrap();
        assert_eq!(a.to_string(), "-12.340");
        assert_eq!(Dec::parse("0.05").unwrap().to_string(), "0.05");
        assert_eq!(a, Dec::parse("-12.34").unwrap());
        assert!(Dec::parse("1.5").unwrap() > Dec::parse("1.49").unwrap());
        assert_eq!(Dec::parse("1_000").unwrap().units, 1000);
        assert!(Dec::parse("1e3").is_none());
        assert_eq!(Dec::parse("0.10").unwrap().rescale(1).unwrap().to_string(), "0.1");
        assert!(Dec::parse("0.15").unwrap().rescale(1).is_none());
        let sum: Dec = ["-23.10", "2500.00", "0.1"].iter().map(|s| Dec::parse(s).unwrap()).sum();
        assert_eq!(sum.to_string(), "2477.00");
        assert_eq!((Dec::parse("1.5").unwrap() * Dec::parse("2").unwrap()).to_string(), "3.0");
        // i128::MIN parses and formats cleanly.
        let min_str = i128::MIN.to_string();
        assert_eq!(Dec::parse(&min_str).unwrap().units, i128::MIN);
        assert_eq!(Dec::new(i128::MIN, 0).to_string(), min_str);
        // Exact comparison when aligning scales overflows i128 (never falls back to f64).
        let a = Dec::new(i128::MAX, 0);
        let b = Dec::new(i128::MAX - 1, 0);
        let c = Dec::new(i128::MAX, 1);
        assert!(a > b);
        assert!(a > c);
        // Distinguish values that collapse to the same f64.
        let x = Dec::new(100_000_000_000_000_000_000_000_000_000_000_000_001, 38);
        let y = Dec::new(1, 0);
        assert!(x > y);
        assert_ne!(x, y);
        // Very large scale comparison & equality with trailing zeros.
        assert_eq!(Dec::new(10, 101), Dec::new(1, 100));
        assert!(Dec::new(1, 100) > Dec::new(1, 101));
        assert!(Dec::new(-1, 100) < Dec::new(-1, 101));
        assert_eq!(Dec::new(0, 1_000_000), Dec::ZERO);
    }
}
