//! Semantic tokens: each name coloured by what it resolves to, which the TextMate grammar
//! can't know (a component and a record look alike; `Call` is a variant only if an enum
//! declares it). Keywords, literals and comments stay with the grammar.

use crate::context::Toks;
use crate::hover::{classify_token, Role};
use crate::refs::declared;
use assay_check::analysis::*;
use assay_syntax::{Span, T};

/// Token types, in the order of the legend the server sends.
pub const TYPES: &[&str] = &[
    "namespace",
    "type",
    "class",
    "enum",
    "interface",
    "struct",
    "parameter",
    "variable",
    "property",
    "enumMember",
    "function",
    "method",
    "decorator",
];

/// Modifiers, as bits in the order of the legend.
pub const MODIFIERS: &[&str] = &["declaration", "readonly", "defaultLibrary"];

const DECLARATION: u32 = 1;
const READONLY: u32 = 2;
const DEFAULT_LIBRARY: u32 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SemToken {
    pub span: Span,
    /// An index into [`TYPES`].
    pub kind: u32,
    /// Bits of [`MODIFIERS`].
    pub modifiers: u32,
}

fn ty(name: &str) -> u32 {
    TYPES.iter().position(|t| *t == name).expect("a type in the legend") as u32
}

/// The token type and modifiers for a role, or `None` to leave it to the grammar.
fn style(role: &Role) -> Option<(u32, u32)> {
    Some(match role {
        Role::Item("record" | "frame") => (ty("struct"), 0),
        Role::Item("enum") => (ty("enum"), 0),
        Role::Item("interface" | "external" | "surface") => (ty("interface"), 0),
        Role::Item("component" | "view") => (ty("class"), 0),
        Role::Item("store") => (ty("variable"), READONLY),
        Role::Item("subsystem") => (ty("namespace"), 0),
        Role::Item(_) => (ty("type"), 0),
        Role::Variant | Role::Member("variant") => (ty("enumMember"), 0),
        Role::Member("operation") => (ty("method"), 0),
        Role::Member("package") | Role::Package | Role::CodePath => (ty("namespace"), 0),
        // Effects and scopes are declared constants (`net`, `lock`): reference §8.
        Role::Effect | Role::Member("effect" | "scope") => (ty("variable"), READONLY),
        Role::Member(_) => (ty("property"), 0),
        Role::Local(LocalKind::Param) | Role::FormField => (ty("parameter"), 0),
        Role::Local(LocalKind::Op) => (ty("method"), 0),
        Role::Local(_) => (ty("variable"), 0),
        Role::Std => (ty("function"), DEFAULT_LIBRARY),
        Role::BuiltinType => (ty("type"), DEFAULT_LIBRARY),
        Role::Attribute => (ty("decorator"), 0),
        Role::Keyword | Role::Builtin | Role::Entry | Role::Unknown => return None,
    })
}

/// The file's semantic tokens, in order.
pub fn semantic_tokens(an: &Analysis, file: FileId) -> Vec<SemToken> {
    let fd = an.file(file);
    let toks = Toks::new(&fd.text, &fd.parse.raw);
    let mut out = Vec::new();
    for i in 0..toks.t.len() {
        let t = toks.t[i];
        if t.kind != T::Ident {
            continue;
        }
        let (role, def) = match classify_token(an, file, &toks, i, t.span.start as usize, false) {
            Some(c) => (c.role, c.def),
            None => match declared(an, file, t.span) {
                Some(r) => (r, Some((file, t.span))),
                None => continue,
            },
        };
        let Some((kind, mut modifiers)) = style(&role) else { continue };
        if def == Some((file, t.span)) || declared(an, file, t.span).is_some() {
            modifiers |= DECLARATION;
        }
        out.push(SemToken { span: t.span, kind, modifiers });
    }
    out
}
