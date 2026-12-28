//! Completion: what can be written at the cursor.

use crate::context::{is_word, Block, Toks};
use crate::hover::effect_ctx;
use assay_check::analysis::*;
use assay_check::vocab::{self, vocab};
use assay_syntax::ast::*;
use assay_syntax::{Kw, Span, T};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CKind {
    Keyword,
    Snippet,
    Field,
    Method,
    Variable,
    Function,
    Type,
    Module,
    EnumMember,
    Property,
    Interface,
    Class,
    Struct,
    Enum,
    Value,
    Unit,
    Text,
}

#[derive(Clone, Debug)]
pub struct Completion {
    pub label: String,
    pub kind: CKind,
    pub detail: Option<String>,
    pub doc: Option<String>,
    /// LSP snippet syntax, when the text to insert differs from the label.
    pub snippet: Option<String>,
    /// Lower sorts first.
    pub sort: u8,
}

impl Completion {
    fn new(label: impl Into<String>, kind: CKind) -> Self {
        Completion { label: label.into(), kind, detail: None, doc: None, snippet: None, sort: 5 }
    }
    fn detail(mut self, d: impl Into<String>) -> Self {
        self.detail = Some(d.into());
        self
    }
    fn doc(mut self, d: Option<String>) -> Self {
        self.doc = d;
        self
    }
    fn snippet(mut self, s: impl Into<String>) -> Self {
        self.snippet = Some(s.into());
        self
    }
    fn sort(mut self, s: u8) -> Self {
        self.sort = s;
        self
    }
}

const ITEM_SNIPPETS: &[(&str, &str)] = &[
    ("package", "package ${1:name}"),
    ("use", "use ${1:package}::${2:Item}"),
    ("unit", "unit ${1:Name}"),
    ("type", "type ${1:Name} = ${2:f64} @range(${3:0.0..})"),
    ("record", "record ${1:Name} { ${2:field}: ${3:Type} }"),
    ("enum", "enum ${1:Name} { ${2:A}, ${3:B} }"),
    ("interface", "interface ${1:Name} {\n\tfn ${2:op}(${3:x}: ${4:T}) -> ${5:Result<T, E>}\n}"),
    ("external", "external ${1:Name} {\n\tfn ${2:op}(${3:x}: ${4:T}) -> ${5:Result<T, E>}\n}"),
    ("component", "component ${1:Name} { provides ${2:Interface} }"),
    ("subsystem", "subsystem ${1:Name} { ${2:component} }"),
    ("store", "store ${1:db}: ${2:postgres} {\n\tframe ${3:table} { ${4:id}: id @key }\n}"),
    ("frame", "frame ${1:Name} { ${2:id}: id @key }"),
    ("surface", "surface ${1:name} @public(${2}) {}"),
    ("view", "view ${1:Name} @requires(${2:PERMISSION}) {\n    uses ${3:Api}\n}"),
    ("machine", "machine ${1:State} for ${2:db.table.field} {\n\t${3:A} -> ${4:B}\n}"),
    ("invariants", "invariants {\n\t${1:name}: for ${2:x} in ${3:db.table}: ${0}\n}"),
    ("laws", "laws for ${1:x}: ${2:T} {\n\t${3:name}: ${0}\n}"),
    ("formula", "formula ${1:Component}.${2:op} {\n\t${3:name}: ${0}\n}"),
    ("rules", "rules {\n\t${1:name}: ${0}\n}"),
    ("budgets", "budgets {\n\t${1:name}: latency(${2:Op}, p99, load: ${3:50}[req/s]) <= ${4:300}[ms]\n}"),
    ("sketch", "sketch \"${1:title}\" {\n\tgoal: \"${2}\"\n}"),
    ("open", "open \"${1:question}\""),
    ("free", "free \"${1:topic}\" {\n\t\"${2:bound}\"\n}"),
    ("bind", "bind ${1:package} = ${2:rust}(\"${3:path}\") {\n\t${4:Name} = ${5:type}(\"${6}\")\n}"),
];

const MEMBER_SNIPPETS: &[(&str, &str)] = &[
    ("fn", "fn ${1:name}(${2:x}: ${3:T}) -> ${4:T}"),
    ("async", "async fn ${1:name}(${2:x}: ${3:T}) -> ${4:T}"),
    ("effects", "effects ${1:none}"),
    ("provides", "provides ${1:Interface}"),
    ("uses", "uses ${1:X}"),
    ("param", "param ${1:name}: ${2:u32} @range(${3:1..})"),
];

fn keyword_doc(word: &str) -> Option<String> {
    vocab::keyword_markdown(word, None)
}

fn kw_item(word: &str, snippet: &str, sort: u8) -> Completion {
    Completion::new(word, CKind::Keyword)
        .snippet(snippet)
        .doc(keyword_doc(word))
        .detail(vocab().keyword(word).map(|k| vocab::first_sentence(&k.summary).to_string()).unwrap_or_default())
        .sort(sort)
}

/// `converges(param, order: p, over: […][, tol: t])` → `converges(${1:param}, order: ${2:p}, over: ${3:[…]})`.
pub fn snippet_from_signature(sig: &str) -> Option<String> {
    let first = sig.split("  ").next()?.trim();
    let open = first.find('(')?;
    let name = &first[..open];
    let mut body = first[open + 1..].trim_end_matches(')').to_string();
    if let Some(i) = body.find("[,") {
        body.truncate(i);
    }
    let mut parts = Vec::new();
    let mut depth = 0;
    let mut cur = String::new();
    for ch in body.chars() {
        match ch {
            '[' | '(' | '{' => depth += 1,
            ']' | ')' | '}' => depth -= 1,
            ',' if depth == 0 => {
                parts.push(cur.trim().to_string());
                cur.clear();
                continue;
            }
            _ => {}
        }
        cur.push(ch);
    }
    if !cur.trim().is_empty() {
        parts.push(cur.trim().to_string());
    }
    let mut out = Vec::new();
    for (i, p) in parts.iter().enumerate() {
        let p = p.split(" | ").next().unwrap_or(p).replace('$', "").replace('}', "\\}");
        match p.split_once(": ") {
            Some((k, v)) => out.push(format!("{k}: ${{{}:{v}}}", i + 1)),
            None => out.push(format!("${{{}:{p}}}", i + 1)),
        }
    }
    Some(format!("{name}({})", out.join(", ")))
}

fn item_kind(k: &ItemKind) -> CKind {
    match k {
        ItemKind::Record { .. } | ItemKind::Frame(_) => CKind::Struct,
        ItemKind::Enum { .. } | ItemKind::Machine { .. } => CKind::Enum,
        ItemKind::Iface { kind: IfaceKind::Component, .. } => CKind::Class,
        ItemKind::Iface { .. } => CKind::Interface,
        ItemKind::Store { .. } | ItemKind::Subsystem { .. } => CKind::Module,
        ItemKind::Type { .. } => CKind::Type,
        ItemKind::Unit { .. } => CKind::Unit,
        _ => CKind::Value,
    }
}

fn member_kind(kind: &str) -> CKind {
    match kind {
        "operation" => CKind::Method,
        "table" => CKind::Struct,
        "variant" => CKind::EnumMember,
        "package" => CKind::Module,
        "effect" => CKind::Keyword,
        _ => CKind::Field,
    }
}

pub fn complete(an: &Analysis, file: FileId, offset: usize) -> Vec<Completion> {
    let fd = an.file(file);
    // Nothing inside strings and comments.
    let raw = &fd.parse.raw;
    let i = raw.partition_point(|t| (t.span.end as usize) < offset);
    for t in &raw[i..] {
        if (t.span.start as usize) >= offset {
            break;
        }
        let inside = offset < (t.span.end as usize);
        let in_comment = matches!(t.kind, T::Comment | T::DocComment) && offset <= (t.span.end as usize);
        if (inside && matches!(t.kind, T::Str | T::Error)) || in_comment {
            return Vec::new();
        }
    }
    let toks = Toks::new(&fd.text, &fd.parse.raw);
    // The anchor is the token before the word being typed.
    let mut anchor = toks.before(offset);
    if let Some(a) = anchor {
        if is_word(toks.kind(a)) && toks.t[a].span.end as usize == offset {
            anchor = a.checked_sub(1);
        }
    }
    let mut out = match anchor.map(|a| toks.kind(a)) {
        Some(T::Dot) => dot_completions(an, file, &toks, anchor.unwrap(), offset),
        Some(T::ColonColon) => path_completions(an, file, &toks, anchor.unwrap()),
        Some(T::At) => attribute_completions(&toks, anchor.unwrap()),
        _ => positional(an, file, &toks, anchor, offset),
    };
    out.sort_by(|a, b| a.sort.cmp(&b.sort).then(a.label.cmp(&b.label)));
    out.dedup_by(|a, b| a.label == b.label && a.kind == b.kind);
    out
}

/// Quantifier variables of the clause being typed, which the parser may not have seen.
fn clause_locals(an: &Analysis, file: FileId, toks: &Toks, upto: usize, sc: &mut Scope) {
    let start = toks.clause_start(upto);
    let mut j = start;
    while j + 3 <= upto {
        if toks.kind(j) == T::Kw(Kw::For) && toks.kind(j + 1) == T::Ident && toks.kind(j + 2) == T::Kw(Kw::In) {
            let name = toks.text(j + 1).to_string();
            if sc.lookup(&name).is_none() {
                // The collection runs to the next `where` or `:` at this depth.
                let mut k = j + 3;
                let mut depth = 0;
                while k < upto {
                    match toks.kind(k) {
                        T::LParen | T::LBracket => depth += 1,
                        T::RParen | T::RBracket => depth -= 1,
                        T::Kw(Kw::Where) | T::Colon if depth == 0 => break,
                        _ => {}
                    }
                    k += 1;
                }
                if k > j + 3 {
                    let span = toks.t[j + 3].span.to(toks.t[k - 1].span);
                    if let Some(e) = assay_syntax::parse_expr(toks.src, span) {
                        let t = an.elem(&an.expr_ty(file, &e, sc));
                        sc.locals.push(Local {
                            name,
                            ty: t,
                            kind: LocalKind::Quantifier,
                            def: toks.t[j + 1].span,
                            file,
                        });
                    }
                }
            }
        }
        j += 1;
    }
}

fn member_completions(an: &Analysis, recv: &Ty, ctx: Ctx) -> Vec<Completion> {
    let ms = an.members(recv, ctx);
    let mut out: Vec<Completion> = ms
        .list
        .iter()
        .map(|m| {
            let mut c = Completion::new(&m.name, member_kind(m.kind))
                .detail(format!("{}: {}", m.kind, an.display(&m.ty)))
                .doc(m.doc.clone())
                .sort(1);
            if m.kind == "operation" {
                if let Ty::Op { owner, name } = &m.ty {
                    if let Some((_, f)) = an.find_op(*owner, name) {
                        let params: Vec<String> = f
                            .params
                            .iter()
                            .enumerate()
                            .map(|(i, p)| format!("${{{}:{}}}", i + 1, p.name.text))
                            .collect();
                        c = c.snippet(format!("{}({})", m.name, params.join(", "))).detail(signature(an, *owner, f));
                    }
                }
            }
            c
        })
        .collect();
    if ms.open {
        let note = ms.note.unwrap_or_else(|| "more members come from the code".into());
        out.push(
            Completion::new("…", CKind::Text)
                .detail("more members are extracted from code".to_string())
                .doc(Some(format!("Not every member is declared in the spec: {note}.")))
                .snippet("")
                .sort(9),
        );
    }
    out
}

pub fn signature(an: &Analysis, owner: ItemId, f: &FnSig) -> String {
    let src = &an.file(owner.file).text[f.span.range()];
    src.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn dot_completions(an: &Analysis, file: FileId, toks: &Toks, dot: usize, offset: usize) -> Vec<Completion> {
    let mut sc = an.scope_at(file, offset);
    clause_locals(an, file, toks, dot, &mut sc);
    let in_effects = effect_ctx(toks, dot, an, file, offset);
    let ctx = if in_effects { Ctx::Effect } else { Ctx::Expr };
    if let Some(cs) = toks.receiver_span(dot) {
        let recv_src = &toks.src[cs.range()];
        let rty = assay_syntax::parse_expr(toks.src, cs).map(|e| an.expr_ty(file, &e, &sc)).unwrap_or(Ty::Unknown);
        let mut out = Vec::new();
        // Effect names like `fs.read` and scopes like `db.transaction`.
        if in_effects || rty == Ty::Unknown {
            let prefix = format!("{recv_src}.");
            for e in vocab().effect.iter().chain(vocab().scope.iter()) {
                if let Some(rest) = e.name.strip_prefix(&prefix) {
                    out.push(
                        Completion::new(rest, CKind::Keyword)
                            .detail("effect")
                            .doc(Some(vocab::entry_markdown(e, "effect")))
                            .sort(0),
                    );
                }
            }
            if !out.is_empty() {
                return out;
            }
        }
        out.extend(member_completions(an, &rty, ctx));
        if in_effects {
            if let Ty::Store(_) = rty {
                for c in out.iter_mut() {
                    if c.label == "write" {
                        *c = c.clone().snippet("write(${1:table})");
                    }
                }
            }
        }
        return out;
    }
    // `.field` inside a filter.
    let Some(end) = toks.filter_collection_end(dot) else { return Vec::new() };
    let Some(cs) = toks.chain_span(end) else { return Vec::new() };
    let Some(coll) = assay_syntax::parse_expr(toks.src, cs) else { return Vec::new() };
    let row = an.filter_row(file, &coll, &sc);
    let mut out = member_completions(an, &row, Ctx::Expr);
    for c in out.iter_mut() {
        if c.kind != CKind::Text {
            c.detail =
                Some(format!("row field of {} — {}", &toks.src[cs.range()], c.detail.clone().unwrap_or_default()));
        }
    }
    out
}

fn path_completions(an: &Analysis, file: FileId, toks: &Toks, cc: usize) -> Vec<Completion> {
    if cc == 0 {
        return Vec::new();
    }
    let Some(cs) = toks.chain_span(cc - 1) else { return Vec::new() };
    let segs: Vec<&str> = toks.src[cs.range()].split("::").map(|s| s.trim()).collect();
    let ty = match an.resolve_segs(file, &segs) {
        Some(Sym::Item(id)) => match an.item(id).kind {
            ItemKind::Enum { .. } => Ty::EnumType(id),
            _ => return Vec::new(),
        },
        Some(Sym::Package(p)) => Ty::Package(p),
        _ => {
            let p = segs.join("::");
            if an.packages().any(|k| k.starts_with(&format!("{p}::")) || *k == p) {
                Ty::Package(p)
            } else {
                return Vec::new();
            }
        }
    };
    member_completions(an, &ty, Ctx::Expr)
}

/// Attribute names after `@`. An attribute describes what it follows: an item's or frame's
/// name, a `fn`'s signature, or a type.
fn attribute_completions(toks: &Toks, at: usize) -> Vec<Completion> {
    let prev = toks.prev(at).map(|p| toks.kind(p));
    let start = toks.kind(toks.clause_start(at));
    let want: &[&str] = match start {
        // Right after the name, or after other attributes of the header.
        T::Kw(Kw::Interface | Kw::External | Kw::Component | Kw::View | Kw::Surface)
            if !matches!(prev, Some(T::Colon)) =>
        {
            &["interface", "component", "view", "surface"]
        }
        T::Kw(Kw::Frame) => &["frame"],
        T::Kw(Kw::Fn | Kw::Async) => &["fn"],
        _ => &["type", "field"],
    };
    vocab()
        .attribute
        .iter()
        .map(|a| {
            let fits = a.on.iter().any(|o| want.contains(&o.as_str()));
            let mut c = Completion::new(&a.name, CKind::Property)
                .detail(format!("attribute on {}", a.on.join(", ")))
                .doc(Some(vocab::attribute_markdown(a)))
                .sort(if fits { 0 } else { 3 });
            if let Some(sig) = &a.signature {
                if let Some(s) = snippet_from_signature(sig.trim_start_matches('@')) {
                    c = c.snippet(s);
                }
            }
            c
        })
        .collect()
}

fn type_completions(an: &Analysis, file: FileId) -> Vec<Completion> {
    let mut out = Vec::new();
    for e in &vocab().types {
        let mut c = Completion::new(&e.name, CKind::Type).detail("built-in type").doc(Some(e.summary.clone())).sort(2);
        if e.generic == 1 {
            c = c.snippet(format!("{}<${{1:T}}>", e.name));
        } else if e.generic == 2 {
            c = c.snippet(format!("{}<${{1:K}}, ${{2:V}}>", e.name));
        }
        out.push(c);
    }
    for id in an.visible_items(file) {
        let item = an.item(id);
        if let Some(n) = item.kind.name() {
            if matches!(
                item.kind,
                ItemKind::Record { .. }
                    | ItemKind::Enum { .. }
                    | ItemKind::Type { .. }
                    | ItemKind::Frame(_)
                    | ItemKind::Iface { .. }
            ) {
                out.push(
                    Completion::new(&n.text, item_kind(&item.kind))
                        .detail(item.kind.keyword())
                        .doc(item.doc.clone())
                        .sort(1),
                );
            }
        }
    }
    out
}

fn value_completions(an: &Analysis, file: FileId, sc: &Scope, item: Option<&ItemKind>) -> Vec<Completion> {
    let mut out = Vec::new();
    for l in &sc.locals {
        out.push(Completion::new(&l.name, CKind::Variable).detail(an.display(&l.ty)).sort(0));
    }
    for id in an.visible_items(file) {
        let it = an.item(id);
        let Some(n) = it.kind.name() else { continue };
        if matches!(it.kind, ItemKind::Machine { .. } | ItemKind::Unit { .. }) {
            continue;
        }
        out.push(Completion::new(&n.text, item_kind(&it.kind)).detail(it.kind.keyword()).doc(it.doc.clone()).sort(2));
        if let ItemKind::Enum { variants, .. } = &it.kind {
            for v in variants {
                out.push(
                    Completion::new(&v.name.text, CKind::EnumMember)
                        .detail(format!("variant of {}", n.text))
                        .doc(v.doc.clone())
                        .sort(4),
                );
            }
        }
    }
    let preferred: &[&str] = match item {
        Some(ItemKind::Rules { .. }) => &["rule"],
        Some(ItemKind::Budgets { .. }) => &["budget"],
        Some(ItemKind::Formula { .. }) => &["formula check", "law form"],
        Some(ItemKind::Laws(_)) => &["law form", "stateful", "aggregate"],
        Some(ItemKind::Invariants { .. }) => &["aggregate", "stateful"],
        Some(ItemKind::Sketch { .. }) => &["sketch", "aggregate"],
        _ => &[],
    };
    for e in &vocab().std {
        let pref = preferred.contains(&e.kind.as_str());
        let mut c = Completion::new(&e.name, CKind::Function)
            .detail(format!("std {}", e.kind))
            .doc(Some(vocab::entry_markdown(e, &format!("std {}", e.kind))))
            .sort(if pref { 1 } else { 6 });
        if let Some(sig) = &e.signature {
            if let Some(s) = snippet_from_signature(sig) {
                c = c.snippet(s);
            }
        } else {
            c.kind = CKind::Value;
        }
        out.push(c);
    }
    for w in ["for", "in", "is", "then", "where", "with", "true", "false"] {
        out.push(Completion::new(w, CKind::Keyword).doc(keyword_doc(w)).sort(7));
    }
    out
}

/// The last keyword in the clause before token `a`, at paren depth 0.
fn last_clause_kw(toks: &Toks, start: usize, a: usize) -> Option<Kw> {
    let mut j = a + 1;
    let mut depth = 0;
    while j > start {
        j -= 1;
        match toks.kind(j) {
            T::RParen | T::RBracket => depth += 1,
            T::LParen | T::LBracket => depth -= 1,
            T::Kw(k) if depth == 0 => return Some(k),
            _ => {}
        }
    }
    None
}

fn positional(an: &Analysis, file: FileId, toks: &Toks, anchor: Option<usize>, offset: usize) -> Vec<Completion> {
    let item = an.item_at(file, offset).map(|id| &an.item(id).kind);
    let Some(a) = anchor else {
        return ITEM_SNIPPETS.iter().map(|(w, s)| kw_item(w, s, 0)).collect();
    };
    let start = toks.clause_start(a);
    // Nothing but line breaks and braces since the clause began: a new statement.
    let line_start = start == a + 1 || (start..=a).all(|j| matches!(toks.kind(j), T::Newline | T::LBrace | T::RBrace));
    let brace = toks.enclosing_brace(a);
    let block = toks.block_of(brace);
    let mut sc = an.scope_at(file, offset);
    clause_locals(an, file, toks, a, &mut sc);

    if line_start {
        return statement_completions(an, file, toks, block, brace, item, &sc);
    }

    let ak = toks.kind(a);
    let sk = toks.kind(start);
    let last_kw = last_clause_kw(toks, start, a);

    // Attribute arguments: `@concurrency(…)`.
    if matches!(ak, T::LParen | T::Comma) {
        if let Some(p) = toks.enclosing_paren(a) {
            if p >= 2 && toks.kind(p - 1) == T::Ident && toks.kind(p - 2) == T::At {
                // `@allow(` takes a lint's name, then its reason.
                if toks.text(p - 1) == "allow" {
                    if ak == T::LParen {
                        return assay_check::lints::LINTS
                            .iter()
                            .map(|l| {
                                Completion::new(l.name, CKind::Value)
                                    .detail(format!("{} · {}", l.code, l.category.name()))
                                    .doc(Some(assay_check::lints::markdown(l)))
                                    .sort(0)
                            })
                            .collect();
                    }
                    return vec![Completion::new("because:", CKind::Property).snippet("because: \"${1}\"").sort(0)];
                }
                if let Some(attr) = vocab().attribute(toks.text(p - 1)) {
                    let mut out: Vec<Completion> = attr
                        .values
                        .iter()
                        .map(|v| Completion::new(v, CKind::Value).detail(format!("@{}", attr.name)).sort(0))
                        .collect();
                    out.extend(attr.named.iter().map(|n| {
                        Completion::new(format!("{n}:"), CKind::Property).snippet(format!("{n}: ${{1}}")).sort(1)
                    }));
                    return out;
                }
            }
        }
    }
    // Effects.
    if ak == T::Kw(Kw::Effects) || (ak == T::Comma && last_kw == Some(Kw::Effects) && toks.enclosing_paren(a).is_none())
    {
        let mut out = Vec::new();
        if ak == T::Kw(Kw::Effects) {
            out.push(Completion::new("none", CKind::Keyword).doc(keyword_doc("none")).sort(0));
        }
        let stores: Vec<String> = an
            .visible_items(file)
            .into_iter()
            .filter_map(|id| match &an.item(id).kind {
                ItemKind::Store { name, .. } => Some(name.text.clone()),
                _ => None,
            })
            .collect();
        for e in &vocab().effect {
            if let Some(rest) = e.name.strip_prefix("db.") {
                for s in &stores {
                    let snip = if rest == "write" { format!("{s}.write(${{1:table}})") } else { format!("{s}.{rest}") };
                    out.push(
                        Completion::new(format!("{s}.{rest}"), CKind::Keyword)
                            .snippet(snip)
                            .detail("effect")
                            .doc(Some(vocab::entry_markdown(e, "effect")))
                            .sort(1),
                    );
                }
                continue;
            }
            out.push(
                Completion::new(&e.name, CKind::Keyword)
                    .detail("effect")
                    .doc(Some(vocab::entry_markdown(e, "effect")))
                    .sort(1),
            );
        }
        return out;
    }
    // Tolerances and fault environments.
    if ak == T::Kw(Kw::Tol) || (ak == T::Comma && last_kw == Some(Kw::Tol)) {
        return ["rel", "abs", "ulps", "exact"]
            .iter()
            .filter_map(|n| vocab().std(n))
            .map(|e| {
                let mut c = Completion::new(&e.name, CKind::Function)
                    .detail("tolerance")
                    .doc(Some(vocab::entry_markdown(e, "tolerance")))
                    .sort(0);
                if let Some(s) = e.signature.as_deref().and_then(snippet_from_signature) {
                    c = c.snippet(s);
                }
                c
            })
            .collect();
    }
    if ak == T::Kw(Kw::Under) || (ak == T::Comma && last_kw == Some(Kw::Under)) {
        return vec![
            Completion::new("faults", CKind::Function)
                .snippet("faults(${1:External})")
                .doc(vocab().std("faults").map(|e| vocab::entry_markdown(e, "stateful")))
                .sort(0),
            Completion::new("crash", CKind::Value)
                .doc(vocab().std("crash").map(|e| vocab::entry_markdown(e, "stateful")))
                .sort(0),
        ];
    }
    // `provides` and `uses`.
    if matches!(last_kw, Some(Kw::Provides | Kw::Uses)) && matches!(ak, T::Kw(_) | T::Comma) {
        let provides = last_kw == Some(Kw::Provides);
        return an
            .visible_items(file)
            .into_iter()
            .filter_map(|id| {
                let it = an.item(id);
                let ok = match &it.kind {
                    ItemKind::Iface { kind: IfaceKind::Interface, .. } => true,
                    ItemKind::Iface { kind: IfaceKind::External | IfaceKind::Component, .. }
                    | ItemKind::Store { .. } => !provides,
                    _ => false,
                };
                let n = it.kind.name()?;
                ok.then(|| {
                    Completion::new(&n.text, item_kind(&it.kind)).detail(it.kind.keyword()).doc(it.doc.clone()).sort(0)
                })
            })
            .collect();
    }
    // `store db: postgres`.
    if sk == T::Kw(Kw::Store) && ak == T::Colon {
        return vocab()
            .store_kind
            .iter()
            .map(|e| Completion::new(&e.name, CKind::Value).doc(Some(e.summary.clone())).sort(0))
            .collect();
    }
    // `bind p = rust("…")` and entry kinds.
    if sk == T::Kw(Kw::Bind) && ak == T::Eq {
        return vocab()
            .bind_lang
            .iter()
            .map(|l| {
                Completion::new(&l.name, CKind::Function)
                    .snippet(format!("{}(\"${{1:path}}\")", l.name))
                    .doc(Some(l.summary.clone()))
                    .sort(0)
            })
            .collect();
    }
    if block == Block::Bind && ak == T::Eq {
        let lang = brace.and_then(|b| {
            let s = toks.clause_start(b.saturating_sub(1));
            (s..b).find(|j| toks.kind(*j) == T::Eq).map(|j| toks.text(j + 1).to_string())
        });
        let kinds = vocab()
            .bind_lang
            .iter()
            .find(|l| Some(&l.name) == lang.as_ref())
            .map(|l| l.kinds.as_slice())
            .unwrap_or_default();
        return kinds
            .iter()
            .map(|k| {
                let snippet = if k.arg == "none" { k.name.clone() } else { format!("{}(\"${{1}}\")", k.name) };
                Completion::new(&k.name, CKind::Function).snippet(snippet).doc(Some(k.summary.clone())).sort(0)
            })
            .collect();
    }
    // Types.
    if ak == T::Arrow
        || (ak == T::Colon && is_type_colon(toks, a, start, block))
        || (ak == T::Lt && a > 0 && toks.kind(a - 1) == T::Ident)
    {
        return type_completions(an, file);
    }
    // `except { … }`: components.
    if block == Block::Except || ak == T::Kw(Kw::Except) {
        return an
            .visible_items(file)
            .into_iter()
            .filter_map(|id| match &an.item(id).kind {
                ItemKind::Iface { kind: IfaceKind::Component, name, .. } => {
                    Some(Completion::new(&name.text, CKind::Class).sort(0))
                }
                _ => None,
            })
            .collect();
    }
    // A laws head: modifiers once the binders are written.
    if sk == T::Kw(Kw::Laws) && is_word(ak) && brace.is_none_or(|b| b < start) {
        let mut out = value_completions(an, file, &sc, item);
        for w in ["where", "given", "under", "tol"] {
            out.push(Completion::new(w, CKind::Keyword).doc(keyword_doc(w)).sort(0));
        }
        return out;
    }
    // Record fields: `Name { … }` or `x with { … }`.
    if block == Block::RecordInit && matches!(ak, T::LBrace | T::Comma) {
        if let Some(fields) = record_init_fields(an, file, toks, brace.unwrap(), &sc) {
            return fields;
        }
    }
    let mut out = value_completions(an, file, &sc, item);
    // After a complete entry body: its qualifiers, in their order (§8.1).
    if matches!(block, Block::Checked) && matches!(ak, T::Ident | T::RParen | T::Number | T::NumberUnit | T::RBracket) {
        // `under` only on a law's entry (§8.4).
        let laws = brace.is_some_and(|b| toks.kind(toks.clause_start(b.saturating_sub(1))) == T::Kw(Kw::Laws));
        for w in ["given", "where", "under", "tol", "except", "because"] {
            if w == "under" && !laws {
                continue;
            }
            out.push(Completion::new(w, CKind::Keyword).doc(keyword_doc(w)).sort(6));
        }
    }
    out
}

fn is_type_colon(toks: &Toks, colon: usize, start: usize, block: Block) -> bool {
    if matches!(block, Block::Record | Block::Frame | Block::Enum | Block::Store) {
        return true;
    }
    if let Some(p) = toks.enclosing_paren(colon) {
        if p >= 2 && toks.kind(p - 1) == T::Ident && toks.kind(p - 2) == T::Kw(Kw::Fn) {
            return true;
        }
    }
    match toks.kind(start) {
        T::Kw(Kw::Param) => true,
        T::Kw(Kw::Let) => colon == start + 2,
        T::Kw(Kw::Laws) => colon >= 2 && matches!(toks.kind(colon - 2), T::Kw(Kw::For) | T::Comma),
        _ => false,
    }
}

fn record_init_fields(an: &Analysis, file: FileId, toks: &Toks, brace: usize, sc: &Scope) -> Option<Vec<Completion>> {
    let p = toks.prev(brace)?;
    let ty = if toks.kind(p) == T::Kw(Kw::With) {
        let cs = toks.chain_span(toks.prev(p)?)?;
        an.expr_ty(file, &assay_syntax::parse_expr(toks.src, cs)?, sc)
    } else if toks.kind(p) == T::Ident {
        an.name_ty(file, toks.text(p), sc)
    } else {
        return None;
    };
    let ms = an.members(&ty, Ctx::Expr);
    if ms.list.is_empty() {
        return None;
    }
    Some(
        ms.list
            .iter()
            .map(|m| {
                Completion::new(&m.name, CKind::Field)
                    .snippet(format!("{}: ${{1}}", m.name))
                    .detail(an.display(&m.ty))
                    .doc(m.doc.clone())
                    .sort(0)
            })
            .collect(),
    )
}

fn statement_completions(
    an: &Analysis,
    file: FileId,
    toks: &Toks,
    block: Block,
    brace: Option<usize>,
    item: Option<&ItemKind>,
    sc: &Scope,
) -> Vec<Completion> {
    let entry = |label: &str, snippet: &str, doc: &str| {
        Completion::new(label, CKind::Snippet).snippet(snippet).doc(Some(doc.to_string())).sort(1)
    };
    match block {
        Block::Top => ITEM_SNIPPETS.iter().map(|(w, s)| kw_item(w, s, 0)).collect(),
        Block::Iface => MEMBER_SNIPPETS.iter().map(|(w, s)| kw_item(w, s, 0)).collect(),
        Block::Store => vec![kw_item("frame", "frame ${1:table} { ${2:id}: id @key }", 0)],
        Block::Frame => {
            vec![Completion::new("..", CKind::Keyword).snippet("..").detail("more columns may exist (a draft)").sort(1)]
        }
        Block::FnAttrs => vec![kw_item("effects", "effects ${1:none}", 0)],
        Block::Sketch => {
            let mut v = vec![
                entry("goal", "goal: \"${1}\"", "What the prototype is for."),
                entry("skip", "skip: [\"${1}\"]", "What it deliberately leaves out."),
                entry(
                    "measure",
                    "${1:name}: measure(\"${2:cmd}\") >= ${3:0.8}",
                    "A cheap check: run a command and compare the number it prints.",
                ),
                entry("name: …", "${1:name}: ${0}", "A named example or check."),
            ];
            for (w, s) in [
                ("fn", MEMBER_SNIPPETS[0].1),
                ("effects", "effects ${1:none}"),
                ("open", "open \"${1:question}\""),
                ("let", "let ${1:x} = ${0}"),
            ] {
                v.push(kw_item(w, s, 0));
            }
            v.push(kw_item("laws", "laws for ${1:x}: ${2:T} {\n\t${3:name}: ${0}\n}", 0));
            v
        }
        Block::Checked => {
            let mut v =
                vec![entry("name: …", "${1:name}: ${0}", "A named clause: `name [given …] [where …]: expression`.")];
            match item {
                Some(ItemKind::Rules { .. }) => {
                    for e in vocab().std.iter().filter(|e| e.kind == "rule") {
                        if let Some(s) = e.signature.as_deref().and_then(snippet_from_signature) {
                            let s = renumber(&s, 1);
                            v.push(
                                Completion::new(format!("…: {}", e.name), CKind::Snippet)
                                    .snippet(format!("${{1:name}}: {s}"))
                                    .detail(format!("rule — {}", vocab::first_sentence(&e.summary)))
                                    .doc(Some(vocab::entry_markdown(e, "std rule")))
                                    .sort(0),
                            );
                        }
                    }
                }
                Some(ItemKind::Formula { .. }) => {
                    for n in ["reference", "converges"] {
                        if let Some(e) = vocab().std(n) {
                            let s = renumber(
                                &snippet_from_signature(e.signature.as_deref().unwrap_or(n)).unwrap_or_default(),
                                1,
                            );
                            v.push(
                                Completion::new(format!("…: {n}"), CKind::Snippet)
                                    .snippet(format!("${{1:name}}: {s}"))
                                    .doc(Some(vocab::entry_markdown(e, "formula check")))
                                    .sort(0),
                            );
                        }
                    }
                }
                Some(ItemKind::Invariants { .. }) => {
                    v.push(entry(
                        "…: for x in …",
                        "${1:name}: for ${2:x} in ${3:db.table}: ${0}",
                        "Holds for every row, after every step.",
                    ));
                    v.push(entry(
                        "…: eventually(…)",
                        "${1:name}: eventually(${0})",
                        "Holds once background work has run.",
                    ));
                }
                Some(ItemKind::Budgets { .. }) => {
                    v.push(entry(
                        "…: latency",
                        "${1:name}: latency(${2:Op}, ${3:p99}, load: ${4:50}[req/s]) <= ${5:300}[ms]",
                        "A latency budget.",
                    ));
                }
                _ => {
                    v.push(kw_item("let", "let ${1:x} = ${0}", 0));
                    v.push(entry(
                        "… given …: …",
                        "${1:name} given ${2:x} = ${3:v}: ${0}",
                        "An entry with an input fixed.",
                    ));
                    v.push(entry(
                        "… where …: …",
                        "${1:name} where ${2:cond}: ${0}",
                        "An entry tested only where the condition holds.",
                    ));
                }
            }
            v
        }
        Block::Bind => an
            .visible_items(file)
            .into_iter()
            .filter_map(|id| {
                let it = an.item(id);
                let n = it.kind.name()?;
                matches!(
                    it.kind,
                    ItemKind::Iface { .. } | ItemKind::Record { .. } | ItemKind::Enum { .. } | ItemKind::Store { .. }
                )
                .then(|| {
                    Completion::new(&n.text, item_kind(&it.kind))
                        .snippet(format!("{} = ${{1:type}}(\"${{2}}\")", n.text))
                        .detail(it.kind.keyword())
                        .sort(0)
                })
            })
            .collect(),
        Block::RecordInit => record_init_fields(an, file, toks, brace.unwrap(), sc).unwrap_or_default(),
        Block::Except => value_completions(an, file, sc, item),
        Block::Machine => match item {
            Some(ItemKind::Machine { name, .. }) => match an.resolve_name(file, &name.text) {
                Some(Sym::Item(id)) => match &an.item(id).kind {
                    ItemKind::Enum { variants, .. } => {
                        variants.iter().map(|v| Completion::new(&v.name.text, CKind::EnumMember).sort(0)).collect()
                    }
                    _ => Vec::new(),
                },
                _ => Vec::new(),
            },
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

/// Shifts `${n:…}` placeholders by `by`.
fn renumber(s: &str, by: u32) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find("${") {
        out.push_str(&rest[..i + 2]);
        rest = &rest[i + 2..];
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if let Ok(n) = digits.parse::<u32>() {
            out.push_str(&(n + by).to_string());
            rest = &rest[digits.len()..];
        }
    }
    out.push_str(rest);
    out
}

#[allow(dead_code)]
fn span_text(src: &str, s: Span) -> &str {
    &src[s.range()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snippet_from_signatures() {
        assert_eq!(
            snippet_from_signature("converges(param, order: p, over: [n1, n2, …][, tol: t])").unwrap(),
            "converges(${1:param}, order: ${2:p}, over: ${3:[n1, n2, …]})"
        );
        assert_eq!(snippet_from_signature("count(C)").unwrap(), "count(${1:C})");
        assert_eq!(
            snippet_from_signature("concurrency(shared | exclusive | immutable, linearizable: M)").unwrap(),
            "concurrency(${1:shared}, linearizable: ${2:M})"
        );
    }
}
