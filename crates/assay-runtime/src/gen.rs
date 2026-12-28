//! Generators: from choices to values, edge cases first, simplest at choice 0.
//!
//! A leaf generator has an edge catalogue, a sampler for the random phase, and a canonical
//! encoding: `decode` turns choices into a value (smaller choices, simpler values) and
//! `encode` gives a value's choices back. Whichever way a value is picked, its canonical
//! choices are recorded, so every case replays and shrinks the same way. The edge phase walks
//! every catalogue in step (case `i` takes each generator's `i`-th edge), and random cases
//! still take an edge one time in eight. The emitter builds generators for records, enums and
//! components out of these with [`from_fn`].

use crate::dec::Dec;
use crate::source::{small_sample, Overrun, Phase, Rng, Source};

/// Something that can draw a value from a [`Source`].
pub trait Gen {
    type Value;
    fn draw(&self, src: &mut Source) -> Result<Self::Value, Overrun>;

    /// Draws with this generator, then applies `f`.
    fn map<U, F: Fn(Self::Value) -> U>(self, f: F) -> Map<Self, F>
    where
        Self: Sized,
    {
        Map { g: self, f }
    }
}

impl<G: Gen + ?Sized> Gen for &G {
    type Value = G::Value;
    fn draw(&self, src: &mut Source) -> Result<G::Value, Overrun> {
        (**self).draw(src)
    }
}

pub struct Map<G, F> {
    g: G,
    f: F,
}

impl<G: Gen, U, F: Fn(G::Value) -> U> Gen for Map<G, F> {
    type Value = U;
    fn draw(&self, src: &mut Source) -> Result<U, Overrun> {
        Ok((self.f)(self.g.draw(src)?))
    }
}

/// A generator written as a function: how records and components are built.
pub struct FromFn<F>(F);

pub fn from_fn<T, F: Fn(&mut Source) -> Result<T, Overrun>>(f: F) -> FromFn<F> {
    FromFn(f)
}

impl<T, F: Fn(&mut Source) -> Result<T, Overrun>> Gen for FromFn<F> {
    type Value = T;
    fn draw(&self, src: &mut Source) -> Result<T, Overrun> {
        (self.0)(src)
    }
}

/// Always the same value: what `given` fixes.
pub struct Just<T: Clone>(pub T);

impl<T: Clone> Gen for Just<T> {
    type Value = T;
    fn draw(&self, _: &mut Source) -> Result<T, Overrun> {
        Ok(self.0.clone())
    }
}

/// Draws a leaf value: replayed with `decode`, taken from `edges` in the edge phase, or
/// sampled (sometimes an edge) at random; then records its canonical choices.
fn leaf<T: Clone>(
    src: &mut Source,
    edges: &[T],
    sample: impl FnOnce(&mut Rng) -> T,
    encode: impl FnOnce(&T, &mut Source) -> Result<(), Overrun>,
    decode: impl FnOnce(&mut Source) -> Result<T, Overrun>,
) -> Result<T, Overrun> {
    let v = match src.phase() {
        Phase::Replay => return decode(src),
        Phase::Edge(_) => match src.edge_index(edges.len()) {
            Some(k) => edges[k].clone(),
            None => return decode(src), // no catalogue: the simplest value
        },
        Phase::Random => match src.pick_edge(edges.len()) {
            Some(k) => edges[k].clone(),
            None => sample(src.rng().expect("random phase")),
        },
    };
    encode(&v, src)?;
    Ok(v)
}

fn push_unique<T: PartialEq>(v: &mut Vec<T>, x: T) {
    if !v.contains(&x) {
        v.push(x);
    }
}

// ---------------------------------------------------------------- bool and variants

pub struct Bool;

impl Gen for Bool {
    type Value = bool;
    fn draw(&self, src: &mut Source) -> Result<bool, Overrun> {
        Ok(src.choose(2, &[0, 1], |r| r.below(2))? == 1)
    }
}

/// A variant index in `0..n`: the edge phase covers every variant, in order.
pub struct Variant(pub usize);

impl Gen for Variant {
    type Value = usize;
    fn draw(&self, src: &mut Source) -> Result<usize, Overrun> {
        let n = self.0.max(1);
        let n_u64 = n as u64;
        let c = match src.phase() {
            Phase::Replay => return Ok(src.read(n_u64)? as usize),
            Phase::Edge(_) => src.edge_index(n).unwrap_or(0) as u64,
            Phase::Random => match src.pick_edge(n) {
                Some(k) => k as u64,
                None => src.rng().expect("random phase").below(n_u64),
            },
        };
        src.write(c)?;
        Ok(c as usize)
    }
}

// ---------------------------------------------------------------- integers

/// Integers in `lo..=hi`. Values are `i128`, so every Rust integer type fits; the emitter
/// casts. A value's choice is its position counting outwards from the origin (0, or the bound
/// nearest it). Edges: the origin, both bounds, one step inside each, ±1 and 2.
#[derive(Clone, Debug)]
pub struct Int {
    lo: i128,
    hi: i128,
    origin: i128,
    edges: Vec<i128>,
}

impl Int {
    pub fn new(lo: i128, hi: i128) -> Int {
        assert!(lo <= hi, "empty integer range {lo}..={hi}");
        let origin = 0i128.clamp(lo, hi);
        let mut edges = Vec::new();
        for e in [origin, lo, hi, lo.saturating_add(1), hi.saturating_sub(1), 1, -1, 2] {
            if (lo..=hi).contains(&e) {
                push_unique(&mut edges, e);
            }
        }
        Int { lo, hi, origin, edges }
    }

    /// Three draws in four from the values nearest the origin, so two draws often meet
    /// (the quantities of calls in a linearizability check); otherwise from the whole range.
    pub fn crowded(self) -> Crowded {
        let (lo, hi) = if self.hi.abs_diff(self.lo) <= 6 {
            (self.lo, self.hi)
        } else {
            (self.lo.max(self.origin.saturating_sub(3)), self.hi.min(self.origin.saturating_add(3)))
        };
        Crowded { near: Int::new(lo, hi), all: self }
    }

    /// The range of a Rust integer type by name (`i8` … `u64`, `usize`, `isize`).
    pub fn of(ty: &str) -> Int {
        let (lo, hi): (i128, i128) = match ty {
            "i8" => (i8::MIN as i128, i8::MAX as i128),
            "i16" => (i16::MIN as i128, i16::MAX as i128),
            "i32" => (i32::MIN as i128, i32::MAX as i128),
            "u8" => (0, u8::MAX as i128),
            "u16" => (0, u16::MAX as i128),
            "u32" => (0, u32::MAX as i128),
            "u64" | "usize" => (0, u64::MAX as i128),
            _ => (i64::MIN as i128, i64::MAX as i128),
        };
        Int::new(lo, hi)
    }

    /// The `c`-th value counting outwards from the origin: origin, +1, -1, +2, -2, … and
    /// then only the longer side once the shorter one runs out.
    pub fn nth(&self, c: u64) -> i128 {
        let c = c as u128;
        let up = self.hi.abs_diff(self.origin);
        let down = self.origin.abs_diff(self.lo);
        let m = up.min(down);
        let v = if c <= m.saturating_mul(2) {
            let k = c.div_ceil(2);
            if c % 2 == 1 {
                self.origin.saturating_add_unsigned(k)
            } else {
                self.origin.saturating_sub_unsigned(k)
            }
        } else if up > down {
            self.origin.saturating_add_unsigned(c - m)
        } else {
            self.origin.saturating_sub_unsigned(c - m)
        };
        v.clamp(self.lo, self.hi)
    }

    /// The inverse of [`Int::nth`].
    pub fn index_of(&self, v: i128) -> u64 {
        let d = v.abs_diff(self.origin);
        let m = self.hi.abs_diff(self.origin).min(self.origin.abs_diff(self.lo));
        let c = if d <= m {
            if v > self.origin {
                d.saturating_mul(2) - 1
            } else {
                d.saturating_mul(2)
            }
        } else {
            d.saturating_add(m)
        };
        u64::try_from(c).unwrap_or(u64::MAX)
    }

    fn size(&self) -> u64 {
        u64::try_from(self.hi.abs_diff(self.lo)).map(|s| s.saturating_add(1)).unwrap_or(u64::MAX)
    }
}

impl Gen for Int {
    type Value = i128;
    fn draw(&self, src: &mut Source) -> Result<i128, Overrun> {
        let n = self.size();
        leaf(
            src,
            &self.edges,
            |r| self.nth(small_sample(r, n)),
            |v, s| s.write(self.index_of(*v)),
            |s| Ok(self.nth(s.read(n)?)),
        )
    }
}

// ---------------------------------------------------------------- floats

const EXACT_INTS: f64 = 9_007_199_254_740_992.0; // 2^53

/// `f64` in a range whose ends may be open (`o.expiry > 0.0`). Never NaN or infinite.
/// Edges: the origin, both (effective) bounds, one ulp inside each, ±1, ±0.5, -0.0, the
/// smallest normal and subnormal, and large magnitudes.
///
/// Two choices per value: a kind, then a payload. Kind 0 is a whole number, by its position
/// outwards from the origin; kind 1 is any float, by magnitude (its bits) and sign. So
/// shrinking prefers whole numbers, then smaller magnitudes, then positive values.
#[derive(Clone, Debug)]
pub struct Float {
    lo: f64,
    hi: f64,
    ints: Option<Int>,
    edges: Vec<f64>,
}

impl Float {
    /// Any finite `f64`.
    pub fn any() -> Float {
        Float::range(f64::MIN, false, f64::MAX, false)
    }

    /// `lo..=hi`.
    pub fn new(lo: f64, hi: f64) -> Float {
        Float::range(lo, false, hi, false)
    }

    /// A range with open or closed ends. Infinite bounds mean unbounded.
    pub fn range(lo: f64, lo_open: bool, hi: f64, hi_open: bool) -> Float {
        assert!(!lo.is_nan() && !hi.is_nan(), "NaN float range bound");
        assert!(lo != f64::INFINITY && hi != f64::NEG_INFINITY, "empty float range");
        let lo_finite = lo.is_finite();
        let hi_finite = hi.is_finite();
        let mut lo = if lo_finite { lo } else { f64::MIN };
        let mut hi = if hi_finite { hi } else { f64::MAX };
        if lo_open && lo_finite {
            lo = lo.next_up();
        }
        if hi_open && hi_finite {
            hi = hi.next_down();
        }
        assert!(lo.is_finite() && hi.is_finite() && lo <= hi, "empty float range");
        let (ilo, ihi) = (lo.ceil().max(-EXACT_INTS), hi.floor().min(EXACT_INTS));
        let ints = (ilo <= ihi).then(|| Int::new(ilo as i128, ihi as i128));
        let origin = 0f64.clamp(lo, hi);
        let mut edges: Vec<f64> = Vec::new();
        let cands = [
            origin,
            lo,
            hi,
            lo.next_up(),
            hi.next_down(),
            1.0,
            -1.0,
            0.5,
            -0.5,
            -0.0,
            f64::MIN_POSITIVE,
            f64::from_bits(1),
            1e6,
            -1e6,
            1e15,
            1e300,
            -1e300,
        ];
        for e in cands {
            if e >= lo && e <= hi && !edges.iter().any(|x| x.to_bits() == e.to_bits()) {
                edges.push(e);
            }
        }
        Float { lo, hi, ints, edges }
    }

    /// Replaces the edge catalogue.
    pub fn with_edges(mut self, edges: &[f64]) -> Float {
        self.edges = edges.iter().copied().filter(|e| e.is_finite() && *e >= self.lo && *e <= self.hi).collect();
        self
    }

    fn uniform(&self, u: f64) -> f64 {
        let w = self.hi - self.lo;
        let v = if w.is_finite() { self.lo + w * u } else { self.lo * (1.0 - u) + self.hi * u };
        v.clamp(self.lo, self.hi)
    }

    fn sample(&self, r: &mut Rng) -> f64 {
        let frac = |r: &mut Rng| r.below(1 << 53) as f64 / EXACT_INTS;
        match r.below(6) {
            // A whole number near the origin.
            0 | 1 => match &self.ints {
                Some(i) => i.nth(small_sample(r, i.size())) as f64,
                None => self.uniform(frac(r)),
            },
            2..=4 => self.uniform(frac(r)),
            _ => self.log_scale(r),
        }
    }

    /// By magnitude: a random number of doublings below the range's largest magnitude, with
    /// random digits. A volatility of 0.001 in 0..=1.5 is an ordinary input that uniform draws
    /// almost never give, so most of these are within 2^16 of the top; one in eight goes as
    /// far down as the smallest float. Only one draw in six comes from here: a law about an
    /// input's effect says nothing when that input is nearly zero. A range with no useful top (1e15
    /// and up) counts from 1 instead, in both directions.
    fn log_scale(&self, r: &mut Rng) -> f64 {
        const NO_TOP: f64 = 1e15;
        let negative = match (self.lo < 0.0, self.hi > 0.0) {
            (true, true) => r.below(2) == 1,
            (lo, _) => lo,
        };
        // The magnitudes on that side of 0.
        let (small, large) = if negative { (self.hi.min(0.0).abs(), -self.lo) } else { (self.lo.max(0.0), self.hi) };
        let depth = match r.below(8) {
            0..=6 => 16,
            _ => 1074,
        };
        let digits = 1.0 + r.below(1 << 52) as f64 / (EXACT_INTS / 2.0);
        let v = if large >= NO_TOP {
            let e = r.below(depth) as i32;
            digits * 2f64.powi(if r.below(2) == 1 { e.min(1023) } else { -e })
        } else {
            // No deeper than the range goes, so a range such as 1..=1000 is covered evenly.
            let room = if small > 0.0 { ((large / small).log2().ceil().max(1.0) as u64).min(depth) } else { depth };
            large * (digits / 2.0) * 2f64.powi(-(r.below(room) as i32))
        };
        let v = if negative { -v } else { v };
        v.clamp(self.lo, self.hi)
    }

    fn encode(&self, v: f64, src: &mut Source) -> Result<(), Overrun> {
        if let Some(i) = &self.ints {
            if v.fract() == 0.0 && v.abs() <= EXACT_INTS && !(v == 0.0 && v.is_sign_negative()) {
                let n = v as i128;
                if (i.lo..=i.hi).contains(&n) {
                    src.write(0)?;
                    return src.write(i.index_of(n));
                }
            }
        }
        src.write(1)?;
        src.write((v.abs().to_bits() << 1) | v.is_sign_negative() as u64)
    }

    fn decode(&self, s: &mut Source) -> Result<f64, Overrun> {
        let kind = s.read(2)?;
        let payload = s.read(u64::MAX)?;
        let v = match (&self.ints, kind) {
            (Some(i), 0) => i.nth(payload) as f64,
            _ => {
                let mag = f64::from_bits(payload >> 1);
                let mag = if mag.is_finite() { mag } else { f64::MAX };
                if payload & 1 == 1 {
                    -mag
                } else {
                    mag
                }
            }
        };
        Ok(if v < self.lo {
            self.lo
        } else if v > self.hi {
            self.hi
        } else {
            v
        })
    }
}

impl Gen for Float {
    type Value = f64;
    fn draw(&self, src: &mut Source) -> Result<f64, Overrun> {
        leaf(src, &self.edges, |r| self.sample(r), |v, s| self.encode(*v, s), |s| self.decode(s))
    }
}

/// A scale factor `k > 0` for `homogeneous`, log-uniform, from 1e-3 to 1e3 and narrowed so
/// every scaled input stays in its range ([`Scale::keeping`]): a scaled value outside its
/// type's range would only be outside the contract.
#[derive(Clone, Debug)]
pub struct Scale {
    lo: f64,
    hi: f64,
    f: Float,
}

impl Scale {
    pub fn new() -> Scale {
        Scale::between(1e-3, 1e3)
    }

    fn between(lo: f64, hi: f64) -> Scale {
        let edges: Vec<f64> = [2.0, 0.5, hi, lo, 10.0, 0.1].into_iter().filter(|e| *e != 1.0).collect();
        Scale { lo, hi, f: Float::new(lo, hi).with_edges(&edges) }
    }

    /// Narrows to the `k` that keep each `(value, lo, hi)` in range after scaling.
    pub fn keeping(inputs: &[(f64, f64, f64)]) -> Scale {
        let (mut lo, mut hi) = (1e-3f64, 1e3f64);
        for &(x, a, b) in inputs {
            if x > 0.0 {
                lo = lo.max(a / x);
                hi = hi.min(b / x);
            } else if x < 0.0 {
                lo = lo.max(b / x);
                hi = hi.min(a / x);
            }
        }
        if lo <= hi {
            Scale::between(lo, hi)
        } else {
            Scale::between(1.0, 1.0)
        }
    }
}

impl Default for Scale {
    fn default() -> Scale {
        Scale::new()
    }
}

impl Gen for Scale {
    type Value = f64;
    fn draw(&self, src: &mut Source) -> Result<f64, Overrun> {
        let sample = |r: &mut Rng| {
            let u = r.below(1 << 30) as f64 / (1u64 << 30) as f64;
            let (a, b) = (self.lo.ln(), self.hi.ln());
            (a + (b - a) * u).exp().clamp(self.lo, self.hi)
        };
        leaf(src, &self.f.edges, sample, |v, s| self.f.encode(*v, s), |s| self.f.decode(s))
    }
}

// ---------------------------------------------------------------- decimals

/// `decimal` values with `scale` digits after the point, in an optional range: an integer
/// count of the smallest unit. Edges: the origin, the bounds, one unit inside each, ±1 unit,
/// ±1, and a large value.
#[derive(Clone, Debug)]
pub struct Decimal {
    ints: Int,
    scale: u32,
}

impl Decimal {
    /// Bounds are rescaled to `scale`, rounding inwards.
    pub fn new(lo: Option<Dec>, hi: Option<Dec>, scale: u32) -> Decimal {
        let f = 10i128.checked_pow(scale);
        let to_units = |d: Dec, up: bool| -> i128 {
            if d.units == 0 {
                return 0;
            }
            if d.scale == scale {
                return d.units;
            }
            if d.scale < scale {
                return 10i128
                    .checked_pow(scale - d.scale)
                    .and_then(|mul| d.units.checked_mul(mul))
                    .unwrap_or(if d.units < 0 { i128::MIN } else { i128::MAX });
            }
            match 10i128.checked_pow(d.scale - scale) {
                Some(div) => {
                    let q = d.units.div_euclid(div);
                    if up && d.units.rem_euclid(div) != 0 {
                        q.saturating_add(1)
                    } else {
                        q
                    }
                }
                None => {
                    // 10^(d.scale - scale) > i128::MAX, so |d.units / div| < 1.
                    if up {
                        i128::from(d.units > 0)
                    } else {
                        -i128::from(d.units < 0)
                    }
                }
            }
        };
        let big = f.and_then(|f| 1_000_000_000_000i128.checked_mul(f)).unwrap_or(i128::MAX);
        let lo = lo.map(|d| to_units(d, true)).unwrap_or(-big);
        let hi = hi.map(|d| to_units(d, false)).unwrap_or(big);
        let mut ints = Int::new(lo, hi);
        if let Some(f) = f {
            for e in [Some(f), f.checked_neg(), f.checked_mul(1_000_000)].into_iter().flatten() {
                if (lo..=hi).contains(&e) {
                    push_unique(&mut ints.edges, e);
                }
            }
        }
        Decimal { ints, scale }
    }
}

impl Gen for Decimal {
    type Value = Dec;
    fn draw(&self, src: &mut Source) -> Result<Dec, Overrun> {
        Ok(Dec::new(self.ints.draw(src)?, self.scale))
    }
}

// ---------------------------------------------------------------- dates

/// Dates in a range (default 1900-01-01 to 2199-12-31), counted outwards from 2000-01-01.
/// Edges: that origin, the bounds, leap days (2000-02-29, 2024-02-29), month and year ends,
/// 1970-01-01 and 2038-01-19.
#[derive(Clone, Debug)]
pub struct Date {
    days: Int,
}

const DAY_ORIGIN: i64 = 10_957; // 2000-01-01

impl Date {
    pub fn new(lo: crate::Date, hi: crate::Date) -> Date {
        let mut days = Int::new((lo.days - DAY_ORIGIN) as i128, (hi.days - DAY_ORIGIN) as i128);
        for e in ["2000-02-29", "2024-02-29", "1999-12-31", "2000-01-31", "1970-01-01", "2038-01-19", "2100-02-28"] {
            let d = crate::Date::parse(e).expect("a valid edge").days - DAY_ORIGIN;
            if (days.lo..=days.hi).contains(&(d as i128)) {
                push_unique(&mut days.edges, d as i128);
            }
        }
        Date { days }
    }
}

impl Default for Date {
    fn default() -> Date {
        Date::new(crate::Date::parse("1900-01-01").unwrap(), crate::Date::parse("2199-12-31").unwrap())
    }
}

impl Gen for Date {
    type Value = crate::Date;
    fn draw(&self, src: &mut Source) -> Result<crate::Date, Overrun> {
        Ok(crate::Date { days: self.days.draw(src)? as i64 + DAY_ORIGIN })
    }
}

// ---------------------------------------------------------------- text and ids

const ALPHABET: &[char] = &[
    'a', 'b', 'c', 'e', 'x', 'y', 'z', 'A', 'B', 'Z', '0', '1', '9', ' ', '-', '_', '.', ',', '\'', '"', '\\', '/',
    '\n', '\t', 'é', 'ß', '√', '中', '😀', '\u{0}', '\u{301}', '\u{200b}',
];

/// Text of `0..=max` characters from a small alphabet that mixes plain letters with the
/// characters that break things (quotes, NUL, combining marks, emoji). Edges: empty, `"a"`,
/// a space, an accent, an emoji, a NUL, a combining mark and a long run. A character is a
/// "more?" choice and its position in the alphabet.
pub struct Text {
    pub max: usize,
    edges: Vec<String>,
}

impl Text {
    pub fn new(max: usize) -> Text {
        let mut edges = Vec::new();
        for s in ["", "a", " ", "é", "😀", "a\u{0}b", "e\u{301}"]
            .iter()
            .map(|s| s.to_string())
            .chain([("a".repeat(max.min(64)))])
        {
            if s.chars().count() <= max {
                push_unique(&mut edges, s);
            }
        }
        Text { max, edges }
    }

    fn encode(&self, v: &str, src: &mut Source) -> Result<(), Overrun> {
        let mut count = 0usize;
        for ch in v.chars() {
            src.write(1)?;
            src.write(ALPHABET.iter().position(|a| *a == ch).unwrap_or(0) as u64)?;
            count += 1;
        }
        if count < self.max {
            src.write(0)?;
        }
        Ok(())
    }
}

impl Default for Text {
    fn default() -> Text {
        Text::new(32)
    }
}

impl Gen for Text {
    type Value = String;
    fn draw(&self, src: &mut Source) -> Result<String, Overrun> {
        let n = ALPHABET.len() as u64;
        let sample = |r: &mut Rng| {
            let mut out = String::new();
            let mut count = 0usize;
            while count < self.max && r.below(4) != 0 {
                out.push(ALPHABET[small_sample(r, n) as usize]);
                count += 1;
            }
            out
        };
        let decode = |s: &mut Source| {
            let mut out = String::new();
            let mut count = 0usize;
            while count < self.max && s.read(2)? == 1 {
                out.push(ALPHABET[s.read(n)? as usize]);
                count += 1;
            }
            Ok(out)
        };
        leaf(src, &self.edges, sample, |v, s| self.encode(v, s), decode)
    }
}

/// See [`Int::crowded`].
pub struct Crowded {
    near: Int,
    all: Int,
}

impl Gen for Crowded {
    type Value = i128;
    fn draw(&self, src: &mut Source) -> Result<i128, Overrun> {
        if src.choice(4)? < 3 {
            self.near.draw(src)
        } else {
            self.all.draw(src)
        }
    }
}

/// Identifiers from a small pool (`id0`, `id1`, …), so two draws often collide: keys,
/// customers and idempotency keys meet each other.
pub struct Id {
    pub pool: u64,
}

impl Default for Id {
    fn default() -> Id {
        Id { pool: 8 }
    }
}

impl Gen for Id {
    type Value = String;
    fn draw(&self, src: &mut Source) -> Result<String, Overrun> {
        let n = self.pool.max(1);
        Ok(format!("id{}", src.choose(n, &[0, 1], |r| small_sample(r, n))?))
    }
}

/// A table's starting rows, keyed by ids from the same pool as [`Id`], so the keys a case
/// draws usually name a row. Each key of the pool has a row three times in four (always in
/// the edge phase); the shrinker drops rows by turning their "present?" choice to 0.
pub struct Keyed<F> {
    pub pool: u64,
    pub row: F,
}

/// See [`Keyed`]: `row` builds the row for a key.
pub fn keyed<R, F: Fn(&mut Source, String) -> Result<R, Overrun>>(row: F) -> Keyed<F> {
    Keyed { pool: Id::default().pool, row }
}

impl<R, F: Fn(&mut Source, String) -> Result<R, Overrun>> Gen for Keyed<F> {
    type Value = Vec<R>;
    fn draw(&self, src: &mut Source) -> Result<Vec<R>, Overrun> {
        let mut out = Vec::new();
        for i in 0..self.pool {
            if src.choose(2, &[1], |r| (r.below(4) != 0) as u64)? == 1 {
                out.push((self.row)(src, format!("id{i}"))?);
            }
        }
        Ok(out)
    }
}

// ---------------------------------------------------------------- collections

/// Lists of `min..=max` elements. Edges: the shortest, one longer, and the longest, whose
/// elements are all one value. Each element past `min` follows a "more?" choice, so the
/// shrinker removes an element by deleting its choices.
///
/// Every element after the first follows a "copy?" choice: 0 draws a fresh element, `k`
/// repeats element `k - 1`. At random one element in four is a copy, so lists with repeated
/// values are common (two random integers almost never collide, and code that mishandles
/// duplicates is a usual bug). Zero is a fresh element, so shrinking removes copies.
pub struct List<G> {
    pub elem: G,
    pub min: usize,
    pub max: usize,
}

pub fn list<G: Gen>(elem: G, min: usize, max: usize) -> List<G> {
    assert!(min <= max);
    List { elem, min, max }
}

impl<G: Gen> Gen for List<G>
where
    G::Value: Clone,
{
    type Value = Vec<G::Value>;
    fn draw(&self, src: &mut Source) -> Result<Vec<G::Value>, Overrun> {
        let mut lens = [self.min, 0, 0];
        let mut lens_len = 1usize;
        for cand in [self.min.saturating_add(1).min(self.max), self.max] {
            if !lens[..lens_len].contains(&cand) {
                lens[lens_len] = cand;
                lens_len += 1;
            }
        }
        let lens = &lens[..lens_len];
        let forced = match src.phase() {
            Phase::Edge(_) => src.edge_index(lens.len()).map(|k| lens[k]),
            Phase::Random => src.pick_edge(lens.len()).map(|k| lens[k]),
            Phase::Replay => None,
        };
        let mut out: Vec<G::Value> = Vec::new();
        while out.len() < self.max {
            if out.len() >= self.min {
                let more = match forced {
                    Some(len) => {
                        let more = out.len() < len;
                        src.write(more as u64)?;
                        more
                    }
                    None => src.choose(2, &[], |r| (r.below(4) != 0) as u64)? == 1,
                };
                if !more {
                    break;
                }
            }
            if !out.is_empty() {
                // The copy edges line up with the length edges: the longest list is all copies.
                let n = out.len() as u64 + 1;
                let k = src.choose(n, &[0, 0, 1], |r| if r.below(4) == 0 { 1 + r.below(n - 1) } else { 0 })?;
                if k > 0 {
                    out.push(out[k as usize - 1].clone());
                    continue;
                }
            }
            out.push(self.elem.draw(src)?);
        }
        Ok(out)
    }
}

/// `Option<T>`: edges `None` and `Some`.
pub struct Opt<G>(pub G);

impl<G: Gen> Gen for Opt<G> {
    type Value = Option<G::Value>;
    fn draw(&self, src: &mut Source) -> Result<Option<G::Value>, Overrun> {
        if src.choose(2, &[0, 1], |r| (r.below(4) != 0) as u64)? == 1 {
            Ok(Some(self.0.draw(src)?))
        } else {
            Ok(None)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::Mode;

    fn edge_case(i: u64) -> Source {
        Source::new(Mode::Edge(i))
    }

    #[test]
    fn integers_count_outwards_from_the_origin() {
        let g = Int::new(-3, 10);
        let firsts: Vec<i128> = (0..8).map(|c| g.nth(c)).collect();
        assert_eq!(firsts, [0, 1, -1, 2, -2, 3, -3, 4]);
        assert_eq!(g.nth(13), 10);
        for v in -3..=10 {
            assert_eq!(g.nth(g.index_of(v)), v);
        }
        let pos = Int::new(5, 9);
        assert_eq!((0..5).map(|c| pos.nth(c)).collect::<Vec<_>>(), [5, 6, 7, 8, 9]);
    }

    /// Whatever picks a value, replaying its recorded choices gives it back.
    #[test]
    fn every_value_replays_from_its_choices() {
        fn roundtrip<G: Gen>(g: &G)
        where
            G::Value: PartialEq + std::fmt::Debug,
        {
            let mut sources: Vec<Source> = (0..40).map(edge_case).collect();
            sources.extend((0..400).map(Source::random));
            for mut s in sources {
                let v = g.draw(&mut s).unwrap();
                let mut again = Source::replay(s.choices());
                assert_eq!(g.draw(&mut again).unwrap(), v, "choices {:?}", s.choices());
                assert_eq!(again.choices(), s.choices());
            }
        }
        roundtrip(&Int::new(-5, 1_000_000));
        roundtrip(&Int::of("u64"));
        roundtrip(&Float::any().map(f64::to_bits));
        roundtrip(&Float::range(0.0, true, 10.0, false).map(f64::to_bits));
        roundtrip(&Scale::keeping(&[(3.0, 1.0, 1000.0)]).map(f64::to_bits));
        roundtrip(&Decimal::new(Dec::parse("0"), None, 2));
        roundtrip(&Text::new(8));
        roundtrip(&list(Opt(Id::default()), 1, 4));
        roundtrip(&Variant(3));
    }

    /// Values far below a range's top are ordinary inputs: each decade of 0..=1.5 down to 1e-4
    /// turns up, whatever the seed.
    #[test]
    fn small_values_of_a_bounded_range_turn_up() {
        let g = Float::new(0.0, 1.5);
        for seed in 0..50 {
            let mut s = Source::random(seed);
            let vs: Vec<f64> = (0..1024).map(|_| g.draw(&mut s).unwrap()).collect();
            for (lo, hi) in [(1e-4, 1e-3), (1e-3, 1e-2), (1e-2, 1e-1)] {
                let n = vs.iter().filter(|v| (lo..hi).contains(*v)).count();
                assert!(n >= 3, "seed {seed}: {n} values in {lo}..{hi}");
            }
        }
    }

    /// Log-scale draws stay in range on either side of 0, and a range without a useful top
    /// still gives both tiny and huge values.
    #[test]
    fn log_scale_covers_every_kind_of_range() {
        let mut r = Rng::new(3);
        for (lo, hi) in
            [(1.0, 1000.0), (-0.02, 0.15), (-5.0, -1.0), (-1.0, 0.0), (0.0, 0.0), (999.0, 1000.0), (0.0, f64::MAX)]
        {
            let g = Float::new(lo, hi);
            for _ in 0..2000 {
                let v = g.log_scale(&mut r);
                assert!(v >= lo && v <= hi, "{v} outside {lo}..={hi}");
            }
        }
        let g = Float::any();
        let vs: Vec<f64> = (0..4000).map(|_| g.log_scale(&mut r).abs()).collect();
        assert!(vs.iter().any(|v| *v > 1e100) && vs.iter().any(|v| *v < 1e-100));
    }

    #[test]
    fn open_bounds_are_excluded() {
        let g = Float::range(0.0, true, 1.0, false);
        for i in 0..32 {
            let v = g.draw(&mut edge_case(i)).unwrap();
            assert!(v > 0.0 && v <= 1.0, "{v}");
        }
        let mut s = Source::random(7);
        for _ in 0..2000 {
            let v = g.draw(&mut s).unwrap();
            assert!(v > 0.0 && v <= 1.0 && v.is_finite(), "{v}");
        }
    }

    #[test]
    fn decimal_bounds_round_inwards() {
        let g = Decimal::new(Dec::parse("0.005"), Dec::parse("9.999"), 2);
        let vals: Vec<String> = (0..6).map(|i| g.draw(&mut edge_case(i)).unwrap().to_string()).collect();
        assert_eq!(vals[0], "0.01"); // origin, clamped to the bound
        assert!(vals.contains(&"9.99".to_string()), "{vals:?}");
    }

    #[test]
    fn variants_are_all_covered_by_the_edge_phase() {
        let seen: Vec<usize> = (0..5).map(|i| Variant(5).draw(&mut edge_case(i)).unwrap()).collect();
        assert_eq!(seen, [0, 1, 2, 3, 4]);
    }

    #[test]
    fn crowded_handles_narrow_ranges() {
        for (lo, hi) in [(0, 2), (1, 3), (-2, 2), (10, 15)] {
            let c = Int::new(lo, hi).crowded();
            assert_eq!((c.near.lo, c.near.hi), (lo, hi));
        }
        let wide = Int::new(0, 100).crowded();
        assert_eq!((wide.near.lo, wide.near.hi), (0, 3));
        let neg = Int::new(-100, 0).crowded();
        assert_eq!((neg.near.lo, neg.near.hi), (-3, 0));
    }

    #[test]
    fn extreme_int_and_decimal_ranges_do_not_overflow() {
        let full = Int::new(i128::MIN, i128::MAX);
        assert_eq!(full.nth(0), 0);
        assert_eq!(full.nth(1), 1);
        assert_eq!(full.nth(2), -1);
        assert_eq!(full.index_of(0), 0);
        assert_eq!(full.index_of(i128::MIN), u64::MAX);
        assert_eq!(full.size(), u64::MAX);

        let high_scale = Decimal::new(None, None, 30);
        let mut s = Source::random(1);
        let _ = high_scale.draw(&mut s).unwrap();
        let huge_scale = Decimal::new(None, None, 40);
        let _ = huge_scale.draw(&mut s).unwrap();
        // Bound that overflows i128 when rescaled to `scale` saturates rather than turning to 0.
        let bounded = Decimal::new(Some(Dec::new(1, 0)), Some(Dec::new(i128::MAX, 0)), 10);
        assert!(bounded.ints.hi > 0);
    }

    #[test]
    fn float_sample_does_not_peg_small_integer_endpoints() {
        let g = Float::new(0.0, 10.0);
        let mut s = Source::random(42);
        let mut tens = 0usize;
        let total = 1000;
        for _ in 0..total {
            if g.draw(&mut s).unwrap() == 10.0 {
                tens += 1;
            }
        }
        assert!(tens < total / 4, "too many endpoint hits: {tens}/{total}");
    }

    #[test]
    #[should_panic(expected = "NaN")]
    fn float_range_rejects_nan() {
        let _ = Float::range(f64::NAN, false, 1.0, false);
    }

    #[test]
    #[should_panic(expected = "empty float range")]
    fn float_range_rejects_pos_inf_lower_bound() {
        let _ = Float::range(f64::INFINITY, false, f64::INFINITY, false);
    }
}
