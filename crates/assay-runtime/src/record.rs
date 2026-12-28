//! What a run leaves on disk (reference §12): verdict records and the regression corpus.
//!
//! **Verdict records** are one JSON file per entry and binding,
//! `DIR/<package>/<entry>.<binding>.json`, with the package's `::` written as `.`.
//! `assay test` reads them to report each check.
//!
//! **The regression corpus** is one committed file per crate, `assay.regressions`, with one
//! JSON object per line:
//!
//! ```text
//! {"package":"examples::shop::checkout","entry":"idempotent","binding":"rust","gen_version":2,"choices":"0.3.1","run_seed":7,"message":"…"}
//! ```
//!
//! Explore runs append the shrunk counterexamples they find, so a merge only adds lines.
//! Every run replays an entry's lines before its generated cases. Choices mean something only
//! to the generator version that recorded them, so a line from another version is skipped
//! and counted.

use std::fs;
use std::io::{self, Write};
use std::path::Path;

use crate::check::{Counterexample, Verdict};

/// The corpus file's name, beside the crate's `Cargo.toml`.
pub const CORPUS: &str = "assay.regressions";

/// One counterexample in the corpus.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Regression {
    pub package: String,
    pub entry: String,
    pub binding: String,
    pub gen_version: u32,
    pub choices: String,
    /// The run seed of the explore run that found it.
    pub run_seed: u64,
    /// What failed then, for people reading the file.
    pub message: String,
}

/// The corpus's lines for one entry, in file order. A missing file is an empty corpus; a
/// line that doesn't parse is reported on stderr and skipped.
pub fn load(path: &Path, package: &str, entry: &str, binding: &str) -> Vec<Regression> {
    let Ok(text) = fs::read_to_string(path) else { return Vec::new() };
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        match serde_json::from_str::<Regression>(line) {
            Ok(r) if r.package == package && r.entry == entry && r.binding == binding => out.push(r),
            Ok(_) => {}
            Err(e) => eprintln!("assay: {}:{}: not a regression case ({e})", path.display(), i + 1),
        }
    }
    out
}

/// Appends a counterexample, unless the corpus already has those choices for the entry.
/// Returns whether it was added.
pub fn add(path: &Path, v: &Verdict, cx: &Counterexample) -> io::Result<bool> {
    let known = load(path, &v.package, &v.entry, &v.binding);
    if known.iter().any(|r| r.choices == cx.choices && r.gen_version == v.gen_version) {
        return Ok(false);
    }
    let r = Regression {
        package: v.package.clone(),
        entry: v.entry.clone(),
        binding: v.binding.clone(),
        gen_version: v.gen_version,
        choices: cx.choices.clone(),
        run_seed: v.run_seed,
        message: cx.message.lines().next().unwrap_or("").to_string(),
    };
    let mut line = serde_json::to_string(&r).expect("regressions serialise");
    line.push('\n');
    // One write of one line in append mode, so tests running in parallel don't interleave.
    let mut f = fs::OpenOptions::new().create(true).append(true).open(path)?;
    f.write_all(line.as_bytes())?;
    Ok(true)
}

/// Writes the verdict to `dir/<package>/<entry>.<binding>.json`.
pub fn write(dir: &Path, v: &Verdict) -> io::Result<()> {
    let dir = dir.join(v.package.replace("::", "."));
    fs::create_dir_all(&dir)?;
    let binding = v.binding.replace("::", ".").replace(['/', '\\'], "_");
    fs::write(dir.join(format!("{}.{}.json", v.entry, binding)), v.json())
}
