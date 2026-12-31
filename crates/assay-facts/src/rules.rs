//! Checking `rules` entries and `effects` lines against [`Facts`].
//!
//! Each becomes an entry with a status, like a law (reference §8.7): a `rules` entry by its
//! name, an `effects` line as `Item_effects` (or `Item_op_effects` for one operation's).
//! - `not_inside(e, scope: s)`: nothing inside a scope of kind `s` has effect `e`, itself or
//!   through what it calls. `await` is only ever where it is written. In an `executor` scope
//!   a call to another async function isn't followed: that function is a scope of its own.
//! - `never_uses(A, B)`: A's code doesn't refer to B's (for a store, has no database access).
//! - `layers(A, B, …)`, top first: no layer's code refers to a layer above it.
//! - `only_effect(A, e)`: no code outside A has effect `e` itself.
//! - `only_via(A, B, via: [X, …])`: every reference from A's code to B's goes through a listed
//!   X: made from X's code, or to X itself (`B::op`). Any other is a site.
//! - `effects` on a component: its methods do only what the list allows, through what they
//!   call too. On an interface or external: so do the methods of every implementation in the
//!   code. `await` needs no listing: an `async fn` says it.
//!
//! A site in a function an `except` names is excepted; an entry whose every site is excepted
//! is **excepted**. An entry about a component the code doesn't have yet is **planned**.
//!
//! [`read`] takes what it needs from the spec; [`Spec::check`] checks it against the facts.

use crate::*;
use assay_check::analysis::{ItemId, Sym};
use assay_check::binding::Binding;
use assay_check::{Analysis, FileId};
use assay_syntax::ast::{Expr, ExprKind, IfaceKind, ItemKind, Member, Stmt};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Holds,
    Violated,
    Excepted,
    Planned,
    Unchecked,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Holds => "holds",
            Status::Violated => "violated",
            Status::Excepted => "excepted",
            Status::Planned => "planned",
            Status::Unchecked => "unchecked",
        }
    }
}

/// Where an entry is in the spec.
#[derive(Serialize, Clone, Debug)]
pub struct SpecAt {
    pub path: PathBuf,
    pub line: usize,
    pub col: usize,
    pub source: String,
}

/// One entry's result.
#[derive(Clone, Debug)]
pub struct Verdict {
    /// The entry's name: a `rules` entry's own, or `Item_effects`.
    pub name: String,
    pub status: Status,
    /// What was checked (for holds), or why it wasn't (unchecked, planned).
    pub why: String,
    /// Where the code breaks it.
    pub sites: Vec<Site>,
    pub at: SpecAt,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Site {
    pub at: Loc,
    pub message: String,
    /// In a function an `except` names.
    pub excepted: bool,
}

/// What a rule's argument names.
#[derive(Clone, Debug)]
enum Named {
    Component(String),
    /// An interface or external.
    Interface(String),
    Store(String),
    Subsystem(String, Vec<Named>),
    /// Anything else: an effect or scope (`net`, `db.transaction`), as written.
    Words(String),
}

impl Named {
    fn shown(&self) -> &str {
        match self {
            Named::Component(n) | Named::Interface(n) | Named::Store(n) | Named::Subsystem(n, _) | Named::Words(n) => n,
        }
    }
}

/// An `except` path: its first segment, if that names something, and the rest.
#[derive(Clone, Debug)]
struct Except {
    head: Option<Named>,
    rest: String,
    whole: String,
}

#[derive(Clone, Debug)]
enum Entry {
    Rule {
        name: String,
        at: SpecAt,
        pred: Option<String>,
        args: Vec<Named>,
        scope: Option<String>,
        /// `via: [...]` of `only_via`.
        via: Vec<Except>,
        except: Vec<Except>,
    },
    Effects {
        name: String,
        at: SpecAt,
        component: bool,
        item: String,
        op: Option<String>,
        none: bool,
        allowed: Vec<String>,
    },
}

/// What the spec says that the code is checked against: its `rules` and `effects`, and the
/// names it declares (for coverage).
#[derive(Clone, Debug, Default)]
pub struct Spec {
    entries: Vec<Entry>,
    pub(crate) declared: Vec<Declared>,
    pub(crate) binding: Option<Binding>,
}

/// A name the spec declares that code can have.
#[derive(Clone, Debug)]
pub(crate) struct Declared {
    pub name: String,
    pub kind: Decl,
    pub at: SpecAt,
}

#[derive(Clone, Debug)]
pub(crate) enum Decl {
    /// A record, enum or opaque `type`: a type of the code (a refinement such as
    /// `type Money = f64 @unit(GBP)` is its base type, so has no code of its own).
    Type,
    /// An interface or external: a trait.
    Interface,
    Component,
    Subsystem,
    /// A store, with its frames: each a row type (`frame orders` is `OrdersRow`).
    Store(Vec<String>),
    /// A sketch's function.
    Function,
}

/// Read the `rules` entries and `effects` lines of `files`, and the binding that maps their
/// names to code.
pub fn read(an: &Analysis, files: &[FileId], binding: Option<&Binding>) -> Spec {
    let mut entries = Vec::new();
    let mut declared = Vec::new();
    for &f in files {
        let fd = an.file(f);
        let at = |offset: u32| {
            let (line, col) = fd.human(offset as usize);
            SpecAt { path: fd.path.clone(), line, col, source: fd.line_text(line - 1).to_string() }
        };
        for item in &fd.parse.file.items {
            let decl = match &item.kind {
                ItemKind::Record { .. } | ItemKind::Enum { .. } | ItemKind::Type { ty: None, .. } => Some(Decl::Type),
                ItemKind::Iface { kind: IfaceKind::Interface | IfaceKind::External, .. } => Some(Decl::Interface),
                ItemKind::Iface { kind: IfaceKind::Component, .. } => Some(Decl::Component),
                ItemKind::Subsystem { .. } => Some(Decl::Subsystem),
                ItemKind::Store { frames, .. } => {
                    Some(Decl::Store(frames.iter().map(|fr| fr.name.text.clone()).collect()))
                }
                _ => None,
            };
            if let (Some(kind), Some(name)) = (decl, item.kind.name()) {
                declared.push(Declared { name: name.text.clone(), kind, at: at(name.span.start) });
            }
            if let ItemKind::Sketch { stmts, .. } = &item.kind {
                for s in stmts {
                    if let Stmt::Fn(sig) = s {
                        declared.push(Declared {
                            name: sig.name.text.clone(),
                            kind: Decl::Function,
                            at: at(sig.name.span.start),
                        });
                    }
                }
            }
            match &item.kind {
                ItemKind::Rules { stmts } => {
                    for s in stmts {
                        let Stmt::Entry(e) = s else { continue };
                        let (mut pred, mut args, mut scope, mut via) = (None, Vec::new(), None, Vec::new());
                        if let ExprKind::Call(func, a) = &e.body.kind {
                            if let ExprKind::Path(p) = &func.kind {
                                pred = Some(p.text());
                            }
                            for x in a {
                                match &x.name {
                                    None => args.push(named(an, f, &x.value)),
                                    Some(n) if n.text == "scope" => scope = words(&x.value),
                                    Some(n) if n.text == "via" => {
                                        if let ExprKind::List(xs) = &x.value.kind {
                                            for v in xs {
                                                if let ExprKind::Path(p) = &v.kind {
                                                    via.push(except_of(an, f, p));
                                                }
                                            }
                                        }
                                    }
                                    Some(_) => {}
                                }
                            }
                        }
                        let except = e.except.iter().flatten().map(|p| except_of(an, f, p)).collect();
                        entries.push(Entry::Rule {
                            name: e.name.text.clone(),
                            at: at(e.name.span.start),
                            pred,
                            args,
                            scope,
                            via,
                            except,
                        });
                    }
                }
                ItemKind::Iface {
                    kind: kind @ (IfaceKind::Interface | IfaceKind::External | IfaceKind::Component),
                    name,
                    members,
                } => {
                    let component = *kind == IfaceKind::Component;
                    let list = |e: &assay_syntax::ast::Effects| -> Vec<String> {
                        if e.none {
                            Vec::new()
                        } else {
                            e.list
                                .iter()
                                .map(|x| {
                                    let head = x.path.iter().map(|n| n.text.as_str()).collect::<Vec<_>>().join(".");
                                    with_args(head, x.args.iter().map(words))
                                })
                                .collect()
                        }
                    };
                    for m in members {
                        match m {
                            Member::Effects(e) => entries.push(Entry::Effects {
                                name: format!("{}_effects", name.text),
                                at: at(e.span.start),
                                component,
                                item: name.text.clone(),
                                op: None,
                                none: e.none,
                                allowed: list(e),
                            }),
                            Member::Fn(sig) => {
                                if let Some(e) = &sig.effects {
                                    entries.push(Entry::Effects {
                                        name: format!("{}_{}_effects", name.text, sig.name.text),
                                        at: at(e.span.start),
                                        component,
                                        item: name.text.clone(),
                                        op: Some(sig.name.text.clone()),
                                        none: e.none,
                                        allowed: list(e),
                                    });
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
    Spec { entries, declared, binding: binding.cloned() }
}

/// A path in an `except` or `via` list: its first segment, if that names something, and the rest.
fn except_of(an: &Analysis, file: FileId, p: &assay_syntax::ast::Path) -> Except {
    let head = match an.resolve_segs(file, &[p.segs[0].text.as_str()]) {
        Some(Sym::Item(id)) => item_named(an, id),
        _ => None,
    };
    let rest = p.segs[1..].iter().map(|s| s.text.as_str()).collect::<Vec<_>>().join("::");
    Except { head, rest, whole: p.text() }
}

fn named(an: &Analysis, file: FileId, e: &Expr) -> Named {
    if let ExprKind::Path(p) = &e.kind {
        if let Some(Sym::Item(id)) = an.resolve_path(file, p) {
            if let Some(n) = item_named(an, id) {
                return n;
            }
        }
    }
    Named::Words(words(e).unwrap_or_default())
}

fn item_named(an: &Analysis, id: ItemId) -> Option<Named> {
    match &an.item(id).kind {
        ItemKind::Iface { kind: IfaceKind::Component, name, .. } => Some(Named::Component(name.text.clone())),
        ItemKind::Iface { kind: IfaceKind::Interface | IfaceKind::External, name, .. } => {
            Some(Named::Interface(name.text.clone()))
        }
        ItemKind::Store { name, .. } => Some(Named::Store(name.text.clone())),
        ItemKind::Subsystem { name, members } => Some(Named::Subsystem(
            name.text.clone(),
            members
                .iter()
                .filter_map(|m| match an.resolve_path(id.file, m) {
                    Some(Sym::Item(mid)) => item_named(an, mid),
                    _ => None,
                })
                .collect(),
        )),
        _ => None,
    }
}

/// An effect or scope as written: `net`, `db.transaction`.
fn words(e: &Expr) -> Option<String> {
    match &e.kind {
        ExprKind::Path(p) => Some(p.segs.iter().map(|s| s.text.as_str()).collect::<Vec<_>>().join(".")),
        ExprKind::Field(base, n) => Some(format!("{}.{}", words(base)?, n.text)),
        ExprKind::Call(f, args) => Some(with_args(words(f)?, args.iter().map(|a| words(&a.value)))),
        _ => None,
    }
}

/// `db.write(orders, stock)`: an effect's name with the tables or services it lists. An argument
/// that isn't a plain name (`"orders"`, `orders.*`, `1`) stays as [`NOT_A_NAME`], so the entry is
/// reported unchecked instead of reading as the wider one without it.
fn with_args(head: String, args: impl Iterator<Item = Option<String>>) -> String {
    let args: Vec<String> = args.map(|a| a.unwrap_or_else(|| NOT_A_NAME.to_string())).collect();
    if args.is_empty() {
        head
    } else {
        format!("{head}({})", args.join(", "))
    }
}

/// What `assay diff` reads of an entry (reference §16): the same entries as [`Spec::check`],
/// said in plain words.
#[derive(Clone, Debug)]
pub struct EntryView {
    /// The entry's name: a `rules` entry's own, or `Item_effects` / `Item_op_effects`.
    pub name: String,
    pub at: SpecAt,
    pub detail: Detail,
}

/// What an [`EntryView`] says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Detail {
    Rule {
        /// The rule's predicate (`never_uses`).
        pred: Option<String>,
        /// Its positional arguments, as written.
        args: Vec<String>,
        scope: Option<String>,
        via: Vec<String>,
        /// The `except { … }` paths, as written.
        except: Vec<String>,
    },
    Effects {
        /// The component, interface or external the line is in.
        item: String,
        /// The operation, for an operation's own line.
        op: Option<String>,
        /// `effects none`.
        none: bool,
        /// The effects the line allows (empty for `none`).
        allowed: Vec<String>,
    },
}

impl Spec {
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The entries, for `assay diff`.
    pub fn entry_views(&self) -> Vec<EntryView> {
        self.entries
            .iter()
            .map(|e| match e {
                Entry::Rule { name, at, pred, args, scope, via, except } => EntryView {
                    name: name.clone(),
                    at: at.clone(),
                    detail: Detail::Rule {
                        pred: pred.clone(),
                        args: args.iter().map(|a| a.shown().to_string()).collect(),
                        scope: scope.clone(),
                        via: via.iter().map(|x| x.whole.clone()).collect(),
                        except: except.iter().map(|x| x.whole.clone()).collect(),
                    },
                },
                Entry::Effects { name, at, item, op, none, allowed, .. } => EntryView {
                    name: name.clone(),
                    at: at.clone(),
                    detail: Detail::Effects {
                        item: item.clone(),
                        op: op.clone(),
                        none: *none,
                        allowed: allowed.clone(),
                    },
                },
            })
            .collect()
    }

    /// Check every entry against the facts, or report them all unchecked with the reason the
    /// facts couldn't be read.
    pub fn check(&self, facts: Result<&Facts, &str>) -> Vec<Verdict> {
        let facts = match facts {
            Ok(f) => f,
            Err(why) => {
                return self
                    .entries
                    .iter()
                    .map(|e| {
                        let (name, at) = e.head();
                        Verdict { name, status: Status::Unchecked, why: why.to_string(), sites: Vec::new(), at }
                    })
                    .collect()
            }
        };
        let code = Code::new(self.binding.as_ref(), facts);
        self.entries.iter().map(|e| code.verdict(e)).collect()
    }
}

impl Entry {
    fn head(&self) -> (String, SpecAt) {
        match self {
            Entry::Rule { name, at, .. } | Entry::Effects { name, at, .. } => (name.clone(), at.clone()),
        }
    }
}

/// What a spec name is in the code.
pub(crate) enum Target {
    /// Functions, and the ids of types, traits and modules that belong to it.
    Code { fns: Vec<usize>, ids: BTreeSet<String>, modules: Vec<String> },
    /// A store: its code is any database access.
    Store,
}

/// Why an entry has no verdict: planned (the code lacks what it names) or unchecked.
pub(crate) type NoVerdict = (Status, String);

/// The first place an effect is reached from a function: the calls on the way, then the use.
#[derive(Clone, Debug)]
pub(crate) struct Witness {
    /// The functions called on the way, the first called from the function itself.
    path: Vec<(usize, Loc)>,
    via: String,
    at: Loc,
}

pub(crate) struct Code<'a> {
    binding: Option<&'a Binding>,
    facts: &'a Facts,
    pub by_id: HashMap<&'a str, usize>,
    /// What each function does, itself or through static calls: following every call, and
    /// following only calls to functions that aren't async.
    pub reach_all: Vec<BTreeMap<String, Witness>>,
    reach_sync: Vec<BTreeMap<String, Witness>>,
}

impl<'a> Code<'a> {
    pub fn new(binding: Option<&'a Binding>, facts: &'a Facts) -> Self {
        let by_id = facts.functions.iter().enumerate().map(|(i, f)| (f.id.as_str(), i)).collect();
        let mut c = Code { binding, facts, by_id, reach_all: Vec::new(), reach_sync: Vec::new() };
        c.reach_all = c.reach(true);
        c.reach_sync = c.reach(false);
        c
    }

    /// Effects reached from each function, to a fixed point (calls may be recursive).
    fn reach(&self, follow_async: bool) -> Vec<BTreeMap<String, Witness>> {
        let fs = &self.facts.functions;
        let mut out: Vec<BTreeMap<String, Witness>> = fs
            .iter()
            .map(|f| {
                let mut m = BTreeMap::new();
                for u in &f.uses {
                    m.entry(u.effect.clone()).or_insert_with(|| Witness {
                        path: Vec::new(),
                        via: u.via.clone(),
                        at: u.at.clone(),
                    });
                }
                m
            })
            .collect();
        loop {
            let mut changed = false;
            for (i, f) in fs.iter().enumerate() {
                for r in &f.refs {
                    let Some(&g) = self.by_id.get(r.to.as_str()) else { continue };
                    if g == i || (!follow_async && fs[g].is_async) {
                        continue;
                    }
                    let theirs: Vec<(String, Witness)> = out[g].iter().map(|(e, w)| (e.clone(), w.clone())).collect();
                    for (e, w) in theirs {
                        // `.await` happens where it is written, never through a call.
                        if e == "await" || out[i].contains_key(&e) {
                            continue;
                        }
                        let mut path = vec![(g, r.at.clone())];
                        path.extend(w.path);
                        out[i].insert(e, Witness { path, via: w.via, at: w.at });
                        changed = true;
                    }
                }
            }
            if !changed {
                return out;
            }
        }
    }

    /// "calls `a` (src/lib.rs:4:5), which uses the network through `TcpStream::connect` (…)".
    fn explain(&self, w: &Witness, effect: &str) -> String {
        self.explain_all(w, &[effect])
    }

    /// Like [`Self::explain`], for several effects of one use: "reads files and blocks the thread".
    fn explain_all(&self, w: &Witness, effects: &[&str]) -> String {
        let mut s = String::new();
        for (k, (g, at)) in w.path.iter().enumerate() {
            s += &format!("{}calls `{}` ({at}), ", if k == 0 { "" } else { "which " }, self.facts.functions[*g].name);
        }
        let what = effects.iter().map(|e| phrase(e)).collect::<Vec<_>>().join(" and ");
        format!("{s}{}{what} through `{}` ({})", if w.path.is_empty() { "" } else { "which " }, w.via, w.at)
    }

    fn verdict(&self, e: &Entry) -> Verdict {
        let (name, at) = e.head();
        let result = match e {
            Entry::Rule { pred, args, scope, via, except, .. } => {
                self.rule(pred.as_deref(), args, scope.as_deref(), via).map(|(mut sites, why)| {
                    for s in &mut sites {
                        s.excepted = self.excepted(except, &s.at);
                    }
                    (sites, why)
                })
            }
            Entry::Effects { component, item, op, none, allowed, .. } => {
                self.effects(*component, item, op.as_deref(), *none, allowed)
            }
        };
        match result {
            Ok((mut sites, why)) => {
                sites.sort();
                sites.dedup();
                let status = if sites.is_empty() {
                    Status::Holds
                } else if sites.iter().all(|s| s.excepted) {
                    Status::Excepted
                } else {
                    Status::Violated
                };
                Verdict { name, status, why, sites, at }
            }
            Err((status, why)) => Verdict { name, status, why, sites: Vec::new(), at },
        }
    }

    // ------------------------------------------------------------------ rules

    fn rule(
        &self,
        pred: Option<&str>,
        args: &[Named],
        scope: Option<&str>,
        via: &[Except],
    ) -> Result<(Vec<Site>, String), NoVerdict> {
        let unchecked = |why: &str| Err((Status::Unchecked, why.to_string()));
        // An effect with an argument that isn't a name or names a schema, a scope with arguments:
        // not read as a wider or different one.
        for a in args {
            if let Named::Words(w) = a {
                if let Some(why) = effect_problem(w) {
                    return unchecked(&why);
                }
            }
        }
        if let Some(sc) = scope {
            if sc.contains('(') {
                return unchecked("`scope:` takes no arguments (`lock`, `db.transaction`, `executor`)");
            }
        }
        match pred {
            Some("not_inside") => {
                let (Some(Named::Words(effect)), Some(scope)) = (args.first(), scope) else {
                    return unchecked("needs an effect and `scope:`");
                };
                Ok(self.not_inside(effect, scope))
            }
            Some("never_uses") => {
                let [a, b] = args else { return unchecked("needs two names") };
                let ta = self.target(a)?;
                if matches!(ta, Target::Store) {
                    return unchecked("the first name must be code, not a store");
                }
                let tb = self.target(b)?;
                let sites = self.uses_of(&ta, &tb, b.shown(), &format!("`{}`", a.shown()));
                Ok((sites, format!("`{}` against `{}`", a.shown(), b.shown())))
            }
            Some("layers") => {
                let mut layers = Vec::new();
                for a in args {
                    match self.target(a) {
                        Ok(t) => layers.push((t, a.shown())),
                        // A layer with no code yet constrains nothing.
                        Err((Status::Planned, _)) => {}
                        Err(other) => return Err(other),
                    }
                }
                let mut sites = Vec::new();
                for (lo, (tl, nl)) in layers.iter().enumerate() {
                    for (tu, nu) in &layers[..lo] {
                        for s in self.uses_of(tl, tu, nu, &format!("`{nl}`")) {
                            sites.push(Site { message: format!("{}, a layer above", s.message), ..s });
                        }
                    }
                }
                Ok((sites, format!("{} layers", layers.len())))
            }
            Some("only_effect") => {
                let [a, Named::Words(effect)] = args else { return unchecked("needs a name and an effect") };
                let mine: BTreeSet<usize> = match self.target(a)? {
                    Target::Code { fns, .. } => fns.into_iter().collect(),
                    Target::Store => BTreeSet::new(),
                };
                let mut sites = Vec::new();
                for (_, f) in self.facts.functions.iter().enumerate().filter(|(i, _)| !mine.contains(i)) {
                    for u in f.uses.iter().filter(|u| allows(effect, &u.effect)) {
                        sites.push(Site {
                            at: u.at.clone(),
                            message: format!(
                                "`{}` {} through `{}`, outside `{}`",
                                f.name,
                                phrase(&u.effect),
                                u.via,
                                a.shown()
                            ),
                            excepted: false,
                        });
                    }
                }
                Ok((sites, format!("{} functions outside `{}`", self.facts.functions.len() - mine.len(), a.shown())))
            }
            Some("only_via") => {
                let [a, b] = args else { return unchecked("needs two names") };
                if via.is_empty() {
                    return unchecked("needs `via: [...]`");
                }
                let ta = self.target(a)?;
                if matches!(ta, Target::Store) {
                    return unchecked("the first name must be code, not a store");
                }
                let tb = self.target(b)?;
                let list = via.iter().map(|x| x.whole.as_str()).collect::<Vec<_>>().join(", ");
                let sites = self.direct_uses(&ta, &tb, b.shown(), a.shown(), via, &list);
                Ok((sites, format!("`{}` to `{}` via {list}", a.shown(), b.shown())))
            }
            Some(other) => unchecked(&format!("`{other}` isn't checked against the code yet")),
            None => unchecked("not a rule predicate"),
        }
    }

    fn not_inside(&self, effect: &str, scope: &str) -> (Vec<Site>, String) {
        let mut sites = Vec::new();
        let mut scopes = 0;
        for f in &self.facts.functions {
            for s in f.scopes.iter().filter(|s| s.kind == scope) {
                scopes += 1;
                let held = match s.kind.as_str() {
                    "lock" => format!("while `{}` holds the lock from `{}` ({})", f.name, s.via, s.at),
                    "db.transaction" => {
                        format!("inside the transaction `{}` opens with `{}` ({})", f.name, s.via, s.at)
                    }
                    _ => format!("in `{}`, which the executor runs", f.name),
                };
                for &u in &s.uses {
                    let u = &f.uses[u];
                    if allows(effect, &u.effect) {
                        let what = if u.effect == "await" {
                            "`.await`".to_string()
                        } else {
                            format!("`{}` {}", u.via, phrase(&u.effect))
                        };
                        sites.push(Site { at: u.at.clone(), message: format!("{what} {held}"), excepted: false });
                    }
                }
                if effect == "await" {
                    continue;
                }
                let reach = if s.kind == "executor" { &self.reach_sync } else { &self.reach_all };
                for &r in &s.refs {
                    let r = &f.refs[r];
                    let Some(&g) = self.by_id.get(r.to.as_str()) else { continue };
                    if s.kind == "executor" && self.facts.functions[g].is_async {
                        continue;
                    }
                    for (e, w) in &reach[g] {
                        if e != "await" && allows(effect, e) {
                            let mut w2 = w.clone();
                            w2.path.insert(0, (g, r.at.clone()));
                            sites.push(Site {
                                at: r.at.clone(),
                                message: format!("{held}, it {}", self.explain(&w2, e)),
                                excepted: false,
                            });
                        }
                    }
                }
            }
        }
        let (one, many) = match scope {
            "lock" => ("lock", "locks"),
            "db.transaction" => ("transaction", "transactions"),
            _ => ("async body", "async bodies"),
        };
        let why = match scopes {
            0 => format!("no {one} in the code"),
            1 => format!("1 {one}"),
            n => format!("{n} {many}"),
        };
        (sites, why)
    }

    /// Where `a`'s code refers to `b`'s.
    fn uses_of(&self, a: &Target, b: &Target, nb: &str, who: &str) -> Vec<Site> {
        let Target::Code { fns, .. } = a else { return Vec::new() };
        let mut sites = Vec::new();
        for &i in fns {
            let f = &self.facts.functions[i];
            match b {
                Target::Store => {
                    for u in f.uses.iter().filter(|u| u.effect == "db" || u.effect.starts_with("db.")) {
                        sites.push(Site {
                            at: u.at.clone(),
                            message: format!("{who} uses `{nb}` in `{}`, through `{}`", f.name, u.via),
                            excepted: false,
                        });
                    }
                }
                Target::Code { .. } => {
                    for r in f.refs.iter().filter(|r| self.belongs(&r.to, b)) {
                        sites.push(Site {
                            at: r.at.clone(),
                            message: format!(
                                "{who} uses `{nb}` in `{}`: it refers to `{}`",
                                f.name,
                                self.name_of(&r.to)
                            ),
                            excepted: false,
                        });
                    }
                }
            }
        }
        sites
    }

    /// Where `a`'s code refers to `b`'s other than through one of `via`: from the code of a
    /// listed component, or to a listed item itself (`B::op`).
    fn direct_uses(&self, a: &Target, b: &Target, nb: &str, na: &str, via: &[Except], list: &str) -> Vec<Site> {
        let Target::Code { fns, .. } = a else { return Vec::new() };
        let mut sites = Vec::new();
        for &i in fns {
            let f = &self.facts.functions[i];
            let through = |to: Option<&str>| via.iter().any(|x| self.via_names(x, f, to));
            match b {
                Target::Store => {
                    if through(None) {
                        continue;
                    }
                    for u in f.uses.iter().filter(|u| u.effect == "db" || u.effect.starts_with("db.")) {
                        sites.push(Site {
                            at: u.at.clone(),
                            message: format!(
                                "`{na}` uses `{nb}` directly in `{}`, through `{}`, not via {list}",
                                f.name, u.via
                            ),
                            excepted: false,
                        });
                    }
                }
                Target::Code { .. } => {
                    for r in f.refs.iter().filter(|r| self.belongs(&r.to, b) && !through(Some(&r.to))) {
                        sites.push(Site {
                            at: r.at.clone(),
                            message: format!(
                                "`{na}` uses `{nb}` directly in `{}`: it refers to `{}`, not via {list}",
                                f.name,
                                self.name_of(&r.to)
                            ),
                            excepted: false,
                        });
                    }
                }
            }
        }
        sites
    }

    /// Whether a `via` entry covers a reference from `f` (to `to`, a code id, when known):
    /// `X` for a component, when `f` is in its code; `B::op` when `f` is that function or
    /// the reference is to it.
    fn via_names(&self, x: &Except, f: &Function, to: Option<&str>) -> bool {
        if self.names_fn(x, f) {
            return true;
        }
        if x.rest.is_empty() && x.head.is_some() {
            return false;
        }
        let Some(to) = to else { return false };
        match self.by_id.get(to) {
            Some(&g) => self.names_fn(x, &self.facts.functions[g]),
            None => self.facts.items.iter().filter(|i| i.id == to).any(|i| {
                match x.head.as_ref().and_then(|h| self.target(h).ok()) {
                    Some(t) => self.belongs(&i.id, &t) && !x.rest.is_empty() && last_is(&i.name, &x.rest),
                    None => {
                        let whole = qualified(&i.module, &i.name);
                        whole == x.whole || whole.ends_with(&format!("::{}", x.whole))
                    }
                }
            }),
        }
    }

    /// Whether a `C` / `C::f` / code path names function `f` (as `except` does).
    fn names_fn(&self, x: &Except, f: &Function) -> bool {
        if let Some(head) = &x.head {
            if let Ok(t) = self.target(head) {
                return self.belongs(&f.id, &t) && (x.rest.is_empty() || last_is(&f.name, &x.rest));
            }
        }
        let whole = qualified(&f.module, &f.name);
        whole == x.whole || whole.ends_with(&format!("::{}", x.whole))
    }

    // ------------------------------------------------------------------ effects

    fn effects(
        &self,
        component: bool,
        item: &str,
        op: Option<&str>,
        none: bool,
        allowed: &[String],
    ) -> Result<(Vec<Site>, String), NoVerdict> {
        let fns: Vec<usize> = if component {
            match self.component(item)? {
                Target::Code { fns, .. } => fns,
                Target::Store => Vec::new(),
            }
        } else {
            let t = self.bound_name(item, "trait");
            self.facts
                .functions
                .iter()
                .enumerate()
                .filter(|(_, f)| f.implements.as_deref() == Some(t.as_str()))
                .map(|(i, _)| i)
                .collect()
        };
        let fns: Vec<usize> = fns
            .into_iter()
            .filter(|&i| op.is_none_or(|op| self.facts.functions[i].name.rsplit("::").next() == Some(op)))
            .collect();
        if fns.is_empty() {
            let what = if component { "has no methods" } else { "has no implementation" };
            return Err((Status::Unchecked, format!("`{item}` {what} in the code")));
        }
        if let Some(why) = allowed.iter().find_map(|a| effect_problem(a)) {
            return Err((Status::Unchecked, why));
        }
        let list = if none { "`effects none`".to_string() } else { format!("`effects {}`", allowed.join(", ")) };
        let checked: BTreeSet<usize> = fns.iter().copied().collect();
        let mut sites = Vec::new();
        for &i in &fns {
            let f = &self.facts.functions[i];
            // The effects one use has (`std::fs::read` reads files and blocks), together.
            let mut found: BTreeMap<(Loc, Loc), (Vec<&str>, &Witness)> = BTreeMap::new();
            for (e, w) in &self.reach_all[i] {
                if e == "await" || permits_any(allowed, e) {
                    continue;
                }
                // Reported where it enters what's checked, not again in each caller.
                if w.path.first().is_some_and(|(g, _)| checked.contains(g)) {
                    continue;
                }
                let at = w.path.first().map(|(_, at)| at.clone()).unwrap_or_else(|| w.at.clone());
                found.entry((at, w.at.clone())).or_insert_with(|| (Vec::new(), w)).0.push(e);
            }
            for ((at, _), (effects, w)) in found {
                sites.push(Site {
                    at,
                    message: format!("`{}` {}; {list} doesn't allow it", f.name, self.explain_all(w, &effects)),
                    excepted: false,
                });
            }
        }
        let n = fns.len();
        Ok((sites, format!("{n} function{}", if n == 1 { "" } else { "s" })))
    }

    // ------------------------------------------------------------------ names

    /// What a rule's argument names, in the code.
    fn target(&self, n: &Named) -> Result<Target, NoVerdict> {
        match n {
            Named::Component(c) => self.component(c),
            Named::Interface(i) => {
                let t = self.bound_name(i, "trait");
                let ids: BTreeSet<String> = self
                    .facts
                    .items
                    .iter()
                    .filter(|x| x.kind == CodeKind::Trait && x.name == t)
                    .map(|x| x.id.clone())
                    .collect();
                if ids.is_empty() {
                    return Err((Status::Planned, format!("`{i}` isn't in the code yet")));
                }
                // The trait's own methods (calls through it) and every implementation's.
                let fns = self
                    .facts
                    .functions
                    .iter()
                    .enumerate()
                    .filter(|(_, f)| {
                        f.implements.as_deref() == Some(t.as_str())
                            || (f.implements.is_none() && f.owner.as_deref() == Some(t.as_str()))
                    })
                    .map(|(k, _)| k)
                    .collect();
                Ok(Target::Code { fns, ids, modules: Vec::new() })
            }
            Named::Store(_) => Ok(Target::Store),
            // A subsystem bound to a module is that module's code; otherwise its members'.
            Named::Subsystem(s, _) if self.binding.and_then(|b| b.entry(s)).is_some_and(|e| e.kind == "module") => {
                self.component(s)
            }
            Named::Subsystem(s, members) => {
                let (mut fns, mut ids, mut modules) = (Vec::new(), BTreeSet::new(), Vec::new());
                for m in members {
                    if let Ok(Target::Code { fns: f, ids: i, modules: md }) = self.target(m) {
                        fns.extend(f);
                        ids.extend(i);
                        modules.extend(md);
                    }
                }
                if fns.is_empty() && ids.is_empty() {
                    return Err((Status::Planned, format!("`{s}` has no code yet")));
                }
                Ok(Target::Code { fns, ids, modules })
            }
            Named::Words(w) if w.is_empty() => Err((Status::Unchecked, "an argument isn't a name".into())),
            Named::Words(w) => Err((Status::Unchecked, format!("`{w}` names nothing the code can have"))),
        }
    }

    /// A component's code (or a subsystem's, bound to a module): the type or module its `bind`
    /// entry names, or a type of its name.
    pub fn component(&self, name: &str) -> Result<Target, NoVerdict> {
        let entry = self.binding.and_then(|b| b.entry(name));
        let fs = &self.facts.functions;
        let (fns, ids, modules): (Vec<usize>, BTreeSet<String>, Vec<String>) = match entry
            .map(|e| (e.kind.as_str(), e.arg.as_deref()))
        {
            Some(("module", Some(path))) => {
                let m = self.strip(path).to_string();
                // The crate root is its own items, not its submodules' (as in `belongs`).
                let inside = |module: &str| {
                    if m.is_empty() {
                        module.is_empty()
                    } else {
                        module == m || module.starts_with(&format!("{m}::"))
                    }
                };
                (
                    fs.iter().enumerate().filter(|(_, f)| inside(&f.module)).map(|(i, _)| i).collect(),
                    self.facts.items.iter().filter(|i| inside(&i.module)).map(|i| i.id.clone()).collect(),
                    vec![m],
                )
            }
            Some(("function", Some(path))) => {
                let p = self.strip(path).to_string();
                (
                    fs.iter().enumerate().filter(|(_, f)| qualified(&f.module, &f.name) == p).map(|(i, _)| i).collect(),
                    BTreeSet::new(),
                    Vec::new(),
                )
            }
            _ => {
                let t = self.bound_name(name, "type");
                (
                    fs.iter()
                        .enumerate()
                        .filter(|(_, f)| f.owner.as_deref() == Some(t.as_str()))
                        .map(|(i, _)| i)
                        .collect(),
                    self.facts
                        .items
                        .iter()
                        .filter(|i| i.kind == CodeKind::Type && i.name == t)
                        .map(|i| i.id.clone())
                        .collect(),
                    Vec::new(),
                )
            }
        };
        if fns.is_empty() && ids.is_empty() {
            return Err((Status::Planned, format!("`{name}` isn't in the code yet")));
        }
        Ok(Target::Code { fns, ids, modules })
    }

    /// The code's name for a spec name: the last segment of its `bind` entry's path, if it has
    /// one of this kind, else the spec's own name.
    pub fn bound_name(&self, name: &str, kind: &str) -> String {
        match self.binding.and_then(|b| b.entry(name)) {
            Some(e) if e.kind == kind => e
                .arg
                .as_deref()
                .map(|a| a.rsplit("::").next().unwrap_or(a).to_string())
                .unwrap_or_else(|| name.to_string()),
            _ => name.to_string(),
        }
    }

    /// A bound path without its crate: `crate::a::B` and `pricing::a::B` are `a::B`; the crate
    /// itself (`crate`, `pricing`) is the root module, "".
    fn strip<'p>(&self, path: &'p str) -> &'p str {
        if path == "crate" || path == self.facts.package {
            return "";
        }
        path.strip_prefix("crate::").or_else(|| path.strip_prefix(&format!("{}::", self.facts.package))).unwrap_or(path)
    }

    fn belongs(&self, id: &str, t: &Target) -> bool {
        let Target::Code { fns, ids, modules } = t else { return false };
        if ids.contains(id) || fns.iter().any(|&i| self.facts.functions[i].id == id) {
            return true;
        }
        let of = |module: &str| modules.iter().any(|m| module == m || module.starts_with(&format!("{m}::")));
        match self.by_id.get(id) {
            Some(&g) => of(&self.facts.functions[g].module),
            None => self.facts.items.iter().any(|i| i.id == id && of(&i.module)),
        }
    }

    fn name_of(&self, id: &str) -> String {
        match self.by_id.get(id) {
            Some(&g) => self.facts.functions[g].name.clone(),
            None => {
                self.facts.items.iter().find(|i| i.id == id).map(|i| i.name.clone()).unwrap_or_else(|| id.to_string())
            }
        }
    }

    /// Whether a site is in a function an `except` names: `C` (a component: all its code),
    /// `C::f` (its function `f`), or a code path ending in the function's name.
    fn excepted(&self, except: &[Except], at: &Loc) -> bool {
        let Some(i) = self.function_at(at) else { return false };
        let f = &self.facts.functions[i];
        except.iter().any(|x| self.names_fn(x, f))
    }

    /// The function a site is in: the one whose uses or references include it.
    fn function_at(&self, at: &Loc) -> Option<usize> {
        self.facts
            .functions
            .iter()
            .position(|f| f.uses.iter().any(|u| &u.at == at) || f.refs.iter().any(|r| &r.at == at))
    }
}

fn last_is(name: &str, rest: &str) -> bool {
    name == rest || name.ends_with(&format!("::{rest}"))
}

fn qualified(module: &str, name: &str) -> String {
    if module.is_empty() {
        name.to_string()
    } else {
        format!("{module}::{name}")
    }
}
