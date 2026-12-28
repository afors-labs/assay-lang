//! Stubs for `examples::pricing::options`, from `assay emit rust --stubs`: what the spec's checks call.
//! Implement each `todo!()`; the generated tests then run against this code.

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

#[derive(Clone, Debug, PartialEq)]
pub enum Right {
    Call,
    Put,
}

pub trait Pricer {
    fn price(&self, option: &OptionSpec, market: &Market) -> Result<f64, PricingError>;
    fn greeks(&self, option: &OptionSpec, market: &Market) -> Result<Greeks, PricingError>;
}

#[derive(Clone, Debug)]
pub struct Binomial {
    pub steps: u32,
}

impl Pricer for Binomial {
    fn price(&self, option: &OptionSpec, market: &Market) -> Result<f64, PricingError> {
        todo!()
    }
    fn greeks(&self, option: &OptionSpec, market: &Market) -> Result<Greeks, PricingError> {
        todo!()
    }
}

#[derive(Clone, Debug)]
pub struct BlackScholes {}

impl Pricer for BlackScholes {
    fn price(&self, option: &OptionSpec, market: &Market) -> Result<f64, PricingError> {
        todo!()
    }
    fn greeks(&self, option: &OptionSpec, market: &Market) -> Result<Greeks, PricingError> {
        todo!()
    }
}

#[derive(Clone, Debug)]
pub struct MonteCarlo {
    pub paths: u32,
    pub seed: u64,
}

impl Pricer for MonteCarlo {
    fn price(&self, option: &OptionSpec, market: &Market) -> Result<f64, PricingError> {
        todo!()
    }
    fn greeks(&self, option: &OptionSpec, market: &Market) -> Result<Greeks, PricingError> {
        todo!()
    }
}
