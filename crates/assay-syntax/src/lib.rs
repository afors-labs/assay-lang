//! Assay syntax: lexer, newline pass and an error-recovering parser.
//!
//! The parser accepts exactly the language of `spec/grammar.ebnf`. On invalid input it
//! reports errors and keeps going, so the editor tools always get a tree.

pub mod ast;
pub mod format;
pub mod lexer;
mod parser;

pub use lexer::{Kw, Token, T};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, PartialOrd, Ord)]
pub struct Span {
    pub start: u32,
    pub end: u32,
}

impl Span {
    pub fn new(start: usize, end: usize) -> Span {
        Span { start: start as u32, end: end as u32 }
    }
    pub fn to(self, other: Span) -> Span {
        Span { start: self.start.min(other.start), end: self.end.max(other.end) }
    }
    pub fn contains(self, offset: usize) -> bool {
        (self.start as usize) <= offset && offset <= (self.end as usize)
    }
    pub fn range(self) -> std::ops::Range<usize> {
        self.start as usize..self.end as usize
    }
}

#[derive(Clone, Debug)]
pub struct SyntaxError {
    pub span: Span,
    /// `S001` unexpected token, `S002` unclosed delimiter.
    pub code: &'static str,
    pub message: String,
    pub hint: Option<String>,
    /// The same advice as an edit, when it is mechanical.
    pub fix: Option<Fix>,
}

/// A mechanical fix for a diagnostic: text edits an editor can offer as a quick fix.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fix {
    pub title: String,
    /// Replacements in one file, by byte span; an empty span inserts.
    pub edits: Vec<(Span, String)>,
    /// Certainly what was meant, so `assay check --fix` applies it. A guess (the nearest name)
    /// or a choice (declare it, or fix the use) is left to the editor.
    pub safe: bool,
}

/// What a keyword means at one place. Some words have more than one role (`where`, `for`,
/// `in`, `except`, `is`); the parser records which role each occurrence has.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Role {
    pub span: Span,
    pub role: &'static str,
}

#[derive(Debug)]
pub struct Parse {
    pub file: ast::File,
    /// Every token, including comments and line breaks.
    pub raw: Vec<Token>,
    pub errors: Vec<SyntaxError>,
    pub roles: Vec<Role>,
}

pub fn parse(src: &str) -> Parse {
    let raw = lexer::lex(src);
    let sig = lexer::significant(&raw);
    let (file, errors, roles) = parser::Parser::new(src, &raw, sig).file();
    Parse { file, raw, errors, roles }
}

/// Parses a standalone expression, for editor features that work on a fragment of a line.
pub fn parse_expr(src: &str, span: Span) -> Option<ast::Expr> {
    let raw: Vec<Token> = lexer::lex(&src[span.range()])
        .into_iter()
        .map(|t| Token { kind: t.kind, span: Span { start: t.span.start + span.start, end: t.span.end + span.start } })
        .collect();
    let sig = lexer::significant(&raw);
    let mut p = parser::Parser::new(src, &raw, sig);
    let e = p.expr_only()?;
    Some(e)
}

impl Parse {
    pub fn token_at(&self, offset: usize) -> Option<&Token> {
        let i = self.raw.partition_point(|t| (t.span.end as usize) <= offset);
        self.raw.get(i).filter(|t| (t.span.start as usize) <= offset && offset < (t.span.end as usize))
    }
    pub fn role_at(&self, span: Span) -> Option<&'static str> {
        self.roles.iter().find(|r| r.span == span).map(|r| r.role)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_at_matches_linear_scan() {
        let src = "package t\n\nrecord R { a: i32, b: string }\n";
        let p = parse(src);
        for offset in 0..=src.len() + 2 {
            let linear = p.raw.iter().find(|t| (t.span.start as usize) <= offset && offset < (t.span.end as usize));
            assert_eq!(p.token_at(offset), linear, "mismatch at offset {offset}");
        }
    }
}
