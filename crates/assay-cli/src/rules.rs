//! `assay rules`: check the spec's `rules` entries and `effects` lines against facts read from
//! the Rust code its binding names (reference §5.1, §9). `assay test` runs the same checks and
//! reports them with the others.

use super::*;
use assay_facts::rules::{Status, Verdict};
use assay_facts::Facts;

pub fn rules(args: &[String]) -> ExitCode {
    let (mut dir, mut dump, mut paths) = (None, false, Vec::new());
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--crate-dir" => dir = it.next().cloned(),
            "--facts" => dump = true,
            s if s.starts_with("--") => {
                eprintln!("unknown option {s}\n{USAGE}");
                return ExitCode::from(2);
            }
            _ => paths.push(a.clone()),
        }
    }
    let modules = match lowered_with(&paths, "rules", false, dir.as_deref().map(Path::new)) {
        Ok(m) => m,
        Err(code) => return code,
    };
    let (dir, package) = match crate_of(&modules, dir, "rules") {
        Ok(d) => d,
        Err(code) => return code,
    };
    let facts = assay_bind_rust::facts::extract(&dir, &package);
    if dump {
        return match facts {
            Ok(f) => {
                println!("{}", serde_json::to_string_pretty(&f).unwrap_or_default());
                ExitCode::SUCCESS
            }
            Err(why) => {
                eprintln!("{why}");
                ExitCode::from(2)
            }
        };
    }
    let verdicts = check(&modules, &facts);
    if verdicts.is_empty() {
        println!("no `rules` entries or `effects` lines to check");
        return ExitCode::SUCCESS;
    }
    let reports = report(&verdicts, &dir);
    if !reports.is_empty() {
        println!("{}\n", reports.trim_end());
    }
    for v in &verdicts {
        println!("{:10} {}{}", v.status.as_str(), v.name, why(v));
    }
    let count = |s: Status| verdicts.iter().filter(|v| v.status == s).count();
    let mut summary = format!("\n{} holds, {} violated", count(Status::Holds), count(Status::Violated));
    for s in [Status::Excepted, Status::Planned] {
        if count(s) > 0 {
            summary += &format!(", {} {}", count(s), s.as_str());
        }
    }
    println!("{summary}, {} unchecked", count(Status::Unchecked));
    if count(Status::Violated) > 0 {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

/// The crate to read: `--crate-dir`, or the one a `bind` block names; and its package name.
pub fn crate_of(modules: &[Lowered], dir: Option<String>, cmd: &str) -> Result<(PathBuf, String), ExitCode> {
    let Some(dir) = dir.map(PathBuf::from).or_else(|| modules.iter().find_map(|l| l.crate_dir.clone())) else {
        eprintln!("assay {cmd} needs --crate-dir DIR, or a `bind … = rust(\"DIR\")` block");
        return Err(ExitCode::from(2));
    };
    let dir = dir.canonicalize().unwrap_or(dir);
    let Some(package) = crate_name(&dir) else {
        eprintln!("{}: no Cargo.toml with a [package] name", dir.display());
        return Err(ExitCode::from(2));
    };
    Ok((dir, package))
}

/// A place in the crate (`src/lib.rs:3:1`), as a path from the working directory.
pub fn shown_path(dir: &Path, at: &str) -> String {
    let p = dir.join(at);
    std::env::current_dir()
        .ok()
        .and_then(|c| p.strip_prefix(c).ok().map(Path::to_path_buf))
        .unwrap_or(p)
        .display()
        .to_string()
}

/// Every module's verdicts, against the facts (or unchecked, with why they couldn't be read).
pub fn check(modules: &[Lowered], facts: &Result<Facts, String>) -> Vec<Verdict> {
    let facts = facts.as_ref().map_err(String::as_str);
    let mut out: Vec<Verdict> = modules.iter().flat_map(|l| l.rules.check(facts)).collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// The note after a status: what was checked, or why it wasn't.
pub fn why(v: &Verdict) -> String {
    match v.status {
        Status::Violated | Status::Excepted => {
            let n = v.sites.iter().filter(|s| !s.excepted).count();
            let e = v.sites.len() - n;
            match (n, e) {
                (0, e) => format!("  ({e} excepted site{})", if e == 1 { "" } else { "s" }),
                (n, 0) => format!("  ({n} site{})", if n == 1 { "" } else { "s" }),
                (n, e) => format!("  ({n} site{}, {e} excepted)", if n == 1 { "" } else { "s" }),
            }
        }
        _ if v.why.is_empty() => String::new(),
        _ => format!("  ({})", v.why),
    }
}

/// Where the code breaks each entry, as `assay test` reports a failed check.
pub fn report(verdicts: &[Verdict], dir: &Path) -> String {
    let shown = |file: &str| shown_path(dir, file);
    let mut out = String::new();
    for v in verdicts.iter().filter(|v| !v.sites.is_empty()) {
        out += &format!("---- {} ({}:{}:{})\n", v.name, v.at.path.display(), v.at.line, v.at.col);
        out += &format!("    {}\n", v.at.source.trim());
        for s in &v.sites {
            let tag = if s.excepted { "excepted" } else { "violated" };
            out += &format!("{tag}: {}:{}:{}: {}\n", shown(&s.at.file), s.at.line, s.at.col, s.message);
        }
        out.push('\n');
    }
    out
}
