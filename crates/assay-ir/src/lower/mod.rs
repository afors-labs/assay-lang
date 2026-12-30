//! From the checked syntax tree to the IR.

mod check;
mod defs;
mod expr;
mod rel;

use crate::*;
use assay_check::analysis::{Analysis, FileId, ItemId};
use assay_check::typeck::{self, Types};
use assay_syntax::ast;
use std::collections::{BTreeMap, HashSet, VecDeque};

pub(super) const INTS: &[&str] = &["i32", "i64", "u32", "u64"];

/// Lowers the checks of `files` (all in `an`), with the definitions they use.
pub fn lower(an: &Analysis, files: &[FileId]) -> Module {
    lower_with(an, files, false)
}

/// Like [`lower`], with every record, enum, type, interface, external, component and sketch
/// that `files` declare, used or not: what conformance compares with the code.
pub fn lower_all(an: &Analysis, files: &[FileId]) -> Module {
    lower_with(an, files, true)
}

/// The surfaces that `files` declare, each with the operations its body writes. `lower_all`
/// leaves them out (their members come from the code, so conformance has nothing to compare);
/// `assay diff` compares the part the spec declares.
pub fn lower_surfaces(an: &Analysis, files: &[FileId]) -> Vec<IfaceDef> {
    let mut need = Need::default();
    let mut notes = Vec::new();
    let mut out = Vec::new();
    for &f in files {
        let package = &an.file(f).package;
        for (idx, item) in an.file(f).parse.file.items.iter().enumerate() {
            if let ast::ItemKind::Iface { kind: ast::IfaceKind::Surface, name, .. } = &item.kind {
                let id = ItemId { file: f, idx: idx as u32 };
                let q = if package.is_empty() { name.text.clone() } else { format!("{package}::{}", name.text) };
                out.push(Lw::new(an, f, &mut need, &mut notes, false).iface_def(id, &q));
            }
        }
    }
    out
}

fn lower_with(an: &Analysis, files: &[FileId], all: bool) -> Module {
    let mut need = Need::default();
    if all {
        for &f in files {
            let package = &an.file(f).package;
            for (idx, item) in an.file(f).parse.file.items.iter().enumerate() {
                let id = ItemId { file: f, idx: idx as u32 };
                let name = item.kind.name().map(|n| n.text.clone()).unwrap_or_else(|| "sketch".into());
                let q = if package.is_empty() { name } else { format!("{package}::{name}") };
                match &item.kind {
                    // An alias is its target in the code; only an opaque `type X` is an item of its own.
                    ast::ItemKind::Record { .. }
                    | ast::ItemKind::Enum { .. }
                    | ast::ItemKind::Type { ty: None, .. } => need.need_type(q, id),
                    ast::ItemKind::Iface {
                        kind: ast::IfaceKind::Interface | ast::IfaceKind::External | ast::IfaceKind::Component,
                        ..
                    }
                    | ast::ItemKind::Sketch { .. } => need.need_iface(q, id),
                    // A store's frames have row types in the code, whether or not a check reads them.
                    ast::ItemKind::Store { .. } => {
                        need.stores.insert(q, id);
                    }
                    _ => {}
                }
            }
        }
    }
    let mut checks = Vec::new();
    let mut notes = Vec::new();
    for &f in files {
        let mut lw = Lw::new(an, f, &mut need, &mut notes, true);
        lw.file_checks(&mut checks);
    }
    // The stores the checks read: their tables, machines, and the components that write them.
    let mut stores = Vec::new();
    let mut machines = Vec::new();
    for (q, id) in need.stores.clone() {
        let mut lw = Lw::new(an, id.file, &mut need, &mut notes, false);
        stores.push(lw.store_def(id, &q));
        machines.extend(lw.machines_on(id, &q));
        lw.writers_of(id);
    }
    // Definitions, drained via FIFO worklists until lowering them needs no more.
    let mut types: BTreeMap<String, TypeDef> = BTreeMap::new();
    let mut ifaces: BTreeMap<String, IfaceDef> = BTreeMap::new();
    while !need.types_queue.is_empty() || !need.ifaces_queue.is_empty() {
        while let Some((name, id)) = need.types_queue.pop_front() {
            let d = Lw::new(an, id.file, &mut need, &mut notes, false).type_def(id, &name);
            types.insert(name, d);
        }
        while let Some((name, id)) = need.ifaces_queue.pop_front() {
            let d = Lw::new(an, id.file, &mut need, &mut notes, false).iface_def(id, &name);
            ifaces.insert(name, d);
        }
    }
    Module {
        checks,
        types: types.into_values().collect(),
        ifaces: ifaces.into_values().collect(),
        stores,
        machines,
        notes,
    }
}

/// Definitions the lowered checks refer to, by qualified name.
#[derive(Default)]
pub(super) struct Need {
    types_seen: HashSet<String>,
    types_queue: VecDeque<(String, ItemId)>,
    ifaces_seen: HashSet<String>,
    ifaces_queue: VecDeque<(String, ItemId)>,
    pub(super) stores: BTreeMap<String, ItemId>,
}

impl Need {
    pub(super) fn need_type(&mut self, q: String, id: ItemId) {
        if self.types_seen.insert(q.clone()) {
            self.types_queue.push_back((q, id));
        }
    }

    pub(super) fn need_iface(&mut self, q: String, id: ItemId) {
        if self.ifaces_seen.insert(q.clone()) {
            self.ifaces_queue.push_back((q, id));
        }
    }
}

/// What a local name stands for.
#[derive(Clone)]
pub(super) enum Loc {
    Var,
    Param,
    /// An operation in scope by its bare name: a formula's, or a sketch's function.
    Op {
        on: Option<Expr>,
        owner: ItemId,
    },
}

#[derive(Clone, Default)]
pub(super) struct Cx {
    pub(super) locals: Vec<(String, Loc)>,
    /// Lowered `let` values, for inlining into the relational forms.
    pub(super) lets: Vec<(String, Expr)>,
    /// Generated binders: the inputs a relational form may vary and `where` may bound.
    pub(super) gens: Vec<String>,
    /// The current row's name inside `where` filters, innermost last.
    pub(super) rows: Vec<String>,
    /// Whether the clause has a tolerance (comparisons of non-integers use it).
    pub(super) tol: bool,
}

impl Cx {
    pub(super) fn local(&self, name: &str) -> Option<&Loc> {
        self.locals.iter().rev().find(|(n, _)| n == name).map(|(_, l)| l)
    }

    pub(super) fn bind(&mut self, name: &str) {
        self.locals.push((name.to_string(), Loc::Var));
    }
}

pub(super) struct Lw<'a, 'n> {
    pub(super) an: &'a Analysis,
    pub(super) file: FileId,
    pub(super) types: Types,
    pub(super) need: &'n mut Need,
    pub(super) notes: &'n mut Vec<String>,
}

impl<'a, 'n> Lw<'a, 'n> {
    pub(super) fn new(
        an: &'a Analysis,
        file: FileId,
        need: &'n mut Need,
        notes: &'n mut Vec<String>,
        infer: bool,
    ) -> Self {
        let types = if infer { typeck::infer(an, file) } else { Types::default() };
        Lw { an, file, types, need, notes }
    }

    pub(super) fn package(&self, f: FileId) -> String {
        self.an.file(f).package.clone()
    }

    /// `package::Name`.
    pub(super) fn qname(&self, id: ItemId) -> String {
        let n = self.an.item(id).kind.name().map(|n| n.text.clone()).unwrap_or_else(|| "sketch".into());
        let p = self.package(id.file);
        if p.is_empty() {
            n
        } else {
            format!("{p}::{n}")
        }
    }

    pub(super) fn origin(&self, offset: u32) -> Origin {
        let fd = self.an.file(self.file);
        Origin {
            package: fd.package.clone(),
            file: fd.path.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default(),
            line: fd.human(offset as usize).0,
        }
    }

    pub(super) fn src(&self, span: assay_syntax::Span) -> String {
        self.an.file(self.file).text.get(span.range()).unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" ")
    }

    pub(super) fn note(&mut self, msg: String) {
        if !self.notes.contains(&msg) {
            self.notes.push(msg);
        }
    }
}
