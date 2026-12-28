//! The document outline: items, and the named clauses inside checked blocks.

use assay_check::analysis::{Analysis, FileId};
use assay_syntax::ast::*;
use assay_syntax::Span;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SymbolKind {
    Package,
    Struct,
    Enum,
    EnumMember,
    Interface,
    Class,
    Module,
    Field,
    Method,
    Property,
    Constant,
    Event,
    Namespace,
    TypeParameter,
    String,
}

#[derive(Clone, Debug)]
pub struct Symbol {
    pub name: String,
    pub detail: Option<String>,
    pub kind: SymbolKind,
    pub span: Span,
    pub selection: Span,
    pub children: Vec<Symbol>,
}

fn entry_symbols(stmts: &[Stmt]) -> Vec<Symbol> {
    let mut v = Vec::new();
    for s in stmts {
        match s {
            Stmt::Entry(e) => v.push(Symbol {
                name: e.name.text.clone(),
                detail: None,
                kind: SymbolKind::Property,
                span: e.span,
                selection: e.name.span,
                children: Vec::new(),
            }),
            Stmt::Let { name, span, .. } => v.push(Symbol {
                name: format!("let {}", name.text),
                detail: None,
                kind: SymbolKind::Constant,
                span: *span,
                selection: name.span,
                children: Vec::new(),
            }),
            Stmt::Fn(f) => v.push(Symbol {
                name: f.name.text.clone(),
                detail: None,
                kind: SymbolKind::Method,
                span: f.span,
                selection: f.name.span,
                children: Vec::new(),
            }),
            Stmt::Laws(inner) => {
                if let ItemKind::Laws(l) = &inner.kind {
                    v.push(laws_symbol(l, inner.span, inner.kw_span));
                }
            }
            _ => {}
        }
    }
    v
}

fn laws_symbol(l: &Laws, span: Span, kw: Span) -> Symbol {
    let binders: Vec<String> = l.binders.iter().map(|b| b.name().text.clone()).collect();
    Symbol {
        name: format!("laws for {}", binders.join(", ")),
        detail: None,
        kind: SymbolKind::Namespace,
        span,
        selection: kw,
        children: entry_symbols(&l.stmts),
    }
}

pub fn document_symbols(an: &Analysis, file: FileId) -> Vec<Symbol> {
    let f = an.file(file);
    let mut out = Vec::new();
    for item in &f.parse.file.items {
        let sym = |name: String, kind: SymbolKind, sel: Span, children: Vec<Symbol>| Symbol {
            name,
            detail: Some(item.kind.keyword().to_string()),
            kind,
            span: item.span,
            selection: sel,
            children,
        };
        let s = match &item.kind {
            ItemKind::Record { name, fields, .. } => sym(
                name.text.clone(),
                SymbolKind::Struct,
                name.span,
                fields
                    .iter()
                    .map(|f| Symbol {
                        name: f.name.text.clone(),
                        detail: None,
                        kind: SymbolKind::Field,
                        span: f.name.span.to(f.ty.span),
                        selection: f.name.span,
                        children: vec![],
                    })
                    .collect(),
            ),
            ItemKind::Enum { name, variants } => sym(
                name.text.clone(),
                SymbolKind::Enum,
                name.span,
                variants
                    .iter()
                    .map(|v| Symbol {
                        name: v.name.text.clone(),
                        detail: None,
                        kind: SymbolKind::EnumMember,
                        span: v.name.span,
                        selection: v.name.span,
                        children: vec![],
                    })
                    .collect(),
            ),
            ItemKind::Iface { kind, name, members, .. } => sym(
                name.text.clone(),
                match kind {
                    IfaceKind::Component => SymbolKind::Class,
                    _ => SymbolKind::Interface,
                },
                name.span,
                members
                    .iter()
                    .filter_map(|m| match m {
                        Member::Fn(f) => Some(Symbol {
                            name: f.name.text.clone(),
                            detail: None,
                            kind: SymbolKind::Method,
                            span: f.span,
                            selection: f.name.span,
                            children: vec![],
                        }),
                        Member::Param { name, ty, .. } => Some(Symbol {
                            name: name.text.clone(),
                            detail: Some("param".into()),
                            kind: SymbolKind::Field,
                            span: name.span.to(ty.span),
                            selection: name.span,
                            children: vec![],
                        }),
                        _ => None,
                    })
                    .collect(),
            ),
            ItemKind::Store { name, frames, .. } => sym(
                name.text.clone(),
                SymbolKind::Module,
                name.span,
                frames
                    .iter()
                    .map(|fr| Symbol {
                        name: fr.name.text.clone(),
                        detail: Some("frame".into()),
                        kind: SymbolKind::Struct,
                        span: fr.span,
                        selection: fr.name.span,
                        children: vec![],
                    })
                    .collect(),
            ),
            ItemKind::Laws(l) => laws_symbol(l, item.span, item.kw_span),
            ItemKind::Invariants { stmts, .. } => {
                sym("invariants".into(), SymbolKind::Namespace, item.kw_span, entry_symbols(stmts))
            }
            ItemKind::Rules { stmts } => sym("rules".into(), SymbolKind::Namespace, item.kw_span, entry_symbols(stmts)),
            ItemKind::Budgets { stmts } => {
                sym("budgets".into(), SymbolKind::Namespace, item.kw_span, entry_symbols(stmts))
            }
            ItemKind::Formula { target, op, stmts } => sym(
                format!("formula {}.{}", target.text(), op.text),
                SymbolKind::Namespace,
                item.kw_span,
                entry_symbols(stmts),
            ),
            ItemKind::Sketch { title, stmts } => {
                sym(format!("sketch \"{}\"", title.text), SymbolKind::Namespace, item.kw_span, entry_symbols(stmts))
            }
            ItemKind::Open { text } => sym(format!("open: {}", text.text), SymbolKind::String, item.kw_span, vec![]),
            ItemKind::Free { topic, .. } => {
                sym(format!("free: {}", topic.text), SymbolKind::String, item.kw_span, vec![])
            }
            ItemKind::Bind { package, lang, .. } => {
                sym(format!("bind {} = {}", package.text(), lang.text), SymbolKind::Package, item.kw_span, vec![])
            }
            ItemKind::Machine { name, .. } => sym(name.text.clone(), SymbolKind::Event, name.span, vec![]),
            ItemKind::Frame(fr) => sym(fr.name.text.clone(), SymbolKind::Struct, fr.name.span, vec![]),
            ItemKind::Subsystem { name, .. } => sym(name.text.clone(), SymbolKind::Module, name.span, vec![]),
            ItemKind::Type { name, .. } | ItemKind::Unit { name, .. } => {
                sym(name.text.clone(), SymbolKind::TypeParameter, name.span, vec![])
            }
        };
        out.push(s);
    }
    out
}
