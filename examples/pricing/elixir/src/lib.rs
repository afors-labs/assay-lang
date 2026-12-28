//! Proxies for `examples::pricing::options`, from `assay emit rust --driver`: what the spec's checks call,
//! answered by `elixir -r ../../../drivers/elixir/assay_driver.ex pricing.exs` over the driver protocol. Don't edit; regenerate.

/// The subject: `ASSAY_DRIVER` replaces the command.
pub const SUBJECT: assay_runtime::driver::Subject = assay_runtime::driver::Subject {
    package: "examples::pricing::options",
    command: "elixir -r ../../../drivers/elixir/assay_driver.ex pricing.exs",
    dir: env!("CARGO_MANIFEST_DIR"),
};

#[derive(Clone, Debug, PartialEq, assay_runtime::serde::Serialize, assay_runtime::serde::Deserialize)]
#[serde(crate = "assay_runtime::serde")]
pub struct Greeks {
    pub delta: f64,
    pub gamma: f64,
}

#[derive(Clone, Debug, PartialEq, assay_runtime::serde::Serialize, assay_runtime::serde::Deserialize)]
#[serde(crate = "assay_runtime::serde")]
pub struct Market {
    pub spot: f64,
    pub rate: f64,
    pub vol: f64,
}

#[derive(Clone, Debug, PartialEq, assay_runtime::serde::Serialize, assay_runtime::serde::Deserialize)]
#[serde(crate = "assay_runtime::serde")]
pub struct OptionSpec {
    pub right: Right,
    pub strike: f64,
    pub expiry: f64,
}

#[derive(Clone, Debug, PartialEq, assay_runtime::serde::Serialize, assay_runtime::serde::Deserialize)]
#[serde(crate = "assay_runtime::serde")]
pub enum PricingError {
    Expired,
}

#[derive(Clone, Debug, PartialEq, assay_runtime::serde::Serialize, assay_runtime::serde::Deserialize)]
#[serde(crate = "assay_runtime::serde")]
pub enum Right {
    Call,
    Put,
}

pub trait Pricer {
    fn price(&self, option: &OptionSpec, market: &Market) -> Result<f64, PricingError>;
    fn greeks(&self, option: &OptionSpec, market: &Market) -> Result<Greeks, PricingError>;
}

#[derive(Clone, Debug, assay_runtime::serde::Serialize)]
#[serde(crate = "assay_runtime::serde")]
pub struct Binomial {
    pub steps: u32,
}

impl Pricer for Binomial {
    fn price(&self, option: &OptionSpec, market: &Market) -> Result<f64, PricingError> {
        assay_runtime::driver::call(&SUBJECT, "Binomial", self, "price", vec![("option", assay_runtime::driver::wire(&option)), ("market", assay_runtime::driver::wire(&market))]).result("Binomial.price")
    }
    fn greeks(&self, option: &OptionSpec, market: &Market) -> Result<Greeks, PricingError> {
        assay_runtime::driver::call(&SUBJECT, "Binomial", self, "greeks", vec![("option", assay_runtime::driver::wire(&option)), ("market", assay_runtime::driver::wire(&market))]).result("Binomial.greeks")
    }
}

#[derive(Clone, Debug, assay_runtime::serde::Serialize)]
#[serde(crate = "assay_runtime::serde")]
pub struct BlackScholes {}

impl Pricer for BlackScholes {
    fn price(&self, option: &OptionSpec, market: &Market) -> Result<f64, PricingError> {
        assay_runtime::driver::call(&SUBJECT, "BlackScholes", self, "price", vec![("option", assay_runtime::driver::wire(&option)), ("market", assay_runtime::driver::wire(&market))]).result("BlackScholes.price")
    }
    fn greeks(&self, option: &OptionSpec, market: &Market) -> Result<Greeks, PricingError> {
        assay_runtime::driver::call(&SUBJECT, "BlackScholes", self, "greeks", vec![("option", assay_runtime::driver::wire(&option)), ("market", assay_runtime::driver::wire(&market))]).result("BlackScholes.greeks")
    }
}

#[derive(Clone, Debug, assay_runtime::serde::Serialize)]
#[serde(crate = "assay_runtime::serde")]
pub struct MonteCarlo {
    pub paths: u32,
    pub seed: u64,
}

impl Pricer for MonteCarlo {
    fn price(&self, option: &OptionSpec, market: &Market) -> Result<f64, PricingError> {
        assay_runtime::driver::call(&SUBJECT, "MonteCarlo", self, "price", vec![("option", assay_runtime::driver::wire(&option)), ("market", assay_runtime::driver::wire(&market))]).result("MonteCarlo.price")
    }
    fn greeks(&self, option: &OptionSpec, market: &Market) -> Result<Greeks, PricingError> {
        assay_runtime::driver::call(&SUBJECT, "MonteCarlo", self, "greeks", vec![("option", assay_runtime::driver::wire(&option)), ("market", assay_runtime::driver::wire(&market))]).result("MonteCarlo.greeks")
    }
}
