//! Lowering definitions: types, interfaces, components, stores, machines, and promise checks.

use super::{Cx, Lw};
use crate::*;
use assay_check::analysis::{FileId, ItemId, Sym, Ty};
use assay_check::typeck;
use assay_syntax::ast::{self, ExprKind, Member, Stmt};
use std::collections::HashSet;

impl<'a, 'n> Lw<'a, 'n> {
    pub(super) fn type_ref(&mut self, file: FileId, t: &ast::TypeExpr) -> TypeRef {
        let mut visited = HashSet::new();
        self.type_ref_inner(file, t, &mut visited)
    }

    fn type_ref_inner(&mut self, file: FileId, t: &ast::TypeExpr, visited: &mut HashSet<ItemId>) -> TypeRef {
        let mut r = match &t.base {
            ast::TypeRef::Tuple(xs) if xs.is_empty() => TypeRef::of(Type::Prim { name: "()".into() }),
            ast::TypeRef::Tuple(xs) => {
                TypeRef::of(Type::Tuple { items: xs.iter().map(|x| self.type_ref_inner(file, x, visited)).collect() })
            }
            ast::TypeRef::Path { path, args } => {
                let mut arg = |i: usize| match args.get(i) {
                    Some(a) => Box::new(self.type_ref_inner(file, a, visited)),
                    None => Box::new(TypeRef::of(Type::Unknown { text: "?".into() })),
                };
                match path.text().as_str() {
                    "List" => TypeRef::of(Type::List { of: arg(0) }),
                    "Set" => TypeRef::of(Type::Set { of: arg(0) }),
                    "Option" => TypeRef::of(Type::Option { of: arg(0) }),
                    "Map" => {
                        let key = arg(0);
                        TypeRef::of(Type::Map { key, value: arg(1) })
                    }
                    "Result" => {
                        let ok = arg(0);
                        TypeRef::of(Type::Result { ok, err: arg(1) })
                    }
                    "bool" | "i32" | "i64" | "u32" | "u64" | "f64" | "decimal" | "string" | "bytes" | "id" | "date"
                    | "timestamp" | "duration" => TypeRef::of(Type::Prim { name: path.text() }),
                    _ => match self.an.resolve_path(file, path) {
                        Some(Sym::Item(id)) => {
                            let q = self.qname(id);
                            match &self.an.item(id).kind {
                                ast::ItemKind::Type { ty: Some(inner), .. } => {
                                    if !visited.insert(id) {
                                        return TypeRef::of(Type::Unknown { text: path.text() });
                                    }
                                    let mut r = self.type_ref_inner(id.file, inner, visited);
                                    visited.remove(&id);
                                    r.alias.get_or_insert(q);
                                    r
                                }
                                ast::ItemKind::Record { .. }
                                | ast::ItemKind::Enum { .. }
                                | ast::ItemKind::Type { ty: None, .. } => {
                                    self.need.need_type(q.clone(), id);
                                    TypeRef::of(Type::Named { name: q })
                                }
                                ast::ItemKind::Iface { .. } => {
                                    self.need.need_iface(q.clone(), id);
                                    TypeRef::of(Type::Iface { name: q })
                                }
                                _ => TypeRef::of(Type::Unknown { text: path.text() }),
                            }
                        }
                        Some(Sym::Frame(_)) => TypeRef::of(Type::Row { table: path.text() }),
                        _ => TypeRef::of(Type::Unknown { text: path.text() }),
                    },
                }
            }
        };
        let has_expr_attr = t.attrs.iter().any(|a| matches!(a.name.text.as_str(), "range" | "where"));
        if has_expr_attr {
            if file == self.file {
                self.lower_type_attrs(t, &mut r);
            } else {
                // Lower `@range`/`@where` in the file where the type expression is written.
                let mut lw = Lw::new(self.an, file, self.need, self.notes, true);
                lw.lower_type_attrs(t, &mut r);
            }
        }
        if is_numeric(&r.ty) {
            r.unit = typeck::type_unit(self.an, file, t).filter(|u| !u.is_one()).map(|u| u.canonical());
        }
        r
    }

    fn lower_type_attrs(&mut self, t: &ast::TypeExpr, r: &mut TypeRef) {
        for a in &t.attrs {
            let Some(arg) = a.args.as_ref().and_then(|x| x.first()) else { continue };
            match a.name.text.as_str() {
                "range" => {
                    if let ExprKind::Range { lo, hi, inclusive } = &arg.value.kind {
                        let want = prim_ty(&r.ty).map(|t| (t, None));
                        let mut bound = |x: &Option<Box<ast::Expr>>| {
                            x.as_ref().map(|x| {
                                let cx = Cx::default();
                                self.expr_u(x, &cx, true, want.as_ref())
                            })
                        };
                        let lo = bound(lo);
                        r.range = Some(Range { lo, hi: bound(hi), inclusive: *inclusive });
                    }
                }
                "where" => {
                    let mut cx = Cx::default();
                    cx.bind("self");
                    let e = self.expr(&arg.value, &cx);
                    r.checks.push(e);
                }
                _ => {}
            }
        }
    }

    pub(super) fn field_defs(&mut self, file: FileId, fs: &[ast::Field]) -> Vec<FieldDef> {
        fs.iter().map(|f| FieldDef { name: f.name.text.clone(), ty: self.type_ref(file, &f.ty) }).collect()
    }

    pub(super) fn type_def(&mut self, id: ItemId, name: &str) -> TypeDef {
        let item = self.an.item(id);
        let def = match &item.kind {
            ast::ItemKind::Record { fields, open, .. } => {
                TypeBody::Record { fields: self.field_defs(id.file, fields), open: open.is_some() }
            }
            ast::ItemKind::Enum { variants, .. } => TypeBody::Enum {
                variants: variants
                    .iter()
                    .map(|v| VariantDef {
                        name: v.name.text.clone(),
                        values: v.tuple.iter().map(|t| self.type_ref(id.file, t)).collect(),
                        fields: self.field_defs(id.file, &v.fields),
                    })
                    .collect(),
            },
            _ => TypeBody::Opaque,
        };
        TypeDef { name: name.to_string(), doc: item.doc.clone(), def }
    }

    pub(super) fn iface_def(&mut self, id: ItemId, name: &str) -> IfaceDef {
        // A sketch's functions: free functions, owned by the sketch.
        if let ast::ItemKind::Sketch { stmts, .. } = &self.an.item(id).kind {
            let mut ops = Vec::new();
            for s in stmts {
                if let Stmt::Fn(f) = s {
                    let params = self.field_defs(id.file, &f.params);
                    let ret = match &f.ret {
                        Some(r) => self.type_ref(id.file, r),
                        None => TypeRef::of(Type::Prim { name: "()".into() }),
                    };
                    let fallible = matches!(ret.ty, Type::Result { .. });
                    ops.push(OpDef {
                        name: f.name.text.clone(),
                        params,
                        ret,
                        fallible,
                        is_async: f.is_async,
                        promises: Promises::default(),
                    });
                }
            }
            return IfaceDef {
                name: name.into(),
                kind: IfaceKind::Sketch,
                provides: Vec::new(),
                params: Vec::new(),
                ops,
                uses: Vec::new(),
                writes: Vec::new(),
                promises: Promises::default(),
            };
        }
        let ast::ItemKind::Iface { kind, members, .. } = &self.an.item(id).kind else {
            return IfaceDef {
                name: name.into(),
                kind: IfaceKind::Interface,
                provides: Vec::new(),
                params: Vec::new(),
                ops: Vec::new(),
                uses: Vec::new(),
                writes: Vec::new(),
                promises: Promises::default(),
            };
        };
        let kind = match kind {
            ast::IfaceKind::Interface => IfaceKind::Interface,
            ast::IfaceKind::External => IfaceKind::External,
            ast::IfaceKind::Component => IfaceKind::Component,
            ast::IfaceKind::Surface => IfaceKind::Surface,
            ast::IfaceKind::View => IfaceKind::View,
        };
        let mut provides = Vec::new();
        let mut params = Vec::new();
        let mut uses = Vec::new();
        let mut writes = Vec::new();
        for m in members {
            match m {
                Member::Uses(ps) if kind == IfaceKind::Component => {
                    for p in ps {
                        if let Some(Sym::Item(i)) = self.an.resolve_path(id.file, p) {
                            if matches!(self.an.item(i).kind, ast::ItemKind::Iface { .. }) {
                                let q = self.qname(i);
                                self.need.need_iface(q.clone(), i);
                                uses.push(q);
                            }
                        }
                    }
                }
                Member::Effects(e) => {
                    for (store, table) in self.writes(id.file, e) {
                        let store = self.qname(store);
                        if !writes.iter().any(|w: &TableRef| w.store == store && w.table == table) {
                            writes.push(TableRef { store, table });
                        }
                    }
                }
                Member::Provides(ps) => {
                    for p in ps {
                        if let Some(Sym::Item(i)) = self.an.resolve_path(id.file, p) {
                            provides.push(self.qname(i));
                        }
                    }
                }
                Member::Param { name, ty, .. } => {
                    let ty = self.type_ref(id.file, ty);
                    params.push(FieldDef { name: name.text.clone(), ty });
                }
                _ => {}
            }
        }
        let mut ops = Vec::new();
        for (owner, f) in self.an.ops(id) {
            let params = self.field_defs(owner.file, &f.params);
            let ret = match &f.ret {
                Some(r) => self.type_ref(owner.file, r),
                None => TypeRef::of(Type::Prim { name: "()".into() }),
            };
            let fallible = matches!(ret.ty, Type::Result { .. });
            let promises = self.promises(owner.file, &f.attrs);
            ops.push(OpDef { name: f.name.text.clone(), params, ret, fallible, is_async: f.is_async, promises });
        }
        let promises = self.promises(id.file, &self.an.item(id).attrs);
        IfaceDef { name: name.into(), kind, provides, params, ops, uses, writes, promises }
    }

    /// The concurrency and delivery attributes among `attrs`.
    fn promises(&self, file: FileId, attrs: &[ast::Attr]) -> Promises {
        let mut out = Promises::default();
        for a in attrs {
            let args = a.args.as_deref().unwrap_or(&[]);
            let first = args.first().and_then(|x| match &x.value.kind {
                ExprKind::Path(p) if x.name.is_none() && p.segs.len() == 1 => Some(p.segs[0].text.as_str()),
                _ => None,
            });
            match a.name.text.as_str() {
                "concurrency" => {
                    out.sharing = first.and_then(Sharing::parse);
                    out.linearizable = self.model(file, attrs).map(|m| self.qname(m));
                }
                "delivery" => {
                    out.delivery = first.and_then(Delivery::parse);
                    for x in args {
                        let (Some(n), ExprKind::Path(p)) = (&x.name, &x.value.kind) else { continue };
                        match n.text.as_str() {
                            "send" if p.segs.len() == 1 => out.send = Some(p.segs[0].text.clone()),
                            "receive" if p.segs.len() == 1 => out.receive = Some(p.segs[0].text.clone()),
                            _ => {}
                        }
                    }
                    // `to: X.op` parses as a field of `X`.
                    if let Some(x) = args.iter().find(|x| x.name.as_ref().is_some_and(|n| n.text == "to")) {
                        if let ExprKind::Field(r, op) = &x.value.kind {
                            if let ExprKind::Path(p) = &r.kind {
                                if let Some(Sym::Item(i)) = self.an.resolve_path(file, p) {
                                    out.to = Some(format!("{}.{}", self.qname(i), op.text));
                                }
                            }
                        }
                    }
                }
                "ordering" => out.ordering = first.and_then(Ordering::parse),
                "cancel_safe" => out.cancel_safe = true,
                _ => {}
            }
        }
        out
    }

    /// The model of `@concurrency(…, linearizable: M)`, if it names a component.
    fn model(&self, file: FileId, attrs: &[ast::Attr]) -> Option<ItemId> {
        let a = attrs.iter().find(|a| a.name.text == "concurrency")?;
        let x = a.args.as_deref()?.iter().find(|x| x.name.as_ref().is_some_and(|n| n.text == "linearizable"))?;
        let ExprKind::Path(p) = &x.value.kind else { return None };
        match self.an.resolve_path(file, p)? {
            Sym::Item(i)
                if matches!(self.an.item(i).kind, ast::ItemKind::Iface { kind: ast::IfaceKind::Component, .. }) =>
            {
                Some(i)
            }
            _ => None,
        }
    }

    /// The checks an interface's or component's attributes imply: linearizability against its
    /// model, delivery, ordering, and each `@cancel_safe` operation. Each runs over every
    /// component that provides it, less the model.
    pub(super) fn promise_checks(&mut self, id: ItemId, out: &mut Vec<Check>) {
        let an = self.an;
        let item = an.item(id);
        let ast::ItemKind::Iface { name, members, kind: ast::IfaceKind::Interface | ast::IfaceKind::Component, .. } =
            &item.kind
        else {
            return;
        };
        let p = self.promises(id.file, &item.attrs);
        let fns: Vec<(&ast::FnSig, Promises)> = members
            .iter()
            .filter_map(|m| if let Member::Fn(f) = m { Some((f, self.promises(id.file, &f.attrs))) } else { None })
            .filter(|(_, fp)| fp.cancel_safe || fp.delivery.is_some() || fp.ordering.is_some())
            .collect();
        if p.linearizable.is_none() && p.delivery.is_none() && p.ordering.is_none() && fns.is_empty() {
            return;
        }
        let q = self.qname(id);
        self.need.need_iface(q.clone(), id);
        let model = self.model(id.file, &item.attrs);
        if let Some(m) = model {
            self.need.need_iface(self.qname(m), m);
        }
        let providers: Vec<ItemId> = self.providers(id).into_iter().filter(|c| Some(*c) != model).collect();
        let mut components = Vec::new();
        for c in providers {
            let cq = self.qname(c);
            self.need.need_iface(cq.clone(), c);
            components.push(cq);
        }
        let binders = vec![Binder::Impl { name: "subject".into(), iface: q.clone(), components }];
        let short = &name.text;
        let at = |attrs: &[ast::Attr], a: &str, or: u32| {
            attrs.iter().find(|x| x.name.text == a).map_or(or, |x| x.span.start)
        };
        let text = |t: &str| Expr::Lit { value: Lit::Text(t.to_string()), unit: None };
        let std = |n: &str, args: Vec<Expr>| Expr::Std { name: n.into(), args, named: Vec::new() };
        let mut found: Vec<(String, CheckKind, u32, Expr)> = Vec::new();
        if let Some(m) = &p.linearizable {
            found.push((
                format!("{short}_linearizable"),
                CheckKind::Linearizable,
                at(&item.attrs, "concurrency", item.span.start),
                Expr::Item { name: m.clone(), kind: ItemKind::Component },
            ));
        }
        if let Some(d) = p.delivery {
            found.push((
                format!("{short}_delivery"),
                CheckKind::Delivery,
                at(&item.attrs, "delivery", item.span.start),
                std("delivery", vec![text(d.as_str())]),
            ));
        }
        if let Some(o) = p.ordering {
            found.push((
                format!("{short}_ordering"),
                CheckKind::Ordering,
                at(&item.attrs, "ordering", item.span.start),
                std("ordering", vec![text(o.as_str())]),
            ));
        }
        for (f, fp) in &fns {
            let n = &f.name.text;
            let op = Expr::OpRef { on: None, owner: q.clone(), name: n.clone() };
            if fp.cancel_safe {
                found.push((
                    format!("{short}_{n}_cancel_safe"),
                    CheckKind::CancelSafe,
                    at(&f.attrs, "cancel_safe", f.span.start),
                    std("cancel_safe", vec![op.clone()]),
                ));
            }
            if let Some(d) = fp.delivery {
                found.push((
                    format!("{short}_{n}_delivery"),
                    CheckKind::Delivery,
                    at(&f.attrs, "delivery", f.span.start),
                    std("delivery", vec![text(d.as_str()), op.clone()]),
                ));
            }
            if let Some(o) = fp.ordering {
                found.push((
                    format!("{short}_{n}_ordering"),
                    CheckKind::Ordering,
                    at(&f.attrs, "ordering", f.span.start),
                    std("ordering", vec![text(o.as_str()), op.clone()]),
                ));
            }
        }
        for (name, kind, offset, body) in found {
            out.push(Check {
                name,
                kind,
                origin: self.origin(offset),
                doc: None,
                subject: None,
                binders: binders.clone(),
                fixed: Vec::new(),
                refine: Vec::new(),
                assume: Vec::new(),
                under: None,
                tol: None,
                because: None,
                body,
            });
        }
    }

    /// The tables an `effects` line lets its owner write: `db.write(orders, outbox.sent)`.
    fn writes(&self, file: FileId, e: &ast::Effects) -> Vec<(ItemId, String)> {
        let mut out = Vec::new();
        for ef in &e.list {
            let [store, verb] = &ef.path[..] else { continue };
            if verb.text != "write" {
                continue;
            }
            let Some(Sym::Item(sid)) = self.an.resolve_segs(file, &[store.text.as_str()]) else { continue };
            if !matches!(self.an.item(sid).kind, ast::ItemKind::Store { .. }) {
                continue;
            }
            for a in &ef.args {
                if let Some(first) = names_of(a).into_iter().next() {
                    out.push((sid, first));
                }
            }
        }
        out
    }

    pub(super) fn store_def(&mut self, id: ItemId, name: &str) -> StoreDef {
        let ast::ItemKind::Store { store_kind, frames, .. } = &self.an.item(id).kind else {
            return StoreDef { name: name.into(), kind: "?".into(), tables: Vec::new() };
        };
        let mut tables = Vec::new();
        for f in frames {
            let mut columns = Vec::new();
            let mut key = None;
            for fd in &f.fields {
                let has = |n: &str| fd.ty.attrs.iter().any(|a| a.name.text == n);
                if has("key") {
                    key = Some(fd.name.text.clone());
                }
                columns.push(ColumnDef {
                    name: fd.name.text.clone(),
                    ty: self.type_ref(id.file, &fd.ty),
                    unique: has("unique"),
                });
            }
            let key = match key {
                Some(k) => k,
                None => {
                    if !columns.iter().any(|c| c.name == "id") {
                        columns.insert(
                            0,
                            ColumnDef {
                                name: "id".into(),
                                ty: TypeRef::of(Type::Prim { name: "id".into() }),
                                unique: false,
                            },
                        );
                    }
                    "id".into()
                }
            };
            tables.push(TableDef { name: f.name.text.clone(), key, columns });
        }
        StoreDef { name: name.into(), kind: store_kind.text.clone(), tables }
    }

    /// The machines on a store's columns (`machine OrderState for db.orders.state`).
    pub(super) fn machines_on(&mut self, store: ItemId, store_name: &str) -> Vec<MachineDef> {
        let mut out = Vec::new();
        for f in self.an.file_ids() {
            for item in &self.an.file(f).parse.file.items {
                let ast::ItemKind::Machine { name, target: Some(t), transitions } = &item.kind else { continue };
                let segs = names_of(t);
                let [s, table, column] = &segs[..] else { continue };
                if !matches!(self.an.resolve_segs(f, &[s.as_str()]), Some(Sym::Item(i)) if i == store) {
                    continue;
                }
                let mut pairs = Vec::new();
                for tr in transitions {
                    for to in &tr.to {
                        pairs.push((tr.from.text.clone(), to.text.clone()));
                    }
                }
                // Every state: the enum's variants if the machine names one, else those in
                // the transitions.
                let mut states: Vec<String> = match self.an.resolve_segs(f, &[name.text.as_str()]) {
                    Some(Sym::Item(e)) => match &self.an.item(e).kind {
                        ast::ItemKind::Enum { variants, .. } => variants.iter().map(|v| v.name.text.clone()).collect(),
                        _ => Vec::new(),
                    },
                    _ => Vec::new(),
                };
                if states.is_empty() {
                    for (a, b) in &pairs {
                        for x in [a, b] {
                            if !states.contains(x) {
                                states.push(x.clone());
                            }
                        }
                    }
                }
                let initial = states.into_iter().filter(|st| !pairs.iter().any(|(_, b)| b == st)).collect();
                out.push(MachineDef {
                    name: name.text.clone(),
                    store: store_name.into(),
                    table: table.clone(),
                    column: column.clone(),
                    transitions: pairs,
                    initial,
                });
            }
        }
        out
    }

    /// Every component whose effects let it write one of the store's tables.
    pub(super) fn writers_of(&mut self, store: ItemId) {
        for f in self.an.file_ids() {
            for (idx, item) in self.an.file(f).parse.file.items.iter().enumerate() {
                let ast::ItemKind::Iface { kind: ast::IfaceKind::Component, members, .. } = &item.kind else {
                    continue;
                };
                let writes = members.iter().any(|m| match m {
                    Member::Effects(e) => self.writes(f, e).iter().any(|(s, _)| *s == store),
                    _ => false,
                });
                if writes {
                    let id = ItemId { file: f, idx: idx as u32 };
                    let q = self.qname(id);
                    self.need.need_iface(q, id);
                }
            }
        }
    }

    /// The components that provide an interface (or the component itself).
    pub(super) fn providers(&self, iface: ItemId) -> Vec<ItemId> {
        if let ast::ItemKind::Iface { kind: ast::IfaceKind::Component, .. } = self.an.item(iface).kind {
            return vec![iface];
        }
        let mut out = Vec::new();
        for f in self.an.file_ids() {
            for (idx, item) in self.an.file(f).parse.file.items.iter().enumerate() {
                let ast::ItemKind::Iface { kind: ast::IfaceKind::Component, members, .. } = &item.kind else {
                    continue;
                };
                let provides = members.iter().any(|m| match m {
                    Member::Provides(ps) => {
                        ps.iter().any(|p| matches!(self.an.resolve_path(f, p), Some(Sym::Item(i)) if i == iface))
                    }
                    _ => false,
                });
                if provides {
                    out.push(ItemId { file: f, idx: idx as u32 });
                }
            }
        }
        out
    }
}

fn prim_ty(t: &Type) -> Option<Ty> {
    match t {
        Type::Prim { name } => Some(Ty::Prim(name.clone())),
        _ => None,
    }
}

fn is_numeric(t: &Type) -> bool {
    matches!(t, Type::Prim { name } if ["i32", "i64", "u32", "u64", "f64", "decimal", "duration"].contains(&name.as_str()))
}

/// `db.orders.state` as `["db", "orders", "state"]`.
fn names_of(e: &ast::Expr) -> Vec<String> {
    match &e.kind {
        ExprKind::Path(p) => p.segs.iter().map(|s| s.text.clone()).collect(),
        ExprKind::Field(of, name) => {
            let mut v = names_of(of);
            v.push(name.text.clone());
            v
        }
        _ => Vec::new(),
    }
}
