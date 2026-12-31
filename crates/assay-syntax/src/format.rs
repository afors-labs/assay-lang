//! The formatter (`assay fmt`): one layout for every spec.
//!
//! Assay is free form, so layout never changes what a spec means; the formatter gives every
//! spec the same one. It works on the lossless token stream, so comments stay where they are,
//! and it keeps the author's line breaks except where a rule adds one:
//!
//! - four spaces per level: one level inside each `{`, `(` or `[` (brackets opened on one
//!   line count once), and one more for a line that continues a clause (`&&`, `.`, `|`, an
//!   attribute `@…`, …);
//! - runs of spaces become one (no column alignment), and lines lose trailing spaces;
//! - at most one blank line, and none just inside `{` or `}`;
//! - a body that spans lines starts and ends on lines of its own; a one-line body with more
//!   than one member opens, one member per line;
//! - an entry's `where` starts an indented line of its own (it isn't a filter), and so does
//!   each of that entry's other qualifiers;
//! - a line over [`WIDTH`] is wrapped: a long header puts its attributes on indented lines
//!   below the name (and its `{` on a line of its own), a long one-line body or list opens, a
//!   `fn`'s parameters go one per line, a long entry's qualifiers go one per line below its
//!   property, a long property breaks before its outermost operators (the loosest first:
//!   `then`, `=>`, `||`, `&&`, comparisons, `+ -`, `* / %`), and a long `||` / `&&` formula in
//!   brackets breaks before its operators.
//!
//! The result is parsed again and must give the same tree, positions aside. If it doesn't,
//! the formatter refuses rather than change what a spec means.

use std::collections::HashSet;

use crate::lexer::{cont_after, cont_before, lex, Kw, Token, T};
use crate::{ast, parse, Span};

/// The line width the formatter wraps at.
pub const WIDTH: usize = 100;
const INDENT: &str = "    ";

#[derive(Clone, Copy, PartialEq, Eq)]
enum FnState {
    None,
    Name,
    Params,
}

/// Formats a whole file. `Err` when the file has syntax errors, or (a formatter bug) when the
/// result would mean something else.
pub fn format(src: &str) -> Result<String, String> {
    let before = parse(src);
    if let Some(e) = before.errors.first() {
        return Err(format!(
            "{} syntax error{} (the first: {}); fix them before formatting",
            before.errors.len(),
            if before.errors.len() == 1 { "" } else { "s" },
            e.message
        ));
    }
    // Wrapping can move text to a new line (a header's attributes, say), and what follows it
    // must then be indented again: repeat until nothing changes.
    let mut out = wrap(&layout(src, &before));
    for _ in 0..4 {
        let again = wrap(&layout(&out, &parse(&out)));
        if again == out {
            break;
        }
        out = again;
    }
    let after = parse(&out);
    if !after.errors.is_empty() || !before.file.ast_eq(&after.file) {
        return Err(
            "formatting would change the file's meaning, so it was left as it is (a formatter bug: please report it)"
                .into(),
        );
    }
    Ok(out)
}

/// Structural AST equality ignoring source spans, for comparing two layouts of the same spec.
trait AstEq {
    fn ast_eq(&self, other: &Self) -> bool;
}

impl AstEq for Span {
    fn ast_eq(&self, _other: &Self) -> bool {
        true
    }
}

impl AstEq for String {
    fn ast_eq(&self, other: &Self) -> bool {
        self == other
    }
}

impl AstEq for bool {
    fn ast_eq(&self, other: &Self) -> bool {
        self == other
    }
}

impl<T: AstEq> AstEq for Option<T> {
    fn ast_eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Some(a), Some(b)) => a.ast_eq(b),
            (None, None) => true,
            _ => false,
        }
    }
}

impl<T: AstEq> AstEq for Vec<T> {
    fn ast_eq(&self, other: &Self) -> bool {
        self.len() == other.len() && self.iter().zip(other).all(|(a, b)| a.ast_eq(b))
    }
}

impl<T: AstEq> AstEq for Box<T> {
    fn ast_eq(&self, other: &Self) -> bool {
        (**self).ast_eq(&**other)
    }
}

impl<A: AstEq, B: AstEq> AstEq for (A, B) {
    fn ast_eq(&self, other: &Self) -> bool {
        self.0.ast_eq(&other.0) && self.1.ast_eq(&other.1)
    }
}

impl AstEq for ast::Name {
    fn ast_eq(&self, other: &Self) -> bool {
        let Self { text, span } = self;
        text.ast_eq(&other.text) && span.ast_eq(&other.span)
    }
}

impl AstEq for ast::Path {
    fn ast_eq(&self, other: &Self) -> bool {
        let Self { segs, span } = self;
        segs.ast_eq(&other.segs) && span.ast_eq(&other.span)
    }
}

impl AstEq for ast::File {
    fn ast_eq(&self, other: &Self) -> bool {
        let Self { package, uses, items } = self;
        package.ast_eq(&other.package) && uses.ast_eq(&other.uses) && items.ast_eq(&other.items)
    }
}

impl AstEq for ast::Use {
    fn ast_eq(&self, other: &Self) -> bool {
        let Self { path, glob, span } = self;
        path.ast_eq(&other.path) && glob.ast_eq(&other.glob) && span.ast_eq(&other.span)
    }
}

impl AstEq for ast::Item {
    fn ast_eq(&self, other: &Self) -> bool {
        let Self { kind, doc, attrs, span, kw_span } = self;
        kind.ast_eq(&other.kind)
            && doc.ast_eq(&other.doc)
            && attrs.ast_eq(&other.attrs)
            && span.ast_eq(&other.span)
            && kw_span.ast_eq(&other.kw_span)
    }
}

impl AstEq for ast::ItemKind {
    fn ast_eq(&self, other: &Self) -> bool {
        use ast::ItemKind::*;
        match (self, other) {
            (Unit { name: a1, value: a2 }, Unit { name: b1, value: b2 }) => a1.ast_eq(b1) && a2.ast_eq(b2),
            (Type { name: a1, ty: a2 }, Type { name: b1, ty: b2 }) => a1.ast_eq(b1) && a2.ast_eq(b2),
            (Record { name: a1, fields: a2, open: a3 }, Record { name: b1, fields: b2, open: b3 }) => {
                a1.ast_eq(b1) && a2.ast_eq(b2) && a3.ast_eq(b3)
            }
            (Enum { name: a1, variants: a2 }, Enum { name: b1, variants: b2 }) => a1.ast_eq(b1) && a2.ast_eq(b2),
            (Iface { kind: a1, name: a2, members: a3 }, Iface { kind: b1, name: b2, members: b3 }) => {
                a1 == b1 && a2.ast_eq(b2) && a3.ast_eq(b3)
            }
            (Subsystem { name: a1, members: a2 }, Subsystem { name: b1, members: b2 }) => {
                a1.ast_eq(b1) && a2.ast_eq(b2)
            }
            (Store { name: a1, store_kind: a2, frames: a3 }, Store { name: b1, store_kind: b2, frames: b3 }) => {
                a1.ast_eq(b1) && a2.ast_eq(b2) && a3.ast_eq(b3)
            }
            (Frame(a), Frame(b)) => a.ast_eq(b),
            (Machine { name: a1, target: a2, transitions: a3 }, Machine { name: b1, target: b2, transitions: b3 }) => {
                a1.ast_eq(b1) && a2.ast_eq(b2) && a3.ast_eq(b3)
            }
            (Invariants { tol: a1, stmts: a2 }, Invariants { tol: b1, stmts: b2 }) => a1.ast_eq(b1) && a2.ast_eq(b2),
            (Laws(a), Laws(b)) => a.ast_eq(b),
            (Formula { target: a1, op: a2, stmts: a3 }, Formula { target: b1, op: b2, stmts: b3 }) => {
                a1.ast_eq(b1) && a2.ast_eq(b2) && a3.ast_eq(b3)
            }
            (Rules { stmts: a }, Rules { stmts: b }) => a.ast_eq(b),
            (Budgets { stmts: a }, Budgets { stmts: b }) => a.ast_eq(b),
            (Sketch { title: a1, stmts: a2 }, Sketch { title: b1, stmts: b2 }) => a1.ast_eq(b1) && a2.ast_eq(b2),
            (Open { text: a }, Open { text: b }) => a.ast_eq(b),
            (Free { topic: a1, bounds: a2 }, Free { topic: b1, bounds: b2 }) => a1.ast_eq(b1) && a2.ast_eq(b2),
            (
                Bind { package: a1, lang: a2, root: a3, entries: a4 },
                Bind { package: b1, lang: b2, root: b3, entries: b4 },
            ) => a1.ast_eq(b1) && a2.ast_eq(b2) && a3.ast_eq(b3) && a4.ast_eq(b4),
            _ => false,
        }
    }
}

impl AstEq for ast::Str {
    fn ast_eq(&self, other: &Self) -> bool {
        let Self { text, span } = self;
        text.ast_eq(&other.text) && span.ast_eq(&other.span)
    }
}

impl AstEq for ast::Field {
    fn ast_eq(&self, other: &Self) -> bool {
        let Self { name, ty, doc } = self;
        name.ast_eq(&other.name) && ty.ast_eq(&other.ty) && doc.ast_eq(&other.doc)
    }
}

impl AstEq for ast::Variant {
    fn ast_eq(&self, other: &Self) -> bool {
        let Self { name, tuple, fields, doc } = self;
        name.ast_eq(&other.name) && tuple.ast_eq(&other.tuple) && fields.ast_eq(&other.fields) && doc.ast_eq(&other.doc)
    }
}

impl AstEq for ast::TypeExpr {
    fn ast_eq(&self, other: &Self) -> bool {
        let Self { base, attrs, span } = self;
        base.ast_eq(&other.base) && attrs.ast_eq(&other.attrs) && span.ast_eq(&other.span)
    }
}

impl AstEq for ast::TypeRef {
    fn ast_eq(&self, other: &Self) -> bool {
        match (self, other) {
            (ast::TypeRef::Path { path: a1, args: a2 }, ast::TypeRef::Path { path: b1, args: b2 }) => {
                a1.ast_eq(b1) && a2.ast_eq(b2)
            }
            (ast::TypeRef::Tuple(a), ast::TypeRef::Tuple(b)) => a.ast_eq(b),
            _ => false,
        }
    }
}

impl AstEq for ast::Attr {
    fn ast_eq(&self, other: &Self) -> bool {
        let Self { name, args, span } = self;
        name.ast_eq(&other.name) && args.ast_eq(&other.args) && span.ast_eq(&other.span)
    }
}

impl AstEq for ast::Member {
    fn ast_eq(&self, other: &Self) -> bool {
        use ast::Member::*;
        match (self, other) {
            (Fn(a), Fn(b)) => a.ast_eq(b),
            (Effects(a), Effects(b)) => a.ast_eq(b),
            (Provides(a), Provides(b)) => a.ast_eq(b),
            (Uses(a), Uses(b)) => a.ast_eq(b),
            (Param { name: a1, ty: a2, doc: a3 }, Param { name: b1, ty: b2, doc: b3 }) => {
                a1.ast_eq(b1) && a2.ast_eq(b2) && a3.ast_eq(b3)
            }
            _ => false,
        }
    }
}

impl AstEq for ast::FnSig {
    fn ast_eq(&self, other: &Self) -> bool {
        let Self { attrs, is_async, name, params, ret, effects, doc, span } = self;
        attrs.ast_eq(&other.attrs)
            && is_async.ast_eq(&other.is_async)
            && name.ast_eq(&other.name)
            && params.ast_eq(&other.params)
            && ret.ast_eq(&other.ret)
            && effects.ast_eq(&other.effects)
            && doc.ast_eq(&other.doc)
            && span.ast_eq(&other.span)
    }
}

impl AstEq for ast::Effects {
    fn ast_eq(&self, other: &Self) -> bool {
        let Self { none, list, span } = self;
        none.ast_eq(&other.none) && list.ast_eq(&other.list) && span.ast_eq(&other.span)
    }
}

impl AstEq for ast::Effect {
    fn ast_eq(&self, other: &Self) -> bool {
        let Self { path, args, span } = self;
        path.ast_eq(&other.path) && args.ast_eq(&other.args) && span.ast_eq(&other.span)
    }
}

impl AstEq for ast::Frame {
    fn ast_eq(&self, other: &Self) -> bool {
        let Self { name, fields, attrs, open, doc, span } = self;
        name.ast_eq(&other.name)
            && fields.ast_eq(&other.fields)
            && attrs.ast_eq(&other.attrs)
            && open.ast_eq(&other.open)
            && doc.ast_eq(&other.doc)
            && span.ast_eq(&other.span)
    }
}

impl AstEq for ast::Transition {
    fn ast_eq(&self, other: &Self) -> bool {
        let Self { from, to } = self;
        from.ast_eq(&other.from) && to.ast_eq(&other.to)
    }
}

impl AstEq for ast::Laws {
    fn ast_eq(&self, other: &Self) -> bool {
        let Self { binders, mods, stmts } = self;
        binders.ast_eq(&other.binders) && mods.ast_eq(&other.mods) && stmts.ast_eq(&other.stmts)
    }
}

impl AstEq for ast::Binder {
    fn ast_eq(&self, other: &Self) -> bool {
        match (self, other) {
            (ast::Binder::Gen { name: a1, ty: a2, except: a3 }, ast::Binder::Gen { name: b1, ty: b2, except: b3 }) => {
                a1.ast_eq(b1) && a2.ast_eq(b2) && a3.ast_eq(b3)
            }
            (ast::Binder::Data { name: a1, coll: a2 }, ast::Binder::Data { name: b1, coll: b2 }) => {
                a1.ast_eq(b1) && a2.ast_eq(b2)
            }
            _ => false,
        }
    }
}

impl AstEq for ast::Mod {
    fn ast_eq(&self, other: &Self) -> bool {
        use ast::Mod::*;
        match (self, other) {
            (Where(a), Where(b)) => a.ast_eq(b),
            (Given(a), Given(b)) => a.ast_eq(b),
            (Under(a), Under(b)) => a.ast_eq(b),
            (Tol(a), Tol(b)) => a.ast_eq(b),
            _ => false,
        }
    }
}

impl AstEq for ast::Given {
    fn ast_eq(&self, other: &Self) -> bool {
        let Self { target, value } = self;
        target.ast_eq(&other.target) && value.ast_eq(&other.value)
    }
}

impl AstEq for ast::GivenValue {
    fn ast_eq(&self, other: &Self) -> bool {
        match (self, other) {
            (ast::GivenValue::Eq(a), ast::GivenValue::Eq(b)) => a.ast_eq(b),
            (ast::GivenValue::Is(a), ast::GivenValue::Is(b)) => a.ast_eq(b),
            _ => false,
        }
    }
}

impl AstEq for ast::Stmt {
    fn ast_eq(&self, other: &Self) -> bool {
        use ast::Stmt::*;
        match (self, other) {
            (Let { name: a1, ty: a2, value: a3, span: a4 }, Let { name: b1, ty: b2, value: b3, span: b4 }) => {
                a1.ast_eq(b1) && a2.ast_eq(b2) && a3.ast_eq(b3) && a4.ast_eq(b4)
            }
            (Entry(a), Entry(b)) => a.ast_eq(b),
            (Fn(a), Fn(b)) => a.ast_eq(b),
            (Effects(a), Effects(b)) => a.ast_eq(b),
            (Laws(a), Laws(b)) => a.ast_eq(b),
            (Open(a), Open(b)) => a.ast_eq(b),
            _ => false,
        }
    }
}

impl AstEq for ast::Entry {
    fn ast_eq(&self, other: &Self) -> bool {
        let Self { name, mods, body, tol, except, because, attrs, doc, span } = self;
        name.ast_eq(&other.name)
            && mods.ast_eq(&other.mods)
            && body.ast_eq(&other.body)
            && tol.ast_eq(&other.tol)
            && except.ast_eq(&other.except)
            && because.ast_eq(&other.because)
            && attrs.ast_eq(&other.attrs)
            && doc.ast_eq(&other.doc)
            && span.ast_eq(&other.span)
    }
}

impl AstEq for ast::BindEntry {
    fn ast_eq(&self, other: &Self) -> bool {
        let Self { name, kind, args } = self;
        name.ast_eq(&other.name) && kind.ast_eq(&other.kind) && args.ast_eq(&other.args)
    }
}

impl AstEq for ast::Arg {
    fn ast_eq(&self, other: &Self) -> bool {
        let Self { name, value } = self;
        name.ast_eq(&other.name) && value.ast_eq(&other.value)
    }
}

impl AstEq for ast::Expr {
    fn ast_eq(&self, other: &Self) -> bool {
        let Self { kind, span } = self;
        kind.ast_eq(&other.kind) && span.ast_eq(&other.span)
    }
}

impl AstEq for ast::ExprKind {
    fn ast_eq(&self, other: &Self) -> bool {
        use ast::ExprKind::*;
        match (self, other) {
            (Number(a), Number(b)) => a == b,
            (NumberUnit(a), NumberUnit(b)) => a == b,
            (Str(a), Str(b)) => a == b,
            (Bool(a), Bool(b)) => a == b,
            (Path(a), Path(b)) => a.ast_eq(b),
            (Record { path: a1, fields: a2 }, Record { path: b1, fields: b2 }) => a1.ast_eq(b1) && a2.ast_eq(b2),
            (RowField(a), RowField(b)) => a.ast_eq(b),
            (Paren(a), Paren(b)) => a.ast_eq(b),
            (List(a), List(b)) => a.ast_eq(b),
            (Field(a1, a2), Field(b1, b2)) => a1.ast_eq(b1) && a2.ast_eq(b2),
            (Call(a1, a2), Call(b1, b2)) => a1.ast_eq(b1) && a2.ast_eq(b2),
            (Update(a1, a2), Update(b1, b2)) => a1.ast_eq(b1) && a2.ast_eq(b2),
            (Neg(a), Neg(b)) => a.ast_eq(b),
            (Not(a), Not(b)) => a.ast_eq(b),
            (Binary(op1, a1, a2), Binary(op2, b1, b2)) => op1 == op2 && a1.ast_eq(b1) && a2.ast_eq(b2),
            (Compare(xs1, ops1), Compare(xs2, ops2)) => ops1 == ops2 && xs1.ast_eq(xs2),
            (Is(a1, a2), Is(b1, b2)) => a1.ast_eq(b1) && a2.ast_eq(b2),
            (In(a1, a2), In(b1, b2)) => a1.ast_eq(b1) && a2.ast_eq(b2),
            (Range { lo: a1, hi: a2, inclusive: a3 }, Range { lo: b1, hi: b2, inclusive: b3 }) => {
                a1.ast_eq(b1) && a2.ast_eq(b2) && a3 == b3
            }
            (Filter(a1, a2), Filter(b1, b2)) => a1.ast_eq(b1) && a2.ast_eq(b2),
            (
                Forall { var: a1, coll: a2, filter: a3, body: a4 },
                Forall { var: b1, coll: b2, filter: b3, body: b4 },
            ) => a1.ast_eq(b1) && a2.ast_eq(b2) && a3.ast_eq(b3) && a4.ast_eq(b4),
            (Implies(a1, a2), Implies(b1, b2)) => a1.ast_eq(b1) && a2.ast_eq(b2),
            (Then(a1, a2), Then(b1, b2)) => a1.ast_eq(b1) && a2.ast_eq(b2),
            (Error, Error) => true,
            _ => false,
        }
    }
}

impl AstEq for ast::Pattern {
    fn ast_eq(&self, other: &Self) -> bool {
        match (self, other) {
            (ast::Pattern::Wild(a), ast::Pattern::Wild(b)) => a.ast_eq(b),
            (ast::Pattern::Lit(a), ast::Pattern::Lit(b)) => a.ast_eq(b),
            (ast::Pattern::Path { path: a1, args: a2 }, ast::Pattern::Path { path: b1, args: b2 }) => {
                a1.ast_eq(b1) && a2.ast_eq(b2)
            }
            _ => false,
        }
    }
}

fn opens(k: T) -> bool {
    matches!(k, T::LBrace | T::LParen | T::LBracket)
}

fn closes(k: T) -> bool {
    matches!(k, T::RBrace | T::RParen | T::RBracket)
}

fn comment(k: T) -> bool {
    matches!(k, T::Comment | T::DocComment)
}

/// Words that start a member of a body.
fn member_kw(k: T) -> bool {
    matches!(k, T::Kw(Kw::Fn | Kw::Async | Kw::Param | Kw::Uses | Kw::Provides | Kw::Effects))
}

/// Indentation, spacing and line breaks.
fn layout(src: &str, parsed: &crate::Parse) -> String {
    let raw = &parsed.raw[..];
    let entry_where = where_breaks(src, parsed);
    let mut out = String::with_capacity(src.len());
    // Line breaks since the last token.
    let mut breaks = 0usize;
    let mut prev: Option<Token> = None;
    let mut prev_idx = 0usize;
    // The last token that isn't a comment: it decides whether a line continues a clause.
    let mut prev_sig: Option<T> = None;
    // Open brackets, with the level of the line each was opened on: a `{` its clause's level,
    // a `(` or `[` the line's own (with any continuation).
    let mut stack: Vec<(T, usize)> = Vec::new();
    // The current line's level, and its clause's level (without continuation).
    let (mut line_level, mut clause_level) = (0usize, 0usize);
    // An attribute's arguments: `@name(` opens them at this stack depth. They're joined on one
    // line, and the wrapping decides where a long one breaks.
    // A `fn`'s parameter list is joined the same way (a long one goes one per line).
    let mut after_at = false;
    let mut fn_state = FnState::None;
    let mut attr_depth: Option<usize> = None;
    // Each `{` that closes on a later line: its body starts and ends on lines of its own.
    let mut multi = vec![false; raw.len()];
    let mut opened: Vec<(usize, usize)> = Vec::new();
    let mut newlines = 0usize;
    for (i, t) in raw.iter().enumerate() {
        match t.kind {
            T::Newline => newlines += 1,
            T::LBrace => opened.push((i, newlines)),
            T::RBrace => {
                if let Some((o, nl_at_open)) = opened.pop() {
                    let spans = newlines > nl_at_open;
                    multi[o] = spans;
                    multi[i] = spans;
                }
            }
            _ => {}
        }
    }
    for (i, &t) in raw.iter().enumerate() {
        let text = &src[t.span.range()];
        match t.kind {
            T::Eof => break,
            T::Newline => {
                breaks += 1;
                continue;
            }
            _ => {}
        }
        if closes(t.kind) {
            stack.pop();
        }
        let mut nl = breaks;
        let after_comment = prev.is_some_and(|p| comment(p.kind));
        let in_attr = attr_depth.is_some_and(|d| stack.len() >= d)
            || (attr_depth.is_some() && closes(t.kind) && stack.len() + 1 == attr_depth.unwrap_or(0));
        let after_open = prev.is_some_and(|p| p.kind == T::LBrace) && multi[prev_idx];
        // Attributes follow what they describe, and a body's `{` its header: joined, and the
        // wrapping breaks a long line again.
        let joins = (t.kind == T::At
            || (t.kind == T::LBrace && prev.is_some_and(|p| !matches!(p.kind, T::LBrace | T::RBrace))))
            && !after_comment
            && prev.is_some();
        if (in_attr || joins) && !after_comment && !comment(t.kind) {
            nl = 0;
        } else if t.kind == T::RBrace && prev.is_some_and(|p| p.kind == T::LBrace) {
            // An empty body: `{}`.
            nl = 0;
        } else {
            if after_open && !comment(t.kind) {
                nl = nl.max(1);
            }
            if t.kind == T::RBrace && multi[i] && prev.is_some_and(|p| p.kind != T::LBrace) {
                nl = nl.max(1);
            }
            if entry_where.contains(&t.span.start) {
                nl = nl.max(1);
            }
        }
        if prev.is_none() {
            nl = 0;
        }
        if nl > 0 {
            trim_end(&mut out);
            out.push('\n');
            if nl >= 2 && prev.map(|p| p.kind) != Some(T::LBrace) && t.kind != T::RBrace {
                out.push('\n');
            }
            let base = stack.last().map_or(0, |(_, l)| l + 1);
            let inner_brace = stack.last().is_none_or(|(k, _)| *k == T::LBrace);
            let continued = match prev_sig {
                Some(p) => {
                    (cont_after(p) && !matches!(p, T::LBrace | T::Comma)) || cont_before(t.kind) || t.kind == T::At
                }
                None => false,
            };
            let cont = inner_brace && continued && !closes(t.kind) && t.kind != T::LBrace && !comment(t.kind);
            // A clause's level is set by the line it starts on, never by a line in brackets.
            if inner_brace && !cont {
                clause_level = base;
            }
            line_level = base + usize::from(cont);
            for _ in 0..line_level {
                out.push_str(INDENT);
            }
        } else if let Some(p) = prev {
            let gap = &src[p.span.end as usize..t.span.start as usize];
            // A line break joined: one space, but none just inside `(` or `[`, nor in `{}`.
            let joined_tight = breaks > 0
                && (matches!(p.kind, T::LParen | T::LBracket)
                    || matches!(t.kind, T::RParen | T::RBracket)
                    || (p.kind == T::LBrace && t.kind == T::RBrace));
            if (!gap.is_empty() && !joined_tight && !(p.kind == T::LBrace && t.kind == T::RBrace)) || comment(t.kind) {
                out.push(' ');
            }
        }
        out.push_str(if comment(t.kind) { text.trim_end() } else { text });
        match t.kind {
            T::LBrace => stack.push((t.kind, clause_level)),
            k if opens(k) => stack.push((k, line_level)),
            _ => {}
        }
        if closes(t.kind) && attr_depth.is_some_and(|d| stack.len() < d) {
            attr_depth = None;
        }
        match t.kind {
            T::At => after_at = true,
            T::Ident | T::Kw(_) if after_at => {
                after_at = false;
                if attr_depth.is_none() && raw.get(i + 1).map(|n| n.kind) == Some(T::LParen) {
                    attr_depth = Some(stack.len() + 1);
                }
            }
            _ => after_at = false,
        }
        // `fn`, its name, then `(`: the parameters.
        fn_state = match (fn_state, t.kind) {
            (_, T::Kw(Kw::Fn)) => FnState::Name,
            (FnState::Name, T::Ident | T::Kw(_)) => FnState::Params,
            (FnState::Params, T::LParen) => {
                if attr_depth.is_none() {
                    attr_depth = Some(stack.len());
                }
                FnState::None
            }
            (_, k) if comment(k) => fn_state,
            _ => FnState::None,
        };
        prev = Some(t);
        prev_idx = i;
        if !comment(t.kind) {
            // `*` after `::` is a glob import (`use a::*`): it ends the line, like a name.
            prev_sig = Some(if t.kind == T::Star && prev_sig == Some(T::ColonColon) { T::Ident } else { t.kind });
        }
        breaks = 0;
    }
    trim_end(&mut out);
    out.push('\n');
    out
}

/// An entry's `where` starts a line of its own, so it can't be read as a filter (§18), and so
/// does every other qualifier of that entry, so they read as a list below the property.
fn where_breaks(src: &str, parsed: &crate::Parse) -> HashSet<u32> {
    fn entries<'a>(stmts: &'a [ast::Stmt], out: &mut Vec<&'a ast::Entry>) {
        for s in stmts {
            match s {
                ast::Stmt::Entry(e) => out.push(e),
                ast::Stmt::Laws(item) => {
                    if let ast::ItemKind::Laws(l) = &item.kind {
                        entries(&l.stmts, out);
                    }
                }
                _ => {}
            }
        }
    }
    let mut wheres: Vec<u32> = parsed
        .roles
        .iter()
        .filter(|r| r.role == "entry" && &src[r.span.range()] == "where")
        .map(|r| r.span.start)
        .collect();
    if wheres.is_empty() {
        return HashSet::new();
    }
    wheres.sort_unstable();
    let where_set: HashSet<u32> = wheres.iter().copied().collect();

    let mut all = Vec::new();
    for item in &parsed.file.items {
        match &item.kind {
            ast::ItemKind::Invariants { stmts, .. }
            | ast::ItemKind::Formula { stmts, .. }
            | ast::ItemKind::Rules { stmts }
            | ast::ItemKind::Budgets { stmts }
            | ast::ItemKind::Sketch { stmts, .. } => entries(stmts, &mut all),
            ast::ItemKind::Laws(l) => entries(&l.stmts, &mut all),
            _ => {}
        }
    }
    let mut out = HashSet::new();
    for e in all {
        let (from, to) = (e.body.span.end, e.span.end);
        let wi = wheres.partition_point(|&w| w < from);
        if wheres.get(wi).is_none_or(|&w| w >= to) {
            continue;
        }
        // Every qualifier of the entry, not those inside a qualifier's own brackets.
        let start_idx = parsed.raw.partition_point(|t| t.span.start < from);
        let mut depth = 0i32;
        for t in &parsed.raw[start_idx..] {
            if t.span.start >= to {
                break;
            }
            match t.kind {
                k if opens(k) => depth += 1,
                k if closes(k) => depth -= 1,
                T::Kw(Kw::Given | Kw::Under | Kw::Tol | Kw::Except | Kw::Because) if depth == 0 => {
                    out.insert(t.span.start);
                }
                T::Kw(Kw::Where) if where_set.contains(&t.span.start) => {
                    out.insert(t.span.start);
                }
                _ => {}
            }
        }
    }
    out
}

fn trim_end(s: &mut String) {
    while s.ends_with(' ') {
        s.pop();
    }
}

/// Opens bodies and wraps lines over [`WIDTH`].
fn wrap(src: &str) -> String {
    let mut out = Vec::new();
    for line in src.lines() {
        wrap_line(line, &mut out);
    }
    let mut s = out.join("\n");
    s.push('\n');
    s
}

fn tokens(body: &str) -> Vec<Token> {
    lex(body).into_iter().filter(|t| !matches!(t.kind, T::Newline | T::Eof)).collect()
}

fn wrap_line(line: &str, out: &mut Vec<String>) {
    let indent = &line[..line.len() - line.trim_start().len()];
    let body = line.trim_start();
    let toks = tokens(body);
    // A trailing comment stays at the end of the last line of what it follows.
    if toks.len() > 1 && toks.last().map(|t| t.kind) == Some(T::Comment) {
        let c = toks[toks.len() - 1].span;
        let mut lines = Vec::new();
        wrap_line(&format!("{indent}{}", body[..c.start as usize].trim_end()), &mut lines);
        if let Some(last) = lines.last_mut() {
            last.push(' ');
            last.push_str(&body[c.range()]);
        }
        out.extend(lines);
        return;
    }
    if toks.is_empty() || toks.iter().any(|t| comment(t.kind)) {
        out.push(line.to_string());
        return;
    }
    let long = line.chars().count() > WIDTH;
    if open_body(indent, body, &toks, long, out) {
        return;
    }
    // A long header: its attributes on indented lines below the name, and a `{` after them on
    // a line of its own.
    if long && toks[0].kind != T::At {
        let mut depth = 0i32;
        let first_at = toks.iter().position(|t| {
            match t.kind {
                k if opens(k) => depth += 1,
                k if closes(k) => depth -= 1,
                _ => {}
            }
            // At the line's own level, or after a `)` that closes a bracket from a line above.
            t.kind == T::At && depth <= 0
        });
        if let Some(a) = first_at.filter(|&a| a > 0) {
            let at = toks[a].span.start as usize;
            // A `fn` whose signature alone is too long: its parameters one per line first, with
            // the attributes after the `)`.
            let starts_fn = matches!(toks[0].kind, T::Kw(Kw::Fn | Kw::Async));
            if starts_fn
                && indent.len() + body[..at].trim_end().chars().count() > WIDTH
                && split_params(indent, body, &toks, out)
            {
                return;
            }
            wrap_line(&format!("{indent}{}", body[..at].trim_end()), out);
            let mut rest = body[at..].trim_end();
            let brace = rest.ends_with('{');
            if brace {
                rest = rest[..rest.len() - 1].trim_end();
            }
            wrap_attrs(&format!("{indent}{INDENT}"), rest, out);
            if brace {
                out.push(format!("{indent}{{"));
            }
            return;
        }
    }
    // A long line of attributes: broken before an `@`, at the same indent; a `{` after them
    // goes on a line of its own, at the header's indent.
    if long && toks[0].kind == T::At {
        let rest = body.trim_end();
        if let Some(r) = rest.strip_suffix('{') {
            wrap_attrs(indent, r.trim_end(), out);
            out.push(format!("{}{{", &indent[..indent.len().saturating_sub(INDENT.len())]));
        } else {
            wrap_attrs(indent, body, out);
        }
        return;
    }
    if !long {
        out.push(line.to_string());
        return;
    }
    // A long `fn`: one parameter per line.
    if matches!(toks[0].kind, T::Kw(Kw::Fn | Kw::Async)) && split_params(indent, body, &toks, out) {
        return;
    }
    if split_qualifiers(indent, body, &toks, out) {
        return;
    }
    wrap_formula_toks(line, indent, body, &toks, out);
}

/// A long entry: its qualifiers (`given`, `under`, `tol`, `except`, `because`) one per line below its
/// property. (Its `where` already starts a line.) Not a header: that ends in `{`.
fn split_qualifiers(indent: &str, body: &str, toks: &[Token], out: &mut Vec<String>) -> bool {
    let qualifier = |k: T| matches!(k, T::Kw(Kw::Given | Kw::Where | Kw::Under | Kw::Tol | Kw::Except | Kw::Because));
    // An entry (`name: …`) or a line that continues one with a qualifier.
    let entry = toks.len() > 1 && toks[0].kind == T::Ident && toks[1].kind == T::Colon;
    if !(entry || qualifier(toks[0].kind)) || toks.last().is_some_and(|t| t.kind == T::LBrace) {
        return false;
    }
    let mut depth = 0i32;
    let mut cuts = Vec::new();
    for (i, t) in toks.iter().enumerate() {
        match t.kind {
            k if opens(k) => depth += 1,
            k if closes(k) => depth -= 1,
            T::Kw(Kw::Given | Kw::Under | Kw::Tol | Kw::Except | Kw::Because) if depth == 0 && i > 0 => {
                cuts.push(t.span.start as usize)
            }
            _ => {}
        }
    }
    if cuts.is_empty() {
        return false;
    }
    // Below an entry's property, one level in; below a qualifier, at its level.
    let rest = if entry { format!("{indent}{INDENT}") } else { indent.to_string() };
    let mut start = 0;
    for (n, &c) in cuts.iter().chain(std::iter::once(&body.len())).enumerate() {
        let at = if n == 0 { indent } else { rest.as_str() };
        wrap_formula(&format!("{at}{}", body[start..c].trim()), out);
        start = c;
    }
    true
}

/// A body on one line (`view V { … }`) opens, one member per line, when it has more than one
/// member or the line is too long. A long list in braces opens one element per line.
fn open_body(indent: &str, body: &str, toks: &[Token], long: bool, out: &mut Vec<String>) -> bool {
    if toks.last().map(|t| t.kind) != Some(T::RBrace) {
        return false;
    }
    // The first top-level `{`, if it closes at the end of the line.
    let mut depth = 0i32;
    let mut open = None;
    for (i, t) in toks.iter().enumerate() {
        match t.kind {
            T::LBrace if depth == 0 && open.is_none() => {
                open = Some(i);
                depth += 1;
            }
            k if opens(k) => depth += 1,
            k if closes(k) => {
                depth -= 1;
                if depth == 0 && i + 1 < toks.len() {
                    open = None;
                }
            }
            _ => {}
        }
    }
    let close = toks.len() - 1;
    let Some(open) = open.filter(|&o| o + 1 < close) else { return false };
    // Where its members start (`fn`, `param`, …), or its commas.
    let mut depth = 0i32;
    let (mut starts, mut commas) = (Vec::new(), Vec::new());
    for (i, t) in toks.iter().enumerate().take(close).skip(open + 1) {
        match t.kind {
            k if opens(k) => depth += 1,
            k if closes(k) => depth -= 1,
            T::Comma if depth == 0 => commas.push(i),
            k if depth == 0 && member_kw(k) && !(k == T::Kw(Kw::Fn) && toks[i - 1].kind == T::Kw(Kw::Async)) => {
                starts.push(i)
            }
            _ => {}
        }
    }
    let members = starts.len() > 1;
    if !(long || members) {
        return false;
    }
    // A `fn` whose signature alone is too long splits its parameters first.
    let starts_fn = matches!(toks[0].kind, T::Kw(Kw::Fn | Kw::Async));
    if starts_fn && indent.len() + body[..toks[open].span.end as usize].chars().count() > WIDTH {
        return false;
    }
    let lo = toks[open].span.end as usize;
    let hi = toks[close].span.start as usize;
    let pieces: Vec<String> = if members {
        let mut cuts: Vec<usize> = starts.iter().map(|&i| toks[i].span.start as usize).collect();
        cuts[0] = lo;
        cuts.push(hi);
        cuts.windows(2).map(|w| body[w[0]..w[1]].trim().to_string()).collect()
    } else if !commas.is_empty() {
        let mut v = Vec::new();
        let mut start = lo;
        for &c in &commas {
            v.push(format!("{},", body[start..toks[c].span.start as usize].trim()));
            start = toks[c].span.end as usize;
        }
        let last = body[start..hi].trim();
        if !last.is_empty() {
            v.push(format!("{last},"));
        }
        v
    } else {
        vec![body[lo..hi].trim().to_string()]
    };
    wrap_line(&format!("{indent}{}", body[..lo].trim_end()), out);
    for p in pieces.iter().filter(|p| !p.is_empty()) {
        wrap_line(&format!("{indent}{INDENT}{p}"), out);
    }
    out.push(format!("{indent}{}", &body[hi..]));
    true
}

/// Attributes, packed onto lines at `indent`, broken before an `@`.
fn wrap_attrs(indent: &str, attrs: &str, out: &mut Vec<String>) {
    let toks = tokens(attrs);
    let mut depth = 0i32;
    let mut starts = Vec::new();
    for t in &toks {
        match t.kind {
            k if opens(k) => depth += 1,
            k if closes(k) => depth -= 1,
            T::At if depth == 0 => starts.push(t.span.start as usize),
            _ => {}
        }
    }
    if starts.first() != Some(&0) {
        starts.insert(0, 0);
    }
    starts.push(attrs.len());
    let mut cur = String::new();
    for w in starts.windows(2) {
        let piece = attrs[w[0]..w[1]].trim();
        if !cur.is_empty() && indent.len() + cur.chars().count() + 1 + piece.chars().count() > WIDTH {
            wrap_formula(&format!("{indent}{cur}"), out);
            cur.clear();
        }
        if !cur.is_empty() {
            cur.push(' ');
        }
        cur.push_str(piece);
    }
    wrap_formula(&format!("{indent}{cur}"), out);
}

/// `fn name(` one parameter per line `)`.
fn split_params(indent: &str, body: &str, toks: &[Token], out: &mut Vec<String>) -> bool {
    let Some(open) = toks.iter().position(|t| t.kind == T::LParen) else { return false };
    let mut depth = 0i32;
    let mut commas = Vec::new();
    let mut close = None;
    for (i, t) in toks.iter().enumerate().skip(open) {
        match t.kind {
            k if opens(k) => depth += 1,
            k if closes(k) => {
                depth -= 1;
                if depth == 0 {
                    close = Some(i);
                    break;
                }
            }
            T::Comma if depth == 1 => commas.push(i),
            _ => {}
        }
    }
    let Some(close) = close else { return false };
    let (o, c) = (toks[open].span.end as usize, toks[close].span.start as usize);
    if c <= o {
        return false;
    }
    out.push(format!("{indent}{}", &body[..o]));
    let mut start = o;
    for &ci in &commas {
        let end = toks[ci].span.start as usize;
        out.push(format!("{indent}{INDENT}{},", body[start..end].trim()));
        start = toks[ci].span.end as usize;
    }
    let last = body[start..c].trim();
    if !last.is_empty() {
        out.push(format!("{indent}{INDENT}{last},"));
    }
    wrap_line(&format!("{indent}{}", &body[c..]), out);
    true
}

/// A long formula: broken before `||` or `&&` inside brackets, or else after the commas of a
/// long argument list.
fn wrap_formula(line: &str, out: &mut Vec<String>) {
    if line.chars().count() <= WIDTH {
        out.push(line.to_string());
        return;
    }
    let indent = &line[..line.len() - line.trim_start().len()];
    let body = line.trim_start();
    let toks = tokens(body);
    wrap_formula_toks(line, indent, body, &toks, out);
}

fn wrap_formula_toks(line: &str, indent: &str, body: &str, toks: &[Token], out: &mut Vec<String>) {
    if split_ops(indent, body, toks, out) {
        return;
    }
    let mut depth = 0i32;
    let mut ops = Vec::new();
    for t in toks {
        match t.kind {
            k if opens(k) => depth += 1,
            k if closes(k) => depth -= 1,
            T::OrOr | T::AndAnd if depth >= 1 => ops.push(t.span.start as usize),
            _ => {}
        }
    }
    // Or after each comma at the first bracket level, or (a long line of a list that spans
    // lines) at the line's own level.
    for level in [1, 0] {
        if !ops.is_empty() {
            break;
        }
        let mut depth = 0i32;
        for t in toks {
            match t.kind {
                k if opens(k) => depth += 1,
                k if closes(k) => depth -= 1,
                T::Comma if depth == level => ops.push(t.span.end as usize),
                _ => {}
            }
        }
    }
    if ops.is_empty() {
        out.push(line.to_string());
        return;
    }
    let cont = format!("{indent}{INDENT}");
    let mut cur = String::from(indent);
    let mut start = 0;
    for &o in ops.iter().chain(std::iter::once(&body.len())) {
        let piece = body[start..o].trim();
        let sep = if cur.trim().is_empty() { "" } else { " " };
        if cur.trim().is_empty() || cur.chars().count() + sep.len() + piece.chars().count() <= WIDTH {
            cur.push_str(sep);
            cur.push_str(piece);
        } else {
            out.push(cur);
            cur = format!("{cont}{piece}");
        }
        start = o;
    }
    out.push(cur);
}

/// Binary operators by how loosely they bind, loosest first.
const LEVELS: [&[T]; 7] = [
    &[T::Kw(Kw::Then)],
    &[T::FatArrow],
    &[T::OrOr],
    &[T::AndAnd],
    &[T::EqEq, T::Ne, T::Lt, T::Le, T::Gt, T::Ge],
    &[T::Plus, T::Minus],
    &[T::Star, T::Slash, T::Percent],
];

/// A long property (an entry's line, or a line that continues one with an operator): broken
/// before its outermost operators, the loosest first. A piece still too long is broken again
/// at the next level.
fn split_ops(indent: &str, body: &str, toks: &[Token], out: &mut Vec<String>) -> bool {
    let entry = toks.len() > 2 && toks[0].kind == T::Ident && toks[1].kind == T::Colon;
    let continues = toks.len() > 1 && LEVELS.iter().any(|l| l.contains(&toks[0].kind));
    if !(entry || continues) {
        return false;
    }
    // Where each operator outside brackets sits, past the entry's `name:` (or the line's own
    // first operator). A `-` after an operator or an opening bracket is a sign, not a minus.
    let first = if entry { 2 } else { 1 };
    let mut depth = 0i32;
    let mut at_top = Vec::new();
    for (i, t) in toks.iter().enumerate() {
        match t.kind {
            k if opens(k) => depth += 1,
            k if closes(k) => depth -= 1,
            k if depth == 0 && i > first => {
                let operand_before = matches!(
                    toks[i - 1].kind,
                    T::Ident | T::Number | T::NumberUnit | T::Str | T::RParen | T::RBracket | T::RBrace
                ) || matches!(toks[i - 1].kind, T::Kw(Kw::True | Kw::False));
                if k != T::Minus || operand_before {
                    at_top.push((k, t.span.start as usize));
                }
            }
            _ => {}
        }
    }
    let Some(cuts) = LEVELS
        .iter()
        .map(|l| at_top.iter().filter(|(k, _)| l.contains(k)).map(|&(_, at)| at).collect::<Vec<_>>())
        .find(|c| !c.is_empty())
    else {
        return false;
    };
    // Pieces after the first go one level in below an entry, or at the line's own level below
    // a line that already continues one; as many to a line as fit.
    let cont = if entry { format!("{indent}{INDENT}") } else { indent.to_string() };
    let mut lines: Vec<String> = Vec::new();
    let mut start = 0;
    for &c in cuts.iter().chain(std::iter::once(&body.len())) {
        let piece = body[start..c].trim();
        match lines.last_mut() {
            Some(cur) if cur.chars().count() + 1 + piece.chars().count() <= WIDTH => {
                cur.push(' ');
                cur.push_str(piece);
            }
            _ => lines.push(format!("{}{piece}", if start == 0 { indent } else { cont.as_str() })),
        }
        start = c;
    }
    for l in lines {
        wrap_formula(&l, out);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fmt(s: &str) -> String {
        format(s).unwrap()
    }

    #[test]
    fn spacing_indentation_and_bodies() {
        let src = "package t\n\n\n\nview Products     @requires(A)   {   uses ProductApi }\nview V {\n\n  fn f()   @calls(X)\n        fn g()   // note   \n\n}\ncomponent C { provides P param n: u32 @range(1..) }\n";
        assert_eq!(
            fmt(src),
            "package t\n\nview Products @requires(A) { uses ProductApi }\nview V {\n    fn f() @calls(X)\n    fn g() // note\n}\ncomponent C {\n    provides P\n    param n: u32 @range(1..)\n}\n"
        );
        // Attributes written on lines of their own rejoin what they describe while it fits.
        let src = "package t\nview V\n@requires(A)\n{\nfn w(o: O)\n@opens(W)\n@when(y) // c\n}\n";
        assert_eq!(fmt(src), "package t\nview V @requires(A) {\n    fn w(o: O) @opens(W) @when(y) // c\n}\n");
    }

    #[test]
    fn long_lines_wrap() {
        // A long signature: one parameter per line.
        let long = "a: decimal, b: string, c: bool, d: Option<List<string>>, e: Option<date>, f: Option<string>";
        let out = fmt(&format!("package t\nview V {{\n    fn issue({long})\n}}\n"));
        assert!(out.contains("    fn issue(\n        a: decimal,\n"), "{out}");
        assert!(out.contains("        f: Option<string>,\n    )\n}"), "{out}");
        assert_eq!(fmt(&out), out);
        // A long header: attributes on indented lines below the name.
        let gate = (0..6).map(|i| format!("PERMISSION_{i}")).collect::<Vec<_>>().join(" || ");
        let out = fmt(&format!(
            "package t\nview V {{\n    fn s() @opens(Search) @calls(Api.create) @requires({gate}) @when(x == y)\n}}\n"
        ));
        assert_eq!(fmt(&out), out);
        assert!(
            out.contains("    fn s()\n        @opens(Search) @calls(Api.create)\n        @requires(PERMISSION_0"),
            "{out}"
        );
        assert!(out.lines().all(|l| l.chars().count() <= WIDTH), "{out}");
        let gate = (0..12).map(|i| format!("PERMISSION_NUMBER_{i}")).collect::<Vec<_>>().join(" || ");
        let out = fmt(&format!("package t\nview V @requires({gate}) {{ uses A }}\n"));
        assert!(out.starts_with("package t\nview V\n    @requires(PERMISSION_NUMBER_0"), "{out}");
        assert!(out.contains("\n        || PERMISSION_NUMBER_"), "{out}");
        assert!(out.contains("\n{\n    uses A\n}\n"), "{out}");
        assert!(out.lines().all(|l| l.chars().count() <= WIDTH), "{out}");
        assert_eq!(fmt(&out), out);
    }

    /// The examples are kept formatted: `assay fmt examples` changes nothing.
    #[test]
    fn examples_are_formatted() {
        fn walk(d: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for e in std::fs::read_dir(d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out);
                } else if p.extension().is_some_and(|x| x == "assay") {
                    out.push(p);
                }
            }
        }
        let mut files = Vec::new();
        walk(
            &std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("run under cargo"))
                .join("../../examples"),
            &mut files,
        );
        assert!(!files.is_empty());
        for f in files {
            let src = std::fs::read_to_string(&f).unwrap();
            assert_eq!(fmt(&src), src, "{} isn't formatted: run `assay fmt`", f.display());
        }
    }

    #[test]
    fn entry_qualifiers() {
        // An entry's `where` starts a line (it isn't a filter), and a `given` before it too.
        let src = "package t\nlaws for a: A {\n    p: count(a.xs where .v > 1) == 1 given a.k = 1 where a.v > 0 tol abs(1)\n    q: a.v > 0 given a.k = 1\n}\n";
        let out = fmt(src);
        // Once a `where` breaks, every qualifier gets a line; without one they stay joined.
        assert_eq!(out, "package t\nlaws for a: A {\n    p: count(a.xs where .v > 1) == 1\n        given a.k = 1\n        where a.v > 0\n        tol abs(1)\n    q: a.v > 0 given a.k = 1\n}\n");
        assert_eq!(fmt(&out), out);
        // Not a qualifier inside one: the `except` list stays on its line.
        let out = fmt("package t\nlaws for a: A {\n    p: a.v > 0 where a.k > 1 except { B } because \"r\"\n}\n");
        assert_eq!(out, "package t\nlaws for a: A {\n    p: a.v > 0\n        where a.k > 1\n        except { B }\n        because \"r\"\n}\n");
        assert_eq!(fmt(&out), out);
        // A long entry: its qualifiers one per line below the property.
        let long = (0..12).map(|i| format!("a.f{i}")).collect::<Vec<_>>().join(" + ");
        let out = fmt(&format!(
            "package t\nlaws for a: A {{\n    p: {long} > 0 given a.k = 1 tol abs(1) because \"r\"\n}}\n"
        ));
        assert!(out.contains(" > 0\n        given a.k = 1\n        tol abs(1)\n        because \"r\"\n"), "{out}");
        assert_eq!(fmt(&out), out);
    }

    #[test]
    fn long_properties_break_at_their_loosest_operator() {
        let call = |r: &str| format!("p.price(o with {{ right: {r} }}, m)");
        // `==` first, then the `-` in the piece still too long; never inside the calls.
        let src = format!("package t\nlaws for p: P, o: O, m: M {{\n    long_entry_name_for_wrapping: {} - {} == m.spot given o.right = Call tol abs(1e-9)\n}}\n", call("Call"), call("Put"));
        let out = fmt(&src);
        assert_eq!(
            out,
            "package t\nlaws for p: P, o: O, m: M {\n    long_entry_name_for_wrapping: p.price(o with { right: Call }, m)\n        - p.price(o with { right: Put }, m)\n        == m.spot\n        given o.right = Call\n        tol abs(1e-9)\n}\n"
        );
        assert_eq!(fmt(&out), out);
        // `&&` before comparisons, as many terms to a line as fit; a sign isn't a minus.
        let terms = (0..10).map(|i| format!("a.field_{i} >= -1")).collect::<Vec<_>>().join(" && ");
        let out = fmt(&format!("package t\nlaws for a: A {{\n    p: {terms}\n}}\n"));
        assert!(out.lines().all(|l| l.chars().count() <= WIDTH), "{out}");
        assert!(out.contains("\n        && a.field_"), "{out}");
        assert!(!out.contains("\n        -"), "{out}");
        assert_eq!(fmt(&out), out);
    }

    #[test]
    fn idempotent_and_keeps_meaning() {
        let src = "package t\nuse a::*\n/// Doc.\nview V @entry {\n    fn w() @opens(W) @requires(A || B) // c\n}\nlaws for x: X {\n    a: x > 0 &&\n        x < 9\n    b: x in (0..)\n}\n";
        let once = fmt(src);
        assert_eq!(fmt(&once), once);
        assert!(once.contains("use a::*\n/// Doc.\nview V @entry {\n"), "{once}");
        assert!(format("package t\nview V {\n").is_err());
        assert!(format("package t\nview V { uses A; uses B }\n").is_err());
    }

    #[test]
    fn ast_eq_ignores_spans_but_not_span_like_strings() {
        let a = parse("package t\nopen \"Span { start: 1, end: 2 }\"\n");
        let b = parse("package t\n\nopen \"Span { start: 1, end: 2 }\"\n");
        let c = parse("package t\nopen \"Span { start: 99, end: 100 }\"\n");
        assert!(a.file.ast_eq(&b.file));
        assert!(!a.file.ast_eq(&c.file));
    }
}
