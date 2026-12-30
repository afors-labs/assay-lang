//! `assay coverage`: how much of the Rust code the spec speaks for, read from the same facts
//! as `assay rules` (reference §1, §13). Code the spec doesn't mention isn't an error; this
//! says where it is and what it does.

use super::*;
use crate::report::{self, Format};
use assay_facts::coverage::{Coverage, Part, PartKind, Status};
use assay_facts::Visibility;

pub fn coverage(args: &[String]) -> ExitCode {
    let (mut dir, mut all, mut format, mut paths, mut min) = (None, false, Format::Text, Vec::new(), None);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--crate-dir" => dir = it.next().cloned(),
            "--all" => all = true,
            "--min" => match it.next().and_then(|v| v.parse::<f64>().ok()).filter(|v| (0.0..=100.0).contains(v)) {
                Some(v) => min = Some(v),
                None => {
                    eprintln!("--min takes a percentage from 0 to 100");
                    return ExitCode::from(2);
                }
            },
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
    let modules = match lowered_with(&paths, "coverage", false, dir.as_deref().map(Path::new)) {
        Ok(m) => m,
        Err(code) => return code,
    };
    let (dir, package) = match rules::crate_of(&modules, dir, "coverage") {
        Ok(d) => d,
        Err(code) => return code,
    };
    let facts = match assay_bind_rust::facts::extract(&dir, &package) {
        Ok(f) => f,
        Err(why) => {
            eprintln!("{why}");
            return ExitCode::from(2);
        }
    };
    for n in &facts.notes {
        eprintln!("note: {n}");
    }
    let c = of(&modules, &facts);
    // The command line beats the project; of several projects, the strictest.
    let min = min.or_else(|| modules.iter().filter_map(|m| m.coverage_min).reduce(f64::max));
    let (done, total, pct) = c.public_percent();
    let short = min.is_some_and(|m| pct < m);
    let json = format == Format::Json;
    if !format.is_text() {
        let found = findings(&c, &dir);
        if json {
            let mut v = json_of(&c, &facts.notes, min);
            v["findings"] = found.iter().map(Found::json).collect();
            report::print(&v);
        } else {
            report::print(&report::sarif("coverage", &found));
        }
    } else {
        print!("{}", report(&c, &dir, all));
        if let Some(m) = min {
            // Below the minimum, round down: "66.7%, minimum 66.7%" must not fail.
            let shown = if short { (pct * 10.0).floor() / 10.0 } else { pct };
            println!("\npublic items covered or reached: {done} of {total} ({shown:.1}%), minimum {m}%");
        }
        if short {
            println!("below the minimum: the spec doesn't cover these public items:");
            let rows: Vec<(String, String)> = c
                .uncovered_public()
                .iter()
                .map(|p| (rules::shown_path(&dir, &p.at.to_string()), format!("{}{}", title(p), used_by(p))))
                .collect();
            print!("{}", table(&rows));
        }
    }
    if short {
        if !format.is_text() {
            eprintln!(
                "public coverage {:.1}% is below the minimum {}%",
                (pct * 10.0).floor() / 10.0,
                min.unwrap_or_default()
            );
        }
        return ExitCode::from(1);
    }
    ExitCode::SUCCESS
}

/// What every module's spec covers of the code.
/// The JSON document: the parts, the gate's numbers (so CI that reads the JSON needn't parse
/// the text) and, when a lookup in the index missed, what it missed (`notes`, as on stderr).
fn json_of(c: &Coverage, notes: &[String], min: Option<f64>) -> serde_json::Value {
    let (done, total, pct) = c.public_percent();
    let mut v = serde_json::to_value(c).unwrap_or_default();
    if let Some(o) = v.as_object_mut() {
        o.insert("public".into(), serde_json::json!({ "covered": done, "total": total, "percent": pct }));
        if !notes.is_empty() {
            o.insert("notes".into(), serde_json::json!(notes));
        }
        if let Some(m) = min {
            o.insert("min".into(), serde_json::json!({ "percent": m, "met": pct >= m }));
        }
    }
    v
}

/// The findings in the shared shape: each part of the code the spec doesn't cover, at the code
/// (a `pub` one a warning, the rest notes), and each name the spec declares that has no code yet
/// (planned, at the spec).
pub fn findings(c: &Coverage, dir: &Path) -> Vec<Found> {
    let mut out = Vec::new();
    let mut parts: Vec<&Part> = c.parts.iter().filter(|p| p.status == Status::NotCovered).collect();
    parts.sort_by(|a, b| (a.visibility, &a.at).cmp(&(b.visibility, &b.at)));
    for p in parts {
        let sev = if p.visibility == Visibility::Public { Severity::Warning } else { Severity::Info };
        let msg = format!("{}{}{}: the spec doesn't cover it", title(p), used_by(p), does(&p.effects));
        out.push(Found::new(dir.join(&p.at.file), p.at.line as usize, p.at.col as usize, sev, "K001", msg));
    }
    for m in &c.missing {
        let msg = format!("`{}` is declared but not in the code yet", m.name);
        out.push(Found::new(m.at.path.clone(), m.at.line, m.at.col, Severity::Info, "C001", msg));
    }
    out
}

pub fn of(modules: &[Lowered], facts: &assay_facts::Facts) -> Coverage {
    let specs: Vec<&assay_facts::rules::Spec> = modules.iter().map(|l| &l.rules).collect();
    assay_facts::coverage::coverage(&specs, facts)
}

/// One line for `assay test`.
pub fn summary(c: &Coverage) -> String {
    let n = |s| c.count(true, s);
    let total = n(Status::Covered) + n(Status::Reached) + n(Status::NotCovered);
    let mut out = format!(
        "coverage: {} of {total} functions covered by the spec, {} reached through them",
        n(Status::Covered),
        n(Status::Reached)
    );
    if n(Status::NotCovered) > 0 {
        out += &format!(", {} not covered (`assay coverage` lists them)", n(Status::NotCovered));
    }
    out
}

pub fn report(c: &Coverage, dir: &Path, all: bool) -> String {
    let mut out = String::new();
    let counts = |functions: bool| {
        let n = |s| c.count(functions, s);
        format!("{} covered, {} reached, {} not covered", n(Status::Covered), n(Status::Reached), n(Status::NotCovered))
    };
    out += &format!("types and traits  {}\n", counts(false));
    out += &format!("functions         {}\n", counts(true));
    if all {
        for status in [Status::Covered, Status::Reached, Status::NotCovered] {
            let mut parts: Vec<&Part> = c.parts.iter().filter(|p| p.status == status).collect();
            parts.sort_by(|a, b| (a.visibility, &a.at).cmp(&(b.visibility, &b.at)));
            if parts.is_empty() {
                continue;
            }
            out += &format!("\n{}:\n", status.as_str());
            let rows: Vec<(String, String)> = parts
                .iter()
                .map(|p| {
                    let note = match status {
                        Status::Covered if p.by == p.name || p.name.starts_with(&format!("{}::", p.by)) => {
                            String::new()
                        }
                        Status::Covered => format!("  ({})", p.by),
                        Status::Reached => format!("  (used by {})", p.by),
                        Status::NotCovered => used_by(p) + &does(&p.effects),
                    };
                    (rules::shown_path(dir, &p.at.to_string()), format!("{}{note}", title(p)))
                })
                .collect();
            out += &table(&rows);
        }
    } else {
        // A method of a type that isn't covered is listed with its type.
        let mut lone: Vec<&Part> = c
            .parts
            .iter()
            .filter(|p| p.status == Status::NotCovered)
            .filter(|p| {
                p.owner.as_ref().is_none_or(|o| c.parts.iter().any(|q| &q.id == o && q.status != Status::NotCovered))
            })
            .collect();
        lone.sort_by(|a, b| (a.visibility, &a.at).cmp(&(b.visibility, &b.at)));
        if !lone.is_empty() {
            out += "\nnot covered: the spec doesn't name these, and no covered code uses them\n";
            let rows: Vec<(String, String)> = lone
                .iter()
                .map(|p| {
                    let methods: Vec<&Part> = c.parts.iter().filter(|q| q.owner.as_ref() == Some(&p.id)).collect();
                    let with = match methods.iter().filter(|q| q.status == Status::NotCovered).count() {
                        0 => String::new(),
                        1 => " and its method".into(),
                        n => format!(" and its {n} methods"),
                    };
                    // An implementation of an interface the spec declares, with no component.
                    let mut traits: Vec<&str> = methods
                        .iter()
                        .filter(|q| q.status == Status::Covered)
                        .filter_map(|q| q.implements.as_deref())
                        .collect();
                    traits.dedup();
                    let hint = match traits.as_slice() {
                        [] => String::new(),
                        ts => format!(
                            " (implements {}: a component for it would test it)",
                            ts.iter().map(|t| format!("`{t}`")).collect::<Vec<_>>().join(", ")
                        ),
                    };
                    (
                        rules::shown_path(dir, &p.at.to_string()),
                        format!("{}{with}{hint}{}{}", title(p), used_by(p), does(&p.effects)),
                    )
                })
                .collect();
            out += &table(&rows);
        }
    }
    if !c.missing.is_empty() {
        out += "\nno code yet (planned; `assay conform` says what each lacks):\n";
        let cwd = std::env::current_dir().ok();
        let rows: Vec<(String, String)> = c
            .missing
            .iter()
            .map(|m| {
                let path = cwd.as_ref().and_then(|c| m.at.path.strip_prefix(c).ok()).unwrap_or(&m.at.path);
                (format!("{}:{}:{}", path.display(), m.at.line, m.at.col), m.name.clone())
            })
            .collect();
        out += &table(&rows);
    }
    out
}

/// `type Shop`, `trait Pricer`, `fn admin::purge`, `fn Shop::place (impl Checkout)`.
fn title(p: &Part) -> String {
    let name = if p.module.is_empty() { p.name.clone() } else { format!("{}::{}", p.module, p.name) };
    // Private is Rust's default and goes unsaid.
    let vis = match p.visibility {
        Visibility::Private => "",
        Visibility::Public => "pub ",
        Visibility::Crate => "pub(crate) ",
    };
    match p.kind {
        PartKind::Type => format!("{vis}type {name}"),
        PartKind::Trait => format!("{vis}trait {name}"),
        PartKind::Function => match &p.implements {
            Some(t) => format!("{vis}fn {name} (impl {t})"),
            None => format!("{vis}fn {name}"),
        },
    }
}

/// For what isn't covered: ` (used by purge)`, when other code that isn't uses it.
fn used_by(p: &Part) -> String {
    if p.by.is_empty() {
        String::new()
    } else {
        format!(" (used by {})", p.by)
    }
}

/// `: writes files, blocks the thread`, or nothing.
fn does(effects: &[String]) -> String {
    let mut es: Vec<&String> = effects.iter().collect();
    // Blocking says least on its own: put it last.
    es.sort_by_key(|e| *e == "blocks");
    if es.is_empty() {
        String::new()
    } else {
        format!(": {}", es.iter().map(|e| assay_facts::phrase(e)).collect::<Vec<_>>().join(", "))
    }
}

fn table(rows: &[(String, String)]) -> String {
    let w = rows.iter().map(|(a, _)| a.len()).max().unwrap_or(0);
    rows.iter().map(|(a, b)| format!("  {a:w$}  {b}\n")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lookup_miss_is_in_the_json_and_only_then() {
        let c = Coverage::default();
        let notes = vec!["module `made` isn't in the index (counted as private)".to_string()];
        assert_eq!(json_of(&c, &notes, None)["notes"], serde_json::json!(notes));
        assert!(json_of(&c, &[], None).get("notes").is_none());
    }
}
