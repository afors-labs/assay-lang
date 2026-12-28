//! Recursive-descent parser for Assay. It mirrors `spec/grammar.ebnf` rule for rule.

mod clause;
mod expr;
mod item;
mod recovery;

use crate::ast::*;
use crate::lexer::{Kw, Token, T};
use crate::{Role, Span, SyntaxError};

/// Raised when a construct can't continue. The caller skips to the end of the clause.
pub struct Fail;
type PR<X> = Result<X, Fail>;

pub struct Parser<'a> {
    src: &'a str,
    raw: &'a [Token],
    toks: Vec<Token>,
    pos: usize,
    errors: Vec<SyntaxError>,
    roles: Vec<Role>,
    /// Open delimiters (`{`, `(`, `[`) enclosing the current cursor position.
    delims: Vec<T>,
    /// Delimiter stack depth where the entry body being parsed starts: a `where` at its outer
    /// level is the entry's condition, not a filter (§8.1).
    entry_body_depth: Option<usize>,
    /// Inside a `laws` block, where an entry may take `under` (§8.4).
    in_laws: bool,
}

impl<'a> Parser<'a> {
    pub fn new(src: &'a str, raw: &'a [Token], toks: Vec<Token>) -> Self {
        Parser {
            src,
            raw,
            toks,
            pos: 0,
            errors: Vec::new(),
            roles: Vec::new(),
            delims: Vec::new(),
            entry_body_depth: None,
            in_laws: false,
        }
    }

    // ---------------------------------------------------------------- token helpers

    fn peek(&self) -> T {
        self.toks[self.pos].kind
    }

    fn nth(&self, n: usize) -> T {
        self.toks.get(self.pos + n).map_or(T::Eof, |t| t.kind)
    }

    fn tok(&self) -> Token {
        self.toks[self.pos]
    }

    fn prev_span(&self) -> Span {
        if self.pos == 0 {
            Span::default()
        } else {
            self.toks[self.pos - 1].span
        }
    }

    fn text(&self, t: Token) -> &'a str {
        &self.src[t.span.range()]
    }

    fn at(&self, k: T) -> bool {
        self.peek() == k
    }

    fn at_kw(&self, k: Kw) -> bool {
        self.peek() == T::Kw(k)
    }

    fn bump(&mut self) -> Token {
        let t = self.toks[self.pos];
        if t.kind != T::Eof {
            self.pos += 1;
            match t.kind {
                T::LParen | T::LBracket | T::LBrace => self.delims.push(t.kind),
                T::RParen | T::RBracket | T::RBrace => {
                    let opener = match t.kind {
                        T::RParen => T::LParen,
                        T::RBracket => T::LBracket,
                        T::RBrace => T::LBrace,
                        _ => unreachable!(),
                    };
                    if self.delims.last() == Some(&opener) {
                        self.delims.pop();
                    } else if let Some(idx) = self.delims.iter().rposition(|&d| d == opener) {
                        self.delims.truncate(idx);
                    }
                }
                _ => {}
            }
        }
        t
    }

    fn eat(&mut self, k: T) -> bool {
        if self.at(k) {
            self.bump();
            true
        } else {
            false
        }
    }

    fn eat_kw(&mut self, k: Kw) -> bool {
        self.eat(T::Kw(k))
    }

    fn role(&mut self, span: Span, role: &'static str) {
        self.roles.push(Role { span, role });
    }

    fn expect(&mut self, k: T, what: &str) -> PR<Token> {
        if self.at(k) {
            Ok(self.bump())
        } else {
            self.unexpected(what);
            Err(Fail)
        }
    }

    /// Whether the current position is directly inside `(…)` or `[…]` (not a `{`).
    fn in_brackets(&self) -> bool {
        matches!(self.delims.last(), Some(T::LParen | T::LBracket))
    }

    /// Whether a `where` here belongs to the entry being parsed: at the outer level of its
    /// body, not in brackets.
    fn where_ends_body(&self) -> bool {
        self.entry_body_depth.is_some_and(|d| self.delims.len() <= d)
    }

    // ---------------------------------------------------------------- names and paths

    fn name(&mut self) -> PR<Name> {
        let t = self.expect(T::Ident, "a name")?;
        Ok(Name { text: self.text(t).to_string(), span: t.span })
    }

    /// A name where keywords are allowed: after `::`, `.`, `@` and as a binding kind.
    fn any_name(&mut self) -> PR<Name> {
        match self.peek() {
            T::Ident | T::Kw(_) => {
                let t = self.bump();
                Ok(Name { text: self.text(t).to_string(), span: t.span })
            }
            _ => {
                self.unexpected("a name");
                Err(Fail)
            }
        }
    }

    fn path(&mut self) -> PR<Path> {
        let first = self.name()?;
        let mut segs = vec![first];
        while self.at(T::ColonColon) && matches!(self.nth(1), T::Ident | T::Kw(_)) {
            self.bump();
            segs.push(self.any_name()?);
        }
        let span = segs[0].span.to(segs.last().unwrap().span);
        Ok(Path { segs, span })
    }

    fn path_list(&mut self) -> PR<Vec<Path>> {
        let mut v = vec![self.path()?];
        while self.eat(T::Comma) {
            v.push(self.path()?);
        }
        Ok(v)
    }

    /// `path { "." (any_name | "*") }`, as an expression.
    fn coll_path(&mut self) -> PR<Expr> {
        let p = self.path()?;
        let mut e = Expr { span: p.span, kind: ExprKind::Path(p) };
        while self.at(T::Dot) {
            self.bump();
            let n = if self.at(T::Star) {
                let t = self.bump();
                Name { text: "*".into(), span: t.span }
            } else {
                self.any_name()?
            };
            let span = e.span.to(n.span);
            e = Expr { kind: ExprKind::Field(Box::new(e), n), span };
        }
        Ok(e)
    }

    fn glob_list(&mut self) -> PR<Vec<Path>> {
        let mut v = Vec::new();
        loop {
            let mut p = self.path()?;
            if self.at(T::Star) {
                let t = self.bump();
                p.span = p.span.to(t.span);
                p.segs.push(Name { text: "*".into(), span: t.span });
            }
            v.push(p);
            if !self.eat(T::Comma) {
                return Ok(v);
            }
        }
    }

    fn string(&mut self) -> PR<Str> {
        let t = self.expect(T::Str, "a string")?;
        let s = self.text(t);
        Ok(Str { text: s[1..s.len() - 1].to_string(), span: t.span })
    }

    fn attribute(&mut self) -> PR<Attr> {
        let at = self.expect(T::At, "`@`")?;
        let name = self.any_name()?;
        let args = if self.at(T::LParen) {
            self.bump();
            let a = if self.at(T::RParen) { Vec::new() } else { self.args()? };
            self.expect(T::RParen, "`)`")?;
            Some(a)
        } else {
            None
        };
        Ok(Attr { name, args, span: at.span.to(self.prev_span()) })
    }

    fn attributes(&mut self) -> PR<Vec<Attr>> {
        let mut v = Vec::new();
        while self.at(T::At) {
            v.push(self.attribute()?);
        }
        Ok(v)
    }

    // ---------------------------------------------------------------- top-level entry points

    pub fn file(mut self) -> (File, Vec<SyntaxError>, Vec<Role>) {
        let mut file = File::default();
        if self.at_kw(Kw::Package) {
            self.bump();
            match self.path() {
                Ok(p) => file.package = Some(p),
                Err(Fail) => self.recover_top(),
            }
        } else {
            let t = self.tok();
            self.errors.push(SyntaxError {
                span: t.span,
                code: "S001",
                message: "a spec file must start with `package name`".into(),
                hint: Some("for example `package shop::checkout`".into()),
                fix: None,
            });
        }
        loop {
            if self.at(T::Eof) {
                break;
            }
            let before = self.pos;
            let r = if self.at_kw(Kw::Use) {
                self.use_decl(&mut file.uses)
            } else {
                self.item().map(|i| file.items.push(i))
            };
            if r.is_err() {
                self.recover_top();
            }
            if self.pos == before {
                // Never loop without progress.
                self.bump();
            }
        }
        (file, self.errors, self.roles)
    }

    pub fn expr_only(&mut self) -> Option<Expr> {
        let e = self.expr().ok()?;
        if self.at(T::Eof) {
            Some(e)
        } else {
            None
        }
    }

    fn use_decl(&mut self, out: &mut Vec<Use>) -> PR<()> {
        let kw = self.bump();
        let first = self.name()?;
        let mut prefix = vec![first];
        if self.eat(T::ColonColon) {
            self.use_rest(&mut prefix, out, kw.span)?;
        } else {
            out.push(Use { path: prefix, glob: false, span: kw.span.to(self.prev_span()) });
        }
        Ok(())
    }

    fn use_rest(&mut self, prefix: &mut Vec<Name>, out: &mut Vec<Use>, start: Span) -> PR<()> {
        if self.eat(T::Star) {
            out.push(Use { path: prefix.clone(), glob: true, span: start.to(self.prev_span()) });
            return Ok(());
        }
        if self.at(T::LBrace) {
            let items = self.comma_block(|p| {
                let mut v = Vec::new();
                let n = p.any_name()?;
                let mut pre = vec![n];
                if p.eat(T::ColonColon) {
                    p.use_rest(&mut pre, &mut v, start)?;
                } else {
                    v.push(Use { path: pre, glob: false, span: start.to(p.prev_span()) });
                }
                Ok(v)
            })?;
            for group in items {
                for mut u in group {
                    let mut full = prefix.clone();
                    full.append(&mut u.path);
                    out.push(Use { path: full, glob: u.glob, span: u.span });
                }
            }
            return Ok(());
        }
        let n = self.any_name()?;
        prefix.push(n);
        if self.eat(T::ColonColon) {
            self.use_rest(prefix, out, start)
        } else {
            out.push(Use { path: prefix.clone(), glob: false, span: start.to(self.prev_span()) });
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::parse;

    #[test]
    fn semicolon_error_is_deduplicated() {
        let p = parse("package t\nview V { uses A; }\n");
        let semi_spans: Vec<_> = p.errors.iter().map(|e| e.span).collect();
        let mut unique = semi_spans.clone();
        unique.dedup();
        assert_eq!(semi_spans.len(), unique.len(), "duplicate errors at same span: {:?}", p.errors);
    }

    #[test]
    fn record_and_frame_disallow_fields_after_dotdot_and_multiple_dotdot() {
        assert!(parse("package t\nrecord R { a: i32, .. }\n").errors.is_empty());
        assert!(parse("package t\nrecord R { a: i32, .., }\n").errors.is_empty());
        assert!(parse("package t\nrecord R { .. }\n").errors.is_empty());
        assert!(!parse("package t\nrecord R { a: i32, .., b: i32 }\n").errors.is_empty());
        assert!(!parse("package t\nrecord R { .., .. }\n").errors.is_empty());

        assert!(parse("package t\nframe F { id: id, .. }\n").errors.is_empty());
        assert!(parse("package t\nframe F { id: id, .., }\n").errors.is_empty());
        assert!(!parse("package t\nframe F { id: id, .., name: string }\n").errors.is_empty());
        assert!(!parse("package t\nframe F { .., .. }\n").errors.is_empty());
    }

    #[test]
    fn open_range_after_record_arg_in_call() {
        let p = parse("package t\nlaws for x: i32 {\n    ok: f({ a: 1 }, 0..)\n}\n");
        assert!(p.errors.is_empty(), "{:?}", p.errors);
    }
}
