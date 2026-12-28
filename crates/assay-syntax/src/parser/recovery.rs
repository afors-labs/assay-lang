//! Error reporting, draft-syntax migration hints, error recovery, and delimiter blocks.

use super::{Fail, Parser, PR};
use crate::ast::{Attr, Entry};
use crate::lexer::{Kw, T};
use crate::{Fix, Span, SyntaxError};

/// Std names that earlier drafts used as phrase words. One followed by more words is such a form.
const PHRASE_FUNCTIONS: &[&str] = &[
    "increasing",
    "decreasing",
    "convex",
    "concave",
    "homogeneous",
    "converges",
    "reference",
    "layers",
    "never_uses",
    "only_via",
    "only_effect",
    "not_inside",
    "eventually",
    "fails",
];

impl<'a> Parser<'a> {
    /// Reports the current token as unexpected, with a hint for forms from earlier drafts.
    pub(super) fn unexpected(&mut self, expected: &str) {
        let t = self.tok();
        // One error per position is enough.
        if self.errors.last().is_some_and(|e| e.span == t.span) {
            return;
        }
        if self.text(t) == ";" {
            self.errors.push(SyntaxError {
                span: t.span,
                code: "S001",
                message: "Assay has no `;`: nothing separates clauses or members".into(),
                hint: Some("remove it; line breaks and spacing never change what a spec means".into()),
                fix: Some(Fix { title: "Remove the `;`".into(), edits: vec![(t.span, String::new())], safe: true }),
            });
            return;
        }
        let found = match t.kind {
            T::Ident => format!("`{}`", self.text(t)),
            k => k.describe().to_string(),
        };
        let hint = if t.kind == T::Eq && self.pos >= 2 && self.toks[self.pos - 2].kind == T::Kw(Kw::Surface) {
            Some(
                "the file belongs to the binding: write `surface name { … }`, and `name = file(\"path\")` in `bind`"
                    .to_string(),
            )
        } else {
            self.hint_at(self.pos)
        };
        let (code, message) = if t.kind == T::Eof {
            ("S002", format!("expected {expected}, but the file ended (is a `}}` or `)` missing?)"))
        } else {
            ("S001", format!("expected {expected}, found {found}"))
        };
        self.errors.push(SyntaxError { span: t.span, code, message, hint, fix: None });
    }

    /// A hint for the token at index `i`, for forms from earlier drafts of the language.
    pub(super) fn hint_at(&self, i: usize) -> Option<String> {
        let word_at = |j: usize| -> &str {
            match self.toks.get(j) {
                Some(t) if t.kind == T::Ident => self.text(*t),
                _ => "",
            }
        };
        let word = word_at(i);
        let prev = if i > 0 { word_at(i - 1) } else { "" };
        if let Some(h) = Self::hint_word(word) {
            return Some(h);
        }
        if PHRASE_FUNCTIONS.contains(&prev) {
            return Some(format!("`{prev}` is a std function: `{prev}(…)` (see §14)"));
        }
        if PHRASE_FUNCTIONS.contains(&word) {
            return Some(format!("`{word}` is a std function: `{word}(…)` (see §14)"));
        }
        if let Some(h) = Self::hint_word(prev) {
            return Some(h);
        }
        None
    }

    fn hint_word(word: &str) -> Option<String> {
        let h = match word {
            "law" => "laws come in groups: `laws for x: T { name: expr }`",
            "table" => "`table` is now `frame`: `frame orders { id: id @key }`",
            "queue" => "a queue is a kind of store: `store tasks: celery`",
            "example" => "examples are named entries: `one: f(1) == 1`",
            "assume" => "use `where` on the `laws` head or after an entry's property: `name: … where x > 0`",
            "writes" => "write ownership follows from effects: `effects db.write(T)`",
            "concurrency" | "delivery" | "ordering" | "retries" | "cancel_safe" => {
                return Some(format!("properties are attributes: `@{word}(…)`"))
            }
            "grain" => "the grain is an attribute: `@grain(field)`",
            "on" => "write `machine Name for db.table.field { … }`",
            "from" => {
                "the file belongs to the binding: write `surface name { … }`, and `name = file(\"path\")` in `bind`"
            }
            "to" => "write `bind pkg = rust(\"path\") { … }`",
            "fails" => "faults are values: `given X.op = fails(3)`",
            "rel" | "abs" | "ulps" => return Some(format!("tolerance modes are functions: `tol {word}(1e-9)`")),
            _ => return None,
        };
        Some(h.to_string())
    }

    /// Whether the current token starts a line. Line breaks never change what a spec means;
    /// recovery from an error uses them only to guess where the next clause begins.
    fn at_line_start(&self) -> bool {
        let t = self.tok().span.start as usize;
        let prev = if self.pos == 0 { 0 } else { self.toks[self.pos - 1].span.end as usize };
        self.pos == 0 || self.src[prev..t].contains('\n')
    }

    /// Whether the current token can start a member, clause, statement or item.
    fn starts_clause(&self) -> bool {
        match self.peek() {
            T::Kw(
                Kw::Fn | Kw::Async | Kw::Param | Kw::Uses | Kw::Provides | Kw::Effects | Kw::Let | Kw::Open | Kw::Laws,
            ) => true,
            T::Ident => matches!(
                self.toks.get(self.pos + 1).map(|t| t.kind),
                Some(T::Colon | T::Arrow | T::Eq | T::Kw(Kw::Given | Kw::Where))
            ),
            k => crate::lexer::is_item_start(k),
        }
    }

    /// After an error, skips to what looks like the next clause at this level (a line that
    /// starts like one), or to a `}` that closes the enclosing block (not consumed).
    fn recover(&mut self) {
        let mut nest = 0i32;
        let start = self.pos;
        loop {
            match self.peek() {
                T::Eof => return,
                T::LBrace => nest += 1,
                T::RBrace => {
                    if nest == 0 {
                        return;
                    }
                    nest -= 1;
                }
                _ if nest == 0 && self.pos > start && self.at_line_start() && self.starts_clause() => return,
                _ => {}
            }
            self.bump();
        }
    }

    /// After a broken item, skip to the next line that starts an item, so one mistake
    /// doesn't cascade into errors for the rest of the item.
    pub(super) fn recover_top(&mut self) {
        let start = self.pos;
        loop {
            match self.peek() {
                T::Eof => return,
                k if self.pos > start
                    && self.at_line_start()
                    && (crate::lexer::is_item_start(k) || k == T::Kw(Kw::Use)) =>
                {
                    return
                }
                _ => {}
            }
            self.bump();
        }
    }

    /// Doc comments (`///`) directly above the token that starts at `offset`.
    pub(super) fn doc_before(&self, offset: u32) -> Option<String> {
        let idx = self.raw.partition_point(|t| t.span.start < offset);
        let mut lines = Vec::new();
        let mut i = idx;
        while i > 0 {
            i -= 1;
            match self.raw[i].kind {
                T::Newline => continue,
                T::DocComment => {
                    let body = self.src[self.raw[i].span.range()].trim_start_matches('/');
                    lines.push(body.strip_prefix(' ').unwrap_or(body).to_string());
                }
                _ => break,
            }
        }
        if lines.is_empty() {
            None
        } else {
            lines.reverse();
            Some(lines.join("\n"))
        }
    }

    /// Parses `{ x x … }`: nothing separates the elements. The opening brace must be next.
    pub(super) fn block<X>(&mut self, mut item: impl FnMut(&mut Self) -> PR<X>) -> PR<Vec<X>> {
        let open = self.expect(T::LBrace, "`{`")?;
        let mut out = Vec::new();
        loop {
            match self.peek() {
                T::RBrace => {
                    self.bump();
                    return Ok(out);
                }
                T::Eof => {
                    self.errors.push(SyntaxError {
                        span: open.span,
                        code: "S002",
                        message: "this `{` is never closed".into(),
                        hint: None,
                        fix: None,
                    });
                    return Ok(out);
                }
                _ => {}
            }
            let before = self.pos;
            match item(self) {
                Ok(x) => out.push(x),
                Err(Fail) => {
                    self.recover();
                    if self.pos == before {
                        // Never loop without progress.
                        self.bump();
                    }
                    continue;
                }
            }
        }
    }

    /// Parses `{ x (, x)* ,? }`.
    pub(super) fn comma_block<X>(&mut self, mut item: impl FnMut(&mut Self) -> PR<X>) -> PR<Vec<X>> {
        self.expect(T::LBrace, "`{`")?;
        let mut out = Vec::new();
        if self.eat(T::RBrace) {
            return Ok(out);
        }
        loop {
            out.push(item(self)?);
            if self.eat(T::Comma) {
                if self.eat(T::RBrace) {
                    return Ok(out);
                }
                continue;
            }
            self.expect(T::RBrace, "`,` or `}`")?;
            return Ok(out);
        }
    }

    /// Attributes written in front of something (the old placement, or by habit): refused,
    /// with where they go.
    pub(super) fn attributes_in_front(&mut self) -> PR<()> {
        let attrs = self.attributes()?;
        self.misplaced_attributes(
            &attrs,
            "an attribute goes after what it describes, not in front of it",
            "write `view V @requires(X) { … }`, `fn f() @calls(X)`, `frame F @grain(x) { … }` or `qty: u32 @range(1..)`",
        );
        Err(Fail)
    }

    fn misplaced_attributes(&mut self, attrs: &[Attr], message: &str, hint: &str) {
        let span = attrs.first().map(|a| a.span).unwrap_or(self.tok().span);
        self.errors.push(SyntaxError {
            span,
            code: "S001",
            message: message.into(),
            hint: Some(hint.into()),
            fix: None,
        });
    }

    /// `name given …: body` (an earlier draft). Parsed as written, so the rest of the file
    /// still checks, with an error that shows the entry in the current form.
    pub(super) fn old_entry(&mut self, start: Span, doc: Option<String>) -> PR<Entry> {
        let name = self.name()?;
        let conds_start = self.tok().span.start as usize;
        let mut mods = Vec::new();
        while self.at_kw(Kw::Given) || self.at_kw(Kw::Where) {
            mods.push(self.law_mod(false)?);
        }
        let conds = self.src[conds_start..self.prev_span().end as usize].to_string();
        let colon = self.expect(T::Colon, "`:`")?;
        let body = self.entry_body()?;
        let text = &self.src[body.span.range()];
        let rewrite = format!(
            "{}: {} {}",
            self.src[name.span.range()].trim(),
            text.split_whitespace().collect::<Vec<_>>().join(" "),
            conds.split_whitespace().collect::<Vec<_>>().join(" "),
        );
        self.errors.push(SyntaxError {
            span: start.to(colon.span),
            code: "S001",
            message: "an entry's `given` and `where` now follow its property".into(),
            hint: Some(format!("write `{rewrite}`")),
            fix: Some(Fix {
                title: format!("Rewrite as `{rewrite}`"),
                edits: vec![(name.span.to(body.span), rewrite.clone())],
                safe: true,
            }),
        });
        let mut e =
            Entry { name, mods, body, tol: None, except: None, because: None, attrs: Vec::new(), doc, span: start };
        self.qualifiers(&mut e)?;
        e.span = start.to(self.prev_span());
        Ok(e)
    }
}
