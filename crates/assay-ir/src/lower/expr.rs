//! Lowering expressions and patterns.

use super::{Cx, Loc, Lw, INTS};
use crate::*;
use assay_check::analysis::{ItemId, Sym, Ty};
use assay_syntax::ast::{self, BinOp, ExprKind};

type Adopt = (Ty, Option<String>);

impl<'a, 'n> Lw<'a, 'n> {
    fn info_ty(&self, e: &ast::Expr) -> Ty {
        self.types.get(e.span).map(|i| i.ty.clone()).unwrap_or(Ty::Unknown)
    }

    /// The context a literal sub-expression inherits: its own adopted type, else the parent's.
    fn adoption(&self, e: &ast::Expr, adopt: Option<&Adopt>) -> Option<Adopt> {
        match self.types.get(e.span) {
            Some(i) if i.adopted.is_some() => {
                let (t, u) = i.adopted.clone().unwrap();
                Some((t, u.filter(|u| !u.is_one()).map(|u| u.canonical())))
            }
            _ => adopt.cloned(),
        }
    }

    fn is_lit(&self, e: &ast::Expr) -> bool {
        match &e.kind {
            ExprKind::Number(_) | ExprKind::NumberUnit(_) => true,
            ExprKind::Neg(x) => self.is_lit(x),
            ExprKind::Paren(a) if a.len() == 1 => self.is_lit(&a[0].value),
            ExprKind::Binary(op, a, b) if !matches!(op, BinOp::And | BinOp::Or) => self.is_lit(a) && self.is_lit(b),
            _ => false,
        }
    }

    fn number(&self, e: &ast::Expr, text: &str, adopt: Option<&Adopt>) -> Expr {
        let adopt = self.adoption(e, adopt);
        let (digits, own_unit) = match text.find('[') {
            Some(i) => (
                &text[..i],
                self.types.get(e.span).and_then(|x| x.unit.clone()).filter(|u| !u.is_one()).map(|u| u.canonical()),
            ),
            None => (text, None),
        };
        let digits = digits.replace('_', "");
        let float_text = digits.contains(['.', 'e', 'E']);
        let value = match adopt.as_ref().map(|(t, _)| t) {
            Some(Ty::Prim(p)) if p == "decimal" => Lit::Decimal(digits),
            Some(Ty::Prim(p)) if p == "f64" || p == "duration" => Lit::Float(digits),
            Some(Ty::Prim(p)) if INTS.contains(&p.as_str()) && !float_text => Lit::Int(digits),
            _ if float_text || own_unit.is_some() => Lit::Float(digits),
            _ => Lit::Int(digits),
        };
        let unit = own_unit.or_else(|| adopt.and_then(|(_, u)| u));
        Expr::Lit { value, unit }
    }

    pub(super) fn expr(&mut self, e: &ast::Expr, cx: &Cx) -> Expr {
        self.expr_u(e, cx, true, None)
    }

    /// `unwrap`: a fallible call's `Err` fails the case (everywhere but the left of `is`).
    pub(super) fn expr_u(&mut self, e: &ast::Expr, cx: &Cx, unwrap: bool, adopt: Option<&Adopt>) -> Expr {
        // Literal arithmetic passes its context down to its literals.
        let child_adopt = if self.is_lit(e) { self.adoption(e, adopt) } else { None };
        let adopt = child_adopt.as_ref();
        let bx = |x: Expr| Box::new(x);
        match &e.kind {
            ExprKind::Number(s) | ExprKind::NumberUnit(s) => self.number(e, s, adopt),
            ExprKind::Str(s) => Expr::Lit { value: Lit::Text(s.clone()), unit: None },
            ExprKind::Bool(b) => Expr::Lit { value: Lit::Bool(*b), unit: None },
            ExprKind::Path(p) => {
                if p.segs.len() == 1 {
                    let n = &p.segs[0].text;
                    match cx.local(n) {
                        Some(Loc::Var) => return Expr::var(n),
                        Some(Loc::Param) => return Expr::Param { name: n.clone() },
                        Some(Loc::Op { on, owner }) => {
                            let (on, owner) = (on.clone(), *owner);
                            return Expr::OpRef { on: on.map(Box::new), owner: self.qname(owner), name: n.clone() };
                        }
                        None => {}
                    }
                }
                self.sym(p, self.an.resolve_path(self.file, p))
            }
            ExprKind::Record { path, fields } => {
                let rec = match path {
                    Some(p) => match self.an.resolve_path(self.file, p) {
                        Some(Sym::Item(id)) => Some(id),
                        _ => None,
                    },
                    None => match self.info_ty(e) {
                        Ty::Record(id) => Some(id),
                        _ => None,
                    },
                };
                self.record(rec, fields, cx)
            }
            ExprKind::RowField(n) => {
                let row = cx.rows.last().cloned().unwrap_or_else(|| "it".into());
                Expr::Field { of: bx(Expr::var(&row)), name: n.text.clone() }
            }
            ExprKind::Paren(args) if args.len() == 1 => self.expr_u(&args[0].value, cx, unwrap, adopt),
            ExprKind::Paren(args) => Expr::Tuple { items: args.iter().map(|a| self.expr(&a.value, cx)).collect() },
            ExprKind::List(xs) => Expr::List { items: xs.iter().map(|x| self.expr(x, cx)).collect() },
            ExprKind::Field(r, n) => {
                if let Ty::Op { owner, name } = self.info_ty(e) {
                    let on = self.expr(r, cx);
                    let on = if matches!(on, Expr::Item { .. } | Expr::Var { .. } | Expr::Param { .. }) {
                        Some(bx(on))
                    } else {
                        None
                    };
                    return Expr::OpRef { on, owner: self.qname(owner), name };
                }
                let of = bx(self.expr(r, cx));
                match self.info_ty(r) {
                    Ty::List(_) | Ty::Set(_) => Expr::Project { of, name: n.text.clone() },
                    _ => Expr::Field { of, name: n.text.clone() },
                }
            }
            ExprKind::Call(f, args) => self.call(e, f, args, cx, unwrap),
            ExprKind::Update(r, fields) => {
                let of = bx(self.expr(r, cx));
                Expr::Update {
                    of,
                    fields: fields
                        .iter()
                        .map(|(n, x)| Named { name: n.text.clone(), value: self.expr(x, cx) })
                        .collect(),
                }
            }
            ExprKind::Neg(x) => match self.expr_u(x, cx, true, adopt) {
                Expr::Lit { value: Lit::Int(s), unit } => Expr::Lit { value: Lit::Int(format!("-{s}")), unit },
                Expr::Lit { value: Lit::Float(s), unit } => Expr::Lit { value: Lit::Float(format!("-{s}")), unit },
                Expr::Lit { value: Lit::Decimal(s), unit } => Expr::Lit { value: Lit::Decimal(format!("-{s}")), unit },
                x => Expr::Neg { x: bx(x) },
            },
            ExprKind::Not(x) => Expr::Not { x: bx(self.expr(x, cx)) },
            ExprKind::Binary(op @ (BinOp::And | BinOp::Or), a, b) => {
                let and = *op == BinOp::And;
                let mut items = Vec::new();
                for x in [self.expr(a, cx), self.expr(b, cx)] {
                    match x {
                        Expr::And { items: xs } if and => items.extend(xs),
                        Expr::Or { items: xs } if !and => items.extend(xs),
                        x => items.push(x),
                    }
                }
                if and {
                    Expr::And { items }
                } else {
                    Expr::Or { items }
                }
            }
            ExprKind::Binary(op, a, b) => {
                let arith = match op {
                    BinOp::Add => ArithOp::Add,
                    BinOp::Sub => ArithOp::Sub,
                    BinOp::Mul => ArithOp::Mul,
                    BinOp::Div => ArithOp::Div,
                    BinOp::Rem => ArithOp::Rem,
                    _ => ArithOp::Pow,
                };
                let la = self.expr_u(a, cx, true, adopt);
                // In literal arithmetic, only the first factor carries the unit.
                let rhs_adopt = if matches!(arith, ArithOp::Mul | ArithOp::Div | ArithOp::Pow) {
                    adopt.map(|(t, _)| (t.clone(), None))
                } else {
                    adopt.cloned()
                };
                let lb = self.expr_u(b, cx, true, rhs_adopt.as_ref());
                Expr::Arith { arith, a: bx(la), b: bx(lb) }
            }
            ExprKind::Compare(xs, ops) => {
                let vs: Vec<Expr> = xs.iter().map(|x| self.expr(x, cx)).collect();
                let mut items = Vec::new();
                for (i, op) in ops.iter().enumerate() {
                    let tolerant = cx.tol && (self.inexact(&xs[i]) || self.inexact(&xs[i + 1]));
                    items.push(Expr::Cmp {
                        cmp: cmp_op(*op),
                        a: bx(vs[i].clone()),
                        b: bx(vs[i + 1].clone()),
                        tolerant,
                    });
                }
                if items.len() == 1 {
                    items.pop().unwrap()
                } else {
                    Expr::And { items }
                }
            }
            ExprKind::Is(x, p) => {
                let value = bx(self.expr_u(x, cx, false, None));
                Expr::Is { value, pattern: self.pattern(p, cx) }
            }
            ExprKind::In(a, b) => Expr::In { value: bx(self.expr(a, cx)), coll: bx(self.expr(b, cx)) },
            ExprKind::Range { lo, hi, inclusive } => {
                let lo = lo.as_ref().map(|x| bx(self.expr(x, cx)));
                Expr::Range { lo, hi: hi.as_ref().map(|x| bx(self.expr(x, cx))), inclusive: *inclusive }
            }
            ExprKind::Filter(c, p) => {
                let coll = bx(self.expr(c, cx));
                let row = if cx.rows.is_empty() { "it".to_string() } else { format!("it{}", cx.rows.len() + 1) };
                let mut inner = cx.clone();
                inner.rows.push(row.clone());
                Expr::Filter { coll, row, pred: bx(self.expr(p, &inner)) }
            }
            ExprKind::Forall { var, coll, filter, body } => {
                let coll = bx(self.expr(coll, cx));
                let mut inner = cx.clone();
                inner.bind(&var.text);
                let body = self.expr(body, &inner);
                let pred = match filter {
                    Some(f) => Expr::Implies { a: bx(self.expr(f, &inner)), b: bx(body) },
                    None => body,
                };
                Expr::Forall { var: var.text.clone(), coll, pred: bx(pred) }
            }
            ExprKind::Implies(a, b) => {
                let la = self.expr(a, cx);
                let mut inner = cx.clone();
                bind_is(&la, &mut inner);
                Expr::Implies { a: bx(la), b: bx(self.expr(b, &inner)) }
            }
            // An action's result isn't used, so its `Err` doesn't fail the case.
            ExprKind::Then(a, b) => {
                Expr::Then { action: bx(self.expr_u(a, cx, false, None)), check: bx(self.expr(b, cx)) }
            }
            ExprKind::Error => Expr::Unknown { text: self.src(e.span) },
        }
    }

    /// Whether a value is compared within a tolerance: `f64` and `decimal`.
    fn inexact(&self, e: &ast::Expr) -> bool {
        let t = match self.types.get(e.span) {
            Some(i) if i.lit => i.adopted.as_ref().map(|(t, _)| t.clone()).unwrap_or_else(|| i.ty.clone()),
            Some(i) => i.ty.clone(),
            None => Ty::Unknown,
        };
        let inner = match &t {
            Ty::Option(x) | Ty::Result(x, _) => (**x).clone(),
            t => t.clone(),
        };
        matches!(inner, Ty::Prim(p) if p == "f64" || p == "decimal")
    }

    fn sym(&mut self, p: &ast::Path, sym: Option<Sym>) -> Expr {
        match sym {
            Some(Sym::Variant { item, idx }) => {
                let name = match &self.an.item(item).kind {
                    ast::ItemKind::Enum { variants, .. } => {
                        variants.get(idx as usize).map_or_else(|| p.last().text.clone(), |v| v.name.text.clone())
                    }
                    _ => p.last().text.clone(),
                };
                let ty = self.qname(item);
                self.need.need_type(ty.clone(), item);
                Expr::Variant { ty, name, args: Vec::new() }
            }
            Some(Sym::Item(id)) => {
                let q = self.qname(id);
                let kind = item_kind(&self.an.item(id).kind);
                match self.an.item(id).kind {
                    ast::ItemKind::Iface { .. } => self.need.need_iface(q.clone(), id),
                    ast::ItemKind::Store { .. } => {
                        self.need.stores.insert(q.clone(), id);
                    }
                    _ => {}
                }
                Expr::Item { name: q, kind }
            }
            Some(Sym::Frame(_)) => Expr::Item { name: p.text(), kind: ItemKind::Table },
            Some(Sym::Std(n)) if n == "None" => {
                Expr::Variant { ty: "Option".into(), name: "None".into(), args: Vec::new() }
            }
            Some(Sym::Std(n)) => Expr::Std { name: n, args: Vec::new(), named: Vec::new() },
            Some(Sym::BuiltinType(n)) => Expr::Item { name: n, kind: ItemKind::Type },
            _ => Expr::Unknown { text: p.text() },
        }
    }

    /// A record, every field in declaration order.
    fn record(&mut self, rec: Option<ItemId>, fields: &[(ast::Name, ast::Expr)], cx: &Cx) -> Expr {
        let lowered: Vec<Named> =
            fields.iter().map(|(n, x)| Named { name: n.text.clone(), value: self.expr(x, cx) }).collect();
        let Some(id) = rec else { return Expr::Record { ty: None, fields: lowered } };
        let ast::ItemKind::Record { fields: decl, .. } = &self.an.item(id).kind else {
            return Expr::Record { ty: None, fields: lowered };
        };
        let ty = self.qname(id);
        self.need.need_type(ty.clone(), id);
        let mut ordered: Vec<Named> = Vec::new();
        for d in decl {
            if let Some(f) = lowered.iter().find(|f| f.name == d.name.text) {
                ordered.push(f.clone());
            }
        }
        // Fields the record doesn't declare (an open record) keep their written order.
        ordered.extend(lowered.into_iter().filter(|f| !decl.iter().any(|d| d.name.text == f.name)));
        Expr::Record { ty: Some(ty), fields: ordered }
    }

    fn call(&mut self, e: &ast::Expr, f: &ast::Expr, args: &[ast::Arg], cx: &Cx, unwrap: bool) -> Expr {
        // An operation in scope by its bare name.
        if let ExprKind::Path(p) = &f.kind {
            if p.segs.len() == 1 {
                if let Some(Loc::Op { on, owner }) = cx.local(&p.segs[0].text) {
                    let (on, owner) = (on.clone(), *owner);
                    return self.op_call(on, owner, &p.segs[0].text, args, cx, unwrap);
                }
            }
        }
        match self.info_ty(f) {
            Ty::Op { owner, name } => {
                let on = match &f.kind {
                    ExprKind::Field(r, _) => Some(self.expr(r, cx)),
                    _ => None,
                };
                self.op_call(on, owner, &name, args, cx, unwrap)
            }
            Ty::Record(id) if !matches!(f.kind, ExprKind::Record { .. }) => {
                // By position, in declaration order.
                let names: Vec<ast::Name> = match &self.an.item(id).kind {
                    ast::ItemKind::Record { fields, .. } => fields.iter().map(|f| f.name.clone()).collect(),
                    _ => Vec::new(),
                };
                let fields: Vec<(ast::Name, ast::Expr)> =
                    names.into_iter().zip(args.iter().map(|a| a.value.clone())).collect();
                self.record(Some(id), &fields, cx)
            }
            Ty::Enum(item) => {
                let ExprKind::Path(p) = &f.kind else { return Expr::Unknown { text: self.src(e.span) } };
                let ty = self.qname(item);
                self.need.need_type(ty.clone(), item);
                Expr::Variant {
                    ty,
                    name: p.last().text.clone(),
                    args: args.iter().map(|x| self.expr(&x.value, cx)).collect(),
                }
            }
            Ty::StdFn(n) => self.std(e, &n, args, cx),
            // `date("…")`, `timestamp("…")`, `duration("…")`: a type name used as its std constructor.
            Ty::Prim(n) if assay_check::vocab::vocab().std(&n).is_some() => self.std(e, &n, args, cx),
            _ => Expr::Unknown { text: self.src(e.span) },
        }
    }

    fn op_call(
        &mut self,
        on: Option<Expr>,
        owner: ItemId,
        name: &str,
        args: &[ast::Arg],
        cx: &Cx,
        unwrap: bool,
    ) -> Expr {
        let Some((o, sig)) = self.an.find_op(owner, name) else {
            return Expr::Unknown { text: name.into() };
        };
        let params: Vec<String> = sig.params.iter().map(|p| p.name.text.clone()).collect();
        let fallible = matches!(sig.ret.as_ref().map(|r| &r.base), Some(ast::TypeRef::Path { path, .. }) if path.text() == "Result");
        // Named arguments go to their parameter's place.
        let mut slots: Vec<Option<Expr>> = vec![None; params.len().max(args.len())];
        for (i, a) in args.iter().enumerate() {
            let at = a.name.as_ref().and_then(|n| params.iter().position(|p| *p == n.text)).unwrap_or(i);
            let v = self.expr(&a.value, cx);
            if at < slots.len() {
                slots[at] = Some(v);
            }
        }
        let args = slots.into_iter().map(|s| s.unwrap_or(Expr::Unknown { text: "missing".into() })).collect();
        let owner_q = self.qname(o);
        if matches!(self.an.item(o).kind, ast::ItemKind::Iface { .. } | ast::ItemKind::Sketch { .. }) {
            self.need.need_iface(owner_q.clone(), o);
        }
        Expr::Call {
            on: on.map(Box::new),
            owner: owner_q,
            name: name.into(),
            args,
            fallible,
            unwrap: fallible && unwrap,
        }
    }

    fn std(&mut self, e: &ast::Expr, n: &str, args: &[ast::Arg], cx: &Cx) -> Expr {
        let pos: Vec<&ast::Expr> = args.iter().filter(|a| a.name.is_none()).map(|a| &a.value).collect();
        match (n, pos.len()) {
            ("increasing" | "decreasing" | "convex" | "concave", 2) => {
                let rel = match n {
                    "increasing" => Rel::Increasing,
                    "decreasing" => Rel::Decreasing,
                    "convex" => Rel::Convex,
                    _ => Rel::Concave,
                };
                match self.vary(e, pos[0], &[pos[1]], cx, false) {
                    Some((var, mut at, f)) => Expr::Rel { rel, var, at: Box::new(at.remove(0)), f: Box::new(f) },
                    None => Expr::Unknown { text: self.src(e.span) },
                }
            }
            ("slope", 2) => match self.vary(e, pos[0], &[pos[1]], cx, false) {
                Some((var, mut at, f)) => Expr::Slope { var, at: Box::new(at.remove(0)), f: Box::new(f) },
                None => Expr::Unknown { text: self.src(e.span) },
            },
            ("homogeneous", k) if k >= 2 => match self.vary(e, pos[0], &pos[1..], cx, true) {
                Some((var, at, f)) => Expr::Homogeneous { var, at, f: Box::new(f) },
                None => Expr::Unknown { text: self.src(e.span) },
            },
            ("Ok" | "Err", 1) => {
                Expr::Variant { ty: "Result".into(), name: n.into(), args: vec![self.expr(pos[0], cx)] }
            }
            ("Some", 1) => Expr::Variant { ty: "Option".into(), name: n.into(), args: vec![self.expr(pos[0], cx)] },
            // Actions run together: their results aren't used.
            ("concurrently", _) => Expr::Std {
                name: n.into(),
                args: pos.iter().map(|x| self.expr_u(x, cx, false, None)).collect(),
                named: Vec::new(),
            },
            _ => {
                let a = pos.iter().map(|x| self.expr(x, cx)).collect();
                let named = args
                    .iter()
                    .filter_map(|x| x.name.as_ref().map(|nm| (nm, &x.value)))
                    .map(|(nm, v)| Named { name: nm.text.clone(), value: self.expr(v, cx) })
                    .collect();
                Expr::Std { name: n.into(), args: a, named }
            }
        }
    }

    pub(super) fn pattern(&mut self, p: &ast::Pattern, cx: &Cx) -> Pat {
        match p {
            ast::Pattern::Wild(_) => Pat::Wild,
            ast::Pattern::Lit(x) => Pat::Lit { value: Box::new(self.expr(x, cx)) },
            ast::Pattern::Path { path, args } => {
                let n = path.last().text.clone();
                if path.segs.len() == 1 && args.is_empty() && n.chars().next().is_some_and(|c| c.is_lowercase()) {
                    return Pat::Bind { name: n };
                }
                let sub: Vec<Pat> = args.iter().map(|a| self.pattern(a, cx)).collect();
                match n.as_str() {
                    "Ok" | "Err" if path.segs.len() == 1 => Pat::Variant { ty: "Result".into(), name: n, args: sub },
                    "Some" | "None" if path.segs.len() == 1 => Pat::Variant { ty: "Option".into(), name: n, args: sub },
                    _ => match self.an.resolve_path(self.file, path) {
                        Some(Sym::Variant { item, .. }) => {
                            let ty = self.qname(item);
                            self.need.need_type(ty.clone(), item);
                            Pat::Variant { ty, name: n, args: sub }
                        }
                        _ => Pat::Variant { ty: "?".into(), name: n, args: sub },
                    },
                }
            }
        }
    }
}

fn item_kind(k: &ast::ItemKind) -> ItemKind {
    match k {
        ast::ItemKind::Unit { .. } => ItemKind::Unit,
        ast::ItemKind::Type { .. } => ItemKind::Type,
        ast::ItemKind::Record { .. } => ItemKind::Record,
        ast::ItemKind::Enum { .. } => ItemKind::Enum,
        ast::ItemKind::Iface { kind: ast::IfaceKind::Interface, .. } => ItemKind::Interface,
        ast::ItemKind::Iface { kind: ast::IfaceKind::External, .. } => ItemKind::External,
        ast::ItemKind::Iface { kind: ast::IfaceKind::Component, .. } => ItemKind::Component,
        ast::ItemKind::Iface { kind: ast::IfaceKind::Surface, .. } => ItemKind::Surface,
        ast::ItemKind::Iface { kind: ast::IfaceKind::View, .. } => ItemKind::View,
        ast::ItemKind::Subsystem { .. } => ItemKind::Subsystem,
        ast::ItemKind::Store { .. } => ItemKind::Store,
        ast::ItemKind::Frame(_) => ItemKind::Frame,
        ast::ItemKind::Machine { .. } => ItemKind::Machine,
        ast::ItemKind::Invariants { .. } => ItemKind::Invariants,
        ast::ItemKind::Laws(_) => ItemKind::Laws,
        ast::ItemKind::Formula { .. } => ItemKind::Formula,
        ast::ItemKind::Rules { .. } => ItemKind::Rules,
        ast::ItemKind::Budgets { .. } => ItemKind::Budgets,
        ast::ItemKind::Sketch { .. } => ItemKind::Sketch,
        ast::ItemKind::Open { .. } => ItemKind::Open,
        ast::ItemKind::Free { .. } => ItemKind::Free,
        ast::ItemKind::Bind { .. } => ItemKind::Bind,
    }
}

fn cmp_op(op: ast::CmpOp) -> CmpOp {
    match op {
        ast::CmpOp::Eq => CmpOp::Eq,
        ast::CmpOp::Ne => CmpOp::Ne,
        ast::CmpOp::Lt => CmpOp::Lt,
        ast::CmpOp::Le => CmpOp::Le,
        ast::CmpOp::Gt => CmpOp::Gt,
        ast::CmpOp::Ge => CmpOp::Ge,
    }
}

/// Names a pattern binds.
pub(super) fn bind_pat(p: &Pat, cx: &mut Cx) {
    match p {
        Pat::Bind { name } => cx.bind(name),
        Pat::Variant { args, .. } => args.iter().for_each(|a| bind_pat(a, cx)),
        _ => {}
    }
}

/// Names bound by `x is P` on the left of `=>`.
fn bind_is(e: &Expr, cx: &mut Cx) {
    match e {
        Expr::Is { pattern, .. } => bind_pat(pattern, cx),
        Expr::And { items } => items.iter().for_each(|x| bind_is(x, cx)),
        _ => {}
    }
}
