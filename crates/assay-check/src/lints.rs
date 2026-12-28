//! The linter's registry (reference §15.1): every lint's code, name, category, default level
//! and explanation, and how `assay.toml`'s `[lint]` table and `@allow` change what's reported.
//!
//! A lint is a diagnostic whose code is listed here. Other codes (syntax, names, types,
//! units, rules) are the language's own errors and can't be turned off.

use crate::diagnostics::Severity;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Category {
    /// Probably a mistake: the check doesn't test what it seems to.
    Suspicious,
    /// The spec says how instead of what, or says too little to test.
    Altitude,
    /// Fine in some languages, lossy or impossible in others.
    Portability,
    /// Would make a verdict depend on more than the spec, code, toolchain and seed (§12).
    Determinism,
    /// Layout and naming.
    Style,
}

impl Category {
    pub const ALL: [Category; 5] =
        [Category::Suspicious, Category::Altitude, Category::Portability, Category::Determinism, Category::Style];

    pub fn name(self) -> &'static str {
        match self {
            Category::Suspicious => "suspicious",
            Category::Altitude => "altitude",
            Category::Portability => "portability",
            Category::Determinism => "determinism",
            Category::Style => "style",
        }
    }

    pub fn from_name(s: &str) -> Option<Category> {
        Category::ALL.into_iter().find(|c| c.name() == s)
    }
}

/// How much a lint is reported: not at all, as a note, as a warning, or as an error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Allow,
    Info,
    Warn,
    Deny,
}

impl Level {
    pub fn from_name(s: &str) -> Option<Level> {
        Some(match s {
            "allow" => Level::Allow,
            "info" => Level::Info,
            "warn" => Level::Warn,
            "deny" => Level::Deny,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Level::Allow => "allow",
            Level::Info => "info",
            Level::Warn => "warn",
            Level::Deny => "deny",
        }
    }

    pub fn severity(self) -> Option<Severity> {
        match self {
            Level::Allow => None,
            Level::Info => Some(Severity::Info),
            Level::Warn => Some(Severity::Warning),
            Level::Deny => Some(Severity::Error),
        }
    }
}

pub struct Lint {
    pub code: &'static str,
    /// The name `@allow` and `[lint]` use; written `assay::<name>` in prose.
    pub name: &'static str,
    pub category: Category,
    pub default: Level,
    /// One line: what it reports.
    pub summary: &'static str,
    /// What `assay explain` adds: why it matters and what to do.
    pub explain: &'static str,
}

macro_rules! lint {
    ($code:literal, $name:literal, $cat:ident, $lvl:ident, $summary:literal, $explain:literal) => {
        Lint {
            code: $code,
            name: $name,
            category: Category::$cat,
            default: Level::$lvl,
            summary: $summary,
            explain: $explain,
        }
    };
}

pub const LINTS: &[Lint] = &[
    lint!("L001", "float_compare", Suspicious, Warn,
        "an `f64` comparison without a tolerance",
        "Floating-point results are rarely exactly equal, so a check that compares them exactly fails on correct code, or passes only on the cases it happens to draw. Give the entry a tolerance: `tol rel(1e-9)` or `tol abs(1e-12)`. If the values really are exact (integers held in an `f64`, say), allow the lint with the reason."),
    lint!("L003", "unknown_exception", Suspicious, Warn,
        "`except` names something the binder or rule doesn't range over",
        "An exception that matches nothing excuses nothing: usually a typo, or a component that was renamed. Remove it, or correct the name."),
    lint!("L004", "given_out_of_range", Suspicious, Warn,
        "a `given` value outside the field's `@range`",
        "No input the spec allows has this value, so the check exercises a case the spec rules out. Either the value or the field's range is wrong."),
    lint!("L005", "package_folder", Style, Warn,
        "a file's folder doesn't match its package",
        "Below the project's top package, a file's package names its folders (or one more level), so the package path says where to find the file. Move the file, or rename the package."),
    lint!("L006", "action_not_permitted", Suspicious, Warn,
        "a view offers an action its users may not be permitted to do",
        "The view's `@requires` doesn't imply the operation's, so someone who may open the view is shown an action the API will refuse. Tighten the action's `@requires`, or loosen the operation's."),
    lint!("L007", "action_in_wrong_state", Suspicious, Warn,
        "an action offered in a state its operation doesn't allow",
        "The action's `@when` lets it show in a state the operation's machine has no transition from, so it will fail when used. Narrow the `@when`."),
    lint!("L008", "link_refused", Suspicious, Warn,
        "a link shown to people its target refuses",
        "Someone who sees the link can't open what it leads to. Gate the link with the target's `@requires`."),
    lint!("L009", "target_hidden", Suspicious, Warn,
        "a target open to people every link to it is hidden from",
        "The target lets in people who can never reach it. Loosen a link's `@requires`, or tighten the target's."),
    lint!("L010", "link_in_wrong_state", Suspicious, Warn,
        "a link followed in a state its target isn't shown in",
        "The link's `@when` allows states the target's `@when` rules out. Narrow the link."),
    lint!("L011", "unreachable_view", Suspicious, Warn,
        "a view nothing opens",
        "Once a spec has an `@entry`, every view should be reachable from one. Link to it, mark it `@entry`, or remove it."),
    lint!("L012", "field_may_be_empty", Suspicious, Warn,
        "a form field that may be left empty for a required input",
        "The form can be submitted without a value the operation needs. Make the field required."),
    lint!("L013", "field_fills_nothing", Suspicious, Warn,
        "a form field that fills no input",
        "The value is collected and then dropped. Remove the field, or name it after the input it should fill."),
    lint!("L014", "field_looser_than_input", Suspicious, Warn,
        "a form field that accepts values its input refuses",
        "The form lets through a value the operation will reject. Give the field the input's limits."),
    lint!("L015", "unused_allow", Suspicious, Warn,
        "an `@allow` that suppresses nothing",
        "Either the lint no longer fires here, or the attribute is on the wrong item. A stale suppression hides the next real finding, so remove it. `assay check --fix` does."),
    lint!("L016", "self_compare", Suspicious, Warn,
        "a comparison of an expression with itself",
        "`x == x` always holds and `x < x` never does, so the entry tests nothing (or always fails). One side was probably meant to be something else: another input, or the result of another operation."),
    lint!("L017", "unused_binder", Suspicious, Warn,
        "a block's input that no entry uses",
        "Every case draws a value for it, and nothing reads it. Remove it from the head, or use it in the entry that was meant to."),
    lint!("L018", "wide_integer", Portability, Allow,
        "a 64-bit integer that may exceed 2^53",
        "JavaScript and TypeScript numbers, and many JSON decoders, hold integers exactly only up to 2^53: larger values arrive rounded, so distinct values can arrive equal. Give the field a `@range` within ±2^53, or use `id` for identifiers. Off by default; turn on with `portability = \"warn\"` in `[lint]` when a binding targets those languages."),
    lint!("L019", "examples_only", Altitude, Info,
        "a `laws` block whose entries are all examples",
        "An example checks one case. A law over generated inputs checks the property for every case, and finds the inputs nobody thought of. Keep the examples, and add a law that states what they have in common."),
    lint!("L021", "stderr_without_seed", Determinism, Warn,
        "`reference(…, stderr:)` on an operation whose component has no `seed` parameter",
        "A statistical comparison runs the subject once per seed and needs the runs to differ. With no `seed` parameter every run is the same, so every case is inconclusive. Add a `seed: u64` parameter to the component, or compare with a plain tolerance."),
    lint!("L022", "converges_without_reference", Determinism, Warn,
        "`converges` in a formula with no `reference` to measure against",
        "Convergence is measured as the error against the formula's reference, so without a `reference` entry there is nothing to converge to. Add one."),
    lint!("L023", "naming", Style, Warn,
        "a name that doesn't follow Assay's naming convention",
        "Types, variants, interfaces, components, views and other declarations are UpperCamelCase; fields, parameters, operations, entries and `let`s are snake_case. A binding maps each to its language's own convention, which it can only do from a consistent start."),
    lint!("L024", "missing_docs", Style, Allow,
        "an interface, external or component without a `///` doc comment",
        "The doc comment is what hover, the graphs' interface table and generated stubs show. Off by default."),
];

pub fn by_code(code: &str) -> Option<&'static Lint> {
    LINTS.iter().find(|l| l.code == code)
}

/// A lint by name, with or without the `assay::` prefix, or by code.
pub fn find(s: &str) -> Option<&'static Lint> {
    let s = s.strip_prefix("assay::").unwrap_or(s);
    LINTS.iter().find(|l| l.name == s || l.code == s)
}

/// `[lint]` in `assay.toml`: levels by category or by lint, a lint's own winning.
#[derive(Clone, Debug, Default)]
pub struct LintConfig {
    pub categories: BTreeMap<Category, Level>,
    pub lints: BTreeMap<&'static str, Level>,
}

impl LintConfig {
    /// Reads the table, refusing unknown keys and levels (so a typo shows at once).
    pub fn from_toml(v: &toml::Value) -> Result<LintConfig, String> {
        let t = v.as_table().ok_or("`[lint]` must be a table: `[lint]` then `suspicious = \"deny\"`")?;
        let mut c = LintConfig::default();
        for (k, v) in t {
            let Some(s) = v.as_str() else {
                return Err(format!("`[lint] {k}` must be one of \"allow\", \"info\", \"warn\" or \"deny\""));
            };
            let level = Level::from_name(s).ok_or_else(|| {
                format!("`[lint] {k} = \"{s}\"`: the level is one of \"allow\", \"info\", \"warn\" or \"deny\"")
            })?;
            if let Some(cat) = Category::from_name(k) {
                c.categories.insert(cat, level);
            } else if let Some(l) = find(k) {
                c.lints.insert(l.code, level);
            } else {
                let names = Category::ALL.iter().map(|c| c.name()).chain(LINTS.iter().map(|l| l.name));
                let hint = crate::suggest::closest(k.strip_prefix("assay::").unwrap_or(k), names)
                    .map(|n| format!("; did you mean `{n}`?"))
                    .unwrap_or_default();
                return Err(format!(
                    "`[lint] {k}`: no lint or category has that name (`assay lints` lists them){hint}"
                ));
            }
        }
        Ok(c)
    }

    pub fn level(&self, l: &Lint) -> Level {
        self.lints.get(l.code).or_else(|| self.categories.get(&l.category)).copied().unwrap_or(l.default)
    }
}

// ---------------------------------------------------------------- suppressions

use crate::analysis::{Analysis, FileId};
use crate::diagnostics::Diagnostic;
use assay_syntax::ast::{self, Attr, ExprKind, Field, ItemKind, Member, Stmt};
use assay_syntax::{Fix, Span};

/// One `@allow(lint, because: "…")` and what it covers: the item, operation, field or entry it
/// follows.
pub struct Allow<'a> {
    pub attr: &'a Attr,
    pub scope: Span,
    /// `None` when the first argument names no lint (the checker reports that).
    pub lint: Option<&'static Lint>,
}

/// The lint an `@allow` names: its first argument, a name or `assay::name`.
pub fn allow_target(a: &Attr) -> Option<(Span, String)> {
    let first = a.args.as_ref()?.first().filter(|x| x.name.is_none())?;
    match &first.value.kind {
        ExprKind::Path(p) => Some((p.span, p.text())),
        _ => None,
    }
}

/// Every `@allow` in a file, with its scope.
pub fn allows(file: &ast::File) -> Vec<Allow<'_>> {
    let mut out = Vec::new();
    for item in &file.items {
        walk_item(item, &mut out);
    }
    out
}

fn push_allows<'a>(attrs: &'a [Attr], scope: Span, out: &mut Vec<Allow<'a>>) {
    for a in attrs.iter().filter(|a| a.name.text == "allow") {
        let lint = allow_target(a).and_then(|(_, n)| find(&n));
        out.push(Allow { attr: a, scope, lint });
    }
}

fn walk_fields<'a>(fields: &'a [Field], out: &mut Vec<Allow<'a>>) {
    for f in fields {
        push_allows(&f.ty.attrs, f.name.span.to(f.ty.span), out);
    }
}

fn walk_item<'a>(item: &'a ast::Item, out: &mut Vec<Allow<'a>>) {
    push_allows(&item.attrs, item.span, out);
    match &item.kind {
        ItemKind::Type { ty: Some(t), .. } => push_allows(&t.attrs, item.span, out),
        ItemKind::Record { fields, .. } => walk_fields(fields, out),
        ItemKind::Enum { variants, .. } => {
            for v in variants {
                walk_fields(&v.fields, out);
            }
        }
        ItemKind::Iface { members, .. } => {
            for m in members {
                match m {
                    Member::Fn(f) => {
                        push_allows(&f.attrs, f.span, out);
                        walk_fields(&f.params, out);
                    }
                    Member::Param { name, ty, .. } => push_allows(&ty.attrs, name.span.to(ty.span), out),
                    _ => {}
                }
            }
        }
        ItemKind::Store { frames, .. } => {
            for fr in frames {
                push_allows(&fr.attrs, fr.span, out);
                walk_fields(&fr.fields, out);
            }
        }
        ItemKind::Frame(fr) => walk_fields(&fr.fields, out),
        ItemKind::Laws(l) => walk_stmts(&l.stmts, out),
        ItemKind::Invariants { stmts, .. }
        | ItemKind::Formula { stmts, .. }
        | ItemKind::Rules { stmts }
        | ItemKind::Budgets { stmts }
        | ItemKind::Sketch { stmts, .. } => walk_stmts(stmts, out),
        _ => {}
    }
}

fn walk_stmts<'a>(stmts: &'a [Stmt], out: &mut Vec<Allow<'a>>) {
    for s in stmts {
        match s {
            Stmt::Entry(e) => push_allows(&e.attrs, e.span, out),
            Stmt::Fn(f) => push_allows(&f.attrs, f.span, out),
            Stmt::Laws(item) => walk_item(item, out),
            _ => {}
        }
    }
}

/// Applies `[lint]` levels and `@allow`s to a file's diagnostics, and adds `unused_allow` for
/// each `@allow` that suppressed nothing.
pub fn apply(an: &Analysis, file: FileId, cfg: &LintConfig, diags: Vec<Diagnostic>) -> Vec<Diagnostic> {
    let fd = an.file(file);
    let allows = allows(&fd.parse.file);
    let mut used = vec![false; allows.len()];
    let mut out = Vec::with_capacity(diags.len());
    for mut d in diags {
        let Some(lint) = by_code(d.code) else {
            out.push(d);
            continue;
        };
        let covering = allows.iter().position(|a| {
            a.lint.is_some_and(|l| l.code == lint.code) && a.scope.start <= d.span.start && d.span.end <= a.scope.end
        });
        if let Some(i) = covering {
            used[i] = true;
            continue;
        }
        let level = cfg.level(lint);
        // A lint left at its default keeps the severity it was reported with.
        if level != lint.default {
            match level.severity() {
                None => continue,
                Some(s) => d.severity = s,
            }
        } else if level == Level::Allow {
            continue;
        }
        out.push(d);
    }
    let unused = by_code("L015").expect("L015 is registered");
    if let Some(sev) = cfg.level(unused).severity() {
        for (a, _) in allows.iter().zip(&used).filter(|(a, u)| !**u && a.lint.is_some()) {
            let l = a.lint.expect("filtered");
            // Remove the attribute and the space before it.
            let text = &fd.text;
            let mut start = a.attr.span.start as usize;
            while start > 0 && matches!(text.as_bytes()[start - 1], b' ' | b'\t') {
                start -= 1;
            }
            if start > 0 && text.as_bytes()[start - 1] == b'\n' && text[a.attr.span.end as usize..].starts_with('\n') {
                start -= 1; // the attribute was on a line of its own: drop the line
            }
            let span = Span { start: start as u32, end: a.attr.span.end };
            out.push(Diagnostic {
                span: a.attr.span,
                severity: sev,
                code: "L015",
                message: format!(
                    "`@allow({})` suppresses nothing here: `{}` doesn't fire on what this attribute follows",
                    l.name, l.name
                ),
                fixes: vec![Fix {
                    title: "Remove the `@allow`".into(),
                    edits: vec![(span, String::new())],
                    safe: true,
                }],
            });
        }
    }
    out
}

/// What hover and completion show for a lint.
pub fn markdown(l: &Lint) -> String {
    format!(
        "```\nassay::{}\n```\n*lint {} · {} · {} by default*\n\n{}\n\n{}\n\nSet it for the project in `assay.toml` under `[lint]`: `{} = \"allow\"`.",
        l.name,
        l.code,
        l.category.name(),
        l.default.name(),
        l.summary[..1].to_uppercase() + &l.summary[1..],
        l.explain,
        l.name
    )
}
