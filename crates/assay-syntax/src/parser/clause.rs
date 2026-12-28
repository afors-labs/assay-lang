//! Checked clauses: `laws`, `invariants`, `formula`, `rules`, `budgets`, `sketch`, and entry qualifiers.

use super::{Fail, Parser, PR};
use crate::ast::*;
use crate::lexer::{Kw, T};
use crate::SyntaxError;

impl<'a> Parser<'a> {
    pub(super) fn laws(&mut self) -> PR<Laws> {
        self.bump();
        let f = self.expect(T::Kw(Kw::For), "`for` and the binders (`laws for x: T { … }`)")?;
        self.role(f.span, "laws");
        let mut binders = vec![self.binder()?];
        while self.eat(T::Comma) {
            binders.push(self.binder()?);
        }
        let mut mods = Vec::new();
        while let T::Kw(Kw::Where | Kw::Given | Kw::Under | Kw::Tol) = self.peek() {
            mods.push(self.law_mod(true)?)
        }
        let outer = std::mem::replace(&mut self.in_laws, true);
        let stmts = self.block(|p| p.law_stmt());
        self.in_laws = outer;
        Ok(Laws { binders, mods, stmts: stmts? })
    }

    fn binder(&mut self) -> PR<Binder> {
        let name = self.name()?;
        if self.at_kw(Kw::In) {
            let t = self.bump();
            self.role(t.span, "binder");
            return Ok(Binder::Data { name, coll: self.coll_path()? });
        }
        self.expect(T::Colon, "`:` and a type, or `in` and a collection")?;
        let ty = self.type_expr()?;
        let mut except = Vec::new();
        if self.at_kw(Kw::Except) {
            let t = self.bump();
            self.role(t.span, "binder");
            self.expect(T::LBrace, "`{`")?;
            except = self.glob_list()?;
            self.expect(T::RBrace, "`}`")?;
        }
        Ok(Binder::Gen { name, ty, except })
    }

    pub(super) fn law_mod(&mut self, container: bool) -> PR<Mod> {
        match self.peek() {
            T::Kw(Kw::Where) => {
                let t = self.bump();
                self.role(t.span, if container { "condition" } else { "entry" });
                Ok(Mod::Where(self.cond()?))
            }
            T::Kw(Kw::Given) => {
                self.bump();
                let mut v = vec![self.given_item()?];
                while self.eat(T::Comma) {
                    v.push(self.given_item()?);
                }
                Ok(Mod::Given(v))
            }
            T::Kw(Kw::Under) => {
                self.bump();
                let mut v = vec![self.cond()?];
                while self.eat(T::Comma) {
                    v.push(self.cond()?);
                }
                Ok(Mod::Under(v))
            }
            T::Kw(Kw::Tol) if container => Ok(Mod::Tol(self.tolerance()?)),
            _ => {
                self.unexpected("`where`, `given` or `:`");
                Err(Fail)
            }
        }
    }

    fn given_item(&mut self) -> PR<Given> {
        let mut target = vec![self.name()?];
        while self.eat(T::Dot) {
            target.push(self.any_name()?);
        }
        if self.at_kw(Kw::Is) {
            let t = self.bump();
            self.role(t.span, "given");
            return Ok(Given { target, value: GivenValue::Is(self.pattern()?) });
        }
        self.expect(T::Eq, "`=` or `is`")?;
        Ok(Given { target, value: GivenValue::Eq(self.cond()?) })
    }

    pub(super) fn tolerance(&mut self) -> PR<Vec<Expr>> {
        self.expect(T::Kw(Kw::Tol), "`tol`")?;
        let mut v = vec![self.cond()?];
        while self.eat(T::Comma) {
            v.push(self.cond()?);
        }
        Ok(v)
    }

    pub(super) fn law_stmt(&mut self) -> PR<Stmt> {
        if self.at_kw(Kw::Let) {
            let kw = self.bump();
            let name = self.name()?;
            let ty = if self.eat(T::Colon) { Some(self.type_expr()?) } else { None };
            self.expect(T::Eq, "`=`")?;
            let value = self.expr()?;
            return Ok(Stmt::Let { name, ty, value, span: kw.span.to(self.prev_span()) });
        }
        Ok(Stmt::Entry(self.entry()?))
    }

    pub(super) fn entry(&mut self) -> PR<Entry> {
        let start = self.tok().span;
        let doc = self.doc_before(start.start);
        if !self.at(T::Ident) {
            self.unexpected("a named clause (`name: expression`)");
            return Err(Fail);
        }
        // The form from earlier drafts, `name given …: body`: say where the conditions go now.
        if matches!(self.nth(1), T::Kw(Kw::Given) | T::Kw(Kw::Where)) {
            return self.old_entry(start, doc);
        }
        // An expression where a named clause should be: say so directly.
        if !matches!(self.nth(1), T::Colon) {
            let t = self.tok();
            let next = self.toks[self.pos + 1];
            let hint = self
                .hint_at(self.pos)
                .or_else(|| self.hint_at(self.pos + 1))
                .or_else(|| Some("every clause has a name: `name: expression`".to_string()));
            self.errors.push(SyntaxError {
                span: t.span.to(next.span),
                code: "S001",
                message: "expected a named clause (`name: expression`)".into(),
                hint,
                fix: None,
            });
            return Err(Fail);
        }
        let name = self.name()?;
        self.expect(T::Colon, "`:`")?;
        let body = self.entry_body()?;
        let mut e = Entry {
            name,
            mods: Vec::new(),
            body,
            tol: None,
            except: None,
            because: None,
            attrs: Vec::new(),
            doc,
            span: start,
        };
        self.qualifiers(&mut e)?;
        e.span = start.to(self.prev_span());
        Ok(e)
    }

    /// An entry's body: an expression whose outer `where` is left for the entry.
    pub(super) fn entry_body(&mut self) -> PR<Expr> {
        let outer = self.entry_body_depth.replace(self.delims.len());
        let body = self.expr();
        self.entry_body_depth = outer;
        body
    }

    /// The qualifiers after an entry's body, in their one order: `given`, `where`, `under`,
    /// `tol`, `except`, `because`, each at most once.
    pub(super) fn qualifiers(&mut self, e: &mut Entry) -> PR<()> {
        const ORDER: [&str; 6] = ["given", "where", "under", "tol", "except", "because"];
        let mut last: Option<usize> = None;
        loop {
            let rank = match self.peek() {
                T::Kw(Kw::Given) => 0,
                T::Kw(Kw::Where) => 1,
                T::Kw(Kw::Under) => 2,
                T::Kw(Kw::Tol) => 3,
                T::Kw(Kw::Except) => 4,
                T::Kw(Kw::Because) => 5,
                // Attributes come last: they describe the whole entry.
                T::At => {
                    e.attrs = self.attributes()?;
                    return Ok(());
                }
                _ => return Ok(()),
            };
            if let Some(l) = last.filter(|&l| l >= rank) {
                let t = self.tok();
                let (message, hint) = if l == rank {
                    let join = match rank {
                        0 => "fix several inputs in one `given`, separated by commas: `given a = 1, b = 2`",
                        1 => "join the conditions with `&&`: `where a && b`",
                        2 => "list them in one `under`, separated by commas: `under faults(X), crash`",
                        _ => "give it once",
                    };
                    (format!("`{}` appears twice", ORDER[rank]), join.to_string())
                } else {
                    (
                        format!("`{}` goes before `{}`", ORDER[rank], ORDER[l]),
                        "an entry's qualifiers go in this order: `given`, `where`, `under`, `tol`, `except`, `because`"
                            .to_string(),
                    )
                };
                self.errors.push(SyntaxError { span: t.span, code: "S001", message, hint: Some(hint), fix: None });
            }
            last = Some(rank);
            if rank == 2 && !self.in_laws {
                let t = self.tok();
                self.errors.push(SyntaxError {
                    span: t.span,
                    code: "S001",
                    message: "only a law's entry runs `under` faults or a crash".into(),
                    hint: Some("write the check in a `laws` block: `laws for … { name: … under crash }`".into()),
                    fix: None,
                });
            }
            match rank {
                0..=2 => {
                    let m = self.law_mod(false)?;
                    e.mods.push(m);
                }
                3 => e.tol = Some(self.tolerance()?),
                4 => {
                    let t = self.bump();
                    self.role(t.span, "entry");
                    self.expect(T::LBrace, "`{`")?;
                    let g = self.glob_list()?;
                    self.expect(T::RBrace, "`}`")?;
                    e.except = Some(g);
                }
                _ => {
                    self.bump();
                    e.because = Some(self.string()?);
                }
            }
        }
    }

    pub(super) fn sketch_stmt(&mut self) -> PR<Stmt> {
        match self.peek() {
            T::At => {
                self.attributes_in_front()?;
                Err(Fail)
            }
            T::Kw(Kw::Fn) | T::Kw(Kw::Async) => {
                let doc = self.doc_before(self.tok().span.start);
                let mut f = self.fn_sig()?;
                f.doc = doc;
                Ok(Stmt::Fn(f))
            }
            T::Kw(Kw::Effects) => Ok(Stmt::Effects(self.effects()?)),
            T::Kw(Kw::Laws) => {
                let kw = self.tok();
                let laws = self.laws()?;
                Ok(Stmt::Laws(Box::new(Item {
                    kind: ItemKind::Laws(laws),
                    doc: None,
                    attrs: Vec::new(),
                    span: kw.span.to(self.prev_span()),
                    kw_span: kw.span,
                })))
            }
            T::Kw(Kw::Open) => {
                self.bump();
                Ok(Stmt::Open(self.string()?))
            }
            _ => self.law_stmt(),
        }
    }
}
