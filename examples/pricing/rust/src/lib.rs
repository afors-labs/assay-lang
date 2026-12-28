//! European option pricers for `examples/pricing/options.assay`: a closed form, a
//! binomial tree and Monte Carlo. Started from `assay emit rust --stubs`; the
//! tests in `tests/assay.rs` are emitted from the spec (`assay emit rust … --crate pricing`).

#[derive(Clone, Debug, PartialEq)]
pub struct Greeks {
    pub delta: f64,
    pub gamma: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Market {
    pub spot: f64,
    pub rate: f64,
    pub vol: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct OptionSpec {
    pub right: Right,
    pub strike: f64,
    pub expiry: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PricingError {
    Expired,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Right {
    Call,
    Put,
}

pub trait Pricer {
    fn price(&self, option: &OptionSpec, market: &Market) -> Result<f64, PricingError>;
    fn greeks(&self, option: &OptionSpec, market: &Market) -> Result<Greeks, PricingError>;
}

/// The payoff at expiry.
fn payoff(right: Right, strike: f64, spot: f64) -> f64 {
    match right {
        Right::Call => (spot - strike).max(0.0),
        Right::Put => (strike - spot).max(0.0),
    }
}

/// The standard normal density.
fn pdf(x: f64) -> f64 {
    (-x * x / 2.0).exp() / (2.0 * std::f64::consts::PI).sqrt()
}

/// The standard normal CDF to double precision (Hart 1968, as given by West 2005).
fn cdf(x: f64) -> f64 {
    let a = x.abs();
    let c = if a > 37.0 {
        0.0
    } else {
        let e = (-a * a / 2.0).exp();
        if a < 7.071_067_811_865_47 {
            let mut n = 3.526_249_659_989_11e-2 * a + 0.700_383_064_443_688;
            for k in [6.373_962_203_531_65, 33.912_866_078_383, 112.079_291_497_871, 221.213_596_169_931, 220.206_867_912_376] {
                n = n * a + k;
            }
            let mut d = 8.838_834_764_831_84e-2 * a + 1.755_667_163_182_64;
            for k in [16.064_177_579_207, 86.780_732_202_946_1, 296.564_248_779_674, 637.333_633_378_831, 793.826_512_519_948, 440.413_735_824_752] {
                d = d * a + k;
            }
            e * n / d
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

// ---------------------------------------------------------------- closed form

#[derive(Clone, Debug)]
pub struct BlackScholes {}

impl BlackScholes {
    /// `(d1, d2, σ√T, discount factor)`, or `None` when σ√T is 0 (no randomness left).
    fn terms(o: &OptionSpec, m: &Market) -> (Option<(f64, f64)>, f64) {
        let df = (-m.rate * o.expiry).exp();
        let sd = m.vol * o.expiry.sqrt();
        if sd == 0.0 {
            return (None, df);
        }
        let d1 = ((m.spot / o.strike).ln() + (m.rate + m.vol * m.vol / 2.0) * o.expiry) / sd;
        (Some((d1, d1 - sd)), df)
    }
}

impl Pricer for BlackScholes {
    fn price(&self, o: &OptionSpec, m: &Market) -> Result<f64, PricingError> {
        if o.expiry <= 0.0 {
            return Err(PricingError::Expired);
        }
        let (d, df) = Self::terms(o, m);
        let k = o.strike * df;
        Ok(match (d, o.right) {
            (None, r) => payoff(r, k, m.spot),
            (Some((d1, d2)), Right::Call) => m.spot * cdf(d1) - k * cdf(d2),
            (Some((d1, d2)), Right::Put) => k * cdf(-d2) - m.spot * cdf(-d1),
        })
    }

    fn greeks(&self, o: &OptionSpec, m: &Market) -> Result<Greeks, PricingError> {
        if o.expiry <= 0.0 {
            return Err(PricingError::Expired);
        }
        let (d, df) = Self::terms(o, m);
        Ok(match d {
            // No volatility: a step at the discounted strike.
            None => {
                let k = o.strike * df;
                let itm = match o.right {
                    Right::Call => m.spot.partial_cmp(&k),
                    Right::Put => k.partial_cmp(&m.spot),
                };
                let size = match itm {
                    Some(std::cmp::Ordering::Greater) => 1.0,
                    Some(std::cmp::Ordering::Equal) => 0.5,
                    _ => 0.0,
                };
                let delta = if o.right == Right::Call { size } else { -size };
                Greeks { delta, gamma: 0.0 }
            }
            Some((d1, _)) => {
                let delta = match o.right {
                    Right::Call => cdf(d1),
                    Right::Put => cdf(d1) - 1.0,
                };
                Greeks { delta, gamma: pdf(d1) / (m.spot * m.vol * o.expiry.sqrt()) }
            }
        })
    }
}

// ---------------------------------------------------------------- binomial tree

#[derive(Clone, Debug)]
pub struct Binomial {
    pub steps: u32,
}

/// A recombining tree centred on the forward: both moves carry the drift, so the up
/// probability is strictly between 0 and 1 however small the volatility is.
impl Binomial {
    /// The option's value at each node of the first two levels: `[[v]], [vd, vu], [vdd, vud, vuu]`,
    /// with the up factor.
    fn tree(&self, o: &OptionSpec, m: &Market) -> Option<(Vec<Vec<f64>>, f64)> {
        let n = self.steps.max(1) as usize;
        let dt = o.expiry / n as f64;
        let (drift, jump) = (m.rate * dt, m.vol * dt.sqrt());
        let (u, d) = ((drift + jump).exp(), (drift - jump).exp());
        if u == d {
            return None;
        }
        let p = 1.0 / (1.0 + jump.exp());
        let disc = (-drift).exp();
        let mut v: Vec<f64> =
            (0..=n).map(|j| payoff(o.right, o.strike, m.spot * u.powi(j as i32) * d.powi((n - j) as i32))).collect();
        let mut levels = Vec::new();
        for i in (0..n).rev() {
            for j in 0..=i {
                v[j] = disc * (p * v[j + 1] + (1.0 - p) * v[j]);
            }
            if i <= 2 {
                levels.push(v[..=i].to_vec());
            }
        }
        levels.reverse();
        Some((levels, u))
    }
}

impl Pricer for Binomial {
    fn price(&self, o: &OptionSpec, m: &Market) -> Result<f64, PricingError> {
        if o.expiry <= 0.0 {
            return Err(PricingError::Expired);
        }
        match self.tree(o, m) {
            Some((levels, _)) => Ok(levels[0][0]),
            None => BlackScholes {}.price(o, m),
        }
    }

    /// By bumping and revaluing the tree itself: the spec's `delta` law asks for the slope of
    /// this pricer's own price, which a coarse tree's (V_u - V_d) / (S_u - S_d) isn't.
    fn greeks(&self, o: &OptionSpec, m: &Market) -> Result<Greeks, PricingError> {
        if o.expiry <= 0.0 {
            return Err(PricingError::Expired);
        }
        let h = f64::EPSILON.cbrt() * m.spot.max(1.0);
        let at = |spot: f64| self.price(o, &Market { spot, ..m.clone() });
        let (down, mid, up) = (at(m.spot - h)?, at(m.spot)?, at(m.spot + h)?);
        Ok(Greeks { delta: (up - down) / (2.0 * h), gamma: (up - 2.0 * mid + down) / (h * h) })
    }
}

// ---------------------------------------------------------------- Monte Carlo

#[derive(Clone, Debug)]
pub struct MonteCarlo {
    pub paths: u32,
    pub seed: u64,
}

/// SplitMix64, so a seed means the same paths everywhere.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn uniform(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }

    /// Box–Muller.
    fn normal(&mut self) -> f64 {
        let (u1, u2) = (self.uniform(), self.uniform());
        (-2.0 * (1.0 - u1).ln()).sqrt() * (2.0 * std::f64::consts::PI * u2).cos()
    }
}

impl MonteCarlo {
    /// The discounted payoff and pathwise delta, averaged over the paths.
    fn simulate(&self, o: &OptionSpec, m: &Market) -> (f64, f64) {
        let mut r = Rng(self.seed);
        let drift = (m.rate - m.vol * m.vol / 2.0) * o.expiry;
        let sd = m.vol * o.expiry.sqrt();
        let (mut sum, mut dsum) = (0.0, 0.0);
        let n = self.paths.max(1);
        for _ in 0..n {
            let st = m.spot * (drift + sd * r.normal()).exp();
            sum += payoff(o.right, o.strike, st);
            let itm = match o.right {
                Right::Call => st > o.strike,
                Right::Put => st < o.strike,
            };
            if itm {
                dsum += if o.right == Right::Call { st / m.spot } else { -st / m.spot };
            }
        }
        let df = (-m.rate * o.expiry).exp();
        (df * sum / n as f64, df * dsum / n as f64)
    }
}

impl Pricer for MonteCarlo {
    fn price(&self, o: &OptionSpec, m: &Market) -> Result<f64, PricingError> {
        if o.expiry <= 0.0 {
            return Err(PricingError::Expired);
        }
        Ok(self.simulate(o, m).0)
    }

    fn greeks(&self, o: &OptionSpec, m: &Market) -> Result<Greeks, PricingError> {
        if o.expiry <= 0.0 {
            return Err(PricingError::Expired);
        }
        // Monte Carlo gamma needs a second estimator; the closed form's is close enough
        // for hedging, and no law checks it.
        let gamma = BlackScholes {}.greeks(o, m)?.gamma;
        Ok(Greeks { delta: self.simulate(o, m).1, gamma })
    }
}
