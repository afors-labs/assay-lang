//! Calendar dates (`date` in a spec): a day count, so they order, subtract and generate
//! exactly. Bindings convert through the ISO text form (`2026-10-03`).

use std::fmt;

/// A day in the proleptic Gregorian calendar, as days since 1970-01-01.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Date {
    pub days: i64,
}

impl Date {
    /// From a year, month (1–12) and day (1–31); `None` if no such day exists.
    pub fn ymd(y: i64, m: u32, d: u32) -> Option<Date> {
        if !(1..=12).contains(&m) || d == 0 || d > days_in_month(y, m) {
            return None;
        }
        // Howard Hinnant's days_from_civil.
        let y = if m <= 2 { y - 1 } else { y };
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let mp = (m as i64 + 9) % 12;
        let doy = (153 * mp + 2) / 5 + d as i64 - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        Some(Date { days: era * 146_097 + doe - 719_468 })
    }

    /// `(year, month, day)`.
    pub fn parts(self) -> (i64, u32, u32) {
        let z = self.days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
        let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
        let y = yoe + era * 400 + i64::from(m <= 2);
        (y, m, d)
    }

    /// Parses `YYYY-MM-DD` (including negative years like `-0001-01-01`).
    pub fn parse(s: &str) -> Option<Date> {
        let s = s.trim();
        let (neg, rest) = match s.strip_prefix('-') {
            Some(r) => (true, r),
            None => (false, s),
        };
        let mut it = rest.split('-');
        let y_str = it.next()?;
        let m_str = it.next()?;
        let d_str = it.next()?;
        if it.next().is_some() || y_str.is_empty() || m_str.is_empty() || d_str.is_empty() {
            return None;
        }
        if !y_str.bytes().all(|b| b.is_ascii_digit())
            || !m_str.bytes().all(|b| b.is_ascii_digit())
            || !d_str.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        let y_abs: i64 = y_str.parse().ok()?;
        let y = if neg { y_abs.checked_neg()? } else { y_abs };
        let m = m_str.parse().ok()?;
        let d = d_str.parse().ok()?;
        Date::ymd(y, m, d)
    }

    pub fn add_days(self, n: i64) -> Date {
        Date { days: self.days + n }
    }
}

pub fn is_leap(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

pub fn days_in_month(y: i64, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap(y) => 29,
        2 => 28,
        _ => 0,
    }
}

/// As its text form on the wire (the driver protocol, verdict records).
impl serde::Serialize for Date {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> serde::Deserialize<'de> for Date {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = <std::borrow::Cow<'de, str>>::deserialize(d)?;
        Date::parse(&s).ok_or_else(|| serde::de::Error::custom(format!("`{s}` isn't a date (YYYY-MM-DD)")))
    }
}

impl fmt::Display for Date {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (y, m, d) = self.parts();
        if y < 0 {
            write!(f, "-{:04}-{m:02}-{d:02}", y.unsigned_abs())
        } else {
            write!(f, "{y:04}-{m:02}-{d:02}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_days_round_trip() {
        assert_eq!(Date::parse("1970-01-01").unwrap().days, 0);
        assert_eq!(Date::parse("2000-03-01").unwrap().days - Date::parse("2000-02-28").unwrap().days, 2);
        assert_eq!(Date::parse("1900-03-01").unwrap().days - Date::parse("1900-02-28").unwrap().days, 1);
        assert!(Date::parse("2023-02-29").is_none());
        for days in -700_000..800_000i64 {
            if days % 997 == 0 {
                let d = Date { days };
                assert_eq!(Date::parse(&d.to_string()), Some(d), "{d}");
            }
        }
        assert_eq!(Date::parse("2026-10-03").unwrap().to_string(), "2026-10-03");
        // Negative years round-trip with sign outside the 4-digit zero-pad.
        let neg = Date::ymd(-1, 1, 1).unwrap();
        assert_eq!(neg.to_string(), "-0001-01-01");
        assert_eq!(Date::parse("-0001-01-01"), Some(neg));
        let neg2 = Date::ymd(-44, 3, 15).unwrap();
        assert_eq!(neg2.to_string(), "-0044-03-15");
        assert_eq!(Date::parse("-0044-03-15"), Some(neg2));
        // Invalid months return 0 days.
        assert_eq!(days_in_month(2024, 0), 0);
        assert_eq!(days_in_month(2024, 13), 0);
        assert!(Date::parse("2024-01-01-extra").is_none());
    }
}
