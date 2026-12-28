//! Expression precedence parser and pattern parser.

use super::{Fail, Parser, PR};
use crate::ast::*;
use crate::lexer::{Kw, T};
use crate::{Fix, Span, SyntaxError};

impl<'a> Parser<'a> {
    pub(super) fn expr(&mut self) -> PR<Expr> {
        let lhs = self.implies()?;
        if self.at_kw(Kw::Then) {
            self.bump();
            let rhs = self.expr()?;
            let span = lhs.span.to(rhs.span);
            return Ok(Expr { kind: ExprKind::Then(Box::new(lhs), Box::new(rhs)), span });
        }
        Ok(lhs)
    }

    fn implies(&mut self) -> PR<Expr> {
        let lhs = self.quant()?;
        if self.eat(T::FatArrow) {
            let rhs = self.implies()?;
            let span = lhs.span.to(rhs.span);
            return Ok(Expr { kind: ExprKind::Implies(Box::new(lhs), Box::new(rhs)), span });
        }
        Ok(lhs)
    }

    fn quant(&mut self) -> PR<Expr> {
        if self.at_kw(Kw::For) {
            let f = self.bump();
            self.role(f.span, "quantifier");
            let var = self.name()?;
            let i = self.expect(T::Kw(Kw::In), "`in`")?;
            self.role(i.span, "quantifier");
            let coll = self.postfix(false)?;
            let filter = if self.at_kw(Kw::Where) {
                let w = self.bump();
                self.role(w.span, "filter");
                Some(Box::new(self.or_expr(false)?))
            } else {
                None
            };
            self.expect(T::Colon, "`:`")?;
            let body = self.quant()?;
            let span = f.span.to(body.span);
            return Ok(Expr {
                kind: ExprKind::Forall { var, coll: Box::new(coll), filter, body: Box::new(body) },
                span,
            });
        }
        let e = self.or_expr(false)?;
        if self.at_kw(Kw::Where) && !self.where_ends_body() {
            let w = self.bump();
            self.role(w.span, "filter");
            let p = self.or_expr(false)?;
            let span = e.span.to(p.span);
            return Ok(Expr { kind: ExprKind::Filter(Box::new(e), Box::new(p)), span });
        }
        Ok(e)
    }

    /// A condition in a clause head: like an expression without `where`, `for`, `=>` or
    /// `then`, and with no bare record literals.
    pub(super) fn cond(&mut self) -> PR<Expr> {
        self.or_expr(true)
    }

    fn or_expr(&mut self, nr: bool) -> PR<Expr> {
        let mut e = self.and_expr(nr)?;
        while self.eat(T::OrOr) {
            let r = self.and_expr(nr)?;
            let span = e.span.to(r.span);
            e = Expr { kind: ExprKind::Binary(BinOp::Or, Box::new(e), Box::new(r)), span };
        }
        Ok(e)
    }

    fn and_expr(&mut self, nr: bool) -> PR<Expr> {
        let mut e = self.cmp(nr)?;
        while self.eat(T::AndAnd) {
            let r = self.cmp(nr)?;
            let span = e.span.to(r.span);
            e = Expr { kind: ExprKind::Binary(BinOp::And, Box::new(e), Box::new(r)), span };
        }
        Ok(e)
    }

    fn cmp_op(&self) -> Option<CmpOp> {
        Some(match self.peek() {
            T::EqEq => CmpOp::Eq,
            T::Ne => CmpOp::Ne,
            T::Lt => CmpOp::Lt,
            T::Le => CmpOp::Le,
            T::Gt => CmpOp::Gt,
            T::Ge => CmpOp::Ge,
            _ => return None,
        })
    }

    fn cmp(&mut self, nr: bool) -> PR<Expr> {
        let first = self.rng(nr)?;
        if self.cmp_op().is_some() {
            let mut xs = vec![first];
            let mut ops = Vec::new();
            while let Some(op) = self.cmp_op() {
                self.bump();
                ops.push(op);
                xs.push(self.rng(nr)?);
            }
            let span = xs[0].span.to(xs.last().unwrap().span);
            return Ok(Expr { kind: ExprKind::Compare(xs, ops), span });
        }
        if self.at_kw(Kw::Is) {
            let t = self.bump();
            self.role(t.span, "pattern");
            let p = self.pattern()?;
            let span = first.span.to(self.prev_span());
            return Ok(Expr { kind: ExprKind::Is(Box::new(first), p), span });
        }
        if self.at_kw(Kw::In) {
            let t = self.bump();
            self.role(t.span, "member");
            let r = self.rng(nr)?;
            let span = first.span.to(r.span);
            return Ok(Expr { kind: ExprKind::In(Box::new(first), Box::new(r)), span });
        }
        Ok(first)
    }

    fn starts_add(&self) -> bool {
        matches!(
            self.peek(),
            T::Number
                | T::NumberUnit
                | T::Str
                | T::Ident
                | T::LParen
                | T::LBracket
                | T::LBrace
                | T::Dot
                | T::Minus
                | T::Bang
                | T::Kw(Kw::True)
                | T::Kw(Kw::False)
        )
    }

    fn rng(&mut self, nr: bool) -> PR<Expr> {
        if matches!(self.peek(), T::DotDot | T::DotDotEq) {
            let t = self.bump();
            let hi = self.add(nr)?;
            let span = t.span.to(hi.span);
            return Ok(Expr {
                kind: ExprKind::Range { lo: None, hi: Some(Box::new(hi)), inclusive: t.kind == T::DotDotEq },
                span,
            });
        }
        let lo = self.add(nr)?;
        if matches!(self.peek(), T::DotDot | T::DotDotEq) {
            let t = self.bump();
            // An open range (`0..`) only directly inside brackets, where `)`, `]` or `,` ends it:
            // anywhere else the next word would be read as its upper bound.
            let open = matches!(self.peek(), T::RParen | T::RBracket | T::Comma) && self.in_brackets();
            let at = |x: u32| Span { start: x, end: x };
            let bracket = Fix {
                title: "Put the range in brackets".into(),
                edits: vec![(at(lo.span.start), "(".into()), (at(t.span.end), ")".into())],
                safe: true,
            };
            let hi = if open {
                None
            } else if self.starts_add() && !(nr && self.at(T::LBrace)) {
                let hi = self.add(nr)?;
                // `x in 0..` then the next clause (`paid: …`): the name was read as the bound.
                if matches!(hi.kind, ExprKind::Path(ref p) if p.segs.len() == 1)
                    && matches!(self.peek(), T::Colon | T::Kw(Kw::Given | Kw::Where))
                {
                    self.errors.push(SyntaxError {
                        span: t.span,
                        code: "S001",
                        message: "a range with no upper bound goes in brackets".into(),
                        hint: Some("write `(0..)`: otherwise the next clause's name is read as its upper bound".into()),
                        fix: Some(bracket),
                    });
                    return Err(Fail);
                }
                Some(Box::new(hi))
            } else {
                let t = self.tok();
                self.errors.push(SyntaxError {
                    span: t.span,
                    code: "S001",
                    message: "a range with no upper bound goes in brackets".into(),
                    hint: Some("write `(0..)`, so what follows can't be read as its upper bound".into()),
                    fix: Some(bracket),
                });
                return Err(Fail);
            };
            let span = lo.span.to(self.prev_span());
            return Ok(Expr {
                kind: ExprKind::Range { lo: Some(Box::new(lo)), hi, inclusive: t.kind == T::DotDotEq },
                span,
            });
        }
        Ok(lo)
    }

    fn add(&mut self, nr: bool) -> PR<Expr> {
        let mut e = self.mul(nr)?;
        loop {
            let op = match self.peek() {
                T::Plus => BinOp::Add,
                T::Minus => BinOp::Sub,
                _ => return Ok(e),
            };
            self.bump();
            let r = self.mul(nr)?;
            let span = e.span.to(r.span);
            e = Expr { kind: ExprKind::Binary(op, Box::new(e), Box::new(r)), span };
        }
    }

    fn mul(&mut self, nr: bool) -> PR<Expr> {
        let mut e = self.unary(nr)?;
        loop {
            let op = match self.peek() {
                T::Star => BinOp::Mul,
                T::Slash => BinOp::Div,
                T::Percent => BinOp::Rem,
                _ => return Ok(e),
            };
            self.bump();
            let r = self.unary(nr)?;
            let span = e.span.to(r.span);
            e = Expr { kind: ExprKind::Binary(op, Box::new(e), Box::new(r)), span };
        }
    }

    fn unary(&mut self, nr: bool) -> PR<Expr> {
        match self.peek() {
            T::Minus | T::Bang => {
                let t = self.bump();
                let e = self.unary(nr)?;
                let span = t.span.to(e.span);
                let kind = if t.kind == T::Minus { ExprKind::Neg(Box::new(e)) } else { ExprKind::Not(Box::new(e)) };
                Ok(Expr { kind, span })
            }
            _ => self.pow(nr),
        }
    }

    fn pow(&mut self, nr: bool) -> PR<Expr> {
        let base = self.postfix(nr)?;
        if self.eat(T::Caret) {
            let e = self.unary(nr)?;
            let span = base.span.to(e.span);
            return Ok(Expr { kind: ExprKind::Binary(BinOp::Pow, Box::new(base), Box::new(e)), span });
        }
        Ok(base)
    }

    fn postfix(&mut self, nr: bool) -> PR<Expr> {
        let mut e = self.primary(nr)?;
        loop {
            match self.peek() {
                T::Dot => {
                    self.bump();
                    let n = self.any_name()?;
                    let span = e.span.to(n.span);
                    e = Expr { kind: ExprKind::Field(Box::new(e), n), span };
                }
                T::LParen => {
                    self.bump();
                    let args = if self.at(T::RParen) { Vec::new() } else { self.args()? };
                    self.expect(T::RParen, "`,` or `)`")?;
                    let span = e.span.to(self.prev_span());
                    e = Expr { kind: ExprKind::Call(Box::new(e), args), span };
                }
                T::Kw(Kw::With) => {
                    self.bump();
                    let fields = self.record_init()?;
                    let span = e.span.to(self.prev_span());
                    e = Expr { kind: ExprKind::Update(Box::new(e), fields), span };
                }
                _ => return Ok(e),
            }
        }
    }

    fn primary(&mut self, nr: bool) -> PR<Expr> {
        let t = self.tok();
        let kind = match t.kind {
            T::Number => {
                self.bump();
                ExprKind::Number(self.text(t).to_string())
            }
            T::NumberUnit => {
                self.bump();
                ExprKind::NumberUnit(self.text(t).to_string())
            }
            T::Str => {
                self.bump();
                let s = self.text(t);
                ExprKind::Str(s[1..s.len() - 1].to_string())
            }
            T::Kw(Kw::True) => {
                self.bump();
                ExprKind::Bool(true)
            }
            T::Kw(Kw::False) => {
                self.bump();
                ExprKind::Bool(false)
            }
            T::Ident => {
                let p = self.path()?;
                if !nr && self.at(T::LBrace) {
                    let fields = self.record_init()?;
                    ExprKind::Record { path: Some(p), fields }
                } else {
                    ExprKind::Path(p)
                }
            }
            T::LBrace if !nr => ExprKind::Record { path: None, fields: self.record_init()? },
            T::Dot => {
                self.bump();
                ExprKind::RowField(self.any_name()?)
            }
            T::LParen => {
                self.bump();
                let args = if self.at(T::RParen) { Vec::new() } else { self.args()? };
                self.expect(T::RParen, "`,` or `)`")?;
                ExprKind::Paren(args)
            }
            T::LBracket => {
                self.bump();
                let mut xs = Vec::new();
                while !self.at(T::RBracket) {
                    xs.push(self.expr()?);
                    if !self.eat(T::Comma) {
                        break;
                    }
                }
                self.expect(T::RBracket, "`,` or `]`")?;
                ExprKind::List(xs)
            }
            T::LBrace => {
                self.unexpected("an expression (a record literal in a condition must be in parentheses)");
                return Err(Fail);
            }
            _ => {
                self.unexpected("an expression");
                return Err(Fail);
            }
        };
        Ok(Expr { kind, span: t.span.to(self.prev_span()) })
    }

    pub(super) fn args(&mut self) -> PR<Vec<Arg>> {
        let mut v = Vec::new();
        loop {
            // `because:` labels a reason, as in `@allow(float_compare, because: "…")`.
            if (self.at(T::Ident) || self.at_kw(Kw::Because)) && self.nth(1) == T::Colon {
                let name = self.any_name()?;
                self.bump();
                v.push(Arg { name: Some(name), value: self.expr()? });
            } else {
                v.push(Arg { name: None, value: self.expr()? });
            }
            if !self.eat(T::Comma) {
                return Ok(v);
            }
            if matches!(self.peek(), T::RParen) {
                return Ok(v);
            }
        }
    }

    fn record_init(&mut self) -> PR<Vec<(Name, Expr)>> {
        self.comma_block(|p| {
            let n = p.name()?;
            p.expect(T::Colon, "`:`")?;
            Ok((n, p.expr()?))
        })
    }

    pub(super) fn pattern(&mut self) -> PR<Pattern> {
        let t = self.tok();
        match t.kind {
            T::Ident if self.text(t) == "_" => {
                self.bump();
                Ok(Pattern::Wild(t.span))
            }
            T::Number | T::Str => {
                let e = self.primary(true)?;
                Ok(Pattern::Lit(Box::new(e)))
            }
            T::Ident => {
                let path = self.path()?;
                let mut args = Vec::new();
                if self.eat(T::LParen) {
                    args.push(self.pattern()?);
                    while self.eat(T::Comma) {
                        args.push(self.pattern()?);
                    }
                    self.expect(T::RParen, "`,` or `)`")?;
                }
                Ok(Pattern::Path { path, args })
            }
            _ => {
                self.unexpected("a pattern (`Ok(x)`, `Err(Declined)`, `_`, …)");
                Err(Fail)
            }
        }
    }
}
