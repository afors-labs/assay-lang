//! Hover and go-to-definition: what is the word under the cursor?

use crate::context::{Block, Toks};
use assay_check::analysis::*;
use assay_check::vocab::{self, vocab};
use assay_syntax::ast::*;
use assay_syntax::{Kw, Span, T};

pub struct Target {
    /// The span of the word under the cursor.
    pub span: Span,
    /// What the word is.
    pub role: Role,
    /// Empty when classified without markdown (semantic tokens, references).
    pub markdown: String,
    pub def: Option<(FileId, Span)>,
    /// Set when the word names a package: its definition is every file that declares it.
    pub package: Option<String>,
}

/// What a word is, as far as colouring and search need to know.
#[derive(Clone, Debug, PartialEq)]
pub enum Role {
    Keyword,
    Attribute,
    /// An effect or scope in `effects` or `rules`.
    Effect,
    /// A declared item, by its keyword (`record`, `component`, …).
    Item(&'static str),
    Variant,
    /// A member reached with `.`, by the analysis's kind (`operation`, `column`, …).
    Member(&'static str),
    Local(LocalKind),
    /// A view action's parameter, which is a form field.
    FormField,
    Package,
    Std,
    BuiltinType,
    /// A store kind, binding language or binding entry kind.
    Builtin,
    /// The name of a checked entry.
    Entry,
    /// A path into the code, or a subsystem member not declared in the spec.
    CodePath,
    /// Something the spec doesn't declare.
    Unknown,
}

impl Role {
    fn of(sym: &Sym, an: &Analysis) -> Role {
        match sym {
            Sym::Item(id) => Role::Item(an.item(*id).kind.keyword()),
            Sym::Frame(_) => Role::Item("frame"),
            Sym::Variant { .. } => Role::Variant,
            Sym::CodeUnit { .. } => Role::CodePath,
            Sym::Package(_) => Role::Package,
            Sym::Std(_) => Role::Std,
            Sym::BuiltinType(_) => Role::BuiltinType,
            Sym::Local(l) => Role::Local(l.kind.clone()),
        }
    }
}

pub fn hover(an: &Analysis, file: FileId, offset: usize) -> Option<Target> {
    let mut t = classify(an, file, offset)?;
    // A number's unit, where a checked clause uses it: `rate: f64 @unit(1/year)`.
    if t.markdown.starts_with("```assay\n") {
        if let Some(u) = assay_check::typeck::unit_at(an, file, t.span.end) {
            if let Some(i) = t.markdown[9..].find("\n```").map(|i| i + 9) {
                t.markdown.insert_str(i, &format!(" @unit({u})"));
            }
        }
    }
    Some(t)
}

/// Where the word under the cursor is declared. A package is declared by several files, so
/// this returns every `package` line that names it.
pub fn definition(an: &Analysis, file: FileId, offset: usize) -> Vec<(FileId, Span)> {
    let Some(t) = classify(an, file, offset) else { return Vec::new() };
    if let Some(d) = t.def {
        return vec![d];
    }
    let Some(p) = t.package else { return Vec::new() };
    let mut v: Vec<(FileId, Span)> = an
        .file_ids()
        .into_iter()
        .filter_map(|f| {
            let pkg = an.file(f).parse.file.package.as_ref()?;
            (pkg.text() == p).then_some((f, pkg.span))
        })
        .collect();
    v.sort_by(|a, b| an.file(a.0).path.cmp(&an.file(b.0).path));
    v
}

/// The source of an item, shortened for a hover.
fn item_source(an: &Analysis, id: ItemId) -> String {
    let f = an.file(id.file);
    let item = an.item(id);
    let src = &f.text[item.span.range()];
    let lines: Vec<&str> = src.lines().collect();
    if lines.len() <= 14 {
        src.to_string()
    } else {
        let mut s = lines[..12].join("\n");
        s.push_str("\n    …\n}");
        s
    }
}

fn file_label(an: &Analysis, file: FileId) -> String {
    let p = &an.file(file).path;
    p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
}

/// Where `sym` is declared: what `sym_markdown` returns, without the markdown.
fn sym_def(an: &Analysis, sym: &Sym) -> Option<(FileId, Span)> {
    match sym {
        Sym::Item(id) => an.item(*id).kind.name().map(|n| (id.file, n.span)),
        Sym::Frame(fr) => {
            let file = match fr {
                FrameRef::Item(id) | FrameRef::InStore(id, _) => id.file,
            };
            an.frame(*fr).map(|f| (file, f.name.span))
        }
        Sym::Variant { item, idx } => match &an.item(*item).kind {
            ItemKind::Enum { variants, .. } => Some((item.file, variants[*idx as usize].name.span)),
            _ => None,
        },
        Sym::CodeUnit { item, idx } => match &an.item(*item).kind {
            ItemKind::Subsystem { members, .. } => Some((item.file, members[*idx as usize].span)),
            _ => None,
        },
        Sym::Package(_) | Sym::Std(_) | Sym::BuiltinType(_) => None,
        Sym::Local(l) => Some((l.file, l.def)),
    }
}

pub fn sym_markdown(an: &Analysis, sym: &Sym) -> (String, Option<(FileId, Span)>) {
    match sym {
        Sym::Item(id) => {
            let item = an.item(*id);
            let kw = item.kind.keyword();
            let mut md = format!("```assay\n{}\n```\n", item_source(an, *id));
            if let Some(d) = &item.doc {
                md.push_str(&format!("{d}\n\n"));
            }
            if let Some(k) = vocab().keyword(kw) {
                md.push_str(&format!("*{kw}* — {}", vocab::first_sentence(&k.summary)));
            }
            md.push_str(&format!(
                "\n\nDeclared in `{}` (package `{}`)",
                file_label(an, id.file),
                an.file(id.file).package
            ));
            (md, item.kind.name().map(|n| (id.file, n.span)))
        }
        Sym::Frame(fr) => {
            let frame = an.frame(*fr);
            let (file, store) = match fr {
                FrameRef::Item(id) => (id.file, None),
                FrameRef::InStore(id, _) => (id.file, an.item(*id).kind.name().map(|n| n.text.clone())),
            };
            let Some(frame) = frame else { return (String::new(), None) };
            let src = &an.file(file).text[frame.span.range()];
            let mut md = format!("```assay\n{src}\n```\n");
            if let Some(d) = &frame.doc {
                md.push_str(&format!("{d}\n\n"));
            }
            match store {
                Some(s) => {
                    md.push_str(&format!("*frame* — a table of store `{s}`. Reach it as `{s}.{}`.", frame.name.text))
                }
                None => md.push_str("*frame* — the shape of a table."),
            }
            (md, Some((file, frame.name.span)))
        }
        Sym::Variant { item, idx } => {
            let ItemKind::Enum { name, variants } = &an.item(*item).kind else { return (String::new(), None) };
            let v = &variants[*idx as usize];
            let mut md = format!("```assay\n{}::{}\n```\n*variant* of enum `{}`", name.text, v.name.text, name.text);
            if let Some(d) = &v.doc {
                md.push_str(&format!("\n\n{d}"));
            }
            md.push_str(&format!(
                "\n\nVariants: {}",
                variants.iter().map(|v| format!("`{}`", v.name.text)).collect::<Vec<_>>().join(", ")
            ));
            (md, Some((item.file, v.name.span)))
        }
        Sym::CodeUnit { item, idx } => {
            let ItemKind::Subsystem { name, members } = &an.item(*item).kind else { return (String::new(), None) };
            let m = &members[*idx as usize];
            let md = format!(
                "*not declared*: `{0}` in subsystem `{1}`\n\nDeclare `component {0}`, and import it with `use` if it's in another package.",
                m.text(),
                name.text
            );
            (md, Some((item.file, m.span)))
        }
        Sym::Package(p) => {
            let n = an.package_items(p).len();
            (format!("*package* `{p}`: {n} items"), None)
        }
        Sym::Std(n) => match vocab().std(n) {
            Some(e) => (vocab::entry_markdown(e, &format!("std {}", e.kind)), None),
            None => (format!("std `{n}`"), None),
        },
        Sym::BuiltinType(n) => match vocab().builtin_type(n) {
            Some(e) => (format!("```assay\n{n}\n```\n*built-in type*\n\n{}", e.summary), None),
            None => (format!("*built-in type* `{n}`"), None),
        },
        Sym::Local(l) => (local_markdown(an, l), Some((l.file, l.def))),
    }
}

fn form_field_markdown(an: &Analysis, file: FileId, span: Span) -> Option<String> {
    let id = an.item_at(file, span.start as usize)?;
    let ItemKind::Iface { kind: IfaceKind::View, members, .. } = &an.item(id).kind else { return None };
    let f = members.iter().find_map(|m| match m {
        Member::Fn(f) if f.params.iter().any(|p| p.name.span == span) => Some(f),
        _ => None,
    })?;
    let p = f.params.iter().find(|p| p.name.span == span)?;
    let ctx = assay_check::views::view_context(an, file, id);
    let form = assay_check::views::form(an, file, &ctx, f)?;
    let ty = &an.file(file).text[p.ty.span.range()];
    let mut md = format!("```assay\n{}: {ty}\n```\n", p.name.text);
    for r in &form.rows {
        match &r.source {
            assay_check::views::Source::Field(n, _) if *n == p.name.text => {
                md.push_str(&format!(
                    "*Form field of `{}`*: fills `{}: {}` of `{}`.",
                    form.name, r.input, r.input_ty, form.call
                ));
            }
            assay_check::views::Source::Unused(n, _) if *n == p.name.text => {
                md.push_str(&format!(
                    "*Form field of `{}`*: fills nothing in `{}`, so what's entered is dropped.",
                    form.name, form.call
                ));
            }
            _ => {}
        }
    }
    Some(md)
}

fn local_markdown(an: &Analysis, l: &Local) -> String {
    let what = match l.kind {
        LocalKind::GenBinder => "generated binder: the law runs over generated values of this type (edge cases first)",
        LocalKind::DataBinder => "data binder: the law runs over existing data",
        LocalKind::Let => "`let` binding",
        LocalKind::Quantifier => "quantifier variable: one element of the collection",
        LocalKind::Pattern => "pattern binding: the value matched on the left of `=>`",
        LocalKind::Given => {
            "bound by the entry's `given … is …`: part of the fixed input, in scope for the whole entry"
        }
        LocalKind::Param => "component parameter, in scope inside this `formula`",
        LocalKind::Op => "operation in scope",
    };
    let mut md = format!("```assay\n{}: {}\n```\n*{what}*", l.name, an.display(&l.ty));
    if let Ty::Iface(id) = &l.ty {
        if let ItemKind::Iface { kind: IfaceKind::Interface, name, .. } = &an.item(*id).kind {
            md.push_str(&format!("\n\nIt draws every component that provides `{}`.", name.text));
        }
    }
    md
}

fn member_markdown(an: &Analysis, recv: &Ty, m: &MemberInfo, note: Option<&str>) -> String {
    let mut md = format!("```assay\n{}: {}\n```\n*{}* of `{}`", m.name, an.display(&m.ty), m.kind, an.display(recv));
    if let Some(d) = &m.doc {
        md.push_str(&format!("\n\n{d}"));
    }
    if let Some(n) = note {
        md.push_str(&format!("\n\n{n}"));
    }
    md
}

/// Is token `i` inside an `effects` list, or in a `rules` entry (whose scopes are effects)?
pub fn effect_ctx(toks: &Toks, i: usize, an: &Analysis, file: FileId, offset: usize) -> bool {
    let start = toks.clause_start(i);
    if (start..i).any(|j| toks.kind(j) == T::Kw(Kw::Effects)) {
        return true;
    }
    if let Some(id) = an.item_at(file, offset) {
        if let ItemKind::Rules { .. } = an.item(id).kind {
            return true;
        }
    }
    false
}

fn classify(an: &Analysis, file: FileId, offset: usize) -> Option<Target> {
    let fd = an.file(file);
    let toks = Toks::new(&fd.text, &fd.parse.raw);
    let i = toks.at(offset)?;
    classify_token(an, file, &toks, i, offset, true)
}

/// What token `i` of `file` names, given the file's tokens (so a caller classifying many
/// tokens lexes once). `offset` is the cursor, inside the token. Without `markdown`, the
/// hover text isn't built.
pub(crate) fn classify_token(
    an: &Analysis,
    file: FileId,
    toks: &Toks,
    i: usize,
    offset: usize,
    markdown: bool,
) -> Option<Target> {
    let fd = an.file(file);
    let tok = toks.t[i];
    let text = toks.text(i);
    let span = tok.span;
    let prev = toks.prev(i);
    let prev_k = prev.map(|p| toks.kind(p));
    let target = |md: &dyn Fn() -> String, def: Option<(FileId, Span)>, role: Role| {
        Some(Target { span, role, markdown: if markdown { md() } else { String::new() }, def, package: None })
    };
    let sym_target = |sym: &Sym| {
        let (md, def) = if markdown { sym_markdown(an, sym) } else { (String::new(), sym_def(an, sym)) };
        let package = match sym {
            Sym::Package(p) => Some(p.clone()),
            _ => None,
        };
        Some(Target { span, role: Role::of(sym, an), markdown: md, def, package })
    };

    match tok.kind {
        T::Kw(k) if !matches!(prev_k, Some(T::Dot | T::ColonColon | T::At)) => {
            let role = fd.parse.role_at(span);
            let md = vocab::keyword_markdown(k.as_str(), role)?;
            return target(&|| md.clone(), None, Role::Keyword);
        }
        T::Ident | T::Kw(_) => {}
        _ => return None,
    }

    // A field of a form (a view action's parameter): the input it fills.
    if let Some(md) = form_field_markdown(an, file, span) {
        return target(&|| md.clone(), None, Role::FormField);
    }

    let scope = an.scope_at(file, offset);
    let in_effects = effect_ctx(toks, i, an, file, offset);

    // The lint an `@allow` names.
    if i >= 3
        && prev_k == Some(T::LParen)
        && toks.kind(i - 2) == T::Ident
        && toks.text(i - 2) == "allow"
        && toks.kind(i - 3) == T::At
    {
        if let Some(l) = assay_check::lints::find(text) {
            return target(&|| assay_check::lints::markdown(l), None, Role::Attribute);
        }
    }

    if prev_k == Some(T::At) {
        return match vocab().attribute(text) {
            Some(a) => target(&|| vocab::attribute_markdown(a), None, Role::Attribute),
            None => target(&|| format!("`@{text}` is not a std attribute (§14)"), None, Role::Unknown),
        };
    }

    if prev_k == Some(T::Dot) {
        let dot = prev.unwrap();
        let chain = toks.receiver_span(dot);
        if let Some(cs) = chain {
            let recv_src = &fd.text[cs.range()];
            if in_effects {
                let full = format!("{recv_src}.{text}");
                if let Some(e) = vocab().effect(&full).or_else(|| vocab().scope(&full)) {
                    return target(&|| vocab::entry_markdown(e, "effect"), None, Role::Effect);
                }
            }
            let recv = assay_syntax::parse_expr(&fd.text, cs)?;
            let rty = an.expr_ty(file, &recv, &scope);
            if in_effects {
                if let Ty::Store(_) = rty {
                    let generic = format!("db.{text}");
                    if let Some(e) = vocab().effect(&generic).or_else(|| vocab().scope(&generic)) {
                        return target(
                            &|| vocab::entry_markdown(e, &format!("effect on store `{recv_src}`")),
                            None,
                            Role::Effect,
                        );
                    }
                }
            }
            let ctx = if in_effects { Ctx::Effect } else { Ctx::Expr };
            let ms = an.members(&rty, ctx);
            if let Some(m) = ms.list.iter().find(|m| m.name == text) {
                return target(&|| member_markdown(an, &rty, m, None), m.def, Role::Member(m.kind));
            }
            if ms.open {
                let why = ms.note.unwrap_or_else(|| "its members can't be listed from the spec".into());
                return target(
                    &|| format!("`{text}` on `{}`\n\nNot declared in the spec: {why}.", an.display(&rty)),
                    None,
                    Role::Unknown,
                );
            }
            return target(&|| format!("`{}` has no member `{text}`", an.display(&rty)), None, Role::Unknown);
        }
        // A row field: `.field` inside `C where …`.
        let end = toks.filter_collection_end(dot)?;
        let cs = toks.chain_span(end)?;
        let coll = assay_syntax::parse_expr(&fd.text, cs)?;
        let row = an.filter_row(file, &coll, &scope);
        let ms = an.members(&row, Ctx::Expr);
        let note = format!("Inside `{} where …`, `.{text}` is a field of the current row.", &fd.text[cs.range()]);
        if let Some(m) = ms.list.iter().find(|m| m.name == text) {
            return target(&|| member_markdown(an, &row, m, Some(&note)), m.def, Role::Member(m.kind));
        }
        return target(
            &|| format!("row field `.{text}` of `{}`\n\n{note}", an.display(&row)),
            None,
            Role::Member("field"),
        );
    }

    if prev_k == Some(T::ColonColon) {
        let cs = toks.chain_span(i)?;
        let e = assay_syntax::parse_expr(&fd.text, cs)?;
        if let ExprKind::Path(p) = &e.kind {
            if let Some(sym) = an.resolve_path(file, p) {
                return sym_target(&sym);
            }
            // A path into the code (`plugins::manager`): the nearest spec declaration is the
            // component it starts in.
            if let Some(Sym::Item(c)) = an.resolve_name(file, &p.segs[0].text) {
                if let ItemKind::Iface { kind: IfaceKind::Component, name, .. } = &an.item(c).kind {
                    let md = format!(
                        "*code path* `{}` inside component `{}`\n\nNot declared in the spec: the binding resolves this path in the code.",
                        p.text(),
                        name.text,
                    );
                    return target(&|| md.clone(), Some((c.file, name.span)), Role::CodePath);
                }
            }
        }
        return None;
    }

    if in_effects {
        if let Some(e) = vocab().effect(text).or_else(|| vocab().scope(text)) {
            return target(&|| vocab::entry_markdown(e, "effect"), None, Role::Effect);
        }
    }

    let block = toks.block_of(toks.enclosing_brace(i));
    let start = toks.clause_start(i);
    let next_k = toks.t.get(i + 1).map(|t| t.kind);

    // `store db: postgres`
    if prev_k == Some(T::Colon) && toks.kind(start) == T::Kw(Kw::Store) {
        if let Some(e) = vocab().store_kind.iter().find(|e| e.name == text) {
            return target(&|| format!("*store kind* `{text}`\n\n{}", e.summary), None, Role::Builtin);
        }
    }
    // `bind p = rust("…")` and binding entry kinds.
    if toks.kind(start) == T::Kw(Kw::Bind) && prev_k == Some(T::Eq) {
        if let Some(l) = vocab().bind_lang.iter().find(|l| l.name == text) {
            return target(
                &|| {
                    format!(
                        "*binding language* `{text}`\n\n{}\n\nEntry kinds: {}",
                        l.summary,
                        l.kinds.iter().map(|k| k.name.as_str()).collect::<Vec<_>>().join(", ")
                    )
                },
                None,
                Role::Builtin,
            );
        }
    }
    if block == Block::Bind && prev_k == Some(T::Eq) {
        return target(
            &|| format!("*binding entry kind* `{text}`\n\nDefined by the language's binding document (§13)."),
            None,
            Role::Builtin,
        );
    }
    // Named entries.
    if i == start
        && matches!(next_k, Some(T::Colon | T::Kw(Kw::Given) | T::Kw(Kw::Where)))
        && matches!(block, Block::Checked | Block::Sketch)
    {
        if block == Block::Sketch {
            if let Some(e) = vocab().sketch_entry.iter().find(|e| e.name == text) {
                return target(&|| format!("*sketch entry* `{text}`\n\n{}", e.summary), None, Role::Entry);
            }
        }
        let item = an.item_at(file, offset).map(|id| an.item(id).kind.keyword()).unwrap_or("laws");
        let doc = find_entry_doc(an, file, offset, text);
        let mut md = format!(
            "*checked clause* `{text}` in `{item}`\n\nIts name is its identity in reports, diffs and suppressions. It reports *holds*, *violated*, *vacuous*, *unchecked*, *excepted* or *stale*."
        );
        if let Some(d) = doc {
            md = format!("{d}\n\n{md}");
        }
        return target(&|| format!("{md}{}", generates(an, file, offset, text)), None, Role::Entry);
    }

    if let Some(l) = scope.lookup(text) {
        return target(&|| local_markdown(an, l), Some((l.file, l.def)), Role::Local(l.kind.clone()));
    }
    if let Some(sym) = an.resolve_name(file, text) {
        return sym_target(&sym);
    }
    None
}

/// What the clause at `offset` lowers to (`assay ir`), as a section of its hover. Only a file
/// that checks is lowered.
fn generates(an: &Analysis, file: FileId, offset: usize, name: &str) -> String {
    use assay_check::diagnostics::{diagnostics, Severity};
    if diagnostics(an, file).iter().any(|d| d.severity == Severity::Error) {
        return "\n\n*Generates nothing while the file has errors.*".into();
    }
    let line = an.file(file).human(offset).0;
    let m = assay_ir::lower(an, &[file]);
    let checks: Vec<String> = m
        .checks
        .iter()
        .filter(|c| c.name == name && c.origin.line == line)
        .map(|c| assay_ir::print::check_text(c).trim_end().to_string())
        .collect();
    if checks.is_empty() {
        let why: Vec<&String> = m.notes.iter().filter(|n| n.contains(&format!("`{name}`"))).collect();
        return match why.first() {
            Some(n) => format!("\n\n**Not generated:** {n}"),
            None => String::new(),
        };
    }
    format!("\n\n**Generates** (`assay ir`):\n```\n{}\n```", checks.join("\n\n"))
}

fn find_entry_doc(an: &Analysis, file: FileId, offset: usize, name: &str) -> Option<String> {
    let id = an.item_at(file, offset)?;
    let stmts: &[Stmt] = match &an.item(id).kind {
        ItemKind::Laws(l) => &l.stmts,
        ItemKind::Invariants { stmts, .. } | ItemKind::Rules { stmts } | ItemKind::Budgets { stmts } => stmts,
        ItemKind::Formula { stmts, .. } | ItemKind::Sketch { stmts, .. } => stmts,
        _ => return None,
    };
    stmts.iter().find_map(|s| match s {
        Stmt::Entry(e) if e.name.text == name => e.doc.clone(),
        _ => None,
    })
}
