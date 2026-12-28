//! Data structures for the contract map and their query helpers.

use crate::graph::Mark;
use assay_check::analysis::FileId;
use assay_syntax::Span;
use serde::Serialize;
use std::collections::BTreeSet;

/// What heads the things that are only listed.
pub(super) const QUIET: &str = "No links or promises";
/// What heads the views no steps from a way in lead to.
pub(super) const UNREACHED: &str = "Not reached";

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CKind {
    /// An `interface`.
    Contract,
    /// A contract provided outside the system.
    External,
    Surface,
    Component,
    View,
    /// A `store`, or a `frame` declared on its own.
    Store,
    /// A prototype's intent and its cheap checks.
    Sketch,
    /// Another package that uses something drawn here. In the system map, a subsystem or package.
    Package,
}

impl CKind {
    /// Whether it's drawn as a frame, with its providers inside.
    pub(super) fn frame(self) -> bool {
        matches!(self, CKind::Contract | CKind::External | CKind::Surface)
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct CNode {
    /// `interface Checkout`: stable while the spec is edited. With its package when it's from
    /// another one (`store saleor::db`).
    pub id: String,
    pub label: String,
    pub kind: CKind,
    /// The package it's declared in, when it isn't the one drawn.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub package: Option<String>,
    /// A provider: the contract it's drawn in.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inside: Option<String>,
    /// A component's parameters, a store's kind, a sketch's goal, and any attributes, as written.
    /// For a package, what it is, then the things in it.
    pub note: Vec<String>,
    /// Operations, a view's actions, or a store's tables.
    pub rows: Vec<CRow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub doc: Option<String>,
    pub mark: Mark,
    /// The column it's drawn in, from the left.
    pub col: usize,
    /// Its place among the package's declarations.
    pub order: usize,
    /// Nothing links to it and nothing is promised about it: it's only listed.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub quiet: bool,
    /// A view's fewest steps from a way in. A view without one is only listed, as not reached.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub depth: Option<usize>,
    /// The action that leads to a view by those steps: the view it's drawn beside.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub opened_by: Option<Anchor>,
    /// Its attributes, each as written.
    #[serde(skip)]
    pub attrs: Vec<String>,
    /// The package a `Package` box stands for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stands_for: Option<String>,
    /// Kept in its column though nothing is linked to it: a layer of the system.
    #[serde(skip)]
    pub fixed: bool,
    #[serde(skip)]
    pub file: FileId,
    #[serde(skip)]
    pub span: Span,
}

impl CNode {
    pub(super) fn unreached(&self) -> bool {
        self.kind == CKind::View && self.package.is_none() && self.depth.is_none()
    }
}

/// The kind shown beside a name: `contract`, `postgres store`, and the package if it's another.
pub(super) fn kind_text(n: &CNode) -> String {
    let k = match n.kind {
        CKind::Contract => "contract",
        CKind::External => "external",
        CKind::Surface => "surface",
        CKind::Component => "",
        CKind::View => "view",
        CKind::Store => n.note.first().map(String::as_str).unwrap_or("frame"),
        CKind::Sketch => "sketch",
        CKind::Package => n.note.first().map(String::as_str).unwrap_or("package"),
    };
    match (&n.package, k) {
        (Some(p), "") => format!("from {p}"),
        (Some(p), k) => format!("{k} from {p}"),
        (None, k) => k.to_string(),
    }
}

/// What's written under the name: attributes. A component's parameters go beside it.
pub(super) fn note_lines(n: &CNode) -> &[String] {
    match n.kind {
        CKind::Store | CKind::Package if !n.note.is_empty() => &n.note[1..],
        _ => &n.note,
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct CRow {
    /// The node's id, `/`, and the name.
    pub id: String,
    pub name: String,
    /// `place(customer, lines, idem_key)`, or a table's name.
    pub text: String,
    /// An operation's whole signature, or the `@when` of a view's action.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub doc: Option<String>,
    /// What an operation returns: `Order or CheckoutError`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gives: Option<String>,
    /// The screen a view's action opens.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub opens: Option<String>,
    /// What a view's action calls: `OrderApi.cancel`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub calls: Option<String>,
    /// For a contract listed in its package's box, the operations called, as their rows read.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub ops: Vec<String>,
    /// The transitions of the machine over a column of the table, as written.
    pub machine: Vec<String>,
    /// The machine's name and how many states it has.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub states: Option<String>,
    /// Who else writes the table, from other packages.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub writers: Vec<Writer>,
    pub mark: Mark,
    /// The file it's declared in, when that isn't its box's.
    #[serde(skip)]
    pub file: Option<FileId>,
    #[serde(skip)]
    pub span: Span,
    /// Where else it's described: the machines over the table.
    #[serde(skip)]
    pub also: Vec<assay_check::analysis::ItemId>,
}

impl CRow {
    pub(crate) fn new(node: &str, name: &str, span: Span) -> CRow {
        CRow {
            id: format!("{node}/{name}"),
            name: name.to_string(),
            text: name.to_string(),
            detail: None,
            doc: None,
            gives: None,
            opens: None,
            calls: None,
            ops: Vec::new(),
            machine: Vec::new(),
            states: None,
            writers: Vec::new(),
            mark: Mark::Plain,
            file: None,
            span,
            also: Vec::new(),
        }
    }
}

/// A package that writes a table, and what in it does.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Writer {
    pub package: String,
    pub names: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum LinkKind {
    Calls,
    Writes,
    Reads,
    /// A view's action opens another view.
    Opens,
    /// A component provides a second contract, besides the one it's drawn in.
    Provides,
    /// A promise that ties two things together.
    Check,
    /// A prohibition: `never_uses(A, B)`.
    Never,
    /// One may use the other only through something: `only_via(A, B, via: […])`.
    Via,
}

#[derive(Clone, Debug, Serialize)]
pub struct CLink {
    pub from: String,
    pub to: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from_row: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to_row: Option<String>,
    pub kind: LinkKind,
    /// The operation, the tables or the promise's name.
    pub label: String,
    /// What the label leaves out: a tolerance, or everything a count stands for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Red: in the system map, a use that goes up a layer.
    pub mark: Mark,
    /// In the drawing but not shown until an editor highlights it: its row says where it leads.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub quiet: bool,
    /// The promise it stands for: an index into `promises`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub promise: Option<usize>,
}

impl CLink {
    pub(crate) fn new(from: &str, to: &str, kind: LinkKind, label: impl Into<String>) -> CLink {
        CLink {
            from: from.into(),
            to: to.into(),
            from_row: None,
            to_row: None,
            kind,
            label: label.into(),
            detail: None,
            mark: Mark::Plain,
            quiet: kind == LinkKind::Opens,
            promise: None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PromiseKind {
    Law,
    Invariant,
    Rule,
    Budget,
    Formula,
    /// An entry of a `sketch`.
    Check,
}

impl PromiseKind {
    pub(super) fn word(self) -> &'static str {
        match self {
            PromiseKind::Law => "law",
            PromiseKind::Invariant => "invariant",
            PromiseKind::Rule => "rule",
            PromiseKind::Budget => "budget",
            PromiseKind::Formula => "formula",
            PromiseKind::Check => "check",
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Anchor {
    pub node: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub row: Option<String>,
}

/// One named entry.
#[derive(Clone, Debug, Serialize)]
pub struct Promise {
    pub name: String,
    pub kind: PromiseKind,
    /// The first sentence of its `///` comment, or else its body as written.
    pub says: String,
    /// What it's listed under: its block's conditions as written, or the block.
    pub group: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub under: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tol: Option<String>,
    /// What it's about.
    pub anchors: Vec<Anchor>,
    /// The providers it applies to.
    pub binds: Vec<String>,
    pub mark: Mark,
    #[serde(skip)]
    pub file: FileId,
    #[serde(skip)]
    pub span: Span,
}

impl Promise {
    pub(super) fn anchor(&mut self, a: Anchor) {
        if !self.anchors.contains(&a) {
            self.anchors.push(a);
        }
    }
    pub(super) fn bind(&mut self, id: String) {
        if !self.binds.contains(&id) {
            self.binds.push(id);
        }
    }
}

/// Something the package says that has no box to sit on.
#[derive(Clone, Debug, Serialize)]
pub struct Note {
    /// `open`, `free`, `skip`, `machine`, or the kind of promise.
    pub kind: &'static str,
    pub text: String,
    pub mark: Mark,
    #[serde(skip)]
    pub file: FileId,
    #[serde(skip)]
    pub span: Span,
}

/// A reported finding with its source location.
#[derive(Clone, Debug)]
pub struct Finding {
    pub text: String,
    pub file: FileId,
    pub span: Span,
}

/// The promises on one thing: for a contract, against each of its providers.
#[derive(Clone, Debug, Serialize)]
pub struct PromiseTable {
    pub node: String,
    pub title: String,
    pub providers: Vec<String>,
    /// Indexes into `promises`, in the order they're written.
    pub rows: Vec<usize>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ContractMap {
    /// `contracts`, or `system`: every package at once, with `package` empty.
    pub view: &'static str,
    pub package: String,
    pub nodes: Vec<CNode>,
    pub links: Vec<CLink>,
    pub promises: Vec<Promise>,
    pub tables: Vec<PromiseTable>,
    pub notes: Vec<Note>,
    /// One line per error or warning `assay check` reports in the package.
    pub findings: Vec<String>,
    /// Source locations corresponding to `findings` (same order when populated).
    #[serde(skip)]
    pub finding_spans: Vec<(FileId, Span)>,
    /// The package has syntax errors: what's drawn may be missing what didn't parse.
    pub syntax_errors: usize,
}

impl ContractMap {
    pub(crate) fn empty(view: &'static str, package: &str) -> ContractMap {
        ContractMap {
            view,
            package: package.into(),
            nodes: Vec::new(),
            links: Vec::new(),
            promises: Vec::new(),
            tables: Vec::new(),
            notes: Vec::new(),
            findings: Vec::new(),
            finding_spans: Vec::new(),
            syntax_errors: 0,
        }
    }
    /// The package's name, or that it's the whole system.
    pub fn title(&self) -> &str {
        if self.view == "system" {
            "System"
        } else {
            &self.package
        }
    }
    pub fn node(&self, id: &str) -> Option<&CNode> {
        self.nodes.iter().find(|n| n.id == id)
    }
    /// Nothing to draw: a package of records and types, say.
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty() && self.notes.is_empty()
    }
    /// Findings paired with their source locations.
    pub fn finding_items(&self) -> Vec<Finding> {
        self.findings
            .iter()
            .zip(&self.finding_spans)
            .map(|(text, (file, span))| Finding { text: text.clone(), file: *file, span: *span })
            .collect()
    }
    /// What an id and row are called: `db.orders`, `Payments.charge`.
    pub(super) fn called(&self, id: &str, row: Option<&str>) -> String {
        let label = self.node(id).map(|n| n.label.as_str()).unwrap_or(id);
        match row.and_then(|r| r.rsplit('/').next()) {
            Some(r) => format!("{label}.{r}"),
            None => label.to_string(),
        }
    }
    /// Where a line leads, by name: `OrderApi.cancel`, also when `OrderApi` is a row of its
    /// package's box.
    pub(super) fn target(&self, l: &CLink) -> String {
        match &l.to_row {
            Some(r) if self.node(&l.to).is_some_and(|n| n.kind == CKind::Package) => {
                let contract = r.rsplit('/').next().unwrap_or(r);
                if l.label.is_empty() {
                    contract.to_string()
                } else {
                    format!("{contract}.{}", l.label)
                }
            }
            r => self.called(&l.to, r.as_deref()),
        }
    }
    /// Views that no steps from a way in lead to.
    pub(super) fn unreached(&self) -> impl Iterator<Item = &CNode> {
        self.nodes.iter().filter(|n| n.unreached())
    }
    /// Which line leads to a view first: the views one screen opens are in the order of its
    /// actions, wherever they're declared.
    pub(super) fn way_in(&self, n: &CNode) -> Option<usize> {
        let a = n.opened_by.as_ref()?;
        self.links
            .iter()
            .position(|l| l.kind == LinkKind::Opens && l.to == n.id && l.from == a.node && l.from_row == a.row)
    }
    /// The views as a tree: each after the one it's drawn beside, in the order of its actions.
    pub(super) fn tree(&self) -> Vec<&CNode> {
        fn walk<'a>(m: &'a ContractMap, at: Option<&str>, out: &mut Vec<&'a CNode>) {
            let mut under: Vec<&CNode> = m
                .nodes
                .iter()
                .filter(|n| n.depth.is_some() && n.opened_by.as_ref().map(|a| a.node.as_str()) == at)
                .collect();
            under.sort_by_key(|n| m.way_in(n));
            for n in under {
                out.push(n);
                walk(m, Some(&n.id), out);
            }
        }
        let mut out = Vec::new();
        walk(self, None, &mut out);
        out
    }
    /// The components drawn in a contract.
    pub(super) fn inside(&self, contract: &str) -> impl Iterator<Item = &CNode> {
        let contract = contract.to_string();
        self.nodes.iter().filter(move |n| n.inside.as_ref() == Some(&contract))
    }
    /// `also written by app::stock`: who else writes a table. With `names`, what there does.
    pub(super) fn written(&self, n: &CNode, r: &CRow, names: bool) -> Option<String> {
        if r.writers.is_empty() {
            return None;
        }
        let here = self.links.iter().any(|l| {
            let own = |t: &str| t.split('.').next() == Some(r.name.as_str());
            l.kind == LinkKind::Writes
                && l.to == n.id
                && self.node(&l.from).is_some_and(|f| f.kind != CKind::Package)
                && (l.to_row.as_ref() == Some(&r.id) || l.label.split(", ").any(own))
        });
        let who: Vec<String> = r
            .writers
            .iter()
            .map(|w| {
                if names && !w.names.is_empty() {
                    format!("{} ({})", w.package, w.names.join(", "))
                } else {
                    w.package.clone()
                }
            })
            .collect();
        Some(format!("{} by {}", if here { "also written" } else { "written" }, who.join(", ")))
    }
    /// Where a promise about `on` is drawn: on the one provider it binds, when there are others.
    pub(super) fn seat<'a>(&'a self, p: &'a Promise, on: &'a str) -> &'a str {
        match p.binds.as_slice() {
            [b] if self.node(b).is_some_and(|n| n.inside.as_deref() == Some(on))
                && self.inside(on).nth(1).is_some() =>
            {
                b
            }
            _ => on,
        }
    }
    /// Whether some of a contract's providers aren't bound by a promise drawn on it.
    pub(super) fn partial(&self, p: &Promise, on: &str) -> bool {
        !p.binds.is_empty() && self.inside(on).any(|n| !p.binds.contains(&n.id))
    }
    /// Promises drawn as lines rather than chips. Computed once per render pass.
    pub(super) fn lined_promises(&self) -> BTreeSet<usize> {
        self.links
            .iter()
            .filter(|l| {
                matches!(l.kind, LinkKind::Never | LinkKind::Via) || (l.kind == LinkKind::Check && l.from_row.is_some())
            })
            .filter_map(|l| l.promise)
            .collect()
    }
    /// The promises drawn as chips on a node (or one of its rows), using a precomputed `lined` set.
    pub(super) fn chips_with(&self, lined: &BTreeSet<usize>, node: &str, row: Option<&str>) -> Vec<usize> {
        let store = self.node(node).is_some_and(|n| n.kind == CKind::Store);
        let here = |p: &Promise| {
            p.anchors.iter().any(|a| {
                if store {
                    a.node == node && a.row.as_deref() == row
                } else {
                    self.seat(p, &a.node) == node
                }
            })
        };
        (0..self.promises.len()).filter(|i| !lined.contains(i) && here(&self.promises[*i])).collect()
    }
}
