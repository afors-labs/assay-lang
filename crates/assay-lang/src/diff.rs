//! `assay diff`: classify what changed between two versions of a project's specs (reference §16).
//!
//! Both sides are lowered to the IR (`assay-ir`) and compared entry by entry, never as text. A
//! side is a git rev, read with `git show REV:PATH` (nothing is checked out), or the working
//! tree. Classification is by entry name; whatever it can't place is `unclassified`, never
//! guessed. A weakening or breaking entry whose governed code changed in the same `base..head`
//! diff is flagged (`D001`).
//!
//! Threat surface: it runs `git` (never a shell) with revs and paths as separate arguments, and a
//! rev that starts with `-` is refused so it can't be read as an option. It reads files git or the
//! working tree gives it and never runs code from them. Output names relative paths only.

use super::*;
use assay_check::binding::bindings;
use assay_check::Analysis;
use assay_facts::rules::Detail;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::process::Command;

const USAGE: &str = "usage: assay diff BASE [HEAD] [PATH...] [--format text|json|sarif] [--fail-on weakening|breaking] [--code|--no-code] [-- PATH...]";

/// How a change moves what the spec promises, mildest first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Class {
    Neutral,
    Strengthening,
    Additive,
    Unclassified,
    Weakening,
    Breaking,
}

impl Class {
    fn name(self) -> &'static str {
        match self {
            Class::Neutral => "neutral",
            Class::Strengthening => "strengthening",
            Class::Additive => "additive",
            Class::Unclassified => "unclassified",
            Class::Weakening => "weakening",
            Class::Breaking => "breaking",
        }
    }
}

/// One entry of a side: what is compared.
struct Entry {
    kind: String,
    name: String,
    value: Value,
    path: PathBuf,
    line: usize,
    /// The spec items whose code this entry governs (short names).
    subjects: Vec<String>,
}

struct Side {
    an: Analysis,
    /// Every path in the tree.
    all: BTreeSet<String>,
    texts: BTreeMap<String, String>,
    rev: Option<String>,
    root: PathBuf,
    entries: BTreeMap<String, Entry>,
}

struct Change {
    entry: String,
    kind: String,
    class: Class,
    why: String,
    path: PathBuf,
    line: usize,
    /// The governed code that changed with a weakening or breaking entry.
    code: Vec<String>,
}

fn git(root: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let out = Command::new("git")
        .args(args)
        .current_dir(root)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .map_err(|e| format!("can't run git: {e}"))?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        Err(err.lines().next().unwrap_or("git failed").to_string())
    }
}

fn is_rev(root: &Path, rev: &str) -> bool {
    !rev.starts_with('-') && git(root, &["rev-parse", "--verify", "--quiet", &format!("{rev}^{{commit}}")]).is_ok()
}

fn walk(root: &Path, dir: &Path, out: &mut BTreeSet<String>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let p = e.path();
        if p.is_dir() {
            if name.starts_with('.') || matches!(name.as_str(), "target" | "node_modules") {
                continue;
            }
            walk(root, &p, out);
        } else if let Ok(r) = p.strip_prefix(root) {
            out.insert(r.to_string_lossy().replace('\\', "/"));
        }
    }
}

impl Side {
    fn read(&self, path: &str) -> Option<String> {
        match &self.rev {
            Some(rev) => {
                let bytes = git(&self.root, &["show", &format!("{rev}:{path}")]).ok()?;
                String::from_utf8(bytes).ok()
            }
            None => std::fs::read_to_string(self.root.join(path)).ok(),
        }
    }

    fn open(root: &Path, rev: Option<&str>, filters: &[String]) -> Result<Side, String> {
        let mut all = BTreeSet::new();
        match rev {
            Some(rev) => {
                let out = git(root, &["ls-tree", "-r", "-z", "--name-only", rev])?;
                for p in out.split(|b| *b == 0).filter(|p| !p.is_empty()) {
                    all.insert(String::from_utf8_lossy(p).to_string());
                }
            }
            None => walk(root, root, &mut all),
        }
        let mut side = Side {
            an: Analysis::new(),
            all,
            texts: BTreeMap::new(),
            rev: rev.map(str::to_string),
            root: root.to_path_buf(),
            entries: BTreeMap::new(),
        };
        let wanted: Vec<String> = side
            .all
            .iter()
            .filter(|p| p.ends_with(".assay"))
            .filter(|p| filters.is_empty() || filters.iter().any(|f| *p == f || p.starts_with(&format!("{f}/"))))
            .cloned()
            .collect();
        for p in wanted {
            if let Some(t) = side.read(&p) {
                side.texts.insert(p, t);
            }
        }
        side.an.set_files(side.texts.iter().map(|(p, t)| (PathBuf::from(p), t.clone())));
        side.index();
        Ok(side)
    }

    fn index(&mut self) {
        let files = self.an.file_ids();
        let module = assay_ir::lower_all(&self.an, &files);
        let locs = conform::spec_locations(&self.an, &files);
        let rules = assay_facts::rules::read(&self.an, &files, None);
        let mut entries = BTreeMap::new();
        for c in &module.checks {
            let q =
                if c.origin.package.is_empty() { c.name.clone() } else { format!("{}::{}", c.origin.package, c.name) };
            let mut v = serde_json::to_value(c).unwrap_or(Value::Null);
            if let Some(o) = v.as_object_mut() {
                o.remove("origin");
            }
            let mut subjects = Vec::new();
            if let Some(s) = v["subject"]["component"].as_str() {
                subjects.push(assay_ir::short(s).to_string());
            }
            for b in v["binders"].as_array().into_iter().flatten() {
                if b["kind"] == "impl" {
                    if let Some(i) = b["iface"].as_str() {
                        subjects.push(assay_ir::short(i).to_string());
                    }
                    for c in b["components"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                        subjects.push(assay_ir::short(c).to_string());
                    }
                }
            }
            let found = self.an.file_ids().into_iter().find(|f| {
                let fd = self.an.file(*f);
                fd.package == c.origin.package
                    && fd.path.file_name().is_some_and(|n| n.to_string_lossy() == c.origin.file)
            });
            let path = found.map(|f| self.an.file(f).path.clone()).unwrap_or_default();
            entries.insert(
                format!("check:{q}"),
                Entry { kind: "check".into(), name: q, value: v, path, line: c.origin.line, subjects },
            );
        }
        for t in &module.types {
            let (path, line) = conform::item_site(&locs, &t.name).unwrap_or_default();
            entries.insert(
                format!("item:{}", t.name),
                Entry {
                    kind: "type".into(),
                    name: t.name.clone(),
                    value: serde_json::to_value(t).unwrap_or(Value::Null),
                    path,
                    line,
                    subjects: vec![assay_ir::short(&t.name).to_string()],
                },
            );
        }
        for i in &module.ifaces {
            let (path, line) = conform::item_site(&locs, &i.name).unwrap_or_default();
            entries.insert(
                format!("item:{}", i.name),
                Entry {
                    kind: i.kind.as_str().into(),
                    name: i.name.clone(),
                    value: serde_json::to_value(i).unwrap_or(Value::Null),
                    path,
                    line,
                    subjects: vec![assay_ir::short(&i.name).to_string()],
                },
            );
        }
        for r in rules.entry_views() {
            let (kind, value, subjects) = match &r.detail {
                Detail::Effects { item, op, none, allowed } => {
                    ("effects", json!({"item": item, "op": op, "none": none, "allowed": allowed}), vec![item.clone()])
                }
                Detail::Rule { pred, args, scope, via, except } => (
                    "rule",
                    json!({"pred": pred, "args": args, "scope": scope, "via": via, "except": except}),
                    args.iter().map(|a| assay_ir::short(a).to_string()).collect(),
                ),
            };
            entries.insert(
                format!("rule:{}", r.name),
                Entry {
                    kind: kind.into(),
                    name: r.name.clone(),
                    value,
                    path: r.at.path.clone(),
                    line: r.at.line,
                    subjects,
                },
            );
        }
        self.entries = entries;
    }

    /// The code a bound item names: `(project root, kind, argument)` of its `bind` entry.
    fn binding_of(&self, item: &str) -> Option<(String, String, String)> {
        for b in bindings(&self.an) {
            let Some(e) = b.entry(item) else { continue };
            let Some(arg) = e.arg.clone() else { continue };
            let file = self.an.file(b.item.file).path.to_string_lossy().replace('\\', "/");
            let mut dir = Path::new(&file).parent().map(Path::to_path_buf).unwrap_or_default();
            let base = loop {
                let m = dir.join("assay.toml").to_string_lossy().replace('\\', "/");
                if self.all.contains(m.trim_start_matches('/')) {
                    break dir.clone();
                }
                if !dir.pop() {
                    break Path::new(&file).parent().map(Path::to_path_buf).unwrap_or_default();
                }
            };
            let root = base.join(&b.root).to_string_lossy().replace('\\', "/");
            return Some((root.trim_start_matches('/').to_string(), e.kind.clone(), arg));
        }
        None
    }
}

fn has_word(text: &str, w: &str) -> bool {
    let ident = |c: char| c.is_alphanumeric() || c == '_';
    text.match_indices(w).any(|(i, _)| {
        !text[..i].chars().next_back().is_some_and(ident) && !text[i + w.len()..].chars().next().is_some_and(ident)
    })
}

/// The changed files that are the code of `item`, through `bind`.
fn governed(item: &str, sides: [&Side; 2], changed: &[String]) -> Vec<String> {
    let mut out = BTreeSet::new();
    for side in sides {
        let Some((root, kind, arg)) = side.binding_of(item) else { continue };
        let root = root.trim_matches('/').trim_start_matches("./").to_string();
        let prefix = if root.is_empty() { String::new() } else { format!("{root}/") };
        let segs: Vec<&str> = arg.split("::").collect();
        let last = segs.last().copied().unwrap_or("");
        for f in changed {
            if f.ends_with(".assay") || !f.starts_with(&prefix) {
                continue;
            }
            let hit = match kind.as_str() {
                "file" => *f == format!("{prefix}{arg}"),
                "module" if segs.len() > 1 => {
                    let m = segs[1..].join("/");
                    let rel = &f[prefix.len()..];
                    rel == format!("src/{m}.rs") || rel.starts_with(&format!("src/{m}/"))
                }
                _ => f.ends_with(".rs") && sides.iter().any(|s| s.read(f).is_some_and(|t| has_word(&t, last))),
            };
            if hit {
                out.insert(f.clone());
            }
        }
    }
    out.into_iter().collect()
}

// ------------------------------------------------------------------ classification

type Part = (Class, String);

fn num(e: &Value) -> Option<f64> {
    match e["op"].as_str()? {
        "lit" => e["value"]["value"].as_str()?.replace('_', "").parse().ok(),
        "neg" => num(&e["x"]).map(|n| -n),
        _ => None,
    }
}

/// `(lo, hi, hi inclusive)`; no range is unbounded.
fn bounds(r: &Value) -> Option<(f64, f64, bool)> {
    if r.is_null() {
        return Some((f64::NEG_INFINITY, f64::INFINITY, true));
    }
    let lo = if r["lo"].is_null() { f64::NEG_INFINITY } else { num(&r["lo"])? };
    let hi = if r["hi"].is_null() { f64::INFINITY } else { num(&r["hi"])? };
    Some((lo, hi, r["inclusive"].as_bool().unwrap_or(false)))
}

/// Whether `x` lies within `y`.
fn within(x: (f64, f64, bool), y: (f64, f64, bool)) -> bool {
    x.0 >= y.0 && (x.1 < y.1 || (x.1 == y.1 && (!x.2 || y.2)))
}

fn range_part(a: &Value, b: &Value, what: &str) -> Part {
    let (Some(x), Some(y)) = (bounds(a), bounds(b)) else {
        return (Class::Unclassified, format!("{what} changed, with bounds that aren't plain numbers"));
    };
    if within(y, x) {
        (Class::Strengthening, format!("{what} narrower"))
    } else if within(x, y) {
        (Class::Weakening, format!("{what} wider"))
    } else {
        (Class::Unclassified, format!("{what} moved without being narrower or wider"))
    }
}

fn tol_part(a: &Value, b: &Value) -> Part {
    let (Some(x), Some(y)) = (a.as_array(), b.as_array()) else {
        return (Class::Unclassified, "`tol` added or removed".into());
    };
    if x.len() != y.len() {
        return (Class::Unclassified, "`tol` has a different number of parts".into());
    }
    let (mut tighter, mut looser) = (false, false);
    for (p, q) in x.iter().zip(y) {
        if p == q {
            continue;
        }
        let (mp, mq) = (p["mode"].as_str().unwrap_or(""), q["mode"].as_str().unwrap_or(""));
        if mp == mq && mp != "exact" {
            match (num(&p["value"]), num(&q["value"])) {
                (Some(m), Some(n)) if n < m => tighter = true,
                (Some(m), Some(n)) if n > m => looser = true,
                _ => return (Class::Unclassified, "`tol` value isn't a plain number".into()),
            }
        } else if mq == "exact" {
            tighter = true;
        } else if mp == "exact" {
            looser = true;
        } else {
            return (Class::Unclassified, format!("`tol` mode changed from {mp} to {mq}"));
        }
    }
    match (tighter, looser) {
        (true, false) => (Class::Strengthening, "`tol` tighter".into()),
        (false, true) => (Class::Weakening, "`tol` wider".into()),
        _ => (Class::Unclassified, "`tol` tighter in one part and wider in another".into()),
    }
}

fn strings(v: &Value) -> BTreeSet<String> {
    v.as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect()
}

fn list(s: impl IntoIterator<Item = String>) -> String {
    s.into_iter().map(|x| format!("`{x}`")).collect::<Vec<_>>().join(", ")
}

fn without(v: &Value, key: &str) -> Value {
    let mut v = v.clone();
    if let Some(o) = v.as_object_mut() {
        o.remove(key);
    }
    v
}

fn keys_differing(a: &Value, b: &Value, skip: &[&str]) -> Vec<String> {
    let (Some(x), Some(y)) = (a.as_object(), b.as_object()) else { return vec!["value".into()] };
    let all: BTreeSet<&String> = x.keys().chain(y.keys()).collect();
    all.into_iter().filter(|k| !skip.contains(&k.as_str()) && x.get(*k) != y.get(*k)).cloned().collect()
}

fn check_parts(a: &Value, b: &Value) -> Vec<Part> {
    let mut out = Vec::new();
    if a["tol"] != b["tol"] {
        out.push(tol_part(&a["tol"], &b["tol"]));
    }
    if a["binders"] != b["binders"] {
        let (x, y) = (a["binders"].as_array(), b["binders"].as_array());
        match (x, y) {
            (Some(x), Some(y)) if x.len() == y.len() => {
                for (p, q) in x.iter().zip(y) {
                    if p == q {
                        continue;
                    }
                    let n = p["name"].as_str().unwrap_or("?");
                    if p["kind"] != q["kind"] || p["name"] != q["name"] {
                        out.push((Class::Unclassified, format!("binder `{n}` changed shape")));
                    } else if p["kind"] == "gen" {
                        if without(&p["ty"], "range") == without(&q["ty"], "range") {
                            out.push(range_part(&p["ty"]["range"], &q["ty"]["range"], &format!("range of `{n}`")));
                        } else {
                            out.push((Class::Unclassified, format!("type of `{n}` changed")));
                        }
                    } else if p["kind"] == "impl" && p["iface"] == q["iface"] {
                        let (s, t) = (strings(&p["components"]), strings(&q["components"]));
                        let gone: Vec<String> = s.difference(&t).cloned().collect();
                        let came: Vec<String> = t.difference(&s).cloned().collect();
                        match (gone.is_empty(), came.is_empty()) {
                            (false, true) => out.push((
                                Class::Weakening,
                                format!(
                                    "`{n}` no longer checks {} (an `except` added, or the provider gone)",
                                    list(gone)
                                ),
                            )),
                            (true, false) => out.push((
                                Class::Strengthening,
                                format!(
                                    "`{n}` now also checks {} (an `except` removed, or a new provider)",
                                    list(came)
                                ),
                            )),
                            _ => out.push((Class::Unclassified, format!("providers `{n}` checks changed both ways"))),
                        }
                    } else {
                        out.push((Class::Unclassified, format!("binder `{n}` changed")));
                    }
                }
            }
            _ => out.push((Class::Unclassified, "binders added or removed".into())),
        }
    }
    if a["because"] != b["because"] {
        out.push((Class::Neutral, "`because` reworded".into()));
    }
    if a["doc"] != b["doc"] {
        out.push((Class::Neutral, "doc comment changed".into()));
    }
    let rest = keys_differing(a, b, &["tol", "binders", "because", "doc"]);
    if !rest.is_empty() {
        out.push((Class::Unclassified, format!("{} changed", rest.join(", "))));
    }
    out
}

fn field_part(f: &str, a: &Value, b: &Value) -> Part {
    if without(&a["ty"], "range") == without(&b["ty"], "range") {
        range_part(&a["ty"]["range"], &b["ty"]["range"], &format!("range of field `{f}`"))
    } else {
        (Class::Breaking, format!("type of field `{f}` changed"))
    }
}

fn by_name(v: &Value) -> BTreeMap<String, &Value> {
    v.as_array().into_iter().flatten().filter_map(|x| Some((x["name"].as_str()?.to_string(), x))).collect()
}

fn type_parts(a: &Value, b: &Value) -> Vec<Part> {
    let mut out = Vec::new();
    let (da, db) = (&a["def"], &b["def"]);
    if da["kind"] != db["kind"] {
        return vec![(Class::Breaking, "the kind of type changed".into())];
    }
    match da["kind"].as_str() {
        Some("record") => {
            let (x, y) = (by_name(&da["fields"]), by_name(&db["fields"]));
            for (n, f) in &y {
                match x.get(n) {
                    None if f["ty"]["ty"]["kind"] == "option" => {
                        out.push((Class::Additive, format!("optional field `{n}` added")))
                    }
                    None => out.push((Class::Breaking, format!("required field `{n}` added"))),
                    Some(o) if o != f => out.push(field_part(n, o, f)),
                    _ => {}
                }
            }
            for n in x.keys().filter(|n| !y.contains_key(*n)) {
                out.push((Class::Breaking, format!("field `{n}` removed")));
            }
            if da["open"] != db["open"] {
                out.push((Class::Unclassified, "open (`..`) changed".into()));
            }
        }
        Some("enum") => {
            let (x, y) = (by_name(&da["variants"]), by_name(&db["variants"]));
            for (n, v) in &y {
                match x.get(n) {
                    None => out.push((Class::Additive, format!("variant `{n}` added"))),
                    Some(o) if o != v => out.push((Class::Breaking, format!("variant `{n}` changed"))),
                    _ => {}
                }
            }
            for n in x.keys().filter(|n| !y.contains_key(*n)) {
                out.push((Class::Breaking, format!("variant `{n}` removed")));
            }
        }
        _ => {}
    }
    if a["doc"] != b["doc"] {
        out.push((Class::Neutral, "doc comment changed".into()));
    }
    out
}

fn iface_parts(a: &Value, b: &Value) -> Vec<Part> {
    if a["kind"] != b["kind"] {
        return vec![(Class::Unclassified, "the kind of item changed".into())];
    }
    if a["kind"] == "surface" {
        return vec![(Class::Unclassified, "surface changes are classified in a later slice".into())];
    }
    let mut out = Vec::new();
    let (x, y) = (by_name(&a["ops"]), by_name(&b["ops"]));
    for (n, o) in &y {
        match x.get(n) {
            None => out.push((Class::Additive, format!("operation `{n}` added"))),
            Some(p) if p != o => {
                if keys_differing(p, o, &["promises"]).is_empty() {
                    out.push((Class::Unclassified, format!("promises of `{n}` changed")));
                } else {
                    out.push((Class::Breaking, format!("signature of `{n}` changed")));
                }
            }
            _ => {}
        }
    }
    for n in x.keys().filter(|n| !y.contains_key(*n)) {
        out.push((Class::Breaking, format!("operation `{n}` removed")));
    }
    let rest = keys_differing(a, b, &["ops"]);
    if !rest.is_empty() {
        out.push((Class::Unclassified, format!("{} changed", rest.join(", "))));
    }
    out
}

fn effects_parts(a: &Value, b: &Value) -> Vec<Part> {
    let set = |v: &Value| if v["none"] == true { BTreeSet::new() } else { strings(&v["allowed"]) };
    let (x, y) = (set(a), set(b));
    let show = |v: &Value| {
        if v["none"] == true {
            "none".to_string()
        } else {
            strings(&v["allowed"]).into_iter().collect::<Vec<_>>().join(", ")
        }
    };
    let gone: Vec<String> = x.difference(&y).cloned().collect();
    let came: Vec<String> = y.difference(&x).cloned().collect();
    let what = format!("effects {} → {}", show(a), show(b));
    match (gone.is_empty(), came.is_empty()) {
        (true, true) => vec![],
        (true, false) => vec![(Class::Weakening, what)],
        (false, true) => vec![(Class::Strengthening, what)],
        _ => vec![(Class::Unclassified, format!("{what} (some allowed, some forbidden)"))],
    }
}

fn rule_parts(a: &Value, b: &Value) -> Vec<Part> {
    let mut out = Vec::new();
    let (x, y) = (strings(&a["except"]), strings(&b["except"]));
    let came: Vec<String> = y.difference(&x).cloned().collect();
    let gone: Vec<String> = x.difference(&y).cloned().collect();
    match (gone.is_empty(), came.is_empty()) {
        (true, false) => out.push((Class::Weakening, format!("`except` added: {}", list(came)))),
        (false, true) => out.push((Class::Strengthening, format!("`except` removed: {}", list(gone)))),
        (false, false) => out.push((Class::Unclassified, "`except` changed both ways".into())),
        _ => {}
    }
    let rest = keys_differing(a, b, &["except"]);
    if !rest.is_empty() {
        out.push((Class::Unclassified, format!("{} of the rule changed", rest.join(", "))));
    }
    out
}

fn parts(kind: &str, a: &Value, b: &Value) -> Vec<Part> {
    match kind {
        "check" => check_parts(a, b),
        "type" => type_parts(a, b),
        "effects" => effects_parts(a, b),
        "rule" => rule_parts(a, b),
        _ => iface_parts(a, b),
    }
}

/// Rewrites every string equal to `from` into `to`.
fn rename_in(v: &mut Value, from: &str, to: &str) {
    match v {
        Value::String(s) if s == from => *s = to.to_string(),
        Value::Array(a) => a.iter_mut().for_each(|x| rename_in(x, from, to)),
        Value::Object(o) => o.values_mut().for_each(|x| rename_in(x, from, to)),
        _ => {}
    }
}

fn compare(base: &Side, head: &Side, changed: &[String], flag: bool) -> Vec<Change> {
    // Renames re-linked by `bind`: the old name's entry and the new one's name the same code.
    let mut base_entries: BTreeMap<String, Entry> = BTreeMap::new();
    for (k, e) in &base.entries {
        base_entries.insert(
            k.clone(),
            Entry {
                kind: e.kind.clone(),
                name: e.name.clone(),
                value: e.value.clone(),
                path: e.path.clone(),
                line: e.line,
                subjects: e.subjects.clone(),
            },
        );
    }
    let mut renames: Vec<(String, String, String)> = Vec::new();
    let removed: Vec<String> =
        base.entries.keys().filter(|k| k.starts_with("item:") && !head.entries.contains_key(*k)).cloned().collect();
    let added: Vec<String> =
        head.entries.keys().filter(|k| k.starts_with("item:") && !base.entries.contains_key(*k)).cloned().collect();
    let mut taken = BTreeSet::new();
    for old in &removed {
        let o = &base.entries[old];
        let Some((_, okind, oarg)) = base.binding_of(assay_ir::short(&o.name)) else { continue };
        for new in &added {
            if taken.contains(new) {
                continue;
            }
            let n = &head.entries[new];
            let Some((_, nkind, narg)) = head.binding_of(assay_ir::short(&n.name)) else { continue };
            if okind != nkind || oarg != narg {
                continue;
            }
            let mut v = o.value.clone();
            rename_in(&mut v, &o.name, &n.name);
            if v == n.value {
                taken.insert(new.clone());
                renames.push((o.name.clone(), n.name.clone(), oarg.clone()));
                break;
            }
        }
    }
    let mut out = Vec::new();
    for (from, to, arg) in &renames {
        let old = base_entries.remove(&format!("item:{from}"));
        let h = &head.entries[&format!("item:{to}")];
        if let Some(mut e) = old {
            rename_in(&mut e.value, from, to);
            e.name = to.clone();
            base_entries.insert(format!("item:{to}"), e);
        }
        for e in base_entries.values_mut() {
            rename_in(&mut e.value, from, to);
        }
        // `Old_effects` lines follow their item.
        let moved: Vec<String> = base_entries
            .keys()
            .filter(|k| k.starts_with(&format!("rule:{}_", assay_ir::short(from))))
            .cloned()
            .collect();
        for k in moved {
            if let Some(mut e) = base_entries.remove(&k) {
                let nk = k.replacen(assay_ir::short(from), assay_ir::short(to), 1);
                e.name = nk.trim_start_matches("rule:").to_string();
                base_entries.insert(nk, e);
            }
        }
        out.push(Change {
            entry: to.clone(),
            kind: h.kind.clone(),
            class: Class::Neutral,
            why: format!("renamed from `{from}`, re-linked by `bind` to `{arg}`"),
            path: h.path.clone(),
            line: h.line,
            code: Vec::new(),
        });
    }
    let keys: BTreeSet<&String> = base_entries.keys().chain(head.entries.keys()).collect();
    for k in keys {
        let (a, b) = (base_entries.get(k), head.entries.get(k));
        let (class, why, e, subjects): (Class, String, &Entry, Vec<String>) = match (a, b) {
            (Some(a), None) => {
                let (c, w) =
                    if k.starts_with("item:") { (Class::Breaking, "removed") } else { (Class::Weakening, "removed") };
                (c, w.to_string(), a, a.subjects.clone())
            }
            (None, Some(b)) => {
                let c = if k.starts_with("item:") { Class::Additive } else { Class::Strengthening };
                (c, "added".to_string(), b, b.subjects.clone())
            }
            (Some(a), Some(b)) => {
                if a.value == b.value {
                    continue;
                }
                let ps = parts(&b.kind, &a.value, &b.value);
                let Some(worst) = ps.iter().map(|p| p.0).max() else { continue };
                let why = ps.iter().map(|p| p.1.clone()).collect::<Vec<_>>().join("; ");
                let mut s = a.subjects.clone();
                s.extend(b.subjects.clone());
                (worst, why, b, s)
            }
            (None, None) => continue,
        };
        let mut code = Vec::new();
        if flag && matches!(class, Class::Weakening | Class::Breaking) {
            let mut set = BTreeSet::new();
            for s in subjects.iter().collect::<BTreeSet<_>>() {
                set.extend(governed(s, [base, head], changed));
            }
            code = set.into_iter().collect();
        }
        out.push(Change {
            entry: e.name.clone(),
            kind: e.kind.clone(),
            class,
            why,
            path: e.path.clone(),
            line: e.line,
            code,
        });
    }
    // A file that changed only in how it reads.
    let in_changes: BTreeSet<String> = out.iter().map(|c| c.path.to_string_lossy().to_string()).collect();
    let files: BTreeSet<&String> = base.texts.keys().chain(head.texts.keys()).collect();
    for f in files {
        if base.texts.get(f) != head.texts.get(f) && !in_changes.contains(f.as_str()) {
            let why = match (base.texts.contains_key(f), head.texts.contains_key(f)) {
                (true, true) => "formatting or comments only: no entry changed",
                _ => "file added or removed: no entry changed",
            };
            out.push(Change {
                entry: f.clone(),
                kind: "file".into(),
                class: Class::Neutral,
                why: why.into(),
                path: PathBuf::from(f),
                line: 1,
                code: Vec::new(),
            });
        }
    }
    out.sort_by(|a, b| (&a.path, a.line, &a.entry).cmp(&(&b.path, b.line, &b.entry)));
    out
}

// ------------------------------------------------------------------ the command

pub fn diff(args: &[String]) -> ExitCode {
    let usage_err = |m: &str| {
        eprintln!("{m}\n{USAGE}");
        ExitCode::from(2)
    };
    let (mut pos, mut format, mut fail_on, mut code, mut after_dd) = (Vec::new(), Format::Text, None, None, Vec::new());
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--" => {
                after_dd = it.by_ref().cloned().collect();
            }
            "--format" => match Format::parse(it.next().map(String::as_str)) {
                Ok(f) => format = f,
                Err(why) => return usage_err(&why),
            },
            "--fail-on" => match it.next().map(String::as_str) {
                Some("weakening") => fail_on = Some(Class::Weakening),
                Some("breaking") => fail_on = Some(Class::Breaking),
                _ => return usage_err("--fail-on takes weakening or breaking"),
            },
            "--code" => code = Some(true),
            "--no-code" => code = Some(false),
            s if s.starts_with("--") => return usage_err(&format!("unknown option {s}")),
            _ => pos.push(a.clone()),
        }
    }
    if pos.is_empty() {
        return usage_err("assay diff needs a base rev");
    }
    let here = Path::new(".");
    let top = match git(here, &["rev-parse", "--show-toplevel"]) {
        Ok(t) => PathBuf::from(String::from_utf8_lossy(&t).trim()),
        Err(why) => {
            eprintln!("assay diff needs a git repository: {why}");
            return ExitCode::from(2);
        }
    };
    let prefix = git(here, &["rev-parse", "--show-prefix"])
        .map(|p| String::from_utf8_lossy(&p).trim().to_string())
        .unwrap_or_default();
    let base = pos.remove(0);
    if !is_rev(&top, &base) {
        eprintln!("`{base}` isn't a git rev");
        return ExitCode::from(2);
    }
    let head =
        if pos.first().is_some_and(|p| is_rev(&top, p) && !Path::new(p).exists()) { Some(pos.remove(0)) } else { None };
    let mut filters = Vec::new();
    for p in pos.into_iter().chain(after_dd) {
        let p = p.trim_start_matches("./").trim_end_matches('/').to_string();
        if p.starts_with('/') || p.split('/').any(|s| s == "..") {
            return usage_err(&format!("`{p}`: paths are relative to the current folder, inside the repository"));
        }
        filters.push(if p.is_empty() || p == "." {
            prefix.trim_end_matches('/').to_string()
        } else {
            format!("{prefix}{p}")
        });
    }
    if filters.iter().any(|f| f.is_empty()) {
        filters.clear();
    }
    let sides = Side::open(&top, Some(&base), &filters)
        .and_then(|b| Side::open(&top, head.as_deref(), &filters).map(|h| (b, h)));
    let (b, h) = match sides {
        Ok(x) => x,
        Err(why) => {
            eprintln!("assay diff: {why}");
            return ExitCode::from(2);
        }
    };
    let flag = code.unwrap_or(head.is_some());
    let changed: Vec<String> = if flag {
        let mut a = vec!["diff", "--name-only", "-z", "--no-renames", base.as_str()];
        if let Some(hd) = &head {
            a.push(hd);
        }
        match git(&top, &a) {
            Ok(o) => {
                o.split(|c| *c == 0).filter(|p| !p.is_empty()).map(|p| String::from_utf8_lossy(p).to_string()).collect()
            }
            Err(why) => {
                eprintln!("assay diff: {why}");
                return ExitCode::from(2);
            }
        }
    } else {
        Vec::new()
    };
    let changes = compare(&b, &h, &changed, flag);
    let flagged = |c: &Change| !c.code.is_empty();
    let mut found = Vec::new();
    for c in &changes {
        let (sev, code, msg) = if flagged(c) {
            (
                Severity::Error,
                "D001",
                format!(
                    "{} `{}` ({}) and the code it governs changed together: {}",
                    c.class.name(),
                    c.entry,
                    c.why,
                    c.code.join(", ")
                ),
            )
        } else {
            match c.class {
                Class::Weakening => (Severity::Warning, "D002", format!("weakening `{}`: {}", c.entry, c.why)),
                Class::Breaking => (Severity::Warning, "D003", format!("breaking `{}`: {}", c.entry, c.why)),
                Class::Unclassified => (Severity::Info, "D004", format!("unclassified `{}`: {}", c.entry, c.why)),
                _ => continue,
            }
        };
        let mut f = Found::new(c.path.clone(), c.line, 1, sev, code, msg);
        for p in &c.code {
            f = f.related(PathBuf::from(p), 1, 1, "governed code that changed");
        }
        found.push(f);
    }
    match format {
        Format::Text => {
            for c in &changes {
                println!(
                    "{:13} {} {}: {}  ({}:{})",
                    c.class.name(),
                    c.kind,
                    c.entry,
                    c.why,
                    report::uri(&c.path),
                    c.line
                );
                if flagged(c) {
                    println!("  D001 flagged: its governed code changed too: {}", c.code.join(", "));
                }
            }
            let n = |cl: Class| changes.iter().filter(|c| c.class == cl).count();
            println!(
                "{} changes: {} breaking, {} weakening, {} unclassified, {} flagged",
                changes.len(),
                n(Class::Breaking),
                n(Class::Weakening),
                n(Class::Unclassified),
                changes.iter().filter(|c| flagged(c)).count()
            );
        }
        Format::Json => {
            let list: Vec<Value> = changes
                .iter()
                .map(|c| {
                    json!({
                        "entry": c.entry, "kind": c.kind, "class": c.class.name(), "why": c.why,
                        "file": report::uri(&c.path), "line": c.line,
                        "flagged": flagged(c), "code": c.code,
                    })
                })
                .collect();
            report::print(&report::json_with(json!({ "base": base, "head": head, "changes": list }), &found));
        }
        Format::Sarif => report::print(&report::sarif("diff", &found)),
    }
    let fails = changes.iter().any(flagged)
        || fail_on.is_some_and(|l| {
            changes.iter().any(|c| c.class == Class::Breaking || (c.class == Class::Weakening && l == Class::Weakening))
        });
    if fails {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}
