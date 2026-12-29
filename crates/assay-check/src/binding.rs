//! `bind` blocks (reference §13): the code layer. A binding maps names its package declares to
//! code, through entry kinds each binding language defines (`trait`, `function`, …). This
//! module reads bindings for the tools that use them and checks them: the package exists,
//! every entry names something it or a package under it declares, and the entry's kind suits what it names (`C003`).

use crate::analysis::*;
use crate::diagnostics::{Diagnostic, Severity};
use crate::vocab::{vocab, BindKind, BindLang};
use assay_syntax::ast::*;
use assay_syntax::{Fix, Span};
use std::collections::HashMap;

/// One `bind` block, read.
#[derive(Clone, Debug)]
pub struct Binding {
    pub item: ItemId,
    /// The package it binds.
    pub package: String,
    pub lang: String,
    /// Where the code is, relative to the file's project (`rust("crates/pricing")`).
    pub root: String,
    pub entries: Vec<BoundEntry>,
}

#[derive(Clone, Debug)]
pub struct BoundEntry {
    /// The spec's name (`Pricer`), or `components` for a pattern over every component.
    pub name: String,
    pub kind: String,
    /// The entry's one string argument (`"pricing::Pricer"`), if it has one.
    pub arg: Option<String>,
    pub span: Span,
}

impl Binding {
    pub fn entry(&self, name: &str) -> Option<&BoundEntry> {
        self.entries.iter().find(|e| e.name == name)
    }
}

/// Every `bind` block in the project.
pub fn bindings(an: &Analysis) -> Vec<Binding> {
    let mut out = Vec::new();
    for file in an.file_ids() {
        for (idx, item) in an.file(file).parse.file.items.iter().enumerate() {
            let ItemKind::Bind { package, lang, root, entries } = &item.kind else { continue };
            out.push(Binding {
                item: ItemId { file, idx: idx as u32 },
                package: package.text(),
                lang: lang.text.clone(),
                root: root.text.clone(),
                entries: entries
                    .iter()
                    .map(|e| BoundEntry {
                        name: e.name.text.clone(),
                        kind: e.kind.text.clone(),
                        arg: str_arg(e),
                        span: e.name.span.to(e.kind.span),
                    })
                    .collect(),
            });
        }
    }
    out
}

/// The binding that covers `package` in `lang`: its own, or the nearest one above it.
pub fn binding_for(an: &Analysis, package: &str, lang: &str) -> Option<Binding> {
    bindings(an)
        .into_iter()
        .filter(|b| {
            b.lang == lang
                && (b.package == package
                    || package.strip_prefix(b.package.as_str()).is_some_and(|r| r.starts_with("::")))
        })
        .max_by_key(|b| b.package.len())
}

fn str_arg(e: &BindEntry) -> Option<String> {
    match e.args.as_slice() {
        [Arg { name: None, value: Expr { kind: ExprKind::Str(s), .. } }] => Some(s.clone()),
        _ => None,
    }
}

/// The packages a binding of `package` covers: it and every package under it.
fn covered<'a>(an: &'a Analysis, package: &'a str) -> impl Iterator<Item = &'a String> + 'a {
    an.packages().filter(move |p| *p == package || p.strip_prefix(package).is_some_and(|r| r.starts_with("::")))
}

/// What a name declared in `package` or under it is, as a binding's `fits` lists it: an item's
/// keyword, or `fn` for a sketch's function. `Err` lists the packages when several declare it.
pub fn declared_kind(an: &Analysis, package: &str, name: &str) -> Result<Option<&'static str>, Vec<String>> {
    let mut found: Vec<(&String, &'static str)> = Vec::new();
    for pkg in covered(an, package) {
        if let Some(kw) = declared_in(an, pkg, name) {
            found.push((pkg, kw));
        }
    }
    // The package's own name wins over one further down.
    if let Some((_, kw)) = found.iter().find(|(p, _)| p.as_str() == package) {
        return Ok(Some(kw));
    }
    match found.as_slice() {
        [] => Ok(None),
        [(_, kw)] => Ok(Some(kw)),
        _ => Err(found.iter().map(|(p, _)| p.to_string()).collect()),
    }
}

fn declared_in(an: &Analysis, package: &str, name: &str) -> Option<&'static str> {
    for &id in an.package_items(package) {
        let item = an.item(id);
        if item.kind.name().is_some_and(|n| n.text == name) {
            return Some(item.kind.keyword());
        }
        if let ItemKind::Sketch { stmts, .. } = &item.kind {
            if stmts.iter().any(|s| matches!(s, Stmt::Fn(f) if f.name.text == name)) {
                return Some("fn");
            }
        }
    }
    None
}

/// Names a binding of `package` could map: the named items and sketch functions of it and the
/// packages under it.
fn bindable_names(an: &Analysis, package: &str) -> Vec<String> {
    let mut out = Vec::new();
    for pkg in covered(an, package) {
        for &id in an.package_items(pkg) {
            let item = an.item(id);
            if let Some(n) = item.kind.name() {
                out.push(n.text.clone());
            }
            if let ItemKind::Sketch { stmts, .. } = &item.kind {
                out.extend(stmts.iter().filter_map(|s| match s {
                    Stmt::Fn(f) => Some(f.name.text.clone()),
                    _ => None,
                }));
            }
        }
    }
    out
}

pub(crate) fn check(an: &Analysis, package: &Path, lang: &Name, entries: &[BindEntry], out: &mut Vec<Diagnostic>) {
    let mut push = |span: Span, code: &'static str, message: String, near: Option<String>| {
        let mut d = Diagnostic { span, severity: Severity::Error, code, message, fixes: Vec::new() };
        if let Some(n) = near {
            d.message.push_str(&format!("; did you mean `{n}`?"));
            d.fixes.push(Fix { title: format!("Change to `{n}`"), edits: vec![(span, n)], safe: false });
        }
        out.push(d);
    };
    let pkg = package.text();
    let known = an.packages().any(|p| *p == pkg);
    if !known {
        let near = crate::suggest::closest(&pkg, an.packages().map(|p| p.as_str())).map(str::to_string);
        push(package.span, "N001", format!("`bind {pkg}`: no package `{pkg}` in the project"), near);
    }
    let langs = &vocab().bind_lang;
    let Some(bl) = langs.iter().find(|l| l.name == lang.text) else {
        let near = crate::suggest::closest(&lang.text, langs.iter().map(|l| l.name.as_str())).map(str::to_string);
        let names = langs.iter().map(|l| format!("`{}`", l.name)).collect::<Vec<_>>().join(", ");
        push(lang.span, "C003", format!("`{}` is not a binding language (there are {names})", lang.text), near);
        return;
    };
    let names = if known { bindable_names(an, &pkg) } else { Vec::new() };
    let mut seen: HashMap<&str, Span> = HashMap::new();
    for e in entries {
        if seen.insert(&e.name.text, e.name.span).is_some() {
            push(e.name.span, "N002", format!("`{}` is bound twice", e.name.text), None);
            continue;
        }
        let Some(k) = bl.kind(&e.kind.text) else {
            let near =
                crate::suggest::closest(&e.kind.text, bl.kinds.iter().map(|k| k.name.as_str())).map(str::to_string);
            push(
                e.kind.span,
                "C003",
                format!("`{}` is not a {} entry kind (there are {})", e.kind.text, bl.name, kind_list(bl)),
                near,
            );
            continue;
        };
        if let Some(m) = arg_problem(k, e) {
            let span = e.args.first().map_or(e.kind.span, |a| a.value.span);
            push(span, "C003", m, None);
        }
        if e.name.text == "components" && k.fits.iter().any(|f| f == "components") {
            continue;
        }
        if !known {
            continue;
        }
        match declared_kind(an, &pkg, &e.name.text) {
            Err(pkgs) => push(
                e.name.span,
                "N003",
                format!(
                    "`{}` is declared in {}: bind each package on its own",
                    e.name.text,
                    pkgs.iter().map(|p| format!("`{p}`")).collect::<Vec<_>>().join(" and ")
                ),
                None,
            ),
            Ok(None) => {
                let near = crate::suggest::closest(&e.name.text, names.iter().map(|s| s.as_str())).map(str::to_string);
                push(
                    e.name.span,
                    "N001",
                    format!(
                        "`{}` is not declared in `{pkg}` or under it: a binding maps names the spec declares",
                        e.name.text
                    ),
                    near,
                );
            }
            Ok(Some(kw)) if !k.fits.iter().any(|f| f == kw) => {
                let fits = k
                    .fits
                    .iter()
                    .map(|f| if f == "fn" { "a sketch's `fn`".to_string() } else { format!("`{f}`") })
                    .collect::<Vec<_>>()
                    .join(" or ");
                let better = bl
                    .kinds
                    .iter()
                    .filter(|o| o.fits.iter().any(|f| f == kw))
                    .map(|o| format!("`{}`", o.name))
                    .collect::<Vec<_>>();
                let hint = if better.is_empty() {
                    format!("; {} has no entry kind for one", bl.name)
                } else {
                    format!("; use {}", better.join(" or "))
                };
                let what = if kw == "fn" { "a sketch's `fn`".to_string() } else { format!("{} `{kw}`", article(kw)) };
                push(
                    e.kind.span,
                    "C003",
                    format!("`{}` is {what}, and `{}` binds {fits}{hint}", e.name.text, k.name),
                    None,
                );
            }
            Ok(Some(kw)) => {
                // A module can't implement a trait: `provides` on a component bound to one is wrong.
                if kw == "component" && k.name == "module" {
                    if provides(an, &pkg, &e.name.text) {
                        push(
                            e.kind.span,
                            "C003",
                            format!(
                                "`{}` is bound to a module, which can't implement an interface: bind it with `type`, or drop its `provides`",
                                e.name.text
                            ),
                            None,
                        );
                    }
                }
            }
        }
    }
}

/// Whether the component `name` of `package` (or a package under it) says `provides`.
fn provides(an: &Analysis, package: &str, name: &str) -> bool {
    for pkg in covered(an, package) {
        for &id in an.package_items(pkg) {
            if let ItemKind::Iface { kind: IfaceKind::Component, name: n, members } = &an.item(id).kind {
                if n.text == name {
                    return members.iter().any(|m| matches!(m, Member::Provides(_)));
                }
            }
        }
    }
    false
}

fn kind_list(bl: &BindLang) -> String {
    bl.kinds.iter().map(|k| format!("`{}`", k.name)).collect::<Vec<_>>().join(", ")
}

fn arg_problem(k: &BindKind, e: &BindEntry) -> Option<String> {
    match k.arg.as_str() {
        "none" if !e.args.is_empty() => {
            Some(format!("`{}` takes no argument: write `{} = {}`", k.name, e.name.text, k.name))
        }
        "path" | "pattern" => match str_arg(e) {
            None => Some(format!("`{}` takes one string: {}", k.name, k.summary)),
            Some(s) if k.arg == "pattern" && !s.contains("{name}") => {
                Some(format!("`{}` takes a pattern with `{{name}}`, which stands for each component's name", k.name))
            }
            Some(s) if s.trim().is_empty() => Some(format!("`{}` needs a path, not an empty string", k.name)),
            _ => None,
        },
        _ => None,
    }
}

fn article(word: &str) -> &'static str {
    if word.starts_with(['a', 'e', 'i', 'o', 'u']) {
        "an"
    } else {
        "a"
    }
}
