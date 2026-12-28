//! The lints that aren't found along the way by the checker: L016–L019 and L021–L024
//! (reference §15.1). Each is reported at its default level; `lints::apply` then applies
//! `[lint]` and `@allow`.

use crate::analysis::{Analysis, FileId, Sym};
use crate::diagnostics::{Diagnostic, Severity};
use crate::lints::by_code;
use assay_syntax::ast::*;
use assay_syntax::Span;

pub fn run(an: &Analysis, file: FileId) -> Vec<Diagnostic> {
    let mut l = Lints { an, file, text: &an.file(file).text, out: Vec::new() };
    let items = &an.file(file).parse.file.items;
    for item in items {
        l.item(item);
    }
    l.out
}

struct Lints<'a> {
    an: &'a Analysis,
    file: FileId,
    text: &'a str,
    out: Vec<Diagnostic>,
}

impl Lints<'_> {
    fn push(&mut self, span: Span, code: &'static str, message: String) {
        let lint = by_code(code).expect("registered lint");
        // A lint that is off by default is still reported here, so `[lint]` can turn it on.
        let severity = lint.default.severity().unwrap_or(Severity::Warning);
        self.out.push(Diagnostic { span, severity, code, message, fixes: Vec::new() });
    }

    fn src(&self, s: Span) -> &str {
        &self.text[s.range()]
    }

    fn item(&mut self, item: &Item) {
        if let Some(n) = item.kind.name() {
            // Stores, surfaces and frames are named after what they stand for in the code
            // (`db`, `graphql_schema`, a table), so only the spec's own kinds are checked.
            // Components too: a component may be named after its module, so code paths
            // (`plugins::manager`) find it.
            let own = !matches!(
                item.kind,
                ItemKind::Store { .. }
                    | ItemKind::Frame(_)
                    | ItemKind::Iface { kind: IfaceKind::Surface | IfaceKind::Component, .. }
            );
            if own {
                self.upper(n, item.kind.keyword());
            }
        }
        match &item.kind {
            ItemKind::Type { ty: Some(t), .. } => self.wide(t),
            ItemKind::Record { fields, .. } => self.fields(fields),
            ItemKind::Enum { variants, .. } => {
                for v in variants {
                    self.variant(&v.name);
                    self.fields(&v.fields);
                    for t in &v.tuple {
                        self.wide(t);
                    }
                }
            }
            ItemKind::Iface { kind, name, members } => {
                if matches!(kind, IfaceKind::Interface | IfaceKind::External | IfaceKind::Component)
                    && item.doc.is_none()
                {
                    self.push(
                        name.span,
                        "L024",
                        format!("`{}` has no doc comment: say what it is for in a `///` line above it", name.text),
                    );
                }
                for m in members {
                    match m {
                        Member::Fn(f) => self.sig(f),
                        Member::Param { name, ty, .. } => {
                            self.lower(name, "parameter");
                            self.wide(ty);
                        }
                        _ => {}
                    }
                }
            }
            ItemKind::Laws(l) => {
                self.laws(l, item.span);
                self.examples_only(l, item.kw_span);
            }
            ItemKind::Formula { target, stmts, .. } => {
                self.formula(target, stmts);
                self.stmts(stmts);
            }
            ItemKind::Invariants { stmts, .. }
            | ItemKind::Rules { stmts }
            | ItemKind::Budgets { stmts }
            | ItemKind::Sketch { stmts, .. } => self.stmts(stmts),
            _ => {}
        }
    }

    fn sig(&mut self, f: &FnSig) {
        self.lower(&f.name, "operation");
        self.fields(&f.params);
        if let Some(t) = &f.ret {
            self.wide(t);
        }
    }

    fn fields(&mut self, fields: &[Field]) {
        for f in fields {
            self.lower(&f.name, "field");
            self.wide(&f.ty);
        }
    }

    fn stmts(&mut self, stmts: &[Stmt]) {
        for s in stmts {
            match s {
                Stmt::Entry(e) => {
                    self.lower(&e.name, "entry");
                    self.self_compare(&e.body);
                    for m in &e.mods {
                        if let Mod::Where(x) = m {
                            self.self_compare(x);
                        }
                    }
                }
                Stmt::Let { name, .. } => self.lower(name, "`let`"),
                Stmt::Fn(f) => self.sig(f),
                Stmt::Laws(item) => self.item(item),
                _ => {}
            }
        }
    }

    // ------------------------------------------------------------ naming (L023)

    fn upper(&mut self, n: &Name, what: &str) {
        if !is_upper_camel(&n.text) {
            let want = upper_camel(&n.text);
            self.naming(n, &format!("a {what}'s name is UpperCamelCase"), want);
        }
    }

    /// Variants are UpperCamelCase, or SCREAMING_SNAKE_CASE for constants such as permissions.
    fn variant(&mut self, n: &Name) {
        if !is_upper_camel(&n.text) && !is_screaming(&n.text) {
            let want = upper_camel(&n.text);
            self.naming(n, "a variant's name is UpperCamelCase (or SCREAMING_SNAKE_CASE for a constant)", want);
        }
    }

    fn lower(&mut self, n: &Name, what: &str) {
        if !is_snake(&n.text) {
            let want = snake(&n.text);
            self.naming(n, &format!("a {what}'s name is snake_case"), want);
        }
    }

    fn naming(&mut self, n: &Name, rule: &str, want: String) {
        self.push(n.span, "L023", format!("`{}`: {rule}, so `{want}`", n.text));
    }

    // ------------------------------------------------------------ L018

    /// `u64` or `i64` written as a type, without a `@range` inside ±2^53.
    fn wide(&mut self, t: &TypeExpr) {
        match &t.base {
            TypeRef::Path { path, args } => {
                for a in args {
                    self.wide(a);
                }
                let wide = path.segs.len() == 1 && matches!(path.segs[0].text.as_str(), "u64" | "i64");
                if wide && !narrow_range(&t.attrs) {
                    self.push(
                        path.span,
                        "L018",
                        format!("`{}` values above 2^53 arrive rounded in JavaScript, TypeScript and many JSON decoders: add `@range(0..=9_007_199_254_740_991)` or narrower, or use `id` for identifiers", path.text()),
                    );
                }
            }
            TypeRef::Tuple(ts) => {
                for a in ts {
                    self.wide(a);
                }
            }
        }
    }

    // ------------------------------------------------------------ L016

    fn self_compare(&mut self, body: &Expr) {
        let mut found: Vec<(Span, String, &'static str)> = Vec::new();
        walk_expr(body, &mut |e| {
            if let ExprKind::Compare(xs, ops) = &e.kind {
                for (i, op) in ops.iter().enumerate() {
                    let (a, b) = (&xs[i], &xs[i + 1]);
                    if plain(a) && plain(b) && squash(self.src(a.span)) == squash(self.src(b.span)) {
                        let always = match op {
                            CmpOp::Eq | CmpOp::Le | CmpOp::Ge => "always holds",
                            CmpOp::Ne | CmpOp::Lt | CmpOp::Gt => "never holds",
                        };
                        found.push((a.span.to(b.span), self.src(a.span).to_string(), always));
                    }
                }
            }
        });
        for (span, x, always) in found {
            self.push(
                span,
                "L016",
                format!(
                    "this compares `{x}` with itself, so it {always}: one side was probably meant to be something else"
                ),
            );
        }
    }

    // ------------------------------------------------------------ L017

    /// A head binder that nothing in the block reads.
    fn laws(&mut self, l: &Laws, span: Span) {
        self.stmts(&l.stmts);
        let Some(first) = l.stmts.first().map(stmt_start) else { return };
        let mut used_in = vec![Span { start: first, end: span.end }];
        for m in &l.mods {
            used_in.push(match m {
                Mod::Where(x) => x.span,
                _ => continue,
            });
        }
        // Binders may refer to earlier ones (`o in orders where .owner == u`).
        for b in &l.binders {
            if let Binder::Data { coll, .. } = b {
                used_in.push(coll.span);
            }
        }
        for b in &l.binders {
            let n = b.name();
            if !used_in.iter().any(|s| mentions(self.src(*s), &n.text)) {
                self.push(
                    n.span,
                    "L017",
                    format!("no entry uses `{}`: remove it from the head, or use it where it was meant to be", n.text),
                );
            }
        }
    }

    // ------------------------------------------------------------ L021, L022

    fn formula(&mut self, target: &Path, stmts: &[Stmt]) {
        let mut reference = false;
        let mut converges: Vec<Span> = Vec::new();
        let mut stderr: Vec<Span> = Vec::new();
        for s in stmts {
            if let Stmt::Entry(e) = s {
                walk_expr(&e.body, &mut |x| {
                    if let ExprKind::Call(f, args) = &x.kind {
                        match &f.kind {
                            ExprKind::Path(p) if p.segs.len() == 1 && p.segs[0].text == "reference" => {
                                reference = true;
                                stderr
                                    .extend(args.iter().filter_map(|a| {
                                        a.name.as_ref().filter(|n| n.text == "stderr").map(|n| n.span)
                                    }));
                            }
                            ExprKind::Path(p) if p.segs.len() == 1 && p.segs[0].text == "converges" => {
                                converges.push(p.span)
                            }
                            _ => {}
                        }
                    }
                });
            }
        }
        if !reference {
            for s in converges {
                self.push(s, "L022", "`converges` measures the error against the formula's `reference`, and this formula has none: add a `reference(…)` entry".into());
            }
        }
        if stderr.is_empty() {
            return;
        }
        let seeded = match self.an.resolve_path(self.file, target) {
            Some(Sym::Item(i)) => match &self.an.item(i).kind {
                ItemKind::Iface { members, .. } => {
                    members.iter().any(|m| matches!(m, Member::Param { name, .. } if name.text == "seed"))
                }
                _ => return,
            },
            _ => return,
        };
        if !seeded {
            for s in stderr {
                self.push(
                    s,
                    "L021",
                    format!("`stderr:` runs `{}` once per seed, and it has no `seed` parameter, so every run gives the same estimate: add `param seed: u64`, or compare with a tolerance", target.text()),
                );
            }
        }
    }

    // ------------------------------------------------------------ L019

    /// A `laws` block whose every entry fixes every generated input with `given`: each
    /// checks one case. Inputs over an interface's providers aren't generated values.
    fn examples_only(&mut self, l: &Laws, kw: Span) {
        let free: Vec<&str> = l
            .binders
            .iter()
            .filter(|b| match b {
                Binder::Data { .. } => true,
                Binder::Gen { ty, .. } => match &ty.base {
                    TypeRef::Path { path, .. } => !matches!(
                        self.an.resolve_path(self.file, path),
                        Some(Sym::Item(i)) if matches!(self.an.item(i).kind, ItemKind::Iface { .. })
                    ),
                    TypeRef::Tuple(_) => true,
                },
            })
            .map(|b| b.name().text.as_str())
            .collect();
        let fixed = |mods: &[Mod]| -> Vec<String> {
            mods.iter()
                .filter_map(|m| if let Mod::Given(gs) = m { Some(gs) } else { None })
                .flatten()
                .filter(|g| g.target.len() == 1 && matches!(g.value, GivenValue::Eq(_)))
                .map(|g| g.target[0].text.clone())
                .collect()
        };
        let head = fixed(&l.mods);
        let entries: Vec<&Entry> =
            l.stmts.iter().filter_map(|s| if let Stmt::Entry(e) = s { Some(e) } else { None }).collect();
        if free.is_empty() || entries.is_empty() {
            return;
        }
        let example = |e: &Entry| {
            let own = fixed(&e.mods);
            free.iter().all(|f| head.iter().chain(&own).any(|g| g == f))
        };
        if entries.iter().all(|e| example(e)) {
            self.push(kw, "L019", "every entry here fixes every input with `given`, so each checks one case: add a law over the generated inputs that says what the examples have in common".into());
        }
    }
}

fn stmt_start(s: &Stmt) -> u32 {
    match s {
        Stmt::Let { span, .. } => span.start,
        Stmt::Entry(e) => e.span.start,
        Stmt::Fn(f) => f.span.start,
        Stmt::Effects(e) => e.span.start,
        Stmt::Laws(i) => i.span.start,
        Stmt::Open(s) => s.span.start,
    }
}

/// A value with no call in it: comparing a call with itself can be a determinism law.
fn plain(e: &Expr) -> bool {
    let mut ok = true;
    walk_expr(e, &mut |x| {
        if matches!(x.kind, ExprKind::Call(..) | ExprKind::Error) {
            ok = false;
        }
    });
    ok
}

fn squash(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).collect()
}

/// Whether `text` uses `name` as a name: not as part of another word, and not as a field
/// (`.name`).
fn mentions(text: &str, name: &str) -> bool {
    let b = text.as_bytes();
    let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    text.match_indices(name).any(|(i, _)| {
        let before = i.checked_sub(1).map(|j| b[j]);
        let after = b.get(i + name.len()).copied();
        !before.is_some_and(|c| word(c) || c == b'.') && !after.is_some_and(word)
    })
}

/// `@range(lo..hi)` with both ends inside ±2^53.
fn narrow_range(attrs: &[Attr]) -> bool {
    const MAX: f64 = 9_007_199_254_740_992.0;
    let num = |e: &Option<Box<Expr>>| -> Option<f64> {
        let e = e.as_ref()?;
        match &e.kind {
            ExprKind::Number(n) => n.replace('_', "").parse().ok(),
            ExprKind::Neg(x) => match &x.kind {
                ExprKind::Number(n) => n.replace('_', "").parse::<f64>().ok().map(|v| -v),
                _ => None,
            },
            _ => None,
        }
    };
    attrs.iter().filter(|a| a.name.text == "range").any(|a| {
        let Some(arg) = a.args.as_ref().and_then(|v| v.first()) else { return false };
        match &arg.value.kind {
            ExprKind::Range { lo, hi, .. } => {
                matches!((num(lo), num(hi)), (Some(l), Some(h)) if l.abs() <= MAX && h.abs() <= MAX)
            }
            _ => false,
        }
    })
}

fn is_upper_camel(s: &str) -> bool {
    s.chars().next().is_some_and(|c| c.is_ascii_uppercase()) && !s.contains('_')
}

fn is_screaming(s: &str) -> bool {
    s.chars().next().is_some_and(|c| c.is_ascii_uppercase())
        && s.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

fn is_snake(s: &str) -> bool {
    s.trim_start_matches('_').chars().next().is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

fn words(s: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    let cs: Vec<char> = s.chars().collect();
    for (i, &c) in cs.iter().enumerate() {
        if c == '_' || c == '-' {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            continue;
        }
        // A capital starts a word, unless it continues an acronym (`HTTPServer` → HTTP, Server).
        let starts = c.is_ascii_uppercase()
            && !cur.is_empty()
            && (cs[i - 1].is_ascii_lowercase()
                || cs[i - 1].is_ascii_digit()
                || cs.get(i + 1).is_some_and(|n| n.is_ascii_lowercase()));
        if starts {
            out.push(std::mem::take(&mut cur));
        }
        cur.push(c);
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn upper_camel(s: &str) -> String {
    words(s)
        .iter()
        .map(|w| {
            let lower = w.to_lowercase();
            let mut cs = lower.chars();
            cs.next().map(|c| c.to_ascii_uppercase().to_string() + cs.as_str()).unwrap_or_default()
        })
        .collect()
}

fn snake(s: &str) -> String {
    words(s).iter().map(|w| w.to_lowercase()).collect::<Vec<_>>().join("_")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cases() {
        assert_eq!(upper_camel("order_line"), "OrderLine");
        assert_eq!(upper_camel("HTTPServer"), "HttpServer");
        assert_eq!(snake("unitPrice"), "unit_price");
        assert_eq!(snake("HTTPServer"), "http_server");
        assert!(is_upper_camel("OrderLine") && !is_upper_camel("order_line"));
        assert!(is_snake("unit_price") && is_snake("p99") && !is_snake("unitPrice"));
        assert!(is_screaming("MANAGE_USERS"));
        assert!(mentions("a.area(b) == b.w", "b") && !mentions("x.b + ab", "b"));
    }
}
