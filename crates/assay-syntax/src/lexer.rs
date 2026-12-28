//! Lexer and the newline pass (reference §3).

use crate::Span;

macro_rules! keywords {
    ($($v:ident = $s:literal),* $(,)?) => {
        /// The 45 keywords of Assay.
        #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
        pub enum Kw { $($v),* }
        impl Kw {
            pub const ALL: &'static [Kw] = &[$(Kw::$v),*];
            pub fn as_str(self) -> &'static str { match self { $(Kw::$v => $s),* } }
            pub fn parse(s: &str) -> Option<Kw> { match s { $($s => Some(Kw::$v),)* _ => None } }
        }
    };
}

keywords! {
    Package = "package", Use = "use", Unit = "unit", Type = "type", Record = "record",
    Enum = "enum", Interface = "interface", External = "external", Component = "component",
    Subsystem = "subsystem", Store = "store", Frame = "frame", Surface = "surface", View = "view",
    Machine = "machine", Invariants = "invariants", Laws = "laws", Formula = "formula",
    Rules = "rules", Budgets = "budgets", Sketch = "sketch", Bind = "bind", Open = "open",
    Free = "free", Fn = "fn", Async = "async", Provides = "provides", Uses = "uses",
    Param = "param", Effects = "effects", None = "none", Let = "let", For = "for", In = "in",
    Is = "is", Where = "where", Given = "given", With = "with", Under = "under", Tol = "tol",
    Except = "except", Because = "because", Then = "then", True = "true", False = "false",
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum T {
    Ident,
    Kw(Kw),
    Number,
    /// A number with a unit suffix: `500[ms]`.
    NumberUnit,
    Str,
    Comment,
    DocComment,
    /// A line break. It means nothing to the parser (Assay is free form); the formatter and
    /// error recovery use it.
    Newline,
    LBrace,
    RBrace,
    LParen,
    RParen,
    LBracket,
    RBracket,
    Comma,
    Colon,
    ColonColon,
    Dot,
    DotDot,
    DotDotEq,
    Arrow,
    FatArrow,
    Eq,
    EqEq,
    Ne,
    Le,
    Ge,
    Lt,
    Gt,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Bang,
    Caret,
    AndAnd,
    OrOr,
    Pipe,
    At,
    Error,
    Eof,
}

impl T {
    pub fn describe(self) -> &'static str {
        match self {
            T::Ident => "a name",
            T::Kw(k) => k.as_str(),
            T::Number | T::NumberUnit => "a number",
            T::Str => "a string",
            T::Comment | T::DocComment => "a comment",
            T::Newline => "end of line",
            T::LBrace => "`{`",
            T::RBrace => "`}`",
            T::LParen => "`(`",
            T::RParen => "`)`",
            T::LBracket => "`[`",
            T::RBracket => "`]`",
            T::Comma => "`,`",
            T::Colon => "`:`",
            T::ColonColon => "`::`",
            T::Dot => "`.`",
            T::DotDot => "`..`",
            T::DotDotEq => "`..=`",
            T::Arrow => "`->`",
            T::FatArrow => "`=>`",
            T::Eq => "`=`",
            T::EqEq => "`==`",
            T::Ne => "`!=`",
            T::Le => "`<=`",
            T::Ge => "`>=`",
            T::Lt => "`<`",
            T::Gt => "`>`",
            T::Plus => "`+`",
            T::Minus => "`-`",
            T::Star => "`*`",
            T::Slash => "`/`",
            T::Percent => "`%`",
            T::Bang => "`!`",
            T::Caret => "`^`",
            T::AndAnd => "`&&`",
            T::OrOr => "`||`",
            T::Pipe => "`|`",
            T::At => "`@`",
            T::Error => "an invalid character",
            T::Eof => "end of file",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Token {
    pub kind: T,
    pub span: Span,
}

/// Splits source into tokens. Every byte belongs to a token or to skipped spaces, so the
/// token list plus the source is lossless.
pub fn lex(src: &str) -> Vec<Token> {
    let b = src.as_bytes();
    let mut out = Vec::with_capacity(src.len() / 4);
    let mut i = 0usize;
    while i < b.len() {
        let c = b[i];
        let start = i;
        let kind = match c {
            b' ' | b'\t' | b'\r' => {
                i += 1;
                continue;
            }
            b'\n' => {
                i += 1;
                T::Newline
            }
            b'/' if b.get(i + 1) == Some(&b'/') => {
                let doc = b.get(i + 2) == Some(&b'/') && b.get(i + 3) != Some(&b'/');
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
                if doc {
                    T::DocComment
                } else {
                    T::Comment
                }
            }
            b'"' => {
                i += 1;
                let mut closed = false;
                while i < b.len() && b[i] != b'\n' {
                    if b[i] == b'\\' {
                        i += 1;
                        if i < b.len() && b[i] != b'\n' {
                            i += 1;
                            while i < b.len() && (b[i] & 0xC0) == 0x80 {
                                i += 1;
                            }
                        }
                        continue;
                    }
                    if b[i] == b'"' {
                        i += 1;
                        closed = true;
                        break;
                    }
                    i += 1;
                }
                if closed {
                    T::Str
                } else {
                    T::Error
                }
            }
            b'0'..=b'9' => {
                while i < b.len() && (b[i].is_ascii_digit() || b[i] == b'_') {
                    i += 1;
                }
                if b.get(i) == Some(&b'.') && b.get(i + 1).is_some_and(|d| d.is_ascii_digit()) {
                    i += 1;
                    while i < b.len() && (b[i].is_ascii_digit() || b[i] == b'_') {
                        i += 1;
                    }
                }
                if matches!(b.get(i), Some(b'e') | Some(b'E')) {
                    let mut j = i + 1;
                    if matches!(b.get(j), Some(b'+') | Some(b'-')) {
                        j += 1;
                    }
                    if b.get(j).is_some_and(|d| d.is_ascii_digit()) {
                        i = j;
                        while i < b.len() && (b[i].is_ascii_digit() || b[i] == b'_') {
                            i += 1;
                        }
                    }
                }
                if b.get(i) == Some(&b'[') {
                    let mut j = i + 1;
                    while j < b.len() && b[j] != b']' && b[j] != b'\n' {
                        j += 1;
                    }
                    if b.get(j) == Some(&b']') {
                        i = j + 1;
                        T::NumberUnit
                    } else {
                        T::Number
                    }
                } else {
                    T::Number
                }
            }
            c if c.is_ascii_alphabetic() || c == b'_' => {
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                    i += 1;
                }
                match Kw::parse(&src[start..i]) {
                    Some(k) => T::Kw(k),
                    Option::None => T::Ident,
                }
            }
            _ => {
                let two = if i + 1 < b.len() { &b[i..i + 2] } else { &b[i..i + 1] };
                let three = if i + 2 < b.len() { &b[i..i + 3] } else { &b[i..] };
                let (k, n) = if three == b"..=" {
                    (T::DotDotEq, 3)
                } else {
                    match two {
                        b"::" => (T::ColonColon, 2),
                        b".." => (T::DotDot, 2),
                        b"->" => (T::Arrow, 2),
                        b"=>" => (T::FatArrow, 2),
                        b"==" => (T::EqEq, 2),
                        b"!=" => (T::Ne, 2),
                        b"<=" => (T::Le, 2),
                        b">=" => (T::Ge, 2),
                        b"&&" => (T::AndAnd, 2),
                        b"||" => (T::OrOr, 2),
                        _ => (
                            match c {
                                b'{' => T::LBrace,
                                b'}' => T::RBrace,
                                b'(' => T::LParen,
                                b')' => T::RParen,
                                b'[' => T::LBracket,
                                b']' => T::RBracket,
                                b',' => T::Comma,
                                b':' => T::Colon,
                                b'.' => T::Dot,
                                b'=' => T::Eq,
                                b'<' => T::Lt,
                                b'>' => T::Gt,
                                b'+' => T::Plus,
                                b'-' => T::Minus,
                                b'*' => T::Star,
                                b'/' => T::Slash,
                                b'%' => T::Percent,
                                b'!' => T::Bang,
                                b'^' => T::Caret,
                                b'|' => T::Pipe,
                                b'@' => T::At,
                                _ => T::Error,
                            },
                            1,
                        ),
                    }
                };
                i += n;
                if k == T::Error {
                    // Skip the whole UTF-8 character.
                    while i < b.len() && (b[i] & 0xC0) == 0x80 {
                        i += 1;
                    }
                }
                k
            }
        };
        out.push(Token { kind, span: Span::new(start, i) });
    }
    out.push(Token { kind: T::Eof, span: Span::new(b.len(), b.len()) });
    out
}

/// Tokens after which a line continues a clause: the formatter indents the next line.
pub(crate) fn cont_after(k: T) -> bool {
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

/// Tokens that continue a clause from the line before: the formatter indents their line.
pub(crate) fn cont_before(k: T) -> bool {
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
            | T::Lt
            | T::Gt
            | T::Plus
            | T::Minus
            | T::Star
            | T::Slash
            | T::Percent
            | T::Caret
            | T::Dot
            | T::Comma
            | T::Kw(Where | Given | Under | Tol | Except | Because | Then)
    )
}

/// The tokens the parser sees: everything but comments and line breaks. Assay is free form:
/// layout never changes what a spec means.
pub fn significant(raw: &[Token]) -> Vec<Token> {
    raw.iter().filter(|t| !matches!(t.kind, T::Comment | T::DocComment | T::Newline)).copied().collect()
}

/// Keywords that start a top-level item.
pub fn is_item_start(k: T) -> bool {
    use Kw::*;
    matches!(
        k,
        T::Kw(
            Package
                | Use
                | Unit
                | Type
                | Record
                | Enum
                | Interface
                | External
                | Component
                | Subsystem
                | Store
                | Frame
                | Surface
                | View
                | Machine
                | Invariants
                | Laws
                | Formula
                | Rules
                | Budgets
                | Sketch
                | Bind
                | Open
                | Free
        )
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(s: &str) -> Vec<T> {
        significant(&lex(s)).into_iter().map(|t| t.kind).collect()
    }

    #[test]
    fn numbers_and_units() {
        assert_eq!(kinds("500[ms] 1e-9 1_000 0.05"), vec![T::NumberUnit, T::Number, T::Number, T::Number, T::Eof]);
    }

    #[test]
    fn free_form() {
        // Line breaks and comments never reach the parser; `;` isn't Assay.
        assert_eq!(
            kinds("a,\nb\nwhere c // x\nd"),
            vec![T::Ident, T::Comma, T::Ident, T::Kw(Kw::Where), T::Ident, T::Ident, T::Eof]
        );
        assert_eq!(kinds("a; b"), vec![T::Ident, T::Error, T::Ident, T::Eof]);
    }

    #[test]
    fn keyword_count() {
        assert_eq!(Kw::ALL.len(), 45);
    }

    #[test]
    fn string_escape_before_newline() {
        let src = "\"abc\\\ndef";
        let toks = lex(src);
        let raw_kinds: Vec<T> = toks.iter().map(|t| t.kind).collect();
        assert_eq!(raw_kinds, vec![T::Error, T::Newline, T::Ident, T::Eof]);
        assert_eq!(&src[toks[0].span.range()], "\"abc\\");
        assert_eq!(&src[toks[2].span.range()], "def");
    }

    #[test]
    fn string_escape_multibyte_utf8() {
        let closed = "\"a\\é\"";
        let toks = lex(closed);
        assert_eq!(toks.iter().map(|t| t.kind).collect::<Vec<_>>(), vec![T::Str, T::Eof]);
        assert_eq!(&closed[toks[0].span.range()], closed);

        let unterminated = "\"a\\é";
        let toks = lex(unterminated);
        assert_eq!(toks.iter().map(|t| t.kind).collect::<Vec<_>>(), vec![T::Error, T::Eof]);
        assert_eq!(&unterminated[toks[0].span.range()], unterminated);

        let trailing_backslash = "\"a\\";
        let toks = lex(trailing_backslash);
        assert_eq!(toks.iter().map(|t| t.kind).collect::<Vec<_>>(), vec![T::Error, T::Eof]);
        assert_eq!(&trailing_backslash[toks[0].span.range()], trailing_backslash);
    }

    #[test]
    fn underscores_in_fractional_and_exponent_numbers() {
        let src = "1_000.000_5 1.23_45e+1_0 2e-1_00 1_0.5_0[ms]";
        let toks = significant(&lex(src));
        assert_eq!(
            toks.iter().map(|t| t.kind).collect::<Vec<_>>(),
            vec![T::Number, T::Number, T::Number, T::NumberUnit, T::Eof]
        );
        assert_eq!(&src[toks[0].span.range()], "1_000.000_5");
        assert_eq!(&src[toks[1].span.range()], "1.23_45e+1_0");
        assert_eq!(&src[toks[2].span.range()], "2e-1_00");
        assert_eq!(&src[toks[3].span.range()], "1_0.5_0[ms]");
    }
}
