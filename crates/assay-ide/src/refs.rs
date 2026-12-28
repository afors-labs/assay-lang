//! Find references and rename: every word that names the same declaration as the one under
//! the cursor.
//!
//! A word refers to a declaration when go-to-definition on it would land there, so the two
//! features can't disagree. Only words with the same text are classified, which keeps a
//! search across a workspace cheap. A rename is checked by analysing the renamed files again:
//! if any file would gain an error, a use the search couldn't reach is left behind, and the
//! rename is refused.

use crate::context::Toks;
use crate::hover::{classify_token, definition, Role};
use assay_check::analysis::*;
use assay_check::diagnostics::{diagnostics, Severity};
use assay_syntax::ast::{Field, ItemKind, Member};
use assay_syntax::{Span, T};
use std::collections::BTreeMap;

/// Every reference to what the word at `offset` declares or names, its declaration first.
/// Empty when the word names nothing in the spec (a keyword, a std name, a built-in type).
pub fn references(an: &Analysis, file: FileId, offset: usize) -> Vec<(FileId, Span)> {
    let Ok(def) = target(an, file, offset) else { return Vec::new() };
    let name = &an.file(def.0).text[def.1.range()];
    let mut out = vec![def];
    for f in an.file_ids() {
        let fd = an.file(f);
        if !fd.text.contains(name) {
            continue;
        }
        let toks = Toks::new(&fd.text, &fd.parse.raw);
        for i in 0..toks.t.len() {
            let t = toks.t[i];
            if !matches!(t.kind, T::Ident | T::Kw(_)) || toks.text(i) != name || (f, t.span) == def {
                continue;
            }
            let found = classify_token(an, f, &toks, i, t.span.start as usize, false).and_then(|c| c.def);
            if found == Some(def) {
                out.push((f, t.span));
            }
        }
    }
    out[1..].sort_by(|a, b| (an.file(a.0).path.as_path(), a.1.start).cmp(&(an.file(b.0).path.as_path(), b.1.start)));
    out
}

/// The one declaration the word at `offset` resolves to, or why there isn't one.
fn target(an: &Analysis, file: FileId, offset: usize) -> Result<(FileId, Span), String> {
    let fd = an.file(file);
    let toks = Toks::new(&fd.text, &fd.parse.raw);
    let i = toks.at(offset).filter(|&i| matches!(toks.kind(i), T::Ident | T::Kw(_))).ok_or("nothing to rename here")?;
    let span = toks.t[i].span;
    // An operation's parameters are only named where they're declared: nothing refers to them.
    if matches!(declared(an, file, span), Some(r) if r != Role::Local(LocalKind::Param) || is_component_param(an, file, span))
    {
        return Ok((file, span));
    }
    let defs = definition(an, file, offset);
    match defs.len() {
        0 => Err(format!("`{}` isn't declared in the spec", toks.text(i))),
        1 => Ok(defs[0]),
        n => Err(format!("`{}` is a package, declared in {n} files: rename it in each `package` line", toks.text(i))),
    }
}

/// What `span` declares, when it's the name in a declaration that go-to-definition doesn't
/// see as a use: a record field, an operation, a parameter or a frame's column.
pub(crate) fn declared(an: &Analysis, file: FileId, span: Span) -> Option<Role> {
    let id = an.item_at(file, span.start as usize)?;
    let named = |fields: &[Field]| fields.iter().any(|f| f.name.span == span);
    let role = match &an.item(id).kind {
        ItemKind::Record { fields, .. } if named(fields) => Role::Member("field"),
        ItemKind::Iface { members, .. } => members.iter().find_map(|m| match m {
            Member::Fn(f) if f.name.span == span => Some(Role::Member("operation")),
            Member::Fn(f) if named(&f.params) => Some(Role::Local(LocalKind::Param)),
            Member::Param { name, .. } if name.span == span => Some(Role::Local(LocalKind::Param)),
            _ => None,
        })?,
        ItemKind::Frame(f) if named(&f.fields) => Role::Member("column"),
        ItemKind::Store { frames, .. } if frames.iter().any(|f| named(&f.fields)) => Role::Member("column"),
        _ => return None,
    };
    Some(role)
}

fn is_component_param(an: &Analysis, file: FileId, span: Span) -> bool {
    an.item_at(file, span.start as usize).is_some_and(|id| match &an.item(id).kind {
        ItemKind::Iface { members, .. } => {
            members.iter().any(|m| matches!(m, Member::Param { name, .. } if name.span == span))
        }
        _ => false,
    })
}

/// The span of the word a rename at `offset` would change, or why it can't be renamed.
pub fn prepare_rename(an: &Analysis, file: FileId, offset: usize) -> Result<Span, String> {
    target(an, file, offset)?;
    let fd = an.file(file);
    let toks = Toks::new(&fd.text, &fd.parse.raw);
    Ok(toks.t[toks.at(offset).expect("target found a word")].span)
}

/// The edits that rename what the word at `offset` names to `new_name`, file by file, or why
/// not.
pub fn rename(
    an: &Analysis,
    file: FileId,
    offset: usize,
    new_name: &str,
) -> Result<BTreeMap<FileId, Vec<Span>>, String> {
    prepare_rename(an, file, offset)?;
    let toks: Vec<_> =
        assay_syntax::lexer::lex(new_name).into_iter().filter(|t| !matches!(t.kind, T::Eof | T::Newline)).collect();
    let ok = toks.len() == 1 && toks[0].kind == T::Ident && toks[0].span.range() == (0..new_name.len());
    if !ok {
        return Err(format!(
            "`{new_name}` isn't a name: use letters, digits and `_`, not starting with a digit, and not a keyword"
        ));
    }
    let refs = references(an, file, offset);
    let old = &an.file(refs[0].0).text[refs[0].1.range()];
    if old == new_name {
        return Ok(BTreeMap::new());
    }
    let mut edits: BTreeMap<FileId, Vec<Span>> = BTreeMap::new();
    for (f, span) in refs {
        edits.entry(f).or_default().push(span);
    }
    check(an, &edits, new_name)?;
    Ok(edits)
}

/// Refuses a rename that would give any file an error it didn't have: a clash with another
/// name, or a use the search didn't reach.
fn check(an: &Analysis, edits: &BTreeMap<FileId, Vec<Span>>, new_name: &str) -> Result<(), String> {
    let errors = |an: &Analysis, f: FileId| -> Vec<(&'static str, String)> {
        diagnostics(an, f).into_iter().filter(|d| d.severity == Severity::Error).map(|d| (d.code, d.message)).collect()
    };
    let ids = an.file_ids();
    let mut after = Analysis::new();
    let new_ids = after.set_files(ids.iter().map(|&f| {
        let fd = an.file(f);
        let mut text = fd.text.clone();
        if let Some(spans) = edits.get(&f) {
            let mut spans = spans.clone();
            spans.sort_by_key(|s| std::cmp::Reverse(s.start));
            for s in spans {
                text.replace_range(s.range(), new_name);
            }
        }
        (fd.path.clone(), text)
    }));
    for (&f, &g) in ids.iter().zip(&new_ids) {
        // By count per code: messages name the old name, so they can't be compared.
        let before = errors(an, f);
        let gained = errors(&after, g).into_iter().find(|e| {
            let count = |v: &[(&str, String)]| v.iter().filter(|x| x.0 == e.0).count();
            count(&errors(&after, g)) > count(&before)
        });
        if let Some((code, msg)) = gained {
            let path = an.file(f).path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            return Err(format!("renaming to `{new_name}` would leave an error in {path}: {code} {msg}"));
        }
    }
    Ok(())
}
