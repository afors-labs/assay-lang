//! Lowering checks: laws, invariants, budgets, formulas, sketches, and entries.

use super::expr::bind_pat;
use super::{Cx, Loc, Lw};
use crate::*;
use assay_check::analysis::{FileId, ItemId, Sym, Ty};
use assay_syntax::ast::{self, ExprKind, GivenValue, Member, Mod, Stmt};

/// What every check of one container shares.
#[derive(Clone)]
struct Base {
    kind: CheckKind,
    binders: Vec<Binder>,
    fixed: Vec<Fix>,
    refine: Vec<Refine>,
    assume: Vec<Expr>,
    under: Option<Under>,
    tol: Option<Vec<Tol>>,
    subject: Option<Subject>,
    /// A formula's operation inputs, for `reference` and `converges`.
    op_inputs: Vec<(String, FileId, ast::TypeExpr)>,
    sketch: bool,
}

impl Default for Base {
    fn default() -> Self {
        Base {
            kind: CheckKind::Law,
            binders: Vec::new(),
            fixed: Vec::new(),
            refine: Vec::new(),
            assume: Vec::new(),
            under: None,
            tol: None,
            subject: None,
            op_inputs: Vec::new(),
            sketch: false,
        }
    }
}

impl<'a, 'n> Lw<'a, 'n> {
    pub(super) fn file_checks(&mut self, out: &mut Vec<Check>) {
        let an = self.an;
        let items = &an.file(self.file).parse.file.items;
        for (idx, item) in items.iter().enumerate() {
            let id = ItemId { file: self.file, idx: idx as u32 };
            match &item.kind {
                ast::ItemKind::Laws(l) => self.laws(l, Cx::default(), out),
                ast::ItemKind::Invariants { tol, stmts } => {
                    let cx = Cx { tol: tol.is_some(), ..Cx::default() };
                    let tol = tol.as_ref().map(|t| self.tols(t, &cx));
                    self.stmts(stmts, cx, &Base { kind: CheckKind::Invariant, tol, ..Base::default() }, out);
                }
                ast::ItemKind::Budgets { stmts } => {
                    self.stmts(stmts, Cx::default(), &Base { kind: CheckKind::Budget, ..Base::default() }, out);
                }
                ast::ItemKind::Formula { target, op, stmts } => {
                    let mut cx = Cx::default();
                    let mut base = Base { kind: CheckKind::Example, ..Base::default() };
                    if let Some(Sym::Item(cid)) = self.an.resolve_path(self.file, target) {
                        let comp = self.qname(cid);
                        self.need.need_iface(comp.clone(), cid);
                        if let ast::ItemKind::Iface { members, .. } = &self.an.item(cid).kind {
                            for m in members {
                                if let Member::Param { name, .. } = m {
                                    cx.locals.push((name.text.clone(), Loc::Param));
                                }
                            }
                        }
                        if let Some((owner, sig)) = self.an.find_op(cid, &op.text) {
                            let on = Expr::Item { name: comp.clone(), kind: ItemKind::Component };
                            cx.locals.push((op.text.clone(), Loc::Op { on: Some(on), owner }));
                            // `reference` and `converges` run over the operation's inputs.
                            base.op_inputs =
                                sig.params.iter().map(|p| (p.name.text.clone(), owner.file, p.ty.clone())).collect();
                        }
                        base.subject = Some(Subject { component: comp, op: op.text.clone() });
                    }
                    self.stmts(stmts, cx, &base, out);
                }
                ast::ItemKind::Sketch { stmts, .. } => {
                    let mut cx = Cx::default();
                    for s in stmts {
                        if let Stmt::Fn(f) = s {
                            cx.locals.push((f.name.text.clone(), Loc::Op { on: None, owner: id }));
                        }
                    }
                    for s in stmts {
                        if let Stmt::Laws(inner) = s {
                            if let ast::ItemKind::Laws(l) = &inner.kind {
                                self.laws(l, cx.clone(), out);
                            }
                        }
                    }
                    self.stmts(stmts, cx, &Base { kind: CheckKind::Example, sketch: true, ..Base::default() }, out);
                }
                ast::ItemKind::Iface { .. } => self.promise_checks(id, out),
                ast::ItemKind::Rules { .. } => {
                    let o = self.origin(item.span.start);
                    self.note(format!(
                        "{}:{}: `rules` are checked against code facts (the binding), so they aren't lowered",
                        o.file, o.line
                    ));
                }
                _ => {}
            }
        }
    }

    fn laws(&mut self, l: &ast::Laws, mut cx: Cx, out: &mut Vec<Check>) {
        let mut binders = Vec::new();
        for b in &l.binders {
            match b {
                ast::Binder::Gen { name, ty, except } => {
                    let tr = self.type_ref(self.file, ty);
                    let iface = match self.an.resolve_type(self.file, ty) {
                        Ty::Iface(i) => Some(i),
                        _ => None,
                    };
                    match iface {
                        Some(i) => {
                            let excluded: Vec<ItemId> = except
                                .iter()
                                .filter_map(|p| match self.an.resolve_path(self.file, p) {
                                    Some(Sym::Item(c)) => Some(c),
                                    _ => None,
                                })
                                .collect();
                            let mut components = Vec::new();
                            for c in self.providers(i) {
                                if !excluded.contains(&c) {
                                    let q = self.qname(c);
                                    self.need.need_iface(q.clone(), c);
                                    components.push(q);
                                }
                            }
                            components.sort();
                            if components.is_empty() {
                                let o = self.origin(name.span.start);
                                let iname = self.an.item(i).kind.name().map(|n| n.text.clone()).unwrap_or_default();
                                self.note(format!(
                                    "{}:{}: no component provides `{iname}`, so the laws over `{}` have nothing to run against",
                                    o.file, o.line, name.text
                                ));
                            }
                            let iface = self.qname(i);
                            self.need.need_iface(iface.clone(), i);
                            binders.push(Binder::Impl { name: name.text.clone(), iface, components });
                        }
                        None => {
                            binders.push(Binder::Gen { name: name.text.clone(), ty: tr });
                            cx.gens.push(name.text.clone());
                        }
                    }
                }
                ast::Binder::Data { name, coll } => {
                    let coll = self.expr(coll, &cx);
                    binders.push(Binder::Data { name: name.text.clone(), coll });
                }
            }
            cx.bind(&b.name().text);
        }
        let mut base = Base { kind: CheckKind::Law, binders, ..Base::default() };
        for m in &l.mods {
            match m {
                Mod::Tol(t) => {
                    cx.tol = true;
                    base.tol = Some(self.tols(t, &cx));
                }
                Mod::Under(xs) => base.under = Some(self.under(xs)),
                _ => {}
            }
        }
        for m in &l.mods {
            match m {
                Mod::Given(gs) => {
                    let f = self.givens(gs, &mut cx);
                    base.fixed.extend(f);
                }
                Mod::Where(e) => {
                    let (r, a) = self.wheres(e, &cx);
                    base.refine.extend(r);
                    base.assume.extend(a);
                }
                _ => {}
            }
        }
        self.stmts(&l.stmts, cx, &base, out);
    }

    fn stmts(&mut self, stmts: &[Stmt], mut cx: Cx, base: &Base, out: &mut Vec<Check>) {
        for s in stmts {
            match s {
                Stmt::Let { name, value, .. } => {
                    let v = self.expr(value, &cx);
                    cx.lets.push((name.text.clone(), v));
                    cx.bind(&name.text);
                }
                Stmt::Entry(e) => {
                    if base.sketch && matches!(e.name.text.as_str(), "goal" | "skip") {
                        continue;
                    }
                    let c = self.entry(e, cx.clone(), base);
                    out.push(c);
                }
                _ => {}
            }
        }
    }

    fn entry(&mut self, e: &ast::Entry, mut cx: Cx, base: &Base) -> Check {
        let mut ck = Check {
            name: e.name.text.clone(),
            kind: base.kind,
            origin: self.origin(e.name.span.start),
            doc: e.doc.clone(),
            subject: base.subject.clone(),
            binders: base.binders.clone(),
            fixed: base.fixed.clone(),
            refine: base.refine.clone(),
            assume: base.assume.clone(),
            under: base.under.clone(),
            tol: base.tol.clone(),
            because: e.because.as_ref().map(|s| s.text.clone()),
            body: Expr::Unknown { text: String::new() },
        };
        if let Some(except) = &e.except {
            let excluded: Vec<String> = except
                .iter()
                .filter_map(|p| match self.an.resolve_path(self.file, p) {
                    Some(Sym::Item(c)) => Some(self.qname(c)),
                    _ => None,
                })
                .collect();
            for b in &mut ck.binders {
                if let Binder::Impl { components, .. } = b {
                    components.retain(|c| !excluded.contains(c));
                }
            }
        }
        // A `reference` or `converges` entry generates the operation's inputs, so its `where`
        // and `given` can name them.
        let over_inputs = matches!(&e.body.kind, ExprKind::Call(f, _)
            if matches!(&f.kind, ExprKind::Path(p) if matches!(p.text().as_str(), "reference" | "converges")));
        if over_inputs {
            for (n, ..) in &base.op_inputs {
                cx.gens.push(n.clone());
                cx.bind(n);
            }
        }
        if let Some(t) = &e.tol {
            cx.tol = true;
            ck.tol = Some(self.tols(t, &cx));
        }
        for m in &e.mods {
            if let Mod::Under(xs) = m {
                ck.under = Some(self.under(xs));
            }
        }
        for m in &e.mods {
            match m {
                Mod::Given(gs) => {
                    let f = self.givens(gs, &mut cx);
                    ck.fixed.extend(f);
                }
                Mod::Where(x) => {
                    let (r, a) = self.wheres(x, &cx);
                    ck.refine.extend(r);
                    ck.assume.extend(a);
                }
                _ => {}
            }
        }
        let body = self.expr(&e.body, &cx);
        if let Expr::Std { name, .. } = &body {
            let kind = match name.as_str() {
                "reference" => Some(CheckKind::Reference),
                "converges" => Some(CheckKind::Converges),
                _ => None,
            };
            if let Some(k) = kind {
                ck.kind = k;
                for (n, file, ty) in &base.op_inputs {
                    let ty = self.type_ref(*file, ty);
                    ck.binders.push(Binder::Gen { name: n.clone(), ty });
                }
            }
        }
        if ck.kind == CheckKind::Law && ck.binders.is_empty() {
            ck.kind = CheckKind::Example;
        }
        // The `let`s the body uses, innermost last.
        let mut body = body;
        for (name, value) in cx.lets.iter().rev() {
            if body.mentions(name) {
                body = Expr::Let { name: name.clone(), value: Box::new(value.clone()), body: Box::new(body) };
            }
        }
        ck.body = body;
        ck
    }

    fn tols(&mut self, xs: &[ast::Expr], cx: &Cx) -> Vec<Tol> {
        xs.iter()
            .map(|x| match &x.kind {
                ExprKind::Call(f, args) => {
                    let name = match &f.kind {
                        ExprKind::Path(p) => p.text(),
                        _ => String::new(),
                    };
                    let value =
                        args.first().map(|a| self.expr(&a.value, cx)).unwrap_or(Expr::Unknown { text: "?".into() });
                    match name.as_str() {
                        "abs" => Tol::Abs { value },
                        "rel" => Tol::Rel { value },
                        "ulps" => Tol::Ulps { value },
                        _ => Tol::Exact,
                    }
                }
                _ => Tol::Exact,
            })
            .collect()
    }

    fn under(&mut self, xs: &[ast::Expr]) -> Under {
        let mut u = Under { faults: Vec::new(), crash: false };
        for x in xs {
            match &x.kind {
                ExprKind::Path(p) if p.text() == "crash" => u.crash = true,
                ExprKind::Call(f, args) if matches!(&f.kind, ExprKind::Path(p) if p.text() == "faults") => {
                    for a in args {
                        if let ExprKind::Path(p) = &a.value.kind {
                            match self.an.resolve_path(self.file, p) {
                                Some(Sym::Item(i)) => u.faults.push(self.qname(i)),
                                _ => u.faults.push(p.text()),
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        u
    }

    fn givens(&mut self, gs: &[ast::Given], cx: &mut Cx) -> Vec<Fix> {
        let mut out = Vec::new();
        for g in gs {
            let path: Vec<String> = g.target.iter().map(|n| n.text.clone()).collect();
            match &g.value {
                GivenValue::Eq(x) => {
                    let value = self.expr(x, cx);
                    out.push(Fix::Value { path, value });
                }
                GivenValue::Is(p) => {
                    let pattern = self.pattern(p, cx);
                    bind_pat(&pattern, cx);
                    out.push(Fix::Shape { path, pattern });
                }
            }
        }
        out
    }

    /// `where` conditions: ordered range bounds of a generated input against a numeric,
    /// decimal, or date constant bound the generator; everything else (including `==`, `!=`,
    /// enum, bool, and string comparisons) stays in `assume` so it is never silently dropped.
    fn wheres(&mut self, e: &ast::Expr, cx: &Cx) -> (Vec<Refine>, Vec<Expr>) {
        let lowered = self.expr(e, cx);
        let items = match lowered {
            Expr::And { items } => items,
            x => vec![x],
        };
        let mut refine = Vec::new();
        let mut assume = Vec::new();
        for x in items {
            if let Expr::Cmp { cmp, a, b, .. } = &x {
                if matches!(cmp, CmpOp::Lt | CmpOp::Le | CmpOp::Gt | CmpOp::Ge) {
                    let gen_path = |e: &Expr| e.path().filter(|p| cx.gens.contains(&p[0]));
                    if let (Some(path), true) = (gen_path(a), is_range_const(b)) {
                        refine.push(Refine { path, op: *cmp, value: (**b).clone() });
                        continue;
                    }
                    if let (true, Some(path)) = (is_range_const(a), gen_path(b)) {
                        refine.push(Refine { path, op: cmp.flip(), value: (**a).clone() });
                        continue;
                    }
                }
            }
            assume.push(x);
        }
        (refine, assume)
    }
}

/// Whether `e` is an ordered bound constant: a number, decimal, or `date("…")` literal.
fn is_range_const(e: &Expr) -> bool {
    match e {
        Expr::Lit { value: Lit::Int(_) | Lit::Float(_) | Lit::Decimal(_), .. } => true,
        Expr::Neg { x } => is_range_const(x),
        Expr::Std { name, args, named } if name == "date" && named.is_empty() => {
            matches!(args.as_slice(), [Expr::Lit { value: Lit::Text(_), .. }])
        }
        _ => false,
    }
}
