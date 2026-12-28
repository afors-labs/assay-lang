//! Top-level items, interfaces, records, enums, stores, frames, machines, subsystems, and types.

use super::{Fail, Parser, PR};
use crate::ast::*;
use crate::lexer::{Kw, T};
use crate::{Span, SyntaxError};

impl<'a> Parser<'a> {
    pub(super) fn item(&mut self) -> PR<Item> {
        let start = self.tok();
        let doc = self.doc_before(start.span.start);
        if self.at(T::At) {
            self.attributes_in_front()?;
        }
        let kw = self.tok();
        // An item's attributes follow its name: `view V @requires(X) { … }`.
        let mut attrs: Vec<Attr> = Vec::new();
        let kind = match kw.kind {
            T::Kw(Kw::Unit) => {
                self.bump();
                let name = self.name()?;
                let value = if self.eat(T::Eq) { Some(self.expr()?) } else { None };
                ItemKind::Unit { name, value }
            }
            T::Kw(Kw::Type) => {
                self.bump();
                let name = self.name()?;
                // `type X` alone declares an opaque type.
                let ty = if self.eat(T::Eq) { Some(self.type_expr()?) } else { None };
                ItemKind::Type { name, ty }
            }
            T::Kw(Kw::Record) => {
                self.bump();
                let name = self.name()?;
                let (fields, open) = self.record_body()?;
                ItemKind::Record { name, fields, open }
            }
            T::Kw(Kw::Enum) => {
                self.bump();
                let name = self.name()?;
                let variants = self.comma_block(|p| p.variant())?;
                ItemKind::Enum { name, variants }
            }
            T::Kw(k @ (Kw::Interface | Kw::External | Kw::Component | Kw::Surface | Kw::View)) => {
                self.bump();
                let kind = match k {
                    Kw::Interface => IfaceKind::Interface,
                    Kw::External => IfaceKind::External,
                    Kw::Surface => IfaceKind::Surface,
                    Kw::View => IfaceKind::View,
                    _ => IfaceKind::Component,
                };
                let name = self.name()?;
                attrs = self.attributes()?;
                let members = self.block(|p| p.member())?;
                ItemKind::Iface { kind, name, members }
            }
            T::Kw(Kw::Subsystem) => {
                self.bump();
                let name = self.name()?;
                let members = self.comma_block(|p| p.path())?;
                ItemKind::Subsystem { name, members }
            }
            T::Kw(Kw::Store) => {
                self.bump();
                let name = self.name()?;
                self.expect(T::Colon, "`:` and the kind of store (`postgres`, `celery`, …)")?;
                let store_kind = self.name()?;
                let frames = if self.at(T::LBrace) {
                    self.block(|p| {
                        if p.at(T::At) {
                            p.attributes_in_front()?;
                        }
                        if !p.at_kw(Kw::Frame) {
                            p.unexpected("`frame`");
                            return Err(Fail);
                        }
                        p.frame()
                    })?
                } else {
                    Vec::new()
                };
                ItemKind::Store { name, store_kind, frames }
            }
            T::Kw(Kw::Frame) => {
                let f = self.frame()?;
                attrs = f.attrs.clone();
                ItemKind::Frame(f)
            }
            T::Kw(Kw::Machine) => {
                self.bump();
                let name = self.name()?;
                let target = if self.at_kw(Kw::For) {
                    let f = self.bump();
                    self.role(f.span, "machine");
                    Some(self.coll_path()?)
                } else {
                    None
                };
                let transitions = self.block(|p| {
                    let from = p.name()?;
                    p.expect(T::Arrow, "`->`")?;
                    let mut to = vec![p.name()?];
                    while p.eat(T::Pipe) {
                        to.push(p.name()?);
                    }
                    Ok(Transition { from, to })
                })?;
                ItemKind::Machine { name, target, transitions }
            }
            T::Kw(Kw::Invariants) => {
                self.bump();
                let tol = if self.at_kw(Kw::Tol) { Some(self.tolerance()?) } else { None };
                let stmts = self.block(|p| p.entry().map(Stmt::Entry))?;
                ItemKind::Invariants { tol, stmts }
            }
            T::Kw(Kw::Rules) => {
                self.bump();
                ItemKind::Rules { stmts: self.block(|p| p.entry().map(Stmt::Entry))? }
            }
            T::Kw(Kw::Budgets) => {
                self.bump();
                ItemKind::Budgets { stmts: self.block(|p| p.entry().map(Stmt::Entry))? }
            }
            T::Kw(Kw::Laws) => ItemKind::Laws(self.laws()?),
            T::Kw(Kw::Formula) => {
                self.bump();
                let target = self.path()?;
                self.expect(T::Dot, "`.` and the operation name (`formula Component.op`)")?;
                let op = self.any_name()?;
                let stmts = self.block(|p| p.law_stmt())?;
                ItemKind::Formula { target, op, stmts }
            }
            T::Kw(Kw::Sketch) => {
                self.bump();
                let title = self.string()?;
                let stmts = self.block(|p| p.sketch_stmt())?;
                ItemKind::Sketch { title, stmts }
            }
            T::Kw(Kw::Open) => {
                self.bump();
                ItemKind::Open { text: self.string()? }
            }
            T::Kw(Kw::Free) => {
                self.bump();
                let topic = self.string()?;
                let bounds = self.block(|p| p.string())?;
                ItemKind::Free { topic, bounds }
            }
            T::Kw(Kw::Bind) => {
                self.bump();
                let package = self.path()?;
                self.expect(T::Eq, "`=` and a language, as in `bind pkg = rust(\"path\")`")?;
                let lang = self.name()?;
                self.expect(T::LParen, "`(`")?;
                let root = self.string()?;
                self.expect(T::RParen, "`)`")?;
                let entries = self.block(|p| {
                    let name = p.name()?;
                    p.expect(T::Eq, "`=`")?;
                    let kind = p.any_name()?;
                    let args = if p.eat(T::LParen) {
                        let a = if p.at(T::RParen) { Vec::new() } else { p.args()? };
                        p.expect(T::RParen, "`)`")?;
                        a
                    } else {
                        Vec::new()
                    };
                    Ok(BindEntry { name, kind, args })
                })?;
                ItemKind::Bind { package, lang, root, entries }
            }
            _ => {
                self.unexpected("an item (`interface`, `laws`, `record`, …)");
                return Err(Fail);
            }
        };
        Ok(Item { kind, doc, attrs, span: start.span.to(self.prev_span()), kw_span: kw.span })
    }

    /// `{ a: T, b: U, .. }`: fields, then an optional trailing `..` meaning more fields may exist.
    fn record_body(&mut self) -> PR<(Vec<Field>, Option<Span>)> {
        self.expect(T::LBrace, "`{`")?;
        let mut fields = Vec::new();
        let mut open = None;
        loop {
            match self.peek() {
                T::RBrace => {
                    self.bump();
                    return Ok((fields, open));
                }
                T::DotDot => {
                    open = Some(self.bump().span);
                    self.eat(T::Comma);
                    self.expect(T::RBrace, "`}` (`..` must be last)")?;
                    return Ok((fields, open));
                }
                T::Ident => fields.push(self.field()?),
                _ => {
                    self.unexpected("a field, `..` or `}`");
                    return Err(Fail);
                }
            }
            if !self.eat(T::Comma) {
                self.expect(T::RBrace, "`,` or `}`")?;
                return Ok((fields, open));
            }
        }
    }

    fn field(&mut self) -> PR<Field> {
        let doc = self.doc_before(self.tok().span.start);
        let name = self.name()?;
        self.expect(T::Colon, "`:` and a type")?;
        Ok(Field { name, ty: self.type_expr()?, doc })
    }

    fn variant(&mut self) -> PR<Variant> {
        let doc = self.doc_before(self.tok().span.start);
        let name = self.name()?;
        let mut v = Variant { name, tuple: Vec::new(), fields: Vec::new(), doc };
        if self.eat(T::LParen) {
            v.tuple.push(self.type_expr()?);
            while self.eat(T::Comma) {
                v.tuple.push(self.type_expr()?);
            }
            self.expect(T::RParen, "`)`")?;
        } else if self.at(T::LBrace) {
            v.fields = self.comma_block(|p| p.field())?;
        }
        Ok(v)
    }

    pub(super) fn type_expr(&mut self) -> PR<TypeExpr> {
        let mut t = self.type_expr_bare()?;
        t.attrs = self.attributes()?;
        t.span = t.span.to(self.prev_span());
        Ok(t)
    }

    /// A type with no attributes after it (a `fn`'s return type: attributes after a signature
    /// are the operation's).
    fn type_expr_bare(&mut self) -> PR<TypeExpr> {
        let start = self.tok().span;
        let base = if self.eat(T::LParen) {
            let mut v = Vec::new();
            if !self.at(T::RParen) {
                v.push(self.type_expr()?);
                while self.eat(T::Comma) {
                    v.push(self.type_expr()?);
                }
            }
            self.expect(T::RParen, "`)`")?;
            TypeRef::Tuple(v)
        } else {
            let path = self.path()?;
            let mut args = Vec::new();
            if self.eat(T::Lt) {
                args.push(self.type_expr()?);
                while self.eat(T::Comma) {
                    args.push(self.type_expr()?);
                }
                self.expect(T::Gt, "`>`")?;
            }
            TypeRef::Path { path, args }
        };
        Ok(TypeExpr { base, attrs: Vec::new(), span: start.to(self.prev_span()) })
    }

    fn member(&mut self) -> PR<Member> {
        let start = self.tok().span;
        let doc = self.doc_before(start.start);
        match self.peek() {
            T::At => {
                self.attributes_in_front()?;
                Err(Fail)
            }
            T::Kw(Kw::Fn) | T::Kw(Kw::Async) => {
                let mut f = self.fn_sig()?;
                f.doc = doc;
                Ok(Member::Fn(f))
            }
            T::Kw(Kw::Effects) => Ok(Member::Effects(self.effects()?)),
            T::Kw(Kw::Provides) => {
                self.bump();
                Ok(Member::Provides(self.path_list()?))
            }
            T::Kw(Kw::Uses) => {
                self.bump();
                Ok(Member::Uses(self.path_list()?))
            }
            T::Kw(Kw::Param) => {
                self.bump();
                let name = self.name()?;
                self.expect(T::Colon, "`:` and a type")?;
                Ok(Member::Param { name, ty: self.type_expr()?, doc })
            }
            _ => {
                self.unexpected("a member (`fn`, `effects`, `provides`, `uses` or `param`)");
                Err(Fail)
            }
        }
    }

    /// `fn name(params) -> T @attrs { effects … }`: the attributes after the signature are the
    /// operation's, and its braces hold its own effects.
    pub(super) fn fn_sig(&mut self) -> PR<FnSig> {
        let start = self.tok().span;
        let is_async = self.eat_kw(Kw::Async);
        self.expect(T::Kw(Kw::Fn), "`fn`")?;
        let name = self.name()?;
        self.expect(T::LParen, "`(`")?;
        let mut params = Vec::new();
        while !self.at(T::RParen) {
            let pname = self.name()?;
            self.expect(T::Colon, "`:` and a type")?;
            params.push(Field { name: pname, ty: self.type_expr()?, doc: None });
            if !self.eat(T::Comma) {
                break;
            }
        }
        self.expect(T::RParen, "`,` or `)`")?;
        // A return type takes no attributes here: they'd be the operation's. Limits on it go
        // on a type alias (`type Price = f64 @range(0..)`).
        let ret = if self.eat(T::Arrow) { Some(self.type_expr_bare()?) } else { None };
        let attrs = self.attributes()?;
        let mut effects = None;
        if self.at(T::LBrace) {
            let open = self.bump();
            if self.at_kw(Kw::Effects) {
                effects = Some(self.effects()?);
            }
            if !self.eat(T::RBrace) {
                if self.at(T::Eof) {
                    self.errors.push(SyntaxError {
                        span: open.span,
                        code: "S002",
                        message: "this `{` is never closed".into(),
                        hint: None,
                        fix: None,
                    });
                    return Err(Fail);
                }
                self.unexpected("`}` (a `fn`'s braces hold only its `effects`)");
                return Err(Fail);
            }
        }
        Ok(FnSig { attrs, is_async, name, params, ret, effects, doc: None, span: start.to(self.prev_span()) })
    }

    pub(super) fn effects(&mut self) -> PR<Effects> {
        let kw = self.bump();
        if self.at_kw(Kw::None) {
            self.bump();
            return Ok(Effects { none: true, list: Vec::new(), span: kw.span.to(self.prev_span()) });
        }
        let mut list = vec![self.effect()?];
        while self.eat(T::Comma) {
            list.push(self.effect()?);
        }
        Ok(Effects { none: false, list, span: kw.span.to(self.prev_span()) })
    }

    fn effect(&mut self) -> PR<Effect> {
        let first = self.name()?;
        let start = first.span;
        let mut path = vec![first];
        while self.at(T::Dot) {
            self.bump();
            path.push(self.name()?);
        }
        let mut args = Vec::new();
        if self.eat(T::LParen) {
            args.push(self.coll_path()?);
            while self.eat(T::Comma) {
                args.push(self.coll_path()?);
            }
            self.expect(T::RParen, "`,` or `)`")?;
        }
        Ok(Effect { path, args, span: start.to(self.prev_span()) })
    }

    fn frame(&mut self) -> PR<Frame> {
        let kw = self.expect(T::Kw(Kw::Frame), "`frame`")?;
        let doc = self.doc_before(kw.span.start);
        let name = self.name()?;
        let attrs = self.attributes()?;
        let (fields, open) = self.record_body()?;
        let span = kw.span.to(self.prev_span());
        Ok(Frame { name, fields, attrs, open, doc, span })
    }
}
