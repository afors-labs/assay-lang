//! Diagnostics: syntax errors, then the semantic checks the editor can make today.
//!
//! The spec is closed: every name it uses must be declared in it, so an unknown name is an
//! error. Two things are resolved by the binding instead: a surface's members, and the rest of
//! a code path after its declared first segment (`plugins::manager`).

use crate::analysis::*;
use crate::vocab::vocab;
use assay_syntax::ast::*;
use assay_syntax::{Fix, Span};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Error,
    Warning,
    Info,
    Hint,
}

#[derive(Clone, Debug)]
pub struct Diagnostic {
    pub span: Span,
    pub severity: Severity,
    pub code: &'static str,
    pub message: String,
    /// Edits that resolve it, for an editor's quick fixes.
    pub fixes: Vec<Fix>,
}

pub fn diagnostics(an: &Analysis, file: FileId) -> Vec<Diagnostic> {
    let fd = an.file(file);
    let mut out: Vec<Diagnostic> = fd
        .parse
        .errors
        .iter()
        .map(|e| Diagnostic {
            span: e.span,
            severity: Severity::Error,
            code: e.code,
            message: match &e.hint {
                Some(h) => format!("{}\nhelp: {h}", e.message),
                None => e.message.clone(),
            },
            fixes: e.fix.iter().cloned().collect(),
        })
        .collect();
    let mut c = Checker { an, file, out: Vec::new() };
    c.duplicates();
    c.uses();
    for (idx, item) in fd.parse.file.items.iter().enumerate() {
        c.item(ItemId { file, idx: idx as u32 }, item);
        if let ItemKind::Iface { .. } = item.kind {
            crate::views::check(an, file, ItemId { file, idx: idx as u32 }, &mut c.out);
        }
    }
    c.out.extend(an.types(file).diagnostics().iter().cloned());
    out.extend(c.out);
    out.sort_by_key(|d| (d.span.start, d.severity));
    out
}

struct Checker<'a> {
    an: &'a Analysis,
    file: FileId,
    out: Vec<Diagnostic>,
}

impl<'a> Checker<'a> {
    fn push(&mut self, span: Span, severity: Severity, code: &'static str, message: String) {
        self.out.push(Diagnostic { span, severity, code, message, fixes: Vec::new() });
    }

    /// Adds "did you mean" to the last diagnostic, with a fix that writes the name at `span`,
    /// when a candidate is near `written`.
    fn did_you_mean<'b>(&mut self, span: Span, written: &str, candidates: impl IntoIterator<Item = &'b str>) {
        let Some(near) = crate::suggest::closest(written, candidates) else { return };
        let d = self.out.last_mut().expect("a diagnostic to add to");
        d.message.push_str(&format!("; did you mean `{near}`?"));
        d.fixes.push(Fix { title: format!("Change to `{near}`"), edits: vec![(span, near.to_string())], safe: false });
    }

    /// A fix that declares something at the end of the file.
    fn declare_fix(&mut self, decl: String) {
        let text = &self.an.file(self.file).text;
        let at = text.len() as u32;
        let lead = if text.ends_with('\n') { "\n" } else { "\n\n" };
        let d = self.out.last_mut().expect("a diagnostic to add to");
        d.fixes.push(Fix {
            title: format!("Declare `{decl}`"),
            edits: vec![(Span { start: at, end: at }, format!("{lead}{decl}\n"))],
            safe: false,
        });
    }

    /// Subsystem members resolve like any other name: the file's package, then `use`.
    /// A component links (no diagnostic). Another kind of item is an error (N004), and so is
    /// a name that resolves to nothing (N005).
    fn subsystem(&mut self, members: &[Path]) {
        for m in members {
            match self.an.resolve_path(self.file, m) {
                Some(Sym::Item(id)) => {
                    let kind = &self.an.item(id).kind;
                    if !matches!(kind, ItemKind::Iface { kind: IfaceKind::Component, .. }) {
                        self.push(
                            m.span,
                            Severity::Error,
                            "N004",
                            format!(
                                "`{}` is {} `{}`, not a component: a subsystem lists components",
                                m.text(),
                                article(kind.keyword()),
                                kind.keyword()
                            ),
                        );
                    }
                }
                _ => self.push(
                    m.span,
                    Severity::Error,
                    "N005",
                    format!("`{0}` is not declared: declare `component {0}` and import it with `use`", m.text()),
                ),
            }
        }
    }

    /// N001: a `use` that names nothing in the project.
    fn uses(&mut self) {
        let fd = self.an.file(self.file);
        for u in &fd.parse.file.uses {
            if !self.an.use_resolves(u) {
                let path = u.path.iter().map(|n| n.text.as_str()).collect::<Vec<_>>().join("::");
                self.push(
                    u.span,
                    Severity::Error,
                    "N001",
                    format!("`use {path}`: no package or item has this path in the project"),
                );
            }
        }
    }

    /// N002: the same name declared twice in one package. A machine may share its enum's name.
    fn duplicates(&mut self) {
        let fd = self.an.file(self.file);
        let mut seen: HashMap<(String, bool), (FileId, Span)> = HashMap::new();
        for id in self.an.package_items(&fd.package) {
            let item = self.an.item(*id);
            let Some(n) = item.kind.name() else { continue };
            let machine = matches!(item.kind, ItemKind::Machine { .. });
            let key = (n.text.clone(), machine);
            match seen.get(&key) {
                Some((f, first)) if id.file == self.file => {
                    let where_ =
                        if *f == self.file { "above".to_string() } else { format!("in {}", file_name(self.an, *f)) };
                    let _ = first;
                    self.push(
                        n.span,
                        Severity::Error,
                        "N002",
                        format!("`{}` is already declared in this package ({where_})", n.text),
                    );
                }
                Some(_) => {}
                None => {
                    seen.insert(key, (id.file, n.span));
                }
            }
        }
        // Entry names are unique within a package (§8.1).
        let mut entries: HashMap<String, Span> = HashMap::new();
        for id in self.an.package_items(&fd.package) {
            for e in entries_of(&self.an.item(*id).kind) {
                if let Some(_first) = entries.get(&e.name.text) {
                    if id.file == self.file && !matches!(e.name.text.as_str(), "goal" | "skip") {
                        self.push(e.name.span, Severity::Warning, "N002", format!("clause name `{}` is used twice in this package; names identify clauses in reports and diffs", e.name.text));
                    }
                } else {
                    entries.insert(e.name.text.clone(), e.name.span);
                }
            }
        }
    }

    fn ty(&mut self, id: ItemId, t: &TypeExpr) {
        match &t.base {
            TypeRef::Tuple(xs) => {
                for x in xs {
                    self.ty(id, x);
                }
            }
            TypeRef::Path { path, args } => {
                for a in args {
                    self.ty(id, a);
                }
                let generic = ["List", "Set", "Map", "Option", "Result"].contains(&path.text().as_str());
                let found = if generic { None } else { self.an.resolve_path(self.file, path) };
                // A variant is found by its name alone, even another package's (`Err(Declined)`),
                // but it's a value: naming one doesn't declare the type.
                if let Some(Sym::Variant { item, .. }) = &found {
                    let of = self.an.item(*item).kind.name().map(|n| n.text.clone()).unwrap_or_default();
                    self.push(
                        path.span,
                        Severity::Error,
                        "N001",
                        format!("type `{0}` is not declared (`{0}` is a variant of `{of}`, not a type): declare it, or write `type {0}` for an opaque type", path.text()),
                    );
                }
                if !generic && found.is_none() {
                    let _ = id;
                    self.push(
                        path.span,
                        Severity::Error,
                        "N001",
                        format!(
                            "type `{0}` is not declared: declare it, or write `type {0}` for an opaque type",
                            path.text()
                        ),
                    );
                    if path.segs.len() == 1 {
                        let names = self.an.visible_names(self.file);
                        let generics = ["List", "Set", "Map", "Option", "Result"];
                        self.did_you_mean(path.span, &path.text(), names.into_iter().chain(generics));
                        self.declare_fix(format!("type {}", path.text()));
                    }
                }
            }
        }
        for a in &t.attrs {
            self.attr(a);
            // An attribute after a type is the type's (or its field's). One that isn't was most
            // likely written in front of the next `fn` or item, and attached to this type.
            self.attr_placement(a, "type");
        }
    }

    /// N007: an attribute after something it doesn't describe: `@calls` after a view's name,
    /// `@entry` after a `fn`. An attribute describes what it follows.
    fn attr_placement(&mut self, a: &Attr, ctx: &str) {
        // `@allow` describes whatever it follows.
        if a.name.text == "allow" {
            return;
        }
        let Some(v) = vocab().attribute(&a.name.text) else { return };
        if v.on.iter().any(|o| o == ctx || (ctx == "type" && o == "field")) {
            return;
        }
        let what = |o: &str| match o {
            "fn" => "an operation or action (`fn`)".to_string(),
            "type" => "a type".to_string(),
            "field" => "a field".to_string(),
            o if o.starts_with(['a', 'e', 'i', 'o', 'u']) => format!("an `{o}`"),
            o => format!("a `{o}`"),
        };
        let on: Vec<String> = v.on.iter().map(|o| what(o)).collect();
        let n = &a.name.text;
        let fix = if ctx == "type" {
            "an attribute attaches to what comes before it: write it after the name or signature it belongs to, not in front".to_string()
        } else if v.on.iter().any(|o| o == "fn") {
            format!("write it after the `fn`'s signature: `fn f() @{n}(…)`")
        } else if v.on.iter().any(|o| o == "type" || o == "field") {
            "write it after the type it constrains".to_string()
        } else {
            format!("write it after the `{0}`'s name: `{0} Name @{n}(…) {{ … }}`", v.on[0])
        };
        self.push(
            a.name.span,
            Severity::Error,
            "N007",
            format!("`@{}` describes {}, not {}: {fix}", a.name.text, on.join(" or "), what(ctx)),
        );
    }

    fn attr(&mut self, a: &Attr) {
        if vocab().attribute(&a.name.text).is_none() {
            self.push(
                a.name.span,
                Severity::Warning,
                "N001",
                format!("`@{}` is not a std attribute (see reference §14)", a.name.text),
            );
            self.did_you_mean(a.name.span, &a.name.text, vocab().attribute.iter().map(|x| x.name.as_str()));
        }
        if a.name.text == "allow" {
            self.allow(a);
        }
        if a.name.text == "unimplemented" {
            if unimplemented_level(a).is_none() {
                self.push(
                    a.span,
                    Severity::Error,
                    "N010",
                    "`@unimplemented` takes one level: `@unimplemented(info)`, `(warning)` or `(error)`".into(),
                );
            }
        } else if let Some(v) = vocab().attribute(&a.name.text).filter(|v| !v.values.is_empty()) {
            self.attr_values(a, &v.values);
        }
    }

    /// N010: an argument without a name must be one of the attribute's `values`
    /// (`@ordering(bogus)`).
    fn attr_values(&mut self, a: &Attr, values: &[String]) {
        for arg in a.args.as_deref().unwrap_or(&[]).iter().filter(|g| g.name.is_none()) {
            let given = match &arg.value.kind {
                ExprKind::Path(p) if p.segs.len() == 1 => Some(p.text()),
                _ => None,
            };
            if given.as_ref().is_some_and(|g| values.contains(g)) {
                continue;
            }
            let list: Vec<String> = values.iter().map(|v| format!("`{v}`")).collect();
            self.push(
                arg.value.span,
                Severity::Error,
                "N010",
                format!(
                    "`@{}` takes {}, not {}",
                    a.name.text,
                    list.join(", "),
                    given.map_or("this".into(), |g| format!("`{g}`"))
                ),
            );
        }
    }

    /// `@allow(lint, because: "…")`: one lint, by name, and the reason it doesn't apply (R003).
    fn allow(&mut self, a: &Attr) {
        let shape = "write `@allow(lint_name, because: \"why it doesn't apply here\")`";
        let args = a.args.as_deref().unwrap_or(&[]);
        match crate::lints::allow_target(a) {
            None => {
                self.push(a.span, Severity::Error, "N001", format!("`@allow` names the lint it allows first: {shape}"))
            }
            Some((span, name)) => {
                let known = crate::lints::find(&name);
                let is_code = known.is_some_and(|l| l.code == name);
                if known.is_none() || is_code {
                    let message = match known {
                        Some(l) => format!("`@allow` takes the lint's name, not its code: `{}`", l.name),
                        None => format!("no lint is called `{name}` (`assay lints` lists them)"),
                    };
                    self.push(span, Severity::Error, "N001", message);
                    match known {
                        Some(l) => {
                            let fix = Fix {
                                title: format!("Change to `{}`", l.name),
                                edits: vec![(span, l.name.to_string())],
                                safe: true,
                            };
                            if let Some(d) = self.out.last_mut() {
                                d.fixes.push(fix);
                            }
                        }
                        None => {
                            let bare = name.strip_prefix("assay::").unwrap_or(&name).to_string();
                            self.did_you_mean(span, &bare, crate::lints::LINTS.iter().map(|l| l.name));
                        }
                    }
                }
            }
        }
        let because = args.iter().find(|x| x.name.as_ref().is_some_and(|n| n.text == "because"));
        match because.map(|b| &b.value.kind) {
            Some(ExprKind::Str(s)) if !s.trim().is_empty() => {}
            Some(_) => self.push(
                because.expect("matched").value.span,
                Severity::Error,
                "R003",
                "`because:` takes the reason as text: `because: \"…\"`".into(),
            ),
            None => self.push(
                a.span,
                Severity::Error,
                "R003",
                format!("`@allow` needs a reason, so the next reader knows why the lint doesn't apply: {shape}"),
            ),
        }
        for x in args.iter().skip(1) {
            if let Some(n) = x.name.as_ref().filter(|n| n.text != "because") {
                self.push(n.span, Severity::Error, "N001", format!("`@allow` has no argument `{}:`; {shape}", n.text));
            } else if x.name.is_none() {
                self.push(
                    x.value.span,
                    Severity::Error,
                    "N001",
                    "`@allow` takes one lint; write one `@allow` per lint".to_string(),
                );
            }
        }
    }

    /// `@delivery(mode, send: op, receive: op)`, or `send: op, to: X.op` when messages leave
    /// through an external; `@ordering` orders what that pair carries (P001).
    fn delivery(&mut self, attrs: &[Attr], members: &[Member]) {
        let ops: Vec<&str> = members
            .iter()
            .filter_map(|m| if let Member::Fn(f) = m { Some(f.name.text.as_str()) } else { None })
            .collect();
        let sig = |n: &str| {
            members.iter().find_map(|m| if let Member::Fn(f) = m { (f.name.text == n).then_some(f) } else { None })
        };
        let d = attrs.iter().find(|a| a.name.text == "delivery");
        if let Some(d) = d {
            let shape = "`@delivery` names the operations a message goes through: `@delivery(at_least_once, send: publish, receive: next)`, or `send: deliver, to: Receivers.receive`";
            let args = d.args.as_deref().unwrap_or(&[]);
            let named = |k: &str| args.iter().find(|x| x.name.as_ref().is_some_and(|n| n.text == k));
            for x in args {
                if let Some(n) = x.name.as_ref().filter(|n| !["send", "receive", "to"].contains(&n.text.as_str())) {
                    self.push(
                        n.span,
                        Severity::Error,
                        "P001",
                        format!("`@delivery` has no argument `{}:`; {shape}", n.text),
                    );
                }
            }
            let (send, receive, to) = (named("send"), named("receive"), named("to"));
            if send.is_none() || receive.is_some() == to.is_some() {
                self.push(d.span, Severity::Error, "P001", shape.into());
            }
            for x in [send, receive].into_iter().flatten() {
                let own = matches!(&x.value.kind, ExprKind::Path(p) if p.segs.len() == 1 && ops.contains(&p.segs[0].text.as_str()));
                if !own {
                    let text = self.an.file(self.file).text[x.value.span.range()].to_string();
                    let have = ops.iter().map(|o| format!("`{o}`")).collect::<Vec<_>>().join(", ");
                    self.push(
                        x.value.span,
                        Severity::Error,
                        "P001",
                        format!("`{text}` is not an operation of this interface; it has {have}"),
                    );
                }
            }
            if let Some(x) = to {
                let found = match &x.value.kind {
                    ExprKind::Field(r, op) => match &r.kind {
                        ExprKind::Path(p) => match self.an.resolve_path(self.file, p) {
                            Some(Sym::Item(i))
                                if matches!(
                                    self.an.item(i).kind,
                                    ItemKind::Iface { kind: IfaceKind::External, .. }
                                ) =>
                            {
                                self.an.find_op(i, &op.text).map(|(o, f)| (o, f.clone()))
                            }
                            _ => None,
                        },
                        _ => None,
                    },
                    _ => None,
                };
                let text = self.an.file(self.file).text[x.value.span.range()].to_string();
                match found {
                    None => self.push(
                        x.value.span,
                        Severity::Error,
                        "P001",
                        format!("`to: {text}` must name an operation of an external: `to: Receivers.receive`"),
                    ),
                    // A message is the send's arguments the external's operation takes, by name.
                    Some((o, theirs)) => {
                        let send = send.and_then(|s| match &s.value.kind {
                            ExprKind::Path(p) if p.segs.len() == 1 => sig(&p.segs[0].text),
                            _ => None,
                        });
                        if let Some(send) = send {
                            for q in &theirs.params {
                                let want = self.an.resolve_type(o.file, &q.ty);
                                match send.params.iter().find(|p| p.name.text == q.name.text) {
                                    Some(p) if self.an.resolve_type(self.file, &p.ty) == want => {}
                                    Some(p) => {
                                        let got = self.an.resolve_type(self.file, &p.ty);
                                        self.push(x.value.span, Severity::Error, "P001", format!(
                                            "`{text}` takes `{}: {}`, but `{}` sends `{}: {}`: a message passes through unchanged",
                                            q.name.text, self.an.display(&want), send.name.text, p.name.text, self.an.display(&got)
                                        ));
                                    }
                                    None => self.push(x.value.span, Severity::Error, "P001", format!(
                                        "`{text}` takes `{}`, which `{}` doesn't send: a message is the send's arguments the receiving operation takes, by name",
                                        q.name.text, send.name.text
                                    )),
                                }
                            }
                        }
                    }
                }
            }
        }
        if let (Some(o), None) = (attrs.iter().find(|a| a.name.text == "ordering"), d) {
            self.push(
                o.span,
                Severity::Error,
                "P001",
                "`@ordering` orders what `@delivery` carries: add `@delivery(…, send: …, receive: …)`".into(),
            );
        }
    }

    fn item(&mut self, id: ItemId, item: &Item) {
        // Attributes before an item that isn't an interface or frame (checked with those).
        if !matches!(item.kind, ItemKind::Iface { .. } | ItemKind::Frame(_)) {
            let kw = self.an.file(self.file).text[item.kw_span.range()].to_string();
            for a in &item.attrs {
                self.attr(a);
                self.attr_placement(a, &kw);
            }
        }
        match &item.kind {
            ItemKind::Type { ty: Some(ty), .. } => self.ty(id, ty),
            ItemKind::Record { fields, .. } => fields.iter().for_each(|f| self.ty(id, &f.ty)),
            ItemKind::Enum { variants, .. } => {
                for v in variants {
                    v.tuple.iter().for_each(|t| self.ty(id, t));
                    v.fields.iter().for_each(|f| self.ty(id, &f.ty));
                }
            }
            ItemKind::Iface { members, kind, .. } => {
                let ctx = match kind {
                    IfaceKind::View => "view",
                    IfaceKind::Component => "component",
                    IfaceKind::Surface => "surface",
                    IfaceKind::Interface | IfaceKind::External => "interface",
                };
                for a in &item.attrs {
                    self.attr(a);
                    self.attr_placement(a, ctx);
                }
                self.delivery(&item.attrs, members);
                for m in members {
                    match m {
                        Member::Fn(f) => self.fn_sig(id, f),
                        Member::Param { ty, .. } => self.ty(id, ty),
                        Member::Effects(e) => self.effects(e),
                        Member::Provides(ps) => {
                            for p in ps {
                                match self.an.resolve_path(self.file, p) {
                                    Some(Sym::Item(i))
                                        if matches!(
                                            self.an.item(i).kind,
                                            ItemKind::Iface { kind: IfaceKind::Interface, .. }
                                        ) => {}
                                    Some(_) => self.push(
                                        p.span,
                                        Severity::Warning,
                                        "T001",
                                        format!("`{}` is not an interface", p.text()),
                                    ),
                                    None => self.push(
                                        p.span,
                                        Severity::Warning,
                                        "N001",
                                        format!("interface `{}` is not declared", p.text()),
                                    ),
                                }
                            }
                        }
                        Member::Uses(_) => {}
                    }
                }
            }
            ItemKind::Store { frames, .. } => {
                for f in frames {
                    self.frame(id, f);
                    self.one_key(f);
                }
            }
            ItemKind::Frame(f) => self.frame(id, f),
            ItemKind::Subsystem { members, .. } => self.subsystem(members),
            ItemKind::Laws(l) => self.laws(id, l, None),
            ItemKind::Invariants { tol, stmts } => self.stmts(id, stmts, tol.is_some(), false),
            ItemKind::Formula { target, stmts, .. } => {
                if self.an.resolve_path(self.file, target).is_none() {
                    self.push(
                        target.span,
                        Severity::Warning,
                        "N001",
                        format!("component `{}` is not declared", target.text()),
                    );
                }
                self.stmts(id, stmts, false, false)
            }
            ItemKind::Rules { stmts } => {
                self.stmts(id, stmts, false, true);
                for s in stmts {
                    if let Stmt::Entry(e) = s {
                        self.not_inside(&e.body);
                    }
                }
            }
            ItemKind::Budgets { stmts } => self.stmts(id, stmts, false, true),
            ItemKind::Bind { package, lang, entries, .. } => {
                crate::binding::check(self.an, package, lang, entries, &mut self.out)
            }
            ItemKind::Sketch { stmts, .. } => {
                for s in stmts {
                    match s {
                        Stmt::Fn(f) => self.fn_sig(id, f),
                        Stmt::Effects(e) => self.effects(e),
                        Stmt::Laws(inner) => {
                            if let ItemKind::Laws(l) = &inner.kind {
                                self.laws(id, l, Some(inner.span));
                            }
                        }
                        _ => {}
                    }
                }
                self.stmts(id, stmts, false, false);
            }
            _ => {}
        }
    }

    fn fn_sig(&mut self, id: ItemId, f: &FnSig) {
        for p in &f.params {
            self.ty(id, &p.ty);
        }
        if let Some(r) = &f.ret {
            self.ty(id, r);
        }
        for a in &f.attrs {
            self.attr(a);
            self.attr_placement(a, "fn");
        }
        if let Some(e) = &f.effects {
            self.effects(e);
        }
    }

    /// N011: a table has one key; the lowering would silently keep the last `@key` column.
    fn one_key(&mut self, f: &Frame) {
        let keys: Vec<_> = f.fields.iter().filter(|c| c.ty.attrs.iter().any(|a| a.name.text == "key")).collect();
        for c in keys.iter().skip(1) {
            self.push(
                c.name.span,
                Severity::Error,
                "N011",
                format!(
                    "a table has one key: `{}` and `{}` are both marked `@key` in `{}`",
                    keys[0].name.text, c.name.text, f.name.text
                ),
            );
        }
    }

    fn frame(&mut self, id: ItemId, f: &Frame) {
        for fl in &f.fields {
            self.ty(id, &fl.ty);
        }
        for a in &f.attrs {
            self.attr(a);
            self.attr_placement(a, "frame");
        }
    }

    fn effects(&mut self, e: &Effects) {
        for eff in &e.list {
            let name: Vec<&str> = eff.path.iter().map(|n| n.text.as_str()).collect();
            let full = name.join(".");
            let known = vocab().effect(&full).is_some()
                || (name.len() == 2 && matches!(name[1], "read" | "write") && self.is_store(name[0]));
            if !known {
                self.push(
                    eff.span,
                    Severity::Warning,
                    "N001",
                    format!("`{full}` is not a known effect (net, fs.read, db.write(T), clock, …; see reference §5.1)"),
                );
                if let (Some(a), Some(b)) = (eff.path.first(), eff.path.last()) {
                    self.did_you_mean(a.span.to(b.span), &full, vocab().effect.iter().map(|x| x.name.as_str()));
                }
            } else if name.len() == 2 && name[1] == "write" {
                self.store_tables(name[0], &eff.args);
            }
        }
    }

    /// The tables in `store.write(T, U.column)` are frames of that store.
    fn store_tables(&mut self, store: &str, args: &[Expr]) {
        let Some(Sym::Item(sid)) = self.an.resolve_name(self.file, store) else { return };
        let ItemKind::Store { frames, .. } = &self.an.item(sid).kind else { return };
        for a in args {
            let (table, column) = match &a.kind {
                ExprKind::Path(p) if p.segs.len() == 1 => (&p.segs[0], None),
                ExprKind::Field(r, c) => match &r.kind {
                    ExprKind::Path(p) if p.segs.len() == 1 => (&p.segs[0], Some(c)),
                    _ => continue,
                },
                _ => continue,
            };
            match frames.iter().find(|f| f.name.text == table.text) {
                None => self.push(
                    table.span,
                    Severity::Error,
                    "N001",
                    format!("store `{store}` has no table `{0}`: declare `frame {0} {{ … }}` in it", table.text),
                ),
                Some(f) => {
                    if let Some(c) = column {
                        if !f.fields.iter().any(|x| x.name.text == c.text) && f.open.is_none() {
                            self.push(
                                c.span,
                                Severity::Error,
                                "N001",
                                format!("table `{}` declares no column `{}`", table.text, c.text),
                            );
                        }
                    }
                }
            }
        }
    }

    /// N006: a member a draft (`..`) doesn't declare yet. Allowed; a hint shows what's left.
    fn draft_member(&mut self, n: &Name, owner: &str) {
        self.push(
            n.span,
            Severity::Hint,
            "N006",
            format!("`{}` isn't declared in `{owner}` yet: it ends with `..`, so this is allowed. Declare it when its type is known.", n.text),
        );
    }

    /// A path into the code (`plugins::manager`) must start at a declared name.
    fn code_path(&mut self, p: &Path) {
        if p.segs.len() < 2 || self.an.resolve_path(self.file, p).is_some() {
            return;
        }
        // A pattern (`Attribute*`) matches names; it doesn't refer to one.
        if p.segs.iter().any(|s| s.text.contains('*')) || self.an.file(self.file).text[p.span.range()].contains('*') {
            return;
        }
        if self.an.resolve_name(self.file, &p.segs[0].text).is_none() {
            self.push(
                p.segs[0].span,
                Severity::Error,
                "N001",
                format!("`{}` is not declared: a path into the code starts at a declared component", p.segs[0].text),
            );
        }
    }

    /// `not_inside(effect, scope: s)`: an effect of §5.1 and a scope of §14, the scope by name so
    /// the two can't be read the wrong way round (R002).
    fn not_inside(&mut self, e: &Expr) {
        let ExprKind::Call(f, args) = &e.kind else { return };
        let ExprKind::Path(p) = &f.kind else { return };
        if p.segs.len() != 1 || p.segs[0].text != "not_inside" {
            return;
        }
        let shape = "`not_inside` takes an effect, then the scope by name: `not_inside(await, scope: lock)`";
        let positional: Vec<&Expr> = args.iter().filter(|a| a.name.is_none()).map(|a| &a.value).collect();
        let mut scope = None;
        for a in args {
            match &a.name {
                Some(n) if n.text == "scope" => scope = Some(&a.value),
                Some(n) => self.push(
                    n.span,
                    Severity::Error,
                    "R002",
                    format!("`not_inside` has no argument `{}:`; {shape}", n.text),
                ),
                None => {}
            }
        }
        let (effect, scope) = match (positional.as_slice(), scope) {
            ([eff], Some(s)) => (Some(*eff), Some(s)),
            ([eff, s], None) => {
                let text = &self.an.file(self.file).text[s.span.range()];
                self.push(s.span, Severity::Error, "R002", format!("name the scope: `scope: {text}`; {shape}"));
                (Some(*eff), Some(*s))
            }
            _ => {
                self.push(e.span, Severity::Error, "R002", shape.into());
                (positional.first().copied(), scope)
            }
        };
        if let Some(x) = effect {
            let name = dotted(x).unwrap_or_else(|| self.an.file(self.file).text[x.span.range()].to_string());
            let parts: Vec<&str> = name.split('.').collect();
            let known = vocab().effect(&name).is_some()
                || (parts.len() == 2 && matches!(parts[1], "read" | "write") && self.is_store(parts[0]));
            if !known {
                self.push(
                    x.span,
                    Severity::Warning,
                    "N001",
                    format!(
                        "`{name}` is not a known effect (net, fs.read, db.write, await, blocks, …; see reference §5.1)"
                    ),
                );
                self.did_you_mean(x.span, &name, vocab().effect.iter().map(|x| x.name.as_str()));
            }
        }
        if let Some(x) = scope {
            let name = dotted(x).unwrap_or_else(|| self.an.file(self.file).text[x.span.range()].to_string());
            let parts: Vec<&str> = name.split('.').collect();
            let known = vocab().scope(&name).is_some()
                || (parts.len() == 2 && parts[1] == "transaction" && self.is_store(parts[0]));
            if !known {
                self.push(
                    x.span,
                    Severity::Warning,
                    "N001",
                    format!(
                        "`{name}` is not a scope: one of `lock`, `executor` or `<store>.transaction` (reference §14)"
                    ),
                );
                self.did_you_mean(x.span, &name, vocab().scope.iter().map(|x| x.name.as_str()));
            }
        }
    }

    fn is_store(&self, name: &str) -> bool {
        matches!(self.an.resolve_name(self.file, name), Some(Sym::Item(id)) if matches!(self.an.item(id).kind, ItemKind::Store { .. }))
    }

    fn laws(&mut self, id: ItemId, l: &Laws, _span: Option<Span>) {
        for b in &l.binders {
            if let Binder::Gen { ty, except, .. } = b {
                self.ty(id, ty);
                let bty = self.an.resolve_type(self.file, ty);
                for p in except {
                    if p.segs.len() > 1 {
                        self.code_path(p);
                        continue;
                    }
                    if p.last().text.contains('*') {
                        continue;
                    }
                    if let Some(Sym::Item(c)) = self.an.resolve_path(self.file, p) {
                        if let Ty::Iface(i) = bty {
                            if !does_provide(self.an, c, i) {
                                self.push(
                                    p.span,
                                    Severity::Warning,
                                    "L003",
                                    format!(
                                        "`{}` doesn't provide the binder's interface, so excluding it does nothing",
                                        p.text()
                                    ),
                                );
                            }
                        }
                    }
                }
            }
        }
        let has_tol = l.mods.iter().any(|m| matches!(m, Mod::Tol(_)));
        let mut sc = Scope::default();
        if let ItemKind::Sketch { .. } = self.an.item(id).kind {
            sc = self.an.scope_at(self.file, self.an.item(id).span.start as usize + 1);
            sc.locals.retain(|l| l.kind == LocalKind::Op);
        }
        for b in &l.binders {
            let ty = match b {
                Binder::Gen { ty, .. } => self.an.resolve_type(self.file, ty),
                Binder::Data { coll, .. } => self.an.elem(&self.an.expr_ty(self.file, coll, &sc)),
            };
            sc.locals.push(Local {
                name: b.name().text.clone(),
                ty,
                kind: LocalKind::GenBinder,
                def: b.name().span,
                file: self.file,
            });
        }
        for m in &l.mods {
            if let Mod::Given(gs) = m {
                self.an.given_bindings(self.file, gs, &mut sc);
            }
        }
        self.stmts_with(id, &l.stmts, has_tol, false, sc);
    }

    fn stmts(&mut self, id: ItemId, stmts: &[Stmt], default_tol: bool, lenient: bool) {
        let mut sc = Scope::default();
        if let ItemKind::Formula { .. } | ItemKind::Sketch { .. } = self.an.item(id).kind {
            // Start from the item's own scope (parameters, sketch functions).
            sc = self.an.scope_at(self.file, self.an.item(id).span.start as usize + 1);
            sc.locals.retain(|l| matches!(l.kind, LocalKind::Param | LocalKind::Op));
        }
        self.stmts_with(id, stmts, default_tol, lenient, sc);
    }

    fn stmts_with(&mut self, id: ItemId, stmts: &[Stmt], default_tol: bool, lenient: bool, mut sc: Scope) {
        for s in stmts {
            match s {
                Stmt::Let { name, ty, value, .. } => {
                    if let Some(t) = ty {
                        self.ty(id, t);
                    }
                    self.expr(value, &mut sc.clone(), lenient);
                    let t = match ty {
                        Some(t) => self.an.resolve_type(self.file, t),
                        None => self.an.expr_ty(self.file, value, &sc),
                    };
                    sc.locals.push(Local {
                        name: name.text.clone(),
                        ty: t,
                        kind: LocalKind::Let,
                        def: name.span,
                        file: self.file,
                    });
                }
                Stmt::Entry(e) => {
                    let mut sc = sc.clone();
                    sc.locals.extend(
                        self.an.formula_inputs(self.file, &self.an.item(id).kind, e).into_iter().map(|(l, _)| l),
                    );
                    for m in &e.mods {
                        if let Mod::Given(gs) = m {
                            self.an.given_bindings(self.file, gs, &mut sc);
                        }
                    }
                    for m in &e.mods {
                        match m {
                            Mod::Where(x) => self.expr(x, &mut sc.clone(), lenient),
                            Mod::Given(gs) => {
                                for g in gs {
                                    if let GivenValue::Eq(x) = &g.value {
                                        self.expr(x, &mut sc.clone(), lenient);
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                    self.expr(&e.body, &mut sc.clone(), lenient);
                    for p in e.except.iter().flatten() {
                        self.code_path(p);
                    }
                    if e.except.is_some() && e.because.is_none() {
                        self.push(
                            e.name.span,
                            Severity::Warning,
                            "R001",
                            "`except` needs a reason: add `because \"…\"`".into(),
                        );
                    }
                    if e.tol.is_none() && !default_tol {
                        self.float_eq(&e.body, &sc);
                    }
                    for a in &e.attrs {
                        self.attr(a);
                        self.attr_placement(a, "entry");
                    }
                }
                _ => {}
            }
        }
    }

    /// L001: `==` or `!=` between `f64` values with no tolerance.
    fn float_eq(&mut self, e: &Expr, sc: &Scope) {
        let mut found = None;
        assay_syntax::ast::walk_expr(e, &mut |x| {
            if found.is_some() {
                return;
            }
            if let ExprKind::Compare(xs, ops) = &x.kind {
                for (i, op) in ops.iter().enumerate() {
                    if matches!(op, CmpOp::Eq | CmpOp::Ne) {
                        let a = self.an.expr_ty(self.file, &xs[i], sc);
                        let b = self.an.expr_ty(self.file, &xs[i + 1], sc);
                        let f = |t: &Ty| matches!(t, Ty::Prim(p) if p == "f64");
                        if f(&a) && f(&b) {
                            found = Some(x.span);
                        }
                    }
                }
            }
        });
        if let Some(span) = found {
            self.push(
                span,
                Severity::Warning,
                "L001",
                "`f64` equality needs a tolerance: add `tol rel(…)` or `tol abs(…)` (or `tol exact`)".into(),
            );
        }
    }

    /// Checks names and members in an expression. `lenient`: rules and budgets name code.
    fn expr(&mut self, e: &Expr, sc: &mut Scope, lenient: bool) {
        match &e.kind {
            ExprKind::Path(p) if p.segs.len() == 1 => {
                let n = &p.segs[0].text;
                if !lenient && sc.lookup(n).is_none() && self.an.resolve_name(self.file, n).is_none() {
                    self.push(
                        p.span,
                        Severity::Warning,
                        "N001",
                        format!("`{n}` is not defined here (not a binder, `let`, item, variant or std name)"),
                    );
                    let locals: Vec<String> = sc.locals.iter().map(|l| l.name.clone()).collect();
                    let names = self.an.visible_names(self.file);
                    self.did_you_mean(p.span, n, locals.iter().map(String::as_str).chain(names));
                }
            }
            ExprKind::Path(p) => self.code_path(p),
            ExprKind::Field(r, n) => {
                self.expr(r, sc, lenient);
                let rt = self.an.expr_ty(self.file, r, sc);
                let ms = self.an.members(&rt, Ctx::Expr);
                if ms.partial && !ms.list.iter().any(|m| m.name == n.text) {
                    self.draft_member(n, &self.an.display(&rt));
                }
                if !ms.open && !matches!(rt, Ty::Unknown) && !ms.list.iter().any(|m| m.name == n.text) {
                    let names: Vec<String> = ms.list.iter().take(8).map(|m| format!("`{}`", m.name)).collect();
                    let has = if names.is_empty() {
                        "it declares none".to_string()
                    } else {
                        format!("it has {}", names.join(", "))
                    };
                    self.push(
                        n.span,
                        Severity::Error,
                        "N001",
                        format!("`{}` has no member `{}`; {has}", self.an.display(&rt), n.text),
                    );
                    self.did_you_mean(n.span, &n.text, ms.list.iter().map(|m| m.name.as_str()));
                }
            }
            ExprKind::RowField(n) => {
                if let Some(row) = &sc.row {
                    let ms = self.an.members(row, Ctx::Expr);
                    if ms.partial && !ms.list.iter().any(|m| m.name == n.text) {
                        self.draft_member(n, &self.an.display(row));
                    }
                    if !ms.open && !matches!(row, Ty::Unknown) && !ms.list.iter().any(|m| m.name == n.text) {
                        let names: Vec<String> = ms.list.iter().take(8).map(|m| format!("`{}`", m.name)).collect();
                        self.push(
                            n.span,
                            Severity::Error,
                            "N001",
                            format!(
                                "rows of `{}` have no field `{}`; they have {}",
                                self.an.display(row),
                                n.text,
                                names.join(", ")
                            ),
                        );
                        self.did_you_mean(n.span, &n.text, ms.list.iter().map(|m| m.name.as_str()));
                    }
                } else {
                    self.push(
                        n.span,
                        Severity::Warning,
                        "N001",
                        format!("`.{}` is a row field, which only means something inside `C where …`", n.text),
                    );
                }
            }
            ExprKind::Forall { var, coll, filter, body } => {
                self.expr(coll, sc, lenient);
                let t = self.an.elem(&self.an.expr_ty(self.file, coll, sc));
                let mut inner = sc.clone();
                inner.locals.push(Local {
                    name: var.text.clone(),
                    ty: t,
                    kind: LocalKind::Quantifier,
                    def: var.span,
                    file: self.file,
                });
                if let Some(f) = filter {
                    self.expr(f, &mut inner, lenient);
                }
                self.expr(body, &mut inner, lenient);
            }
            ExprKind::Filter(c, p) => {
                self.expr(c, sc, lenient);
                let mut inner = sc.clone();
                inner.row = Some(self.an.filter_row(self.file, c, sc));
                self.expr(p, &mut inner, lenient);
            }
            ExprKind::Implies(a, b) => {
                self.expr(a, sc, lenient);
                let mut inner = sc.clone();
                let off = b.span.start as usize;
                // Pattern bindings from the left side.
                let mut tmp = Scope { locals: inner.locals.clone(), row: inner.row.clone(), item: None };
                self.an.expr_scope(self.file, e, off, &mut tmp);
                inner.locals = tmp.locals;
                self.expr(b, &mut inner, lenient);
            }
            ExprKind::Call(f, args) => {
                // Named arguments are not names to resolve; `faults(X)` names externals.
                self.expr(f, sc, lenient);
                for a in args {
                    self.expr(&a.value, sc, lenient);
                }
            }
            ExprKind::Record { fields, .. } | ExprKind::Update(_, fields) => {
                if let ExprKind::Update(r, _) = &e.kind {
                    self.expr(r, sc, lenient);
                }
                for (_, v) in fields {
                    self.expr(v, sc, lenient);
                }
            }
            _ => {
                let mut kids = Vec::new();
                children(e, &mut kids);
                for k in kids {
                    self.expr(k, sc, lenient);
                }
            }
        }
    }
}

fn does_provide(an: &Analysis, component: ItemId, iface: ItemId) -> bool {
    if component == iface {
        return true;
    }
    if let ItemKind::Iface { members, .. } = &an.item(component).kind {
        for m in members {
            if let Member::Provides(ps) = m {
                for p in ps {
                    if let Some(Sym::Item(i)) = an.resolve_path(component.file, p) {
                        if i == iface {
                            return true;
                        }
                    }
                }
            }
        }
    }
    false
}

fn entries_of(k: &ItemKind) -> Vec<&Entry> {
    let stmts: &[Stmt] = match k {
        ItemKind::Laws(l) => &l.stmts,
        ItemKind::Invariants { stmts, .. } | ItemKind::Rules { stmts } | ItemKind::Budgets { stmts } => stmts,
        ItemKind::Formula { stmts, .. } | ItemKind::Sketch { stmts, .. } => stmts,
        _ => return Vec::new(),
    };
    let mut v = Vec::new();
    for s in stmts {
        match s {
            Stmt::Entry(e) => v.push(e),
            Stmt::Laws(inner) => v.extend(entries_of(&inner.kind)),
            _ => {}
        }
    }
    v
}

/// `net`, `db.write(T)` or `db.transaction` as the dotted name it stands for.
fn dotted(e: &Expr) -> Option<String> {
    match &e.kind {
        ExprKind::Path(p) if p.segs.len() == 1 => Some(p.segs[0].text.clone()),
        ExprKind::Field(r, n) => Some(format!("{}.{}", dotted(r)?, n.text)),
        ExprKind::Call(f, _) => dotted(f),
        _ => None,
    }
}

fn file_name(an: &Analysis, f: FileId) -> String {
    an.file(f).path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
}

fn article(word: &str) -> &'static str {
    if word.starts_with(['a', 'e', 'i', 'o', 'u']) {
        "an"
    } else {
        "a"
    }
}

/// The level an item's `@unimplemented(level)` gives its planned (`C001`) findings: `None` when
/// the attribute isn't one of `info`, `warning`, `error` as its only argument.
pub fn unimplemented_level(a: &Attr) -> Option<Severity> {
    let [arg] = a.args.as_deref()? else { return None };
    if arg.name.is_some() {
        return None;
    }
    let ExprKind::Path(p) = &arg.value.kind else { return None };
    match (p.segs.len(), p.segs[0].text.as_str()) {
        (1, "info") => Some(Severity::Info),
        (1, "warning") => Some(Severity::Warning),
        (1, "error") => Some(Severity::Error),
        _ => None,
    }
}
