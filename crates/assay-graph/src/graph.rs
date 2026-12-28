//! Graphs drawn from a spec (reference §17). They're computed from the spec alone, never from
//! the code and never by hand: the same spec always gives the same picture, whatever the
//! output format.
//!
//! - `contracts`: each package as its contracts, who provides them and what they promise
//!   (`contract_map`).
//! - `system`: every package at once, and the layers they're in (`system_map`).
//! - `structure`: subsystems, components, and what they provide, use, write and call out to.
//! - `machines`: each state machine, with every view action drawn on the states it's offered in.
//! - `layers`: the `layers(…)` rule as a stack, with the flows between layers.
//! - `matrix`: every component against every other, ordered by layer.
//! - `screens`: each view, the API it calls, and the permissions that needs.
//!
//! Marks come from the checks themselves (`L006`, `L007`) or, for flows, from the rule, so a
//! graph never shows a finding that `assay check` doesn't report.

use assay_check::analysis::*;
use assay_check::views;
use assay_syntax::ast::*;
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Mark {
    Plain,
    /// A finding: an action offered where it's refused, a flow against the layering rule.
    Bad,
    /// Passes a check: an action offered only where it's allowed.
    Good,
}

#[derive(Clone, Debug, Serialize)]
pub struct Node {
    pub id: String,
    pub label: String,
    pub kind: &'static str,
    pub group: Option<String>,
    pub mark: Mark,
    /// Drawn under the node: actions offered in a state, a component count.
    pub note: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Edge {
    pub from: String,
    pub to: String,
    pub label: String,
    pub kind: &'static str,
    pub mark: Mark,
    /// How many declarations the edge stands for.
    pub weight: u32,
}

#[derive(Clone, Debug, Serialize)]
pub struct Graph {
    pub view: &'static str,
    pub name: String,
    pub title: String,
    /// The spec text it's drawn from.
    pub source: String,
    /// Groups in order: layers, subsystems, columns.
    pub groups: Vec<String>,
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    /// One line per check result shown: `✗ …` for findings, `✓ …` for passes.
    pub findings: Vec<String>,
    /// How it's computed.
    pub caption: String,
    /// A table shown with the drawing: which actions each state offers, what each screen does.
    pub table: Option<Table>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Table {
    pub head: Vec<String>,
    pub rows: Vec<Vec<Cell>>,
    /// What the symbols in the cells mean.
    pub key: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct Cell {
    pub text: String,
    pub mark: Mark,
    /// A second, quieter line: what the thing is for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl Cell {
    fn plain(t: impl Into<String>) -> Cell {
        Cell { text: t.into(), mark: Mark::Plain, note: None }
    }
}

/// `system` and `contracts` are drawn by `system_map` and `contract_map`; `build` makes the others.
pub const VIEWS: &[&str] = &[
    "system",
    "contracts",
    "flow",
    "interfaces",
    "structure",
    "machines",
    "layers",
    "matrix",
    "screens",
    "forms",
    "navigation",
];

/// Every item, in a stable order: by file path, then position.
pub(crate) fn items(an: &Analysis) -> Vec<ItemId> {
    let mut files = an.file_ids();
    files.sort_by(|a, b| an.file(*a).path.cmp(&an.file(*b).path));
    files
        .into_iter()
        .flat_map(|f| (0..an.file(f).parse.file.items.len()).map(move |i| ItemId { file: f, idx: i as u32 }))
        .collect()
}

fn source(an: &Analysis, id: ItemId) -> String {
    let item = an.item(id);
    let text = &an.file(id.file).text[item.span.range()];
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() > 24 {
        format!("{}\n    …", lines[..22].join("\n"))
    } else {
        text.to_string()
    }
}

fn item_name(an: &Analysis, id: ItemId) -> String {
    an.item(id).kind.name().map(|n| n.text.clone()).unwrap_or_default()
}

/// The structure the graphs share: subsystems in layer order, and which one each component
/// and package belongs to.
pub(crate) struct Layout {
    /// Subsystems: from `layers(…)` when there is one, else as declared.
    pub(crate) subsystems: Vec<String>,
    pub(crate) layered: bool,
    members: BTreeMap<String, Vec<String>>,
    /// Component name → subsystem.
    pub(crate) of: BTreeMap<String, String>,
    /// Package → the subsystem declared in it.
    pub(crate) pkg: BTreeMap<String, String>,
    rule: Option<ItemId>,
}

pub(crate) fn layout(an: &Analysis) -> Layout {
    let mut declared = Vec::new();
    let mut members = BTreeMap::new();
    let mut of = BTreeMap::new();
    let mut pkg_subs: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut layers = None;
    let mut rule = None;
    for id in items(an) {
        match &an.item(id).kind {
            ItemKind::Subsystem { name, members: ms } => {
                declared.push(name.text.clone());
                let list: Vec<String> = ms.iter().map(|m| m.last().text.clone()).collect();
                for m in &list {
                    of.insert(m.clone(), name.text.clone());
                }
                members.insert(name.text.clone(), list);
                pkg_subs.entry(an.file(id.file).package.clone()).or_default().push(name.text.clone());
            }
            ItemKind::Rules { stmts } if layers.is_none() => {
                for s in stmts {
                    let Stmt::Entry(e) = s else { continue };
                    let ExprKind::Call(f, args) = &e.body.kind else { continue };
                    if matches!(&f.kind, ExprKind::Path(p) if p.text() == "layers") {
                        layers = Some(
                            args.iter()
                                .filter_map(|a| {
                                    if let ExprKind::Path(p) = &a.value.kind {
                                        Some(p.last().text.clone())
                                    } else {
                                        None
                                    }
                                })
                                .collect::<Vec<_>>(),
                        );
                        rule = Some(id);
                    }
                }
            }
            _ => {}
        }
    }
    let layered = layers.is_some();
    let mut subsystems: Vec<String> = layers.unwrap_or_default();
    for d in declared {
        if !subsystems.contains(&d) {
            subsystems.push(d);
        }
    }
    let pkg = pkg_subs.into_iter().filter(|(_, v)| v.len() == 1).map(|(k, mut v)| (k, v.remove(0))).collect();
    Layout { subsystems, layered, members, of, pkg, rule }
}

impl Layout {
    pub(crate) fn rank(&self, sub: &str) -> Option<usize> {
        self.subsystems.iter().position(|s| s == sub)
    }

    /// Whether a flow from `a` to `b` goes up a layer (`layers` lists the top first).
    pub(crate) fn upward(&self, a: &str, b: &str) -> bool {
        self.layered && matches!((self.rank(a), self.rank(b)), (Some(x), Some(y)) if x > y)
    }

    /// Components in layer order, each subsystem's in declaration order.
    fn ordered(&self) -> Vec<String> {
        self.subsystems.iter().flat_map(|s| self.members.get(s).cloned().unwrap_or_default()).collect()
    }
}

pub fn build(an: &Analysis, which: &[&str]) -> Vec<Graph> {
    let lay = layout(an);
    let mut out = Vec::new();
    for w in which {
        match *w {
            "interfaces" => out.extend(interfaces(an)),
            // Nothing declared to draw (no components, interfaces or stores): no graph.
            "structure" => out.extend(Some(structure(an, &lay)).filter(|g| !g.nodes.is_empty())),
            "machines" => out.extend(machines(an)),
            "layers" if lay.layered => out.push(layers(an, &lay)),
            "matrix" => out.extend(matrix(an, &lay)),
            "screens" => out.extend(screens(an)),
            "forms" => out.extend(forms(an)),
            "navigation" => out.extend(navigation(an)),
            _ => {}
        }
    }
    out
}

// ---------------------------------------------------------------- interfaces

/// The first sentence of a doc comment.
pub(crate) fn summary(doc: &Option<String>) -> Option<String> {
    let d = doc.as_deref()?.split_whitespace().collect::<Vec<_>>().join(" ");
    let end = d.find(". ").map_or(d.len(), |i| i + 1);
    Some(d[..end].trim_end_matches('.').to_string()).filter(|s| !s.is_empty())
}

/// An operation in a line: `cancel(order) → Canceled`, `update(order) in !Draft`.
pub(crate) fn op_line(f: &FnSig) -> String {
    let params: Vec<&str> = f.params.iter().map(|p| p.name.text.as_str()).collect();
    let state = |e: &Expr| match &e.kind {
        ExprKind::Path(p) => p.last().text.clone(),
        ExprKind::Not(x) => match &x.kind {
            ExprKind::Path(p) => format!("!{}", p.last().text),
            _ => "?".into(),
        },
        ExprKind::Bool(b) => b.to_string(),
        _ => "?".into(),
    };
    let mut out = format!("{}({})", f.name.text, params.join(", "));
    for a in &f.attrs {
        let args: Vec<String> = a.args.iter().flatten().map(|x| state(&x.value)).collect();
        match a.name.text.as_str() {
            "to" => out.push_str(&format!(" → {}", args.join(" | "))),
            "from" => out.push_str(&format!(" in {}", args.join(", "))),
            _ => {}
        }
    }
    out
}

fn effect_text(an: &Analysis, file: FileId, e: &Effects, out: &mut Vec<String>) {
    for eff in &e.list {
        let segs: Vec<&str> = eff.path.iter().map(|n| n.text.as_str()).collect();
        let args: Vec<String> = eff.args.iter().map(|a| an.file(file).text[a.span.range()].to_string()).collect();
        let t = match segs.as_slice() {
            ["net"] => format!("calls {}", args.join(", ")),
            [store, op @ ("write" | "read")] if !args.is_empty() => format!("{op}s {store}: {}", args.join(", ")),
            [store, op @ ("write" | "read")] => format!("{op}s {store}"),
            _ => segs.join("."),
        };
        if !out.contains(&t) {
            out.push(t);
        }
    }
}

/// Every interface and external: what it's for, its operations, who provides and uses it, what
/// it writes or calls, and the permission it needs.
fn interfaces(an: &Analysis) -> Option<Graph> {
    let mut provided: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut used: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let push = |m: &mut BTreeMap<String, Vec<String>>, k: String, v: &str| {
        let e = m.entry(k).or_default();
        if !e.iter().any(|x| x == v) {
            e.push(v.to_string());
        }
    };
    for id in items(an) {
        let ItemKind::Iface { kind, name, members, .. } = &an.item(id).kind else { continue };
        if !matches!(kind, IfaceKind::Component | IfaceKind::View) {
            continue;
        }
        let ctx = (*kind == IfaceKind::View).then(|| views::view_context(an, id.file, id));
        for m in members {
            match m {
                Member::Provides(ps) => ps
                    .iter()
                    .filter_map(|p| match an.resolve_path(id.file, p) {
                        Some(Sym::Item(t)) => Some(item_name(an, t)),
                        _ => None,
                    })
                    .for_each(|t| push(&mut provided, t, &name.text)),
                Member::Uses(ps) => ps
                    .iter()
                    .filter_map(|p| match an.resolve_path(id.file, p) {
                        Some(Sym::Item(t)) => Some(item_name(an, t)),
                        _ => None,
                    })
                    .for_each(|t| push(&mut used, t, &name.text)),
                Member::Fn(f) => {
                    if let Some(Some(Ok(a))) = ctx.as_ref().map(|c| views::action(an, id.file, c, f)) {
                        push(&mut used, item_name(an, a.owner), &name.text);
                    }
                }
                _ => {}
            }
        }
    }
    let mut rows = Vec::new();
    for id in items(an) {
        let item = an.item(id);
        let ItemKind::Iface { kind, name, members, .. } = &item.kind else { continue };
        if !matches!(kind, IfaceKind::Interface | IfaceKind::External) {
            continue;
        }
        let (mut ops, mut effects, mut needs) = (Vec::new(), Vec::new(), Vec::new());
        if let Some(p) = views::requires(&item.attrs) {
            needs.push(p.display());
        }
        for m in members {
            match m {
                Member::Fn(f) => {
                    ops.push(op_line(f));
                    if let Some(e) = &f.effects {
                        effect_text(an, id.file, e, &mut effects);
                    }
                    if let Some(p) = views::requires(&f.attrs) {
                        needs.push(format!("{}: {}", f.name.text, p.display()));
                    }
                }
                Member::Effects(e) => effect_text(an, id.file, e, &mut effects),
                _ => {}
            }
        }
        let by = if *kind == IfaceKind::External {
            "outside the system".to_string()
        } else {
            provided.get(&name.text).map(|v| v.join(", ")).unwrap_or_default()
        };
        rows.push(vec![
            Cell { text: name.text.clone(), mark: Mark::Plain, note: summary(&item.doc) },
            Cell::plain(ops.join("\n")),
            Cell::plain(by),
            Cell::plain(used.get(&name.text).map(|v| v.join(", ")).unwrap_or_default()),
            Cell::plain(effects.join("\n")),
            Cell::plain(needs.join("\n")),
        ]);
    }
    if rows.is_empty() {
        return None;
    }
    let n = rows.len();
    Some(Graph {
        view: "interfaces",
        name: "interfaces".into(),
        title: format!("Interfaces: {n} declared"),
        source: String::new(),
        groups: Vec::new(),
        nodes: Vec::new(),
        edges: Vec::new(),
        findings: Vec::new(),
        caption: "Every interface and external the spec declares: what it's for (its `///` comment), its operations and the state each moves to (`→`) or needs (`in`), who provides it, which components and screens use it, what it writes or calls, and the permission it needs.".into(),
        table: Some(Table {
            head: vec!["Interface".into(), "Operations".into(), "Provided by".into(), "Used by".into(), "Writes or calls".into(), "Needs".into()],
            rows,
            key: String::new(),
        }),
    })
}

// ---------------------------------------------------------------- structure

fn structure(an: &Analysis, lay: &Layout) -> Graph {
    let mut nodes: Vec<Node> = Vec::new();
    let mut edges: Vec<Edge> = Vec::new();
    let mut src = Vec::new();
    let add = |nodes: &mut Vec<Node>, id: &str, kind: &'static str, group: Option<String>| {
        if !nodes.iter().any(|n| n.id == id) {
            nodes.push(Node { id: id.into(), label: id.into(), kind, group, mark: Mark::Plain, note: None });
        }
    };
    for id in items(an) {
        let item = an.item(id);
        match &item.kind {
            ItemKind::Subsystem { .. } => {}
            ItemKind::Store { name, store_kind, frames } => {
                add(&mut nodes, &name.text, "store", None);
                if let Some(n) = nodes.iter_mut().find(|n| n.id == name.text) {
                    n.label = format!("{}: {}", name.text, store_kind.text);
                    n.note = (!frames.is_empty()).then(|| format!("{} tables", frames.len()));
                }
            }
            ItemKind::Iface { kind, name, members, .. } if *kind != IfaceKind::Surface && *kind != IfaceKind::View => {
                let k = match kind {
                    IfaceKind::Component => "component",
                    IfaceKind::External => "external",
                    _ => "interface",
                };
                let group = if k == "component" { lay.of.get(&name.text).cloned() } else { None };
                src.push((name.text.clone(), id));
                add(&mut nodes, &name.text, k, group);
                let ops: Vec<String> = members
                    .iter()
                    .filter_map(|m| if let Member::Fn(f) = m { Some(format!("{}()", f.name.text)) } else { None })
                    .collect();
                if k != "component" && !ops.is_empty() {
                    if let Some(n) = nodes.iter_mut().find(|n| n.id == name.text) {
                        n.note = Some(ops.join(", "));
                    }
                }
                for m in members {
                    let mut edge = |to: String, label: String, kind: &'static str| {
                        edges.push(Edge { from: name.text.clone(), to, label, kind, mark: Mark::Plain, weight: 1 });
                    };
                    match m {
                        Member::Provides(ps) => {
                            ps.iter().for_each(|p| edge(p.last().text.clone(), "provides".into(), "provides"))
                        }
                        Member::Uses(ps) => ps.iter().for_each(|p| edge(p.last().text.clone(), "uses".into(), "uses")),
                        Member::Effects(e) => {
                            for eff in &e.list {
                                let segs: Vec<&str> = eff.path.iter().map(|n| n.text.as_str()).collect();
                                match segs.as_slice() {
                                    ["net"] => eff
                                        .args
                                        .iter()
                                        .filter_map(|a| {
                                            if let ExprKind::Path(p) = &a.kind {
                                                Some(p.last().text.clone())
                                            } else {
                                                None
                                            }
                                        })
                                        .for_each(|x| edge(x, "net".into(), "net")),
                                    [store, op @ ("write" | "read")] => {
                                        let tables: Vec<String> = eff
                                            .args
                                            .iter()
                                            .map(|a| an.file(id.file).text[a.span.range()].to_string())
                                            .collect();
                                        let label = tables.join(", ");
                                        edge(store.to_string(), label, if *op == "write" { "writes" } else { "reads" });
                                    }
                                    _ => {}
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    // Effects on something that isn't a declared store (`fs.write`) aren't data ownership.
    edges.retain(|e| !matches!(e.kind, "writes" | "reads") || nodes.iter().any(|n| n.id == e.to && n.kind == "store"));
    // Ends of edges that aren't declared here (an interface from another package, say).
    let ends: Vec<(String, &'static str)> = edges
        .iter()
        .filter(|e| !nodes.iter().any(|n| n.id == e.to))
        .map(|e| {
            (
                e.to.clone(),
                if e.kind == "net" {
                    "external"
                } else if matches!(e.kind, "writes" | "reads") {
                    "store"
                } else {
                    "interface"
                },
            )
        })
        .collect();
    for (id, k) in ends {
        add(&mut nodes, &id, k, None);
    }
    let mut groups = lay.subsystems.clone();
    if nodes.iter().any(|n| n.kind == "component" && n.group.is_none()) {
        groups.push(NO_SUBSYSTEM.into());
        for n in nodes.iter_mut().filter(|n| n.kind == "component" && n.group.is_none()) {
            n.group = Some(NO_SUBSYSTEM.into());
        }
    }
    // Interfaces, externals and stores no component reaches: declared, but not part of the
    // structure yet. They're shown apart, so nothing the spec declares is left out.
    let mut loose = Vec::new();
    for n in nodes.iter_mut().filter(|n| n.kind != "component") {
        if !edges.iter().any(|e| e.from == n.id || e.to == n.id) {
            n.group = Some(NOT_CONNECTED.into());
            loose.push(format!("{} {}", n.kind, n.id));
        }
    }
    if !loose.is_empty() {
        groups.push(NOT_CONNECTED.into());
    }
    let mut findings = Vec::new();
    if !loose.is_empty() {
        let parts: Vec<String> = [("interface", "interfaces"), ("external", "externals"), ("store", "stores")]
            .iter()
            .filter_map(|(k, ks)| {
                let names: Vec<&str> = nodes
                    .iter()
                    .filter(|n| n.kind == *k && n.group.as_deref() == Some(NOT_CONNECTED))
                    .map(|n| n.id.as_str())
                    .collect();
                (!names.is_empty()).then(|| format!("{} {ks} ({})", names.len(), names.join(", ")))
            })
            .collect();
        findings.push(format!("Not connected to any component: {}", parts.join("; ")));
    }
    Graph {
        view: "structure",
        name: "structure".into(),
        title: "Components and data ownership".into(),
        // The declarations the lines come from; the subsystem lists are the groups themselves.
        source: src.iter().filter(|(n, _)| edges.iter().any(|e| &e.from == n)).map(|(_, id)| source(an, *id)).collect::<Vec<_>>().join("\n"),
        groups,
        nodes,
        edges,
        findings,
        caption: "What components provide, use, write and call out to (`provides`, `uses`, `effects`), grouped by subsystem. A write is labelled with its tables, which is where data ownership comes from. Components that declare none of these are named in their subsystem without a box; interfaces, externals and stores nothing reaches are listed under “Not connected”.".into(),
        table: None,
    }
}

const NO_SUBSYSTEM: &str = "No subsystem";
const NOT_CONNECTED: &str = "Not connected";

// ---------------------------------------------------------------- machines

/// Every action of every view, with its view's name.
fn all_actions(an: &Analysis) -> Vec<(String, views::Action)> {
    let mut out = Vec::new();
    for id in items(an) {
        let ItemKind::Iface { kind: IfaceKind::View, name, members, .. } = &an.item(id).kind else { continue };
        let ctx = views::view_context(an, id.file, id);
        for m in members {
            let Member::Fn(f) = m else { continue };
            if let Some(Ok(a)) = views::action(an, id.file, &ctx, f) {
                out.push((name.text.clone(), a));
            }
        }
    }
    out
}

/// What a set of states is: an enum with a machine, an enum without one, or a flag.
enum Space {
    Machine(ItemId),
    Enum(ItemId),
    Flag(String),
}

/// Build the lifecycle graph (including its state × action `table`) for one `machine`.
fn build_machine(an: &Analysis, id: ItemId, actions: &[(String, views::Action)]) -> Option<Graph> {
    let ItemKind::Machine { name, target, transitions } = &an.item(id).kind else { return None };
    let Some(Sym::Item(enum_id)) = an.resolve_name(id.file, &name.text) else { return None };
    let ItemKind::Enum { variants, .. } = &an.item(enum_id).kind else { return None };
    let mut edges = Vec::new();
    for t in transitions {
        for to in &t.to {
            edges.push(Edge {
                from: t.from.text.clone(),
                to: to.text.clone(),
                label: String::new(),
                kind: "transition",
                mark: Mark::Plain,
                weight: 1,
            });
        }
    }
    let tgt = target.as_ref().map(|t| format!(" for {}", &an.file(id.file).text[t.span.range()])).unwrap_or_default();
    let states: Vec<String> = variants.iter().map(|v| v.name.text.clone()).collect();
    let title = format!("Lifecycle of {}{tgt}", name.text);
    let src = source(an, id);
    let what = format!("States from `enum {0}`, transitions from `machine {0}`.", name.text);
    let mine: Vec<&(String, views::Action)> = actions
        .iter()
        .filter(|(_, a)| a.states.as_ref().is_some_and(|st| st.decided && st.space.enum_id == Some(enum_id)))
        .collect();
    Some(lifecycle(&name.text, title, src, what, states, edges, &mine))
}

/// The graph of one `machine`, as in the `machines` view (including its state × action `table`).
pub fn machine(an: &Analysis, id: ItemId) -> Option<Graph> {
    let ItemKind::Machine { name, .. } = &an.item(id).kind else { return None };
    let Some(Sym::Item(enum_id)) = an.resolve_name(id.file, &name.text) else { return None };
    if !matches!(an.item(enum_id).kind, ItemKind::Enum { .. }) {
        return None;
    }
    let actions = all_actions(an);
    build_machine(an, id, &actions)
}

/// The state × action grid (`Table`) for one `machine`, if any view actions are checked against it.
pub fn machine_table(an: &Analysis, id: ItemId) -> Option<Table> {
    machine(an, id)?.table
}

fn machines(an: &Analysis) -> Vec<Graph> {
    let actions = all_actions(an);
    // The state spaces actions are checked against, in a stable order: machines first, then
    // enums without a machine, then flags (by the interface that sets them).
    let mut spaces: Vec<Space> = Vec::new();
    let mut with_machine: Vec<ItemId> = Vec::new();
    for id in items(an) {
        let ItemKind::Machine { name, .. } = &an.item(id).kind else { continue };
        if let Some(Sym::Item(e)) = an.resolve_name(id.file, &name.text) {
            with_machine.push(e);
            spaces.push(Space::Machine(id));
        }
    }
    for (_, a) in &actions {
        let Some(st) = a.states.as_ref().filter(|st| st.decided) else { continue };
        let sp = match st.space.enum_id {
            Some(e) if with_machine.contains(&e) => continue,
            Some(e) => Space::Enum(e),
            None => Space::Flag(item_name(an, a.owner)),
        };
        let seen = spaces.iter().any(|x| match (x, &sp) {
            (Space::Enum(p), Space::Enum(q)) => p == q,
            (Space::Flag(p), Space::Flag(q)) => p == q,
            _ => false,
        });
        if !seen {
            spaces.push(sp);
        }
    }
    let mut out = Vec::new();
    for sp in spaces {
        match &sp {
            Space::Machine(id) => {
                if let Some(g) = build_machine(an, *id, &actions) {
                    out.push(g);
                }
            }
            Space::Enum(e) => {
                let ItemKind::Enum { name, variants } = &an.item(*e).kind else { continue };
                let states: Vec<String> = variants.iter().map(|v| v.name.text.clone()).collect();
                let title = format!("States of {} (no machine declared)", name.text);
                let src = source(an, *e);
                let what = format!("States from `enum {}`. It has no `machine`, so no transitions are drawn; actions are checked against each operation's `@from`.", name.text);
                let mine: Vec<&(String, views::Action)> = actions
                    .iter()
                    .filter(|(_, a)| a.states.as_ref().is_some_and(|st| st.decided && st.space.enum_id == Some(*e)))
                    .collect();
                out.push(lifecycle(&name.text, title, src, what, states, Vec::new(), &mine));
            }
            Space::Flag(owner) => {
                let states = vec!["true".to_string(), "false".to_string()];
                let title = format!("The flag {owner} sets");
                let what = format!("A flag set by `{owner}` (`@to(true)`, `@to(false)`): setting it to the value it already has is refused.");
                let mine: Vec<&(String, views::Action)> = actions
                    .iter()
                    .filter(|(_, a)| {
                        a.states.as_ref().is_some_and(|st| st.decided && st.space.enum_id.is_none())
                            && item_name(an, a.owner) == *owner
                    })
                    .collect();
                out.push(lifecycle(owner, title, String::new(), what, states, Vec::new(), &mine));
            }
        }
    }
    out
}

/// One state graph, with every action checked against it drawn on its states and laid out as a
/// grid: offered and allowed, offered where refused, allowed but not offered.
fn lifecycle(
    name: &str,
    title: String,
    src: String,
    what: String,
    states: Vec<String>,
    edges: Vec<Edge>,
    actions: &[&(String, views::Action)],
) -> Graph {
    let has_in = |s: &str| edges.iter().any(|e| e.to == s && e.from != s);
    let has_out = |s: &str| edges.iter().any(|e| e.from == s && e.to != s);
    let mut findings = Vec::new();
    let mut offered: BTreeMap<&str, (Vec<String>, Vec<String>)> = BTreeMap::new();
    let mut rows = Vec::new();
    for (view, a) in actions {
        let st = a.states.as_ref().expect("filtered");
        for s in &st.offered {
            let Some(k) = states.iter().find(|x| *x == s) else { continue };
            let e = offered.entry(k.as_str()).or_default();
            if st.bad.contains(s) {
                e.0.push(a.name.clone());
            } else {
                e.1.push(a.name.clone());
            }
        }
        let calls = if st.space.to.is_empty() {
            format!("{} (`@from`)", a.call)
        } else {
            format!("{} → {}", a.call, st.space.to.join(" | "))
        };
        if !st.bad.is_empty() {
            findings.push(format!(
                "✗ {view}.{}: {calls}, offered in {} where it isn't allowed (L007)",
                a.name,
                st.bad.join(", ")
            ));
        }
        let mut row = vec![Cell::plain(format!("{view}.{}", a.name)), Cell::plain(calls)];
        for s in &states {
            let (on, ok) = (st.offered.contains(s), st.space.allowed.contains(s));
            row.push(match (on, ok) {
                (true, true) => Cell { text: "✓".into(), mark: Mark::Good, note: None },
                (true, false) => Cell { text: "✗".into(), mark: Mark::Bad, note: None },
                (false, true) => Cell::plain("○"),
                (false, false) => Cell::plain(""),
            });
        }
        rows.push(row);
    }
    let bad = findings.len();
    findings.insert(
        0,
        match (actions.len(), bad) {
            (0, _) => "No view action is checked against these states".to_string(),
            (n, 0) => {
                format!("{n} action{} checked: each is offered only where it's allowed", if n == 1 { "" } else { "s" })
            }
            (n, b) => format!(
                "{n} action{} checked: {b} offered where {} refused",
                if n == 1 { "" } else { "s" },
                if b == 1 { "it's" } else { "they're" }
            ),
        },
    );
    let nodes = states
        .iter()
        .map(|s| {
            let (bad, good) = offered.get(s.as_str()).cloned().unwrap_or_default();
            let kind = match (edges.is_empty(), has_in(s), has_out(s)) {
                (true, _, _) => "state",
                (_, false, _) => "initial",
                (_, true, false) => "terminal",
                _ => "state",
            };
            let mut note = Vec::new();
            if !bad.is_empty() {
                note.push(format!("✗ {}", bad.join(", ")));
            }
            if !good.is_empty() {
                note.push(good.join(", "));
            }
            Node {
                id: s.clone(),
                label: s.clone(),
                kind,
                group: None,
                mark: if bad.is_empty() { Mark::Plain } else { Mark::Bad },
                note: (!note.is_empty()).then(|| note.join("\n")),
            }
        })
        .collect();
    let mut head = vec!["Action".to_string(), "Calls".to_string()];
    head.extend(states.iter().cloned());
    Graph {
        view: "machines",
        name: name.to_string(),
        title,
        source: src,
        groups: Vec::new(),
        nodes,
        edges,
        findings,
        caption: format!(
            "{what} Under each state are the view actions offered in it; red ones are offered where the operation is refused (`L007`). The grid below has every action against every state."
        ),
        table: (!rows.is_empty()).then(|| Table {
            head,
            rows,
            key: "✓ offered, and allowed · ✗ offered, but the operation refuses it (L007) · ○ allowed, but this screen doesn't offer it · blank: neither".into(),
        }),
    }
}

// ---------------------------------------------------------------- layers and matrix

/// A dependency the spec declares, from a component to a component or (when no component
/// stands at the other end) to a subsystem.
struct Flow {
    from: String,
    to: String,
    to_component: bool,
    n: u32,
    /// The declarations it stands for: "csv provides ProductExport".
    why: Vec<String>,
}

/// The dependencies the spec declares between subsystems' components:
/// - `uses I` depends on each component that provides `I`;
/// - `provides I`, for an interface another subsystem declares, depends on that subsystem
///   (on the components there that use `I`, if any).
fn flows(an: &Analysis, lay: &Layout) -> Vec<Flow> {
    let mut comps = Vec::new();
    let mut providers: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut users: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let key = |t: ItemId| format!("{}::{}", an.file(t.file).package, item_name(an, t));
    for id in items(an) {
        let ItemKind::Iface { kind: IfaceKind::Component, name, members, .. } = &an.item(id).kind else { continue };
        if !lay.of.contains_key(&name.text) {
            continue;
        }
        for m in members {
            let (uses, ps) = match m {
                Member::Uses(ps) => (true, ps),
                Member::Provides(ps) => (false, ps),
                _ => continue,
            };
            for p in ps {
                let Some(Sym::Item(t)) = an.resolve_path(id.file, p) else { continue };
                let k = key(t);
                (if uses { &mut users } else { &mut providers }).entry(k.clone()).or_default().push(name.text.clone());
                comps.push((name.text.clone(), uses, k, an.file(t.file).package.clone(), item_name(an, t)));
            }
        }
    }
    let mut out: BTreeMap<(String, String, bool), Vec<String>> = BTreeMap::new();
    for (from, uses, iface, pkg, short) in comps {
        let here = lay.of.get(&from);
        let others = if uses { providers.get(&iface) } else { users.get(&iface) };
        let targets: Vec<&String> =
            others.into_iter().flatten().filter(|c| lay.of.contains_key(*c) && lay.of.get(*c) != here).collect();
        if !targets.is_empty() {
            for t in targets {
                let why = if uses {
                    format!("{from} uses {short} ({t} provides it)")
                } else {
                    format!("{from} provides {short}, which {t} uses")
                };
                out.entry((from.clone(), t.clone(), true)).or_default().push(why);
            }
        } else if !uses {
            if let Some(sub) = lay.pkg.get(&pkg).filter(|s| Some(*s) != here) {
                out.entry((from.clone(), sub.clone(), false))
                    .or_default()
                    .push(format!("{from} provides {short}, which {sub} declares"));
            }
        }
    }
    out.into_iter()
        .map(|((from, to, to_component), why)| Flow { from, to, to_component, n: why.len() as u32, why })
        .collect()
}

fn layers(an: &Analysis, lay: &Layout) -> Graph {
    let mut agg: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();
    for f in flows(an, lay) {
        let to = if f.to_component { lay.of.get(&f.to) } else { Some(&f.to) };
        if let (Some(x), Some(y)) = (lay.of.get(&f.from), to) {
            if x != y {
                agg.entry((x.clone(), y.clone())).or_default().extend(f.why);
            }
        }
    }
    let nodes = lay
        .subsystems
        .iter()
        .map(|s| {
            let ms = lay.members.get(s).cloned().unwrap_or_default();
            Node {
                id: s.clone(),
                label: s.clone(),
                kind: "layer",
                group: None,
                mark: Mark::Plain,
                note: Some(ms.join(", ")),
            }
        })
        .collect();
    let mut edges: Vec<Edge> = agg
        .into_iter()
        .map(|((a, b), why)| {
            let up = lay.upward(&a, &b);
            let n = why.len() as u32;
            Edge {
                from: a,
                to: b,
                label: why.join("; "),
                kind: if up { "up" } else { "down" },
                mark: if up { Mark::Bad } else { Mark::Plain },
                weight: n,
            }
        })
        .collect();
    edges.sort_by(|x, y| y.weight.cmp(&x.weight).then(x.from.cmp(&y.from)).then(x.to.cmp(&y.to)));
    let (down, up): (u32, u32) =
        edges.iter().fold((0, 0), |(d, u), e| if e.mark == Mark::Bad { (d, u + e.weight) } else { (d + e.weight, u) });
    let deps = |n: u32| if n == 1 { "1 dependency goes".to_string() } else { format!("{n} dependencies go") };
    let mut findings = vec![if down + up == 0 {
        "The spec declares no dependencies between layers".to_string()
    } else {
        format!("Of the dependencies the spec declares, {} down a layer and {} up", deps(down), deps(up))
    }];
    findings.extend(
        edges
            .iter()
            .filter(|e| e.mark == Mark::Bad)
            .map(|e| format!("✗ {} → {}, up a layer: {}", e.from, e.to, e.label)),
    );
    findings
        .extend(edges.iter().filter(|e| e.mark != Mark::Bad).map(|e| format!("{} → {}: {}", e.from, e.to, e.label)));
    Graph {
        view: "layers",
        name: "layers".into(),
        title: format!("{} layers, and where dependencies go against them", lay.subsystems.len()),
        source: lay.rule.map(|r| source(an, r)).unwrap_or_default(),
        groups: lay.subsystems.clone(),
        nodes,
        edges,
        findings,
        caption: "Layers from the `layers(…)` rule, top first, each with its components. Arrows are the dependencies the spec declares between components in different layers (`uses`, and `provides` of another subsystem's interface); red ones go up a layer, against the rule.".into(),
        table: None,
    }
}

/// Every component against every other; none when the spec declares no dependencies between them.
fn matrix(an: &Analysis, lay: &Layout) -> Option<Graph> {
    let order = lay.ordered();
    let mut edges: Vec<Edge> = flows(an, lay)
        .into_iter()
        .filter(|f| f.to_component)
        .map(|f| {
            let up = matches!((lay.of.get(&f.from), lay.of.get(&f.to)), (Some(x), Some(y)) if lay.upward(x, y));
            Edge {
                from: f.from,
                to: f.to,
                label: f.n.to_string(),
                kind: if up { "up" } else { "down" },
                mark: if up { Mark::Bad } else { Mark::Plain },
                weight: f.n,
            }
        })
        .collect();
    if edges.is_empty() {
        return None;
    }
    edges.sort_by(|x, y| x.from.cmp(&y.from).then(x.to.cmp(&y.to)));
    let nodes = order
        .iter()
        .map(|c| Node {
            id: c.clone(),
            label: c.clone(),
            kind: "component",
            group: lay.of.get(c).cloned(),
            mark: Mark::Plain,
            note: None,
        })
        .collect();
    let up = edges.iter().filter(|e| e.mark == Mark::Bad).count();
    let cells = edges.len();
    Some(Graph {
        view: "matrix",
        name: "matrix".into(),
        title: format!("Every component at once: a {}×{} dependency matrix", order.len(), order.len()),
        source: lay.rule.map(|r| source(an, r)).unwrap_or_default(),
        groups: lay.subsystems.clone(),
        nodes,
        edges,
        findings: vec![format!("{up} of {cells} non-empty cells go up a layer")],
        caption: "Rows depend on columns, from the spec's `uses` and `provides`; both are ordered by layer, so red cells go up a layer. Shading is the count.".into(),
        table: None,
    })
}

// ---------------------------------------------------------------- screens

fn screens(an: &Analysis) -> Vec<Graph> {
    let mut nodes: Vec<Node> = Vec::new();
    let mut edges: Vec<Edge> = Vec::new();
    let mut findings = Vec::new();
    let mut rows = Vec::new();
    let add = |nodes: &mut Vec<Node>, id: String, kind: &'static str, group: &str| {
        if !nodes.iter().any(|n| n.id == id) {
            nodes.push(Node { label: id.clone(), id, kind, group: Some(group.into()), mark: Mark::Plain, note: None });
        }
    };
    let perms = |nodes: &mut Vec<Node>, edges: &mut Vec<Edge>, from: &str, p: &views::Perm, kind: &'static str| {
        let mut atoms = Vec::new();
        collect_atoms(p, &mut atoms);
        for a in atoms {
            add(nodes, a.clone(), "permission", "Permissions");
            if !edges.iter().any(|e| e.from == from && e.to == a) {
                edges.push(Edge { from: from.into(), to: a, label: String::new(), kind, mark: Mark::Plain, weight: 1 });
            }
        }
    };
    let mut any = false;
    let mut iface_ids: BTreeMap<String, ItemId> = BTreeMap::new();
    for id in items(an) {
        let ItemKind::Iface { kind: IfaceKind::View, name, members, .. } = &an.item(id).kind else { continue };
        any = true;
        let view = name.text.clone();
        let ctx = views::view_context(an, id.file, id);
        add(&mut nodes, view.clone(), "view", "Views");
        if let Some(g) = &ctx.gate {
            perms(&mut nodes, &mut edges, &view, g, "opens");
        }
        let gate = ctx.gate.as_ref().map_or_else(|| "anyone".to_string(), |g| g.display());
        if let Some(n) = nodes.iter_mut().find(|n| n.id == view) {
            n.note = Some(gate.clone());
        }
        let mut diags = Vec::new();
        views::check(an, id.file, id, &mut diags);
        let (mut offers, mut acts, mut found) = (Vec::new(), Vec::new(), Vec::new());
        for m in members {
            match m {
                Member::Uses(ps) => {
                    for p in ps {
                        let Some(Sym::Item(t)) = an.resolve_path(id.file, p) else { continue };
                        let iface = item_name(an, t);
                        iface_ids.insert(iface.clone(), t);
                        add(&mut nodes, iface.clone(), "interface", "API");
                        let bad = diags.iter().find(|d| d.code == "L006" && d.span == p.span);
                        if let Some(d) = bad {
                            findings.push(format!("✗ {view}: {} (L006)", first_sentence(&d.message)));
                            found.push(format!("✗ offers {iface} without its permission (L006)"));
                        }
                        offers.push(iface.clone());
                        edges.push(Edge {
                            from: view.clone(),
                            to: iface,
                            label: "uses".into(),
                            kind: "uses",
                            mark: if bad.is_some() { Mark::Bad } else { Mark::Plain },
                            weight: 1,
                        });
                    }
                }
                Member::Fn(f) => {
                    let Some(Ok(a)) = views::action(an, id.file, &ctx, f) else { continue };
                    let iface = item_name(an, a.owner);
                    iface_ids.insert(iface.clone(), a.owner);
                    add(&mut nodes, iface.clone(), "interface", "API");
                    let ds: Vec<_> =
                        diags.iter().filter(|d| matches!(d.code, "L006" | "L007") && d.span == a.span).collect();
                    // Permission findings are this graph's; state findings are on the lifecycle graphs.
                    let perm_bad = ds.iter().any(|d| d.code == "L006");
                    for d in &ds {
                        if d.code == "L006" {
                            findings.push(format!("✗ {view}.{}: {} (L006)", a.name, first_sentence(&d.message)));
                            found.push(format!("✗ {} without its permission (L006)", a.name));
                        } else {
                            found.push(format!("✗ {} offered where refused (L007)", a.name));
                        }
                    }
                    acts.push(format!("{} → {}", a.name, a.call.trim_start_matches("@calls(").trim_end_matches(')')));
                    let label = a.op.clone().unwrap_or_else(|| a.name.clone());
                    if let Some(e) = edges.iter_mut().find(|e| e.from == view && e.to == iface && e.kind == "calls") {
                        e.label = format!("{}, {label}", e.label);
                        if perm_bad {
                            e.mark = Mark::Bad;
                        }
                    } else {
                        edges.push(Edge {
                            from: view.clone(),
                            to: iface,
                            label,
                            kind: "calls",
                            mark: if perm_bad { Mark::Bad } else { Mark::Plain },
                            weight: 1,
                        });
                    }
                }
                _ => {}
            }
        }
        let mark = if found.is_empty() { Mark::Plain } else { Mark::Bad };
        rows.push(vec![
            Cell::plain(view.clone()),
            Cell::plain(gate),
            Cell::plain(offers.join(", ")),
            Cell::plain(acts.join("\n")),
            Cell { text: found.join("\n"), mark, note: None },
        ]);
    }
    if !any {
        return Vec::new();
    }
    // What each API interface requires: the interface's `@requires`, and any operation that
    // states its own (which replaces it).
    for (i, t) in &iface_ids {
        let (i, t) = (i.clone(), *t);
        let mut needs = Vec::new();
        let mut text = Vec::new();
        if let ItemKind::Iface { members, .. } = &an.item(t).kind {
            if let Some(p) = views::requires(&an.item(t).attrs) {
                text.push(p.display());
                needs.push(p);
            }
            for m in members {
                if let Member::Fn(f) = m {
                    if let Some(p) = views::requires(&f.attrs) {
                        text.push(format!("{}: {}", f.name.text, p.display()));
                        needs.push(p);
                    }
                }
            }
        }
        if let Some(n) = nodes.iter_mut().find(|n| n.id == i) {
            n.note = Some(if text.is_empty() { "no permission".into() } else { text.join(" · ") });
        }
        for p in needs {
            perms(&mut nodes, &mut edges, &i, &p, "requires");
        }
    }
    for n in nodes.iter_mut() {
        if edges.iter().any(|e| e.mark == Mark::Bad && (e.from == n.id || e.to == n.id)) && n.kind != "permission" {
            n.mark = Mark::Bad;
        }
    }
    let count = |k: &str| nodes.iter().filter(|n| n.kind == k).count();
    let (v, i, p) = (count("view"), count("interface"), count("permission"));
    let bad = findings.len();
    findings.insert(
        0,
        format!(
            "{v} screens checked: {}",
            if bad == 0 {
                "each offers only what its permission covers".to_string()
            } else {
                format!("{bad} offer something without the permission it needs")
            }
        ),
    );
    vec![Graph {
        view: "screens",
        name: "screens".into(),
        title: format!("Screens: {v} views, the {i} API areas they call, and {p} permissions"),
        source: String::new(),
        groups: vec!["Views".into(), "API".into(), "Permissions".into()],
        nodes,
        edges,
        findings,
        caption: "Each view with who may open it, the API it offers (`uses`) or calls from an action (`@calls`), and the permission each API area needs. Red is a screen offering something to people who lack the permission it needs (`L006`). Actions offered in the wrong state are on the lifecycle graphs (`L007`); the table lists both.".into(),
        table: Some(Table {
            head: vec!["Screen".into(), "Who can open it".into(), "Offers".into(), "Actions → API".into(), "Findings".into()],
            rows,
            key: String::new(),
        }),
    }]
}

// ---------------------------------------------------------------- navigation

/// What opens what: every view, the links between them (`@opens`), and the ways in (`@entry`).
/// Laid out as a sitemap: each view under the first view that links to it, breadth first from
/// the entries; other links to it are listed beside it.
fn navigation(an: &Analysis) -> Option<Graph> {
    let views = views::all_views(an);
    let mut nodes = Vec::new();
    let mut edges: Vec<Edge> = Vec::new();
    let mut findings = Vec::new();
    let mut rows = Vec::new();
    let mut any = false;
    for v in &views {
        let ItemKind::Iface { name, members, .. } = &an.item(*v).kind else { continue };
        let ctx = views::view_context(an, v.file, *v);
        let mut diags = Vec::new();
        views::check(an, v.file, *v, &mut diags);
        let lost = diags.iter().find(|d| d.code == "L011");
        if let Some(d) = lost {
            findings.push(format!("✗ {}: {} (L011)", name.text, first_sentence(&d.message)));
        }
        let entry = views::is_entry(an, *v);
        nodes.push(Node {
            id: name.text.clone(),
            label: name.text.clone(),
            kind: if entry { "entry" } else { "view" },
            group: None,
            mark: if lost.is_some() { Mark::Bad } else { Mark::Plain },
            note: Some(ctx.gate.as_ref().map_or_else(|| "anyone".to_string(), |g| g.display())),
        });
        for m in members {
            let Member::Fn(f) = m else { continue };
            let Some(Ok(l)) = views::link(an, v.file, &ctx, f) else { continue };
            any = true;
            let target = item_name(an, l.target);
            let ds: Vec<_> = diags
                .iter()
                .filter(|d| d.span == l.span && matches!(d.code, "L008" | "L009" | "L010" | "N008"))
                .collect();
            for d in &ds {
                findings.push(format!("✗ {}.{}: {} ({})", name.text, l.name, first_sentence(&d.message), d.code));
            }
            let found: Vec<String> = ds
                .iter()
                .map(|d| format!("✗ {} ({})", first_sentence(&d.message).split(": ").next().unwrap_or(""), d.code))
                .collect();
            rows.push(vec![
                Cell::plain(name.text.clone()),
                Cell::plain(format!("{}()", l.name)),
                Cell::plain(target.clone()),
                Cell::plain(l.when.join(" && ")),
                // The link's own gate; without one, everyone who can open its view sees it.
                Cell::plain(l.own.as_ref().map_or_else(|| format!("anyone who opens {}", name.text), |h| h.display())),
                Cell { text: found.join("\n"), mark: if ds.is_empty() { Mark::Plain } else { Mark::Bad }, note: None },
            ]);
            edges.push(Edge {
                from: name.text.clone(),
                to: target,
                label: l.name.clone(),
                kind: "opens",
                mark: if ds.is_empty() { Mark::Plain } else { Mark::Bad },
                weight: 1,
            });
        }
    }
    if !any {
        return None;
    }
    let entries = nodes.iter().filter(|n| n.kind == "entry").count();
    let bad = findings.len();
    findings.insert(
        0,
        format!(
            "{} screens, {} links, {} way{} in: {}",
            nodes.len(),
            edges.len(),
            entries,
            if entries == 1 { "" } else { "s" },
            if bad == 0 {
                "every link checks out, and every screen can be reached".to_string()
            } else {
                format!("{bad} finding{}", if bad == 1 { "" } else { "s" })
            }
        ),
    );
    Some(Graph {
        view: "navigation",
        name: "navigation".into(),
        title: "Navigation: what opens what".into(),
        source: String::new(),
        groups: Vec::new(),
        nodes,
        edges,
        findings,
        caption: "Every screen, placed under the first screen that links to it (`@opens`), starting from the ways in (`@entry`: menus, and pages opened by their address). Under each name is who may open it. Red marks a link shown to people the screen refuses (`L008`), a link hidden from people the screen lets in (`L009`), a link followed in a state the screen isn't shown in (`L010`), or a screen nothing opens (`L011`).".into(),
        table: Some(Table {
            head: vec!["From".into(), "Link".into(), "Opens".into(), "When".into(), "Shown with".into(), "Findings".into()],
            rows,
            key: String::new(),
        }),
    })
}

/// Each form (an action that collects something, or one whose operation lacks an input): every
/// input of the operation it calls, and what fills it.
fn forms(an: &Analysis) -> Option<Graph> {
    let mut rows = Vec::new();
    let mut findings = Vec::new();
    let (mut n_forms, mut n_inputs) = (0, 0);
    for v in views::all_views(an) {
        let ItemKind::Iface { name, members, .. } = &an.item(v).kind else { continue };
        let ctx = views::view_context(an, v.file, v);
        for m in members {
            let Member::Fn(f) = m else { continue };
            let Some(form) = views::form(an, v.file, &ctx, f) else { continue };
            if f.params.is_empty() && form.diags.is_empty() {
                continue;
            }
            n_forms += 1;
            for (i, r) in form.rows.iter().enumerate() {
                n_inputs += 1;
                for (code, msg) in &r.findings {
                    findings.push(format!("✗ {}.{}: {} ({code})", name.text, form.name, first_sentence(msg)));
                }
                let (input, filled) = match &r.source {
                    views::Source::Field(n, t) => (format!("`{}: {}`", r.input, r.input_ty), format!("`{n}: {t}`")),
                    views::Source::Page(n) => (format!("`{}: {}`", r.input, r.input_ty), format!("the page's `{n}`")),
                    views::Source::Omitted => (format!("`{}: {}`", r.input, r.input_ty), "left out (optional)".into()),
                    views::Source::Missing => (format!("`{}: {}`", r.input, r.input_ty), "nothing".into()),
                    views::Source::Unused(n, t) => ("(none)".into(), format!("`{n}: {t}`")),
                };
                let bad = !r.findings.is_empty();
                let found: Vec<String> =
                    r.findings.iter().map(|(c, m)| format!("✗ {} ({c})", short_finding(m))).collect();
                rows.push(vec![
                    Cell::plain(if i == 0 { name.text.clone() } else { String::new() }),
                    Cell::plain(if i == 0 { format!("{}() → {}", form.name, form.call) } else { String::new() }),
                    Cell::plain(input),
                    Cell { text: filled, mark: if bad { Mark::Bad } else { Mark::Plain }, note: None },
                    Cell { text: found.join("\n"), mark: if bad { Mark::Bad } else { Mark::Plain }, note: None },
                ]);
            }
        }
    }
    if n_forms == 0 {
        return None;
    }
    let bad = findings.len();
    findings.insert(
        0,
        format!(
            "{n_forms} form{}, {n_inputs} inputs: {}",
            if n_forms == 1 { "" } else { "s" },
            if bad == 0 {
                "every input is filled, with the operation's type and limits".to_string()
            } else {
                format!("{bad} finding{}", if bad == 1 { "" } else { "s" })
            }
        ),
    );
    Some(Graph {
        view: "forms",
        name: "forms".into(),
        title: "Forms: what each one sends".into(),
        source: String::new(),
        groups: Vec::new(),
        nodes: Vec::new(),
        edges: Vec::new(),
        findings,
        caption: "Each form (an action's parameters are what the user fills in) with every input of the operation it calls, and what fills it: a field of the form, or the page it's on. Red is an input nothing fills (`N009`), a field of the wrong type (`T001`), a field that can be left empty for an input that can't (`L012`), a field that fills nothing (`L013`), or a field that accepts values the operation refuses (`L014`).".into(),
        table: Some(Table {
            head: vec!["Screen".into(), "Form".into(), "Input".into(), "Filled by".into(), "Findings".into()],
            rows,
            key: String::new(),
        }),
    })
}

/// A finding's message cut to its claim: before the first `: ` advice, or `, but`.
fn short_finding(m: &str) -> String {
    let s = first_sentence(m);
    let s = s.split(", which it requires").next().unwrap_or(s);
    let s = s.split(": what's entered").next().unwrap_or(s);
    s.to_string()
}

fn collect_atoms(p: &views::Perm, out: &mut Vec<String>) {
    match p {
        views::Perm::Atom(a, _) => {
            if !out.contains(a) {
                out.push(a.clone())
            }
        }
        views::Perm::And(xs) | views::Perm::Or(xs) => xs.iter().for_each(|x| collect_atoms(x, out)),
    }
}

fn first_sentence(s: &str) -> &str {
    let s = s.lines().next().unwrap_or("");
    match s.find(". ") {
        Some(i) => &s[..i],
        None => s.trim_end_matches('.'),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn machine_and_machine_table_match_full_machines_view() {
        let mut an = Analysis::new();
        let f = an.set_file(
            PathBuf::from("/t/m.assay"),
            "package m
enum Status { Draft, Open, Done }
machine Status {
    Draft -> Open
    Open -> Done
}
enum Other { A, B }
machine Other { A -> B }
machine Missing { X -> Y }
record Order { status: Status }
interface Api {
    fn publish(o: Order) -> Order @to(Open)
    fn finish(o: Order) -> Order @to(Done)
}
view Page @entry {
    param order: Order
    fn publish() @calls(Api.publish) @when(order.status == Draft)
    fn finish() @calls(Api.finish) @when(order.status == Open)
}
"
            .into(),
        );
        let status_id = ItemId { file: f, idx: 1 };
        let other_id = ItemId { file: f, idx: 3 };
        let missing_id = ItemId { file: f, idx: 4 };
        let enum_id = ItemId { file: f, idx: 0 };

        let all = build(&an, &["machines"]);
        let g = machine(&an, status_id).expect("Status machine");
        assert_eq!(g.name, "Status");
        assert_eq!(g.title, all[0].title);
        assert_eq!(g.edges.len(), all[0].edges.len());
        let tbl = machine_table(&an, status_id).expect("state x action table");
        assert_eq!(tbl.head, vec!["Action", "Calls", "Draft", "Open", "Done"]);
        assert_eq!(tbl.rows.len(), 2);

        let g2 = machine(&an, other_id).expect("Other machine");
        assert_eq!(g2.name, "Other");
        assert!(machine_table(&an, other_id).is_none());

        assert!(machine(&an, missing_id).is_none());
        assert!(machine(&an, enum_id).is_none());
    }
}
