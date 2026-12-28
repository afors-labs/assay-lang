//! What emitted tests run on (reference §8.5–§8.7, §12).
//!
//! An emitted test builds a [`Config`], then calls [`check`] with a body that draws its
//! inputs from generators ([`gen`]), evaluates the law with [`tol`] and [`rel`], and returns
//! `Ok(())` or a [`Stop`]. The runner tries edge cases first, then seeded random cases, and
//! shrinks the first failure to a small counterexample. The [`Verdict`] says whether the
//! entry holds, is violated or is vacuous, with the seed and choices to replay it.
//!
//! ```
//! use assay_runtime::{check, ensure, gen::Float, tol::Tol, Config};
//!
//! let cfg = Config::gate("examples::maths", "square_is_nonnegative", "rust");
//! let v = check("square_is_nonnegative", &cfg, |case| {
//!     let x = case.input("x", &Float::any())?;
//!     ensure(Tol::abs(0.0).ge(x * x, 0.0), || format!("{x}² < 0"))
//! });
//! v.assert();
//! ```

pub mod check;
pub mod date;
pub mod dec;
pub mod delivery;
pub mod driver;
pub mod gen;
pub mod lin;
pub mod record;
pub mod rel;
mod shrink;
pub mod source;
pub mod stat;
pub mod tol;
pub mod world;

pub use check::{assume, check, ensure, fail, used, Case, Config, SoftLimit, Status, Stop, Verdict};
pub use date::Date;
pub use dec::Dec;
pub use source::Source;
pub use world::{Db, Row, StoreError, Tx, World};

// For code the binding generates (driver proxies derive these through the runtime, so a
// harness crate depends on the runtime alone).
pub use serde;
pub use serde_json;

/// `measure(cmd)` (reference §10): runs the command with `sh -c` in the current directory and
/// reads one number from the last non-empty line of its output (a trailing `%` is allowed).
pub fn measure(cmd: &str) -> Result<f64, Stop> {
    let out = std::process::Command::new("sh")
        .arg("-c")
        .arg(cmd)
        .output()
        .map_err(|e| fail(format!("`{cmd}` didn't run: {e}")))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let tail: Vec<&str> = err.lines().rev().take(3).collect();
        return Err(fail(format!(
            "`{cmd}` exited with {}: {}",
            out.status,
            tail.into_iter().rev().collect::<Vec<_>>().join(" / ")
        )));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let last = text.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("");
    last.split_whitespace()
        .rev()
        .find_map(|w| w.strip_suffix('%').unwrap_or(w).parse::<f64>().ok().filter(|f| f.is_finite()))
        .ok_or_else(|| fail(format!("`{cmd}`: no number on its last line ({last:?})")))
}

/// The generator version. Any change to what a seed produces (the RNG, a catalogue, a
/// mapping from choices to values) bumps it; `assay.lock` pins it (§12.3).
pub const GEN_VERSION: u32 = 4;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measure_rejects_non_finite_and_double_percent() {
        assert_eq!(measure("echo 'elapsed 42.5%'").unwrap(), 42.5);
        assert!(measure("echo 'NaN'").is_err());
        assert!(measure("echo 'inf'").is_err());
        assert!(measure("echo '-inf'").is_err());
        assert!(measure("echo '50%%'").is_err());
    }
}
