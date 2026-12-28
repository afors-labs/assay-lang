//! Types and units of the expressions in checked clauses (reference §4, §6, §7).
//!
//! - `T001`: a type mismatch: comparing values of different types, arithmetic on something
//!   that isn't a number, a condition that isn't `bool`, an argument or field of the wrong type.
//! - `T002`: a record built without all of its fields.
//! - `U001`: `+`, `-`, a comparison, `min` or `max` of two different units.
//! - `U002`: an argument that must be dimensionless (`exp`, `log`, trigonometry, exponents).
//! - `U003`: a value in one unit where another is declared (a field, argument, `given` or `let`).
//!
//! Like the rest of the editor, it is forgiving: what can't be worked out is unknown, and
//! nothing is reported for it. A number without `@unit` is dimensionless; a literal takes its
//! unit from what it meets.

use crate::analysis::*;
use crate::diagnostics::{Diagnostic, Severity};
use assay_syntax::ast::*;
use assay_syntax::Span;
use std::collections::{BTreeMap, HashMap, HashSet};

const NUM: &[&str] = &["i32", "i64", "u32", "u64", "f64", "decimal"];
/// The type of a text literal, which fits `string` and `id`.
const STR_LIT: &str = "\"…\"";

// ---------------------------------------------------------------- units

/// A rational exponent, kept in lowest terms with a positive denominator.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Q(i64, i64);

impl Q {
    fn new(n: i64, d: i64) -> Option<Q> {
        if d == 0 {
            return None;
        }
        let g = gcd(n.abs(), d.abs()).max(1);
        let s = if d < 0 { -1 } else { 1 };
        Some(Q(s * n / g, s * d / g))
    }
    fn add(self, o: Q) -> Q {
        Q::new(self.0 * o.1 + o.0 * self.1, self.1 * o.1).unwrap_or(Q(0, 1))
    }
    fn mul(self, o: Q) -> Q {
        Q::new(self.0 * o.0, self.1 * o.1).unwrap_or(Q(0, 1))
    }
}

fn gcd(a: i64, b: i64) -> i64 {
    if b == 0 {
        a
    } else {
        gcd(b, a % b)
    }
}

/// Unit names and their exponents.
type Dim = BTreeMap<String, Q>;

fn dim_add(a: &Dim, b: &Dim, sign: i64) -> Dim {
    let mut out = a.clone();
    for (k, q) in b {
        let e = out.get(k).copied().unwrap_or(Q(0, 1)).add(Q(q.0 * sign, q.1));
        if e.0 == 0 {
            out.remove(k);
        } else {
            out.insert(k.clone(), e);
        }
    }
    out
}

fn dim_pow(a: &Dim, p: Q) -> Dim {
    a.iter().map(|(k, q)| (k.clone(), q.mul(p))).filter(|(_, q)| q.0 != 0).collect()
}

/// A unit: as written (for messages), and in base units (for comparing).
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Unit {
    shown: Dim,
    base: Dim,
}

impl Unit {
    fn one() -> Unit {
        Unit::default()
    }
    fn mul(&self, o: &Unit, sign: i64) -> Unit {
        Unit { shown: dim_add(&self.shown, &o.shown, sign), base: dim_add(&self.base, &o.base, sign) }
    }
    fn pow(&self, p: Q) -> Unit {
        Unit { shown: dim_pow(&self.shown, p), base: dim_pow(&self.base, p) }
    }
    /// Written as in `@unit(…)`: `CCY/year^(1/2)`.
    pub fn canonical(&self) -> String {
        self.to_string().replace('·', "*")
    }
    pub fn is_one(&self) -> bool {
        self.base.is_empty()
    }
    fn same(&self, o: &Unit) -> bool {
        self.base == o.base
    }
    /// "in CCY", or "dimensionless".
    fn phrase(&self) -> String {
        if self.shown.is_empty() {
            "dimensionless".into()
        } else {
            format!("in {self}")
        }
    }
}

impl std::fmt::Display for Unit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.shown.is_empty() {
            return f.write_str("1");
        }
        let term = |k: &str, q: Q| match q {
            Q(1, 1) => k.to_string(),
            Q(n, 1) => format!("{k}^{n}"),
            Q(n, d) => format!("{k}^({n}/{d})"),
        };
        let up: Vec<String> = self.shown.iter().filter(|(_, q)| q.0 > 0).map(|(k, q)| term(k, *q)).collect();
        let down: Vec<String> =
            self.shown.iter().filter(|(_, q)| q.0 < 0).map(|(k, q)| term(k, Q(-q.0, q.1))).collect();
        let up = if up.is_empty() { "1".to_string() } else { up.join("·") };
        match down.len() {
            0 => f.write_str(&up),
            1 => write!(f, "{up}/{}", down[0]),
            _ => write!(f, "{up}/({})", down.join("·")),
        }
    }
}

/// `std::units`: time units convert to seconds; `year` (and `month`) is its own base, since a
/// year in seconds depends on a day count convention.
fn std_unit(name: &str) -> Option<Unit> {
    let base = |b: &str| Dim::from([(b.to_string(), Q(1, 1))]);
    let b = match name {
        "s" | "ms" | "min" | "h" | "day" => base("s"),
        "year" | "month" => base("year"),
        "m" | "kg" | "A" | "K" | "mol" | "cd" | "req" => base(name),
        _ => return None,
    };
    Some(Unit { shown: base(name), base: b })
}

/// What is known about a value's unit. For a collection, the unit of its numbers.
#[derive(Clone, PartialEq, Debug)]
enum U {
    /// A literal: it takes the unit of what it meets.
    Lit,
    Known(Unit),
    Unknown,
}

// ---------------------------------------------------------------- values

#[derive(Clone, Debug)]
struct V {
    ty: Ty,
    u: U,
    /// A numeric literal (or arithmetic on literals): it fits any numeric type.
    lit: bool,
}

impl V {
    fn of(ty: Ty) -> V {
        V { ty, u: U::Unknown, lit: false }
    }
    fn unknown() -> V {
        V::of(Ty::Unknown)
    }
    fn bool() -> V {
        V::of(Ty::Prim("bool".into()))
    }
}

/// Names in scope: the analysis scope (for its type helpers) and the unit of each local.
#[derive(Clone, Default)]
struct Env {
    sc: Scope,
    us: Vec<U>,
}

impl Env {
    fn push(&mut self, name: &Name, v: V, kind: LocalKind, file: FileId) {
        self.sc.locals.push(Local { name: name.text.clone(), ty: v.ty, kind, def: name.span, file });
        self.us.push(v.u);
    }
    fn lookup(&self, name: &str) -> Option<V> {
        let i = self.sc.locals.iter().rposition(|l| l.name == name)?;
        Some(V { ty: self.sc.locals[i].ty.clone(), u: self.us.get(i).cloned().unwrap_or(U::Unknown), lit: false })
    }
}

fn is_num(t: &Ty) -> bool {
    matches!(t, Ty::Prim(p) if NUM.contains(&p.as_str()))
}

/// Types the checker can say something about. Everything else (interfaces, code, opaque and
/// extracted types, operations) is left alone.
fn known(t: &Ty) -> bool {
    matches!(
        t,
        Ty::Prim(_) | Ty::Record(_) | Ty::Enum(_) | Ty::Row(_) | Ty::List(_) | Ty::Set(_) | Ty::Map(..) | Ty::Tuple(_)
    ) || matches!(t, Ty::Option(x) | Ty::Result(x, _) if known(x))
}

/// Whether two values may be compared or one used where the other is declared.
fn compat(a: &V, b: &V) -> bool {
    if (a.lit && num_like(&b.ty)) || (b.lit && num_like(&a.ty)) {
        return true;
    }
    ty_compat(&a.ty, &b.ty)
}

fn num_like(t: &Ty) -> bool {
    match t {
        Ty::Option(x) | Ty::Result(x, _) => num_like(x),
        Ty::Prim(p) if p == "duration" => true,
        t => is_num(t) || !known(t),
    }
}

fn ty_compat(a: &Ty, b: &Ty) -> bool {
    if !known(a) || !known(b) {
        return true;
    }
    match (a, b) {
        (Ty::Option(x), Ty::Option(y)) | (Ty::Result(x, _), Ty::Result(y, _)) => ty_compat(x, y),
        (Ty::Option(x) | Ty::Result(x, _), y) | (y, Ty::Option(x) | Ty::Result(x, _)) => ty_compat(x, y),
        (Ty::Prim(p), Ty::Prim(q)) => {
            if p == STR_LIT || q == STR_LIT {
                let other = if p == STR_LIT { q } else { p };
                matches!(other.as_str(), "string" | "id") || other == STR_LIT
            } else if is_num(a) && is_num(b) {
                // Integers widen to either; `f64` and exact `decimal` don't mix.
                !((p == "f64" && q == "decimal") || (p == "decimal" && q == "f64"))
            } else {
                p == q
            }
        }
        // A relation compares with its key, and rows with records of the same shape.
        (Ty::Row(_), Ty::Prim(p)) | (Ty::Prim(p), Ty::Row(_)) => p == "id",
        (Ty::Row(_) | Ty::Record(_), Ty::Row(_) | Ty::Record(_)) => {
            !matches!((a, b), (Ty::Record(x), Ty::Record(y)) if x != y)
        }
        (Ty::Enum(x), Ty::Enum(y)) => x == y,
        (Ty::List(x) | Ty::Set(x), Ty::List(y) | Ty::Set(y)) => ty_compat(x, y),
        (Ty::Map(k1, v1), Ty::Map(k2, v2)) => ty_compat(k1, k2) && ty_compat(v1, v2),
        (Ty::Tuple(x), Ty::Tuple(y)) => x.len() == y.len() && x.iter().zip(y).all(|(a, b)| ty_compat(a, b)),
        _ => false,
    }
}

// ---------------------------------------------------------------- the checker

/// What the checker worked out about one expression of a checked clause.
#[derive(Clone, Debug)]
pub struct ExprInfo {
    pub ty: Ty,
    /// The unit of its numbers, where known (`None` for a literal that has none of its own).
    pub unit: Option<Unit>,
    /// A literal (or arithmetic on literals).
    pub lit: bool,
    /// For a literal: the type and unit it takes from what it meets.
    pub adopted: Option<(Ty, Option<Unit>)>,
}

/// The types, hover units, and type/unit diagnostics of a file's expressions.
#[derive(Clone, Default)]
pub struct Types {
    map: HashMap<(u32, u32), ExprInfo>,
    names: HashMap<u32, String>,
    diags: Vec<Diagnostic>,
}

impl Types {
    pub fn get(&self, span: Span) -> Option<&ExprInfo> {
        self.map.get(&(span.start, span.end))
    }

    pub fn unit_at(&self, end: u32) -> Option<&str> {
        self.names.get(&end).map(String::as_str)
    }

    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.diags
    }
}

/// Computes `Types` (expression map, hover units, and diagnostics) in a single pass.
pub(crate) fn infer_all(an: &Analysis, file: FileId) -> Types {
    let mut t = Types::default();
    let mut diags = Vec::new();
    let mut names = HashMap::new();
    run(an, file, &mut diags, Some(&mut names), Some(&mut t));
    t.diags = diags;
    t.names = names;
    t
}

/// Types and units of every expression in the file's checked clauses.
pub fn infer(an: &Analysis, file: FileId) -> Types {
    an.types(file).clone()
}

/// The unit a type declares (following aliases), if it has one.
pub fn type_unit(an: &Analysis, file: FileId, t: &TypeExpr) -> Option<Unit> {
    let mut out = Vec::new();
    let mut tc = Tc { an, file, out: &mut out, seen: HashSet::new(), names: None, types: None };
    match tc.texpr_unit(file, t, 0) {
        U::Known(u) => Some(u),
        _ => None,
    }
}

/// The unit of the name that ends at `end` in a checked clause, written as in `@unit(…)`:
/// for hover. `None` for names without a unit.
pub fn unit_at(an: &Analysis, file: FileId, end: u32) -> Option<String> {
    an.types(file).unit_at(end).map(str::to_string)
}

fn run(
    an: &Analysis,
    file: FileId,
    out: &mut Vec<Diagnostic>,
    names: Option<&mut HashMap<u32, String>>,
    types: Option<&mut Types>,
) {
    let mut tc = Tc { an, file, out, seen: HashSet::new(), names, types };
    let items = &an.file(file).parse.file.items;
    for (idx, item) in items.iter().enumerate() {
        tc.declared_units(item);
        tc.item(ItemId { file, idx: idx as u32 }, item);
    }
}

struct Tc<'a, 'o> {
    an: &'a Analysis,
    file: FileId,
    out: &'o mut Vec<Diagnostic>,
    seen: HashSet<(u32, u32, &'static str)>,
    /// When set, the unit of each name, by the offset where it ends (for hover).
    names: Option<&'o mut HashMap<u32, String>>,
    /// When set, every expression's type (for lowering).
    types: Option<&'o mut Types>,
}

impl<'a, 'o> Tc<'a, 'o> {
    fn push(&mut self, span: Span, code: &'static str, message: String) {
        self.push_fix(span, code, message, None);
    }

    fn push_fix(&mut self, span: Span, code: &'static str, message: String, fix: Option<assay_syntax::Fix>) {
        if self.seen.insert((span.start, span.end, code)) {
            self.out.push(Diagnostic {
                span,
                severity: Severity::Error,
                code,
                message,
                fixes: fix.into_iter().collect(),
            });
        }
    }

    /// The source text of a span, shortened for a message.
    fn src(&self, span: Span) -> String {
        let t = self.an.file(self.file).text.get(span.range()).unwrap_or("");
        let t: String = t.split_whitespace().collect::<Vec<_>>().join(" ");
        if t.chars().count() > 40 {
            format!("{}…", t.chars().take(39).collect::<String>())
        } else {
            t
        }
    }

    /// A value's type for a message: a literal is "a number".
    fn tn(&self, v: &V) -> String {
        match &v.ty {
            _ if v.lit => "a number".into(),
            Ty::Prim(p) if p == STR_LIT => "text".into(),
            t => self.an.display(t),
        }
    }

    fn show(&self, v: &V) -> String {
        let t = self.tn(v);
        match &v.u {
            U::Known(u) if !u.is_one() => format!("{t} {}", u.phrase()),
            _ => t,
        }
    }

    // ------------------------------------------------------------ units of types

    /// The unit named `name` where `file` uses it: a declared `unit`, else `std::units`.
    fn unit_named(&mut self, file: FileId, name: &Name, depth: u32) -> Option<Unit> {
        for &id in self.an.visible_items_slice(file) {
            if let ItemKind::Unit { name: n, value } = &self.an.item(id).kind {
                if n.text == name.text {
                    let shown = Dim::from([(n.text.clone(), Q(1, 1))]);
                    let base = match value {
                        Some(v) if depth < 8 => self.eval_unit(id.file, v, depth + 1)?.base,
                        Some(_) => return None,
                        None => shown.clone(),
                    };
                    return Some(Unit { shown, base });
                }
            }
        }
        if let Some(u) = std_unit(&name.text) {
            return Some(u);
        }
        if file == self.file {
            let text = &self.an.file(file).text;
            let at = text.len() as u32;
            let lead = if text.ends_with('\n') { "\n" } else { "\n\n" };
            let fix = assay_syntax::Fix {
                title: format!("Declare `unit {}`", name.text),
                edits: vec![(Span { start: at, end: at }, format!("{lead}unit {}\n", name.text))],
                safe: false,
            };
            self.push_fix(name.span, "N001", format!("unit `{}` is not declared: write `unit {}`, or use one of `std::units` (s, ms, min, h, day, year, month, m, kg, req, …)", name.text, name.text), Some(fix));
        }
        None
    }

    /// A unit expression: `CCY`, `1/year`, `1/year^(1/2)`, `req/s`.
    fn eval_unit(&mut self, file: FileId, e: &Expr, depth: u32) -> Option<Unit> {
        match &e.kind {
            ExprKind::Number(_) => Some(Unit::one()),
            ExprKind::Path(p) if p.segs.len() == 1 => self.unit_named(file, &p.segs[0], depth),
            ExprKind::Path(p) => self.unit_named(file, p.last(), depth),
            ExprKind::Paren(a) if a.len() == 1 => self.eval_unit(file, &a[0].value, depth),
            ExprKind::Binary(op @ (BinOp::Mul | BinOp::Div), a, b) => {
                let a = self.eval_unit(file, a, depth);
                let b = self.eval_unit(file, b, depth);
                Some(a?.mul(&b?, if *op == BinOp::Mul { 1 } else { -1 }))
            }
            ExprKind::Binary(BinOp::Pow, a, b) => {
                let a = self.eval_unit(file, a, depth)?;
                match const_q(b) {
                    Some(q) => Some(a.pow(q)),
                    None => {
                        if file == self.file {
                            self.push(
                                b.span,
                                "U002",
                                "a unit's power must be a constant: `year^2`, `year^(1/2)`".into(),
                            );
                        }
                        None
                    }
                }
            }
            _ => {
                if file == self.file {
                    self.push(
                        e.span,
                        "U001",
                        format!(
                            "`{}` is not a unit expression: use unit names with `*`, `/` and `^`",
                            self.src(e.span)
                        ),
                    );
                }
                None
            }
        }
    }

    /// The unit a type declares, following aliases. A number without `@unit` is dimensionless;
    /// a collection has its numbers' unit; anything else has none to speak of.
    fn texpr_unit(&mut self, file: FileId, t: &TypeExpr, depth: u32) -> U {
        if let Some(a) = t.attrs.iter().find(|a| a.name.text == "unit") {
            return match a.args.as_ref().and_then(|x| x.first()) {
                Some(arg) => match self.eval_unit(file, &arg.value, 0) {
                    Some(u) => U::Known(u),
                    None => U::Unknown,
                },
                None => U::Unknown,
            };
        }
        if depth > 16 {
            return U::Unknown;
        }
        match &t.base {
            TypeRef::Tuple(_) => U::Unknown,
            TypeRef::Path { path, args } => {
                let n = path.text();
                let arg = |i: usize| args.get(i);
                match n.as_str() {
                    "List" | "Set" | "Option" | "Result" => match arg(0) {
                        Some(a) => self.texpr_unit(file, a, depth + 1),
                        None => U::Unknown,
                    },
                    "Map" => match arg(1) {
                        Some(a) => self.texpr_unit(file, a, depth + 1),
                        None => U::Unknown,
                    },
                    n if NUM.contains(&n) => U::Known(Unit::one()),
                    "duration" => U::Known(std_unit("s").expect("std unit")),
                    _ => match self.an.resolve_path(file, path) {
                        Some(Sym::Item(id)) => match &self.an.item(id).kind {
                            ItemKind::Type { ty: Some(inner), .. } => {
                                let inner = inner.clone();
                                self.texpr_unit(id.file, &inner, depth + 1)
                            }
                            _ => U::Unknown,
                        },
                        _ => U::Unknown,
                    },
                }
            }
        }
    }

    fn texpr_v(&mut self, file: FileId, t: &TypeExpr) -> V {
        V { ty: self.an.resolve_type(file, t), u: self.texpr_unit(file, t, 0), lit: false }
    }

    /// Checks every `@unit(…)` and `unit X = …` in the file, used or not.
    fn declared_units(&mut self, item: &Item) {
        let mut types: Vec<&TypeExpr> = Vec::new();
        fn fns<'t>(ms: &'t [Member], types: &mut Vec<&'t TypeExpr>) {
            for m in ms {
                match m {
                    Member::Fn(f) => {
                        types.extend(f.params.iter().map(|p| &p.ty));
                        types.extend(f.ret.iter());
                    }
                    Member::Param { ty, .. } => types.push(ty),
                    _ => {}
                }
            }
        }
        match &item.kind {
            ItemKind::Unit { value: Some(v), .. } => {
                let v = v.clone();
                self.eval_unit(self.file, &v, 0);
            }
            ItemKind::Type { ty: Some(t), .. } => types.push(t),
            ItemKind::Record { fields, .. } => types.extend(fields.iter().map(|f| &f.ty)),
            ItemKind::Enum { variants, .. } => {
                for v in variants {
                    types.extend(v.tuple.iter());
                    types.extend(v.fields.iter().map(|f| &f.ty));
                }
            }
            ItemKind::Iface { members, .. } => fns(members, &mut types),
            ItemKind::Store { frames, .. } => types.extend(frames.iter().flat_map(|f| f.fields.iter().map(|x| &x.ty))),
            ItemKind::Frame(f) => types.extend(f.fields.iter().map(|x| &x.ty)),
            ItemKind::Laws(l) => types.extend(l.binders.iter().filter_map(|b| match b {
                Binder::Gen { ty, .. } => Some(ty),
                _ => None,
            })),
            _ => {}
        }
        let mut all = Vec::new();
        fn walk<'t>(t: &'t TypeExpr, out: &mut Vec<&'t TypeExpr>) {
            out.push(t);
            match &t.base {
                TypeRef::Path { args, .. } => args.iter().for_each(|a| walk(a, out)),
                TypeRef::Tuple(xs) => xs.iter().for_each(|a| walk(a, out)),
            }
        }
        for t in types {
            walk(t, &mut all);
        }
        for t in all {
            for a in t.attrs.iter().filter(|a| a.name.text == "unit") {
                if let Some(arg) = a.args.as_ref().and_then(|x| x.first()) {
                    self.eval_unit(self.file, &arg.value, 0);
                }
            }
        }
    }

    // ------------------------------------------------------------ items

    fn item(&mut self, id: ItemId, item: &Item) {
        match &item.kind {
            ItemKind::Laws(l) => self.laws(&item.kind, l, Env::default()),
            ItemKind::Invariants { stmts, .. } | ItemKind::Budgets { stmts } => {
                self.stmts(&item.kind, stmts, Env::default(), false)
            }
            ItemKind::Formula { target, op, stmts } => {
                let mut env = Env::default();
                if let Some(Sym::Item(cid)) = self.an.resolve_path(self.file, target) {
                    if let ItemKind::Iface { members, .. } = &self.an.item(cid).kind {
                        for m in members {
                            if let Member::Param { name, ty, .. } = m {
                                let v = self.texpr_v(cid.file, ty);
                                env.push(name, v, LocalKind::Param, cid.file);
                            }
                        }
                    }
                    if let Some((owner, _)) = self.an.find_op(cid, &op.text) {
                        env.push(op, V::of(Ty::Op { owner, name: op.text.clone() }), LocalKind::Op, self.file);
                    }
                }
                self.stmts(&item.kind, stmts, env, false);
            }
            ItemKind::Sketch { stmts, .. } => {
                let mut env = Env::default();
                for s in stmts {
                    if let Stmt::Fn(f) = s {
                        env.push(
                            &f.name,
                            V::of(Ty::Op { owner: id, name: f.name.text.clone() }),
                            LocalKind::Op,
                            self.file,
                        );
                    }
                }
                for s in stmts {
                    if let Stmt::Laws(inner) = s {
                        if let ItemKind::Laws(l) = &inner.kind {
                            self.laws(&item.kind, l, env.clone());
                        }
                    }
                }
                self.stmts(&item.kind, stmts, env, true);
            }
            _ => {}
        }
    }

    fn laws(&mut self, item: &ItemKind, l: &Laws, mut env: Env) {
        for b in &l.binders {
            let v = match b {
                Binder::Gen { ty, .. } => self.texpr_v(self.file, ty),
                Binder::Data { coll, .. } => {
                    let c = self.ex(coll, &env);
                    self.elem(&c)
                }
            };
            env.push(b.name(), v, LocalKind::GenBinder, self.file);
        }
        for m in &l.mods {
            match m {
                Mod::Given(gs) => self.given(gs, &mut env),
                Mod::Where(e) => self.cond(e, &env, "a `where` filter"),
                _ => {}
            }
        }
        self.stmts(item, &l.stmts, env, false);
    }

    fn stmts(&mut self, item: &ItemKind, stmts: &[Stmt], mut env: Env, sketch: bool) {
        for s in stmts {
            match s {
                Stmt::Let { name, ty, value, .. } => {
                    let v = match ty {
                        Some(t) => {
                            let want = self.texpr_v(self.file, t);
                            self.ex_to(value, &want, &env, &format!("`{}`", name.text));
                            want
                        }
                        None => self.ex(value, &env),
                    };
                    self.note(name.span.end, &v);
                    let ty = if v.ty == Ty::Prim(STR_LIT.into()) { Ty::Prim("string".into()) } else { v.ty };
                    env.push(name, V { ty, lit: false, ..v }, LocalKind::Let, self.file);
                }
                Stmt::Entry(e) => {
                    let mut env = env.clone();
                    for (l, ty) in self.an.formula_inputs(self.file, item, e) {
                        env.us.push(self.texpr_v(l.file, ty).u);
                        env.sc.locals.push(l);
                    }
                    for m in &e.mods {
                        match m {
                            Mod::Given(gs) => self.given(gs, &mut env),
                            Mod::Where(x) => self.cond(x, &env, "a `where` filter"),
                            _ => {}
                        }
                    }
                    if sketch && matches!(e.name.text.as_str(), "goal" | "skip") {
                        continue;
                    }
                    self.cond(&e.body, &env, &format!("clause `{}`", e.name.text));
                }
                _ => {}
            }
        }
    }

    /// `given path = value` (the value must fit) and `given path is Pattern` (binds names).
    fn given(&mut self, gs: &[Given], env: &mut Env) {
        for g in gs {
            let Some(first) = g.target.first() else { continue };
            let mut t = match env.lookup(&first.text) {
                Some(v) => v,
                None => V::of(self.an.name_ty(self.file, &first.text, &env.sc)),
            };
            // The declared type of the last field, for its attributes.
            let mut decl = None;
            for n in &g.target[1..] {
                let inner = match &t.ty {
                    Ty::List(x) | Ty::Set(x) | Ty::Option(x) => (**x).clone(),
                    x => x.clone(),
                };
                decl = self.field_texpr(&inner, &n.text);
                t = self.member(&t, &n.text);
            }
            match &g.value {
                GivenValue::Eq(x) => {
                    let path = g.target.iter().map(|n| n.text.as_str()).collect::<Vec<_>>().join(".");
                    self.ex_to(x, &t, env, &format!("`{path}`"));
                    if let (Some((f, tx)), Some(v)) = (decl, crate::views::number(x)) {
                        self.given_in_range(&path, v, x.span, f, &tx);
                    }
                }
                GivenValue::Is(p) => self.bind_pattern(p, &t, env),
            }
        }
    }

    /// L004: `given o.expiry = 11` where the field's type is `@range(0.0..=10.0)`. Inputs are
    /// drawn from what the attributes allow, so the entry would check a value no input has.
    fn given_in_range(&mut self, path: &str, v: f64, span: Span, file: FileId, tx: &TypeExpr) {
        let mut ranges = Vec::new();
        self.range_attrs(file, tx, 0, &mut ranges);
        for (f, a) in ranges {
            let Some(arg) = a.args.as_ref().and_then(|x| x.first()) else { continue };
            let ExprKind::Range { lo, hi, inclusive } = &arg.value.kind else { continue };
            let lo = lo.as_deref().and_then(crate::views::number);
            let hi = hi.as_deref().and_then(crate::views::number);
            let below = lo.is_some_and(|lo| v < lo);
            let above = hi.is_some_and(|hi| if *inclusive { v > hi } else { v >= hi });
            if below || above {
                let range = &self.an.file(f).text[arg.value.span.range()];
                let lit = self.src(span);
                let message = format!(
                    "`given {path} = {lit}` is outside the field's `@range({range})`: no input has it, so this checks a value the spec rules out"
                );
                if self.seen.insert((span.start, span.end, "L004")) {
                    self.out.push(Diagnostic {
                        span,
                        severity: Severity::Warning,
                        code: "L004",
                        message,
                        fixes: Vec::new(),
                    });
                }
                return;
            }
        }
    }

    /// `@range` attributes on a type and on the types it names (`Years` → `f64 @range(…)`).
    fn range_attrs(&self, file: FileId, tx: &TypeExpr, depth: u32, out: &mut Vec<(FileId, Attr)>) {
        out.extend(tx.attrs.iter().filter(|a| a.name.text == "range").map(|a| (file, a.clone())));
        if depth > 8 {
            return;
        }
        if let TypeRef::Path { path, args } = &tx.base {
            if args.is_empty() {
                if let Some(Sym::Item(id)) = self.an.resolve_path(file, path) {
                    if let ItemKind::Type { ty: Some(t), .. } = &self.an.item(id).kind {
                        self.range_attrs(id.file, t, depth + 1, out);
                    }
                }
            }
        }
    }

    // ------------------------------------------------------------ expressions

    /// A condition: it must be `bool`.
    fn cond(&mut self, e: &Expr, env: &Env, what: &str) {
        let v = self.ex(e, env);
        self.want_bool(&v, e.span, what);
    }

    fn want_bool(&mut self, v: &V, span: Span, what: &str) {
        let not_bool = match &v.ty {
            Ty::Prim(p) => p != "bool",
            Ty::Option(_) | Ty::Result(..) => false,
            t => known(t),
        };
        if not_bool && !v.lit {
            let msg = format!("{what} must be true or false, but `{}` is {}", self.src(span), self.show(v));
            self.push(span, "T001", msg);
        } else if v.lit {
            self.push(span, "T001", format!("{what} must be true or false, but `{}` is a number", self.src(span)));
        }
    }

    /// `e` where a value like `want` is declared: a field, argument, `given` or typed `let`.
    fn ex_to(&mut self, e: &Expr, want: &V, env: &Env, what: &str) {
        // `{ f: v }` takes its record type from where it goes.
        if let (ExprKind::Record { path: None, fields }, Ty::Record(id)) = (&e.kind, &want.ty) {
            self.record_fields(*id, fields, true, e.span, env);
            return;
        }
        let v = self.ex(e, env);
        self.fits(&v, want, e.span, what);
    }

    fn fits(&mut self, v: &V, want: &V, span: Span, what: &str) {
        if v.lit {
            self.adopt(span, &want.ty, &want.u);
        }
        if !compat(v, want) {
            let msg = format!("{what} is {}, but `{}` is {}", self.an.display(&want.ty), self.src(span), self.tn(v));
            self.push(span, "T001", msg);
            return;
        }
        if let (U::Known(a), U::Known(b)) = (&v.u, &want.u) {
            if !a.same(b) {
                self.push(
                    span,
                    "U003",
                    format!("{what} is {}, but `{}` is {}", b.phrase(), self.src(span), a.phrase()),
                );
            }
        }
    }

    /// Units that must agree (`+`, `-`, comparisons, `min`, `max`). The result's unit.
    fn unify(&mut self, a: &V, b: &V, ea: Span, eb: Span, what: &str, at: Span) -> U {
        if a.lit && !b.lit {
            self.adopt(ea, &b.ty, &b.u);
        } else if b.lit && !a.lit {
            self.adopt(eb, &a.ty, &a.u);
        }
        match (&a.u, &b.u) {
            (U::Known(x), U::Known(y)) => {
                if x.same(y) {
                    U::Known(x.clone())
                } else {
                    let msg = format!(
                        "{what} needs the same unit on both sides: `{}` is {}, `{}` is {}",
                        self.src(ea),
                        x.phrase(),
                        self.src(eb),
                        y.phrase()
                    );
                    self.push(at, "U001", msg);
                    U::Unknown
                }
            }
            (U::Known(x), U::Lit) | (U::Lit, U::Known(x)) => U::Known(x.clone()),
            (U::Lit, U::Lit) => U::Lit,
            _ => U::Unknown,
        }
    }

    fn ex(&mut self, e: &Expr, env: &Env) -> V {
        let v = self.ex_inner(e, env, true);
        if matches!(e.kind, ExprKind::Path(_) | ExprKind::Field(..) | ExprKind::RowField(_)) {
            self.note(e.span.end, &v);
        }
        v
    }

    fn note(&mut self, end: u32, v: &V) {
        if let (Some(names), U::Known(u)) = (self.names.as_deref_mut(), &v.u) {
            if !u.is_one() {
                names.insert(end, u.to_string().replace('·', "*"));
            }
        }
    }

    fn ex_inner(&mut self, e: &Expr, env: &Env, unwrap: bool) -> V {
        let v = self.ex_compute(e, env, unwrap);
        if let Some(t) = self.types.as_deref_mut() {
            let unit = match &v.u {
                U::Known(u) => Some(u.clone()),
                _ => None,
            };
            let adopted = t.map.get(&(e.span.start, e.span.end)).and_then(|i| i.adopted.clone());
            t.map.insert((e.span.start, e.span.end), ExprInfo { ty: v.ty.clone(), unit, lit: v.lit, adopted });
        }
        v
    }

    /// A literal meets a type: it is read as that type, in that unit.
    fn adopt(&mut self, span: Span, ty: &Ty, u: &U) {
        if let Some(t) = self.types.as_deref_mut() {
            let unit = match u {
                U::Known(u) => Some(u.clone()),
                _ => None,
            };
            let e = t.map.entry((span.start, span.end)).or_insert(ExprInfo {
                ty: Ty::Unknown,
                unit: None,
                lit: true,
                adopted: None,
            });
            if e.adopted.is_none() {
                e.adopted = Some((ty.clone(), unit));
            }
        }
    }

    fn ex_compute(&mut self, e: &Expr, env: &Env, unwrap: bool) -> V {
        let prim = |p: &str| Ty::Prim(p.into());
        match &e.kind {
            ExprKind::Number(s) => {
                let f = s.contains('.') || s.contains('e') || s.contains('E');
                V { ty: prim(if f { "f64" } else { "i64" }), u: U::Lit, lit: true }
            }
            ExprKind::NumberUnit(s) => {
                let u = self.literal_unit(e.span, s);
                V { ty: prim("f64"), u, lit: true }
            }
            // A text literal: a `string`, or a specific `id` (there is no other way to write one).
            ExprKind::Str(_) => V::of(prim(STR_LIT)),
            ExprKind::Bool(_) => V::bool(),
            ExprKind::Path(p) => {
                if p.segs.len() == 1 {
                    if let Some(v) = env.lookup(&p.segs[0].text) {
                        return v;
                    }
                }
                V::of(self.an.resolve_path(self.file, p).map(|s| self.an.sym_ty(&s)).unwrap_or(Ty::Unknown))
            }
            ExprKind::Record { path: Some(p), fields } => match self.an.resolve_path(self.file, p) {
                Some(Sym::Item(id)) if matches!(self.an.item(id).kind, ItemKind::Record { .. }) => {
                    self.record_fields(id, fields, true, e.span, env);
                    V::of(Ty::Record(id))
                }
                other => {
                    for (_, x) in fields {
                        self.ex(x, env);
                    }
                    V::of(match other {
                        Some(Sym::Frame(f)) => Ty::Row(f),
                        Some(Sym::Variant { item, .. }) => Ty::Enum(item),
                        _ => Ty::Unknown,
                    })
                }
            },
            ExprKind::Record { path: None, fields } => {
                for (_, x) in fields {
                    self.ex(x, env);
                }
                V::unknown()
            }
            ExprKind::RowField(n) => match &env.sc.row {
                Some(row) => self.member(&V::of(row.clone()), &n.text),
                None => V::unknown(),
            },
            ExprKind::Paren(args) if args.len() == 1 => self.ex_inner(&args[0].value, env, unwrap),
            ExprKind::Paren(args) => {
                let ts = args.iter().map(|a| self.ex(&a.value, env).ty).collect();
                V::of(Ty::Tuple(ts))
            }
            ExprKind::List(xs) => {
                let vs: Vec<V> = xs.iter().map(|x| self.ex(x, env)).collect();
                let Some(first) = vs.first().cloned() else { return V::of(Ty::List(Box::new(Ty::Unknown))) };
                let mut u = first.u.clone();
                for (i, v) in vs.iter().enumerate().skip(1) {
                    if !compat(&first, v) {
                        let msg = format!(
                            "a list holds one type, but `{}` is {} and `{}` is {}",
                            self.src(xs[0].span),
                            self.tn(&first),
                            self.src(xs[i].span),
                            self.tn(v)
                        );
                        self.push(xs[i].span, "T001", msg);
                        continue;
                    }
                    let cur = V { u: u.clone(), ..first.clone() };
                    u = self.unify(&cur, v, xs[0].span, xs[i].span, "a list", xs[i].span);
                }
                let ty = vs.iter().find(|v| !v.lit).unwrap_or(&first).ty.clone();
                V { ty: Ty::List(Box::new(ty)), u, lit: false }
            }
            ExprKind::Field(r, n) => {
                let rv = self.ex(r, env);
                self.member(&rv, &n.text)
            }
            ExprKind::Call(f, args) => self.call(f, args, env, unwrap),
            ExprKind::Update(r, fields) => {
                let rv = self.ex(r, env);
                match &rv.ty {
                    Ty::Record(id) => self.record_fields(*id, fields, false, e.span, env),
                    _ => {
                        for (n, x) in fields {
                            let want = self.member(&rv, &n.text);
                            self.ex_to(x, &want, env, &format!("field `{}`", n.text));
                        }
                    }
                }
                rv
            }
            ExprKind::Neg(x) => {
                let v = self.ex(x, env);
                self.want_num(&v, x.span, "`-`");
                v
            }
            ExprKind::Not(x) => {
                self.cond(x, env, "the operand of `!`");
                V::bool()
            }
            ExprKind::Binary(op @ (BinOp::And | BinOp::Or), a, b) => {
                let w = if *op == BinOp::And { "`&&`" } else { "`||`" };
                self.cond(a, env, &format!("each side of {w}"));
                self.cond(b, env, &format!("each side of {w}"));
                V::bool()
            }
            ExprKind::Binary(op, a, b) => self.arith(*op, a, b, e.span, env),
            ExprKind::Compare(xs, ops) => {
                let vs: Vec<V> = xs.iter().map(|x| self.ex(x, env)).collect();
                for (i, op) in ops.iter().enumerate() {
                    let (a, b) = (&vs[i], &vs[i + 1]);
                    let sym = match op {
                        CmpOp::Eq => "==",
                        CmpOp::Ne => "!=",
                        CmpOp::Lt => "<",
                        CmpOp::Le => "<=",
                        CmpOp::Gt => ">",
                        CmpOp::Ge => ">=",
                    };
                    let span = xs[i].span.to(xs[i + 1].span);
                    if !compat(a, b) {
                        let msg = format!(
                            "`{sym}` compares values of one type, but `{}` is {} and `{}` is {}",
                            self.src(xs[i].span),
                            self.tn(a),
                            self.src(xs[i + 1].span),
                            self.tn(b)
                        );
                        self.push(span, "T001", msg);
                        continue;
                    }
                    if !matches!(op, CmpOp::Eq | CmpOp::Ne) {
                        for (v, x) in [(a, &xs[i]), (b, &xs[i + 1])] {
                            if !ordered(&v.ty) {
                                let msg = format!(
                                    "`{sym}` needs values with an order, but `{}` is {}",
                                    self.src(x.span),
                                    self.an.display(&v.ty)
                                );
                                self.push(x.span, "T001", msg);
                            }
                        }
                    }
                    self.unify(a, b, xs[i].span, xs[i + 1].span, &format!("`{sym}`"), span);
                }
                V::bool()
            }
            ExprKind::Is(x, p) => {
                let v = self.ex_inner(x, env, false);
                self.pattern(p, &v);
                V::bool()
            }
            ExprKind::In(a, b) => {
                let av = self.ex(a, env);
                let bv = self.ex(b, env);
                let el = self.elem(&bv);
                if !compat(&av, &el) {
                    let msg = format!(
                        "`in` looks for {} among {}: `{}` can't be one of them",
                        self.tn(&av),
                        self.an.display(&bv.ty),
                        self.src(a.span)
                    );
                    self.push(e.span, "T001", msg);
                } else {
                    self.unify(&av, &el, a.span, b.span, "`in`", e.span);
                }
                V::bool()
            }
            ExprKind::Range { lo, hi, .. } => {
                let lv = lo.as_ref().map(|x| (self.ex(x, env), x.span));
                let hv = hi.as_ref().map(|x| (self.ex(x, env), x.span));
                let (ty, u) = match (&lv, &hv) {
                    (Some((l, ls)), Some((h, hs))) => {
                        let u = self.unify(l, h, *ls, *hs, "a range", e.span);
                        (if l.lit { h.ty.clone() } else { l.ty.clone() }, u)
                    }
                    (Some((v, _)), None) | (None, Some((v, _))) => (v.ty.clone(), v.u.clone()),
                    (None, None) => (Ty::Unknown, U::Unknown),
                };
                let lit = lv.iter().chain(hv.iter()).all(|(v, _)| v.lit);
                V { ty: Ty::List(Box::new(ty)), u, lit }
            }
            ExprKind::Filter(c, p) => {
                let cv = self.ex(c, env);
                let mut inner = env.clone();
                inner.sc.row = Some(self.an.filter_row(self.file, c, &env.sc));
                self.cond(p, &inner, "a `where` filter");
                cv
            }
            ExprKind::Forall { var, coll, filter, body } => {
                let cv = self.ex(coll, env);
                let el = self.elem(&cv);
                let mut inner = env.clone();
                inner.push(var, el, LocalKind::Quantifier, self.file);
                if let Some(f) = filter {
                    self.cond(f, &inner, "a `where` filter");
                }
                self.cond(body, &inner, "the body of `for`");
                V::bool()
            }
            ExprKind::Implies(a, b) => {
                self.cond(a, env, "the left of `=>`");
                let mut inner = env.clone();
                self.bind_patterns(a, &mut inner);
                self.cond(b, &inner, "the right of `=>`");
                V::bool()
            }
            ExprKind::Then(a, b) => {
                self.ex(a, env);
                self.cond(b, env, "the right of `then`");
                V::bool()
            }
            ExprKind::Error => V::unknown(),
        }
    }

    /// `50[req/s]`: the unit inside the brackets.
    fn literal_unit(&mut self, span: Span, s: &str) -> U {
        let Some(open) = s.find('[') else { return U::Unknown };
        let inner = Span::new(span.start as usize + open + 1, span.end as usize - 1);
        let text = &self.an.file(self.file).text;
        match assay_syntax::parse_expr(text, inner) {
            Some(x) => match self.eval_unit(self.file, &x, 0) {
                Some(u) => U::Known(u),
                None => U::Unknown,
            },
            None => U::Unknown,
        }
    }

    fn want_num(&mut self, v: &V, span: Span, what: &str) -> bool {
        let ok = match &v.ty {
            Ty::Prim(p) => NUM.contains(&p.as_str()) || matches!(p.as_str(), "date" | "timestamp" | "duration"),
            Ty::Option(x) | Ty::Result(x, _) => !known(x) || num_like(x),
            t => !known(t),
        };
        if !ok {
            let msg = format!("{what} needs numbers, but `{}` is {}", self.src(span), self.an.display(&v.ty));
            self.push(span, "T001", msg);
        }
        ok
    }

    fn arith(&mut self, op: BinOp, a: &Expr, b: &Expr, at: Span, env: &Env) -> V {
        let av = self.ex(a, env);
        let bv = self.ex(b, env);
        let sym = match op {
            BinOp::Add => "`+`",
            BinOp::Sub => "`-`",
            BinOp::Mul => "`*`",
            BinOp::Div => "`/`",
            BinOp::Rem => "`%`",
            BinOp::Pow => "`^`",
            BinOp::And | BinOp::Or => unreachable!(),
        };
        if !(self.want_num(&av, a.span, sym) & self.want_num(&bv, b.span, sym)) {
            return V::unknown();
        }
        if !av.lit && !bv.lit && !ty_compat(&av.ty, &bv.ty) {
            let msg = format!(
                "{sym} mixes {} and {}: `{}` and `{}`",
                self.an.display(&av.ty),
                self.an.display(&bv.ty),
                self.src(a.span),
                self.src(b.span)
            );
            self.push(at, "T001", msg);
        }
        // The result type: the operand that isn't a literal, preferring a non-integer.
        let ty = match (&av.ty, &bv.ty) {
            _ if av.lit && !bv.lit => bv.ty.clone(),
            _ if bv.lit && !av.lit => av.ty.clone(),
            (Ty::Prim(p), _) if p != "i64" => av.ty.clone(),
            (_, Ty::Unknown) => av.ty.clone(),
            _ => bv.ty.clone(),
        };
        let lit = av.lit && bv.lit;
        let u = match op {
            BinOp::Add | BinOp::Sub | BinOp::Rem => self.unify(&av, &bv, a.span, b.span, sym, at),
            BinOp::Mul | BinOp::Div => {
                // A literal factor is a plain number of the other side's type.
                if av.lit && !bv.lit {
                    self.adopt(a.span, &bv.ty, &U::Known(Unit::one()));
                } else if bv.lit && !av.lit {
                    self.adopt(b.span, &av.ty, &U::Known(Unit::one()));
                }
                let sign = if op == BinOp::Mul { 1 } else { -1 };
                match (&av.u, &bv.u) {
                    (U::Unknown, _) | (_, U::Unknown) => U::Unknown,
                    (U::Lit, U::Lit) => U::Lit,
                    (U::Known(x), U::Lit) => U::Known(x.clone()),
                    (U::Lit, U::Known(y)) => U::Known(Unit::one().mul(y, sign)),
                    (U::Known(x), U::Known(y)) => U::Known(x.mul(y, sign)),
                }
            }
            BinOp::Pow => {
                if let U::Known(y) = &bv.u {
                    if !y.is_one() {
                        self.push(
                            b.span,
                            "U002",
                            format!("an exponent must be dimensionless, but `{}` is {}", self.src(b.span), y.phrase()),
                        );
                    }
                }
                match (&av.u, const_q(b)) {
                    (U::Known(x), _) if x.is_one() => U::Known(x.clone()),
                    (U::Known(x), Some(q)) => U::Known(x.pow(q)),
                    (U::Lit, _) => U::Lit,
                    _ => U::Unknown,
                }
            }
            BinOp::And | BinOp::Or => unreachable!(),
        };
        V { ty, u, lit }
    }

    // ------------------------------------------------------------ members, calls, records

    /// The element of a collection, keeping its numbers' unit.
    fn elem(&self, v: &V) -> V {
        let u = match &v.ty {
            Ty::List(_) | Ty::Set(_) => v.u.clone(),
            _ => U::Unknown,
        };
        V { ty: self.an.elem(&v.ty), u, lit: v.lit }
    }

    /// `x.name`, with the declared field's unit. On a collection, a projection.
    fn member(&mut self, base: &V, name: &str) -> V {
        let (inner, many) = match &base.ty {
            Ty::List(t) | Ty::Set(t) => ((**t).clone(), true),
            Ty::Option(t) => ((**t).clone(), false),
            t => (t.clone(), false),
        };
        let found = self.field_texpr(&inner, name);
        let mut v = match found {
            Some((f, tx)) => self.texpr_v(f, &tx),
            None => V::of(self.an.member_ty(&inner, name)),
        };
        // Recorded calls (an operation used as a collection) are many.
        if (many || matches!(inner, Ty::Op { .. })) && !matches!(v.ty, Ty::List(_)) {
            v.ty = Ty::List(Box::new(v.ty));
        }
        v
    }

    /// The declared type of a field, column or recorded argument.
    fn field_texpr(&self, t: &Ty, name: &str) -> Option<(FileId, TypeExpr)> {
        match t {
            Ty::Record(id) => match &self.an.item(*id).kind {
                ItemKind::Record { fields, .. } => {
                    fields.iter().find(|f| f.name.text == name).map(|f| (id.file, f.ty.clone()))
                }
                _ => None,
            },
            Ty::Row(fr) => {
                let file = match fr {
                    FrameRef::Item(id) | FrameRef::InStore(id, _) => id.file,
                };
                self.an.frame(*fr)?.fields.iter().find(|f| f.name.text == name).map(|f| (file, f.ty.clone()))
            }
            Ty::Op { owner, name: op } | Ty::CallRecord { owner, name: op } => {
                let (o, sig) = self.an.find_op(*owner, op)?;
                sig.params.iter().find(|p| p.name.text == name).map(|p| (o.file, p.ty.clone()))
            }
            _ => None,
        }
    }

    /// `R { f: v, … }`, `{ f: v }` and `x with { f: v }`: every field exists and fits; a full
    /// construction (`full`) gives every field.
    fn record_fields(&mut self, id: ItemId, fields: &[(Name, Expr)], full: bool, span: Span, env: &Env) {
        let ItemKind::Record { fields: decl, open, name } = &self.an.item(id).kind else { return };
        let (decl, open, rname) = (decl.clone(), open.is_some(), name.text.clone());
        for (n, x) in fields {
            match decl.iter().find(|f| f.name.text == n.text) {
                Some(f) => {
                    let want = self.texpr_v(id.file, &f.ty);
                    self.ex_to(x, &want, env, &format!("field `{}`", n.text));
                }
                None => {
                    self.ex(x, env);
                    if !open {
                        let has: Vec<String> = decl.iter().map(|f| format!("`{}`", f.name.text)).collect();
                        let mut message = format!("`{rname}` has no field `{}`; it has {}", n.text, has.join(", "));
                        let near = crate::suggest::closest(&n.text, decl.iter().map(|f| f.name.text.as_str()));
                        let fix = near.map(|near| {
                            message.push_str(&format!("; did you mean `{near}`?"));
                            assay_syntax::Fix {
                                title: format!("Change to `{near}`"),
                                edits: vec![(n.span, near.to_string())],
                                safe: false,
                            }
                        });
                        self.push_fix(n.span, "N001", message, fix);
                    }
                }
            }
        }
        if full {
            let missing: Vec<String> = decl
                .iter()
                .filter(|f| !fields.iter().any(|(n, _)| n.text == f.name.text))
                .map(|f| format!("`{}`", f.name.text))
                .collect();
            if !missing.is_empty() {
                let s = if missing.len() == 1 { "" } else { "s" };
                self.push(span, "T002", format!("`{rname}` is missing field{s} {}: give every field, or start from a value with `x with {{ … }}`", missing.join(", ")));
            }
        }
    }

    fn call(&mut self, f: &Expr, args: &[Arg], env: &Env, unwrap: bool) -> V {
        let fv = self.ex(f, env);
        let callee = self.src(f.span);
        match &fv.ty {
            Ty::Op { owner, name } => {
                let Some((o, sig)) = self.an.find_op(*owner, name) else { return self.args_only(args, env) };
                let params: Vec<Field> = sig.params.clone();
                let ret = sig.ret.clone();
                if args.len() != params.len() && args.iter().all(|a| a.name.is_none()) {
                    let msg = format!(
                        "`{callee}` takes {} argument{}, but this passes {}",
                        params.len(),
                        if params.len() == 1 { "" } else { "s" },
                        args.len()
                    );
                    self.push(f.span, "T001", msg);
                }
                for (i, a) in args.iter().enumerate() {
                    let p = match &a.name {
                        Some(n) => params.iter().find(|p| p.name.text == n.text),
                        None => params.get(i),
                    };
                    match p {
                        Some(p) => {
                            let want = self.texpr_v(o.file, &p.ty);
                            self.ex_to(&a.value, &want, env, &format!("argument `{}`", p.name.text));
                        }
                        None => {
                            self.ex(&a.value, env);
                        }
                    }
                }
                let mut v = match &ret {
                    Some(r) => self.texpr_v(o.file, r),
                    None => V::of(Ty::Tuple(vec![])),
                };
                if unwrap {
                    if let Ty::Result(ok, _) = v.ty {
                        v.ty = *ok;
                    }
                }
                v
            }
            Ty::Record(id) if !matches!(f.kind, ExprKind::Record { .. }) => {
                // Construction by position, in declaration order.
                let id = *id;
                let ItemKind::Record { fields, name, .. } = &self.an.item(id).kind else { return V::unknown() };
                let (fields, rname) = (fields.clone(), name.text.clone());
                for (i, a) in args.iter().enumerate() {
                    match fields.get(i) {
                        Some(fd) => {
                            let want = self.texpr_v(id.file, &fd.ty);
                            self.ex_to(&a.value, &want, env, &format!("field `{}`", fd.name.text));
                        }
                        None => {
                            self.ex(&a.value, env);
                        }
                    }
                }
                if args.len() < fields.len() {
                    let missing: Vec<String> =
                        fields[args.len()..].iter().map(|f| format!("`{}`", f.name.text)).collect();
                    let s = if missing.len() == 1 { "" } else { "s" };
                    self.push(
                        f.span.to(args.last().map(|a| a.value.span).unwrap_or(f.span)),
                        "T002",
                        format!(
                            "`{rname}(…)` is missing field{s} {}: by position, give every field in order",
                            missing.join(", ")
                        ),
                    );
                } else if args.len() > fields.len() {
                    self.push(
                        args[fields.len()].value.span,
                        "T001",
                        format!(
                            "`{rname}` has {} field{}, but this passes {}",
                            fields.len(),
                            if fields.len() == 1 { "" } else { "s" },
                            args.len()
                        ),
                    );
                }
                V::of(Ty::Record(id))
            }
            Ty::Enum(item) => {
                // A variant with values: `OutOfStock(sku)`.
                let item = *item;
                let tys: Vec<TypeExpr> = match (&f.kind, &self.an.item(item).kind) {
                    (ExprKind::Path(p), ItemKind::Enum { variants, .. }) => variants
                        .iter()
                        .find(|v| v.name.text == p.last().text)
                        .map(|v| v.tuple.clone())
                        .unwrap_or_default(),
                    _ => Vec::new(),
                };
                for (i, a) in args.iter().enumerate() {
                    match tys.get(i) {
                        Some(t) => {
                            let want = self.texpr_v(item.file, t);
                            self.ex_to(&a.value, &want, env, &format!("`{callee}`'s value"));
                        }
                        None => {
                            self.ex(&a.value, env);
                        }
                    }
                }
                V::of(Ty::Enum(item))
            }
            Ty::StdFn(n) => {
                let n = n.clone();
                self.std(&n, args, env)
            }
            _ => self.args_only(args, env),
        }
    }

    fn args_only(&mut self, args: &[Arg], env: &Env) -> V {
        for a in args {
            self.ex(&a.value, env);
        }
        V::unknown()
    }

    fn std(&mut self, n: &str, args: &[Arg], env: &Env) -> V {
        let vs: Vec<V> = args.iter().map(|a| self.ex(&a.value, env)).collect();
        let span = |i: usize| args[i].value.span;
        let f64v = |u: U| V { ty: Ty::Prim("f64".into()), u, lit: false };
        let one = || U::Known(Unit::one());
        match (n, vs.len()) {
            ("exp" | "log" | "sin" | "cos", 1) => {
                if self.want_num(&vs[0], span(0), &format!("`{n}`")) {
                    self.dimensionless(&vs[0], span(0), n);
                }
                f64v(one())
            }
            ("sqrt", 1) => {
                self.want_num(&vs[0], span(0), "`sqrt`");
                f64v(match &vs[0].u {
                    U::Known(u) => U::Known(u.pow(Q(1, 2))),
                    u => u.clone(),
                })
            }
            ("pow", 2) => {
                self.dimensionless(&vs[1], span(1), "pow");
                f64v(match (&vs[0].u, const_q(&args[1].value)) {
                    (U::Known(u), _) if u.is_one() => one(),
                    (U::Known(u), Some(q)) => U::Known(u.pow(q)),
                    (U::Lit, _) => U::Lit,
                    _ => U::Unknown,
                })
            }
            ("min" | "max", 2) => {
                if !compat(&vs[0], &vs[1]) {
                    let msg = format!(
                        "`{n}` compares values of one type, but `{}` is {} and `{}` is {}",
                        self.src(span(0)),
                        self.tn(&vs[0]),
                        self.src(span(1)),
                        self.tn(&vs[1])
                    );
                    self.push(span(0).to(span(1)), "T001", msg);
                    return V::unknown();
                }
                let u = self.unify(&vs[0], &vs[1], span(0), span(1), &format!("`{n}`"), span(0).to(span(1)));
                let ty = if vs[0].lit { vs[1].ty.clone() } else { vs[0].ty.clone() };
                V { ty, u, lit: vs[0].lit && vs[1].lit }
            }
            ("min" | "max" | "sum" | "one", 1) => self.elem(&vs[0]),
            ("abs" | "old" | "sort" | "reverse", 1) => vs[0].clone(),
            ("latency", _) => {
                V { ty: Ty::Prim("duration".into()), u: U::Known(std_unit("s").expect("std unit")), lit: false }
            }
            ("count" | "len", _) => V { ty: Ty::Prim("u64".into()), u: one(), lit: false },
            ("set", 1) => {
                let el = self.elem(&vs[0]);
                V { ty: Ty::Set(Box::new(el.ty)), u: el.u, lit: false }
            }
            ("keys", 1) => match &vs[0].ty {
                Ty::Map(k, _) => V::of(Ty::List(k.clone())),
                _ => V::unknown(),
            },
            ("values", 1) => match &vs[0].ty {
                Ty::Map(_, v) => V { ty: Ty::List(v.clone()), u: vs[0].u.clone(), lit: false },
                _ => V::unknown(),
            },
            ("slope", 2) => f64v(match (&vs[0].u, &vs[1].u) {
                (U::Known(a), U::Known(b)) => U::Known(a.mul(b, -1)),
                _ => U::Unknown,
            }),
            ("Ok", 1) => {
                V { ty: Ty::Result(Box::new(vs[0].ty.clone()), Box::new(Ty::Unknown)), u: vs[0].u.clone(), lit: false }
            }
            ("Err", 1) => V::of(Ty::Result(Box::new(Ty::Unknown), Box::new(vs[0].ty.clone()))),
            ("Some", 1) => V { ty: Ty::Option(Box::new(vs[0].ty.clone())), u: vs[0].u.clone(), lit: false },
            _ => match crate::vocab::vocab().std(n).and_then(|e| e.returns.clone()) {
                Some(r) => V::of(Ty::Prim(r)),
                None => V::unknown(),
            },
        }
    }

    fn dimensionless(&mut self, v: &V, span: Span, f: &str) {
        if let U::Known(u) = &v.u {
            if !u.is_one() {
                self.push(
                    span,
                    "U002",
                    format!("`{f}` needs a dimensionless argument, but `{}` is {}", self.src(span), u.phrase()),
                );
            }
        }
    }

    // ------------------------------------------------------------ patterns

    fn bind_patterns(&mut self, e: &Expr, env: &mut Env) {
        match &e.kind {
            ExprKind::Is(x, p) => {
                let v = self.ex_inner(x, env, false);
                self.bind_pattern(p, &v, env);
            }
            ExprKind::Binary(BinOp::And, a, b) => {
                self.bind_patterns(a, env);
                self.bind_patterns(b, env);
            }
            _ => {}
        }
    }

    /// The values a pattern's parts match: `Ok(x)` the success, a variant its fields.
    fn pattern_parts(&mut self, path: &Path, v: &V) -> Vec<V> {
        let n = path.last().text.as_str();
        match (n, &v.ty) {
            ("Ok", Ty::Result(a, _)) | ("Some", Ty::Option(a)) => {
                vec![V { ty: (**a).clone(), u: v.u.clone(), lit: false }]
            }
            ("Err", Ty::Result(_, b)) => vec![V::of((**b).clone())],
            _ => match self.an.resolve_path(self.file, path) {
                Some(Sym::Variant { item, idx }) => match &self.an.item(item).kind {
                    ItemKind::Enum { variants, .. } => {
                        let tys = variants[idx as usize].tuple.clone();
                        tys.iter().map(|t| self.texpr_v(item.file, t)).collect()
                    }
                    _ => Vec::new(),
                },
                _ => Vec::new(),
            },
        }
    }

    fn bind_pattern(&mut self, p: &Pattern, v: &V, env: &mut Env) {
        if let Pattern::Path { path, args } = p {
            let n = &path.last().text;
            if path.segs.len() == 1 && args.is_empty() && n.chars().next().is_some_and(|c| c.is_lowercase()) {
                env.push(path.last(), v.clone(), LocalKind::Pattern, self.file);
                return;
            }
            let parts = self.pattern_parts(path, v);
            for (i, a) in args.iter().enumerate() {
                let pv = parts.get(i).cloned().unwrap_or_else(V::unknown);
                self.bind_pattern(a, &pv, env);
            }
        }
    }

    /// `x is Pattern`: a variant of another enum can never match.
    fn pattern(&mut self, p: &Pattern, v: &V) {
        let Pattern::Path { path, args } = p else { return };
        let n = &path.last().text;
        if path.segs.len() == 1 && args.is_empty() && n.chars().next().is_some_and(|c| c.is_lowercase()) {
            return;
        }
        let target = match &v.ty {
            Ty::Result(a, b) => match n.as_str() {
                "Ok" => Some((**a).clone()),
                "Err" => Some((**b).clone()),
                _ => None,
            },
            Ty::Option(a) if n == "Some" => Some((**a).clone()),
            _ => None,
        };
        if let Some(inner) = target {
            if let Some(Pattern::Path { .. }) = args.first() {
                let iv = V::of(inner);
                self.pattern(&args[0], &iv);
            }
            return;
        }
        if let (Ty::Enum(want), Some(Sym::Variant { item, .. })) = (&v.ty, self.an.resolve_path(self.file, path)) {
            if *want != item {
                let msg = format!(
                    "`{}` is a variant of `{}`, but the value is {}",
                    path.text(),
                    self.an.display(&Ty::Enum(item)),
                    self.an.display(&v.ty)
                );
                self.push(path.span, "T001", msg);
            }
        }
    }
}

/// Values with an order: numbers, text, dates and times; sets (subset).
fn ordered(t: &Ty) -> bool {
    match t {
        Ty::Prim(p) => p != "bool" && p != "id" && p != "bytes",
        Ty::Option(x) | Ty::Result(x, _) => ordered(x),
        Ty::Set(_) | Ty::List(_) => true,
        t => !known(t),
    }
}

/// A constant exponent: `2`, `-1`, `(1/2)`.
fn const_q(e: &Expr) -> Option<Q> {
    match &e.kind {
        ExprKind::Number(s) => s.replace('_', "").parse::<i64>().ok().map(|n| Q(n, 1)),
        ExprKind::Neg(x) => const_q(x).map(|q| Q(-q.0, q.1)),
        ExprKind::Paren(a) if a.len() == 1 => const_q(&a[0].value),
        ExprKind::Binary(BinOp::Div, a, b) => {
            let (a, b) = (const_q(a)?, const_q(b)?);
            Q::new(a.0 * b.1, a.1 * b.0)
        }
        _ => None,
    }
}
