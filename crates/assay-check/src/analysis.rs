//! The workspace: files, packages, name resolution, and the types of expressions.
//!
//! Types here serve the editor: they answer "what can follow this `.`?" and "what is this
//! name?". They are deliberately forgiving: anything that can't be worked out is `Unknown`,
//! and nothing is reported for it.

use crate::line_index::{LineIndex, Pos};
use assay_syntax::ast::*;
use assay_syntax::{Parse, Span};
use std::collections::{hash_map::Entry, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::OnceLock;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub struct FileId(pub u32);

pub struct FileData {
    pub path: PathBuf,
    pub text: String,
    pub parse: Parse,
    pub lines: LineIndex,
    pub package: String,
}

impl FileData {
    pub fn pos(&self, offset: usize) -> Pos {
        self.lines.pos(&self.text, offset)
    }

    pub fn offset(&self, pos: Pos) -> usize {
        self.lines.offset(&self.text, pos)
    }

    pub fn human(&self, offset: usize) -> (usize, usize) {
        self.lines.human(&self.text, offset)
    }

    pub fn line_text(&self, line: usize) -> &str {
        self.lines.line_text(&self.text, line)
    }
}

/// An item anywhere in the workspace.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct ItemId {
    pub file: FileId,
    pub idx: u32,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FrameRef {
    /// A top-level `frame` item.
    Item(ItemId),
    /// Frame `i` of a store.
    InStore(ItemId, u32),
}

#[derive(Clone, PartialEq, Debug)]
pub enum Ty {
    Unknown,
    Prim(String),
    Record(ItemId),
    Enum(ItemId),
    /// The enum itself, as in `Right::`.
    EnumType(ItemId),
    /// An interface, external, component or surface, used as a value.
    Iface(ItemId),
    Store(ItemId),
    /// One row of a frame.
    Row(FrameRef),
    List(Box<Ty>),
    Set(Box<Ty>),
    Map(Box<Ty>, Box<Ty>),
    Option(Box<Ty>),
    Result(Box<Ty>, Box<Ty>),
    Tuple(Vec<Ty>),
    /// An operation not yet called. As a collection, its recorded calls.
    Op {
        owner: ItemId,
        name: String,
    },
    /// One recorded call of an operation.
    CallRecord {
        owner: ItemId,
        name: String,
    },
    StdFn(String),
    Package(String),
    Subsystem(ItemId),
    Machine(ItemId),
    /// Something the binding extracts from code: members can't be listed yet.
    Extracted(String),
    /// A type declared without a definition (`type PaymentInput`): it has no members.
    Opaque(ItemId),
}

#[derive(Clone, Debug)]
pub enum Sym {
    Item(ItemId),
    Frame(FrameRef),
    Variant {
        item: ItemId,
        idx: u32,
    },
    /// A name listed in a subsystem that resolves to nothing else (an undeclared member).
    CodeUnit {
        item: ItemId,
        idx: u32,
    },
    Package(String),
    Std(String),
    BuiltinType(String),
    Local(Local),
}

#[derive(Clone, Debug, PartialEq)]
pub enum LocalKind {
    /// `x: T` in a `laws` head: generated values.
    GenBinder,
    /// `x in C` in a `laws` head: existing data.
    DataBinder,
    Let,
    Quantifier,
    /// A name a pattern binds: on the left of `=>`.
    Pattern,
    /// A name an entry's `given x is Pattern` binds: in scope for the whole entry, the
    /// property before the `given` included.
    Given,
    /// A component parameter inside a `formula`.
    Param,
    /// An operation in scope: a sketch `fn`, or the operation of a `formula`.
    Op,
}

#[derive(Clone, Debug)]
pub struct Local {
    pub name: String,
    pub ty: Ty,
    pub kind: LocalKind,
    pub def: Span,
    pub file: FileId,
}

/// What can follow a `.` (or `::`).
#[derive(Clone, Debug)]
pub struct MemberInfo {
    pub name: String,
    pub ty: Ty,
    pub kind: &'static str,
    pub doc: Option<String>,
    pub def: Option<(FileId, Span)>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ctx {
    Expr,
    /// In an `effects` list, or the scope argument of a rule.
    Effect,
}

pub struct Members {
    pub list: Vec<MemberInfo>,
    /// Members may exist that the spec doesn't declare (a surface, or a record or frame with `..`).
    pub open: bool,
    /// Declared with `..`: a draft whose undeclared members are allowed but worth noting.
    pub partial: bool,
    /// Why the list may be incomplete, to show the user.
    pub note: Option<String>,
}

#[derive(Default)]
struct FileIndex {
    /// Items visible in this file (own package + imports), in declaration/import order.
    visible: Vec<ItemId>,
    /// Pre-resolved visible items, store frames, and machines (checked before builtins/std).
    primary: HashMap<String, Sym>,
    /// Packages imported by `use a::b` (last segment -> full package path).
    imported_pkgs: HashMap<String, String>,
    /// Pre-resolved subsystem code units and visible enum variants (`None` = ambiguous variant).
    fallback: HashMap<String, Option<Sym>>,
}

#[derive(Default)]
pub struct Analysis {
    pub files: Vec<Option<FileData>>,
    free: Vec<u32>,
    by_path: HashMap<PathBuf, FileId>,
    /// Package name → items declared in it, across files.
    packages: HashMap<String, Vec<ItemId>>,
    /// Package name → item name → items with that name in declaration order.
    pkg_items_by_name: HashMap<String, HashMap<String, Vec<ItemId>>>,
    /// Every package path and every `::`-delimited prefix of a package path.
    pkg_prefixes: HashSet<String>,
    /// Root package segment → variant name → unique `(enum ItemId, variant idx)` or `None` if ambiguous.
    root_variants: HashMap<String, HashMap<String, Option<(ItemId, u32)>>>,
    /// Per-file precomputed symbol lookup tables.
    file_index: Vec<Option<FileIndex>>,
    /// Lazily computed type/unit/diagnostic cache per file, invalidated on every `reindex()`.
    types_cache: Vec<OnceLock<crate::typeck::Types>>,
    /// Lazily computed workspace-wide view navigation index, invalidated on every `reindex()`.
    views_cache: OnceLock<crate::views::ViewIndex>,
}

const PRIMS: &[&str] =
    &["bool", "i32", "i64", "u32", "u64", "f64", "decimal", "string", "bytes", "id", "date", "timestamp", "duration"];

impl Analysis {
    pub fn new() -> Self {
        Self::default()
    }

    fn insert_file_raw(&mut self, path: PathBuf, text: String) -> FileId {
        let parse = assay_syntax::parse(&text);
        let package = parse.file.package.as_ref().map(|p| p.text()).unwrap_or_default();
        let lines = LineIndex::new(&text);
        let data = FileData { path: path.clone(), text, parse, lines, package };
        match self.by_path.get(&path) {
            Some(&id) => {
                self.files[id.0 as usize] = Some(data);
                id
            }
            None => {
                let id = if let Some(slot) = self.free.pop() {
                    self.files[slot as usize] = Some(data);
                    FileId(slot)
                } else {
                    let id = FileId(self.files.len() as u32);
                    self.files.push(Some(data));
                    id
                };
                self.by_path.insert(path, id);
                id
            }
        }
    }

    pub fn set_file(&mut self, path: PathBuf, text: String) -> FileId {
        let id = self.insert_file_raw(path, text);
        self.reindex();
        id
    }

    /// Inserts or updates a batch of files and reindexes once at the end.
    pub fn set_files(&mut self, files: impl IntoIterator<Item = (PathBuf, String)>) -> Vec<FileId> {
        let ids: Vec<FileId> = files.into_iter().map(|(path, text)| self.insert_file_raw(path, text)).collect();
        if !ids.is_empty() {
            self.reindex();
        }
        ids
    }

    pub fn remove_file(&mut self, path: &std::path::Path) {
        if let Some(id) = self.by_path.remove(path) {
            self.files[id.0 as usize] = None;
            self.free.push(id.0);
            self.reindex();
        }
    }

    pub fn file_id(&self, path: &std::path::Path) -> Option<FileId> {
        self.by_path.get(path).copied()
    }

    pub fn file(&self, id: FileId) -> &FileData {
        self.files[id.0 as usize].as_ref().expect("live file")
    }

    pub fn file_ids(&self) -> Vec<FileId> {
        (0..self.files.len()).filter(|i| self.files[*i].is_some()).map(|i| FileId(i as u32)).collect()
    }

    /// Cached types, units, and type-check diagnostics for `file`.
    pub fn types(&self, file: FileId) -> &crate::typeck::Types {
        self.types_cache[file.0 as usize].get_or_init(|| crate::typeck::infer_all(self, file))
    }

    pub(crate) fn view_index(&self) -> &crate::views::ViewIndex {
        self.views_cache.get_or_init(|| crate::views::ViewIndex::build(self))
    }

    fn reindex(&mut self) {
        self.packages.clear();
        self.pkg_items_by_name.clear();
        self.pkg_prefixes.clear();
        self.root_variants.clear();
        self.types_cache.clear();
        self.types_cache.resize_with(self.files.len(), OnceLock::new);
        self.views_cache = OnceLock::new();

        let live = self.file_ids();
        for &fid in &live {
            let f = self.files[fid.0 as usize].as_ref().expect("live file");
            let pkg = f.package.clone();
            let items = &f.parse.file.items;
            let entry = self.packages.entry(pkg.clone()).or_default();
            let by_name = self.pkg_items_by_name.entry(pkg).or_default();
            for (i, item) in items.iter().enumerate() {
                let id = ItemId { file: fid, idx: i as u32 };
                entry.push(id);
                if let Some(name) = item.kind.name() {
                    by_name.entry(name.text.clone()).or_default().push(id);
                }
            }
        }

        for pkg in self.packages.keys() {
            self.pkg_prefixes.insert(pkg.clone());
            for (i, _) in pkg.match_indices("::") {
                self.pkg_prefixes.insert(pkg[..i].to_string());
            }
        }

        for (pkg, ids) in &self.packages {
            let root = pkg.split("::").next().unwrap_or("");
            let rmap = self.root_variants.entry(root.to_string()).or_default();
            for &id in ids {
                let item =
                    &self.files[id.file.0 as usize].as_ref().expect("live file").parse.file.items[id.idx as usize];
                if let ItemKind::Enum { variants, .. } = &item.kind {
                    for (i, v) in variants.iter().enumerate() {
                        if variants[..i].iter().any(|u| u.name.text == v.name.text) {
                            continue;
                        }
                        match rmap.entry(v.name.text.clone()) {
                            Entry::Vacant(e) => {
                                e.insert(Some((id, i as u32)));
                            }
                            Entry::Occupied(mut e) => {
                                e.insert(None);
                            }
                        }
                    }
                }
            }
        }

        let mut file_index: Vec<Option<FileIndex>> = (0..self.files.len()).map(|_| None).collect();
        for &fid in &live {
            let f = self.file(fid);
            let mut visible: Vec<ItemId> = self.package_items(&f.package).to_vec();
            let mut imported_pkgs: HashMap<String, String> = HashMap::new();
            for u in &f.parse.file.uses {
                let segs: Vec<&str> = u.path.iter().map(|n| n.text.as_str()).collect();
                if u.glob {
                    visible.extend_from_slice(self.package_items(&segs.join("::")));
                } else {
                    if segs.len() >= 2 {
                        let pkg = segs[..segs.len() - 1].join("::");
                        let last = segs[segs.len() - 1];
                        if let Some(ids) = self.pkg_items_by_name.get(&pkg).and_then(|m| m.get(last)) {
                            visible.extend_from_slice(ids);
                        }
                    }
                    if let Some(&last) = segs.last() {
                        let full = segs.join("::");
                        if self.packages.contains_key(&full) {
                            imported_pkgs.entry(last.to_string()).or_insert(full);
                        }
                    }
                }
            }

            // Machines share their enum's name, so prefer every other kind and store frames.
            let mut primary: HashMap<String, Sym> = HashMap::new();
            let mut machines: HashMap<String, ItemId> = HashMap::new();
            for &id in &visible {
                let item = self.item(id);
                if let Some(n) = item.kind.name() {
                    if let ItemKind::Machine { .. } = item.kind {
                        machines.insert(n.text.clone(), id);
                    } else {
                        let sym = match item.kind {
                            ItemKind::Frame(_) => Sym::Frame(FrameRef::Item(id)),
                            _ => Sym::Item(id),
                        };
                        primary.entry(n.text.clone()).or_insert(sym);
                    }
                }
            }
            for &id in &visible {
                if let ItemKind::Store { frames, .. } = &self.item(id).kind {
                    for (i, fr) in frames.iter().enumerate() {
                        primary.entry(fr.name.text.clone()).or_insert(Sym::Frame(FrameRef::InStore(id, i as u32)));
                    }
                }
            }
            for (name, id) in machines {
                primary.entry(name).or_insert(Sym::Item(id));
            }

            let mut fallback: HashMap<String, Option<Sym>> = HashMap::new();
            for &id in &visible {
                if let ItemKind::Subsystem { members, .. } = &self.item(id).kind {
                    for (i, m) in members.iter().enumerate() {
                        if m.segs.len() == 1 {
                            fallback
                                .entry(m.segs[0].text.clone())
                                .or_insert(Some(Sym::CodeUnit { item: id, idx: i as u32 }));
                        }
                    }
                }
            }
            let mut visible_variants: HashMap<String, Option<(ItemId, u32)>> = HashMap::new();
            for &id in &visible {
                if let ItemKind::Enum { variants, .. } = &self.item(id).kind {
                    for (i, v) in variants.iter().enumerate() {
                        if variants[..i].iter().any(|u| u.name.text == v.name.text) {
                            continue;
                        }
                        match visible_variants.entry(v.name.text.clone()) {
                            Entry::Vacant(e) => {
                                e.insert(Some((id, i as u32)));
                            }
                            Entry::Occupied(mut e) => {
                                e.insert(None);
                            }
                        }
                    }
                }
            }
            for (vname, val) in visible_variants {
                fallback.entry(vname).or_insert_with(|| val.map(|(item, idx)| Sym::Variant { item, idx }));
            }

            file_index[fid.0 as usize] = Some(FileIndex { visible, primary, imported_pkgs, fallback });
        }
        self.file_index = file_index;
    }

    pub fn item(&self, id: ItemId) -> &Item {
        &self.file(id.file).parse.file.items[id.idx as usize]
    }

    pub fn packages(&self) -> impl Iterator<Item = &String> {
        self.packages.keys()
    }

    /// Whether a `use` path names something: a package, or an item of a package.
    pub fn use_resolves(&self, u: &Use) -> bool {
        let segs: Vec<&str> = u.path.iter().map(|n| n.text.as_str()).collect();
        let full = segs.join("::");
        if segs.first() == Some(&"std") || self.packages.contains_key(&full) {
            return true;
        }
        if u.glob || segs.len() < 2 {
            return false;
        }
        let pkg = segs[..segs.len() - 1].join("::");
        self.pkg_items_by_name.get(&pkg).is_some_and(|m| m.contains_key(segs[segs.len() - 1]))
    }

    pub fn package_items(&self, pkg: &str) -> &[ItemId] {
        self.packages.get(pkg).map(|v| v.as_slice()).unwrap_or(&[])
    }

    /// Items visible in a file: its own package, then imports (as a precomputed slice).
    pub fn visible_items_slice(&self, file: FileId) -> &[ItemId] {
        self.file_index[file.0 as usize].as_ref().map(|idx| idx.visible.as_slice()).unwrap_or(&[])
    }

    /// Items visible in a file: its own package, then imports.
    pub fn visible_items(&self, file: FileId) -> Vec<ItemId> {
        self.visible_items_slice(file).to_vec()
    }

    // ------------------------------------------------------------ name resolution

    /// Resolves a single name at package level (not locals).
    pub fn resolve_name(&self, file: FileId, name: &str) -> Option<Sym> {
        let idx = self.file_index[file.0 as usize].as_ref().expect("live file");
        if let Some(sym) = idx.primary.get(name) {
            return Some(sym.clone());
        }
        if PRIMS.contains(&name) || crate::vocab::vocab().builtin_type(name).is_some() {
            return Some(Sym::BuiltinType(name.to_string()));
        }
        if crate::vocab::vocab().std(name).is_some() {
            return Some(Sym::Std(name.to_string()));
        }
        if let Some(pkg) = idx.imported_pkgs.get(name) {
            return Some(Sym::Package(pkg.clone()));
        }
        if self.pkg_prefixes.contains(name) {
            return Some(Sym::Package(name.to_string()));
        }
        if let Some(res) = idx.fallback.get(name) {
            return res.clone();
        }
        // Variants are inferred from the expected type, which may come from another package
        // of the same project (an operation's error type). Accept a variant declared once
        // anywhere in the project (packages sharing the first path segment).
        let root = self.file(file).package.split("::").next().unwrap_or("");
        self.root_variants
            .get(root)
            .and_then(|m| m.get(name))
            .and_then(|v| v.map(|(item, i)| Sym::Variant { item, idx: i }))
    }

    /// Every name `resolve_name` finds in a file without a project-wide search: items, frames,
    /// machines, variants, imported packages, and built-in types and std names.
    pub fn visible_names(&self, file: FileId) -> Vec<&str> {
        let Some(idx) = self.file_index[file.0 as usize].as_ref() else { return Vec::new() };
        let v = crate::vocab::vocab();
        let mut out: Vec<&str> = idx.primary.keys().map(String::as_str).collect();
        out.extend(idx.fallback.keys().map(String::as_str));
        out.extend(idx.imported_pkgs.keys().map(String::as_str));
        out.extend(PRIMS.iter().copied());
        out.extend(v.types.iter().map(|e| e.name.as_str()));
        out.extend(v.std.iter().map(|e| e.name.as_str()));
        // Sorted, so a tie in `suggest::closest` goes the same way every time.
        out.sort_unstable();
        out.dedup();
        out
    }

    pub fn resolve_path(&self, file: FileId, path: &Path) -> Option<Sym> {
        let segs: Vec<&str> = path.segs.iter().map(|s| s.text.as_str()).collect();
        self.resolve_segs(file, &segs)
    }

    pub fn resolve_segs(&self, file: FileId, segs: &[&str]) -> Option<Sym> {
        if segs.len() == 1 {
            return self.resolve_name(file, segs[0]);
        }
        // `Enum::Variant`.
        let head = &segs[..segs.len() - 1];
        let last = segs[segs.len() - 1];
        if let Some(Sym::Item(id)) = self.resolve_segs(file, head) {
            if let ItemKind::Enum { variants, .. } = &self.item(id).kind {
                return variants
                    .iter()
                    .position(|v| v.name.text == last)
                    .map(|i| Sym::Variant { item: id, idx: i as u32 });
            }
            return None;
        }
        // `pkg::Item` or `pkg::sub`.
        let mut pkg = head.join("::");
        if let Some(Sym::Package(p)) = self.resolve_segs(file, &head[..1]) {
            let mut parts = vec![p];
            parts.extend(head[1..].iter().map(|s| s.to_string()));
            pkg = parts.join("::");
        }
        if let Some(&id) = self.pkg_items_by_name.get(&pkg).and_then(|m| m.get(last)).and_then(|ids| ids.first()) {
            return Some(match self.item(id).kind {
                ItemKind::Frame(_) => Sym::Frame(FrameRef::Item(id)),
                _ => Sym::Item(id),
            });
        }
        let sub = format!("{pkg}::{last}");
        if self.pkg_prefixes.contains(&sub) {
            return Some(Sym::Package(sub));
        }
        None
    }

    // ------------------------------------------------------------ types

    pub fn resolve_type(&self, file: FileId, t: &TypeExpr) -> Ty {
        self.resolve_type_depth(file, t, 0)
    }

    fn resolve_type_depth(&self, file: FileId, t: &TypeExpr, depth: u32) -> Ty {
        if depth > 16 {
            return Ty::Unknown;
        }
        match &t.base {
            TypeRef::Tuple(xs) => Ty::Tuple(xs.iter().map(|x| self.resolve_type_depth(file, x, depth + 1)).collect()),
            TypeRef::Path { path, args } => {
                let arg =
                    |i: usize| args.get(i).map(|a| self.resolve_type_depth(file, a, depth + 1)).unwrap_or(Ty::Unknown);
                if path.segs.len() == 1 {
                    let n = path.segs[0].text.as_str();
                    match n {
                        "List" => return Ty::List(Box::new(arg(0))),
                        "Set" => return Ty::Set(Box::new(arg(0))),
                        "Map" => return Ty::Map(Box::new(arg(0)), Box::new(arg(1))),
                        "Option" => return Ty::Option(Box::new(arg(0))),
                        "Result" => return Ty::Result(Box::new(arg(0)), Box::new(arg(1))),
                        _ if PRIMS.contains(&n) => return Ty::Prim(n.to_string()),
                        _ => {}
                    }
                }
                match self.resolve_path(file, path) {
                    Some(Sym::Item(id)) => self.item_value_ty(id, depth),
                    Some(Sym::Frame(f)) => Ty::Row(f),
                    _ => Ty::Unknown,
                }
            }
        }
    }

    /// The type an item has when named in a type position.
    fn item_value_ty(&self, id: ItemId, depth: u32) -> Ty {
        match &self.item(id).kind {
            ItemKind::Record { .. } => Ty::Record(id),
            ItemKind::Enum { .. } => Ty::Enum(id),
            ItemKind::Type { ty: Some(ty), .. } => self.resolve_type_depth(id.file, ty, depth + 1),
            ItemKind::Type { ty: None, .. } => Ty::Opaque(id),
            ItemKind::Iface { .. } => Ty::Iface(id),
            ItemKind::Store { .. } => Ty::Store(id),
            ItemKind::Frame(_) => Ty::Row(FrameRef::Item(id)),
            _ => Ty::Unknown,
        }
    }

    /// The type of a name used in an expression, from its symbol.
    pub fn sym_ty(&self, sym: &Sym) -> Ty {
        match sym {
            Sym::Local(l) => l.ty.clone(),
            Sym::Item(id) => match &self.item(*id).kind {
                ItemKind::Enum { .. } => Ty::EnumType(*id),
                ItemKind::Iface { .. } => Ty::Iface(*id),
                ItemKind::Store { .. } => Ty::Store(*id),
                ItemKind::Subsystem { .. } => Ty::Subsystem(*id),
                ItemKind::Machine { .. } => Ty::Machine(*id),
                ItemKind::Record { .. } => Ty::Record(*id),
                ItemKind::Type { ty: Some(ty), .. } => self.resolve_type(id.file, ty),
                ItemKind::Type { ty: None, .. } => Ty::Opaque(*id),
                _ => Ty::Unknown,
            },
            Sym::Frame(f) => Ty::Row(*f),
            Sym::Variant { item, .. } => Ty::Enum(*item),
            Sym::CodeUnit { .. } => Ty::Extracted("code unit".into()),
            Sym::Package(p) => Ty::Package(p.clone()),
            Sym::Std(n) => Ty::StdFn(n.clone()),
            Sym::BuiltinType(n) => Ty::Prim(n.clone()),
        }
    }

    pub fn frame(&self, f: FrameRef) -> Option<&Frame> {
        match f {
            FrameRef::Item(id) => match &self.item(id).kind {
                ItemKind::Frame(fr) => Some(fr),
                _ => None,
            },
            FrameRef::InStore(id, i) => match &self.item(id).kind {
                ItemKind::Store { frames, .. } => frames.get(i as usize),
                _ => None,
            },
        }
    }

    fn frame_file(f: FrameRef) -> FileId {
        match f {
            FrameRef::Item(id) | FrameRef::InStore(id, _) => id.file,
        }
    }

    /// All operations of an interface-like item, including those of provided interfaces.
    pub fn ops(&self, id: ItemId) -> Vec<(ItemId, &FnSig)> {
        let mut out = Vec::new();
        self.collect_ops(id, &mut out, 0);
        out
    }

    fn collect_ops<'a>(&'a self, id: ItemId, out: &mut Vec<(ItemId, &'a FnSig)>, depth: u32) {
        if depth > 8 {
            return;
        }
        match &self.item(id).kind {
            ItemKind::Iface { members, .. } => {
                for m in members {
                    match m {
                        Member::Fn(f) if !out.iter().any(|(_, g)| g.name.text == f.name.text) => out.push((id, f)),
                        Member::Provides(ps) => {
                            for p in ps {
                                if let Some(Sym::Item(i)) = self.resolve_path(id.file, p) {
                                    self.collect_ops(i, out, depth + 1);
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            ItemKind::Sketch { stmts, .. } => {
                for s in stmts {
                    if let Stmt::Fn(f) = s {
                        out.push((id, f));
                    }
                }
            }
            _ => {}
        }
    }

    pub fn find_op(&self, owner: ItemId, name: &str) -> Option<(ItemId, &FnSig)> {
        self.ops(owner).into_iter().find(|(_, f)| f.name.text == name)
    }

    /// The type a call returns. A fallible call evaluates to its `Ok` value (§7.3).
    pub fn call_result(&self, owner: ItemId, f: &FnSig) -> Ty {
        let t = f.ret.as_ref().map(|r| self.resolve_type(owner.file, r)).unwrap_or(Ty::Tuple(vec![]));
        match t {
            Ty::Result(ok, _) => *ok,
            t => t,
        }
    }

    /// What can follow `.` on a value of this type.
    pub fn members(&self, ty: &Ty, ctx: Ctx) -> Members {
        let mut list = Vec::new();
        let mut open = false;
        let mut partial = false;
        let mut note = None;
        match ty {
            Ty::Record(id) => {
                if let ItemKind::Record { fields, open: dots, .. } = &self.item(*id).kind {
                    for f in fields {
                        list.push(self.field_member(id.file, f, "field"));
                    }
                    if dots.is_some() {
                        open = true;
                        partial = true;
                        note = Some("`..`: more fields may exist".into());
                    }
                }
            }
            Ty::Row(fr) => {
                if let Some(frame) = self.frame(*fr) {
                    let file = Self::frame_file(*fr);
                    for f in &frame.fields {
                        list.push(self.field_member(file, f, "column"));
                    }
                    // A table has `id: id @key` unless it declares its own key.
                    let keyed = frame
                        .fields
                        .iter()
                        .any(|f| f.name.text == "id" || f.ty.attrs.iter().any(|a| a.name.text == "key"));
                    if matches!(fr, FrameRef::InStore(..)) && !keyed {
                        list.push(MemberInfo {
                            name: "id".into(),
                            ty: Ty::Prim("id".into()),
                            kind: "column",
                            doc: Some("The table's key, implicit because no column is marked `@key`.".into()),
                            def: Some((file, frame.name.span)),
                        });
                    }
                    if frame.open.is_some() {
                        open = true;
                        partial = true;
                        note = Some("`..`: more columns may exist".into());
                    }
                } else {
                    open = true;
                }
            }
            Ty::Iface(id) => {
                for (owner, f) in self.ops(*id) {
                    list.push(MemberInfo {
                        name: f.name.text.clone(),
                        ty: Ty::Op { owner, name: f.name.text.clone() },
                        kind: "operation",
                        doc: f.doc.clone(),
                        def: Some((owner.file, f.name.span)),
                    });
                }
                if let ItemKind::Iface { kind: IfaceKind::Surface, .. } = self.item(*id).kind {
                    open = true;
                    note = Some("a surface's members are extracted from its file".into());
                }
            }
            Ty::Store(id) => {
                if let ItemKind::Store { frames, name, .. } = &self.item(*id).kind {
                    for (i, f) in frames.iter().enumerate() {
                        list.push(MemberInfo {
                            name: f.name.text.clone(),
                            ty: Ty::List(Box::new(Ty::Row(FrameRef::InStore(*id, i as u32)))),
                            kind: "table",
                            doc: f.doc.clone(),
                            def: Some((id.file, f.name.span)),
                        });
                    }
                    if ctx == Ctx::Effect {
                        for (n, d) in [
                            ("read", format!("`{}.read`: reads from this store", name.text)),
                            (
                                "write",
                                format!("`{}.write(T, …)`: writes these tables; ownership follows from it", name.text),
                            ),
                        ] {
                            list.push(MemberInfo {
                                name: n.into(),
                                ty: Ty::Unknown,
                                kind: "effect",
                                doc: Some(d),
                                def: None,
                            });
                        }
                    }
                    // A scope, for rules such as `not_inside(net, scope: db.transaction)`.
                    list.push(MemberInfo {
                        name: "transaction".into(),
                        ty: Ty::Unknown,
                        kind: "scope",
                        doc: Some(format!(
                            "`{}.transaction`: code running inside a transaction on this store, for `not_inside`",
                            name.text
                        )),
                        def: None,
                    });
                    note = Some(format!("the tables declared in `store {}`", name.text));
                }
            }
            Ty::List(inner) | Ty::Set(inner) => {
                let m = self.members(inner, ctx);
                for mut x in m.list {
                    if x.kind == "operation" {
                        continue;
                    }
                    x.ty = Ty::List(Box::new(x.ty));
                    x.kind = match x.kind {
                        "column" | "field" => "projection",
                        k => k,
                    };
                    list.push(x);
                }
                open = m.open;
                partial = m.partial;
                note = m.note;
            }
            Ty::Op { owner, name } | Ty::CallRecord { owner, name } => {
                if let Some((o, f)) = self.find_op(*owner, name) {
                    for p in &f.params {
                        let t = self.resolve_type(o.file, &p.ty);
                        let t = if matches!(ty, Ty::Op { .. }) { Ty::List(Box::new(t)) } else { t };
                        list.push(MemberInfo {
                            name: p.name.text.clone(),
                            ty: t,
                            kind: "recorded argument",
                            doc: Some(format!("The `{}` argument of each recorded call to `{}`", p.name.text, name)),
                            def: Some((o.file, p.name.span)),
                        });
                    }
                    list.push(MemberInfo {
                        name: "ok".into(),
                        ty: Ty::Prim("bool".into()),
                        kind: "recorded result",
                        doc: Some("Whether the call took effect: `false` if it returned `Err`. A call that timed out took effect, so it is `true`.".into()),
                        def: None,
                    });
                    note = Some(format!("recorded calls to `{name}`: one row per call made during the test"));
                }
            }
            Ty::Package(p) => {
                for id in self.package_items(p) {
                    if let Some(n) = self.item(*id).kind.name() {
                        list.push(MemberInfo {
                            name: n.text.clone(),
                            ty: self.sym_ty(&Sym::Item(*id)),
                            kind: self.item(*id).kind.keyword(),
                            doc: self.item(*id).doc.clone(),
                            def: Some((id.file, n.span)),
                        });
                    }
                }
                let prefix = format!("{p}::");
                let mut subs: Vec<String> = self
                    .packages
                    .keys()
                    .filter_map(|k| k.strip_prefix(&prefix).map(|r| r.split("::").next().unwrap().to_string()))
                    .collect();
                subs.sort();
                subs.dedup();
                for s in subs {
                    list.push(MemberInfo {
                        name: s.clone(),
                        ty: Ty::Package(format!("{prefix}{s}")),
                        kind: "package",
                        doc: None,
                        def: None,
                    });
                }
            }
            Ty::EnumType(id) => {
                if let ItemKind::Enum { variants, .. } = &self.item(*id).kind {
                    for v in variants {
                        list.push(MemberInfo {
                            name: v.name.text.clone(),
                            ty: Ty::Enum(*id),
                            kind: "variant",
                            doc: v.doc.clone(),
                            def: Some((id.file, v.name.span)),
                        });
                    }
                }
            }
            Ty::Option(inner) => return self.members(inner, ctx),
            Ty::Extracted(_) | Ty::Subsystem(_) | Ty::Unknown => open = true,
            _ => {}
        }
        Members { list, open, partial, note }
    }

    fn field_member(&self, file: FileId, f: &Field, kind: &'static str) -> MemberInfo {
        MemberInfo {
            name: f.name.text.clone(),
            ty: self.resolve_type(file, &f.ty),
            kind,
            doc: f.doc.clone(),
            def: Some((file, f.name.span)),
        }
    }

    /// The element type of a collection: rows of a table, recorded calls, list items.
    pub fn elem(&self, ty: &Ty) -> Ty {
        match ty {
            Ty::List(t) | Ty::Set(t) => (**t).clone(),
            Ty::Map(k, _) => (**k).clone(),
            Ty::Op { owner, name } => Ty::CallRecord { owner: *owner, name: name.clone() },
            Ty::Extracted(s) => Ty::Extracted(s.clone()),
            _ => Ty::Unknown,
        }
    }

    pub fn display(&self, ty: &Ty) -> String {
        let name = |id: &ItemId| self.item(*id).kind.name().map(|n| n.text.clone()).unwrap_or_default();
        match ty {
            Ty::Unknown => "?".into(),
            Ty::Prim(p) => p.clone(),
            Ty::Record(id)
            | Ty::Enum(id)
            | Ty::Iface(id)
            | Ty::Store(id)
            | Ty::Subsystem(id)
            | Ty::Machine(id)
            | Ty::Opaque(id) => name(id),
            Ty::EnumType(id) => format!("enum {}", name(id)),
            Ty::Row(f) => match f {
                FrameRef::Item(id) => format!("row of {}", name(id)),
                FrameRef::InStore(id, i) => format!(
                    "row of {}.{}",
                    name(id),
                    self.frame(*f).map(|x| x.name.text.clone()).unwrap_or_else(|| i.to_string())
                ),
            },
            Ty::List(t) => match &**t {
                Ty::Row(_) => format!("rows ({})", self.display(t)),
                t => format!("List<{}>", self.display(t)),
            },
            Ty::Set(t) => format!("Set<{}>", self.display(t)),
            Ty::Map(k, v) => format!("Map<{}, {}>", self.display(k), self.display(v)),
            Ty::Option(t) => format!("Option<{}>", self.display(t)),
            Ty::Result(a, b) => format!("Result<{}, {}>", self.display(a), self.display(b)),
            Ty::Tuple(xs) => format!("({})", xs.iter().map(|x| self.display(x)).collect::<Vec<_>>().join(", ")),
            Ty::Op { owner, name: n } => format!("operation {}.{}", name(owner), n),
            Ty::CallRecord { owner, name: n } => format!("recorded call to {}.{}", name(owner), n),
            Ty::StdFn(n) => format!("std function {n}"),
            Ty::Package(p) => format!("package {p}"),
            Ty::Extracted(s) => format!("extracted {s}"),
        }
    }
}

// ---------------------------------------------------------------- scopes and expression types

/// Names in scope at one position, innermost last.
#[derive(Clone, Default)]
pub struct Scope {
    pub locals: Vec<Local>,
    /// The current row inside a `where` filter, for `.field`.
    pub row: Option<Ty>,
    /// The innermost item containing the position.
    pub item: Option<ItemId>,
}

impl Scope {
    pub fn lookup(&self, name: &str) -> Option<&Local> {
        self.locals.iter().rev().find(|l| l.name == name)
    }
}

impl Analysis {
    pub fn item_at(&self, file: FileId, offset: usize) -> Option<ItemId> {
        let f = self.file(file);
        f.parse
            .file
            .items
            .iter()
            .position(|i| i.span.start as usize <= offset && offset <= i.span.end as usize)
            .map(|i| ItemId { file, idx: i as u32 })
    }

    /// The names visible at `offset`.
    pub fn scope_at(&self, file: FileId, offset: usize) -> Scope {
        let mut sc = Scope::default();
        let Some(id) = self.item_at(file, offset) else { return sc };
        sc.item = Some(id);
        let item = self.item(id);
        match &item.kind {
            ItemKind::Laws(l) => self.laws_scope(file, l, offset, &mut sc),
            ItemKind::Sketch { stmts, .. } => {
                for s in stmts {
                    if let Stmt::Fn(f) = s {
                        sc.locals.push(Local {
                            name: f.name.text.clone(),
                            ty: Ty::Op { owner: id, name: f.name.text.clone() },
                            kind: LocalKind::Op,
                            def: f.name.span,
                            file,
                        });
                    }
                }
                for s in stmts {
                    if let Stmt::Laws(inner) = s {
                        if inner.span.contains(offset) {
                            if let ItemKind::Laws(l) = &inner.kind {
                                self.laws_scope(file, l, offset, &mut sc);
                            }
                            return sc;
                        }
                    }
                }
                self.stmts_scope(file, stmts, offset, &mut sc);
            }
            ItemKind::Formula { target, op, stmts } => {
                if let Some(Sym::Item(cid)) = self.resolve_path(file, target) {
                    if let ItemKind::Iface { members, .. } = &self.item(cid).kind {
                        for m in members {
                            if let Member::Param { name, ty, .. } = m {
                                sc.locals.push(Local {
                                    name: name.text.clone(),
                                    ty: self.resolve_type(cid.file, ty),
                                    kind: LocalKind::Param,
                                    def: name.span,
                                    file: cid.file,
                                });
                            }
                        }
                    }
                    if let Some((owner, f)) = self.find_op(cid, &op.text) {
                        sc.locals.push(Local {
                            name: op.text.clone(),
                            ty: Ty::Op { owner, name: op.text.clone() },
                            kind: LocalKind::Op,
                            def: f.name.span,
                            file: owner.file,
                        });
                    }
                }
                for s in stmts {
                    if let Stmt::Entry(e) = s {
                        if e.span.contains(offset) {
                            sc.locals.extend(self.formula_inputs(file, &item.kind, e).into_iter().map(|(l, _)| l));
                        }
                    }
                }
                self.stmts_scope(file, stmts, offset, &mut sc);
            }
            ItemKind::Invariants { stmts, .. } | ItemKind::Rules { stmts } | ItemKind::Budgets { stmts } => {
                self.stmts_scope(file, stmts, offset, &mut sc)
            }
            _ => {}
        }
        sc
    }

    /// The names a formula's `reference` or `converges` entry has besides the block's own: the
    /// operation's inputs, which the entry generates, so its `where` and `given` can bound them.
    pub fn formula_inputs<'a>(
        &'a self,
        file: FileId,
        item: &ItemKind,
        e: &assay_syntax::ast::Entry,
    ) -> Vec<(Local, &'a TypeExpr)> {
        let ItemKind::Formula { target, op, .. } = item else { return Vec::new() };
        let ExprKind::Call(f, _) = &e.body.kind else { return Vec::new() };
        if !matches!(&f.kind, ExprKind::Path(p) if matches!(p.text().as_str(), "reference" | "converges")) {
            return Vec::new();
        }
        let Some(Sym::Item(cid)) = self.resolve_path(file, target) else { return Vec::new() };
        let Some((owner, sig)) = self.find_op(cid, &op.text) else { return Vec::new() };
        sig.params
            .iter()
            .map(|p| {
                let ty = self.resolve_type(owner.file, &p.ty);
                (
                    Local {
                        name: p.name.text.clone(),
                        ty,
                        kind: LocalKind::GenBinder,
                        def: p.name.span,
                        file: owner.file,
                    },
                    &p.ty,
                )
            })
            .collect()
    }

    fn laws_scope(&self, file: FileId, l: &Laws, offset: usize, sc: &mut Scope) {
        for b in &l.binders {
            let (ty, kind) = match b {
                Binder::Gen { ty, .. } => (self.resolve_type(file, ty), LocalKind::GenBinder),
                Binder::Data { coll, .. } => (self.elem(&self.expr_ty(file, coll, sc)), LocalKind::DataBinder),
            };
            sc.locals.push(Local { name: b.name().text.clone(), ty, kind, def: b.name().span, file });
        }
        for m in &l.mods {
            match m {
                Mod::Where(e) => self.expr_scope(file, e, offset, sc),
                Mod::Given(gs) => self.given_bindings(file, gs, sc),
                _ => {}
            }
        }
        self.stmts_scope(file, &l.stmts, offset, sc);
    }

    fn stmts_scope(&self, file: FileId, stmts: &[Stmt], offset: usize, sc: &mut Scope) {
        for s in stmts {
            match s {
                Stmt::Let { name, ty, value, span } => {
                    if (span.start as usize) < offset {
                        if value.span.contains(offset) {
                            self.expr_scope(file, value, offset, sc);
                            continue;
                        }
                        let t = match ty {
                            Some(t) => self.resolve_type(file, t),
                            None => self.expr_ty(file, value, sc),
                        };
                        sc.locals.push(Local {
                            name: name.text.clone(),
                            ty: t,
                            kind: LocalKind::Let,
                            def: name.span,
                            file,
                        });
                    }
                }
                Stmt::Entry(e) if e.span.contains(offset) => {
                    for m in &e.mods {
                        match m {
                            Mod::Where(x) => self.expr_scope(file, x, offset, sc),
                            Mod::Given(gs) => {
                                self.given_bindings(file, gs, sc);
                                for g in gs {
                                    if let GivenValue::Eq(x) = &g.value {
                                        self.expr_scope(file, x, offset, sc);
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                    self.expr_scope(file, &e.body, offset, sc);
                }
                _ => {}
            }
        }
    }

    /// Adds the names an expression binds around `offset`: quantifier variables, pattern
    /// bindings on the right of `=>`, and the current row inside a filter.
    pub fn expr_scope(&self, file: FileId, e: &Expr, offset: usize, sc: &mut Scope) {
        if !e.span.contains(offset) {
            return;
        }
        match &e.kind {
            ExprKind::Forall { var, coll, filter, body } => {
                self.expr_scope(file, coll, offset, sc);
                let t = self.elem(&self.expr_ty(file, coll, sc));
                sc.locals.push(Local {
                    name: var.text.clone(),
                    ty: t,
                    kind: LocalKind::Quantifier,
                    def: var.span,
                    file,
                });
                if let Some(f) = filter {
                    self.expr_scope(file, f, offset, sc);
                }
                self.expr_scope(file, body, offset, sc);
            }
            ExprKind::Filter(c, p) => {
                self.expr_scope(file, c, offset, sc);
                if p.span.contains(offset) {
                    sc.row = Some(self.filter_row(file, c, sc));
                    self.expr_scope(file, p, offset, sc);
                }
            }
            ExprKind::Implies(a, b) => {
                self.expr_scope(file, a, offset, sc);
                if b.span.contains(offset) {
                    self.bind_patterns(file, a, sc);
                    self.expr_scope(file, b, offset, sc);
                }
            }
            _ => {
                let mut kids: Vec<&Expr> = Vec::new();
                children(e, &mut kids);
                for k in kids {
                    self.expr_scope(file, k, offset, sc);
                }
            }
        }
    }

    fn bind_patterns(&self, file: FileId, e: &Expr, sc: &mut Scope) {
        match &e.kind {
            ExprKind::Is(x, p) => {
                let t = self.expr_ty_raw(file, x, sc);
                self.bind_pattern(file, p, t, sc);
            }
            ExprKind::Binary(BinOp::And, a, b) => {
                self.bind_patterns(file, a, sc);
                self.bind_patterns(file, b, sc);
            }
            _ => {}
        }
    }

    /// `given x is Pattern` binds the pattern's names.
    pub fn given_bindings(&self, file: FileId, gs: &[Given], sc: &mut Scope) {
        for g in gs {
            if let GivenValue::Is(p) = &g.value {
                let mut t = self.name_ty(file, &g.target[0].text, sc);
                for n in &g.target[1..] {
                    t = self.member_ty(&t, &n.text);
                }
                let from = sc.locals.len();
                self.bind_pattern(file, p, t, sc);
                for l in &mut sc.locals[from..] {
                    l.kind = LocalKind::Given;
                }
            }
        }
    }

    pub fn bind_pattern(&self, file: FileId, p: &Pattern, t: Ty, sc: &mut Scope) {
        if let Pattern::Path { path, args } = p {
            let n = &path.last().text;
            if path.segs.len() == 1 && args.is_empty() && n.chars().next().is_some_and(|c| c.is_lowercase()) {
                sc.locals.push(Local { name: n.clone(), ty: t, kind: LocalKind::Pattern, def: path.span, file });
                return;
            }
            let inner: Vec<Ty> = match (n.as_str(), &t) {
                ("Ok", Ty::Result(a, _)) => vec![(**a).clone()],
                ("Err", Ty::Result(_, b)) => vec![(**b).clone()],
                ("Some", Ty::Option(a)) => vec![(**a).clone()],
                _ => match self.resolve_path(file, path) {
                    Some(Sym::Variant { item, idx }) => match &self.item(item).kind {
                        ItemKind::Enum { variants, .. } => {
                            variants[idx as usize].tuple.iter().map(|t| self.resolve_type(item.file, t)).collect()
                        }
                        _ => Vec::new(),
                    },
                    _ => Vec::new(),
                },
            };
            for (i, a) in args.iter().enumerate() {
                self.bind_pattern(file, a, inner.get(i).cloned().unwrap_or(Ty::Unknown), sc);
            }
        }
    }

    /// The row type inside `C where …`. In `R.f where p`, the filter applies to R's rows (§7.2).
    pub fn filter_row(&self, file: FileId, c: &Expr, sc: &Scope) -> Ty {
        if let ExprKind::Field(r, _) = &c.kind {
            let rt = self.elem(&self.expr_ty(file, r, sc));
            if matches!(rt, Ty::Row(_) | Ty::Record(_) | Ty::CallRecord { .. }) {
                return rt;
            }
        }
        self.elem(&self.expr_ty(file, c, sc))
    }

    /// The type of an expression, with fallible calls unwrapped to their `Ok` value.
    pub fn expr_ty(&self, file: FileId, e: &Expr, sc: &Scope) -> Ty {
        self.ty_inner(file, e, sc, true)
    }

    /// The type of an expression, keeping `Result` (the left side of `is`).
    pub fn expr_ty_raw(&self, file: FileId, e: &Expr, sc: &Scope) -> Ty {
        self.ty_inner(file, e, sc, false)
    }

    pub fn name_ty(&self, file: FileId, name: &str, sc: &Scope) -> Ty {
        if let Some(l) = sc.lookup(name) {
            return l.ty.clone();
        }
        self.resolve_name(file, name).map(|s| self.sym_ty(&s)).unwrap_or(Ty::Unknown)
    }

    fn ty_inner(&self, file: FileId, e: &Expr, sc: &Scope, unwrap: bool) -> Ty {
        let b = |t: &str| Ty::Prim(t.to_string());
        match &e.kind {
            ExprKind::Number(s) => {
                if s.contains('.') || s.contains('e') || s.contains('E') {
                    b("f64")
                } else {
                    b("i64")
                }
            }
            ExprKind::NumberUnit(_) => b("f64"),
            ExprKind::Str(_) => b("string"),
            ExprKind::Bool(_) => b("bool"),
            ExprKind::Path(p) => {
                if p.segs.len() == 1 {
                    self.name_ty(file, &p.segs[0].text, sc)
                } else {
                    self.resolve_path(file, p).map(|s| self.sym_ty(&s)).unwrap_or(Ty::Unknown)
                }
            }
            ExprKind::Record { path: Some(p), .. } => match self.resolve_path(file, p) {
                Some(Sym::Item(id)) => Ty::Record(id),
                Some(Sym::Frame(f)) => Ty::Row(f),
                Some(Sym::Variant { item, .. }) => Ty::Enum(item),
                _ => Ty::Unknown,
            },
            ExprKind::Record { path: None, .. } => Ty::Unknown,
            ExprKind::RowField(n) => match &sc.row {
                Some(row) => self.member_ty(row, &n.text),
                None => Ty::Unknown,
            },
            ExprKind::Paren(args) if args.len() == 1 => self.ty_inner(file, &args[0].value, sc, unwrap),
            ExprKind::Paren(args) => Ty::Tuple(args.iter().map(|a| self.expr_ty(file, &a.value, sc)).collect()),
            ExprKind::List(xs) => {
                Ty::List(Box::new(xs.first().map(|x| self.expr_ty(file, x, sc)).unwrap_or(Ty::Unknown)))
            }
            ExprKind::Field(r, n) => {
                let rt = self.expr_ty(file, r, sc);
                self.member_ty(&rt, &n.text)
            }
            ExprKind::Call(f, args) => {
                let ft = self.expr_ty(file, f, sc);
                let arg = |i: usize| args.get(i).map(|a| self.expr_ty(file, &a.value, sc)).unwrap_or(Ty::Unknown);
                match ft {
                    Ty::Op { owner, name } => match self.find_op(owner, &name) {
                        Some((o, sig)) => {
                            if unwrap {
                                self.call_result(o, sig)
                            } else {
                                sig.ret.as_ref().map(|r| self.resolve_type(o.file, r)).unwrap_or(Ty::Unknown)
                            }
                        }
                        None => Ty::Unknown,
                    },
                    Ty::Record(id) => Ty::Record(id),
                    Ty::Row(f) => Ty::Row(f),
                    Ty::Enum(id) => Ty::Enum(id),
                    Ty::StdFn(n) => match n.as_str() {
                        "count" | "len" => b("u64"),
                        "sum" | "one" | "min" | "max" if args.len() == 1 => self.elem(&arg(0)),
                        "min" | "max" | "abs" | "old" => arg(0),
                        "sort" | "reverse" => arg(0),
                        "set" => Ty::Set(Box::new(self.elem(&arg(0)))),
                        "keys" => match arg(0) {
                            Ty::Map(k, _) => Ty::List(k),
                            _ => Ty::Unknown,
                        },
                        "values" => match arg(0) {
                            Ty::Map(_, v) => Ty::List(v),
                            _ => Ty::Unknown,
                        },
                        "Ok" => Ty::Result(Box::new(arg(0)), Box::new(Ty::Unknown)),
                        "Err" => Ty::Result(Box::new(Ty::Unknown), Box::new(arg(0))),
                        "Some" => Ty::Option(Box::new(arg(0))),
                        _ => match crate::vocab::vocab().std(&n).and_then(|e| e.returns.clone()) {
                            Some(r) => Ty::Prim(r),
                            None => Ty::Unknown,
                        },
                    },
                    _ => Ty::Unknown,
                }
            }
            ExprKind::Update(r, _) => self.expr_ty(file, r, sc),
            ExprKind::Neg(x) => self.expr_ty(file, x, sc),
            ExprKind::Binary(BinOp::And | BinOp::Or, ..) => b("bool"),
            ExprKind::Binary(_, x, y) => match self.expr_ty(file, x, sc) {
                Ty::Prim(p) if p != "i64" => Ty::Prim(p),
                Ty::Unknown | Ty::Prim(_) => match self.expr_ty(file, y, sc) {
                    Ty::Unknown => self.expr_ty(file, x, sc),
                    t => t,
                },
                t => t,
            },
            ExprKind::Not(_)
            | ExprKind::Compare(..)
            | ExprKind::Is(..)
            | ExprKind::In(..)
            | ExprKind::Forall { .. }
            | ExprKind::Implies(..)
            | ExprKind::Then(..) => b("bool"),
            ExprKind::Filter(c, _) => self.expr_ty(file, c, sc),
            ExprKind::Range { .. } | ExprKind::Error => Ty::Unknown,
        }
    }

    pub fn member_ty(&self, ty: &Ty, name: &str) -> Ty {
        let ms = self.members(ty, Ctx::Expr);
        ms.list.into_iter().find(|m| m.name == name).map(|m| m.ty).unwrap_or_else(|| {
            if ms.open {
                Ty::Extracted(format!("member `{name}`"))
            } else {
                Ty::Unknown
            }
        })
    }
}

/// The direct sub-expressions of an expression.
pub fn children<'a>(e: &'a Expr, out: &mut Vec<&'a Expr>) {
    match &e.kind {
        ExprKind::Record { fields, .. } => out.extend(fields.iter().map(|(_, v)| v)),
        ExprKind::Update(b, fields) => {
            out.push(b);
            out.extend(fields.iter().map(|(_, v)| v));
        }
        ExprKind::Paren(args) => out.extend(args.iter().map(|a| &a.value)),
        ExprKind::List(xs) | ExprKind::Compare(xs, _) => out.extend(xs.iter()),
        ExprKind::Field(b, _) | ExprKind::Neg(b) | ExprKind::Not(b) | ExprKind::Is(b, _) => out.push(b),
        ExprKind::Call(b, args) => {
            out.push(b);
            out.extend(args.iter().map(|a| &a.value));
        }
        ExprKind::Binary(_, a, b)
        | ExprKind::In(a, b)
        | ExprKind::Filter(a, b)
        | ExprKind::Implies(a, b)
        | ExprKind::Then(a, b) => {
            out.push(a);
            out.push(b);
        }
        ExprKind::Range { lo, hi, .. } => {
            out.extend(lo.iter().map(|x| &**x));
            out.extend(hi.iter().map(|x| &**x));
        }
        ExprKind::Forall { coll, filter, body, .. } => {
            out.push(coll);
            out.extend(filter.iter().map(|x| &**x));
            out.push(body);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batch_load_and_slot_reuse() {
        let mut an = Analysis::new();
        let ids = an.set_files([
            (PathBuf::from("/a.assay"), "package app\nrecord A { x: i64 }\n".into()),
            (PathBuf::from("/b.assay"), "package app\nrecord B { a: A }\n".into()),
        ]);
        assert_eq!(ids.len(), 2);
        assert!(matches!(an.resolve_name(ids[1], "A"), Some(Sym::Item(id)) if id.file == ids[0]));

        an.remove_file(std::path::Path::new("/a.assay"));
        assert!(an.resolve_name(ids[1], "A").is_none());
        let reused = an.set_file(PathBuf::from("/c.assay"), "package app\nrecord C { y: i64 }\n".into());
        assert_eq!(reused, ids[0]);
        assert_eq!(an.files.len(), 2);
        assert!(matches!(an.resolve_name(ids[1], "C"), Some(Sym::Item(id)) if id.file == reused));
    }

    #[test]
    fn types_cache_invalidates_on_other_file_change() {
        let mut an = Analysis::new();
        let a = an.set_file(PathBuf::from("/a.assay"), "package app\nunit CCY\ntype Money = f64 @unit(CCY)\n".into());
        let b = an.set_file(PathBuf::from("/b.assay"), "package app\nlaws for x: Money {\n    ok: x == 1\n}\n".into());
        assert!(an.types(b).diagnostics().is_empty());
        // Change Money to a different unit / incompatible type in file `a` and ensure `b`'s cache resets.
        an.set_file(PathBuf::from("/a.assay"), "package app\ntype Money = string\n".into());
        let _ = a;
        assert!(an.types(b).diagnostics().iter().any(|d| d.code == "T001"));
    }

    #[test]
    fn option_members_delegate_to_inner() {
        let mut an = Analysis::new();
        let f = an.set_file(
            PathBuf::from("/a.assay"),
            "package app\nrecord Item { price: f64 }\nrecord Cart { item: Option<Item> }\n".into(),
        );
        let cart_id = match an.resolve_name(f, "Cart") {
            Some(Sym::Item(id)) => id,
            other => panic!("expected Cart item, got {other:?}"),
        };
        let item_ty = an.member_ty(&Ty::Record(cart_id), "item");
        assert!(matches!(item_ty, Ty::Option(_)));
        let ms = an.members(&item_ty, Ctx::Expr);
        assert!(ms.list.iter().any(|m| m.name == "price"));
        assert_eq!(an.member_ty(&item_ty, "price"), Ty::Prim("f64".into()));
    }
}
