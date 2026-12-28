//! Token-level context around a cursor. Editor features run on half-typed lines that don't
//! parse, so they read the tokens near the cursor and parse only small fragments.

use assay_syntax::{Kw, Span, Token, T};

/// Raw tokens without comments. Line breaks are kept.
pub struct Toks<'a> {
    pub src: &'a str,
    pub t: Vec<Token>,
}

impl<'a> Toks<'a> {
    pub fn new(src: &'a str, raw: &[Token]) -> Self {
        Toks { src, t: raw.iter().copied().filter(|t| !matches!(t.kind, T::Comment | T::DocComment)).collect() }
    }

    pub fn text(&self, i: usize) -> &'a str {
        &self.src[self.t[i].span.range()]
    }

    pub fn kind(&self, i: usize) -> T {
        self.t[i].kind
    }

    /// The index of the last token that ends at or before `offset` (not counting Eof).
    pub fn before(&self, offset: usize) -> Option<usize> {
        let n = self.t.partition_point(|t| (t.span.end as usize) <= offset && t.kind != T::Eof);
        if n == 0 {
            None
        } else {
            Some(n - 1)
        }
    }

    /// The token containing `offset`, if any (an identifier the cursor touches counts).
    pub fn at(&self, offset: usize) -> Option<usize> {
        let i = self.t.partition_point(|t| (t.span.end as usize) < offset);
        for (j, t) in self.t.iter().enumerate().skip(i) {
            if (t.span.start as usize) > offset {
                break;
            }
            if t.kind != T::Eof
                && t.kind != T::Newline
                && offset <= (t.span.end as usize)
                && !(offset == t.span.end as usize && !is_word(t.kind))
            {
                return Some(j);
            }
        }
        None
    }

    /// The previous token, skipping line breaks.
    pub fn prev(&self, i: usize) -> Option<usize> {
        let mut j = i;
        while j > 0 {
            j -= 1;
            if self.t[j].kind != T::Newline {
                return Some(j);
            }
        }
        None
    }

    /// Given the last token of a postfix chain (`a.b(c).d`), the index of its first token.
    pub fn chain_start(&self, end: usize) -> Option<usize> {
        let mut j = end;
        loop {
            match self.kind(j) {
                T::RParen | T::RBracket | T::RBrace => {
                    let open = self.matching_open(j)?;
                    if open == 0 {
                        return Some(open);
                    }
                    let p = open - 1;
                    match (self.kind(open), self.kind(p)) {
                        // A call: `f(…)`, `a.b(…)`, `f(…)(…)`.
                        (T::LParen, T::Ident | T::RParen | T::RBracket) => j = p,
                        (T::LParen, T::Kw(_)) if p >= 1 && matches!(self.kind(p - 1), T::Dot | T::ColonColon) => j = p,
                        // A record literal `Name { … }`.
                        (T::LBrace, T::Ident) => j = p,
                        // An update `x with { … }`.
                        (T::LBrace, T::Kw(Kw::With)) if p >= 1 => {
                            j = p - 1;
                            continue;
                        }
                        // A parenthesised expression, a list or an anonymous record.
                        _ => return Some(open),
                    }
                    continue;
                }
                T::Ident => {}
                // A keyword is a name only after `.` or `::`.
                T::Kw(_) if j > 0 && matches!(self.kind(j - 1), T::Dot | T::ColonColon) => {}
                T::Number | T::NumberUnit | T::Str => return Some(j),
                _ => return None,
            }
            if j >= 2 && matches!(self.kind(j - 1), T::Dot | T::ColonColon) && is_chain_end(self.kind(j - 2)) {
                j -= 2;
                continue;
            }
            return Some(j);
        }
    }

    fn matching_open(&self, close: usize) -> Option<usize> {
        let (open_k, close_k) = match self.kind(close) {
            T::RParen => (T::LParen, T::RParen),
            T::RBracket => (T::LBracket, T::RBracket),
            _ => (T::LBrace, T::RBrace),
        };
        let mut depth = 0;
        let mut j = close;
        loop {
            let k = self.kind(j);
            if k == close_k {
                depth += 1;
            } else if k == open_k {
                depth -= 1;
                if depth == 0 {
                    return Some(j);
                }
            }
            if j == 0 {
                return None;
            }
            j -= 1;
        }
    }

    /// The span of the chain ending at token `end`.
    pub fn chain_span(&self, end: usize) -> Option<Span> {
        let s = self.chain_start(end)?;
        Some(self.t[s].span.to(self.t[end].span))
    }

    /// Index of the first non-newline token of the clause containing token `i`: just after the
    /// previous line break, `{`, `}` or `;` at the same nesting.
    pub fn clause_start(&self, i: usize) -> usize {
        let mut paren = 0i32;
        let mut brace = 0i32;
        let mut j = i + 1;
        let mut start = 0;
        while j > 0 {
            j -= 1;
            match self.kind(j) {
                T::RParen | T::RBracket => paren += 1,
                T::LParen | T::LBracket => {
                    if paren == 0 {
                        // An unclosed parenthesis: newlines inside don't end the clause.
                    } else {
                        paren -= 1;
                    }
                }
                T::RBrace => brace += 1,
                T::LBrace => {
                    if brace == 0 {
                        start = j + 1;
                        break;
                    }
                    brace -= 1;
                }
                T::Newline if paren == 0 && brace == 0 => {
                    // A line break continues the clause after/before continuation tokens.
                    let prev = self.prev(j);
                    // `*` after `::` is a glob import, which ends the line.
                    let glob =
                        prev.is_some_and(|p| self.kind(p) == T::Star && p > 0 && self.kind(p - 1) == T::ColonColon);
                    let cont = (!glob && prev.is_some_and(|p| cont_after(self.kind(p))))
                        || self.t.get(j + 1).is_some_and(|n| cont_before(n.kind));
                    if !cont {
                        start = j + 1;
                        break;
                    }
                }
                _ => {}
            }
        }
        while start < i && self.kind(start) == T::Newline {
            start += 1;
        }
        start
    }

    /// The unmatched `{` that encloses token `i`, if any.
    pub fn enclosing_brace(&self, i: usize) -> Option<usize> {
        let mut depth = 0i32;
        let mut j = i + 1;
        while j > 0 {
            j -= 1;
            match self.kind(j) {
                T::RBrace => depth += 1,
                T::LBrace => {
                    if depth == 0 {
                        return Some(j);
                    }
                    depth -= 1;
                }
                _ => {}
            }
        }
        None
    }

    /// The unmatched `(` that encloses token `i` within the current clause, if any.
    pub fn enclosing_paren(&self, i: usize) -> Option<usize> {
        let mut depth = 0i32;
        let mut j = i + 1;
        while j > 0 {
            j -= 1;
            match self.kind(j) {
                T::RParen | T::RBracket => depth += 1,
                T::LParen | T::LBracket => {
                    if depth == 0 {
                        return if self.kind(j) == T::LParen { Some(j) } else { None };
                    }
                    depth -= 1;
                }
                T::LBrace | T::RBrace => return None,
                _ => {}
            }
        }
        None
    }

    /// For a `.field` row access at token `dot`, the token index ending the filtered
    /// collection: the token just before the nearest `where` at the same nesting.
    pub fn filter_collection_end(&self, dot: usize) -> Option<usize> {
        let mut depth = 0i32;
        let mut j = dot;
        while j > 0 {
            j -= 1;
            match self.kind(j) {
                T::RParen | T::RBracket | T::RBrace => depth += 1,
                T::LParen | T::LBracket | T::LBrace => {
                    if depth == 0 {
                        return None;
                    }
                    depth -= 1;
                }
                T::Kw(Kw::Where) if depth == 0 => return self.prev(j),
                T::Colon if depth == 0 => return None,
                _ => {}
            }
        }
        None
    }
}

pub fn is_word(k: T) -> bool {
    matches!(k, T::Ident | T::Kw(_))
}

fn is_chain_end(k: T) -> bool {
    matches!(k, T::Ident | T::Kw(_) | T::RParen | T::RBracket | T::RBrace)
}

fn cont_after(k: T) -> bool {
    use Kw::*;
    matches!(
        k,
        T::Comma
            | T::Eq
            | T::Arrow
            | T::Colon
            | T::LBrace
            | T::LParen
            | T::LBracket
            | T::Pipe
            | T::AndAnd
            | T::OrOr
            | T::FatArrow
            | T::EqEq
            | T::Ne
            | T::Le
            | T::Ge
            | T::Plus
            | T::Minus
            | T::Star
            | T::Slash
            | T::Percent
            | T::Caret
            | T::Dot
            | T::DotDot
            | T::DotDotEq
            | T::Kw(Where | Given | Under | Tol | Except | Because | Then | With | Is | In | For | Uses | Provides)
    )
}

fn cont_before(k: T) -> bool {
    use Kw::*;
    matches!(
        k,
        T::RBrace
            | T::RParen
            | T::RBracket
            | T::LBrace
            | T::AndAnd
            | T::OrOr
            | T::FatArrow
            | T::Pipe
            | T::EqEq
            | T::Ne
            | T::Le
            | T::Ge
            | T::Plus
            | T::Star
            | T::Slash
            | T::Caret
            | T::Dot
            | T::Comma
            | T::Kw(Where | Given | Under | Tol | Except | Because | Then)
    )
}

/// What kind of block a `{` opens, from the clause before it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Block {
    Top,
    Iface,
    /// `fn f() { … }`: the operation's own effects.
    FnAttrs,
    Store,
    Frame,
    Record,
    Enum,
    Checked,
    Sketch,
    Machine,
    Bind,
    Subsystem,
    Free,
    /// `{ f: e }` after a record name or `with`.
    RecordInit,
    /// `except { … }`.
    Except,
    Use,
    Other,
}

impl<'a> Toks<'a> {
    pub fn block_of(&self, brace: Option<usize>) -> Block {
        let Some(b) = brace else { return Block::Top };
        if let Some(p) = self.prev(b) {
            match self.kind(p) {
                T::Kw(Kw::With) => return Block::RecordInit,
                T::Kw(Kw::Except) => return Block::Except,
                T::ColonColon => return Block::Use,
                _ => {}
            }
        }
        let start = self.clause_start(b.saturating_sub(1));
        match self.kind(start) {
            T::Kw(Kw::Interface | Kw::External | Kw::Component | Kw::Surface | Kw::View) => Block::Iface,
            T::Kw(Kw::Fn | Kw::Async) => Block::FnAttrs,
            T::Kw(Kw::Store) => Block::Store,
            T::Kw(Kw::Frame) => Block::Frame,
            T::Kw(Kw::Record) => Block::Record,
            T::Kw(Kw::Enum) => Block::Enum,
            T::Kw(Kw::Laws | Kw::Formula | Kw::Invariants | Kw::Rules | Kw::Budgets) => Block::Checked,
            T::Kw(Kw::Sketch) => Block::Sketch,
            T::Kw(Kw::Machine) => Block::Machine,
            T::Kw(Kw::Bind) => Block::Bind,
            T::Kw(Kw::Subsystem) => Block::Subsystem,
            T::Kw(Kw::Free) => Block::Free,
            _ => {
                if let Some(p) = self.prev(b) {
                    if self.kind(p) == T::Ident {
                        return Block::RecordInit;
                    }
                    if matches!(self.kind(p), T::LParen | T::Comma | T::Colon) {
                        return Block::RecordInit;
                    }
                }
                Block::Other
            }
        }
    }
}

impl<'a> Toks<'a> {
    /// For a `.` at token `dot`, the span of the receiver expression before it, or `None` when
    /// the dot starts a row field (`where .field`).
    pub fn receiver_span(&self, dot: usize) -> Option<Span> {
        if dot == 0 {
            return None;
        }
        let re = dot - 1;
        match self.kind(re) {
            T::Ident | T::RParen | T::RBracket | T::RBrace => self.chain_span(re),
            T::Kw(_) if re > 0 && matches!(self.kind(re - 1), T::Dot | T::ColonColon) => self.chain_span(re),
            _ => None,
        }
    }
}
