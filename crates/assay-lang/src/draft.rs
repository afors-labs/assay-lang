//! `assay draft --from-code DIR`: a first spec for an existing Rust crate, written from the
//! crate's public items and the facts `assay rules` and `assay coverage` read (reference §13).
//! It is a starting point to edit, never a spec that claims anything.

use super::*;

/// The value of a flag: the next argument, which isn't another flag.
fn value<'a>(it: &mut impl Iterator<Item = &'a String>, flag: &str, what: &str) -> Result<String, ExitCode> {
    match it.next() {
        Some(v) if !v.starts_with("--") => Ok(v.clone()),
        _ => {
            eprintln!("{flag} needs a {what}\n{USAGE}");
            Err(ExitCode::from(2))
        }
    }
}

macro_rules! try_exit {
    ($e:expr) => {
        match $e {
            Ok(v) => v,
            Err(code) => return code,
        }
    };
}

pub fn draft(args: &[String]) -> ExitCode {
    let (mut from, mut package, mut out, mut force) = (None, None, None, false);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--from-code" => from = Some(try_exit!(value(&mut it, "--from-code", "DIR"))),
            "--package" => package = Some(try_exit!(value(&mut it, "--package", "NAME"))),
            "--out" => out = Some(try_exit!(value(&mut it, "--out", "FILE"))),
            "--force" => force = true,
            other => {
                eprintln!("unknown argument {other}\n{USAGE}");
                return ExitCode::from(2);
            }
        }
    }
    let Some(from) = from else {
        eprintln!("assay draft needs --from-code DIR (the crate to draft a spec for)\n{USAGE}");
        return ExitCode::from(2);
    };
    if let Some(o) = &out {
        if Path::new(o).exists() && !force {
            eprintln!("{o} exists: `assay draft` never edits a spec in place (--force writes a new draft over it)");
            return ExitCode::from(1);
        }
    }
    let dir = match crate_dir(Path::new(&from), package.as_deref()) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    let Some(name) = crate_name(&dir) else {
        eprintln!("{}: no Cargo.toml with a [package] name", dir.display());
        return ExitCode::from(2);
    };
    let facts = match assay_bind_rust::facts::extract(&dir, &name) {
        Ok(f) => f,
        Err(why) => {
            eprintln!("{why}");
            return ExitCode::from(2);
        }
    };
    let opts =
        assay_bind_rust::draft::Options { package: name, root: root_for(&dir, out.as_deref()), commit: commit(&dir) };
    let text = match assay_bind_rust::draft::draft(&dir, Some(&facts), &opts) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    // A draft that doesn't parse or format is a bug here, not in the crate.
    let text = match assay_syntax::format::format(&text) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("internal error: the draft doesn't parse: {e}\n{text}");
            return ExitCode::from(2);
        }
    };
    if let Some(what) = claims(&text) {
        eprintln!("internal error: the draft would claim behaviour ({what}); nothing was written");
        return ExitCode::from(2);
    }
    match out {
        Some(f) => match write_out(&f, &text, force) {
            Ok(()) => ExitCode::SUCCESS,
            Err(WriteError::Exists) => {
                eprintln!("{f} exists: `assay draft` never edits a spec in place (--force writes a new draft over it)");
                ExitCode::from(1)
            }
            Err(WriteError::Io(e)) => {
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

enum WriteError {
    Exists,
    Io(std::io::Error),
}

/// Writes the draft. The early check in [`draft`] fails fast, but a rust-analyzer run lies between
/// it and here: without `--force` the file is created only if it is still absent, and with it
/// the draft goes to a temporary file beside the target and is renamed, so a failed run never
/// leaves half a draft.
fn write_out(f: &str, text: &str, force: bool) -> Result<(), WriteError> {
    use std::io::Write;
    if !force {
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(f).map_err(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                WriteError::Exists
            } else {
                WriteError::Io(e)
            }
        })?;
        return file.write_all(text.as_bytes()).map_err(WriteError::Io);
    }
    let tmp = format!("{f}.draft-{}", std::process::id());
    let done = std::fs::write(&tmp, text).and_then(|()| std::fs::rename(&tmp, f));
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done.map_err(WriteError::Io)
}

/// The crate folder: `dir` itself, or with `--package` the member of it with that name.
fn crate_dir(dir: &Path, package: Option<&str>) -> Result<PathBuf, String> {
    if !dir.is_dir() {
        return Err(format!("{}: no such directory", dir.display()));
    }
    let dir = dir.canonicalize().map_err(|e| format!("{}: {e}", dir.display()))?;
    match (crate_name(&dir), package) {
        (Some(_), None) => return Ok(dir),
        (Some(n), Some(p)) if n == p => return Ok(dir),
        _ => {}
    }
    let mut found = Vec::new();
    members(&dir, 0, &mut found);
    found.sort();
    match package {
        Some(p) => found
            .iter()
            .find(|(n, _)| n == p)
            .map(|(_, d)| d.clone())
            .ok_or_else(|| format!("{}: no package named {p} (found: {})", dir.display(), names(&found))),
        None => Err(format!("{}: no [package] here; pass --package NAME (found: {})", dir.display(), names(&found))),
    }
}

fn names(found: &[(String, PathBuf)]) -> String {
    if found.is_empty() {
        "none".into()
    } else {
        found.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>().join(", ")
    }
}

/// Packages below `dir`, a few levels down, not in `target` or hidden folders.
fn members(dir: &Path, depth: usize, out: &mut Vec<(String, PathBuf)>) {
    if depth > 3 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let n = e.file_name().to_string_lossy().to_string();
        if !p.is_dir() || n == "target" || n.starts_with('.') {
            continue;
        }
        if let Some(name) = crate_name(&p) {
            out.push((name, p.clone()));
        }
        members(&p, depth + 1, out);
    }
}

/// The `bind` root: the crate's folder relative to the project's (the folder of `assay.toml`
/// above the spec), or to the spec's own folder; the working folder if it goes to stdout.
fn root_for(dir: &Path, out: Option<&str>) -> String {
    let spec_dir = match out {
        Some(f) => Path::new(f).parent().map(|p| if p.as_os_str().is_empty() { Path::new(".") } else { p }),
        None => Some(Path::new(".")),
    };
    let spec_dir = spec_dir.and_then(|d| d.canonicalize().ok()).unwrap_or_else(|| PathBuf::from("."));
    let base = spec_dir.ancestors().find(|a| a.join(MANIFEST).is_file()).unwrap_or(&spec_dir).to_path_buf();
    relative(dir, &base)
}

fn relative(to: &Path, from: &Path) -> String {
    let a: Vec<_> = to.components().collect();
    let b: Vec<_> = from.components().collect();
    let common = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let mut parts: Vec<String> = vec!["..".into(); b.len() - common];
    parts.extend(a[common..].iter().map(|c| c.as_os_str().to_string_lossy().to_string()));
    if parts.is_empty() {
        ".".into()
    } else {
        parts.join("/")
    }
}

/// The short commit the code is at, `+uncommitted` if the tree has changes; `unknown` outside git.
fn commit(dir: &Path) -> String {
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
    };
    match git(&["rev-parse", "--short", "HEAD"]) {
        Some(h) if !h.is_empty() => match git(&["status", "--porcelain", "--", "."]) {
            Some(s) if !s.is_empty() => format!("{h} (with uncommitted changes)"),
            _ => h,
        },
        _ => "unknown".into(),
    }
}

/// What a draft must not hold: it declares and binds, and claims nothing. `Some(what)` if the
/// text has anything else (a `rules`, `laws`, `invariants` or `budgets` block, an `effects`
/// line, a store, machine, sketch…), whatever the code put in its comments.
pub(crate) fn claims(text: &str) -> Option<String> {
    use assay_syntax::ast::{ItemKind, Member};
    let parsed = assay_syntax::parse(text);
    if !parsed.errors.is_empty() {
        return Some("it doesn't parse".into());
    }
    for item in &parsed.file.items {
        match &item.kind {
            ItemKind::Type { .. } | ItemKind::Record { .. } | ItemKind::Enum { .. } | ItemKind::Bind { .. } => {}
            ItemKind::Iface { members, .. } => {
                if members.iter().any(|m| !matches!(m, Member::Fn(f) if f.effects.is_none())) {
                    return Some("an interface or component with more than operations".into());
                }
            }
            other => return Some(format!("a `{}` item", other.keyword())),
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{claims, write_out, WriteError};

    fn scratch(name: &str) -> std::path::PathBuf {
        let base = std::env::var_os("CARGO_TARGET_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target"));
        let d = base.join("draft-unit").join(name);
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_file_that_appeared_meanwhile_is_not_overwritten_without_force() {
        let d = scratch("race");
        let f = d.join("a.assay");
        std::fs::write(&f, "// mine\n").unwrap();
        let f = f.to_str().unwrap();
        assert!(matches!(write_out(f, "// draft\n", false), Err(WriteError::Exists)));
        assert_eq!(std::fs::read_to_string(f).unwrap(), "// mine\n");
        // With --force it is replaced, through a temporary file that doesn't stay.
        assert!(write_out(f, "// draft\n", true).is_ok());
        assert_eq!(std::fs::read_to_string(f).unwrap(), "// draft\n");
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1);
        // A missing file is created.
        let g = d.join("b.assay");
        assert!(write_out(g.to_str().unwrap(), "x", false).is_ok());
    }

    #[test]
    fn a_draft_that_only_declares_claims_nothing() {
        let ok = "package p\n\nrecord R { a: u32 }\ncomponent C {\n    fn f(a: u32) -> u32\n}\nbind p = rust(\"x\") {\n    C = module(\"crate::c\")\n}\n";
        assert_eq!(claims(ok), None);
    }

    #[test]
    fn rules_effects_and_the_rest_are_claims() {
        for bad in [
            "package p\n\nrules R {\n    effects net\n}\n",
            "package p\n\ncomponent C {\n    fn f() effects net\n}\n",
            "package p\n\ncomponent C {\n    effects none\n}\n",
            "package p\n\ninvariants I {\n}\n",
            "package p\n\nlaws L {\n}\n",
            "package p\n\nbudgets B {\n}\n",
            "package p\n\nrecord R {",
        ] {
            assert!(claims(bad).is_some(), "{bad}");
        }
    }
}
