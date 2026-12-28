//! Building a `ContractMap` (and fast promise counting) from an `Analysis`.

use super::layout::{columns, steps};
use super::model::{
    Anchor, CKind, CLink, CNode, CRow, ContractMap, LinkKind, Note, Promise, PromiseKind, PromiseTable, Writer,
};
use crate::graph::{op_line, summary, Mark};
use crate::render::trunc;
use assay_check::analysis::*;
use assay_check::diagnostics::{Diagnostic, Severity};
use assay_syntax::ast::*;
use assay_syntax::Span;
use std::collections::{BTreeMap, BTreeSet};

// ---------------------------------------------------------------- who uses what

/// One thing using another, as its declaration says.
pub(crate) struct Touch {
    /// The operation or view action that does, when it isn't the whole thing.
    pub by: Option<String>,
    pub kind: LinkKind,
    pub to: ItemId,
    /// The operation called.
    pub op: Option<String>,
    /// The tables written or read, and each as written (`outbox.sent`).
    pub tables: Vec<(String, String)>,
}

/// Everything an interface, component, view or sketch says it calls, writes, reads or opens.
pub(crate) fn touches(an: &Analysis, id: ItemId) -> Vec<Touch> {
    let file = id.file;
    let mut out = Vec::new();
    let iface = |p: &Path| resolve_iface(an, file, p);
    let effects = |e: &Effects, by: Option<&str>, out: &mut Vec<Touch>| {
        let by = by.map(str::to_string);
        for eff in &e.list {
            let segs: Vec<&str> = eff.path.iter().map(|n| n.text.as_str()).collect();
            match segs.as_slice() {
                ["net"] => {
                    for to in
                        eff.args.iter().filter_map(|a| if let ExprKind::Path(p) = &a.kind { iface(p) } else { None })
                    {
                        out.push(Touch { by: by.clone(), kind: LinkKind::Calls, to, op: None, tables: Vec::new() });
                    }
                }
                [store, verb @ ("write" | "read")] => {
                    let Some(Sym::Item(to)) = an.resolve_name(file, store) else { continue };
                    if !matches!(an.item(to).kind, ItemKind::Store { .. }) {
                        continue;
                    }
                    let table = |a: &Expr| {
                        // `outbox.sent` writes one column of `outbox`.
                        let mut x = a;
                        while let ExprKind::Field(b, _) = &x.kind {
                            x = b;
                        }
                        let ExprKind::Path(p) = &x.kind else { return None };
                        Some((p.segs[0].text.clone(), squash(&an.file(file).text[a.span.range()])))
                    };
                    out.push(Touch {
                        by: by.clone(),
                        kind: if *verb == "write" { LinkKind::Writes } else { LinkKind::Reads },
                        to,
                        op: None,
                        tables: eff.args.iter().filter_map(table).collect(),
                    });
                }
                _ => {}
            }
        }
    };
    let (kind, members) = match &an.item(id).kind {
        ItemKind::Iface { kind, members, .. } => (kind, members),
        ItemKind::Sketch { stmts, .. } => {
            for s in stmts {
                match s {
                    Stmt::Effects(e) => effects(e, None, &mut out),
                    Stmt::Fn(f) => f.effects.iter().for_each(|e| effects(e, Some(&f.name.text), &mut out)),
                    _ => {}
                }
            }
            return out;
        }
        _ => return out,
    };
    let ctx = (*kind == IfaceKind::View).then(|| assay_check::views::view_context(an, file, id));
    for m in members {
        match m {
            Member::Uses(ps) => out.extend(ps.iter().filter_map(iface).map(|to| Touch {
                by: None,
                kind: LinkKind::Calls,
                to,
                op: None,
                tables: Vec::new(),
            })),
            Member::Effects(e) => effects(e, None, &mut out),
            Member::Fn(f) => {
                let by = Some(f.name.text.clone());
                if let Some(e) = &f.effects {
                    effects(e, by.as_deref(), &mut out);
                }
                let Some(ctx) = &ctx else { continue };
                if let Some(Ok(l)) = assay_check::views::link(an, file, ctx, f) {
                    out.push(Touch {
                        by: by.clone(),
                        kind: LinkKind::Opens,
                        to: l.target,
                        op: None,
                        tables: Vec::new(),
                    });
                }
                if let Some(Ok(a)) = assay_check::views::action(an, file, ctx, f) {
                    out.push(Touch { by, kind: LinkKind::Calls, to: a.owner, op: a.op, tables: Vec::new() });
                }
            }
            _ => {}
        }
    }
    out
}

/// What an item is called: its name, or a sketch's title.
pub(crate) fn named(an: &Analysis, id: ItemId) -> String {
    match &an.item(id).kind {
        ItemKind::Sketch { title, .. } => title.text.clone(),
        k => k.name().map(|n| n.text.clone()).unwrap_or_default(),
    }
}

/// An interface-like item a path names.
fn resolve_iface(an: &Analysis, file: FileId, p: &Path) -> Option<ItemId> {
    match an.resolve_path(file, p) {
        Some(Sym::Item(i)) if matches!(an.item(i).kind, ItemKind::Iface { .. }) => Some(i),
        _ => None,
    }
}

/// A return type in words: `Order or CheckoutError` for `Result<Order, CheckoutError>`.
fn gives(t: &TypeExpr) -> String {
    match &t.base {
        TypeRef::Tuple(ts) if ts.is_empty() => "ok".into(),
        TypeRef::Tuple(ts) => format!("({})", ts.iter().map(gives).collect::<Vec<_>>().join(", ")),
        TypeRef::Path { path, args } => {
            let name = path.last().text.as_str();
            let args: Vec<String> = args.iter().map(gives).collect();
            match (name, args.as_slice()) {
                ("Result", [ok, err]) => format!("{ok} or {err}"),
                ("Option", [some]) => format!("{some} or none"),
                (_, []) => name.into(),
                _ => format!("{name}<{}>", args.join(", ")),
            }
        }
    }
}

// ---------------------------------------------------------------- building

/// Lines from another package before they're gathered by contract, and calls from views before
/// they're shown only on selection.
const LINES: usize = 12;

/// Contracts of one package that views call before they're gathered in a box for it.
const FRAMES: usize = 6;

type Key = (u32, u32);

fn key(id: ItemId) -> Key {
    (id.file.0, id.idx)
}

/// What an expression names that the map can draw.
#[derive(Clone, PartialEq, Eq, Debug)]
enum Thing {
    Op(ItemId, String),
    Table(ItemId, String),
    /// A contract, component or store as a whole.
    Item(ItemId),
}

type Lets<'a> = BTreeMap<&'a str, &'a Expr>;

/// Names a block binds, which hide items of the same name.
#[derive(Clone, Default)]
struct Locals<'a> {
    bound: BTreeSet<&'a str>,
    lets: Lets<'a>,
}

const AGGREGATES: &[&str] = &["count", "sum", "min", "max", "len", "one"];

/// Whether `var` is used other than inside a `count(…)` or the like.
fn used_outside_aggregates(e: &Expr, var: &str) -> bool {
    match &e.kind {
        ExprKind::Path(p) => p.segs.len() == 1 && p.segs[0].text == var,
        ExprKind::Call(f, _) if matches!(&f.kind, ExprKind::Path(p) if AGGREGATES.contains(&p.text().as_str())) => {
            false
        }
        _ => {
            let mut kids = Vec::new();
            children(e, &mut kids);
            kids.into_iter().any(|k| used_outside_aggregates(k, var))
        }
    }
}

/// The members called on the local `var`: `place` for `s.place(…)`.
fn members_of<'a>(e: &'a Expr, var: &str, lets: &Lets<'a>, out: &mut Vec<String>) {
    match &e.kind {
        ExprKind::Field(b, n) if matches!(&b.kind, ExprKind::Path(p) if p.segs.len() == 1 && p.segs[0].text == var) => {
            out.push(n.text.clone())
        }
        ExprKind::Path(p) if p.segs.len() == 1 && lets.contains_key(p.segs[0].text.as_str()) => {
            // A `let` sees only the ones before it, so each is followed once.
            let mut rest = lets.clone();
            if let Some(v) = rest.remove(p.segs[0].text.as_str()) {
                members_of(v, var, &rest, out);
            }
        }
        _ => {
            let mut kids = Vec::new();
            children(e, &mut kids);
            for k in kids {
                members_of(k, var, lets, out);
            }
        }
    }
}

fn pattern_end(text: &str, p: &Pattern) -> usize {
    match p {
        Pattern::Wild(s) => s.end as usize,
        Pattern::Lit(e) => e.span.end as usize,
        Pattern::Path { path, args } => match args.last() {
            None => path.span.end as usize,
            Some(a) => {
                let end = pattern_end(text, a);
                text[end..].find(')').map_or(end, |i| end + i + 1)
            }
        },
    }
}

fn squash(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Everything drawable an expression names. The second part says it's only what a `for`
/// ranges over: the claim itself is about something else.
fn collect_things<'a>(
    an: &Analysis,
    file: FileId,
    e: &'a Expr,
    loc: &Locals<'a>,
    domain: bool,
    out: &mut Vec<(Thing, bool)>,
) {
    let hidden = |p: &Path| p.segs.len() == 1 && loc.bound.contains(p.segs[0].text.as_str());
    let mut push = |t: Thing| {
        match out.iter_mut().find(|(x, _)| *x == t) {
            Some((_, d)) => *d &= domain,
            None => out.push((t, domain)),
        };
    };
    match &e.kind {
        ExprKind::Path(p) if p.segs.len() == 1 && loc.lets.contains_key(p.segs[0].text.as_str()) => {
            let mut inner = loc.clone();
            if let Some(v) = inner.lets.remove(p.segs[0].text.as_str()) {
                collect_things(an, file, v, &inner, domain, out);
            }
        }
        ExprKind::Path(p) if !hidden(p) => match an.resolve_path(file, p) {
            Some(Sym::Item(id)) if matches!(an.item(id).kind, ItemKind::Iface { .. } | ItemKind::Store { .. }) => {
                push(Thing::Item(id))
            }
            Some(Sym::Frame(FrameRef::Item(id))) => push(Thing::Item(id)),
            Some(Sym::Frame(FrameRef::InStore(id, i))) => {
                if let ItemKind::Store { frames, .. } = &an.item(id).kind {
                    push(Thing::Table(id, frames[i as usize].name.text.clone()));
                }
            }
            _ => {}
        },
        ExprKind::Field(b, n) => {
            if let ExprKind::Path(p) = &b.kind {
                if !hidden(p) && !(p.segs.len() == 1 && loc.lets.contains_key(p.segs[0].text.as_str())) {
                    if let Some(Sym::Item(id)) = an.resolve_path(file, p) {
                        match &an.item(id).kind {
                            ItemKind::Store { frames, .. } if frames.iter().any(|f| f.name.text == n.text) => {
                                return push(Thing::Table(id, n.text.clone()))
                            }
                            ItemKind::Iface { .. } if an.find_op(id, &n.text).is_some() => {
                                return push(Thing::Op(id, n.text.clone()))
                            }
                            _ => {}
                        }
                    }
                }
            }
            collect_things(an, file, b, loc, domain, out);
        }
        ExprKind::Forall { var, coll, filter, body } => {
            collect_things(an, file, coll, loc, domain || !used_outside_aggregates(body, &var.text), out);
            let mut inner = loc.clone();
            inner.bound.insert(&var.text);
            inner.lets.remove(var.text.as_str());
            for x in filter.iter().chain([body]) {
                collect_things(an, file, x, &inner, domain, out);
            }
        }
        _ => {
            let mut kids = Vec::new();
            children(e, &mut kids);
            for k in kids {
                collect_things(an, file, k, loc, domain, out);
            }
        }
    }
}

/// Fast count of named promise entries anchored on drawn items in `package`, matching
/// `contract_map(an, package, &[]).promises.len()` without constructing the full map.
pub fn promise_count(an: &Analysis, package: &str) -> usize {
    let here: Vec<ItemId> = an
        .file_ids()
        .into_iter()
        .filter(|f| an.file(*f).package == package)
        .flat_map(|f| (0..an.file(f).parse.file.items.len()).map(move |i| ItemId { file: f, idx: i as u32 }))
        .collect();
    if here.is_empty() {
        return 0;
    }

    let mut count = 0usize;
    let mut deferred_rules: Vec<(FileId, &Entry)> = Vec::new();
    let mut drawn: BTreeSet<Key> = BTreeSet::new();

    for &id in &here {
        let item = an.item(id);
        match &item.kind {
            ItemKind::Iface { .. } | ItemKind::Store { .. } | ItemKind::Frame(_) | ItemKind::Sketch { .. } => {
                drawn.insert(key(id));
            }
            _ => {}
        }
        match &item.kind {
            ItemKind::Laws(l) => {
                let has_iface_binder = l.binders.iter().any(
                    |b| matches!(b, Binder::Gen { ty, .. } if matches!(an.resolve_type(id.file, ty), Ty::Iface(_))),
                );
                if has_iface_binder {
                    for b in &l.binders {
                        if let Binder::Gen { ty, .. } = b {
                            if let Ty::Iface(i) = an.resolve_type(id.file, ty) {
                                drawn.insert(key(i));
                            }
                        }
                    }
                    count += l.stmts.iter().filter(|s| matches!(s, Stmt::Entry(_))).count();
                } else {
                    let mut loc =
                        Locals { bound: l.binders.iter().map(|b| b.name().text.as_str()).collect(), lets: Lets::new() };
                    for s in &l.stmts {
                        match s {
                            Stmt::Let { name, value, .. } => {
                                loc.lets.insert(&name.text, value);
                            }
                            Stmt::Entry(e) => {
                                let mut found = Vec::new();
                                collect_things(an, id.file, &e.body, &loc, false, &mut found);
                                if !found.is_empty() {
                                    for (t, _) in &found {
                                        let (Thing::Op(x, _) | Thing::Table(x, _) | Thing::Item(x)) = t;
                                        drawn.insert(key(*x));
                                    }
                                    count += 1;
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
            ItemKind::Formula { target, stmts, .. } => {
                if let Some(c) = resolve_iface(an, id.file, target) {
                    drawn.insert(key(c));
                    count += stmts.iter().filter(|s| matches!(s, Stmt::Entry(_))).count();
                }
            }
            ItemKind::Invariants { stmts, .. } | ItemKind::Budgets { stmts } => {
                let mut loc = Locals::default();
                for s in stmts {
                    match s {
                        Stmt::Let { name, value, .. } => {
                            loc.lets.insert(&name.text, value);
                        }
                        Stmt::Entry(e) => {
                            let mut found = Vec::new();
                            collect_things(an, id.file, &e.body, &loc, false, &mut found);
                            if !found.is_empty() {
                                for (t, _) in &found {
                                    let (Thing::Op(x, _) | Thing::Table(x, _) | Thing::Item(x)) = t;
                                    drawn.insert(key(*x));
                                }
                                count += 1;
                            }
                        }
                        _ => {}
                    }
                }
            }
            ItemKind::Rules { stmts } => {
                for s in stmts {
                    let Stmt::Entry(e) = s else { continue };
                    let never_ends = match &e.body.kind {
                        ExprKind::Call(f, args)
                            if args.len() == 2 && matches!(&f.kind, ExprKind::Path(p) if p.text() == "never_uses") =>
                        {
                            let one = |x: &Expr| {
                                let mut found = Vec::new();
                                collect_things(an, id.file, x, &Locals::default(), false, &mut found);
                                (found.len() == 1).then(|| found.pop().map(|(t, _)| t)).flatten()
                            };
                            one(&args[0].value).zip(one(&args[1].value))
                        }
                        _ => None,
                    };
                    if let Some((a, b)) = never_ends {
                        let (Thing::Op(xa, _) | Thing::Table(xa, _) | Thing::Item(xa)) = a;
                        let (Thing::Op(xb, _) | Thing::Table(xb, _) | Thing::Item(xb)) = b;
                        drawn.insert(key(xa));
                        drawn.insert(key(xb));
                        count += 1;
                    } else {
                        deferred_rules.push((id.file, e));
                    }
                }
            }
            ItemKind::Sketch { stmts, .. } => {
                for s in stmts {
                    match s {
                        Stmt::Entry(e) if e.name.text != "goal" && e.name.text != "skip" => count += 1,
                        Stmt::Laws(item) => {
                            if let ItemKind::Laws(l) = &item.kind {
                                count += l.stmts.iter().filter(|s| matches!(s, Stmt::Entry(_))).count();
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    if !deferred_rules.is_empty() {
        // Non-`never_uses` rules only anchor on items already drawn in this package's map.
        let mut extras_computed = false;
        for (file, e) in deferred_rules {
            let mut found = Vec::new();
            collect_things(an, file, &e.body, &Locals::default(), false, &mut found);
            if found.is_empty() {
                continue;
            }
            let hit = |drawn: &BTreeSet<Key>| {
                found.iter().any(|(t, _)| {
                    let (Thing::Op(x, _) | Thing::Table(x, _) | Thing::Item(x)) = t;
                    drawn.contains(&key(*x))
                })
            };
            if hit(&drawn) {
                count += 1;
                continue;
            }
            if !extras_computed {
                extras_computed = true;
                for &id in &here {
                    for t in touches(an, id) {
                        drawn.insert(key(t.to));
                    }
                    if let ItemKind::Iface { kind: IfaceKind::Component, members, .. } = &an.item(id).kind {
                        for p in members
                            .iter()
                            .filter_map(|m| if let Member::Provides(ps) = m { Some(ps) } else { None })
                            .flatten()
                        {
                            if let Some(i) = resolve_iface(an, id.file, p) {
                                drawn.insert(key(i));
                            }
                        }
                    }
                }
            }
            if hit(&drawn) {
                count += 1;
            }
        }
    }

    count
}

struct Builder<'a> {
    an: &'a Analysis,
    package: &'a str,
    diags: &'a [(FileId, Diagnostic)],
    map: ContractMap,
    ids: BTreeMap<Key, String>,
    /// Every component of the project with the contracts it provides, as written.
    provides: Vec<(ItemId, Vec<ItemId>)>,
    /// Rows of things from other packages that something here reaches: the rest aren't drawn.
    reached: BTreeSet<String>,
    /// Things from other packages drawn whole: a contract a component here provides.
    whole: BTreeSet<String>,
}

impl<'a> Builder<'a> {
    fn slice(&self, file: FileId, s: Span) -> String {
        squash(&self.an.file(file).text[s.range()])
    }

    fn slices(&self, file: FileId, xs: &[Expr]) -> String {
        xs.iter().map(|x| self.slice(file, x.span)).collect::<Vec<_>>().join(", ")
    }

    fn local(&self, id: ItemId) -> bool {
        self.an.file(id.file).package == self.package
    }

    /// Red when `assay check` reports an error or warning in `span`.
    fn mark(&self, file: FileId, span: Span) -> Mark {
        if self.diags.iter().any(|(f, d)| *f == file && span.contains(d.span.start as usize)) {
            Mark::Bad
        } else {
            Mark::Plain
        }
    }

    /// An interface-like item a path names.
    fn iface(&self, file: FileId, p: &Path) -> Option<ItemId> {
        resolve_iface(self.an, file, p)
    }

    fn is_component(&self, id: ItemId) -> bool {
        matches!(self.an.item(id).kind, ItemKind::Iface { kind: IfaceKind::Component, .. })
    }

    /// The id of an item's node, made if it isn't drawn yet.
    fn ensure(&mut self, id: ItemId) -> Option<String> {
        if let Some(n) = self.ids.get(&key(id)) {
            return Some(n.clone());
        }
        let item = self.an.item(id);
        let (kind, name) = match &item.kind {
            ItemKind::Iface { kind, name, .. } => {
                let k = match kind {
                    IfaceKind::Interface => CKind::Contract,
                    IfaceKind::External => CKind::External,
                    IfaceKind::Surface => CKind::Surface,
                    IfaceKind::Component => CKind::Component,
                    IfaceKind::View => CKind::View,
                };
                (k, &name.text)
            }
            ItemKind::Store { name, .. } => (CKind::Store, &name.text),
            ItemKind::Frame(f) => (CKind::Store, &f.name.text),
            ItemKind::Sketch { title, .. } => (CKind::Sketch, &title.text),
            _ => return None,
        };
        let pkg = &self.an.file(id.file).package;
        let package = (!self.local(id)).then(|| pkg.clone());
        let mut node_id = match &package {
            Some(p) => format!("{} {p}::{name}", item.kind.keyword()),
            None => format!("{} {name}", item.kind.keyword()),
        };
        // Declared twice: an error, but still two boxes.
        if self.map.node(&node_id).is_some() {
            let n =
                self.map.nodes.iter().filter(|n| n.id == node_id || n.id.starts_with(&format!("{node_id}#"))).count();
            node_id = format!("{node_id}#{}", n + 1);
        }
        let mut note = Vec::new();
        match &item.kind {
            ItemKind::Store { store_kind, .. } => note.push(format!("{} store", store_kind.text)),
            ItemKind::Iface { kind: IfaceKind::Component, members, .. } => {
                let params: Vec<&str> = members
                    .iter()
                    .filter_map(|m| if let Member::Param { name, .. } = m { Some(name.text.as_str()) } else { None })
                    .collect();
                if !params.is_empty() {
                    note.push(params.join(", "));
                }
            }
            ItemKind::Sketch { stmts, .. } => note.extend(stmts.iter().find_map(|s| match s {
                Stmt::Entry(e) if e.name.text == "goal" => {
                    Some(self.slice(id.file, e.body.span).trim_matches('"').to_string())
                }
                _ => None,
            })),
            _ => {}
        }
        let attrs: Vec<String> = item.attrs.iter().map(|a| self.slice(id.file, a.span)).collect();
        if !attrs.is_empty() {
            note.push(attrs.join(" "));
        }
        let rows = self.rows(id, &node_id);
        let mark = self.mark(id.file, item.span);
        let order = self.map.nodes.len();
        self.map.nodes.push(CNode {
            id: node_id.clone(),
            label: name.clone(),
            kind,
            package,
            inside: None,
            note,
            rows,
            doc: summary(&item.doc),
            mark,
            col: 0,
            order,
            quiet: false,
            depth: None,
            opened_by: None,
            attrs,
            stands_for: None,
            fixed: false,
            file: id.file,
            span: item.span,
        });
        self.ids.insert(key(id), node_id.clone());
        Some(node_id)
    }

    fn rows(&self, id: ItemId, node_id: &str) -> Vec<CRow> {
        let file = id.file;
        let row = |name: &str, doc: &Option<String>, span| CRow {
            doc: summary(doc),
            mark: self.mark(file, span),
            ..CRow::new(node_id, name, span)
        };
        let op = |f: &FnSig| CRow {
            text: op_line(f),
            detail: Some(self.slice(file, f.span)),
            gives: f.ret.as_ref().map(gives),
            ..row(&f.name.text, &f.doc, f.span)
        };
        match &self.an.item(id).kind {
            ItemKind::Iface { kind, members, .. } => members
                .iter()
                .filter_map(|m| if let Member::Fn(f) = m { Some(f) } else { None })
                .map(|f| {
                    if *kind != IfaceKind::View {
                        return op(f);
                    }
                    let when: Vec<String> = f
                        .attrs
                        .iter()
                        .filter(|a| a.name.text == "when")
                        .filter_map(|a| a.args.as_ref()?.first())
                        .map(|a| self.slice(file, a.value.span))
                        .collect();
                    CRow {
                        text: format!("{}()", f.name.text),
                        detail: (!when.is_empty()).then(|| when.join(" and ")),
                        ..row(&f.name.text, &f.doc, f.span)
                    }
                })
                .collect(),
            ItemKind::Store { frames, .. } => frames.iter().map(|f| row(&f.name.text, &f.doc, f.span)).collect(),
            ItemKind::Sketch { stmts, .. } => {
                stmts.iter().filter_map(|s| if let Stmt::Fn(f) = s { Some(op(f)) } else { None }).collect()
            }
            _ => Vec::new(),
        }
    }

    /// The id of the row `name` of a node, if it has one; a row asked for is drawn.
    fn row(&mut self, node: &str, name: &str) -> Option<String> {
        let id = format!("{node}/{name}");
        self.map.node(node)?.rows.iter().find(|r| r.id == id)?;
        self.reached.insert(id.clone());
        Some(id)
    }

    /// The components that provide a contract, in the order they're declared.
    fn providers(&self, contract: ItemId) -> Vec<ItemId> {
        self.provides.iter().filter(|(_, ps)| ps.contains(&contract)).map(|(c, _)| *c).collect()
    }

    /// The node of a provider, drawn in `contract` unless it already sits in one.
    fn provider(&mut self, c: ItemId, contract: ItemId) -> Option<String> {
        let new = !self.ids.contains_key(&key(c));
        let id = self.ensure(c)?;
        if new {
            let inside = self.ensure(contract);
            if let Some(n) = self.map.nodes.iter_mut().find(|n| n.id == id) {
                n.inside = inside;
            }
        }
        Some(id)
    }

    /// Draws a line, or adds to the label of one between the same two things.
    fn link(&mut self, l: CLink) {
        let merges = matches!(l.kind, LinkKind::Calls | LinkKind::Writes | LinkKind::Reads | LinkKind::Provides);
        if merges {
            if let Some(m) = self.map.links.iter_mut().find(|m| {
                m.kind == l.kind
                    && m.from == l.from
                    && m.to == l.to
                    && m.from_row == l.from_row
                    && (l.kind != LinkKind::Calls || m.to_row == l.to_row)
            }) {
                for part in l.label.split(", ").filter(|p| !p.is_empty()) {
                    if !m.label.split(", ").any(|x| x == part) {
                        m.label = if m.label.is_empty() { part.to_string() } else { format!("{}, {part}", m.label) };
                        m.to_row = None;
                    }
                }
                return;
            }
        }
        self.map.links.push(l);
    }

    // ------------------------------------------------------------ what's named

    fn things(&self, file: FileId, e: &'a Expr, loc: &Locals<'a>, domain: bool, out: &mut Vec<(Thing, bool)>) {
        collect_things(self.an, file, e, loc, domain, out);
    }

    /// The contract a component provides that declares one of `ops`, or the component itself.
    fn answers_for(&mut self, c: ItemId, ops: &[String]) -> Option<ItemId> {
        let provided = self.provides.iter().find(|(x, _)| *x == c).map(|(_, ps)| ps.clone()).unwrap_or_default();
        Some(provided.into_iter().find(|i| ops.iter().any(|o| self.an.find_op(*i, o).is_some())).unwrap_or(c))
    }

    /// Where a promise about `t` is drawn, and the providers it binds.
    fn anchor(&mut self, t: &Thing) -> (Option<Anchor>, Vec<String>) {
        match t {
            Thing::Table(store, table) => {
                let Some(node) = self.ensure(*store) else { return (None, Vec::new()) };
                let row = self.row(&node, table);
                (Some(Anchor { node, row }), Vec::new())
            }
            Thing::Op(owner, op) => {
                let component = self.is_component(*owner);
                let on = if component {
                    self.answers_for(*owner, std::slice::from_ref(op)).unwrap_or(*owner)
                } else {
                    *owner
                };
                let Some(node) = self.ensure(on) else { return (None, Vec::new()) };
                let row = self.row(&node, op);
                let bound = if component { vec![*owner] } else { self.providers(on) };
                let binds = bound
                    .into_iter()
                    .filter_map(|c| if on == c { self.ensure(c) } else { self.provider(c, on) })
                    .collect();
                (Some(Anchor { node, row }), binds)
            }
            Thing::Item(id) => {
                let Some(node) = self.ensure(*id) else { return (None, Vec::new()) };
                let binds = if self.is_component(*id) {
                    vec![node.clone()]
                } else {
                    self.providers(*id).into_iter().filter_map(|c| self.provider(c, *id)).collect()
                };
                (Some(Anchor { node, row: None }), binds)
            }
        }
    }

    // ------------------------------------------------------------ links

    /// The operation a call must be to: a contract's only one.
    fn only_op(&self, node: &str) -> String {
        match self.map.node(node).map(|n| n.rows.as_slice()) {
            Some([r]) => r.name.clone(),
            _ => String::new(),
        }
    }

    fn links_from(&mut self, id: ItemId) {
        let touches = touches(self.an, id);
        if touches.is_empty() {
            return;
        }
        let Some(from) = self.ensure(id) else { return };
        for t in &touches {
            let row = t.by.as_ref().and_then(|b| self.row(&from, b));
            self.draw(&from, row, t);
        }
    }

    /// The line for something `from` does.
    fn draw(&mut self, from: &str, from_row: Option<String>, t: &Touch) {
        let Some(to) = self.ensure(t.to) else { return };
        let mut l = CLink { from_row, ..CLink::new(from, &to, t.kind, "") };
        match t.kind {
            LinkKind::Opens => {
                let label = self.map.node(&to).map(|n| n.label.clone());
                let rows = self.map.nodes.iter_mut().find(|n| n.id == from).map(|n| &mut n.rows);
                if let Some(r) = rows.into_iter().flatten().find(|r| Some(&r.id) == l.from_row.as_ref()) {
                    r.opens = label;
                    r.calls = None;
                }
            }
            LinkKind::Writes | LinkKind::Reads => {
                l.label = t.tables.iter().map(|(_, w)| w.as_str()).collect::<Vec<_>>().join(", ");
                let rows: BTreeSet<Option<String>> = t.tables.iter().map(|(x, _)| self.row(&to, x)).collect();
                l.to_row =
                    rows.into_iter().next().flatten().filter(|_| t.tables.iter().all(|(x, _)| *x == t.tables[0].0));
            }
            _ => {
                l.label = t.op.clone().unwrap_or_else(|| self.only_op(&to));
                l.to_row = t.op.as_ref().and_then(|op| self.row(&to, op));
                let calls = self.map.called(&to, l.to_row.as_deref());
                let n = self.map.nodes.iter_mut().find(|n| n.id == from && n.kind == CKind::View);
                if let Some(r) = n
                    .into_iter()
                    .flat_map(|n| &mut n.rows)
                    .find(|r| Some(&r.id) == l.from_row.as_ref() && r.opens.is_none() && r.calls.is_none())
                {
                    r.calls = Some(calls);
                }
            }
        }
        self.link(l);
    }

    /// Other packages that use what's declared here: a box each, with a line to every
    /// operation or store it uses. `every` is the project's uses, by what does them.
    fn callers(&mut self, every: &[(ItemId, Touch)]) {
        let an = self.an;
        let mut by: BTreeMap<&str, Vec<&(ItemId, Touch)>> = BTreeMap::new();
        let outside: Vec<&(ItemId, Touch)> =
            every.iter().filter(|(from, t)| !self.local(*from) && self.local(t.to)).collect();
        for x in outside {
            // A provider drawn in its contract has its own line.
            match self.ids.get(&key(x.0)).cloned() {
                Some(from) if self.map.node(&from).is_some_and(|n| n.inside.is_some()) => self.draw(&from, None, &x.1),
                _ => by.entry(an.file(x.0.file).package.as_str()).or_default().push(x),
            }
        }
        for (package, xs) in by {
            let mut names: Vec<String> = Vec::new();
            for (from, _) in &xs {
                let n = named(an, *from);
                if !names.contains(&n) {
                    names.push(n);
                }
            }
            let (first, id) = (xs[0].0, format!("package {package}"));
            let order = self.map.nodes.len();
            self.map.nodes.push(CNode {
                id: id.clone(),
                label: package.into(),
                kind: CKind::Package,
                package: None,
                inside: None,
                note: vec!["package".into(), names.join(", ")],
                rows: Vec::new(),
                doc: None,
                mark: Mark::Plain,
                col: 0,
                order,
                quiet: false,
                depth: None,
                opened_by: None,
                attrs: Vec::new(),
                stands_for: Some(package.into()),
                fixed: false,
                file: first.file,
                span: an.item(first).span,
            });
            for (_, t) in xs {
                self.draw(&id, None, t);
            }
            self.gather(&id);
        }
    }

    /// A package that uses a lot gets a line to each contract, not to each operation.
    fn gather(&mut self, id: &str) {
        let (mine, mut rest): (Vec<CLink>, Vec<CLink>) =
            std::mem::take(&mut self.map.links).into_iter().partition(|l| l.from == id);
        if mine.len() <= LINES {
            rest.extend(mine);
            self.map.links = rest;
            return;
        }
        let mut out: Vec<CLink> = Vec::new();
        for l in mine {
            let Some(o) = out.iter_mut().find(|o| o.kind == l.kind && o.to == l.to) else {
                out.push(l);
                continue;
            };
            let mut ops: Vec<&str> = o
                .detail
                .as_deref()
                .unwrap_or(&o.label)
                .split(", ")
                .chain(l.label.split(", "))
                .filter(|x| !x.is_empty())
                .collect();
            let mut seen = BTreeSet::new();
            ops.retain(|x| seen.insert(*x));
            o.detail = Some(ops.join(", ")).filter(|d| !d.is_empty());
            o.to_row = None;
            o.label = String::new();
        }
        rest.extend(out);
        self.map.links = rest;
    }

    /// Who else writes each table drawn: an invariant on it is theirs to keep too.
    fn writers(&mut self, every: &[(ItemId, Touch)]) {
        let an = self.an;
        for (k, node) in self.ids.clone() {
            let Some(n) = self.map.nodes.iter_mut().find(|n| n.id == node && n.kind == CKind::Store) else { continue };
            for r in &mut n.rows {
                let mut ws: Vec<Writer> = Vec::new();
                let mut here = false;
                for (from, _) in every.iter().filter(|(_, t)| {
                    t.kind == LinkKind::Writes && key(t.to) == k && t.tables.iter().any(|(x, _)| *x == r.name)
                }) {
                    let (package, name) = (&an.file(from.file).package, named(an, *from));
                    if package == self.package {
                        here = true;
                        continue;
                    }
                    match ws.iter_mut().find(|w| w.package == *package) {
                        Some(w) if w.names.contains(&name) => {}
                        Some(w) => w.names.push(name),
                        None => ws.push(Writer { package: package.clone(), names: vec![name] }),
                    }
                }
                // Of a store declared here, one other writer already shows as a line.
                if n.package.is_some() || ws.len() + usize::from(here) > 1 {
                    ws.sort_by(|a, b| a.package.cmp(&b.package));
                    r.writers = ws;
                }
            }
        }
    }

    /// `@concurrency(shared, linearizable: Simple)`: every other provider is checked against it.
    fn references(&mut self, id: ItemId) {
        let an = self.an;
        for a in an.item(id).attrs.iter().filter(|a| a.name.text == "concurrency") {
            let Some(x) = a.args.iter().flatten().find(|x| x.name.as_ref().is_some_and(|n| n.text == "linearizable"))
            else {
                continue;
            };
            let ExprKind::Path(p) = &x.value.kind else { continue };
            let Some(model) = self.iface(id.file, p) else { continue };
            let providers = self.providers(id);
            if !providers.contains(&model) {
                continue;
            }
            let Some(to) = self.provider(model, id) else { continue };
            for c in providers.into_iter().filter(|c| *c != model) {
                if let Some(from) = self.provider(c, id) {
                    self.link(CLink::new(&from, &to, LinkKind::Check, "linearizable"));
                }
            }
        }
    }

    // ------------------------------------------------------------ promises

    fn conditions(&self, file: FileId, mods: &[Mod]) -> Vec<String> {
        let text = &self.an.file(file).text;
        mods.iter()
            .filter_map(|m| match m {
                Mod::Where(e) => Some(format!("where {}", self.slice(file, e.span))),
                Mod::Given(gs) => {
                    let one = |g: &Given| {
                        let from = g.target.first()?.span.start as usize;
                        let to = match &g.value {
                            GivenValue::Eq(e) => e.span.end as usize,
                            GivenValue::Is(p) => pattern_end(text, p),
                        };
                        Some(squash(&text[from..to]))
                    };
                    Some(format!("given {}", gs.iter().filter_map(one).collect::<Vec<_>>().join(", ")))
                }
                _ => None,
            })
            .collect()
    }

    fn promise(&self, file: FileId, e: &Entry, kind: PromiseKind, block: &Block) -> Promise {
        let says = summary(&e.doc).unwrap_or_else(|| {
            let mut s = vec![self.slice(file, e.body.span)];
            s.extend(self.conditions(file, &e.mods));
            trunc(&s.join(" "), 200)
        });
        let under = e
            .mods
            .iter()
            .find_map(|m| if let Mod::Under(xs) = m { Some(self.slices(file, xs)) } else { None })
            .or_else(|| block.under.clone());
        let tol = e.tol.as_ref().map(|t| self.slices(file, t)).or_else(|| block.tol.clone());
        let mark = if block.bad { Mark::Bad } else { self.mark(file, e.span) };
        Promise {
            name: e.name.text.clone(),
            kind,
            says,
            group: block.group.clone(),
            under,
            tol,
            anchors: Vec::new(),
            binds: Vec::new(),
            mark,
            file,
            span: e.span,
        }
    }

    /// Keeps a promise: on what it's about, or as a note when that isn't drawn.
    fn keep(&mut self, p: Promise) -> Option<usize> {
        if p.anchors.is_empty() {
            self.map.notes.push(Note {
                kind: p.kind.word(),
                text: format!("{}: {}", p.name, p.says),
                mark: p.mark,
                file: p.file,
                span: p.span,
            });
            return None;
        }
        self.map.promises.push(p);
        Some(self.map.promises.len() - 1)
    }

    fn block(&self, id: ItemId, stmts: &[Stmt], group: String, under: Option<String>, tol: Option<String>) -> Block {
        // A finding in the block's head is about every entry in it.
        let item = self.an.item(id);
        let bad = self.diags.iter().any(|(f, d)| {
            let at = d.span.start as usize;
            *f == id.file
                && item.span.contains(at)
                && !stmts.iter().any(|s| matches!(s, Stmt::Entry(e) if e.span.contains(at)))
        });
        Block { group, under, tol, bad }
    }

    fn laws(&mut self, id: ItemId, l: &'a Laws) {
        let an = self.an;
        let file = id.file;
        let scope = self.conditions(file, &l.mods).join(" ");
        let under = l.mods.iter().find_map(|m| if let Mod::Under(xs) = m { Some(self.slices(file, xs)) } else { None });
        let tol = l.mods.iter().find_map(|m| if let Mod::Tol(xs) = m { Some(self.slices(file, xs)) } else { None });
        let block = self.block(id, &l.stmts, if scope.is_empty() { "laws".into() } else { scope }, under, tol);
        let mut loc = Locals { bound: l.binders.iter().map(|b| b.name().text.as_str()).collect(), lets: Lets::new() };
        // What the laws are over: contracts and components among the binders.
        let mut over: Vec<(&str, ItemId, Vec<ItemId>)> = Vec::new();
        for b in &l.binders {
            if let Binder::Gen { name, ty, except } = b {
                if let Ty::Iface(i) = an.resolve_type(file, ty) {
                    over.push((name.text.as_str(), i, except.iter().filter_map(|p| self.iface(file, p)).collect()));
                }
            }
        }
        for s in &l.stmts {
            let e = match s {
                Stmt::Let { name, value, .. } => {
                    loc.lets.insert(&name.text, value);
                    continue;
                }
                Stmt::Entry(e) => e,
                _ => continue,
            };
            let mut p = self.promise(file, e, PromiseKind::Law, &block);
            let out: Vec<ItemId> = e.except.iter().flatten().filter_map(|p| self.iface(file, p)).collect();
            for (var, i, except) in &over {
                let (on, bound) = if self.is_component(*i) {
                    let mut ops = Vec::new();
                    members_of(&e.body, var, &loc.lets, &mut ops);
                    (self.answers_for(*i, &ops).unwrap_or(*i), vec![*i])
                } else {
                    (*i, self.providers(*i))
                };
                if let Some(node) = self.ensure(on) {
                    p.anchor(Anchor { node, row: None });
                }
                for c in bound.into_iter().filter(|c| !except.contains(c) && !out.contains(c)) {
                    if let Some(b) = if c == on { self.ensure(c) } else { self.provider(c, on) } {
                        p.bind(b);
                    }
                }
            }
            if over.is_empty() {
                let mut found = Vec::new();
                self.things(file, &e.body, &loc, false, &mut found);
                // What's called says what the law is about; a law that calls nothing is about
                // the data it names.
                let ops = found.iter().any(|(t, _)| matches!(t, Thing::Op(..)));
                for (t, _) in found.iter().filter(|(t, _)| !ops || matches!(t, Thing::Op(..))) {
                    let (a, binds) = self.anchor(t);
                    // The law is the contract's: which operation it's checked through is detail.
                    if let Some(a) = a {
                        p.anchor(if ops { Anchor { row: None, ..a } } else { a });
                    }
                    binds.into_iter().for_each(|b| p.bind(b));
                }
                let out: Vec<String> = out.iter().filter_map(|c| self.ids.get(&key(*c)).cloned()).collect();
                p.binds.retain(|b| !out.contains(b));
            }
            self.keep(p);
        }
    }

    fn formula(&mut self, id: ItemId, target: &Path, op: &Name, stmts: &'a [Stmt]) {
        let file = id.file;
        let block = self.block(id, stmts, format!("formula {}.{}", target.text(), op.text), None, None);
        let comp = self.iface(file, target);
        for s in stmts {
            let Stmt::Entry(e) = s else { continue };
            let mut p = self.promise(file, e, PromiseKind::Formula, &block);
            let mut from = None;
            if let Some(c) = comp {
                let (a, binds) = self.anchor(&Thing::Op(c, op.text.clone()));
                if let Some(a) = a {
                    p.anchor(Anchor { row: None, ..a });
                }
                binds.into_iter().for_each(|b| p.bind(b));
                from = self.ids.get(&key(c)).cloned();
            }
            let tol = e.tol.as_ref().map(|t| self.slices(file, t));
            let i = self.keep(p);
            // `reference(BlackScholes.price, …)`: the two are checked against each other.
            let mut calls = Vec::new();
            walk_expr(&e.body, &mut |x| {
                if let ExprKind::Call(f, args) = &x.kind {
                    if matches!(&f.kind, ExprKind::Path(p) if p.text() == "reference") {
                        calls.push(args);
                    }
                }
            });
            for args in calls {
                let Some(ExprKind::Field(b, _)) = args.first().map(|a| &a.value.kind) else { continue };
                let ExprKind::Path(p) = &b.kind else { continue };
                let (Some(from), Some(to)) = (from.clone(), self.iface(file, p).and_then(|x| self.ensure(x))) else {
                    continue;
                };
                if from == to {
                    continue;
                }
                let stderr = args
                    .iter()
                    .find(|a| a.name.as_ref().is_some_and(|n| n.text == "stderr"))
                    .map(|a| format!("stderr: {}", self.slice(file, a.value.span)));
                self.link(CLink {
                    detail: stderr.into_iter().chain(tol.clone()).reduce(|a, b| format!("{a}, {b}")),
                    promise: i,
                    ..CLink::new(&from, &to, LinkKind::Check, e.name.text.clone())
                });
            }
        }
    }

    /// `invariants` and `budgets`: each entry sits on the tables and operations it names.
    fn claims(&mut self, id: ItemId, stmts: &'a [Stmt], kind: PromiseKind, tol: Option<String>) {
        let file = id.file;
        let word = self.an.item(id).kind.keyword();
        let block = self.block(id, stmts, word.into(), None, tol);
        let mut loc = Locals::default();
        for s in stmts {
            let e = match s {
                Stmt::Let { name, value, .. } => {
                    loc.lets.insert(&name.text, value);
                    continue;
                }
                Stmt::Entry(e) => e,
                _ => continue,
            };
            let mut p = self.promise(file, e, kind, &block);
            let mut found = Vec::new();
            self.things(file, &e.body, &loc, false, &mut found);
            let mut anchors: Vec<(Anchor, bool)> = Vec::new();
            for (t, domain) in &found {
                let (a, binds) = self.anchor(t);
                if let Some(a) = a {
                    anchors.push((a, *domain));
                }
                binds.into_iter().for_each(|b| p.bind(b));
            }
            // All in one store: it's about the tables it claims something of, not the one it
            // only ranges over (`for o in db.orders …: count(db.outbox where …) == 1`).
            let nodes: BTreeSet<&str> = anchors.iter().map(|(a, _)| a.node.as_str()).collect();
            if nodes.len() == 1 && anchors.iter().any(|(_, d)| !d) {
                anchors.retain(|(_, d)| !d);
            }
            anchors.into_iter().for_each(|(a, _)| p.anchor(a));
            let nodes: BTreeSet<String> = p.anchors.iter().map(|a| a.node.clone()).collect();
            let ends = (kind == PromiseKind::Invariant && nodes.len() == 2).then(|| {
                let first = p.anchors[0].clone();
                let row = |n: &str| {
                    let mut rows = p.anchors.iter().filter(|a| a.node == n).filter_map(|a| a.row.clone());
                    rows.next().filter(|_| rows.next().is_none())
                };
                let other = p.anchors.iter().find(|a| a.node != first.node).map(|a| a.node.clone()).unwrap_or_default();
                (first.node.clone(), row(&first.node), other.clone(), row(&other))
            });
            let i = self.keep(p);
            if let Some((from, from_row, to, to_row)) = ends {
                // A line when each end is one thing; otherwise the chips say it.
                if from_row.is_some() && to_row.is_some() {
                    self.link(CLink {
                        from_row,
                        to_row,
                        promise: i,
                        ..CLink::new(&from, &to, LinkKind::Check, e.name.text.clone())
                    });
                }
            }
        }
    }

    /// `never_uses(A, B)` is a line; any other rule sits on what it names that's drawn.
    fn rules(&mut self, id: ItemId, stmts: &'a [Stmt], never: bool) {
        let file = id.file;
        let block = self.block(id, stmts, "rules".into(), None, None);
        for s in stmts {
            let Stmt::Entry(e) = s else { continue };
            let ends = match &e.body.kind {
                ExprKind::Call(f, args)
                    if args.len() == 2 && matches!(&f.kind, ExprKind::Path(p) if p.text() == "never_uses") =>
                {
                    let end = |x: &'a Expr| {
                        let mut found = Vec::new();
                        self.things(file, x, &Locals::default(), false, &mut found);
                        if found.len() == 1 {
                            found.pop().map(|(t, _)| t)
                        } else {
                            None
                        }
                    };
                    end(&args[0].value).zip(end(&args[1].value))
                }
                _ => None,
            };
            if ends.is_some() != never {
                continue;
            }
            let mut p = self.promise(file, e, PromiseKind::Rule, &block);
            if let Some((a, b)) = ends {
                let (a, _) = self.anchor(&a);
                let (b, _) = self.anchor(&b);
                let (Some(a), Some(b)) = (a, b) else { continue };
                p.anchor(a.clone());
                p.anchor(b.clone());
                let i = self.keep(p);
                self.link(CLink {
                    from_row: a.row,
                    to_row: b.row,
                    promise: i,
                    ..CLink::new(&a.node, &b.node, LinkKind::Never, e.name.text.clone())
                });
                continue;
            }
            let mut found = Vec::new();
            self.things(file, &e.body, &Locals::default(), false, &mut found);
            for (t, _) in &found {
                let (Thing::Op(x, _) | Thing::Table(x, _) | Thing::Item(x)) = t;
                if self.ids.contains_key(&key(*x)) {
                    if let (Some(a), _) = self.anchor(t) {
                        p.anchor(a);
                    }
                }
            }
            self.keep(p);
        }
    }

    /// A sketch's checks and laws sit on it; what it leaves out and asks are notes.
    fn sketch(&mut self, id: ItemId, stmts: &'a [Stmt]) {
        let file = id.file;
        let Some(node) = self.ensure(id) else { return };
        let keep = |b: &mut Self, e: &Entry, kind, block: &Block| {
            let mut p = b.promise(file, e, kind, block);
            p.anchor(Anchor { node: node.clone(), row: None });
            b.keep(p);
        };
        let note = |b: &Self, kind, text: String, span| Note { kind, text, mark: b.mark(file, span), file, span };
        let checks = Block { group: "checks".into(), under: None, tol: None, bad: false };
        for s in stmts {
            match s {
                Stmt::Entry(e) if e.name.text == "goal" => {}
                Stmt::Entry(e) if e.name.text == "skip" => {
                    let text = self.slice(file, e.body.span).trim_matches(['[', ']']).replace('"', "");
                    let n = note(self, "skip", text, e.span);
                    self.map.notes.push(n);
                }
                Stmt::Entry(e) => keep(self, e, PromiseKind::Check, &checks),
                Stmt::Laws(item) => {
                    let ItemKind::Laws(l) = &item.kind else { continue };
                    let scope = self.conditions(file, &l.mods).join(" ");
                    let block = Block {
                        group: if scope.is_empty() { "laws".into() } else { scope },
                        under: None,
                        tol: None,
                        bad: false,
                    };
                    for e in l.stmts.iter().filter_map(|s| if let Stmt::Entry(e) = s { Some(e) } else { None }) {
                        keep(self, e, PromiseKind::Law, &block);
                    }
                }
                Stmt::Open(t) => {
                    let n = note(self, "open", squash(&t.text), t.span);
                    self.map.notes.push(n);
                }
                _ => {}
            }
        }
    }

    fn machine(&mut self, id: ItemId, name: &Name, target: Option<&'a Expr>, transitions: &[Transition]) {
        let file = id.file;
        let span = self.an.item(id).span;
        let mark = self.mark(file, span);
        let lines: Vec<String> = transitions
            .iter()
            .map(|t| {
                format!("{} -> {}", t.from.text, t.to.iter().map(|n| n.text.as_str()).collect::<Vec<_>>().join(" | "))
            })
            .collect();
        let mut found = Vec::new();
        if let Some(t) = target {
            self.things(file, t, &Locals::default(), false, &mut found);
        }
        for (t, _) in found {
            let (Some(Anchor { node, row: Some(row) }), _) = self.anchor(&t) else { continue };
            let Some(r) =
                self.map.nodes.iter_mut().find(|n| n.id == node).and_then(|n| n.rows.iter_mut().find(|r| r.id == row))
            else {
                continue;
            };
            let mut states: BTreeSet<&str> =
                transitions.iter().flat_map(|t| t.to.iter().chain([&t.from])).map(|n| n.text.as_str()).collect();
            if let Some(Sym::Item(e)) = self.an.resolve_name(file, &name.text) {
                if let ItemKind::Enum { variants, .. } = &self.an.item(e).kind {
                    states.extend(variants.iter().map(|v| v.name.text.as_str()));
                }
            }
            r.states = Some(format!("{}: {} states", name.text, states.len()));
            r.machine.extend(lines);
            r.also.push(id);
            if mark == Mark::Bad {
                r.mark = Mark::Bad;
            }
            return;
        }
        self.map.notes.push(Note {
            kind: "machine",
            text: format!("{}: {}", name.text, lines.join("; ")),
            mark,
            file,
            span,
        });
    }
}

struct Block {
    group: String,
    under: Option<String>,
    tol: Option<String>,
    bad: bool,
}

fn reported(d: &Diagnostic) -> bool {
    matches!(d.severity, Severity::Error | Severity::Warning)
}

/// The map of `package`. `diags` are the diagnostics of its files, from
/// `Project::diagnostics`: red is only ever what `assay check` reports.
pub fn contract_map(an: &Analysis, package: &str, diags: &[(FileId, Diagnostic)]) -> ContractMap {
    let mut files = an.file_ids();
    files.sort_by(|a, b| an.file(*a).path.cmp(&an.file(*b).path));
    let all: Vec<ItemId> = files
        .iter()
        .flat_map(|f| (0..an.file(*f).parse.file.items.len()).map(|i| ItemId { file: *f, idx: i as u32 }))
        .collect();
    let here: Vec<ItemId> = all.iter().copied().filter(|id| an.file(id.file).package == package).collect();
    let mut map = ContractMap::empty("contracts", package);
    map.syntax_errors =
        files.iter().filter(|f| an.file(**f).package == package).map(|f| an.file(*f).parse.errors.len()).sum();
    // What's reported in another package is for that package's map to show.
    let diags: Vec<(FileId, Diagnostic)> =
        diags.iter().filter(|(f, d)| reported(d) && an.file(*f).package == package).cloned().collect();
    let mut b = Builder {
        an,
        package,
        diags: &diags,
        map,
        ids: BTreeMap::new(),
        provides: Vec::new(),
        reached: BTreeSet::new(),
        whole: BTreeSet::new(),
    };
    for id in &all {
        let ItemKind::Iface { kind: IfaceKind::Component, members, .. } = &an.item(*id).kind else { continue };
        let mut ps: Vec<ItemId> = Vec::new();
        for p in members.iter().filter_map(|m| if let Member::Provides(ps) = m { Some(ps) } else { None }).flatten() {
            if let Some(i) = b.iface(id.file, p) {
                // A component can't be provided, nor drawn inside another.
                if !b.is_component(i) && !ps.contains(&i) {
                    ps.push(i);
                }
            }
        }
        if !ps.is_empty() {
            b.provides.push((*id, ps));
        }
    }

    // The package's own things, then who provides its contracts, wherever that is.
    for id in &here {
        b.ensure(*id);
    }
    for (c, ps) in b.provides.clone() {
        let ps: Vec<ItemId> = if b.local(c) { ps } else { ps.into_iter().filter(|p| b.local(*p)).collect() };
        let Some((first, rest)) = ps.split_first() else { continue };
        let (Some(id), Some(inside)) = (b.ensure(c), b.ensure(*first)) else { continue };
        b.whole.insert(inside.clone());
        if let Some(n) = b.map.nodes.iter_mut().find(|n| n.id == id) {
            n.inside = Some(inside);
        }
        for p in rest {
            if let Some(to) = b.ensure(*p) {
                b.whole.insert(to.clone());
                b.link(CLink::new(&id, &to, LinkKind::Provides, ""));
            }
        }
    }
    for id in &here {
        b.links_from(*id);
        b.references(*id);
    }
    let every: Vec<(ItemId, Touch)> =
        all.iter().flat_map(|id| touches(an, *id).into_iter().map(move |t| (*id, t))).collect();
    b.callers(&every);
    for id in &here {
        let item = an.item(*id);
        let note = |kind, text: &str| Note {
            kind,
            text: squash(text),
            mark: b.mark(id.file, item.span),
            file: id.file,
            span: item.span,
        };
        match &item.kind {
            ItemKind::Machine { name, target, transitions } => b.machine(*id, name, target.as_ref(), transitions),
            ItemKind::Laws(l) => b.laws(*id, l),
            ItemKind::Formula { target, op, stmts } => b.formula(*id, target, op, stmts),
            ItemKind::Invariants { tol, stmts } => {
                let tol = tol.as_ref().map(|t| b.slices(id.file, t));
                b.claims(*id, stmts, PromiseKind::Invariant, tol);
            }
            ItemKind::Budgets { stmts } => b.claims(*id, stmts, PromiseKind::Budget, None),
            ItemKind::Rules { stmts } => b.rules(*id, stmts, true),
            ItemKind::Open { text } => {
                let n = note("open", &text.text);
                b.map.notes.push(n);
            }
            ItemKind::Free { topic, .. } => {
                let n = note("free", &topic.text);
                b.map.notes.push(n);
            }
            ItemKind::Sketch { stmts, .. } => b.sketch(*id, stmts),
            _ => {}
        }
    }
    // Last, since these sit only on what's drawn.
    for id in &here {
        if let ItemKind::Rules { stmts } = &an.item(*id).kind {
            b.rules(*id, stmts, false);
        }
    }

    b.writers(&every);
    let entries: Vec<String> = here
        .iter()
        .filter(|id| assay_check::views::is_entry(an, **id))
        .filter_map(|id| b.ids.get(&key(*id)).cloned())
        .collect();

    // Of something from another package, only what's reached.
    let Builder { mut map, reached, whole, .. } = b;
    for n in map.nodes.iter_mut().filter(|n| n.package.is_some() && !whole.contains(&n.id)) {
        n.rows.retain(|r| reached.contains(&r.id));
    }
    let said: BTreeSet<&str> = map
        .links
        .iter()
        .flat_map(|l| [&l.from, &l.to])
        .chain(map.promises.iter().flat_map(|p| p.anchors.iter().map(|a| &a.node).chain(&p.binds)))
        .map(String::as_str)
        .collect();
    let quiet: Vec<bool> = map
        .nodes
        .iter()
        .map(|n| {
            (n.kind == CKind::Component || n.id.starts_with("frame "))
                && n.inside.is_none()
                && n.rows.is_empty()
                && !said.contains(n.id.as_str())
        })
        .collect();
    for (n, q) in map.nodes.iter_mut().zip(quiet) {
        n.quiet = q;
    }
    gather_contracts(an, &mut map, &whole);
    steps(&mut map, &entries);
    let view = |id: &str| map.node(id).is_some_and(|n| n.kind == CKind::View);
    let called: Vec<bool> = map.links.iter().map(|l| l.kind == LinkKind::Calls && view(&l.from)).collect();
    if called.iter().filter(|c| **c).count() > LINES {
        for (l, _) in map.links.iter_mut().zip(called).filter(|(_, c)| *c) {
            l.quiet = true;
        }
    }
    columns(&mut map);
    map.tables = promise_tables(&map);
    map.findings = diags.iter().map(|(f, d)| finding(an, *f, d)).collect();
    map.finding_spans = diags.iter().map(|(f, d)| (*f, d.span)).collect();
    map
}

/// `✗ Shop: N001 …`: what a finding is in, by name. The map doesn't say where things are written.
fn finding(an: &Analysis, f: FileId, d: &Diagnostic) -> String {
    let at = d.span.start as usize;
    let item = an.file(f).parse.file.items.iter().find(|i| i.span.contains(at));
    let stmts: &[Stmt] = match item.map(|i| &i.kind) {
        Some(ItemKind::Laws(l)) => &l.stmts,
        Some(
            ItemKind::Invariants { stmts, .. }
            | ItemKind::Rules { stmts }
            | ItemKind::Budgets { stmts }
            | ItemKind::Formula { stmts, .. }
            | ItemKind::Sketch { stmts, .. },
        ) => stmts,
        _ => &[],
    };
    let entry = stmts.iter().find_map(|s| {
        if let Stmt::Entry(e) = s {
            e.span.contains(at).then(|| e.name.text.clone())
        } else {
            None
        }
    });
    let name = entry.or_else(|| item.map(|i| i.kind.name().map_or(i.kind.keyword().to_string(), |n| n.text.clone())));
    match name {
        Some(n) => format!("✗ {n}: {} {}", d.code, d.message),
        None => format!("✗ {} {}", d.code, d.message),
    }
}

/// Every thing with promises on it: a contract with those on its providers.
pub(crate) fn promise_tables(m: &ContractMap) -> Vec<PromiseTable> {
    let mut out = Vec::new();
    for n in m.nodes.iter().filter(|n| n.inside.is_none()) {
        let providers: Vec<String> = if n.kind.frame() {
            let also =
                |p: &CNode| m.links.iter().any(|l| l.kind == LinkKind::Provides && l.from == p.id && l.to == n.id);
            m.nodes.iter().filter(|p| p.inside.as_deref() == Some(&n.id) || also(p)).map(|p| p.id.clone()).collect()
        } else {
            Vec::new()
        };
        let on = |p: &Promise| {
            p.anchors
                .iter()
                .any(|a| a.node == n.id || m.node(&a.node).is_some_and(|x| x.inside.as_deref() == Some(&n.id)))
        };
        let rows: Vec<usize> = (0..m.promises.len()).filter(|i| on(&m.promises[*i])).collect();
        if !rows.is_empty() {
            out.push(PromiseTable { node: n.id.clone(), title: format!("{} promises", n.label), providers, rows });
        }
    }
    out
}

/// When views call many contracts of another package, one box for that package with a row per
/// contract. One that anything else reaches (a component, a promise) keeps its frame.
fn gather_contracts(an: &Analysis, m: &mut ContractMap, whole: &BTreeSet<String>) {
    let view = |id: &str| m.node(id).is_some_and(|n| n.kind == CKind::View);
    let called = |n: &CNode| {
        n.kind.frame() && m.links.iter().any(|l| l.kind == LinkKind::Calls && l.to == n.id && view(&l.from))
    };
    let mut by: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (i, n) in m.nodes.iter().enumerate().filter(|(_, n)| called(n)) {
        if let Some(p) = &n.package {
            by.entry(p.clone()).or_default().push(i);
        }
    }
    let alone = |n: &CNode| {
        !whole.contains(&n.id)
            && m.inside(&n.id).next().is_none()
            && m.links.iter().all(|l| l.from != n.id && (l.to != n.id || (l.kind == LinkKind::Calls && view(&l.from))))
            && !m.promises.iter().any(|p| p.binds.contains(&n.id) || p.anchors.iter().any(|a| a.node == n.id))
    };
    by.retain(|_, ns| ns.len() > FRAMES);
    for ns in by.values_mut() {
        ns.retain(|i| alone(&m.nodes[*i]));
        ns.sort_by_key(|i| (&an.file(m.nodes[*i].file).path, m.nodes[*i].span.start));
    }
    for (package, ns) in by.into_iter().filter(|(_, ns)| !ns.is_empty()) {
        // It may also be a box on the left, for what it uses here.
        let mut id = format!("package {package}");
        if m.node(&id).is_some() {
            id.push_str("#2");
        }
        let mut rows: Vec<CRow> = Vec::new();
        for n in ns.iter().map(|i| &m.nodes[*i]) {
            let ops = n
                .rows
                .iter()
                .map(|r| format!("{}{}", r.text, r.gives.as_ref().map(|g| format!(" returns {g}")).unwrap_or_default()))
                .collect();
            let detail = (!n.attrs.is_empty()).then(|| n.attrs.join(" "));
            rows.push(CRow {
                detail,
                doc: n.doc.clone(),
                ops,
                mark: n.mark,
                file: Some(n.file),
                ..CRow::new(&id, &n.label, n.span)
            });
        }
        let first = &m.nodes[ns[0]];
        let order = m.nodes.iter().map(|n| n.order + 1).max().unwrap_or(0);
        let node = CNode {
            id: id.clone(),
            label: package.clone(),
            kind: CKind::Package,
            package: None,
            inside: None,
            note: vec!["package".into()],
            rows,
            doc: None,
            mark: Mark::Plain,
            col: 0,
            order,
            quiet: false,
            depth: None,
            opened_by: None,
            attrs: Vec::new(),
            stands_for: Some(package),
            fixed: false,
            file: first.file,
            span: first.span,
        };
        let gone: BTreeMap<String, String> =
            ns.iter().zip(&node.rows).map(|(i, r)| (m.nodes[*i].id.clone(), r.id.clone())).collect();
        for l in &mut m.links {
            let Some(row) = gone.get(&l.to) else { continue };
            // The label is the operation, when the call names one.
            if l.to_row.is_none() {
                l.label = String::new();
            }
            l.to = id.clone();
            l.to_row = Some(row.clone());
        }
        // Boxes are found by id from here on, so the rest can move up.
        m.nodes.retain(|n| !gone.contains_key(&n.id));
        m.nodes.push(node);
    }
}
