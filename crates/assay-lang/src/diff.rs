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
use assay_check::binding::{bindings, Binding};
use assay_check::Analysis;
use assay_facts::rules::Detail;
use assay_syntax::ast::ItemKind;
use serde_json::{json, Value};
use std::cell::RefCell;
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
    /// The package the entry is in (its subjects are looked up in that package's `bind` blocks).
    pkg: String,
    /// The spec items whose code this entry governs (short names).
    subjects: Vec<String>,
    /// The item's tokens as written, for the entries whose value leaves some of them out: a
    /// change here with an equal value is reported, never called formatting.
    sig: Option<String>,
}

struct Side {
    an: Analysis,
    /// Every path in the tree.
    all: BTreeSet<String>,
    texts: BTreeMap<String, String>,
    rev: Option<String>,
    root: PathBuf,
    entries: BTreeMap<String, Entry>,
    binds: Vec<Binding>,
    /// File texts already read (each is a `git show`).
    cache: RefCell<BTreeMap<String, Option<String>>>,
}

struct Change {
    entry: String,
    kind: String,
    class: Class,
    why: String,
    path: PathBuf,
    line: usize,
    /// The entry was removed: `path` and `line` are where it was in BASE.
    in_base: bool,
    /// The governed code that changed with a weakening, breaking or unclassified entry.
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

impl Side {
    fn read(&self, path: &str) -> Option<String> {
        if let Some(t) = self.cache.borrow().get(path) {
            return t.clone();
        }
        let text = match &self.rev {
            Some(rev) => {
                let bytes = git(&self.root, &["show", &format!("{rev}:{path}")]).ok();
                bytes.and_then(|b| String::from_utf8(b).ok())
            }
            // A symlink is never followed: it could point outside the repository.
            None => {
                let full = self.root.join(path);
                match std::fs::symlink_metadata(&full) {
                    Ok(m) if m.file_type().is_file() => std::fs::read_to_string(full).ok(),
                    _ => None,
                }
            }
        };
        self.cache.borrow_mut().insert(path.to_string(), text.clone());
        text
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
            // The working tree is what git tracks plus what it doesn't ignore.
            None => {
                let out = git(root, &["ls-files", "-z", "--cached", "--others", "--exclude-standard"])?;
                for p in out.split(|b| *b == 0).filter(|p| !p.is_empty()) {
                    all.insert(String::from_utf8_lossy(p).to_string());
                }
            }
        }
        let mut side = Side {
            an: Analysis::new(),
            all,
            texts: BTreeMap::new(),
            rev: rev.map(str::to_string),
            root: root.to_path_buf(),
            entries: BTreeMap::new(),
            binds: Vec::new(),
            cache: RefCell::new(BTreeMap::new()),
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
            let q = qualified(&c.origin.package, &c.name);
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
            // Files can share a name inside one package: the one whose line names the check.
            let mut found = None;
            for f in files.iter().copied() {
                let fd = self.an.file(f);
                if fd.package != c.origin.package
                    || !fd.path.file_name().is_some_and(|n| n.to_string_lossy() == c.origin.file)
                {
                    continue;
                }
                let names_it =
                    fd.text.lines().nth(c.origin.line.saturating_sub(1)).is_some_and(|l| has_word(l, &c.name));
                if found.is_none() || names_it {
                    found = Some(f);
                }
                if names_it {
                    break;
                }
            }
            let path = found.map(|f| self.an.file(f).path.clone()).unwrap_or_default();
            entries.insert(
                format!("check:{q}"),
                Entry {
                    kind: "check".into(),
                    name: q,
                    value: v,
                    path,
                    line: c.origin.line,
                    pkg: c.origin.package.clone(),
                    subjects,
                    sig: None,
                },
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
                    pkg: package_of(&t.name),
                    subjects: vec![assay_ir::short(&t.name).to_string()],
                    sig: None,
                },
            );
        }
        // A surface a check uses is also in `module.ifaces`; it is indexed once, as `surface:`.
        for i in module.ifaces.iter().filter(|i| i.kind.as_str() != "surface") {
            let (path, line) = conform::item_site(&locs, &i.name).unwrap_or_default();
            entries.insert(
                format!("item:{}", i.name),
                Entry {
                    kind: i.kind.as_str().into(),
                    name: i.name.clone(),
                    value: serde_json::to_value(i).unwrap_or(Value::Null),
                    path,
                    line,
                    pkg: package_of(&i.name),
                    subjects: vec![assay_ir::short(&i.name).to_string()],
                    sig: None,
                },
            );
        }
        // Stores, machines, frames (with their `@grain`) and surfaces are read from the syntax
        // into a structured value; `bind` entries follow.
        let mut surfaces: BTreeMap<String, Value> = BTreeMap::new();
        for d in assay_ir::lower_surfaces(&self.an, &files) {
            let mut v = serde_json::to_value(&d).unwrap_or(Value::Null);
            if let Some(o) = v.as_object_mut() {
                o.remove("name");
            }
            surfaces.insert(d.name.clone(), v);
        }
        for f in files.iter().copied() {
            let fd = self.an.file(f);
            for item in &fd.parse.file.items {
                let text = |sp: assay_syntax::Span| &fd.text[sp.start as usize..sp.end as usize];
                let own_attrs = || -> Vec<String> { item.attrs.iter().map(|a| significant(text(a.span))).collect() };
                let (kind, name, value, subjects) = match &item.kind {
                    ItemKind::Store { name, store_kind, frames } => {
                        let fr: serde_json::Map<String, Value> =
                            frames.iter().map(|x| (x.name.text.clone(), frame_value(x, &fd.text))).collect();
                        let mut subjects = vec![name.text.clone()];
                        subjects.extend(frames.iter().map(|x| x.name.text.clone()));
                        ("store", name, json!({"kind": store_kind.text, "frames": fr, "attrs": own_attrs()}), subjects)
                    }
                    ItemKind::Frame(fr) => ("frame", &fr.name, frame_value(fr, &fd.text), vec![fr.name.text.clone()]),
                    ItemKind::Machine { name, target, transitions } => {
                        let mut t: Vec<String> = transitions
                            .iter()
                            .flat_map(|t| t.to.iter().map(move |to| format!("{} -> {}", t.from.text, to.text)))
                            .collect();
                        t.sort();
                        t.dedup();
                        // The machine governs the store its `for` target names, too.
                        let mut subjects = vec![name.text.clone()];
                        let target = target.as_ref().map(|e| significant(text(e.span)));
                        subjects.extend(target.iter().filter_map(|t| t.split_whitespace().next()).map(str::to_string));
                        ("machine", name, json!({"target": target, "transitions": t, "attrs": own_attrs()}), subjects)
                    }
                    ItemKind::Iface { kind: assay_syntax::ast::IfaceKind::Surface, name, members } => {
                        let mut v = surfaces.get(&qualified(&fd.package, &name.text)).cloned().unwrap_or(Value::Null);
                        // `@public(A, B)` is a set; any other attribute is kept as written.
                        let (mut public, mut other) = (Vec::new(), Vec::new());
                        for a in &item.attrs {
                            let t = significant(text(a.span));
                            match (a.name.text.as_str(), t.split_once('(')) {
                                ("public", Some((_, r))) => public.extend(
                                    r.trim()
                                        .trim_end_matches(')')
                                        .split(',')
                                        .map(|x| x.trim().to_string())
                                        .filter(|x| !x.is_empty()),
                                ),
                                _ => other.push(t),
                            }
                        }
                        public.sort();
                        public.dedup();
                        v["public"] = json!(public);
                        v["attrs"] = json!(other);
                        // A route's attributes (`@requires`, `@calls`, ...) as written, by route;
                        // its `effects` block; and its own text without the attributes, so a change
                        // the other fields miss is still seen (see `surface_parts`).
                        let (mut routes, mut effects, mut sigs) =
                            (serde_json::Map::new(), serde_json::Map::new(), serde_json::Map::new());
                        let (mut uses, mut own_effects) = (Vec::new(), Vec::new());
                        for m in members {
                            match m {
                                assay_syntax::ast::Member::Fn(f) => {
                                    let n = f.name.text.clone();
                                    routes.insert(
                                        n.clone(),
                                        json!(f.attrs.iter().map(|a| significant(text(a.span))).collect::<Vec<_>>()),
                                    );
                                    effects.insert(
                                        n.clone(),
                                        json!(f.effects.as_ref().map(|e| significant(text(e.span)))),
                                    );
                                    // The route's text without its attributes (compared on their own).
                                    let mut cuts: Vec<assay_syntax::Span> = f.attrs.iter().map(|a| a.span).collect();
                                    cuts.sort_by_key(|c| c.start);
                                    let (mut at, mut kept) = (f.span.start, String::new());
                                    for c in cuts {
                                        if c.start >= at {
                                            kept.push_str(&fd.text[at as usize..c.start as usize]);
                                            kept.push(' ');
                                            at = c.end;
                                        }
                                    }
                                    kept.push_str(&fd.text[at as usize..f.span.end as usize]);
                                    sigs.insert(n, json!(significant(&kept)));
                                }
                                assay_syntax::ast::Member::Uses(ps) => uses.extend(ps.iter().map(|p| p.text())),
                                assay_syntax::ast::Member::Effects(e) => own_effects.push(significant(text(e.span))),
                                _ => {}
                            }
                        }
                        uses.sort();
                        own_effects.sort();
                        v["route_attrs"] = Value::Object(routes);
                        v["route_effects"] = Value::Object(effects);
                        v["route_text"] = Value::Object(sigs);
                        v["member_uses"] = json!(uses);
                        v["member_effects"] = json!(own_effects);
                        ("surface", name, v, vec![name.text.clone()])
                    }
                    _ => continue,
                };
                let sig = Some(significant(text(item.span)));
                let name = qualified(&fd.package, &name.text);
                let (line, _) = fd.human(item.span.start as usize);
                entries.insert(
                    format!("{kind}:{name}"),
                    Entry {
                        kind: kind.into(),
                        name,
                        value,
                        path: fd.path.clone(),
                        line,
                        pkg: fd.package.clone(),
                        subjects,
                        sig,
                    },
                );
            }
        }
        self.binds = bindings(&self.an);
        for b in &self.binds {
            let fd = self.an.file(b.item.file);
            for e in &b.entries {
                let name = qualified(&b.package, &e.name);
                let (line, _) = fd.human(e.span.start as usize);
                entries.insert(
                    format!("bind:{name}"),
                    Entry {
                        kind: "bind".into(),
                        name,
                        value: json!({"lang": b.lang, "root": b.root, "kind": e.kind, "arg": e.arg}),
                        path: fd.path.clone(),
                        line,
                        pkg: b.package.clone(),
                        subjects: Vec::new(),
                        sig: None,
                    },
                );
            }
        }
        for r in rules.entry_views() {
            let pkg = files
                .iter()
                .map(|f| self.an.file(*f))
                .find(|fd| fd.path == r.at.path)
                .map(|fd| fd.package.clone())
                .unwrap_or_default();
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
                format!("rule:{}", qualified(&pkg, &r.name)),
                Entry {
                    kind: kind.into(),
                    name: r.name.clone(),
                    value,
                    path: r.at.path.clone(),
                    line: r.at.line,
                    pkg,
                    subjects,
                    sig: None,
                },
            );
        }
        self.entries = entries;
    }

    /// The code a bound item of package `pkg` names: `(project root, kind, argument)` of its
    /// `bind` entry. Only a `bind` block of that package (or one above it) counts.
    fn binding_of(&self, item: &str, pkg: &str) -> Option<(String, String, String)> {
        for b in &self.binds {
            if !(b.package == pkg || pkg.strip_prefix(b.package.as_str()).is_some_and(|r| r.starts_with("::"))) {
                continue;
            }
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

fn qualified(pkg: &str, name: &str) -> String {
    if pkg.is_empty() {
        name.to_string()
    } else {
        format!("{pkg}::{name}")
    }
}

fn package_of(qualified: &str) -> String {
    qualified.rsplit_once("::").map(|(p, _)| p.to_string()).unwrap_or_default()
}

/// The tokens of `text` without spaces, comments and blank lines, so two texts that differ only
/// in how they read have the same signature.
fn significant(text: &str) -> String {
    use assay_syntax::{lexer::lex, T};
    let mut out = String::new();
    let mut newline = false;
    for t in lex(text) {
        match t.kind {
            T::Comment | T::DocComment => {}
            T::Newline => newline = !out.is_empty(),
            _ => {
                out.push(if newline { '\n' } else { ' ' });
                newline = false;
                out.push_str(&text[t.span.start as usize..t.span.end as usize]);
            }
        }
    }
    out
}

fn has_word(text: &str, w: &str) -> bool {
    let ident = |c: char| c.is_alphanumeric() || c == '_';
    text.match_indices(w).any(|(i, _)| {
        !text[..i].chars().next_back().is_some_and(ident) && !text[i + w.len()..].chars().next().is_some_and(ident)
    })
}

/// The changed files that are the code of `item`, through `bind`.
fn governed(item: &str, pkg: &str, sides: [&Side; 2], changed: &[String]) -> Vec<String> {
    let mut out = BTreeSet::new();
    for side in sides {
        let Some((root, kind, arg)) = side.binding_of(item, pkg) else { continue };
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

/// A range that changed. A record field's narrower range is a stronger promise about the data.
/// A law binder's narrower range draws fewer cases, so the law is promised over less: weaker.
/// A range that moved both ways is classed by its worst end: some end admits more (or checks
/// less), so it weakens.
fn range_part(a: &Value, b: &Value, what: &str, binder: bool) -> Part {
    let (Some(x), Some(y)) = (bounds(a), bounds(b)) else {
        return (Class::Unclassified, format!("{what} changed, with bounds that aren't plain numbers"));
    };
    if x == y {
        return (Class::Neutral, format!("{what} rewritten, with the same bounds"));
    }
    let narrower = within(y, x);
    let wider = within(x, y);
    match (narrower, wider, binder) {
        (true, _, false) => (Class::Strengthening, format!("{what} narrower")),
        (_, true, false) => (Class::Weakening, format!("{what} wider")),
        (true, _, true) => (Class::Weakening, format!("{what} narrower: the law is checked over fewer inputs")),
        (_, true, true) => (Class::Strengthening, format!("{what} wider: the law is checked over more inputs")),
        _ => (Class::Weakening, format!("{what} moved: wider at one end, narrower at the other")),
    }
}

/// `tol` as `mode → value` (`exact` is 0, the tightest), or `None` where a value isn't a number.
fn tol_modes(v: &Value) -> Option<BTreeMap<String, Option<f64>>> {
    let mut out = BTreeMap::new();
    for p in v.as_array()? {
        let mode = p["mode"].as_str().unwrap_or("").to_string();
        let n = if mode == "exact" { Some(0.0) } else { num(&p["value"]) };
        out.insert(mode, n);
    }
    Some(out)
}

/// `tol` is a disjunction (§8.2): a result passes if any mode passes. So the modes are compared
/// by name, not by position. No `tol` compares exactly, so adding one loosens.
fn tol_parts(a: &Value, b: &Value) -> Vec<Part> {
    let (x, y) = (tol_modes(a).filter(|m| !m.is_empty()), tol_modes(b).filter(|m| !m.is_empty()));
    let (x, y) = match (x, y) {
        (None, None) => return Vec::new(),
        (None, Some(_)) => return vec![(Class::Weakening, "`tol` added: no `tol` compares exactly".into())],
        (Some(_), None) => return vec![(Class::Strengthening, "`tol` removed: it now compares exactly".into())],
        (Some(x), Some(y)) => (x, y),
    };
    let mut out = Vec::new();
    for (m, v) in &y {
        match (x.get(m), v) {
            (None, _) => out.push((Class::Weakening, format!("`tol` mode `{m}` added"))),
            (Some(Some(o)), Some(n)) if n < o => out.push((Class::Strengthening, format!("`tol` {m} tighter"))),
            (Some(Some(o)), Some(n)) if n > o => out.push((Class::Weakening, format!("`tol` {m} wider"))),
            (Some(Some(o)), Some(n)) if n == o => {}
            _ => out.push((Class::Unclassified, format!("`tol` {m} value isn't a plain number"))),
        }
    }
    for m in x.keys().filter(|m| !y.contains_key(*m)) {
        out.push((Class::Strengthening, format!("`tol` mode `{m}` removed")));
    }
    out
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
        out.extend(tol_parts(&a["tol"], &b["tol"]));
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
                            out.push(range_part(
                                &p["ty"]["range"],
                                &q["ty"]["range"],
                                &format!("range of `{n}`"),
                                true,
                            ));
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
                            (false, false) => out.push((
                                Class::Weakening,
                                format!(
                                    "providers `{n}` checks changed both ways: no longer {}, now also {}",
                                    list(gone),
                                    list(came)
                                ),
                            )),
                            (true, true) => {}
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
        range_part(&a["ty"]["range"], &b["ty"]["range"], &format!("range of field `{f}`"), false)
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

/// A frame (or a store's table) as a value: its `@grain` and other attributes, its columns and
/// whether it is open (`..`).
fn frame_value(f: &assay_syntax::ast::Frame, text: &str) -> Value {
    let at = |sp: assay_syntax::Span| text[sp.start as usize..sp.end as usize].to_string();
    let mut grain = None;
    let mut other = Vec::new();
    for a in &f.attrs {
        let t = significant(&at(a.span));
        if a.name.text == "grain" {
            grain = Some(t);
        } else {
            other.push(t);
        }
    }
    let mut cols = serde_json::Map::new();
    for c in &f.fields {
        let sp = c.ty.span;
        let first = c.ty.attrs.first().map(|a| a.span.start).unwrap_or(sp.end);
        let mut ty = significant(&text[sp.start as usize..first as usize]);
        let (mut key, mut unique) = (false, false);
        for a in &c.ty.attrs {
            match a.name.text.as_str() {
                "key" => key = true,
                "unique" => unique = true,
                _ => {
                    ty.push(' ');
                    ty.push_str(&significant(&at(a.span)));
                }
            }
        }
        cols.insert(c.name.text.clone(), json!({"ty": ty, "key": key, "unique": unique}));
    }
    json!({"grain": grain, "attrs": other, "columns": cols, "open": f.open.is_some()})
}

fn frame_parts(a: &Value, b: &Value, who: &str, table: bool) -> Vec<Part> {
    let mut out = Vec::new();
    let (x, y) =
        (a["columns"].as_object().cloned().unwrap_or_default(), b["columns"].as_object().cloned().unwrap_or_default());
    for (n, c) in &y {
        match x.get(n) {
            None => out.push((Class::Additive, format!("{who}column `{n}` added"))),
            Some(o) => {
                if o["ty"] != c["ty"] {
                    out.push((Class::Breaking, format!("{who}type of column `{n}` changed")));
                }
                match (o["unique"] == true, c["unique"] == true) {
                    (false, true) => out.push((Class::Strengthening, format!("{who}`@unique` added on `{n}`"))),
                    (true, false) => out.push((Class::Weakening, format!("{who}`@unique` removed from `{n}`"))),
                    _ => {}
                }
            }
        }
    }
    for n in x.keys().filter(|n| !y.contains_key(*n)) {
        out.push((Class::Breaking, format!("{who}column `{n}` removed")));
    }
    if table {
        // A store's table has the key of its `@key` column, or `id` when none is marked (§5.2,
        // whether or not an `id` column is written: the lowering adds it): it is the row's
        // identity, so moving it is breaking like `@grain`; an explicit `@key` on `id` changes
        // nothing.
        let key = |cols: &serde_json::Map<String, Value>| -> String {
            cols.iter().find(|(_, c)| c["key"] == true).map(|(n, _)| n.clone()).unwrap_or_else(|| "id".to_string())
        };
        let (ka, kb) = (key(&x), key(&y));
        if ka != kb {
            out.push((Class::Breaking, format!("{who}key moved from `{ka}` to `{kb}`")));
        } else if x.iter().any(|(n, c)| y.get(n).is_some_and(|d| d["key"] != c["key"])) {
            out.push((Class::Neutral, format!("{who}`@key` written or dropped on the column that is the key anyway")));
        }
    } else {
        // A top-level frame has no implicit key: a `@key` added is stricter, one removed is looser.
        let keys = |c: &serde_json::Map<String, Value>| -> BTreeSet<String> {
            c.iter().filter(|(_, c)| c["key"] == true).map(|(n, _)| n.clone()).collect()
        };
        let (ka, kb) = (keys(&x), keys(&y));
        for n in ka.difference(&kb).filter(|n| y.contains_key(*n)) {
            out.push((Class::Weakening, format!("{who}`@key` removed from `{n}`")));
        }
        for n in kb.difference(&ka).filter(|n| x.contains_key(*n)) {
            out.push((Class::Strengthening, format!("{who}`@key` added on `{n}`")));
        }
    }
    if a["grain"] != b["grain"] {
        out.push((Class::Breaking, format!("{who}`@grain` changed")));
    }
    if a["attrs"] != b["attrs"] {
        out.push((Class::Unclassified, format!("{who}attributes changed")));
    }
    if a["open"] != b["open"] {
        out.push((Class::Unclassified, format!("{who}open (`..`) changed")));
    }
    out
}

fn store_parts(a: &Value, b: &Value) -> Vec<Part> {
    let mut out = Vec::new();
    let (x, y) =
        (a["frames"].as_object().cloned().unwrap_or_default(), b["frames"].as_object().cloned().unwrap_or_default());
    for (n, f) in &y {
        match x.get(n) {
            None => out.push((Class::Additive, format!("table `{n}` added"))),
            Some(o) if o != f => out.extend(frame_parts(o, f, &format!("table `{n}`: "), true)),
            _ => {}
        }
    }
    for n in x.keys().filter(|n| !y.contains_key(*n)) {
        out.push((Class::Breaking, format!("table `{n}` removed")));
    }
    if a["kind"] != b["kind"] {
        out.push((Class::Unclassified, "the kind of store changed".into()));
    }
    if a["attrs"] != b["attrs"] {
        out.push((Class::Unclassified, "attributes of the store changed".into()));
    }
    out
}

fn machine_parts(a: &Value, b: &Value) -> Vec<Part> {
    let mut out = Vec::new();
    let (x, y) = (strings(&a["transitions"]), strings(&b["transitions"]));
    let states = |s: &BTreeSet<String>| -> BTreeSet<String> {
        s.iter().flat_map(|t| t.split(" -> ").map(str::to_string).collect::<Vec<_>>()).collect()
    };
    let (sx, sy) = (states(&x), states(&y));
    for s in sy.difference(&sx) {
        out.push((Class::Additive, format!("state `{s}` added")));
    }
    for s in sx.difference(&sy) {
        out.push((Class::Breaking, format!("state `{s}` removed")));
    }
    let known = |t: &String, s: &BTreeSet<String>| t.split(" -> ").all(|p| s.contains(p));
    for t in y.difference(&x).filter(|t| known(t, &sx)) {
        out.push((Class::Additive, format!("transition `{t}` added")));
    }
    for t in x.difference(&y).filter(|t| known(t, &sy)) {
        out.push((Class::Breaking, format!("transition `{t}` removed")));
    }
    // A new row starts in a state with no incoming transition, or in any state when every state
    // has one (§5.2). A start lost narrows what code may write: breaking.
    let starts = |t: &BTreeSet<String>, s: &BTreeSet<String>| -> BTreeSet<String> {
        let into: BTreeSet<String> =
            t.iter().filter_map(|x| x.split_once(" -> ").map(|(_, to)| to.to_string())).collect();
        let none: BTreeSet<String> = s.difference(&into).cloned().collect();
        if none.is_empty() {
            s.clone()
        } else {
            none
        }
    };
    let (px, py) = (starts(&x, &sx), starts(&y, &sy));
    for s in sx.intersection(&sy) {
        match (px.contains(s), py.contains(s)) {
            (true, false) => out.push((Class::Breaking, format!("state `{s}` can no longer start a row"))),
            (false, true) => out.push((Class::Additive, format!("state `{s}` can now start a row"))),
            _ => {}
        }
    }
    if a["target"] != b["target"] {
        out.push((Class::Unclassified, "the column the machine is for changed".into()));
    }
    if a["attrs"] != b["attrs"] {
        out.push((Class::Unclassified, "attributes of the machine changed".into()));
    }
    out
}

/// A type seen from a `surface`: what a caller sends (`input`) or gets back. A wider accepted
/// input is additive and a narrower one breaking; a stricter response guarantee strengthens and a
/// looser one weakens. Anything else that differs is a different type: breaking.
fn io_parts(what: &str, a: &Value, b: &Value, input: bool) -> Vec<Part> {
    let strip = |v: &Value| {
        let mut v = without(v, "alias");
        if let Some(o) = v.as_object_mut() {
            o.remove("range");
            o.remove("checks");
        }
        v
    };
    let opt = |v: &Value| v["ty"]["kind"] == "option";
    let inner = |v: &Value| if opt(v) { v["ty"]["of"].clone() } else { v.clone() };
    let mut out = Vec::new();
    match (opt(a), opt(b)) {
        (false, true) if input => out.push((Class::Additive, format!("{what} made optional"))),
        (true, false) if input => out.push((Class::Breaking, format!("{what} made required"))),
        (false, true) => out.push((Class::Weakening, format!("{what} may now be absent"))),
        (true, false) => out.push((Class::Strengthening, format!("{what} is now always present"))),
        _ => {}
    }
    let (a, b) = (inner(a), inner(b));
    // A response `Result<T, E>`: its success type is the response; its error type is compared whole.
    if !input && a["ty"]["kind"] == "result" && b["ty"]["kind"] == "result" {
        if a["ty"]["err"] != b["ty"]["err"] {
            out.push((Class::Breaking, format!("error type of {what} changed")));
        }
        out.extend(io_parts(what, &a["ty"]["ok"], &b["ty"]["ok"], false));
        return out;
    }
    if strip(&a) != strip(&b) {
        out.push((Class::Breaking, format!("type of {what} changed")));
        return out;
    }
    if a["checks"] != b["checks"] {
        out.push((Class::Unclassified, format!("`@where` of {what} changed")));
    }
    if a["range"] != b["range"] {
        out.push(match (bounds(&a["range"]), bounds(&b["range"])) {
            (Some(x), Some(y)) if x == y => {
                (Class::Neutral, format!("range of {what} rewritten, with the same bounds"))
            }
            (Some(x), Some(y)) => {
                let (narrower, wider) = (within(y, x), within(x, y));
                match (input, narrower, wider) {
                    (true, true, _) => (Class::Breaking, format!("range of {what} narrower: less is accepted")),
                    (true, _, true) => (Class::Additive, format!("range of {what} wider: more is accepted")),
                    (true, ..) => (Class::Breaking, format!("range of {what} moved: narrower at one end")),
                    (false, true, _) => {
                        (Class::Strengthening, format!("range of {what} narrower: a stricter guarantee"))
                    }
                    (false, _, true) => (Class::Weakening, format!("range of {what} wider: a looser guarantee")),
                    (false, ..) => (Class::Weakening, format!("range of {what} moved: looser at one end")),
                }
            }
            _ => (Class::Unclassified, format!("range of {what} changed, with bounds that aren't plain numbers")),
        });
    }
    out
}

/// A surface route (an operation): its method (`async`, fallible), its fields (parameters) and
/// its response.
fn route_parts(n: &str, a: &Value, b: &Value) -> Vec<Part> {
    let mut out = Vec::new();
    if a["is_async"] != b["is_async"] || a["fallible"] != b["fallible"] {
        out.push((Class::Breaking, format!("method of route `{n}` changed (async or fallible)")));
    }
    let (x, y) = (by_name(&a["params"]), by_name(&b["params"]));
    for (f, p) in &y {
        match x.get(f) {
            None if p["ty"]["ty"]["kind"] == "option" => {
                out.push((Class::Additive, format!("optional field `{f}` added to `{n}`")))
            }
            None => out.push((Class::Breaking, format!("required field `{f}` added to `{n}`: callers don't send it"))),
            Some(o) => out.extend(io_parts(&format!("field `{f}` of `{n}`"), &o["ty"], &p["ty"], true)),
        }
    }
    for f in x.keys().filter(|f| !y.contains_key(*f)) {
        out.push((Class::Breaking, format!("field `{f}` removed from `{n}`")));
    }
    let order = |v: &Value| -> Vec<String> {
        v.as_array().into_iter().flatten().filter_map(|p| p["name"].as_str().map(str::to_string)).collect()
    };
    if x.len() == y.len() && x.keys().eq(y.keys()) && order(&a["params"]) != order(&b["params"]) {
        out.push((Class::Breaking, format!("fields of `{n}` reordered")));
    }
    out.extend(io_parts(&format!("response of `{n}`"), &a["ret"], &b["ret"], false));
    if a["promises"] != b["promises"] {
        out.push((Class::Unclassified, format!("promises of `{n}` changed")));
    }
    out
}

/// The terms of a plain `@requires(A && B)`; `None` for anything with `||`, `!` or grouping.
fn requires_terms(attr: &str) -> Option<BTreeSet<String>> {
    let inner = attr.trim().strip_prefix("@requires")?.trim().strip_prefix('(')?.strip_suffix(')')?;
    if inner.contains("||") || inner.contains('!') || inner.contains('(') || inner.contains(')') {
        return None;
    }
    Some(inner.split("&&").map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect())
}

/// A route's attributes other than what `promises` carries are compared on their own. `@requires`
/// is the set of conditions a caller must meet: fewer is weakening, more is strengthening. Any
/// other attribute that changed is `unclassified`.
fn route_attr_parts(n: &str, a: &Value, b: &Value) -> Vec<Part> {
    // Tokens are stored space-separated (`@ requires ( A )`): compare them compacted.
    let texts = |v: &Value| -> Vec<String> {
        strings(v).into_iter().map(|t| t.split_whitespace().collect::<String>()).collect()
    };
    let (x, y) = (texts(a), texts(b));
    let mut out = Vec::new();
    let is_req = |t: &String| t.trim_start().starts_with("@requires");
    let (rx, ry): (Vec<&String>, Vec<&String>) =
        (x.iter().filter(|t| is_req(t)).collect(), y.iter().filter(|t| is_req(t)).collect());
    if rx != ry {
        let terms = |r: &[&String]| -> Option<BTreeSet<String>> {
            let mut all = BTreeSet::new();
            for t in r {
                all.extend(requires_terms(t)?);
            }
            Some(all)
        };
        match (terms(&rx), terms(&ry)) {
            // The same conditions in another order (or split across attributes): not a change.
            (Some(p), Some(q)) if p == q => {
                out.push((Class::Neutral, format!("`@requires` of `{n}`: the same conditions, written differently")))
            }
            (Some(p), Some(q)) if q.is_superset(&p) => out
                .push((Class::Strengthening, format!("`@requires` of `{n}` tightened: more is required of a caller"))),
            (Some(p), Some(q)) if p.is_superset(&q) => {
                out.push((Class::Weakening, format!("`@requires` of `{n}` loosened: less is required of a caller")))
            }
            _ => out.push((
                Class::Unclassified,
                format!("`@requires` of `{n}` changed in a way that isn't plainly looser or tighter"),
            )),
        }
    }
    // The promise attributes are compared by `route_parts`; the route's text is still guarded.
    let is_promise = |t: &String| {
        ["concurrency", "delivery", "ordering", "cancel_safe"]
            .iter()
            .any(|p| t.trim_start().strip_prefix('@').is_some_and(|r| r.starts_with(p)))
    };
    let other =
        |v: &[String]| -> BTreeSet<String> { v.iter().filter(|t| !is_req(t) && !is_promise(t)).cloned().collect() };
    if other(&x) != other(&y) {
        out.push((Class::Unclassified, format!("attributes of `{n}` changed")));
    }
    out
}

fn surface_parts(a: &Value, b: &Value) -> Vec<Part> {
    let mut out = Vec::new();
    let (x, y) = (by_name(&a["ops"]), by_name(&b["ops"]));
    for (n, o) in &y {
        match x.get(n) {
            None => out.push((Class::Additive, format!("route `{n}` added"))),
            Some(p) => {
                let mut mine = Vec::new();
                if p != o {
                    mine.extend(route_parts(n, p, o));
                }
                if a["route_attrs"][n] != b["route_attrs"][n] {
                    mine.extend(route_attr_parts(n, &a["route_attrs"][n], &b["route_attrs"][n]));
                }
                if a["route_effects"][n] != b["route_effects"][n] {
                    mine.push((Class::Unclassified, format!("effects of `{n}` changed")));
                }
                // The guard: a route whose text changed but that produced no part is reported.
                if mine.is_empty() && a["route_text"][n] != b["route_text"][n] {
                    mine.push((Class::Unclassified, format!("route `{n}` changed outside what `assay diff` compares")));
                }
                out.extend(mine);
            }
        }
    }
    for n in x.keys().filter(|n| !y.contains_key(*n)) {
        out.push((Class::Breaking, format!("route `{n}` removed or renamed")));
    }
    let (p, q) = (strings(&a["public"]), strings(&b["public"]));
    for n in q.difference(&p) {
        out.push((Class::Additive, format!("`{n}` made public")));
    }
    for n in p.difference(&q) {
        out.push((Class::Breaking, format!("`{n}` no longer public")));
    }
    let rest = keys_differing(a, b, &["ops", "public", "route_attrs", "route_effects", "route_text"]);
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
        _ => vec![(Class::Weakening, format!("{what} (some allowed, some forbidden: classed by the weakening)"))],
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
        (false, false) => out.push((
            Class::Weakening,
            format!("`except` changed both ways: added {}, removed {}", list(came), list(gone)),
        )),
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
        "store" => store_parts(a, b),
        "frame" => frame_parts(a, b, "", false),
        "machine" => machine_parts(a, b),
        "surface" => surface_parts(a, b),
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

/// Entries whose change can't be judged without the code: a `bind` entry pointed at different
/// code. Any change to one is `unclassified`; a re-link that maps old to new is handled as a rename.
fn opaque(key: &str) -> bool {
    key.starts_with("bind:")
}

/// A whole surface, store, frame, machine or item added or removed.
fn whole(key: &str) -> bool {
    ["item:", "surface:", "store:", "frame:", "machine:"].iter().any(|p| key.starts_with(p))
}

/// Every record or enum a type reference names.
fn named_types(v: &Value, out: &mut BTreeSet<String>) {
    match v {
        Value::Object(o) => {
            if o.get("kind").and_then(Value::as_str) == Some("named") {
                if let Some(n) = o.get("name").and_then(Value::as_str) {
                    out.insert(n.to_string());
                }
            }
            o.values().for_each(|x| named_types(x, out));
        }
        Value::Array(a) => a.iter().for_each(|x| named_types(x, out)),
        _ => {}
    }
}

fn compare(base: &Side, head: &Side, changed: &[String], flag: bool) -> Vec<Change> {
    let changed_types: BTreeSet<String> = head
        .entries
        .iter()
        .filter(|(k, e)| k.starts_with("item:") && e.kind == "type")
        .filter(|(k, e)| base.entries.get(*k).is_some_and(|o| o.value != e.value))
        .map(|(_, e)| e.name.clone())
        .collect();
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
                pkg: e.pkg.clone(),
                subjects: e.subjects.clone(),
                sig: e.sig.clone(),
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
        let Some((_, okind, oarg)) = base.binding_of(assay_ir::short(&o.name), &o.pkg) else { continue };
        for new in &added {
            if taken.contains(new) {
                continue;
            }
            let n = &head.entries[new];
            let Some((_, nkind, narg)) = head.binding_of(assay_ir::short(&n.name), &n.pkg) else { continue };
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
    // The `bind` entries of a re-linked rename are the link itself: they aren't changes.
    let mut skip_head: BTreeSet<String> = BTreeSet::new();
    for (from, to, arg) in &renames {
        let old = base_entries.remove(&format!("item:{from}"));
        let h = &head.entries[&format!("item:{to}")];
        if let Some(mut e) = old {
            rename_in(&mut e.value, from, to);
            e.name = to.clone();
            base_entries.insert(format!("item:{to}"), e);
        }
        base_entries.remove(&format!("bind:{from}"));
        skip_head.insert(format!("bind:{to}"));
        for e in base_entries.values_mut() {
            rename_in(&mut e.value, from, to);
        }
        // The item's own `effects` lines follow it (a user rule that happens to be named
        // `Old_something` doesn't).
        let (sf, st) = (assay_ir::short(from), assay_ir::short(to));
        let moved: Vec<String> = base_entries
            .iter()
            .filter(|(_, e)| e.kind == "effects" && e.pkg == h.pkg && e.value["item"] == sf)
            .map(|(k, _)| k.clone())
            .collect();
        for k in moved {
            if let Some(mut e) = base_entries.remove(&k) {
                e.name = match e.value["op"].as_str() {
                    Some(op) => format!("{st}_{op}_effects"),
                    None => format!("{st}_effects"),
                };
                e.value["item"] = Value::String(st.to_string());
                for sub in e.subjects.iter_mut().filter(|x| *x == sf) {
                    *sub = st.to_string();
                }
                base_entries.insert(format!("rule:{}", qualified(&e.pkg, &e.name)), e);
            }
        }
        out.push(Change {
            entry: to.clone(),
            kind: h.kind.clone(),
            class: Class::Neutral,
            why: format!("renamed from `{from}`, re-linked by `bind` to `{arg}`"),
            path: h.path.clone(),
            line: h.line,
            in_base: false,
            code: Vec::new(),
        });
    }
    let keys: BTreeSet<&String> = base_entries.keys().chain(head.entries.keys()).collect();
    for k in keys {
        if skip_head.contains(k.as_str()) {
            continue;
        }
        let (a, b) = (base_entries.get(k), head.entries.get(k));
        let (class, why, e, subjects, in_base): (Class, String, &Entry, Vec<String>, bool) = match (a, b) {
            (Some(a), None) => {
                let c = if opaque(k) {
                    Class::Unclassified
                } else if whole(k) {
                    Class::Breaking
                } else {
                    Class::Weakening
                };
                (c, "removed".to_string(), a, a.subjects.clone(), true)
            }
            (None, Some(b)) => {
                let c = if opaque(k) {
                    Class::Unclassified
                } else if whole(k) {
                    Class::Additive
                } else {
                    Class::Strengthening
                };
                (c, "added".to_string(), b, b.subjects.clone(), false)
            }
            (Some(a), Some(b)) => {
                let mut ps = if a.value == b.value {
                    Vec::new()
                } else if opaque(k) {
                    vec![(
                        Class::Unclassified,
                        "binding pointed at different code: it can't be judged without the code".to_string(),
                    )]
                } else {
                    parts(&b.kind, &a.value, &b.value)
                };
                // Tokens changed that the value leaves out: reported, never called formatting.
                if a.value == b.value && a.sig != b.sig {
                    ps.push((Class::Unclassified, "changed outside what `assay diff` compares".to_string()));
                }
                if b.kind == "surface" {
                    // Its contents come from bound code and from the types it names, which
                    // aren't compared here: a change to either fails closed.
                    let mut used = BTreeSet::new();
                    named_types(&b.value, &mut used);
                    named_types(&a.value, &mut used);
                    // Close it over the records a used type names, on both sides.
                    let mut todo: Vec<String> = used.iter().cloned().collect();
                    while let Some(t) = todo.pop() {
                        let mut more = BTreeSet::new();
                        for side in [base, head] {
                            if let Some(e) = side.entries.get(&format!("item:{t}")) {
                                named_types(&e.value, &mut more);
                            }
                        }
                        for m in more {
                            if used.insert(m.clone()) {
                                todo.push(m);
                            }
                        }
                    }
                    for t in used.iter().filter(|t| changed_types.contains(*t)) {
                        ps.push((
                            Class::Unclassified,
                            format!("type `{t}` used by the surface changed; its effect on callers isn't compared"),
                        ));
                    }
                    if flag && !governed(assay_ir::short(&b.name), &b.pkg, [base, head], changed).is_empty() {
                        ps.push((
                            Class::Unclassified,
                            "its bound code changed; the surface extracted from the code isn't compared yet"
                                .to_string(),
                        ));
                    }
                }
                // Reordered or reformatted: nothing in it changed in meaning.
                let Some(worst) = ps.iter().map(|p| p.0).max() else { continue };
                let why = ps.iter().map(|p| p.1.clone()).collect::<Vec<_>>().join("; ");
                let mut s = a.subjects.clone();
                s.extend(b.subjects.clone());
                (worst, why, b, s, false)
            }
            (None, None) => continue,
        };
        let mut code = Vec::new();
        if flag && matches!(class, Class::Weakening | Class::Breaking | Class::Unclassified) {
            let mut set = BTreeSet::new();
            for s in subjects.iter().collect::<BTreeSet<_>>() {
                set.extend(governed(s, &e.pkg, [base, head], changed));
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
            in_base,
            code,
        });
    }
    // A file with no entry changed: either only how it reads changed, or something
    // `assay diff` doesn't compare did, which is reported rather than called formatting.
    let in_changes: BTreeSet<String> = out.iter().map(|c| c.path.to_string_lossy().to_string()).collect();
    let files: BTreeSet<&String> = base.texts.keys().chain(head.texts.keys()).collect();
    for f in files {
        if base.texts.get(f) != head.texts.get(f) && !in_changes.contains(f.as_str()) {
            let (class, why) = match (base.texts.get(f), head.texts.get(f)) {
                (Some(a), Some(b)) if significant(a) == significant(b) => {
                    (Class::Neutral, "formatting or comments only: no entry changed in meaning")
                }
                (Some(_), Some(_)) => (Class::Unclassified, "changed outside what `assay diff` classifies"),
                _ => (Class::Neutral, "file added or removed: no entry changed"),
            };
            out.push(Change {
                entry: f.clone(),
                kind: "file".into(),
                class,
                why: why.into(),
                path: PathBuf::from(f),
                line: 1,
                in_base: false,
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
    // A positional that is a rev is HEAD; one that is also a path is ambiguous, as in git.
    let head = match pos.first() {
        Some(p) if is_rev(&top, p) => {
            if Path::new(p).exists() {
                eprintln!("`{p}` is both a rev and a path: put paths after `--`\n{USAGE}");
                return ExitCode::from(2);
            }
            Some(pos.remove(0))
        }
        _ => None,
    };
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
        let mut list = Vec::new();
        // A working-tree HEAD also has the files git doesn't track yet.
        let mut runs = vec![a];
        if head.is_none() {
            runs.push(vec!["ls-files", "-z", "--others", "--exclude-standard"]);
        }
        for args in runs {
            match git(&top, &args) {
                Ok(o) => list.extend(
                    o.split(|c| *c == 0).filter(|p| !p.is_empty()).map(|p| String::from_utf8_lossy(p).to_string()),
                ),
                Err(why) => {
                    eprintln!("assay diff: {why}");
                    return ExitCode::from(2);
                }
            }
        }
        list
    } else {
        Vec::new()
    };
    let changes = compare(&b, &h, &changed, flag);
    // A flag is for what weakens or breaks; the code an unclassified entry governs is only named.
    let flagged = |c: &Change| !c.code.is_empty() && matches!(c.class, Class::Weakening | Class::Breaking);
    let mut found = Vec::new();
    for c in &changes {
        let at = if c.in_base { format!(" (in BASE at line {})", c.line) } else { String::new() };
        let (sev, code, msg) = if flagged(c) {
            (
                Severity::Error,
                "D001",
                format!(
                    "{} `{}` ({}){at} and the code it governs changed together: {}",
                    c.class.name(),
                    c.entry,
                    c.why,
                    c.code.join(", ")
                ),
            )
        } else {
            match c.class {
                Class::Weakening => (Severity::Warning, "D002", format!("weakening `{}`: {}{at}", c.entry, c.why)),
                Class::Breaking => (Severity::Warning, "D003", format!("breaking `{}`: {}{at}", c.entry, c.why)),
                Class::Unclassified => (
                    Severity::Info,
                    "D004",
                    format!(
                        "unclassified `{}`: {}{at}; it may hide a weakening{}",
                        c.entry,
                        c.why,
                        if c.code.is_empty() {
                            String::new()
                        } else {
                            format!(" (code it governs changed too: {})", c.code.join(", "))
                        }
                    ),
                ),
                _ => continue,
            }
        };
        // A removed entry's line is a BASE line; the file in HEAD may not have one there.
        let mut f = Found::new(c.path.clone(), if c.in_base { 1 } else { c.line }, 1, sev, code, msg);
        for p in &c.code {
            f = f.related(PathBuf::from(p), 1, 1, "governed code that changed");
        }
        found.push(f);
    }
    match format {
        Format::Text => {
            for c in &changes {
                println!(
                    "{:13} {} {}: {}  ({}:{}{})",
                    c.class.name(),
                    c.kind,
                    c.entry,
                    c.why,
                    report::uri(&c.path),
                    c.line,
                    if c.in_base { " in BASE" } else { "" }
                );
                if flagged(c) {
                    println!("  D001 flagged: its governed code changed too: {}", c.code.join(", "));
                }
            }
            let n = |cl: Class| changes.iter().filter(|c| c.class == cl).count();
            if n(Class::Unclassified) > 0 {
                println!(
                    "note: {} unclassified change(s) may hide a weakening; `--fail-on weakening` fails on them",
                    n(Class::Unclassified)
                );
            }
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
                        "side": if c.in_base { "base" } else { "head" },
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
            // Fail closed: an unclassified change may hide a weakening, so it counts as one.
            changes.iter().any(|c| {
                c.class == Class::Breaking
                    || (l == Class::Weakening && matches!(c.class, Class::Weakening | Class::Unclassified))
            })
        });
    if fails {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}
