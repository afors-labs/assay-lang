//! `assay conform`: compare the spec with the Rust code its binding names (reference §5.2).
//! The probes come from `assay_bind_rust::conform`; this compiles them against the crate in a
//! crate of their own under `target/assay/conform`, so a planned item never breaks the
//! crate's own build, and reports what rustc said against the spec.

use super::*;
use crate::report::{self, Format};
use assay_bind_rust::conform::{classify, row_tests, shim, shim_without, CompileError, Finding, Status};
use assay_check::{Analysis, FileId};
use assay_syntax::ast::{ItemKind, Member, Stmt};
use std::collections::HashMap;
use std::time::Duration;

/// Where an item, or one of its members, is declared.
pub struct SpecLoc {
    item: String,
    member: Option<String>,
    pub path: PathBuf,
    line: usize,
    col: usize,
    source: String,
}

/// Where the item `name` (qualified) is declared: its file and line.
pub fn item_site(locs: &[SpecLoc], name: &str) -> Option<(PathBuf, usize)> {
    locs.iter().find(|l| l.item == name && l.member.is_none()).map(|l| (l.path.clone(), l.line))
}

/// The items of `files` with an `@unimplemented(level)` of their own, by qualified name.
pub fn item_levels(an: &Analysis, files: &[FileId]) -> HashMap<String, Severity> {
    let mut out = HashMap::new();
    for &f in files {
        let fd = an.file(f);
        for item in &fd.parse.file.items {
            let (Some(name), Some(level)) = (
                item.kind.name(),
                item.attrs
                    .iter()
                    .find(|a| a.name.text == "unimplemented")
                    .and_then(assay_check::diagnostics::unimplemented_level),
            ) else {
                continue;
            };
            let q = if fd.package.is_empty() { name.text.clone() } else { format!("{}::{}", fd.package, name.text) };
            out.insert(q, level);
        }
    }
    out
}

/// Every named item of `files`, and its fields, variants, operations, parameters and provided
/// interfaces; a sketch's functions as items of the package.
pub fn spec_locations(an: &Analysis, files: &[FileId]) -> Vec<SpecLoc> {
    let mut out = Vec::new();
    for &f in files {
        let fd = an.file(f);
        let q = |n: &str| if fd.package.is_empty() { n.to_string() } else { format!("{}::{n}", fd.package) };
        let mut at = |item: String, member: Option<String>, start: u32| {
            let (line, col) = fd.human(start as usize);
            out.push(SpecLoc {
                item,
                member,
                path: fd.path.clone(),
                line,
                col,
                source: fd.line_text(line - 1).to_string(),
            });
        };
        for item in &fd.parse.file.items {
            if let ItemKind::Sketch { stmts, .. } = &item.kind {
                for s in stmts {
                    if let Stmt::Fn(sig) = s {
                        at(q(&sig.name.text), None, sig.name.span.start);
                    }
                }
                continue;
            }
            // A store's frames: each has a row type in the code (`orders` → `OrdersRow`).
            if let ItemKind::Store { frames, .. } = &item.kind {
                for fr in frames {
                    let rq = q(&assay_bind_rust::row_type(&fr.name.text));
                    at(rq.clone(), None, fr.name.span.start);
                    for fl in &fr.fields {
                        at(rq.clone(), Some(fl.name.text.clone()), fl.name.span.start);
                    }
                }
                continue;
            }
            let Some(name) = item.kind.name() else { continue };
            let iq = q(&name.text);
            at(iq.clone(), None, name.span.start);
            match &item.kind {
                ItemKind::Record { fields, .. } => {
                    for fl in fields {
                        at(iq.clone(), Some(fl.name.text.clone()), fl.name.span.start);
                    }
                }
                ItemKind::Enum { variants, .. } => {
                    for v in variants {
                        at(iq.clone(), Some(v.name.text.clone()), v.name.span.start);
                    }
                }
                ItemKind::Iface { members, .. } => {
                    for m in members {
                        match m {
                            Member::Fn(sig) => at(iq.clone(), Some(sig.name.text.clone()), sig.name.span.start),
                            Member::Param { name, .. } => at(iq.clone(), Some(name.text.clone()), name.span.start),
                            Member::Provides(ps) => {
                                for p in ps {
                                    at(iq.clone(), Some(p.last().text.clone()), p.span.start);
                                }
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
    }
    out
}

pub fn conform(args: &[String]) -> ExitCode {
    let (mut dir, mut paths, mut format) = (None, Vec::new(), Format::Text);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--crate-dir" => dir = it.next().cloned(),
            "--format" => match Format::parse(it.next().map(String::as_str)) {
                Ok(f) => format = f,
                Err(why) => {
                    eprintln!("{why}\n{USAGE}");
                    return ExitCode::from(2);
                }
            },
            s if s.starts_with("--") => {
                eprintln!("unknown option {s}\n{USAGE}");
                return ExitCode::from(2);
            }
            _ => paths.push(a.clone()),
        }
    }
    let modules = match lowered_with(&paths, "conform", true, dir.as_deref().map(Path::new)) {
        Ok(m) => m,
        Err(code) => return code,
    };
    let Some(dir) = dir.map(PathBuf::from).or_else(|| modules.iter().find_map(|l| l.crate_dir.clone())) else {
        eprintln!("assay conform needs --crate-dir DIR, or a `bind … = rust(\"DIR\")` block");
        return ExitCode::from(2);
    };
    let dir = dir.canonicalize().unwrap_or(dir);
    let Some(package) = crate_name(&dir) else {
        eprintln!("{}: no Cargo.toml with a [package] name", dir.display());
        return ExitCode::from(2);
    };
    let mut failed = false;
    let (mut all, mut counts) = (Vec::new(), Vec::new());
    for l in &modules {
        let (items, findings) = match compare(l, &dir, &package) {
            Ok(r) => r,
            Err(why) => {
                eprintln!("{why}");
                return ExitCode::from(2);
            }
        };
        if format.is_text() {
            failed |= report(l, &items, &findings);
        } else {
            let found = found(l, &findings, &dir);
            failed |= found.iter().any(|f| f.severity == Severity::Error);
            all.extend(found);
            let (n, ok, planned, partly, differ) = summary(&items, &findings);
            counts.push(serde_json::json!({
                "items": n, "conform": ok, "planned": planned, "partly_planned": partly, "differ": differ,
            }));
        }
    }
    match format {
        Format::Text => {}
        Format::Json => report::print(&report::json_with(serde_json::json!({ "projects": counts }), &all)),
        Format::Sarif => report::print(&report::sarif("conform", &all)),
    }
    if failed {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

/// Compares one project's items with the crate in `dir` (Cargo package `package`): the items
/// compared, by qualified name, and what was found.
pub fn compare(l: &Lowered, dir: &Path, package: &str) -> Result<(Vec<String>, Vec<Finding>), String> {
    let opts = l.rust_options(&package.replace('-', "_"));
    let first = shim(&l.module, &opts);
    let mut items: Vec<String> = first.probes.iter().map(|p| p.item.clone()).collect();
    items.sort();
    items.dedup();
    // rustc stops at names it can't resolve, before types: each pass leaves out what the last
    // found missing, until a pass finds nothing new missing.
    let mut skip: Vec<String> = Vec::new();
    let mut findings: Vec<Finding> = Vec::new();
    for _ in 0..4 {
        let s = shim_without(&l.module, &opts, &skip);
        let found = classify(&s, &compile(dir, package, &s.code, l.conform_timeout)?);
        let missing: Vec<String> = found
            .iter()
            .filter(|f| f.member.is_none() && f.status == Status::Planned)
            .map(|f| f.item.clone())
            .collect();
        if missing.is_empty() {
            findings.extend(found);
            break;
        }
        findings.extend(found.into_iter().filter(|f| f.member.is_none() && f.status == Status::Planned));
        skip.extend(missing);
    }
    // What a row says about its table, key and unique columns: asked of a row, in a test.
    // Only what makes a row unusable leaves it out (not a note about its enum: C005).
    let rows: Vec<String> =
        findings.iter().filter(|f| f.status != Status::More).map(|f| f.item.clone()).chain(skip).collect();
    let (code, left_out) = row_tests(&l.module, &opts, &rows);
    for note in left_out {
        eprintln!("note: {note}");
    }
    if let Some(code) = code {
        findings.extend(row_answers(dir, package, &code, l.conform_timeout)?);
    }
    Ok((items, findings))
}

/// What `findings` say the code lacks, as the emitter takes it.
pub fn planned(findings: &[Finding]) -> Vec<(String, Option<String>)> {
    findings
        .iter()
        .filter(|f| f.status == Status::Planned)
        .map(|f| (assay_ir::short(&f.item).to_string(), f.member.clone()))
        .collect()
}

/// Runs the row tests and reads what they print: a `Finding` for each answer that differs.
fn row_answers(dir: &Path, package: &str, code: &str, limit: Duration) -> Result<Vec<Finding>, String> {
    let out = shim_crate(dir, package, code, &["test", "--lib", "--", "--nocapture", "--test-threads=1"], limit)?;
    let text = String::from_utf8_lossy(&out.stdout);
    let found: Vec<Finding> = text
        .lines()
        // The test harness may have printed `test rowN ... ` on the same line first.
        .filter_map(|l| l.split_once("ASSAY-ROW\t").map(|(_, rest)| rest))
        .filter_map(|l| {
            let mut p = l.splitn(3, '\t');
            let (item, member, msg) = (p.next()?, p.next()?, p.next()?);
            let own = assay_ir::short(item);
            let message = match member {
                "table" => format!("`{own}` {msg}"),
                _ => format!("`{own}`: {msg}"),
            };
            Some(Finding { item: item.into(), member: Some(member.into()), status: Status::Differs, message })
        })
        .collect();
    if !out.status.success() && found.is_empty() {
        return Err(format!(
            "the row tests failed to run:\n{}{}",
            String::from_utf8_lossy(&out.stderr),
            text.lines().filter(|l| l.contains("panicked")).collect::<Vec<_>>().join("\n")
        ));
    }
    Ok(found)
}

/// Writes the shim crate with `code` and runs `cargo args…` in it.
///
/// Cargo runs in its own process group, and a run that takes longer than `limit` is killed with
/// everything it started (a `key()` that never returns is a test binary, not cargo), and is an error.
fn shim_crate(
    dir: &Path,
    package: &str,
    code: &str,
    args: &[&str],
    limit: Duration,
) -> Result<std::process::Output, String> {
    let shim_dir = dir.join("target/assay/conform");
    std::fs::create_dir_all(shim_dir.join("src")).map_err(|e| format!("{}: {e}", shim_dir.display()))?;
    let mut deps = toml::map::Map::new();
    let mut me = toml::map::Map::new();
    me.insert("path".into(), dir.display().to_string().into());
    deps.insert(package.into(), toml::Value::Table(me));
    // The runtime, as the crate depends on it (its types appear in signatures).
    if let Some(rt) = runtime_dep(dir) {
        deps.insert("assay-runtime".into(), rt);
    }
    let manifest = toml::toml! {
        [package]
        name = "assay-conform"
        version = "0.0.0"
        edition = "2021"
        publish = false

        [workspace]
    };
    let mut manifest = toml::Value::Table(manifest);
    manifest.as_table_mut().expect("a table").insert("dependencies".into(), toml::Value::Table(deps));
    let write = |p: PathBuf, t: &str| std::fs::write(&p, t).map_err(|e| format!("{}: {e}", p.display()));
    write(shim_dir.join("Cargo.toml"), &toml::to_string(&manifest).expect("toml"))?;
    write(shim_dir.join("src/lib.rs"), code)?;
    if let Ok(lock) = std::fs::read_to_string(dir.join("Cargo.lock")) {
        write(shim_dir.join("Cargo.lock"), &lock)?;
    }
    let mut cmd = std::process::Command::new("cargo");
    // The manifest goes after the subcommand, before any `--` the arguments carry.
    cmd.arg(args[0]).arg("--manifest-path").arg(shim_dir.join("Cargo.toml")).args(&args[1..]);
    if std::env::var_os("CARGO_TARGET_DIR").is_none() {
        cmd.env("CARGO_TARGET_DIR", dir.join("target"));
    }
    run_limited(cmd, limit, args[0])
}

/// Why [`run_in_group`] gave no output.
pub(crate) enum GroupError {
    Spawn(std::io::Error),
    TimedOut,
}

/// The most of a child's stdout or stderr kept; the rest is read and dropped so the child never blocks.
const CAPTURE_LIMIT: usize = 64 << 20;

/// Runs `cmd` in a process group of its own (stdin closed, stdout and stderr captured), and
/// kills the whole group if it takes longer than `limit`, so nothing it started is left running.
pub(crate) fn run_in_group(
    mut cmd: std::process::Command,
    limit: Duration,
) -> Result<std::process::Output, GroupError> {
    use std::io::Read;
    use std::os::unix::process::CommandExt;
    use std::process::Stdio;
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).process_group(0);
    let mut child = cmd.spawn().map_err(GroupError::Spawn)?;
    let group = child.id();
    let drain = |r: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut r) = r {
                let mut chunk = [0u8; 8192];
                while let Ok(n) = r.read(&mut chunk) {
                    if n == 0 {
                        break;
                    }
                    let room = CAPTURE_LIMIT.saturating_sub(buf.len());
                    buf.extend_from_slice(&chunk[..n.min(room)]);
                }
            }
            buf
        })
    };
    let out = drain(child.stdout.take().map(|r| Box::new(r) as Box<dyn Read + Send>));
    let err = drain(child.stderr.take().map(|r| Box::new(r) as Box<dyn Read + Send>));
    let start = std::time::Instant::now();
    let status = loop {
        match child.try_wait().map_err(GroupError::Spawn)? {
            Some(s) => break s,
            None if start.elapsed() > limit => {
                // Only the group this started: its pid is the group's id.
                let _ = std::process::Command::new("kill").args(["-KILL", "--", &format!("-{group}")]).status();
                let _ = child.kill();
                let _ = child.wait();
                return Err(GroupError::TimedOut);
            }
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    };
    Ok(std::process::Output { status, stdout: out.join().unwrap_or_default(), stderr: err.join().unwrap_or_default() })
}

/// Runs `cmd`, killing its process group if it takes longer than `limit`.
fn run_limited(cmd: std::process::Command, limit: Duration, what: &str) -> Result<std::process::Output, String> {
    run_in_group(cmd, limit).map_err(|e| match e {
        GroupError::Spawn(e) => format!("cargo: {e}"),
        GroupError::TimedOut => format!(
            "`cargo {what}` on the conform probe crate took more than {} s and was stopped. Something in the \
             crate may not return (a `key()` or `unique()` that loops?), or the build is just big: \
             `[check] conform_timeout = SECONDS` in assay.toml sets the limit",
            limit.as_secs()
        ),
    })
}

/// Writes the shim crate beside the crate's build output, checks it, and returns the errors
/// in the shim. An error in the crate itself stops here: it has to build first.
fn compile(dir: &Path, package: &str, code: &str, limit: Duration) -> Result<Vec<CompileError>, String> {
    let out = shim_crate(dir, package, code, &["check", "--message-format=json"], limit)?;
    let mut errors = Vec::new();
    let mut theirs = Vec::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else { continue };
        if v["reason"] != "compiler-message" || v["message"]["level"] != "error" {
            continue;
        }
        let m = &v["message"];
        if v["target"]["name"] != "assay_conform" {
            theirs.push(m["rendered"].as_str().unwrap_or("").to_string());
            continue;
        }
        let Some(span) = m["spans"].as_array().and_then(|s| s.iter().find(|s| s["is_primary"] == true)) else {
            continue;
        };
        errors.push(CompileError {
            code: m["code"]["code"].as_str().map(str::to_string),
            message: m["message"].as_str().unwrap_or("").to_string(),
            line: span["line_start"].as_u64().unwrap_or(0) as usize,
            label: span["label"].as_str().map(str::to_string),
            notes: m["spans"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|s| s["is_primary"] != true)
                .filter_map(|s| s["label"].as_str().map(str::to_string))
                .collect(),
        });
    }
    if !theirs.is_empty() {
        return Err(format!(
            "{}: the crate doesn't build, so it can't be compared with the spec:\n\n{}",
            dir.display(),
            theirs.join("\n")
        ));
    }
    if !out.status.success() && errors.is_empty() {
        return Err(format!("cargo check failed:\n{}", String::from_utf8_lossy(&out.stderr)));
    }
    Ok(errors)
}

/// The crate's `assay-runtime` dependency, with a relative path made absolute.
fn runtime_dep(dir: &Path) -> Option<toml::Value> {
    let text = std::fs::read_to_string(dir.join("Cargo.toml")).ok()?;
    let v: toml::Value = toml::from_str(&text).ok()?;
    let mut rt = ["dependencies", "dev-dependencies"].iter().find_map(|t| v.get(t)?.get("assay-runtime").cloned())?;
    if let Some(t) = rt.as_table_mut() {
        if let Some(p) = t.get("path").and_then(|p| p.as_str()) {
            let abs = dir.join(p);
            let abs = abs.canonicalize().unwrap_or(abs);
            t.insert("path".into(), abs.display().to_string().into());
        }
        // A dev-dependency's features and optional flags stay as they are.
        t.remove("optional");
    }
    Some(rt)
}

/// How serious a finding is, and its code: planned is what `[check] unimplemented` says (the
/// item's own `@unimplemented` first), a difference is an error, more in the code a note.
fn classify_finding(l: &Lowered, f: &Finding) -> (Severity, &'static str) {
    match f.status {
        Status::Planned => (l.item_unimplemented.get(&f.item).copied().unwrap_or(l.unimplemented), "C001"),
        Status::Differs => (Severity::Error, "C004"),
        Status::More => (Severity::Info, "C005"),
    }
}

/// Where the spec declares what a finding is about: the member, else the item.
fn spec_loc<'a>(l: &'a Lowered, f: &Finding) -> Option<&'a SpecLoc> {
    let member = f.member.as_deref().map(|m| assay_ir::short(m).to_string());
    l.locs
        .iter()
        .find(|x| x.item == f.item && x.member == member)
        .or_else(|| l.locs.iter().find(|x| x.item == f.item && x.member.is_none()))
}

/// The findings in the shared shape, at their place in the spec, with the crate compared as the
/// related location (the probes are compiled in a crate of their own, so there is no code line).
pub fn found(l: &Lowered, findings: &[Finding], dir: &Path) -> Vec<report::Found> {
    findings
        .iter()
        .map(|f| {
            let (sev, code) = classify_finding(l, f);
            let manifest = dir.join("Cargo.toml");
            let f2 = match spec_loc(l, f) {
                Some(x) => report::Found::new(x.path.clone(), x.line, x.col, sev, code, f.message.clone()),
                None => report::Found::new(manifest.clone(), 1, 1, sev, code, f.message.clone()),
            };
            f2.related(manifest, 1, 1, "the Rust crate compared with the spec")
        })
        .collect()
}

/// The numbers of the summary line: items, conforming, planned, partly planned, differing.
fn summary(items: &[String], findings: &[Finding]) -> (usize, usize, usize, usize, usize) {
    let whole = |st: Status| {
        findings.iter().filter(|f| f.member.is_none() && f.status == st).map(|f| f.item.as_str()).collect::<Vec<_>>()
    };
    let planned = whole(Status::Planned);
    let differ: Vec<&str> = findings.iter().filter(|f| f.status == Status::Differs).map(|f| f.item.as_str()).collect();
    let partly: Vec<&str> = findings
        .iter()
        .filter(|f| f.member.is_some() && f.status == Status::Planned && !differ.contains(&f.item.as_str()))
        .map(|f| f.item.as_str())
        .collect();
    let count = |xs: &[&str]| {
        let mut v = xs.to_vec();
        v.sort();
        v.dedup();
        v.len()
    };
    let (p, d, pp) = (count(&planned), count(&differ), count(&partly));
    let ok = items.len() - count(&[planned.clone(), differ.clone(), partly.clone()].concat());
    (items.len(), ok, p, pp, d)
}

/// Prints the findings against the spec and a summary; true if any should fail the run.
pub fn report(l: &Lowered, items: &[String], findings: &[Finding]) -> bool {
    let mut failed = false;
    for f in findings {
        let (sev, code) = classify_finding(l, f);
        failed |= sev == Severity::Error;
        let name = match sev {
            Severity::Error => "error",
            Severity::Warning => "warning",
            _ => "info",
        };
        println!("{name}[{code}]: {}", f.message);
        match spec_loc(l, f) {
            Some(x) => {
                println!("  --> {}:{}:{}", shown(&x.path), x.line, x.col);
                println!("   | {}\n", x.source);
            }
            None => println!(),
        }
    }
    let (n, ok, p, pp, d) = summary(items, findings);
    println!("{n} items: {ok} conform, {p} planned, {pp} partly planned, {d} differ");
    failed
}
