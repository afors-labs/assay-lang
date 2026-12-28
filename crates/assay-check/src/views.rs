//! Checks on `view`s (reference §5.3). Every view gets them, with no laws to write:
//!
//! - **permitted** (`L006`): anyone who can open a view may perform what it offers. A view's
//!   `@requires` (with an action's own) must imply the `@requires` of every operation it
//!   `uses` or `@calls`.
//! - **valid** (`L007`): an action is only offered in states its operation allows. For an
//!   operation marked `@to(State)`, every state the action's `@when` admits must have a
//!   transition into `State` in the machine.
//!
//! Both are decided exactly: permissions are booleans, and states are an enum.

use crate::analysis::*;
use crate::diagnostics::{Diagnostic, Severity};
use assay_syntax::ast::*;
use assay_syntax::Span;
use std::collections::{HashMap, HashSet};

/// Workspace-wide navigation summary, cached lazily in `Analysis`.
pub(crate) struct ViewIndex {
    pub has_entry: bool,
    pub opened: HashSet<ItemId>,
}

impl ViewIndex {
    pub(crate) fn build(an: &Analysis) -> Self {
        let mut has_entry = false;
        let mut opened = HashSet::new();
        for fid in an.file_ids() {
            let items = &an.file(fid).parse.file.items;
            for (i, item) in items.iter().enumerate() {
                let ItemKind::Iface { kind: IfaceKind::View, members, .. } = &item.kind else { continue };
                let id = ItemId { file: fid, idx: i as u32 };
                if is_entry(an, id) {
                    has_entry = true;
                }
                for m in members {
                    if let Member::Fn(f) = m {
                        if let Some(target) = opens_target(an, fid, f) {
                            opened.insert(target);
                        }
                    }
                }
            }
        }
        ViewIndex { has_entry, opened }
    }
}

fn opens_target(an: &Analysis, file: FileId, f: &FnSig) -> Option<ItemId> {
    let e = attr(&f.attrs, "opens")?;
    as_path(e).and_then(|p| match an.resolve_path(file, &p) {
        Some(Sym::Item(t)) if matches!(an.item(t).kind, ItemKind::Iface { kind: IfaceKind::View, .. }) => Some(t),
        _ => None,
    })
}

/// A permission formula: `A`, `A && B`, `A || B`.
#[derive(Clone, Debug)]
pub enum Perm {
    Atom(String, Span),
    And(Vec<Perm>),
    Or(Vec<Perm>),
}

impl Perm {
    fn atoms<'a>(&'a self, out: &mut Vec<&'a str>) {
        match self {
            Perm::Atom(a, _) => {
                if !out.contains(&a.as_str()) {
                    out.push(a)
                }
            }
            Perm::And(xs) | Perm::Or(xs) => xs.iter().for_each(|x| x.atoms(out)),
        }
    }

    pub fn display(&self) -> String {
        match self {
            Perm::Atom(a, _) => a.clone(),
            Perm::And(xs) => xs.iter().map(|x| x.display()).collect::<Vec<_>>().join(" && "),
            Perm::Or(xs) => xs.iter().map(|x| x.display()).collect::<Vec<_>>().join(" || "),
        }
    }

    fn spans(&self, out: &mut Vec<(String, Span)>) {
        match self {
            Perm::Atom(a, s) => out.push((a.clone(), *s)),
            Perm::And(xs) | Perm::Or(xs) => xs.iter().for_each(|x| x.spans(out)),
        }
    }
}

fn perm_expr(e: &Expr) -> Option<Perm> {
    match &e.kind {
        ExprKind::Path(p) if p.segs.len() == 1 => Some(Perm::Atom(p.segs[0].text.clone(), p.segs[0].span)),
        ExprKind::Binary(BinOp::And, a, b) => Some(Perm::And(vec![perm_expr(a)?, perm_expr(b)?])),
        ExprKind::Binary(BinOp::Or, a, b) => Some(Perm::Or(vec![perm_expr(a)?, perm_expr(b)?])),
        ExprKind::Paren(args) if args.len() == 1 => perm_expr(&args[0].value),
        _ => None,
    }
}

/// The permission formula of every `@requires` in `attrs`, joined with `&&`.
pub fn requires(attrs: &[Attr]) -> Option<Perm> {
    let mut parts = Vec::new();
    for a in attrs.iter().filter(|a| a.name.text == "requires") {
        for arg in a.args.iter().flatten() {
            parts.extend(perm_expr(&arg.value));
        }
    }
    match parts.len() {
        0 => None,
        1 => parts.pop(),
        _ => Some(Perm::And(parts)),
    }
}

enum MaskPerm {
    Bit(u32),
    And(Vec<MaskPerm>),
    Or(Vec<MaskPerm>),
}

impl MaskPerm {
    fn compile(p: &Perm, atoms: &[&str]) -> Self {
        match p {
            Perm::Atom(a, _) => {
                let idx = atoms.iter().position(|x| *x == a.as_str()).expect("atom collected");
                MaskPerm::Bit(1u32 << idx)
            }
            Perm::And(xs) => MaskPerm::And(xs.iter().map(|x| Self::compile(x, atoms)).collect()),
            Perm::Or(xs) => MaskPerm::Or(xs.iter().map(|x| Self::compile(x, atoms)).collect()),
        }
    }

    fn eval(&self, mask: u32) -> bool {
        match self {
            MaskPerm::Bit(b) => mask & b != 0,
            MaskPerm::And(xs) => xs.iter().all(|x| x.eval(mask)),
            MaskPerm::Or(xs) => xs.iter().any(|x| x.eval(mask)),
        }
    }
}

/// A set of permissions under which `have` holds and `need` doesn't, if there is one.
fn counterexample<'a>(have: Option<&'a Perm>, need: &'a Perm) -> Option<Vec<&'a str>> {
    let mut atoms = Vec::new();
    if let Some(h) = have {
        h.atoms(&mut atoms);
    }
    need.atoms(&mut atoms);
    let n = atoms.len();
    if n > 16 {
        return None;
    }
    let have_m = have.map(|h| MaskPerm::compile(h, &atoms));
    let need_m = MaskPerm::compile(need, &atoms);
    let is_ce = |mask: u32| have_m.as_ref().is_none_or(|h| h.eval(mask)) && !need_m.eval(mask);
    let decode = |mask: u32| -> Vec<&'a str> {
        atoms.iter().enumerate().filter(|(i, _)| mask & (1u32 << i) != 0).map(|(_, a)| *a).collect()
    };
    // Smallest sets first (popcount 0, 1, 2, ...), so the example is the simplest one,
    // using Gosper's hack with zero heap allocations per mask.
    if is_ce(0) {
        return Some(Vec::new());
    }
    let limit = 1u32 << n;
    for k in 1..=n {
        let mut mask = (1u32 << k) - 1;
        while mask < limit {
            if is_ce(mask) {
                return Some(decode(mask));
            }
            let c = mask.isolate_lowest_one();
            let r = mask + c;
            mask = (((r ^ mask) >> 2) / c) | r;
        }
    }
    None
}

fn attr<'a>(attrs: &'a [Attr], name: &str) -> Option<&'a Expr> {
    attrs.iter().find(|a| a.name.text == name)?.args.as_ref()?.first().map(|a| &a.value)
}

/// What an operation of an interface requires: its own `@requires`, or the interface's. With
/// no operation, the interface's.
fn op_requires(an: &Analysis, owner: ItemId, f: Option<&FnSig>) -> Option<Perm> {
    f.and_then(|f| requires(&f.attrs)).or_else(|| match &an.item(owner).kind {
        ItemKind::Iface { .. } => requires(&an.item(owner).attrs),
        _ => None,
    })
}

fn held_text(held: &[&str]) -> String {
    if held.is_empty() {
        "no permissions".into()
    } else {
        format!("only {}", held.join(", "))
    }
}

pub fn check(an: &Analysis, file: FileId, id: ItemId, out: &mut Vec<Diagnostic>) {
    let item = an.item(id);
    let ItemKind::Iface { kind, name, members, .. } = &item.kind else { return };
    // Permission names must be declared (a `Permission` enum, say).
    let mut all_attrs: Vec<&Attr> = item.attrs.iter().collect();
    for m in members {
        if let Member::Fn(f) = m {
            all_attrs.extend(f.attrs.iter());
        }
    }
    for a in all_attrs.iter().filter(|a| a.name.text == "requires") {
        let mut names = Vec::new();
        for arg in a.args.iter().flatten() {
            match perm_expr(&arg.value) {
                Some(p) => p.spans(&mut names),
                None => out.push(diag(
                    arg.value.span,
                    Severity::Error,
                    "N001",
                    "`@requires` takes permission names joined by `&&` and `||`".into(),
                )),
            }
        }
        for (n, s) in names {
            if an.resolve_name(file, &n).is_none() {
                out.push(diag(
                    s,
                    Severity::Error,
                    "N001",
                    format!(
                        "permission `{n}` is not declared (declare it, for example as a variant of `enum Permission`)"
                    ),
                ));
            }
        }
    }
    if *kind != IfaceKind::View {
        return;
    }
    let ctx = view_context(an, file, id);

    // `uses X`: every operation of X is offered to anyone who opens the view.
    for m in members {
        let Member::Uses(paths) = m else { continue };
        for p in paths {
            let Some(Sym::Item(target)) = an.resolve_path(file, p) else { continue };
            let mut needs: Vec<(String, Perm)> =
                op_requires(an, target, None).map(|r| (String::new(), r)).into_iter().collect();
            for (owner, f) in an.ops(target) {
                if let Some(r) = op_requires(an, owner, Some(f)) {
                    needs.push((format!(".{}", f.name.text), r));
                }
            }
            for (op, need) in needs {
                if let Some(held) = counterexample(ctx.gate.as_ref(), &need) {
                    out.push(diag(
                        p.span,
                        Severity::Warning,
                        "L006",
                        format!(
                            "`{}` offers `{}{}`, which needs {}, but someone with {} can open `{}`. Gate the view, or make it an action with its own `@requires`.",
                            name.text,
                            p.text(),
                            op,
                            need.display(),
                            held_text(&held),
                            name.text
                        ),
                    ));
                    break;
                }
            }
        }
    }

    for f in members.iter().filter_map(|m| if let Member::Fn(f) = m { Some(f) } else { None }) {
        match action(an, file, &ctx, f) {
            None => {}
            Some(Err(d)) => out.push(d),
            Some(Ok(a)) => {
                if let (Some(need), Some(held)) = (&a.need, &a.gap) {
                    out.push(diag(
                        f.name.span,
                        Severity::Warning,
                        "L006",
                        format!(
                            "`{}` calls `{}`, which needs {}, but it's offered to someone with {}",
                            a.name,
                            a.call,
                            need.display(),
                            held_text(&held.iter().map(|s| s.as_str()).collect::<Vec<_>>())
                        ),
                    ));
                }
                if let Some(st) = &a.states {
                    if st.decided && !st.bad.is_empty() {
                        out.push(diag(
                            f.name.span,
                            Severity::Warning,
                            "L007",
                            if st.space.enum_id.is_some() {
                                format!(
                                    "`{}` is offered in {}, but {}",
                                    a.name,
                                    st.bad.join(", "),
                                    st.space.why(&a.call)
                                )
                            } else {
                                format!(
                                    "`{}` is offered when the flag is {}, but {}",
                                    a.name,
                                    st.bad.join(", "),
                                    st.space.why(&a.call)
                                )
                            },
                        ));
                    }
                }
            }
        }
    }
    for f in members.iter().filter_map(|m| if let Member::Fn(f) = m { Some(f) } else { None }) {
        if let Some(form) = form(an, file, &ctx, f) {
            out.extend(form.diags);
        }
    }
    links(an, file, id, &ctx, out);
}

// ------------------------------------------------------------------ forms

/// What a form sends: one row per input of the operation it calls, and per field it collects.
pub struct Form {
    pub name: String,
    pub span: Span,
    /// `@calls(…)` as written.
    pub call: String,
    pub rows: Vec<FormRow>,
    pub diags: Vec<Diagnostic>,
}

pub struct FormRow {
    /// The input, as the operation names it: `order`, or `input.amount` for a record's field.
    pub input: String,
    /// The input's type as declared, with its limits.
    pub input_ty: String,
    pub source: Source,
    /// Checks this row fails, as `(code, message)`.
    pub findings: Vec<(&'static str, String)>,
}

pub enum Source {
    /// A field of the form: its name and type as written.
    Field(String, String),
    /// From the page: one of the view's params.
    Page(String),
    /// Optional, and the form doesn't collect it.
    Omitted,
    Missing,
    /// A field the form collects that fills nothing (`input` is then empty).
    Unused(String, String),
}

/// The limits a type puts on a value and on its length (`@range`, and `@where` comparisons with
/// literals: `self > 0`, `len(self) <= 250`), through aliases.
#[derive(Clone, Debug, Default, PartialEq)]
struct Limits {
    value: Interval,
    len: Interval,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Interval {
    /// `(bound, inclusive)`.
    lo: Option<(f64, bool)>,
    hi: Option<(f64, bool)>,
}

impl Interval {
    fn meet_lo(&mut self, b: (f64, bool)) {
        if self.lo.is_none_or(|(v, inc)| b.0 > v || (b.0 == v && !b.1 && inc)) {
            self.lo = Some(b);
        }
    }

    fn meet_hi(&mut self, b: (f64, bool)) {
        if self.hi.is_none_or(|(v, inc)| b.0 < v || (b.0 == v && !b.1 && inc)) {
            self.hi = Some(b);
        }
    }

    /// Whether every value in `self` is in `other`.
    fn within(&self, other: &Interval) -> bool {
        let lo_ok = match (other.lo, self.lo) {
            (None, _) => true,
            (Some(_), None) => false,
            (Some((o, oi)), Some((s, si))) => s > o || (s == o && (oi || !si)),
        };
        let hi_ok = match (other.hi, self.hi) {
            (None, _) => true,
            (Some(_), None) => false,
            (Some((o, oi)), Some((s, si))) => s < o || (s == o && (oi || !si)),
        };
        lo_ok && hi_ok
    }

    fn is_open(&self) -> bool {
        self.lo.is_none() && self.hi.is_none()
    }

    fn show(&self, what: &str) -> String {
        let n = |v: f64| if v.fract() == 0.0 { format!("{}", v as i64) } else { v.to_string() };
        let lo = self.lo.map(|(v, i)| format!("{what} {} {}", if i { ">=" } else { ">" }, n(v)));
        let hi = self.hi.map(|(v, i)| format!("{what} {} {}", if i { "<=" } else { "<" }, n(v)));
        match (lo, hi) {
            (Some(a), Some(b)) => format!("{a} and {b}"),
            (Some(a), None) | (None, Some(a)) => a,
            (None, None) => format!("any {what}"),
        }
    }
}

pub(crate) fn number(e: &Expr) -> Option<f64> {
    match &e.kind {
        ExprKind::Number(s) => s.replace('_', "").parse().ok(),
        ExprKind::Neg(x) => number(x).map(|v| -v),
        ExprKind::Paren(a) if a.len() == 1 => number(&a[0].value),
        _ => None,
    }
}

impl Limits {
    fn add_attrs(&mut self, attrs: &[Attr]) {
        for a in attrs {
            let Some(arg) = a.args.as_ref().and_then(|x| x.first()) else { continue };
            match a.name.text.as_str() {
                "range" => {
                    if let ExprKind::Range { lo, hi, inclusive } = &arg.value.kind {
                        if let Some(v) = lo.as_deref().and_then(number) {
                            self.value.meet_lo((v, true));
                        }
                        if let Some(v) = hi.as_deref().and_then(number) {
                            self.value.meet_hi((v, *inclusive));
                        }
                    }
                }
                "where" => self.add_pred(&arg.value),
                _ => {}
            }
        }
    }

    /// `self > 0`, `0 < self <= 9`, `len(self) <= 250`, joined with `&&`.
    fn add_pred(&mut self, e: &Expr) {
        match &e.kind {
            ExprKind::Binary(BinOp::And, a, b) => {
                self.add_pred(a);
                self.add_pred(b);
            }
            ExprKind::Paren(a) if a.len() == 1 => self.add_pred(&a[0].value),
            ExprKind::Compare(xs, ops) => {
                for (i, op) in ops.iter().enumerate() {
                    let (l, r) = (&xs[i], &xs[i + 1]);
                    let (subject, v, op) = match (subject_of(l), number(r), subject_of(r), number(l)) {
                        (Some(s), Some(v), _, _) => (s, v, *op),
                        (_, _, Some(s), Some(v)) => (s, v, flip(*op)),
                        _ => continue,
                    };
                    let iv = if subject { &mut self.len } else { &mut self.value };
                    match op {
                        CmpOp::Gt => iv.meet_lo((v, false)),
                        CmpOp::Ge => iv.meet_lo((v, true)),
                        CmpOp::Lt => iv.meet_hi((v, false)),
                        CmpOp::Le => iv.meet_hi((v, true)),
                        CmpOp::Eq => {
                            iv.meet_lo((v, true));
                            iv.meet_hi((v, true));
                        }
                        CmpOp::Ne => {}
                    }
                }
            }
            _ => {}
        }
    }
}

/// `self` (false) or `len(self)` (true).
fn subject_of(e: &Expr) -> Option<bool> {
    match &e.kind {
        ExprKind::Path(p) if p.segs.len() == 1 && p.segs[0].text == "self" => Some(false),
        ExprKind::Call(f, args) if args.len() == 1 => match (&f.kind, subject_of(&args[0].value)) {
            (ExprKind::Path(p), Some(false)) if p.segs.len() == 1 && p.segs[0].text == "len" => Some(true),
            _ => None,
        },
        _ => None,
    }
}

fn flip(op: CmpOp) -> CmpOp {
    match op {
        CmpOp::Lt => CmpOp::Gt,
        CmpOp::Le => CmpOp::Ge,
        CmpOp::Gt => CmpOp::Lt,
        CmpOp::Ge => CmpOp::Le,
        o => o,
    }
}

/// The limits of a type as written in `file`, following aliases and `Option`.
fn limits(an: &Analysis, file: FileId, t: &TypeExpr, depth: u32) -> Limits {
    let mut l = Limits::default();
    l.add_attrs(&t.attrs);
    if depth > 8 {
        return l;
    }
    if let TypeRef::Path { path, args } = &t.base {
        if path.segs.len() == 1 && path.segs[0].text == "Option" {
            if let Some(a) = args.first() {
                let inner = limits(an, file, a, depth + 1);
                l.value_meet(&inner);
            }
        } else if let Some(Sym::Item(id)) = an.resolve_path(file, path) {
            if let ItemKind::Type { ty: Some(ty), .. } = &an.item(id).kind {
                let inner = limits(an, id.file, ty, depth + 1);
                l.value_meet(&inner);
            }
        }
    }
    l
}

impl Limits {
    fn value_meet(&mut self, o: &Limits) {
        for (mine, theirs) in [(&mut self.value, &o.value), (&mut self.len, &o.len)] {
            if let Some(b) = theirs.lo {
                mine.meet_lo(b);
            }
            if let Some(b) = theirs.hi {
                mine.meet_hi(b);
            }
        }
    }
}

fn is_option(t: &Ty) -> bool {
    matches!(t, Ty::Option(_))
}

fn strip_option(t: &Ty) -> &Ty {
    match t {
        Ty::Option(x) => x,
        t => t,
    }
}

/// Whether a value of this type is matched by type alone, not by name: rows, records, enums.
/// Two strings say nothing about each other.
fn matches_by_type(t: &Ty) -> bool {
    matches!(strip_option(t), Ty::Row(_) | Ty::Record(_) | Ty::Enum(_) | Ty::Opaque(_))
}

/// The form an action is: what it collects (its parameters) and how that, with the page's
/// params, fills the inputs of the operation it calls. `None` unless it calls an operation.
pub fn form(an: &Analysis, file: FileId, ctx: &ViewContext, f: &FnSig) -> Option<Form> {
    let call = attr(&f.attrs, "calls")?;
    let cp = as_path(call)?;
    let (owner, Some(op)) = resolve_op(an, file, &cp)? else { return None };
    let call_src = an.file(file).text[call.span.range()].to_string();
    let src = |file: FileId, t: &TypeExpr| an.file(file).text[t.span.range()].to_string();
    let fields: Vec<(&Field, Ty)> = f.params.iter().map(|p| (p, an.resolve_type(file, &p.ty))).collect();
    let mut used = vec![false; fields.len()];
    let mut rows = Vec::new();
    let mut diags = Vec::new();
    // The form's field for an input: by name, or by type for rows, records and enums.
    let find = |name: &str, want: &Ty, used: &[bool]| -> Option<usize> {
        fields.iter().position(|(p, _)| p.name.text == name).or_else(|| {
            if !matches_by_type(want) {
                return None;
            }
            fields.iter().enumerate().position(|(i, (_, t))| !used[i] && strip_option(t) == strip_option(want))
        })
    };
    let from_page = |name: &str, want: &Ty| -> Option<String> {
        ctx.scope
            .locals
            .iter()
            .find(|l| l.name == name || (matches_by_type(want) && strip_option(&l.ty) == strip_option(want)))
            .map(|l| l.name.clone())
    };
    // One input: `(path, declared type, its file)`.
    let check_input = |path: String,
                       ty: &TypeExpr,
                       tfile: FileId,
                       rows: &mut Vec<FormRow>,
                       diags: &mut Vec<Diagnostic>,
                       used: &mut Vec<bool>| {
        let want = an.resolve_type(tfile, ty);
        let last = path.rsplit('.').next().unwrap_or(&path).to_string();
        let mut findings: Vec<(&'static str, String)> = Vec::new();
        let source = if let Some(i) = find(&last, &want, used) {
            used[i] = true;
            let (p, got) = &fields[i];
            let pspan = p.name.span;
            if strip_option(got) != strip_option(&want) && *got != Ty::Unknown && want != Ty::Unknown {
                findings.push((
                    "T001",
                    format!(
                        "`{}` collects `{}` as `{}`, but `{}` takes `{}`",
                        f.name.text,
                        p.name.text,
                        an.display(got),
                        path,
                        an.display(&want)
                    ),
                ));
            } else if is_option(got) && !is_option(&want) {
                findings.push((
                    "L012",
                    format!(
                        "`{}` can be sent with `{}` left empty, but `{call_src}` requires `{path}`",
                        f.name.text, p.name.text
                    ),
                ));
            }
            let (have, need) = (limits(an, file, &p.ty, 0), limits(an, tfile, ty, 0));
            let typed_ok = findings.iter().all(|(c, _)| *c != "T001");
            for (h, n, what) in [
                (&have.value, &need.value, p.name.text.clone()),
                (&have.len, &need.len, format!("len({})", p.name.text)),
            ]
            .into_iter()
            .filter(|_| typed_ok)
            {
                if !n.is_open() && !h.within(n) {
                    let accepts = if h.is_open() { format!("any `{what}`") } else { format!("`{}`", h.show(&what)) };
                    findings.push((
                        "L014",
                        format!("`{}` accepts {accepts}, but `{call_src}` takes only `{}`", f.name.text, n.show(&what)),
                    ));
                }
            }
            for (code, msg) in &findings {
                let sev = if *code == "T001" { Severity::Error } else { Severity::Warning };
                diags.push(diag(pspan, sev, code, msg.clone()));
            }
            Source::Field(p.name.text.clone(), src(file, &p.ty))
        } else if let Some(n) = from_page(&last, &want) {
            Source::Page(n)
        } else if is_option(&want) {
            Source::Omitted
        } else {
            let msg = format!("`{}` sends `{call_src}` without `{path}`, which it requires: collect it as a parameter `{last}: {}`, or give the view a `param`", f.name.text, src(tfile, ty));
            findings.push(("N009", msg.clone()));
            diags.push(diag(f.name.span, Severity::Error, "N009", msg));
            Source::Missing
        };
        // An alias's limits aren't in its name: `Positive (> 0)`.
        let mut input_ty = src(tfile, ty);
        let lim = limits(an, tfile, ty, 0);
        if !input_ty.contains('@') {
            let shown: Vec<String> = [(&lim.value, "value"), (&lim.len, "length")]
                .iter()
                .filter(|(i, _)| !i.is_open())
                .map(|(i, w)| i.show(w))
                .collect();
            if !shown.is_empty() {
                input_ty = format!("{input_ty} ({})", shown.join(", "));
            }
        }
        rows.push(FormRow { input: path, input_ty, source, findings });
    };
    // Whether the form names any field of a record, at any depth.
    fn mentions(an: &Analysis, rid: ItemId, names: &[&str], depth: u32) -> bool {
        let ItemKind::Record { fields, .. } = &an.item(rid).kind else { return false };
        fields.iter().any(|x| {
            names.contains(&x.name.text.as_str())
                || (depth < 3 && matches!(strip_option(&an.resolve_type(rid.file, &x.ty)), Ty::Record(r) if mentions(an, *r, names, depth + 1)))
        })
    }
    let names: Vec<&str> = fields.iter().map(|(p, _)| p.name.text.as_str()).collect();
    // Inputs in order, `(path, type, its file, depth)`: a record not collected whole is filled
    // field by field, from the form or the page. An optional record is, only if the form
    // collects some of it.
    let mut work: Vec<(String, &TypeExpr, FileId, u32)> =
        op.params.iter().rev().map(|p| (p.name.text.clone(), &p.ty, owner.file, 0)).collect();
    while let Some((path, ty, tfile, depth)) = work.pop() {
        let want = an.resolve_type(tfile, ty);
        let last = path.rsplit('.').next().unwrap_or(&path).to_string();
        let expand = match strip_option(&want) {
            Ty::Record(rid) if depth < 3 && find(&last, &want, &used).is_none() => {
                let named = mentions(an, *rid, &names, 0);
                let ok = if is_option(&want) { named } else { named || from_page(&last, &want).is_none() };
                match &an.item(*rid).kind {
                    ItemKind::Record { fields: rf, .. } if ok => Some((*rid, rf)),
                    _ => None,
                }
            }
            _ => None,
        };
        match expand {
            Some((rid, rf)) => {
                for x in rf.iter().rev() {
                    work.push((format!("{path}.{}", x.name.text), &x.ty, rid.file, depth + 1));
                }
            }
            None => check_input(path, ty, tfile, &mut rows, &mut diags, &mut used),
        }
    }
    for (i, (p, _)) in fields.iter().enumerate() {
        if !used[i] {
            let msg = format!(
                "`{}` collects `{}`, but `{call_src}` has no input for it: what's entered there is dropped",
                f.name.text, p.name.text
            );
            diags.push(diag(p.name.span, Severity::Warning, "L013", msg.clone()));
            rows.push(FormRow {
                input: String::new(),
                input_ty: String::new(),
                source: Source::Unused(p.name.text.clone(), src(file, &p.ty)),
                findings: vec![("L013", msg)],
            });
        }
    }
    Some(Form { name: f.name.text.clone(), span: f.name.span, call: call_src, rows, diags })
}

/// The navigation checks for the links of one view, and whether anything opens it.
fn links(an: &Analysis, file: FileId, id: ItemId, ctx: &ViewContext, out: &mut Vec<Diagnostic>) {
    let ItemKind::Iface { name, members, .. } = &an.item(id).kind else { return };
    let mut view_links: Vec<(&FnSig, Link)> = Vec::new();
    for m in members {
        if let Member::Fn(f) = m {
            match link(an, file, ctx, f) {
                None => {}
                Some(Err(d)) => out.push(d),
                Some(Ok(l)) => view_links.push((f, l)),
            }
        }
    }
    let mut by_target: HashMap<ItemId, Vec<usize>> = HashMap::new();
    for (i, (_, l)) in view_links.iter().enumerate() {
        by_target.entry(l.target).or_default().push(i);
    }
    let mut target_ctxs: HashMap<ItemId, ViewContext<'_>> = HashMap::new();
    for (idx, (f, l)) in view_links.iter().enumerate() {
        let tname = an.item(l.target).kind.name().map(|n| n.text.clone()).unwrap_or_default();
        let tctx = target_ctxs.entry(l.target).or_insert_with(|| view_context(an, l.target.file, l.target));
        // L008: shown to people the target refuses.
        if let Some(gate) = &tctx.gate {
            if let Some(held) = counterexample(l.have.as_ref(), gate) {
                out.push(diag(l.span, Severity::Warning, "L008", format!("`{}` opens `{tname}`, which needs {}, but the link is shown to someone with {}: they get a page they can't open", l.name, gate.display(), held_text(&held))));
            }
        }
        // L009: the links to this target have their own gates, and the target lets in people
        // all of them hide it from. Taken together, on the first such link: three tiles each
        // gated differently may cover one page between them.
        let same = &by_target[&l.target];
        if same[0] == idx && same.iter().all(|&j| view_links[j].1.own.is_some()) {
            let owns: Vec<Perm> = same.iter().filter_map(|&j| view_links[j].1.own.clone()).collect();
            let shown = if owns.len() == 1 { owns[0].clone() } else { Perm::Or(owns) };
            if let Some(held) = counterexample(tctx.gate.as_ref(), &shown) {
                out.push(diag(l.span, Severity::Warning, "L009", format!("`{}` shows the link to `{tname}` only with {}, but someone with {} can open `{tname}` by its address. Gate `{tname}` the same way, or drop the link's `@requires`", l.name, shown.display(), held_text(&held))));
            }
        }
        // N008: every param of the target is filled, from the link's params or the view's.
        let ItemKind::Iface { members: tmembers, .. } = &an.item(l.target).kind else { continue };
        let mut scope = ctx.scope.clone();
        for p in &f.params {
            scope.locals.push(Local {
                name: p.name.text.clone(),
                ty: an.resolve_type(file, &p.ty),
                kind: LocalKind::Param,
                def: p.name.span,
                file,
            });
        }
        // A param is filled when the link (or its view) has it by name or type, or when it's a
        // row of a filled one: a `Fulfillment` has `order: Order`, so it comes with the order.
        // `@lists(x)` on the target: `x` is each row of a list it shows, not something it's
        // opened with.
        let listed: Vec<String> = an
            .item(l.target)
            .attrs
            .iter()
            .filter(|a| a.name.text == "lists")
            .flat_map(|a| a.args.iter().flatten().filter_map(|x| as_path(&x.value).map(|p| p.text())))
            .collect();
        let params: Vec<(&Name, &TypeExpr, Ty)> = tmembers
            .iter()
            .filter_map(|m| {
                if let Member::Param { name: pn, ty, .. } = m {
                    Some((pn, ty, an.resolve_type(l.target.file, ty)))
                } else {
                    None
                }
            })
            .filter(|(pn, _, _)| !listed.contains(&pn.text))
            .collect();
        let mut filled: Vec<Ty> = Vec::new();
        for (pn, _, want) in &params {
            if scope.locals.iter().any(|x| x.name == pn.text || (x.ty == *want && *want != Ty::Unknown)) {
                filled.push(want.clone());
            }
        }
        let row_of = |t: &Ty, pool: &[Ty], exclude: Option<&Ty>| -> bool {
            let Ty::Row(fr) = t else { return false };
            let ffile = match fr {
                FrameRef::Item(id) | FrameRef::InStore(id, _) => id.file,
            };
            let has = |target: &Ty| pool.iter().any(|p| exclude != Some(p) && p == target);
            an.frame(*fr).is_some_and(|frame| {
                frame.fields.iter().any(|f| match an.resolve_type(ffile, &f.ty) {
                    Ty::Option(x) => has(&x),
                    t => has(&t),
                })
            })
        };
        loop {
            let before = filled.len();
            for (_, _, want) in &params {
                if !filled.contains(want) && row_of(want, &filled, None) {
                    filled.push(want.clone());
                }
            }
            if filled.len() == before {
                break;
            }
        }
        // Report what the link must supply: not the rows that would come with it.
        let missing: Vec<Ty> =
            params.iter().filter(|(_, _, w)| !filled.contains(w)).map(|(_, _, w)| w.clone()).collect();
        let with_missing: Vec<Ty> = filled.iter().chain(missing.iter()).cloned().collect();
        for (pn, ty, want) in &params {
            if !filled.contains(want) && !row_of(want, &with_missing, Some(want)) {
                out.push(diag(
                    l.span,
                    Severity::Error,
                    "N008",
                    format!(
                        "`{}` opens `{tname}` without its `{}`: give the link a parameter `{}: {}`",
                        l.name,
                        pn.text,
                        pn.text,
                        &an.file(l.target.file).text[ty.span.range()]
                    ),
                ));
            }
        }
        // L010: followed in a state the target isn't shown in.
        let mut src: Vec<&Expr> = ctx.when.clone();
        src.extend(
            f.attrs.iter().filter(|a| a.name.text == "when").filter_map(|a| a.args.as_ref()?.first()).map(|a| &a.value),
        );
        let mut enums = Vec::new();
        for c in &tctx.when {
            enums_in(an, l.target.file, c, &mut enums);
        }
        for e in enums {
            let gap = link_state_gap(an, (file, &scope, &src), (l.target.file, &tctx.scope, &tctx.when), e);
            if !gap.is_empty() {
                out.push(diag(
                    l.span,
                    Severity::Warning,
                    "L010",
                    format!(
                        "`{}` can open `{tname}` in {}, but `{tname}` is only shown when {}",
                        l.name,
                        gap.join(", "),
                        tctx.when
                            .iter()
                            .map(|c| an.file(l.target.file).text[c.span.range()].to_string())
                            .collect::<Vec<_>>()
                            .join(" && ")
                    ),
                ));
            }
        }
    }
    // L011: once navigation is modelled (some view is an `@entry`), every view needs a way in.
    if is_entry(an, id) {
        return;
    }
    let vidx = an.view_index();
    if !vidx.has_entry {
        return;
    }
    if !vidx.opened.contains(&id) {
        out.push(diag(
            name.span,
            Severity::Warning,
            "L011",
            format!("nothing opens `{}`: no link leads to it and it isn't an `@entry`", name.text),
        ));
    }
}

/// Every view in the workspace, in a stable order.
pub fn all_views(an: &Analysis) -> Vec<ItemId> {
    let mut files = an.file_ids();
    files.sort_by(|a, b| an.file(*a).path.cmp(&an.file(*b).path));
    files
        .into_iter()
        .flat_map(|f| (0..an.file(f).parse.file.items.len()).map(move |i| ItemId { file: f, idx: i as u32 }))
        .filter(|id| matches!(an.item(*id).kind, ItemKind::Iface { kind: IfaceKind::View, .. }))
        .collect()
}

/// Whether a view is a way in (`@entry`): a menu, or a page people open by its address.
pub fn is_entry(an: &Analysis, id: ItemId) -> bool {
    matches!(an.item(id).kind, ItemKind::Iface { .. }) && an.item(id).attrs.iter().any(|a| a.name.text == "entry")
}

/// A link: an action that opens another view (`@opens(View)`) instead of calling an API.
pub struct Link {
    pub name: String,
    pub span: Span,
    pub target: ItemId,
    /// Who sees the link: the view's gate and the link's own `@requires`.
    pub have: Option<Perm>,
    /// The link's own `@requires`: a statement of who the target is for.
    pub own: Option<Perm>,
    /// The link's `@when`, as written.
    pub when: Vec<String>,
}

/// The link `f` of a view: `None` without `@opens`, `Err` when it names no view.
pub fn link(an: &Analysis, file: FileId, ctx: &ViewContext, f: &FnSig) -> Option<Result<Link, Diagnostic>> {
    let e = attr(&f.attrs, "opens")?;
    let target = as_path(e).and_then(|p| match an.resolve_path(file, &p) {
        Some(Sym::Item(t)) if matches!(an.item(t).kind, ItemKind::Iface { kind: IfaceKind::View, .. }) => Some(t),
        _ => None,
    });
    let Some(target) = target else {
        return Some(Err(diag(
            e.span,
            Severity::Error,
            "N001",
            format!("`@opens` takes a view, and `{}` isn't one", &an.file(file).text[e.span.range()]),
        )));
    };
    let own = requires(&f.attrs);
    let have = match (&ctx.gate, &own) {
        (Some(g), Some(o)) => Some(Perm::And(vec![g.clone(), o.clone()])),
        (g, o) => g.clone().or_else(|| o.clone()),
    };
    let when = f
        .attrs
        .iter()
        .filter(|a| a.name.text == "when")
        .filter_map(|a| a.args.as_ref()?.first())
        .map(|a| an.file(file).text[a.value.span.range()].to_string())
        .collect();
    Some(Ok(Link { name: f.name.text.clone(), span: f.name.span, target, have, own, when }))
}

/// The enums a condition compares against (`order.status != Draft` names `OrderStatus`).
fn enums_in(an: &Analysis, file: FileId, e: &Expr, out: &mut Vec<ItemId>) {
    match &e.kind {
        ExprKind::Path(p) => {
            if let Some(Sym::Variant { item, .. }) = an.resolve_path(file, p) {
                if !out.contains(&item) {
                    out.push(item);
                }
            }
        }
        ExprKind::Paren(args) => args.iter().for_each(|a| enums_in(an, file, &a.value, out)),
        ExprKind::Not(x) => enums_in(an, file, x, out),
        ExprKind::Binary(_, a, b) | ExprKind::In(a, b) => {
            enums_in(an, file, a, out);
            enums_in(an, file, b, out);
        }
        ExprKind::Compare(xs, _) | ExprKind::List(xs) => xs.iter().for_each(|x| enums_in(an, file, x, out)),
        _ => {}
    }
}

/// The states of `enum_id` a link may be followed in where the target view isn't shown.
fn link_state_gap(
    an: &Analysis,
    src: (FileId, &Scope, &[&Expr]),
    dst: (FileId, &Scope, &[&Expr]),
    enum_id: ItemId,
) -> Vec<String> {
    let ItemKind::Enum { name, variants } = &an.item(enum_id).kind else { return Vec::new() };
    let states: Vec<String> = variants.iter().map(|v| v.name.text.clone()).collect();
    let space = StateSpace {
        enum_id: Some(enum_id),
        states: states.clone(),
        allowed: Vec::new(),
        what: format!("the `{}`", name.text),
        to: Vec::new(),
    };
    // Three-valued: a `None` doesn't stop it, since a later `Some(false)` still decides.
    let all = |(file, sc, conds): (FileId, &Scope, &[&Expr]), s: &str| {
        let mut v = Some(true);
        for c in conds {
            v = and3(v, eval3(an, file, sc, c, s, &space));
        }
        v
    };
    states.into_iter().filter(|s| all(src, s) != Some(false) && all(dst, s) == Some(false)).collect()
}

/// The states of an enum a whole view is shown in, by its own `@when`: `None` for a state the
/// condition says nothing about.
pub fn shown_in(an: &Analysis, id: ItemId, enum_id: ItemId) -> Vec<(String, Option<bool>)> {
    let ItemKind::Enum { name, variants } = &an.item(enum_id).kind else { return Vec::new() };
    let ctx = view_context(an, id.file, id);
    let states: Vec<String> = variants.iter().map(|v| v.name.text.clone()).collect();
    let space = StateSpace {
        enum_id: Some(enum_id),
        states: states.clone(),
        allowed: Vec::new(),
        what: format!("the `{}`", name.text),
        to: Vec::new(),
    };
    let shown = |s: &String| {
        if ctx.when.is_empty() {
            return None;
        }
        // Not `try_fold`: one condition that can't be decided mustn't hide another that's false.
        #[allow(clippy::manual_try_fold)]
        ctx.when.iter().fold(Some(true), |v, c| and3(v, eval3(an, id.file, &ctx.scope, c, s, &space)))
    };
    states.iter().map(|s| (s.clone(), shown(s))).collect()
}

/// What a view gives every action: its gate, its own `@when`, and its params' scope.
pub struct ViewContext<'a> {
    pub gate: Option<Perm>,
    pub when: Vec<&'a Expr>,
    pub scope: Scope,
}

pub fn view_context<'a>(an: &'a Analysis, file: FileId, id: ItemId) -> ViewContext<'a> {
    let ItemKind::Iface { members, .. } = &an.item(id).kind else {
        return ViewContext {
            gate: None,
            when: Vec::new(),
            scope: Scope { locals: Vec::new(), row: None, item: Some(id) },
        };
    };
    let attrs = &an.item(id).attrs;
    ViewContext {
        gate: requires(attrs),
        // `@when` on the view: the states the whole screen is shown in.
        when: attrs
            .iter()
            .filter(|a| a.name.text == "when")
            .filter_map(|a| a.args.as_ref()?.first())
            .map(|a| &a.value)
            .collect(),
        // The view's params, for the types of `order.status` and the like.
        scope: Scope {
            locals: members
                .iter()
                .filter_map(|m| match m {
                    Member::Param { name, ty, .. } => Some(Local {
                        name: name.text.clone(),
                        ty: an.resolve_type(file, ty),
                        kind: LocalKind::Param,
                        def: name.span,
                        file,
                    }),
                    _ => None,
                })
                .collect(),
            row: None,
            item: Some(id),
        },
    }
}

/// One view action, as the checks and the graphs see it.
pub struct Action {
    pub name: String,
    pub span: Span,
    /// `@calls(…)` as written.
    pub call: String,
    /// The interface called, and the operation if one is named.
    pub owner: ItemId,
    pub op: Option<String>,
    /// What the operation needs, and a set of permissions that opens the action without it.
    pub need: Option<Perm>,
    pub gap: Option<Vec<String>>,
    pub states: Option<Offered>,
}

/// The states of the operation's machine (or flag) and which of them offer the action.
pub struct Offered {
    pub space: StateSpace,
    /// States the action is (or may be) offered in.
    pub offered: Vec<String>,
    /// Offered but not allowed.
    pub bad: Vec<String>,
    /// Whether the conditions decide anything about these states.
    pub decided: bool,
}

/// The action `f` of a view: `None` without `@calls`, `Err` when `@calls` names nothing.
pub fn action(an: &Analysis, file: FileId, ctx: &ViewContext, f: &FnSig) -> Option<Result<Action, Diagnostic>> {
    let call = attr(&f.attrs, "calls")?;
    let Some(cp) = as_path(call) else {
        return Some(Err(diag(
            call.span,
            Severity::Error,
            "N001",
            "`@calls` takes an interface or `Interface.operation`".into(),
        )));
    };
    let call_src = an.file(file).text[call.span.range()].to_string();
    let Some((owner, op)) = resolve_op(an, file, &cp) else {
        return Some(Err(diag(
            call.span,
            Severity::Error,
            "N001",
            format!("`{}` is not a declared interface or operation", cp.text()),
        )));
    };
    // Permitted.
    let own = requires(&f.attrs);
    let have = match (&ctx.gate, &own) {
        (Some(g), Some(o)) => Some(Perm::And(vec![g.clone(), o.clone()])),
        (g, o) => g.clone().or_else(|| o.clone()),
    };
    let need = op_requires(an, owner, op);
    let gap =
        need.as_ref().and_then(|n| counterexample(have.as_ref(), n)).map(|h| h.iter().map(|s| s.to_string()).collect());
    // Valid.
    let states = op.and_then(|op| op_states(an, owner, op)).map(|space| {
        let mut conds: Vec<&Expr> = ctx.when.clone();
        conds.extend(
            f.attrs.iter().filter(|a| a.name.text == "when").filter_map(|a| a.args.as_ref()?.first()).map(|a| &a.value),
        );
        let (mut offered, mut bad) = (Vec::new(), Vec::new());
        let mut decided = conds.is_empty();
        for s in &space.states {
            let mut v = Some(true);
            for c in &conds {
                v = and3(v, eval3(an, file, &ctx.scope, c, s, &space));
            }
            if v.is_some() {
                decided = true;
            }
            if v != Some(false) {
                offered.push(s.clone());
                if !space.allowed.contains(s) {
                    bad.push(s.clone());
                }
            }
        }
        Offered { space, offered, bad, decided }
    });
    Some(Ok(Action {
        name: f.name.text.clone(),
        span: f.name.span,
        call: call_src,
        owner,
        op: op.map(|o| o.name.text.clone()),
        need,
        gap,
        states,
    }))
}

/// The states an operation may be called in, over one enum (or a boolean).
pub struct StateSpace {
    /// The enum, or `None` for a boolean.
    pub enum_id: Option<ItemId>,
    pub states: Vec<String>,
    pub allowed: Vec<String>,
    /// "the OrderStatus" or "the flag": what the states are of.
    pub what: String,
    /// For `@to`: the target states. For `@from`: empty.
    pub to: Vec<String>,
}

impl StateSpace {
    fn why(&self, call: &str) -> String {
        match (self.enum_id.is_some(), self.to.len()) {
            (_, 0) => format!("`{call}` is only allowed in {}", self.allowed.join(", ")),
            (true, 1) => format!("{} machine has no transition from those to {}", self.what, self.to[0]),
            (true, _) => format!("{} machine can't reach every one of {} from those", self.what, self.to.join(", ")),
            (false, _) => format!("`{call}` is only allowed when the flag is {}", self.allowed.join(", ")),
        }
    }
}

/// From `@to(S, …)` (the machine's transitions into every `S`) or `@from(S, …)` / `@from(!S, …)`.
pub fn op_states(an: &Analysis, owner: ItemId, op: &FnSig) -> Option<StateSpace> {
    let (is_to, a) = match op.attrs.iter().find(|a| a.name.text == "to") {
        Some(a) => (true, a),
        None => (false, op.attrs.iter().find(|a| a.name.text == "from")?),
    };
    let args: Vec<&Expr> = a.args.iter().flatten().map(|x| &x.value).collect();
    // A boolean flag.
    if let Some(ExprKind::Bool(_)) = args.first().map(|e| &e.kind) {
        let vals: Vec<String> = args
            .iter()
            .filter_map(|e| if let ExprKind::Bool(b) = e.kind { Some(b.to_string()) } else { None })
            .collect();
        let states = vec!["true".to_string(), "false".to_string()];
        let allowed = if is_to {
            // Setting a flag is refused when it already has that value.
            states.iter().filter(|s| !vals.contains(s)).cloned().collect()
        } else {
            vals.clone()
        };
        return Some(StateSpace {
            enum_id: None,
            states,
            allowed,
            what: "the flag".into(),
            to: if is_to { vals } else { vec![] },
        });
    }
    // An enum: resolve the first variant to find it.
    let mut negated = Vec::new();
    let mut listed = Vec::new();
    let mut enum_id = None;
    for e in &args {
        let (neg, inner) = match &e.kind {
            ExprKind::Not(x) => (true, &**x),
            _ => (false, *e),
        };
        let ExprKind::Path(p) = &inner.kind else { return None };
        let Some(Sym::Variant { item, .. }) = an.resolve_path(owner.file, p) else { return None };
        enum_id = Some(item);
        let n = p.last().text.clone();
        if neg {
            negated.push(n)
        } else {
            listed.push(n)
        }
    }
    let enum_id = enum_id?;
    let ItemKind::Enum { name, variants } = &an.item(enum_id).kind else { return None };
    let states: Vec<String> = variants.iter().map(|v| v.name.text.clone()).collect();
    let allowed: Vec<String> = if is_to {
        let mut ok = Vec::new();
        for s in &states {
            let reach = listed.iter().all(|t| machine_sources(an, enum_id, t).is_some_and(|src| src.contains(s)));
            if reach {
                ok.push(s.clone());
            }
        }
        ok
    } else if listed.is_empty() {
        states.iter().filter(|s| !negated.contains(s)).cloned().collect()
    } else {
        listed.clone()
    };
    Some(StateSpace {
        enum_id: Some(enum_id),
        states,
        allowed,
        what: format!("the `{}`", name.text),
        to: if is_to { listed } else { vec![] },
    })
}

fn and3(a: Option<bool>, b: Option<bool>) -> Option<bool> {
    match (a, b) {
        (Some(false), _) | (_, Some(false)) => Some(false),
        (Some(true), Some(true)) => Some(true),
        _ => None,
    }
}

fn or3(a: Option<bool>, b: Option<bool>) -> Option<bool> {
    match (a, b) {
        (Some(true), _) | (_, Some(true)) => Some(true),
        (Some(false), Some(false)) => Some(false),
        _ => None,
    }
}

/// Whether `cond` holds in `state`: `Some(true)`, `Some(false)`, or `None` when it doesn't
/// depend on (or can't be decided for) these states. A comparison counts only if its other
/// side has the enum's type (or `bool`, for a flag), so `order.status != Canceled` says nothing
/// about a fulfilment's `Canceled`.
fn eval3(an: &Analysis, file: FileId, sc: &Scope, cond: &Expr, state: &str, space: &StateSpace) -> Option<bool> {
    let ours = |e: &Expr| -> bool {
        match (an.expr_ty(file, e, sc), space.enum_id) {
            (Ty::Enum(id), Some(eid)) => id == eid,
            (Ty::Prim(p), None) => p == "bool",
            _ => false,
        }
    };
    let variant = |e: &Expr| -> Option<String> {
        match &e.kind {
            ExprKind::Path(p) if space.enum_id.is_some() && space.states.contains(&p.last().text) => {
                Some(p.last().text.clone())
            }
            ExprKind::Bool(b) if space.enum_id.is_none() => Some(b.to_string()),
            _ => None,
        }
    };
    match &cond.kind {
        ExprKind::Paren(args) if args.len() == 1 => eval3(an, file, sc, &args[0].value, state, space),
        ExprKind::Not(x) => eval3(an, file, sc, x, state, space).map(|b| !b),
        ExprKind::Binary(BinOp::And, a, b) => {
            and3(eval3(an, file, sc, a, state, space), eval3(an, file, sc, b, state, space))
        }
        ExprKind::Binary(BinOp::Or, a, b) => {
            or3(eval3(an, file, sc, a, state, space), eval3(an, file, sc, b, state, space))
        }
        ExprKind::Compare(xs, ops) if xs.len() == 2 => {
            let (subject, v) = match (variant(&xs[0]), variant(&xs[1])) {
                (_, Some(v)) => (&xs[0], v),
                (Some(v), None) => (&xs[1], v),
                _ => return None,
            };
            if !ours(subject) {
                return None;
            }
            match ops[0] {
                CmpOp::Eq => Some(v == state),
                CmpOp::Ne => Some(v != state),
                _ => None,
            }
        }
        ExprKind::In(subject, set) if ours(subject) => match &set.kind {
            ExprKind::List(items) => {
                let vs: Option<Vec<String>> = items.iter().map(variant).collect();
                Some(vs?.iter().any(|v| v == state))
            }
            _ => None,
        },
        // A flag on its own: `channel.is_active`.
        ExprKind::Field(..) | ExprKind::Path(_) if space.enum_id.is_none() && ours(cond) => Some(state == "true"),
        _ => None,
    }
}

/// `A`, `a::B` or `A.op` as a path (a field access on a path is a path here).
fn as_path(e: &Expr) -> Option<Path> {
    match &e.kind {
        ExprKind::Path(p) => Some(p.clone()),
        ExprKind::Field(r, n) => {
            let mut p = as_path(r)?;
            p.segs.push(n.clone());
            p.span = e.span;
            Some(p)
        }
        _ => None,
    }
}

fn diag(span: Span, severity: Severity, code: &'static str, message: String) -> Diagnostic {
    Diagnostic { span, severity, code, message, fixes: Vec::new() }
}

/// `Interface.op` to the operation, or `Interface` alone to the interface (any of its operations).
fn resolve_op<'a>(an: &'a Analysis, file: FileId, p: &Path) -> Option<(ItemId, Option<&'a FnSig>)> {
    if let Some(Sym::Item(id)) = an.resolve_path(file, p) {
        if let ItemKind::Iface { .. } = an.item(id).kind {
            return Some((id, None));
        }
    }
    if p.segs.len() < 2 {
        return None;
    }
    let head = Path { segs: p.segs[..p.segs.len() - 1].to_vec(), span: p.span };
    let Some(Sym::Item(iface)) = an.resolve_path(file, &head) else { return None };
    an.ops(iface).into_iter().find(|(_, f)| f.name.text == p.last().text).map(|(o, f)| (o, Some(f)))
}

/// The states with a transition into `target`, from the machine over `enum_id`.
fn machine_sources(an: &Analysis, enum_id: ItemId, target: &str) -> Option<Vec<String>> {
    let enum_name = an.item(enum_id).kind.name()?.text.clone();
    let pkg = &an.file(enum_id.file).package;
    for id in an.package_items(pkg) {
        if let ItemKind::Machine { name, transitions, .. } = &an.item(*id).kind {
            if name.text == enum_name {
                return Some(
                    transitions
                        .iter()
                        .filter(|t| t.to.iter().any(|x| x.text == target))
                        .map(|t| t.from.text.clone())
                        .collect(),
                );
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn atom(s: &str) -> Perm {
        Perm::Atom(s.to_string(), Span { start: 0, end: 0 })
    }

    #[test]
    fn counterexample_finds_smallest_set() {
        // No gate, needs A -> empty set is the minimal counterexample.
        let need = atom("A");
        assert_eq!(counterexample(None, &need), Some(vec![]));

        // Have A || B, need A && B -> minimal counterexample has size 1 (A).
        let have = Perm::Or(vec![atom("A"), atom("B")]);
        let need = Perm::And(vec![atom("A"), atom("B")]);
        assert_eq!(counterexample(Some(&have), &need), Some(vec!["A"]));

        // Have A && B, need A || B -> implied, no counterexample.
        let have = Perm::And(vec![atom("A"), atom("B")]);
        let need = Perm::Or(vec![atom("A"), atom("B")]);
        assert_eq!(counterexample(Some(&have), &need), None);

        // 16 distinct atoms: have A0 && ... && A14, need A15 -> counterexample has 15 atoms.
        let names: Vec<String> = (0..16).map(|i| format!("P{i}")).collect();
        let have = Perm::And(names[..15].iter().map(|s| atom(s)).collect());
        let need = atom(&names[15]);
        let ce = counterexample(Some(&have), &need).unwrap();
        assert_eq!(ce.len(), 15);
    }
}
