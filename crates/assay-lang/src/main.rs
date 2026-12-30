//! `assay check <paths>`: report diagnostics. `assay graph <paths>`: draw the spec's graphs.
//! `assay fmt <paths>`: lay specs out one way. `assay explain <word>`: document a keyword or
//! std name.

use assay_check::diagnostics::Severity;
use assay_check::lints;
use assay_check::project::{Key, EDITIONS, MANIFEST};
use assay_check::vocab::{self, vocab};
use assay_check::{Project, Workspace};
use assay_graph::contract_map::{self, contract_map, ContractMap};
use assay_graph::flow::{self, Flow};
use assay_graph::system_map::system_map;
use report::{Format, Found};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

mod conform;
mod coverage;
mod diff;
mod draft;
mod mcp;
mod report;
mod rules;

const USAGE: &str = "usage:
  assay check [file-or-dir]...   report errors and warnings in .assay files (default: .)
      --fix                      apply the fixes that are certainly right, then report what's left
      --format text|json|sarif   how to report (default text; sarif for code-scanning tools)
  assay graph [file-or-dir]...   draw the spec's graphs (default: all, as text)
      --view V                   system (every package at once), contracts (one map per package), flow (what
                                 happens to one thing as people use the screens), interfaces, structure,
                                 machines, layers, matrix, screens, forms, navigation (repeatable)
      --format F                 text (default), dot, mermaid, json, svg
      --html FILE                write one HTML page with every graph drawn
      --out DIR                  write one file per graph instead of printing
  assay ir <file>...             show the checks lowered to the core IR (what tests are made from)
      --format F                 text (default), json
  assay emit rust <file>...      write the checks as Rust tests over assay-runtime
      --crate NAME               the crate under test (required)
      --stubs                    write the Rust items the spec implies instead, to implement
      --driver CMD               write those items as proxies for a subject in another language:
                                 CMD runs it, and each call goes to it over the driver protocol
      --out FILE                 write to FILE instead of printing
  assay test <file>... --crate-dir DIR
                                 emit the checks into DIR/tests/assay.rs, run them with cargo, and
                                 report each check: holds, violated, vacuous or unchecked; `rules` and
                                 `effects` are checked against the code too (as `assay rules` does)
      --seed N                   explore with run seed N; counterexamples go to DIR/assay.regressions
      --cases N                  cases per check (default 256)
      --format text|json|sarif   how to report (default text); json and sarif list the findings in one shape
  assay conform <file>...        compare the spec with the Rust code its `bind` block names: what
                                 conforms, what's planned (not in the code yet) and what differs
      --crate-dir DIR            the crate, if no `bind … = rust(\"DIR\")` block names it
      --format text|json|sarif   how to report (default text); json and sarif list the findings in one shape
  assay rules <file>...          check the spec's `rules` and `effects` against facts read from the Rust
                                 code its `bind` block names (needs rust-analyzer)
      --crate-dir DIR            the crate, if no `bind … = rust(\"DIR\")` block names it
      --facts                    print the facts read from the code, as JSON
      --format text|json|sarif   how to report (default text); json and sarif list the findings in one shape
  assay coverage <file>...       how much of the Rust code the spec covers, from the same facts: what
                                 it names, what that code uses, and what neither (with its effects)
      --crate-dir DIR            the crate, if no `bind … = rust(\"DIR\")` block names it
      --all                      list every type, trait and function, not only what isn't covered
      --min PERCENT              exit 1 and list the uncovered public items if less than PERCENT
                                 (0-100) of the `pub` ones are covered or reached (default:
                                 `[check] coverage_min` in assay.toml)
      --format text|json|sarif   how to report (default text); json and sarif list the findings in one shape
  assay diff BASE [HEAD] [PATH...]
                                 classify what changed in the specs between two git revs (HEAD defaults to
                                 the working tree): strengthening, neutral, additive, weakening, breaking
                                 or unclassified, per entry; a weakening or breaking one whose bound code
                                 changed in the same diff is flagged (D001). Paths limit the spec files
                                 read; put a path that is also a rev name after `--`
      --format text|json|sarif   how to report (default text)
      --fail-on weakening|breaking  also exit 1 for these (default: only what is flagged); `weakening`
                                 includes unclassified changes, which may hide a weakening
      --code, --no-code          flag against the code (default: on when HEAD is a rev)
  assay draft --from-code DIR    write a first spec for the Rust crate in DIR, from its public items and
                                 the code facts: no rules or effects claimed, what the code does as comments
      --package NAME             the package, if DIR holds several (a workspace)
      --out FILE                 write to FILE (default: print); refuses if FILE exists
      --force                    overwrite FILE with a new draft
  assay mcp                      serve assay's commands as tools over the Model Context Protocol (JSON-RPC on
                                 stdin and stdout), for an AI client: check, conform, rules, coverage, test and
                                 draft_from_code, with the reference and codes as resources. A client config:
                                 {\"command\": \"assay\", \"args\": [\"mcp\", \"--root\", \"/path/to/project\"]}
      --root DIR                 the project directory every path must stay inside (default: .)
      --pass-env NAME            let NAME through to the tools' child processes (repeatable); they
                                 otherwise get only PATH, HOME, the toolchain and build settings
  assay fmt [file-or-dir]...     format .assay files in place (default: .)
      --check                    only list the files that would change; exit 1 if any
  assay explain <word>           explain a keyword, std function, attribute, effect or lint
  assay lints                    list the lints by category, with their default levels
  assay keywords                 list the 45 keywords with one line each";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(|s| s.as_str()) {
        Some("--help" | "-h" | "help") => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        Some("--version" | "-V") => {
            println!("assay {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Some("check") if args.len() > 1 => check(&args[1..]),
        Some("check") => check(&[".".to_string()]),
        Some("graph") => graph(&args[1..]),
        Some("fmt") => fmt(&args[1..]),
        Some("ir") => ir(&args[1..]),
        Some("emit") => emit(&args[1..]),
        Some("test") => test(&args[1..]),
        Some("conform") => conform::conform(&args[1..]),
        Some("rules") => rules::rules(&args[1..]),
        Some("diff") => diff::diff(&args[1..]),
        Some("coverage") => coverage::coverage(&args[1..]),
        Some("draft") => draft::draft(&args[1..]),
        Some("mcp") => mcp::mcp(&args[1..]),
        Some("explain") if args.len() == 2 => explain(&args[1]),
        Some("lints") => list_lints(),
        Some("keywords") => keywords(),
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

/// Formats spec files in place, or with `--check` lists those that would change.
fn fmt(args: &[String]) -> ExitCode {
    let check = args.iter().any(|a| a == "--check");
    let mut paths: Vec<String> = args.iter().filter(|a| *a != "--check").cloned().collect();
    if let Some(bad) = paths.iter().find(|a| a.starts_with("--")) {
        eprintln!("unknown option {bad}\n{USAGE}");
        return ExitCode::from(2);
    }
    if paths.is_empty() {
        paths.push(".".into());
    }
    let mut files = Vec::new();
    for p in &paths {
        if !Path::new(p).exists() {
            eprintln!("{p}: no such file or directory");
            return ExitCode::from(2);
        }
        collect(Path::new(p), &mut files, true);
    }
    let (mut changed, mut failed) = (0, 0);
    for (f, _) in &files {
        let Ok(src) = std::fs::read_to_string(f) else { continue };
        match assay_syntax::format::format(&src) {
            Err(e) => {
                failed += 1;
                eprintln!("{}: not formatted: {e}", shown(f));
            }
            Ok(out) if out != src => {
                changed += 1;
                if check {
                    println!("{}", shown(f));
                } else if let Err(e) = std::fs::write(f, out) {
                    eprintln!("{}: {e}", shown(f));
                    failed += 1;
                }
            }
            Ok(_) => {}
        }
    }
    let verb = if check { "would change" } else { "formatted" };
    println!(
        "{} files: {changed} {verb}{}",
        files.len(),
        if failed > 0 { format!(", {failed} not formatted") } else { String::new() }
    );
    if failed > 0 || (check && changed > 0) {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

/// The canonical root `assay mcp` confines its children to (`ASSAY_CONFINE`), if it set one.
/// Only that server sets it; nothing a client sends can.
fn confine_root() -> Option<PathBuf> {
    std::env::var_os("ASSAY_CONFINE").filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// Whether `p` may be read under the confinement: always, outside MCP mode; inside it, only if
/// its real path is under the root. A refusal is noted on stderr.
fn confined(p: &Path) -> bool {
    let Some(root) = confine_root() else { return true };
    match p.canonicalize() {
        Ok(real) if real.starts_with(&root) => true,
        _ => {
            eprintln!("{}: skipped, it is outside the root", shown(p));
            false
        }
    }
}

/// Collects spec files. `explicit` is true for a file named on the command line. Under
/// `ASSAY_CONFINE` (MCP mode) a symlinked directory is not entered, and a path whose real path
/// leaves the root is skipped.
fn collect(p: &Path, out: &mut Vec<(PathBuf, bool)>, explicit: bool) {
    if !confined(p) {
        return;
    }
    if p.is_dir() {
        let mut entries: Vec<PathBuf> =
            std::fs::read_dir(p).map(|r| r.filter_map(|e| e.ok().map(|e| e.path())).collect()).unwrap_or_default();
        entries.sort();
        for e in entries {
            let name = e.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            if confine_root().is_some() && e.symlink_metadata().is_ok_and(|m| m.file_type().is_symlink()) && e.is_dir()
            {
                eprintln!("{}: skipped, a symlinked directory", shown(&e));
                continue;
            }
            if e.is_dir()
                && (name.starts_with('.')
                    || matches!(name.as_str(), "target" | "node_modules" | "venv" | "__pycache__"))
            {
                continue;
            }
            collect(&e, out, false);
        }
    } else if p.extension().is_some_and(|x| x == "assay") {
        out.push((p.canonicalize().unwrap_or_else(|_| p.to_path_buf()), explicit));
    }
}

fn shown(p: &Path) -> String {
    let cwd = std::env::current_dir().ok().and_then(|c| c.canonicalize().ok());
    match cwd.as_deref().and_then(|c| p.strip_prefix(c).ok()) {
        Some(r) => r.display().to_string(),
        None => p.display().to_string(),
    }
}

/// Reads the spec files under `paths` into projects (reference §2). Returns the workspace, the
/// files read and how many files a manifest left out.
/// The workspace, each file read (and whether a manifest covers it), and how many were left out.
type Loaded = (Workspace, Vec<(PathBuf, bool)>, usize);

fn load(paths: &[String]) -> Result<Loaded, ExitCode> {
    let mut files = Vec::new();
    for p in paths {
        let path = Path::new(p);
        if !path.exists() {
            eprintln!("{p}: no such file or directory");
            return Err(ExitCode::from(2));
        }
        collect(path, &mut files, true);
    }
    let mut ws = Workspace::new();
    let mut skipped_excluded = 0;
    let mut batch: Vec<(PathBuf, String, bool)> = Vec::new();
    let mut roots: std::collections::BTreeSet<PathBuf> = std::collections::BTreeSet::new();
    let mut seen: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
    for (f, explicit) in &files {
        seen.insert(f.clone());
        // A directory walk skips files a manifest leaves out; a named file is always checked.
        let key = ws.key_for(f);
        let loose = matches!(key, Key::Loose(_));
        let under_manifest = f.ancestors().skip(1).any(|d| d.join(MANIFEST).is_file());
        if loose && under_manifest && !explicit {
            skipped_excluded += 1;
            continue;
        }
        if let Key::Root(r) = key {
            roots.insert(r);
        }
        match std::fs::read_to_string(f) {
            Ok(text) => batch.push((f.clone(), text, true)),
            Err(e) => eprintln!("{}: {e}", shown(f)),
        }
    }
    // A file named on its own is read with the rest of its project, so the names it uses from
    // other files resolve. Only the files asked for are reported.
    let mut context = Vec::new();
    for r in &roots {
        collect(r, &mut context, false);
    }
    for (f, _) in context {
        if seen.contains(&f) || matches!(ws.key_for(&f), Key::Loose(_)) {
            continue;
        }
        if let Ok(text) = std::fs::read_to_string(&f) {
            batch.push((f, text, false));
        }
    }
    ws.set_files(batch);
    Ok((ws, files, skipped_excluded))
}

fn check(args: &[String]) -> ExitCode {
    let mut paths: Vec<String> = Vec::new();
    let (mut fix, mut format) = (false, Format::Text);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--fix" => fix = true,
            "--format" => match Format::parse(it.next().map(|s| s.as_str())) {
                Ok(f) => format = f,
                Err(why) => {
                    eprintln!("{why}\n{USAGE}");
                    return ExitCode::from(2);
                }
            },
            bad if bad.starts_with("--") => {
                eprintln!("unknown option {bad}\n{USAGE}");
                return ExitCode::from(2);
            }
            p => paths.push(p.to_string()),
        }
    }
    if paths.is_empty() {
        paths.push(".".to_string());
    }
    if fix {
        match apply_fixes(&paths) {
            Ok((0, _)) => {}
            Ok((n, files)) => eprintln!(
                "fixed {n} {} in {files} file{}",
                if n == 1 { "finding" } else { "findings" },
                if files == 1 { "" } else { "s" }
            ),
            Err(code) => return code,
        }
    }
    let (ws, files, skipped_excluded) = match load(&paths) {
        Ok(x) => x,
        Err(code) => return code,
    };
    let asked: std::collections::HashSet<&PathBuf> = files.iter().map(|(f, _)| f).collect();
    let (mut errors, mut warnings, mut checked) = (0, 0, 0);
    let mut found: Vec<Found> = Vec::new();
    let mut projects: Vec<&Project> = ws.projects.values().collect();
    projects.sort_by(|a, b| a.root.cmp(&b.root));
    for proj in &projects {
        if let (Some(root), Some(err)) = (&proj.root, &proj.manifest_error) {
            errors += 1;
            found.push(Found::new(root.join(MANIFEST), 1, 1, Severity::Error, "E002", err.clone()));
        }
        if !proj.checked() && format.is_text() {
            println!(
                "note: skipped {} files in {}: edition {} (this tool checks editions {})\n",
                proj.an.file_ids().len(),
                shown(proj.root.as_deref().unwrap_or(Path::new("."))),
                proj.manifest.edition.as_deref().unwrap_or(""),
                EDITIONS.join(" and ")
            );
        }
    }
    for (proj, id) in ws.all_files() {
        if !proj.checked() || !asked.contains(&proj.an.file(id).path) {
            continue;
        }
        checked += 1;
        let fd = proj.an.file(id);
        for d in proj.diagnostics(id) {
            match d.severity {
                Severity::Error => errors += 1,
                Severity::Warning => warnings += 1,
                Severity::Info => {}
                // Hints are for the editor.
                Severity::Hint => continue,
            }
            let (line, col) = fd.human(d.span.start as usize);
            let mut f = Found::new(fd.path.clone(), line, col, d.severity, d.code, d.message.clone());
            f.end = fd.human(d.span.end as usize);
            f.source = fd.line_text(line - 1).to_string();
            found.push(f);
        }
    }
    match format {
        Format::Json => report::print(&found.iter().map(Found::json).collect::<serde_json::Value>()),
        Format::Sarif => report::print(&report::sarif("check", &found)),
        Format::Text => {
            for f in &found {
                let mut lines = f.message.lines();
                println!("{}[{}]: {}", f.sev_name(), f.code, lines.next().unwrap_or(""));
                if f.source.is_empty() {
                    println!("  --> {}\n", shown(&f.path));
                    continue;
                }
                println!("  --> {}:{}:{}", shown(&f.path), f.line, f.col);
                println!("   | {}", f.source);
                for l in lines {
                    println!("   = {l}");
                }
                println!();
            }
            let excluded = if skipped_excluded > 0 {
                format!(" ({skipped_excluded} left out by assay.toml specs)")
            } else {
                String::new()
            };
            println!("{checked} files checked{excluded}: {errors} errors, {warnings} warnings");
        }
    }
    if errors > 0 {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

/// `assay check --fix`: applies every safe fix to the files asked for, then checks again, until
/// nothing more applies. Returns the findings fixed and the files changed.
fn apply_fixes(paths: &[String]) -> Result<(usize, usize), ExitCode> {
    let (mut total, mut changed) = (0, std::collections::BTreeSet::new());
    // Fixes can uncover others (an unused `@allow` once its lint is fixed); a few rounds settle it.
    for _ in 0..5 {
        let (ws, files, _) = load(paths)?;
        let asked: std::collections::HashSet<&PathBuf> = files.iter().map(|(f, _)| f).collect();
        let mut round = 0;
        for (proj, id) in ws.all_files() {
            let fd = proj.an.file(id);
            if !proj.checked() || !asked.contains(&fd.path) {
                continue;
            }
            let mut edits: Vec<(assay_syntax::Span, String)> = Vec::new();
            let mut n = 0;
            for d in proj.diagnostics(id) {
                let Some(f) = d.fixes.iter().find(|f| f.safe) else { continue };
                // Skip a fix that overlaps one already taken; the next round gets it.
                if f.edits.iter().any(|(s, _)| {
                    edits.iter().any(|(t, _)| s.start < t.end.max(t.start + 1) && t.start < s.end.max(s.start + 1))
                }) {
                    continue;
                }
                edits.extend(f.edits.iter().cloned());
                n += 1;
            }
            if n == 0 {
                continue;
            }
            edits.sort_by(|a, b| b.0.start.cmp(&a.0.start).then(b.0.end.cmp(&a.0.end)));
            let mut text = fd.text.clone();
            for (span, with) in &edits {
                text.replace_range(span.start as usize..span.end as usize, with);
            }
            if let Err(e) = std::fs::write(&fd.path, &text) {
                eprintln!("{}: {e}", shown(&fd.path));
                return Err(ExitCode::from(2));
            }
            changed.insert(fd.path.clone());
            round += n;
        }
        total += round;
        if round == 0 {
            break;
        }
    }
    Ok((total, changed.len()))
}

fn all_diagnostics(p: &Project) -> Vec<(assay_check::FileId, assay_check::diagnostics::Diagnostic)> {
    p.an.file_ids().into_iter().flat_map(|f| p.diagnostics(f).into_iter().map(move |d| (f, d))).collect()
}

/// The contract map of every package with a file among `files`, in name order.
fn contract_maps(
    p: &Project,
    files: &[PathBuf],
    diags: &[(assay_check::FileId, assay_check::diagnostics::Diagnostic)],
) -> Vec<ContractMap> {
    let mut packages: Vec<&str> =
        p.an.file_ids()
            .into_iter()
            .map(|f| p.an.file(f))
            .filter(|f| files.contains(&f.path))
            .map(|f| f.package.as_str())
            .collect();
    packages.sort();
    packages.dedup();
    packages.into_iter().map(|k| contract_map(&p.an, k, diags)).filter(|m| !m.is_empty()).collect()
}

/// `assay ir`: the named files' checks in the core IR. A file with errors isn't lowered: the
/// IR is made only from a spec that checks.
/// Lowers spec files, grouped by project; refuses files with errors.
fn lowered(paths: &[String], cmd: &str) -> Result<Vec<Lowered>, ExitCode> {
    lowered_with(paths, cmd, false, None)
}

/// Like [`lowered`]; with `all`, every item the files declare, not only what their checks use.
/// `dir` is the `--crate-dir` given: a `bind` block for another crate says nothing about it.
fn lowered_with(paths: &[String], cmd: &str, all: bool, dir: Option<&Path>) -> Result<Vec<Lowered>, ExitCode> {
    if paths.is_empty() || paths.iter().any(|p| !Path::new(p).is_file()) {
        eprintln!("assay {cmd} needs one or more .assay files");
        return Err(ExitCode::from(2));
    }
    let (ws, _, _) = load(paths)?;
    let mut by_project: Vec<(&Project, Vec<assay_check::FileId>)> = Vec::new();
    for p in paths {
        let path = PathBuf::from(p);
        let full = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        let Some((proj, f)) = ws.file(&path).or_else(|| ws.file(&full)) else {
            eprintln!("{p}: not read");
            return Err(ExitCode::from(2));
        };
        let errors = proj.diagnostics(f).iter().filter(|d| d.severity == Severity::Error).count();
        if errors > 0 {
            eprintln!(
                "{p}: {errors} error{}: fix {} first (`assay check {p}`)",
                if errors == 1 { "" } else { "s" },
                if errors == 1 { "it" } else { "them" }
            );
            return Err(ExitCode::from(1));
        }
        match by_project.iter_mut().find(|(q, _)| std::ptr::eq(*q, proj)) {
            Some((_, fs)) => fs.push(f),
            None => by_project.push((proj, vec![f])),
        }
    }
    let lowered: Vec<Lowered> = by_project
        .into_iter()
        .map(|(proj, files)| {
            let module = if all { assay_ir::lower_all(&proj.an, &files) } else { assay_ir::lower(&proj.an, &files) };
            let mut packages: Vec<&str> = files.iter().map(|f| proj.an.file(*f).package.as_str()).collect();
            packages.sort();
            packages.dedup();
            let rust = packages.iter().find_map(|p| assay_check::binding::binding_for(&proj.an, p, "rust"));
            let crate_dir = rust.as_ref().map(|b| {
                // The root is relative to the project (the folder of `assay.toml`), or to the
                // bind file's folder for a file outside every project.
                let base = proj.root.clone().unwrap_or_else(|| {
                    proj.an.file(b.item.file).path.parent().map(Path::to_path_buf).unwrap_or_default()
                });
                base.join(&b.root)
            });
            let rust = rust.filter(|_| match (dir, &crate_dir) {
                (Some(dir), Some(bound)) => same_crate(dir, bound),
                _ => true,
            });
            let unimplemented = match proj.manifest.check.as_ref().and_then(|c| c.unimplemented) {
                Some(assay_check::project::Level::Error) => Severity::Error,
                Some(assay_check::project::Level::Warning) => Severity::Warning,
                _ => Severity::Info,
            };
            let coverage_min = proj.manifest.check.as_ref().and_then(|c| c.coverage_min).map(|m| m.0);
            let conform_timeout = std::time::Duration::from_secs(
                proj.manifest.check.as_ref().and_then(|c| c.conform_timeout).unwrap_or(300),
            );
            let rules = assay_facts::rules::read(&proj.an, &files, rust.as_ref());
            Lowered {
                module,
                rust,
                crate_dir,
                locs: conform::spec_locations(&proj.an, &files),
                unimplemented,
                coverage_min,
                conform_timeout,
                item_unimplemented: conform::item_levels(&proj.an, &files),
                rules,
            }
        })
        .collect();
    // In MCP mode a spec's `bind … = rust("DIR")` must stay inside the root as well.
    if dir.is_none() {
        if let Some(root) = confine_root() {
            for l in &lowered {
                let Some(c) = &l.crate_dir else { continue };
                if !c.canonicalize().is_ok_and(|r| r.starts_with(&root)) {
                    eprintln!(
                        "assay {cmd}: the spec binds the Rust crate `{}`, which is outside the root: refused (name a crate_dir inside the root)",
                        c.display()
                    );
                    return Err(ExitCode::from(2));
                }
            }
        }
    }
    Ok(lowered)
}

/// Whether `dir` holds the crate a `bind` block names: the same folder, or another copy of the
/// same package. A binding whose crate can't be read is taken to mean `dir`.
fn same_crate(dir: &Path, bound: &Path) -> bool {
    match (dir.canonicalize(), bound.canonicalize()) {
        (Ok(a), Ok(b)) if a == b => true,
        _ => crate_name(bound).is_none_or(|b| crate_name(dir).is_none_or(|d| d == b)),
    }
}

/// The `[package] name` of the crate in `dir`, as Cargo.toml writes it.
fn crate_name(dir: &Path) -> Option<String> {
    let manifest = std::fs::read_to_string(dir.join("Cargo.toml")).ok()?;
    toml::from_str::<toml::Value>(&manifest).ok()?.get("package")?.get("name")?.as_str().map(str::to_string)
}

/// A project's checks in the core IR, with what its `bind` block says about the Rust code.
struct Lowered {
    module: assay_ir::Module,
    rust: Option<assay_check::binding::Binding>,
    /// The Rust crate the binding names, if there is one.
    crate_dir: Option<PathBuf>,
    /// Where each item and member is declared, for reporting against the spec.
    locs: Vec<conform::SpecLoc>,
    /// How to report what's planned (`[check] unimplemented`, default info).
    unimplemented: Severity,
    /// `[check] coverage_min`, as a percentage.
    coverage_min: Option<f64>,
    /// `[check] conform_timeout`: how long each cargo build or run of the probe crate may take.
    conform_timeout: std::time::Duration,
    /// Items with their own `@unimplemented(level)`, by qualified name.
    item_unimplemented: HashMap<String, Severity>,
    /// The `rules` entries and `effects` lines, to check against facts read from the code.
    rules: assay_facts::rules::Spec,
}

impl Lowered {
    /// The Rust binding's options: the crate's name and the paths the `bind` block gives.
    fn rust_options(&self, krate: &str) -> assay_bind_rust::Options {
        let mut o = assay_bind_rust::Options::new(krate);
        if let Some(b) = &self.rust {
            for e in &b.entries {
                if let (Some(path), "trait" | "type" | "function") = (&e.arg, e.kind.as_str()) {
                    o.paths.push((e.name.clone(), path.clone()));
                }
                if let (Some(path), "module") = (&e.arg, e.kind.as_str()) {
                    o.modules.push((e.name.clone(), path.clone()));
                }
            }
        }
        o
    }
}

/// `assay emit rust`: the checks as Rust tests, or with `--stubs` the items to implement.
fn emit(args: &[String]) -> ExitCode {
    let (mut krate, mut stubs, mut out, mut paths) = (None, false, None, Vec::new());
    let mut driver: Option<String> = None;
    let mut it = args.iter();
    match it.next().map(|s| s.as_str()) {
        Some("rust") => {}
        _ => {
            eprintln!("assay emit needs a target: rust\n{USAGE}");
            return ExitCode::from(2);
        }
    }
    while let Some(a) = it.next() {
        match a.as_str() {
            "--crate" => krate = it.next().cloned(),
            "--stubs" => stubs = true,
            "--driver" => driver = it.next().cloned(),
            "--out" => out = it.next().cloned(),
            s if s.starts_with("--") => {
                eprintln!("unknown option {s}\n{USAGE}");
                return ExitCode::from(2);
            }
            _ => paths.push(a.clone()),
        }
    }
    let Some(krate) = krate else {
        eprintln!("assay emit rust needs --crate NAME (the crate under test)");
        return ExitCode::from(2);
    };
    let modules = match lowered(&paths, "emit rust") {
        Ok(m) => m,
        Err(code) => return code,
    };
    let mut text = String::new();
    for l in &modules {
        // Paths in a `bind` block for another crate mean nothing in this one.
        let bound = l.crate_dir.as_deref().and_then(crate_name).map(|n| n.replace('-', "_"));
        let opts = match bound {
            Some(b) if b != krate.replace('-', "_") => assay_bind_rust::Options::new(&krate),
            _ => l.rust_options(&krate),
        };
        let m = &l.module;
        if let Some(cmd) = &driver {
            text.push_str(&assay_bind_rust::proxies(m, &opts, cmd));
        } else if stubs {
            text.push_str(&assay_bind_rust::stubs(m, &opts));
        } else {
            let e = assay_bind_rust::emit(m, &opts);
            for (name, why) in &e.unchecked {
                eprintln!("unchecked: {name}: {why}");
            }
            eprintln!("{} tests, {} unchecked", e.tests.len(), e.unchecked.len());
            text.push_str(&e.code);
        }
    }
    match out {
        Some(f) => match std::fs::write(&f, text) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{f}: {e}");
                ExitCode::from(2)
            }
        },
        None => {
            print!("{text}");
            ExitCode::SUCCESS
        }
    }
}

/// `assay test`: emit the checks into a Rust crate's tests, run them, and report.
fn test(args: &[String]) -> ExitCode {
    let (mut dir, mut paths, mut format) = (None, Vec::new(), Format::Text);
    let mut env: Vec<(&str, String)> = Vec::new();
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
            "--seed" | "--cases" => match it.next().filter(|n| n.parse::<u64>().is_ok()) {
                Some(n) => env.push((if a == "--seed" { "ASSAY_SEED" } else { "ASSAY_CASES" }, n.clone())),
                None => {
                    eprintln!("{a} needs a whole number");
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
    let modules = match lowered_with(&paths, "test", false, dir.as_deref().map(Path::new)) {
        Ok(m) => m,
        Err(code) => return code,
    };
    let Some(dir) = dir.map(PathBuf::from).or_else(|| modules.iter().find_map(|l| l.crate_dir.clone())) else {
        eprintln!("assay test needs --crate-dir DIR (a Rust crate with assay-runtime as a dev-dependency), or a `bind … = rust(\"DIR\")` block");
        return ExitCode::from(2);
    };
    let Some(krate) = crate_name(&dir).map(|n| n.replace('-', "_")) else {
        eprintln!("{}: no Cargo.toml with a [package] name", dir.display());
        return ExitCode::from(2);
    };
    // Conformance first: what the code lacks is planned, and its checks wait; what differs
    // would only show as compile errors in generated code, so it stops the run here.
    let package = crate_name(&dir).unwrap_or_else(|| krate.clone());
    let mut code = String::new();
    let mut unchecked = Vec::new();
    let mut planned = Vec::new();
    for l in &modules {
        let (items, findings) = match conform::compare(l, &dir.canonicalize().unwrap_or(dir.clone()), &package) {
            Ok(r) => r,
            Err(why) => {
                eprintln!("{why}");
                return ExitCode::from(2);
            }
        };
        if findings.iter().any(|f| f.status == assay_bind_rust::conform::Status::Differs) {
            if format.is_text() {
                conform::report(l, &items, &findings);
            } else {
                let found = conform::found(l, &findings, &dir);
                match format {
                    Format::Sarif => report::print(&report::sarif("test", &found)),
                    _ => report::print(&report::json_with(serde_json::json!({ "results": [] }), &found)),
                }
            }
            eprintln!("\nassay test: the code doesn't match the spec, so the tests can't compile against it: fix what differs first");
            return ExitCode::from(1);
        }
        let mut opts = l.rust_options(&krate);
        opts.planned = conform::planned(&findings);
        let e = assay_bind_rust::emit(&l.module, &opts);
        code.push_str(&e.code);
        unchecked.extend(e.unchecked);
        planned.extend(e.planned);
    }
    let out = dir.join("tests/assay.rs");
    if let Ok(existing) = std::fs::read_to_string(&out) {
        if !existing.trim().is_empty() && !existing.starts_with("//! Generated by `assay emit rust`") {
            eprintln!("{}: exists and wasn't generated by `assay emit rust`; refusing to overwrite", out.display());
            return ExitCode::from(2);
        }
    }
    if let Err(e) = std::fs::create_dir_all(dir.join("tests")).and_then(|_| std::fs::write(&out, code)) {
        eprintln!("{}: {e}", out.display());
        return ExitCode::from(2);
    }
    // Each check writes its verdict record into a run-scoped directory; the corpus is beside Cargo.toml.
    let dir = dir.canonicalize().unwrap_or(dir);
    let records = dir.join(format!("target/assay/verdicts-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&records);
    let corpus = dir.join("assay.regressions");
    let lines =
        |p: &Path| std::fs::read_to_string(p).map(|t| t.lines().filter(|l| !l.trim().is_empty()).count()).unwrap_or(0);
    let before = lines(&corpus);
    let run = std::process::Command::new("cargo")
        .args(["test", "--test", "assay", "--", "--test-threads=4"])
        .current_dir(&dir)
        .env("ASSAY_VERDICTS", &records)
        .envs(env.iter().map(|(k, v)| (*k, v.as_str())))
        .output();
    let run = match run {
        Ok(r) => r,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&records);
            eprintln!("cargo: {e}");
            return ExitCode::from(2);
        }
    };
    let stdout = String::from_utf8_lossy(&run.stdout);
    let stderr = String::from_utf8_lossy(&run.stderr);
    let verdicts = read_records(&records);
    let _ = std::fs::remove_dir_all(&records);
    let mut results: Vec<(String, String)> = Vec::new();
    for l in stdout.lines() {
        let Some(rest) = l.strip_prefix("test ") else { continue };
        let Some((name, status)) = rest.split_once(" ... ") else { continue };
        // The record says holds, violated or vacuous; a test that failed without one
        // panicked outside its check.
        let status = match (status, verdicts.get(name)) {
            (s, _) if s.starts_with("ignored") && planned.iter().any(|(n, _)| n == name) => "planned".to_string(),
            (s, _) if s.starts_with("ignored") => "unchecked".to_string(),
            ("ok" | "FAILED", Some(v)) => v["status"].as_str().unwrap_or("violated").to_string(),
            ("ok", None) => "holds".to_string(),
            ("FAILED", None) => "violated".to_string(),
            _ => continue,
        };
        results.push((name.to_string(), status));
    }
    if results.is_empty() {
        eprint!("{stderr}");
        eprintln!("assay test: the tests didn't run (see cargo's output above)");
        return ExitCode::from(2);
    }
    // `rules` and `effects`, checked statically against facts read from the code.
    // Read only when there is something to check: the first read takes a while.
    let facts = if modules.iter().all(|l| l.rules.is_empty()) {
        None
    } else {
        Some(assay_bind_rust::facts::extract(&dir, &package))
    };
    let statics = facts.as_ref().map(|f| rules::check(&modules, f)).unwrap_or_default();
    results.extend(statics.iter().map(|v| (v.name.clone(), v.status.as_str().to_string())));
    results.sort();
    // The runtime's reports, for the checks that failed.
    let mut reports = String::new();
    let mut keep = false;
    for l in stdout.lines() {
        if l.starts_with("---- ") {
            keep = true;
        } else if l.starts_with("failures:") || l.starts_with("test result") {
            keep = false;
        }
        if keep && !l.starts_with("note: run with") && !l.starts_with("thread ") {
            reports.push_str(l);
            reports.push('\n');
        }
    }
    reports += &rules::report(&statics, &dir);
    let added = lines(&corpus).saturating_sub(before);
    let failed_run = count_of(&results, "violated") > 0 || count_of(&results, "vacuous") > 0;
    if !format.is_text() {
        // The same results, in the shared shape; the unchanged exit code is decided below.
        let mut found = test_findings(&modules, &results, &statics, &dir);
        found.sort_by(|a, b| (&a.path, a.line, a.code).cmp(&(&b.path, b.line, b.code)));
        match format {
            Format::Sarif => {
                let mut doc = report::sarif("test", &found);
                if added > 0 {
                    doc["runs"][0]["properties"]["corpus_added"] = added.into();
                }
                report::print(&doc);
            }
            _ => {
                let rows: Vec<serde_json::Value> =
                    results.iter().map(|(n, s)| serde_json::json!({ "name": n, "status": s })).collect();
                report::print(&report::json_with(
                    serde_json::json!({ "results": rows, "corpus_added": added }),
                    &found,
                ));
            }
        }
        // Machine formats keep the notice the text format prints: on stderr, and as a field above.
        if added > 0 {
            eprintln!(
                "{added} new counterexample(s) added to {}: commit it, so every run replays them",
                corpus.display()
            );
        }
        return if failed_run {
            ExitCode::from(1)
        } else if !run.status.success() {
            eprint!("{stderr}");
            eprintln!("assay test: cargo test exited with {} after partial output", run.status);
            ExitCode::from(1)
        } else {
            ExitCode::SUCCESS
        };
    }
    if !reports.trim().is_empty() {
        println!("{}\n", reports.trim_end());
    }
    for (name, status) in &results {
        if let Some(v) = statics.iter().find(|v| &v.name == name) {
            println!("{status:10} {name}{}", rules::why(v));
            continue;
        }
        let why = match (unchecked.iter().chain(planned.iter()).find(|(n, _)| n == name), verdicts.get(name)) {
            (Some((_, w)), _) => format!("  ({w})"),
            (None, Some(v)) => {
                let n = |k: &str| v[k].as_u64().unwrap_or(0);
                let mut s = format!("  ({} cases", n("cases"));
                if n("regressions") > 0 {
                    s += &format!(", {} from the regression corpus", n("regressions"));
                }
                if n("stale_regressions") > 0 {
                    s += &format!(", {} regression cases from older generators skipped", n("stale_regressions"));
                }
                s + ")"
            }
            _ => String::new(),
        };
        println!("{status:10} {name}{why}");
    }
    let count = |s: &str| results.iter().filter(|(_, x)| x == s).count();
    let mut summary = format!("\n{} holds, {} violated", count("holds"), count("violated"));
    if count("vacuous") > 0 {
        summary += &format!(", {} vacuous", count("vacuous"));
    }
    for s in ["excepted", "planned"] {
        if count(s) > 0 {
            summary += &format!(", {} {s}", count(s));
        }
    }
    println!("{summary}, {} unchecked", count("unchecked"));
    if let Some(Ok(f)) = &facts {
        println!("{}", coverage::summary(&coverage::of(&modules, f)));
    }
    if added > 0 {
        println!("{added} new counterexample(s) added to {}: commit it, so every run replays them", corpus.display());
    }
    if count("violated") > 0 || count("vacuous") > 0 {
        ExitCode::from(1)
    } else if !run.status.success() {
        eprint!("{stderr}");
        eprintln!("assay test: cargo test exited with {} after partial output", run.status);
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

fn count_of(results: &[(String, String)], status: &str) -> usize {
    results.iter().filter(|(_, x)| x == status).count()
}

/// `assay test`'s results in the shared shape: a failed or vacuous check at its place in the spec,
/// a planned one as a note, and the static `rules`/`effects` entries as `assay rules` reports them.
fn test_findings(
    modules: &[Lowered],
    results: &[(String, String)],
    statics: &[assay_facts::rules::Verdict],
    dir: &Path,
) -> Vec<Found> {
    let mut out = rules::findings(statics, dir);
    for (name, status) in results.iter().filter(|(n, _)| !statics.iter().any(|v| &v.name == n)) {
        let (sev, code, what) = match status.as_str() {
            "violated" => (Severity::Error, "V002", "fails when run"),
            "vacuous" => (Severity::Error, "V003", "is vacuous: every case was rejected"),
            "planned" => (Severity::Info, "C001", "waits for code that isn't there yet"),
            _ => continue,
        };
        let origin = modules.iter().flat_map(|l| l.module.checks.iter()).find(|c| &c.name == name).map(|c| &c.origin);
        // The origin names the file as the project does; the place the analysis read it is a
        // path from here.
        let (path, line) = match origin {
            Some(o) => {
                let read = modules.iter().flat_map(|l| l.locs.iter()).map(|x| &x.path).find(|p| p.ends_with(&o.file));
                (read.cloned().unwrap_or_else(|| PathBuf::from(&o.file)), o.line)
            }
            None => (dir.join("Cargo.toml"), 1),
        };
        out.push(Found::new(path, line, 1, sev, code, format!("{name} {what}")));
    }
    out
}

/// The verdict records a run wrote, by entry name (preferring non-holds on collision).
fn read_records(dir: &Path) -> std::collections::BTreeMap<String, serde_json::Value> {
    let mut out: std::collections::BTreeMap<String, serde_json::Value> = std::collections::BTreeMap::new();
    let Ok(packages) = std::fs::read_dir(dir) else { return out };
    for p in packages.flatten() {
        let Ok(files) = std::fs::read_dir(p.path()) else { continue };
        for f in files.flatten() {
            let Ok(text) = std::fs::read_to_string(f.path()) else { continue };
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
                if let Some(e) = v["entry"].as_str() {
                    let keep_existing = out.get(e).is_some_and(|old| {
                        old["status"].as_str() != Some("holds") && v["status"].as_str() == Some("holds")
                    });
                    if !keep_existing {
                        out.insert(e.to_string(), v);
                    }
                }
            }
        }
    }
    out
}

fn ir(args: &[String]) -> ExitCode {
    let mut format = "text".to_string();
    let mut paths = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--format" => match it.next() {
                Some(f) if f == "text" || f == "json" => format = f.clone(),
                _ => {
                    eprintln!("--format needs text or json");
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
    let modules = match lowered(&paths, "ir") {
        Ok(m) => m,
        Err(code) => return code,
    };
    for l in &modules {
        let m = &l.module;
        match format.as_str() {
            "json" => println!("{}", assay_ir::json(m)),
            _ => print!("{}", assay_ir::print::text(m)),
        }
    }
    ExitCode::SUCCESS
}

fn graph(args: &[String]) -> ExitCode {
    use assay_graph::graph::{build, VIEWS};
    use assay_graph::render;
    let (mut paths, mut views, mut format, mut html, mut out) =
        (Vec::new(), Vec::new(), "text".to_string(), None, None);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = |flag: &str| match it.next() {
            Some(v) => Ok(v.clone()),
            None => {
                eprintln!("{flag} needs a value\n{USAGE}");
                Err(ExitCode::from(2))
            }
        };
        let r = match a.as_str() {
            "--view" => value("--view").map(|v| views.push(v)),
            "--format" => value("--format").map(|v| format = v),
            "--html" => value("--html").map(|v| html = Some(v)),
            "--out" => value("--out").map(|v| out = Some(v)),
            f if f.starts_with("--") => {
                eprintln!("unknown option {f}\n{USAGE}");
                Err(ExitCode::from(2))
            }
            p => {
                paths.push(p.to_string());
                Ok(())
            }
        };
        if let Err(code) = r {
            return code;
        }
    }
    for v in &views {
        if !VIEWS.contains(&v.as_str()) {
            eprintln!("unknown view `{v}`: one of {}", VIEWS.join(", "));
            return ExitCode::from(2);
        }
    }
    if !["text", "dot", "mermaid", "json", "svg"].contains(&format.as_str()) {
        eprintln!("unknown format `{format}`: one of text, dot, mermaid, json, svg");
        return ExitCode::from(2);
    }
    if paths.is_empty() {
        paths.push(".".into());
    }
    let which: Vec<&str> = if views.is_empty() { VIEWS.to_vec() } else { views.iter().map(|s| s.as_str()).collect() };
    let (ws, files, _) = match load(&paths) {
        Ok(x) => x,
        Err(code) => return code,
    };
    // A file in no project (no `assay.toml` above it) is graphed only when named: found by a
    // folder walk, it's a stray (a grammar test, say), and each would be a project of its own.
    let named: Vec<&PathBuf> = files.iter().filter(|(_, explicit)| *explicit).map(|(f, _)| f).collect();
    let loose: Vec<&Project> = ws.projects.values().filter(|p| p.root.is_none()).collect();
    let is_named = |p: &Project| p.an.file_ids().iter().any(|id| named.contains(&&p.an.file(*id).path));
    let skipped = loose.iter().filter(|p| !is_named(p)).count();
    let mut projects: Vec<&Project> =
        ws.projects.values().filter(|p| p.checked() && (p.root.is_some() || is_named(p))).collect();
    projects.sort_by(|a, b| a.root.cmp(&b.root));
    let several = projects.len() > 1;
    let asked: Vec<PathBuf> = files.iter().map(|(f, _)| f.clone()).collect();
    let mut maps = Vec::new();
    let mut flows: Vec<Flow> = Vec::new();
    let mut graphs = Vec::new();
    let mut names = Vec::new();
    for p in &projects {
        // A contract map is drawn, not exported: DOT and Mermaid would lose what's inside what.
        if !matches!(format.as_str(), "dot" | "mermaid") {
            let need_system = which.contains(&"system");
            let need_contracts = which.contains(&"contracts");
            let diags = if need_system || need_contracts { all_diagnostics(p) } else { Vec::new() };
            if need_system {
                maps.extend(system_map(&p.an, &diags));
            }
            if need_contracts {
                maps.extend(contract_maps(p, &asked, &diags));
            }
            if which.contains(&"flow") {
                flows.extend(flow::flows(&p.an));
            }
        }
        let stem = || {
            p.an.file_ids()
                .first()
                .and_then(|id| p.an.file(*id).path.file_stem().map(|s| s.to_string_lossy().to_string()))
                .unwrap_or_else(|| "spec".into())
        };
        let name = p.manifest.name.clone().unwrap_or_else(|| {
            p.root.as_deref().and_then(|r| r.file_name()).map_or_else(stem, |n| n.to_string_lossy().to_string())
        });
        for mut g in build(&p.an, &which) {
            if several {
                g.title = format!("{name}: {}", g.title);
                g.name = format!("{name}-{}", g.name);
            }
            graphs.push(g);
        }
        names.push(name);
    }
    // The interfaces view is a table: nothing to draw in a drawing format.
    if html.is_none() && matches!(format.as_str(), "svg" | "dot" | "mermaid") {
        graphs.retain(|g| !g.nodes.is_empty());
    }
    if skipped > 0 {
        eprintln!(
            "skipped {skipped} file{} in no project (no assay.toml above {}); name a file to graph it",
            if skipped == 1 { "" } else { "s" },
            if skipped == 1 { "it" } else { "them" }
        );
    }
    if graphs.is_empty() && maps.is_empty() && flows.is_empty() {
        eprintln!("no graphs: nothing in these specs to draw for {}", which.join(", "));
        return ExitCode::from(1);
    }
    if let Some(file) = html {
        let cap = |n: &String| {
            n.chars().next().map(|c| c.to_uppercase().collect::<String>() + &n[c.len_utf8()..]).unwrap_or_default()
        };
        let title = format!("{} through Assay", names.iter().map(cap).collect::<Vec<_>>().join(", "));
        let intro =
            "Drawn from the spec alone: nothing here is read from the code. Red is always something the checks report."
                .to_string();
        if let Err(e) = std::fs::write(&file, render::html(&title, &intro, &maps, &flows, &graphs)) {
            eprintln!("{file}: {e}");
            return ExitCode::from(1);
        }
        println!("wrote {file}: {} graphs", maps.len() + flows.len() + graphs.len());
        for m in &maps {
            println!(
                "  {}",
                if m.view == "system" { "The system".into() } else { format!("Contracts of {}", m.package) }
            );
        }
        for f in &flows {
            println!("  Flow of {}", f.title);
        }
        for g in &graphs {
            println!("  {}", g.title);
        }
        return ExitCode::SUCCESS;
    }
    let one = |g: &assay_graph::graph::Graph| match format.as_str() {
        "dot" => render::dot(g),
        "mermaid" => render::mermaid(g),
        "svg" => render::svg(g, true) + "\n",
        "json" => render::json(std::slice::from_ref(g)),
        _ => render::text(g),
    };
    let map = |m: &ContractMap| match format.as_str() {
        "svg" => contract_map::svg(m, true) + "\n",
        "json" => contract_map::json(std::slice::from_ref(m)),
        _ => contract_map::text(m),
    };
    let flowed = |f: &Flow| match format.as_str() {
        "svg" => flow::svg(f, true) + "\n",
        "json" => flow::json(std::slice::from_ref(f)),
        _ => flow::text(f),
    };
    if let Some(dir) = out {
        let ext = match format.as_str() {
            "text" => "txt",
            "mermaid" => "mmd",
            f => f,
        };
        if let Err(e) = std::fs::create_dir_all(&dir) {
            eprintln!("{dir}: {e}");
            return ExitCode::from(1);
        }
        for m in &maps {
            let file = Path::new(&dir).join(if m.view == "system" {
                format!("system.{ext}")
            } else {
                format!("contracts-{}.{ext}", safe_stem(&m.package.replace("::", "-")))
            });
            if let Err(e) = std::fs::write(&file, map(m)) {
                eprintln!("{}: {e}", file.display());
                return ExitCode::from(1);
            }
            println!("wrote {}", shown(&file));
        }
        for f in &flows {
            // Two projects may each have a flow of the same thing.
            let twice = flows.iter().filter(|x| x.title == f.title).count() > 1;
            let name = if twice { f.id.replace("::", "-") } else { f.title.clone() };
            let file = Path::new(&dir).join(format!("flow-{}.{ext}", safe_stem(&name.to_lowercase())));
            if let Err(e) = std::fs::write(&file, flowed(f)) {
                eprintln!("{}: {e}", file.display());
                return ExitCode::from(1);
            }
            println!("wrote {}", shown(&file));
        }
        for g in &graphs {
            let stem =
                if g.name == g.view { g.view.to_string() } else { format!("{}-{}", g.view, g.name.to_lowercase()) };
            let file = Path::new(&dir).join(format!("{}.{ext}", safe_stem(&stem)));
            if let Err(e) = std::fs::write(&file, one(g)) {
                eprintln!("{}: {e}", file.display());
                return ExitCode::from(1);
            }
            println!("wrote {}", shown(&file));
        }
        return ExitCode::SUCCESS;
    }
    match format.as_str() {
        "svg" if graphs.len() + maps.len() + flows.len() > 1 => {
            eprintln!(
                "{} graphs: an SVG holds one. Pick one with --view, or write them all with --out DIR or --html FILE",
                graphs.len() + maps.len() + flows.len()
            );
            return ExitCode::from(2);
        }
        "json" if maps.is_empty() && flows.is_empty() => print!("{}", render::json(&graphs)),
        "json" if graphs.is_empty() && flows.is_empty() => print!("{}", contract_map::json(&maps)),
        "json" if graphs.is_empty() && maps.is_empty() => print!("{}", flow::json(&flows)),
        // Both are lists of objects with a `view`: one list of all of them.
        "json" => {
            let all = maps
                .iter()
                .map(serde_json::to_value)
                .chain(flows.iter().map(serde_json::to_value))
                .chain(graphs.iter().map(serde_json::to_value));
            let all: Vec<serde_json::Value> = all.filter_map(Result::ok).collect();
            println!("{}", serde_json::to_string_pretty(&all).unwrap_or_default());
        }
        _ => {
            let drawn: Vec<String> =
                maps.iter().map(&map).chain(flows.iter().map(flowed)).chain(graphs.iter().map(one)).collect();
            print!("{}", drawn.join("\n"));
        }
    }
    ExitCode::SUCCESS
}

fn safe_stem(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
            out.push(c);
        } else {
            out.push('-');
        }
    }
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() {
        "graph".to_string()
    } else {
        trimmed.to_string()
    }
}

fn strip_md(s: &str) -> String {
    s.replace("```assay\n", "").replace("\n```", "").replace("```", "").replace("**", "").replace('*', "")
}

fn explain(word: &str) -> ExitCode {
    let v = vocab();
    let w = word.trim_start_matches('@');
    let mut found = false;
    if let Some(l) = lints::find(w) {
        println!("{} assay::{}: {}", l.code, l.name, l.summary);
        println!("Category {}, {} by default.\n", l.category.name(), l.default.name());
        println!("{}\n", l.explain);
        println!(
            "Allow it where it doesn't apply with `@allow({}, because: \"…\")` after the item, field or entry, or set it for the project in assay.toml: `[lint]` then `{} = \"allow\"` (or \"info\", \"warn\", \"deny\").\n",
            l.name, l.name
        );
        found = true;
    }
    if let Some(md) = vocab::keyword_markdown(w, None) {
        println!("{}\n", strip_md(&md));
        for r in v.roles(w) {
            println!("As {}: {}\n", r.role.as_deref().unwrap_or(""), r.summary);
        }
        found = true;
    }
    if let Some(e) = v.std(w) {
        println!("{}\n", strip_md(&vocab::entry_markdown(e, &format!("std {}", e.kind))));
        found = true;
    }
    if let Some(a) = v.attribute(w) {
        println!("{}\n", strip_md(&vocab::attribute_markdown(a)));
        found = true;
    }
    if let Some(e) = v.effect(w).or_else(|| v.scope(w)) {
        println!("{}\n", strip_md(&vocab::entry_markdown(e, "effect")));
        found = true;
    }
    if let Some(t) = v.builtin_type(w) {
        println!("{w}: built-in type. {}\n", t.summary);
        found = true;
    }
    if found {
        ExitCode::SUCCESS
    } else {
        eprintln!("`{word}` is not a keyword, std name or lint. Try `assay keywords` or `assay lints`.");
        ExitCode::from(1)
    }
}

/// `assay lints`: every lint, by category, with its default level.
fn list_lints() -> ExitCode {
    for cat in lints::Category::ALL {
        println!("{}:", cat.name());
        for l in lints::LINTS.iter().filter(|l| l.category == cat) {
            println!("  {}  {:<28} {:<5}  {}", l.code, l.name, l.default.name(), l.summary);
        }
        println!();
    }
    println!("Set levels in assay.toml under [lint], by category or lint: `suspicious = \"deny\"`, `float_compare = \"allow\"`.");
    println!("Allow one place with `@allow(name, because: \"…\")`. `assay explain <name>` says more.");
    ExitCode::SUCCESS
}

fn keywords() -> ExitCode {
    let v = vocab();
    for (group, title) in
        [("declaration", "Declarations"), ("member", "Members"), ("clause", "Clauses and expressions")]
    {
        println!("{title}:");
        for k in v.keyword.iter().filter(|k| k.group == group && k.role.is_none()) {
            println!("  {:<11} {}", k.word, vocab::first_sentence(&k.summary));
        }
        println!();
    }
    ExitCode::SUCCESS
}
