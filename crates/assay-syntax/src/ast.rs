//! Typed syntax tree. Every node keeps its span, so tools can map positions both ways.

use crate::Span;

#[derive(Clone, Debug, PartialEq)]
pub struct Name {
    pub text: String,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Path {
    pub segs: Vec<Name>,
    pub span: Span,
}

impl Path {
    pub fn text(&self) -> String {
        self.segs.iter().map(|s| s.text.as_str()).collect::<Vec<_>>().join("::")
    }
    pub fn last(&self) -> &Name {
        self.segs.last().expect("a path has at least one segment")
    }
    pub fn as_single(&self) -> Option<&str> {
        match self.segs.as_slice() {
            [only] => Some(only.text.as_str()),
            _ => None,
        }
    }
    pub fn is_single(&self, s: &str) -> bool {
        self.as_single() == Some(s)
    }
}

#[derive(Clone, Debug, Default)]
pub struct File {
    pub package: Option<Path>,
    pub uses: Vec<Use>,
    pub items: Vec<Item>,
}

/// One imported name: `use a::b::{c, d}` gives two `Use`s, `a::b::c` and `a::b::d`.
#[derive(Clone, Debug)]
pub struct Use {
    pub path: Vec<Name>,
    pub glob: bool,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Item {
    pub kind: ItemKind,
    pub doc: Option<String>,
    /// Attributes written before the item, which describe all of it: `@requires(X) view V`.
    /// A frame's are also in its `Frame::attrs`.
    pub attrs: Vec<Attr>,
    pub span: Span,
    /// The span of the item's keyword.
    pub kw_span: Span,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IfaceKind {
    Interface,
    External,
    Component,
    Surface,
    /// A screen of a user interface: who may open it, what it offers, what that calls.
    View,
}

#[derive(Clone, Debug)]
pub enum ItemKind {
    Unit {
        name: Name,
        value: Option<Expr>,
    },
    /// `type X = T` is an alias; `type X` declares an opaque type (`ty` is `None`).
    Type {
        name: Name,
        ty: Option<TypeExpr>,
    },
    /// `open` is the span of a trailing `..`: more fields may exist (a draft).
    Record {
        name: Name,
        fields: Vec<Field>,
        open: Option<Span>,
    },
    Enum {
        name: Name,
        variants: Vec<Variant>,
    },
    /// `interface`, `external`, `component`, `surface` and `view` share one body grammar.
    Iface {
        kind: IfaceKind,
        name: Name,
        members: Vec<Member>,
    },
    Subsystem {
        name: Name,
        members: Vec<Path>,
    },
    Store {
        name: Name,
        store_kind: Name,
        frames: Vec<Frame>,
    },
    Frame(Frame),
    Machine {
        name: Name,
        target: Option<Expr>,
        transitions: Vec<Transition>,
    },
    Invariants {
        tol: Option<Vec<Expr>>,
        stmts: Vec<Stmt>,
    },
    Laws(Laws),
    Formula {
        target: Path,
        op: Name,
        stmts: Vec<Stmt>,
    },
    Rules {
        stmts: Vec<Stmt>,
    },
    Budgets {
        stmts: Vec<Stmt>,
    },
    Sketch {
        title: Str,
        stmts: Vec<Stmt>,
    },
    Open {
        text: Str,
    },
    Free {
        topic: Str,
        bounds: Vec<Str>,
    },
    Bind {
        package: Path,
        lang: Name,
        root: Str,
        entries: Vec<BindEntry>,
    },
}

impl ItemKind {
    /// The declared name, for items that have one.
    pub fn name(&self) -> Option<&Name> {
        match self {
            ItemKind::Unit { name, .. }
            | ItemKind::Type { name, .. }
            | ItemKind::Record { name, .. }
            | ItemKind::Enum { name, .. }
            | ItemKind::Iface { name, .. }
            | ItemKind::Subsystem { name, .. }
            | ItemKind::Store { name, .. }
            | ItemKind::Machine { name, .. } => Some(name),
            ItemKind::Frame(f) => Some(&f.name),
            _ => None,
        }
    }

    pub fn keyword(&self) -> &'static str {
        match self {
            ItemKind::Unit { .. } => "unit",
            ItemKind::Type { .. } => "type",
            ItemKind::Record { .. } => "record",
            ItemKind::Enum { .. } => "enum",
            ItemKind::Iface { kind: IfaceKind::Interface, .. } => "interface",
            ItemKind::Iface { kind: IfaceKind::External, .. } => "external",
            ItemKind::Iface { kind: IfaceKind::Component, .. } => "component",
            ItemKind::Iface { kind: IfaceKind::Surface, .. } => "surface",
            ItemKind::Iface { kind: IfaceKind::View, .. } => "view",
            ItemKind::Subsystem { .. } => "subsystem",
            ItemKind::Store { .. } => "store",
            ItemKind::Frame(_) => "frame",
            ItemKind::Machine { .. } => "machine",
            ItemKind::Invariants { .. } => "invariants",
            ItemKind::Laws(_) => "laws",
            ItemKind::Formula { .. } => "formula",
            ItemKind::Rules { .. } => "rules",
            ItemKind::Budgets { .. } => "budgets",
            ItemKind::Sketch { .. } => "sketch",
            ItemKind::Open { .. } => "open",
            ItemKind::Free { .. } => "free",
            ItemKind::Bind { .. } => "bind",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Str {
    /// The contents, without quotes; escapes are kept as written.
    pub text: String,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Field {
    pub name: Name,
    pub ty: TypeExpr,
    pub doc: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Variant {
    pub name: Name,
    pub tuple: Vec<TypeExpr>,
    pub fields: Vec<Field>,
    pub doc: Option<String>,
}

#[derive(Clone, Debug)]
pub struct TypeExpr {
    pub base: TypeRef,
    pub attrs: Vec<Attr>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum TypeRef {
    Path { path: Path, args: Vec<TypeExpr> },
    Tuple(Vec<TypeExpr>),
}

#[derive(Clone, Debug)]
pub struct Attr {
    pub name: Name,
    pub args: Option<Vec<Arg>>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum Member {
    Fn(FnSig),
    Effects(Effects),
    Provides(Vec<Path>),
    Uses(Vec<Path>),
    Param { name: Name, ty: TypeExpr, doc: Option<String> },
}

#[derive(Clone, Debug)]
pub struct FnSig {
    pub attrs: Vec<Attr>,
    pub is_async: bool,
    pub name: Name,
    pub params: Vec<Field>,
    pub ret: Option<TypeExpr>,
    pub effects: Option<Effects>,
    pub doc: Option<String>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Effects {
    pub none: bool,
    pub list: Vec<Effect>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Effect {
    pub path: Vec<Name>,
    pub args: Vec<Expr>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Frame {
    pub name: Name,
    pub fields: Vec<Field>,
    pub attrs: Vec<Attr>,
    /// `..`: the table may have more columns, and clauses may use them before they're declared.
    pub open: Option<Span>,
    pub doc: Option<String>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Transition {
    pub from: Name,
    pub to: Vec<Name>,
}

#[derive(Clone, Debug)]
pub struct Laws {
    pub binders: Vec<Binder>,
    pub mods: Vec<Mod>,
    pub stmts: Vec<Stmt>,
}

#[derive(Clone, Debug)]
pub enum Binder {
    /// `x: T`, optionally `except { … }`: generated values.
    Gen { name: Name, ty: TypeExpr, except: Vec<Path> },
    /// `x in C`: existing data.
    Data { name: Name, coll: Expr },
}

impl Binder {
    pub fn name(&self) -> &Name {
        match self {
            Binder::Gen { name, .. } | Binder::Data { name, .. } => name,
        }
    }
}

#[derive(Clone, Debug)]
pub enum Mod {
    Where(Expr),
    Given(Vec<Given>),
    Under(Vec<Expr>),
    Tol(Vec<Expr>),
}

#[derive(Clone, Debug)]
pub struct Given {
    pub target: Vec<Name>,
    pub value: GivenValue,
}

#[derive(Clone, Debug)]
pub enum GivenValue {
    Eq(Expr),
    Is(Pattern),
}

#[derive(Clone, Debug)]
pub enum Stmt {
    Let {
        name: Name,
        ty: Option<TypeExpr>,
        value: Expr,
        span: Span,
    },
    Entry(Entry),
    /// Only inside a sketch.
    Fn(FnSig),
    Effects(Effects),
    Laws(Box<Item>),
    Open(Str),
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub name: Name,
    pub mods: Vec<Mod>,
    pub body: Expr,
    pub tol: Option<Vec<Expr>>,
    pub except: Option<Vec<Path>>,
    pub because: Option<Str>,
    /// Attributes after the qualifiers, which describe the entry: `@allow(float_compare, because: "…")`.
    pub attrs: Vec<Attr>,
    pub doc: Option<String>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct BindEntry {
    pub name: Name,
    pub kind: Name,
    pub args: Vec<Arg>,
}

#[derive(Clone, Debug)]
pub struct Arg {
    pub name: Option<Name>,
    pub value: Expr,
}

#[derive(Clone, Debug)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Pow,
    And,
    Or,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CmpOp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Clone, Debug)]
pub enum ExprKind {
    Number(String),
    NumberUnit(String),
    Str(String),
    Bool(bool),
    Path(Path),
    /// `Name { f: e }`, or an anonymous `{ f: e }` when `path` is `None`.
    Record {
        path: Option<Path>,
        fields: Vec<(Name, Expr)>,
    },
    /// `.field` inside a filter: a field of the current row.
    RowField(Name),
    /// `(a)` or a tuple `(a, b)`.
    Paren(Vec<Arg>),
    List(Vec<Expr>),
    Field(Box<Expr>, Name),
    Call(Box<Expr>, Vec<Arg>),
    Update(Box<Expr>, Vec<(Name, Expr)>),
    Neg(Box<Expr>),
    Not(Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    /// A comparison chain: `a <= b <= c`.
    Compare(Vec<Expr>, Vec<CmpOp>),
    Is(Box<Expr>, Pattern),
    In(Box<Expr>, Box<Expr>),
    Range {
        lo: Option<Box<Expr>>,
        hi: Option<Box<Expr>>,
        inclusive: bool,
    },
    Filter(Box<Expr>, Box<Expr>),
    Forall {
        var: Name,
        coll: Box<Expr>,
        filter: Option<Box<Expr>>,
        body: Box<Expr>,
    },
    Implies(Box<Expr>, Box<Expr>),
    Then(Box<Expr>, Box<Expr>),
    Error,
}

#[derive(Clone, Debug)]
pub enum Pattern {
    Wild(Span),
    Lit(Box<Expr>),
    /// `Ok(x)`, `Err(Declined)`, `Paid`, or a lower-case binding `x`.
    Path {
        path: Path,
        args: Vec<Pattern>,
    },
}

fn walk_pattern<'a>(p: &'a Pattern, f: &mut dyn FnMut(&'a Expr)) {
    match p {
        Pattern::Wild(_) => {}
        Pattern::Lit(e) => walk_expr(e, f),
        Pattern::Path { args, .. } => {
            for a in args {
                walk_pattern(a, f);
            }
        }
    }
}

/// Calls `f` on every expression in the tree, outermost first.
pub fn walk_expr<'a>(e: &'a Expr, f: &mut dyn FnMut(&'a Expr)) {
    f(e);
    match &e.kind {
        ExprKind::Record { fields, .. } => {
            for (_, v) in fields {
                walk_expr(v, f);
            }
        }
        ExprKind::Update(b, fields) => {
            walk_expr(b, f);
            for (_, v) in fields {
                walk_expr(v, f);
            }
        }
        ExprKind::Paren(args) => args.iter().for_each(|a| walk_expr(&a.value, f)),
        ExprKind::List(xs) => xs.iter().for_each(|x| walk_expr(x, f)),
        ExprKind::Field(b, _) | ExprKind::Neg(b) | ExprKind::Not(b) => walk_expr(b, f),
        ExprKind::Is(b, pat) => {
            walk_expr(b, f);
            walk_pattern(pat, f);
        }
        ExprKind::Call(b, args) => {
            walk_expr(b, f);
            args.iter().for_each(|a| walk_expr(&a.value, f));
        }
        ExprKind::Binary(_, a, b)
        | ExprKind::In(a, b)
        | ExprKind::Filter(a, b)
        | ExprKind::Implies(a, b)
        | ExprKind::Then(a, b) => {
            walk_expr(a, f);
            walk_expr(b, f);
        }
        ExprKind::Compare(xs, _) => xs.iter().for_each(|x| walk_expr(x, f)),
        ExprKind::Range { lo, hi, .. } => {
            if let Some(x) = lo {
                walk_expr(x, f);
            }
            if let Some(x) = hi {
                walk_expr(x, f);
            }
        }
        ExprKind::Forall { coll, filter, body, .. } => {
            walk_expr(coll, f);
            if let Some(x) = filter {
                walk_expr(x, f);
            }
            walk_expr(body, f);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse_expr;

    #[test]
    fn walk_expr_visits_pattern_literals() {
        let src = "x is Ok(42)";
        let expr = parse_expr(src, Span::new(0, src.len())).unwrap();
        let mut nums = Vec::new();
        walk_expr(&expr, &mut |e| {
            if let ExprKind::Number(n) = &e.kind {
                nums.push(n.clone());
            }
        });
        assert_eq!(nums, vec!["42"]);

        let src2 = "x is \"hi\"";
        let expr2 = parse_expr(src2, Span::new(0, src2.len())).unwrap();
        let mut strs = Vec::new();
        walk_expr(&expr2, &mut |e| {
            if let ExprKind::Str(s) = &e.kind {
                strs.push(s.clone());
            }
        });
        assert_eq!(strs, vec!["hi"]);
    }

    #[test]
    fn path_as_single_and_is_single() {
        let single = Path { segs: vec![Name { text: "foo".into(), span: Span::new(0, 3) }], span: Span::new(0, 3) };
        assert_eq!(single.as_single(), Some("foo"));
        assert!(single.is_single("foo"));
        assert!(!single.is_single("bar"));

        let multi = Path {
            segs: vec![
                Name { text: "a".into(), span: Span::new(0, 1) },
                Name { text: "b".into(), span: Span::new(3, 4) },
            ],
            span: Span::new(0, 4),
        };
        assert_eq!(multi.as_single(), None);
        assert!(!multi.is_single("a"));
    }
}
