//! Conformance (reference §5.2, §13): does the code have what the spec declares, in a shape
//! the tests can use? [`shim`] writes one small function, a *probe*, per thing to check: that
//! a type exists, has a field, builds from its fields, provides an interface, answers an
//! operation the way the emitted tests call it. Compiled against the crate, each error lands
//! in one probe, and [`classify`] reads it back as *planned* (the code lacks it: rustc can't
//! find it) or *doesn't conform* (it's there, in another shape). A probe with no error conforms.
//!
//! The probes call the code exactly as the emitted tests do, so "conforms" means the tests
//! will compile against it: any shape that accepts those calls conforms.

use crate::{concurrent, ident, short, sig, snake, Defs, Options};
use assay_ir::{IfaceDef, IfaceKind, Module, OpDef, StoreDef, TableDef, Type, TypeBody, TypeDef, TypeRef};
use std::fmt::Write;

/// The generated crate source and what each of its probes checks.
#[derive(Clone, Debug)]
pub struct Shim {
    pub code: String,
    pub probes: Vec<Probe>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Probe {
    /// The spec item, by qualified name (`examples::pricing::options::Pricer`).
    pub item: String,
    /// The field, variant, operation, parameter or provided interface, if the probe is about one.
    pub member: Option<String>,
    pub kind: ProbeKind,
    /// Its lines in [`Shim::code`], from 1, inclusive.
    pub lines: (usize, usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProbeKind {
    /// The bound path's `use` line.
    Import,
    Exists,
    Field,
    Variant,
    /// A `match` naming every variant: an error means the code has more.
    Exhaustive,
    /// Built from its fields or parameters as the tests build it.
    Build,
    /// Clone and Debug, which the tests need.
    Derives,
    Op,
    Provides,
    /// A component providing a `linearizable` interface is `Send + Sync`: its calls run on
    /// threads that share one.
    Threads,
    /// ... and its operations aren't `async`: the threads call them directly.
    Blocking,
    /// The model of a `linearizable` interface has `Default` and `Debug`: it's built fresh for
    /// every order tried, and its state is shown.
    Model,
    /// A store row implements `assay_runtime::Row`.
    RowImpl,
}

/// One compiler error, as much of it as classification needs.
#[derive(Clone, Debug)]
pub struct CompileError {
    pub code: Option<String>,
    pub message: String,
    /// The primary span's first line in the shim.
    pub line: usize,
    /// The primary span's label (`expected `bool`, found `f64``), if any.
    pub label: Option<String>,
    /// The other spans' labels (`arguments to this method are incorrect`).
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    /// Declared, and the code doesn't have it yet (`C001`).
    Planned,
    /// The code has it, in a shape the tests can't use (`C004`).
    Differs,
    /// The code has more than the spec says (an enum's extra variants): a coverage note.
    More,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Finding {
    pub item: String,
    pub member: Option<String>,
    pub status: Status,
    pub message: String,
}

struct W<'a> {
    d: Defs<'a>,
    code: String,
    probes: Vec<Probe>,
    n: usize,
    /// Short names of items found missing: probes of them, or that mention them, are left out.
    skip: Vec<String>,
    /// Short names of components bound to a module: not types, so probed as functions of it.
    modules: Vec<String>,
}

impl W<'_> {
    fn line(&self) -> usize {
        self.code.lines().count() + 1
    }

    fn skipped(&self, item: &str, text: &str) -> bool {
        self.skip.iter().any(|n| n == short(item) || mentions(text, n))
    }

    fn probe(&mut self, item: &str, member: Option<&str>, kind: ProbeKind, body: impl FnOnce(&str) -> String) {
        self.n += 1;
        let name = format!("p{}", self.n);
        let text = body(&name);
        if self.skipped(item, &text) {
            return;
        }
        let start = self.line();
        self.code.push_str(&text);
        if !text.ends_with('\n') {
            self.code.push('\n');
        }
        let end = self.line() - 1;
        self.code.push('\n');
        self.probes.push(Probe { item: item.into(), member: member.map(Into::into), kind, lines: (start, end) });
    }

    fn ty(&self, t: &TypeRef) -> Option<String> {
        self.d.rty(t).ok()
    }

    /// The type of an argument as the tests pass it: numbers and `bool` by value, the rest by
    /// reference (`&Vec<T>`, `&String`, which coerce to `&[T]` and `&str`).
    fn arg_ty(&self, t: &TypeRef) -> Option<String> {
        let r = self.ty(t)?;
        Some(if Defs::by_value(t) { r } else { format!("&{r}") })
    }
}

/// Probes for every item `m` defines (lower it with `assay_ir::lower_all`).
pub fn shim(m: &Module, o: &Options) -> Shim {
    shim_without(m, o, &[])
}

/// Like [`shim`], leaving out the items `skip` names (qualified) and every probe that mentions
/// one. rustc stops at names it can't resolve before it checks types, so a first pass finds
/// what's missing and a second, without it, finds what differs.
pub fn shim_without(m: &Module, o: &Options, skip: &[String]) -> Shim {
    let skip = skip.iter().map(|q| short(q).to_string()).collect();
    let mut w = W {
        d: Defs::new(m),
        code: String::new(),
        probes: Vec::new(),
        n: 0,
        skip,
        modules: o.modules.iter().map(|(n, _)| n.clone()).collect(),
    };
    prelude(&mut w, m, o);
    for t in &m.types {
        type_probes(&mut w, t);
    }
    for (st, t, q) in row_items(m) {
        row_probes(&mut w, st, t, &q);
    }
    for i in &m.ifaces {
        match i.kind {
            IfaceKind::Interface => interface_probes(&mut w, i),
            IfaceKind::External => external_probes(&mut w, i),
            IfaceKind::Component => component_probes(&mut w, i),
            IfaceKind::Sketch => {
                for op in &i.ops {
                    sketch_probe(&mut w, op, &i.name);
                }
            }
            _ => {}
        }
    }
    Shim { code: w.code, probes: w.probes }
}

/// The crate header and the bound paths' `use` lines, each on a line of its own.
fn prelude(w: &mut W, m: &Module, o: &Options) {
    let package = m
        .types
        .first()
        .map(|t| t.name.as_str())
        .or(m.ifaces.first().map(|i| i.name.as_str()))
        .or(m.stores.first().map(|s| s.name.as_str()))
        .unwrap_or("");
    let _ = writeln!(
        w.code,
        "//! Generated by `assay conform` for `{}`: one probe per thing the spec declares. Don't edit.\n\
         #![allow(dead_code, unused_imports, unused_variables, unreachable_code, non_snake_case, non_camel_case_types, clippy::all)]\n\
         use {}::*;",
        package.rsplit_once("::").map_or("", |(p, _)| p),
        o.krate
    );
    // Bound paths: each on a line of its own, so an unresolved one names its item.
    for (name, path) in o.paths.iter().chain(&o.modules) {
        let path = match path.strip_prefix("crate::") {
            Some(rest) => format!("{}::{rest}", o.krate),
            None if path == "crate" => o.krate.clone(),
            None => path.clone(),
        };
        let item = m
            .types
            .iter()
            .map(|t| &t.name)
            .chain(m.ifaces.iter().map(|i| &i.name))
            .find(|q| short(q) == name)
            .cloned()
            .or_else(|| row_items(m).into_iter().find(|(_, _, q)| short(q) == name).map(|(_, _, q)| q))
            .unwrap_or_else(|| name.clone());
        if w.skip.contains(name) {
            continue;
        }
        let start = w.line();
        let _ = writeln!(w.code, "use {path} as {};", ident(name));
        w.probes.push(Probe { item, member: None, kind: ProbeKind::Import, lines: (start, start) });
    }
    w.code.push('\n');
}

/// Every table of every store, with the qualified name of its row type (`pkg::OrdersRow`).
fn row_items(m: &Module) -> Vec<(&StoreDef, &TableDef, String)> {
    let mut out = Vec::new();
    for st in &m.stores {
        let pkg = st.name.rsplit_once("::").map_or("", |(p, _)| p);
        for t in &st.tables {
            let rt = crate::row_type(&t.name);
            out.push((st, t, if pkg.is_empty() { rt } else { format!("{pkg}::{rt}") }));
        }
    }
    out
}

/// A stored table's row (spec/bindings/rust.md): the type exists, each column is a public
/// field of the spec's type and nothing else is, and it implements `assay_runtime::Row`. What
/// `Row` says (table, key, unique columns) needs a row to ask; see [`row_tests`].
fn row_probes(w: &mut W, _st: &StoreDef, t: &TableDef, q: &str) {
    let name = short(q).to_string();
    w.probe(q, None, ProbeKind::Exists, |p| format!("fn {p}(_: &{name}) {{}}"));
    let mut all = true;
    let mut params = Vec::new();
    for c in &t.columns {
        let Some(ft) = w.ty(&c.ty) else {
            all = false;
            continue;
        };
        let field = ident(&c.name);
        w.probe(q, Some(&c.name), ProbeKind::Field, |p| format!("fn {p}(x: &{name}) -> &{ft} {{\n    &x.{field}\n}}"));
        params.push((field, ft));
    }
    if all {
        let ps = params.iter().map(|(f, t)| format!("{f}: {t}")).collect::<Vec<_>>().join(", ");
        let fs = params.iter().map(|(f, _)| f.as_str()).collect::<Vec<_>>().join(", ");
        w.probe(q, None, ProbeKind::Build, |p| format!("fn {p}({ps}) -> {name} {{\n    {name} {{ {fs} }}\n}}"));
    }
    w.probe(q, None, ProbeKind::RowImpl, |p| {
        format!("fn {p}() {{\n    fn is<T: assay_runtime::Row>() {{}}\n    is::<{name}>();\n}}")
    });
}

/// A value for a column of type `t`, distinct for each `n`, as a Rust expression; `None` if
/// this can't write one (an enum with no plain variant, an opaque type).
fn sample(m: &Module, t: &TypeRef, col: &str, n: usize) -> Option<String> {
    sample_at(m, t, col, n, 0)
}

fn sample_at(m: &Module, t: &TypeRef, col: &str, n: usize, depth: usize) -> Option<String> {
    Some(match &t.ty {
        // A relation column is the related row's key, as text.
        Type::Row { .. } => format!("{col:?}.to_string()"),
        Type::Prim { name } => match name.as_str() {
            "string" | "id" => format!("{col:?}.to_string()"),
            "i32" | "i64" | "u32" | "u64" => format!("{}", n + 1),
            "f64" => format!("{}.5", n + 1),
            "bool" => "true".into(),
            "decimal" => format!("assay_runtime::Dec::new({}, 0)", n + 1),
            "bytes" => "Vec::new()".into(),
            "date" => "assay_runtime::Date::ymd(2000, 1, 1).expect(\"a date\")".into(),
            _ => return None,
        },
        Type::Option { .. } => "None".into(),
        Type::List { .. } | Type::Set { .. } | Type::Map { .. } => "Default::default()".into(),
        Type::Named { name } => {
            let d = m.types.iter().find(|d| short(&d.name) == short(name))?;
            match &d.def {
                TypeBody::Enum { variants } => {
                    let v = variants.iter().find(|v| v.fields.is_empty() && v.values.is_empty())?;
                    format!("{}::{}", short(name), ident(&v.name))
                }
                // The record's own Build probe guarantees exactly these public fields.
                TypeBody::Record { fields, open: false } if depth < 4 => {
                    let fs: Option<Vec<String>> = fields
                        .iter()
                        .map(|f| Some(format!("{}: {}", ident(&f.name), sample_at(m, &f.ty, &f.name, n, depth + 1)?)))
                        .collect();
                    format!("{} {{ {} }}", short(name), fs?.join(", "))
                }
                _ => return None,
            }
        }
        _ => return None,
    })
}

/// What a row says about itself, which only a row can answer: its table's name, its key and its
/// `@unique` columns. `Row::TABLE` is a `const`, but `key` and `unique` are methods, and a
/// `const` can't call a trait method or compare two strings on stable Rust. So this is a crate
/// with one `#[test]` per row that builds one (each column a distinct sample value) and prints a
/// line `ASSAY-ROW\titem\tmember\tmessage` for each answer that differs from the spec. A row
/// whose probes found something (`skip`, qualified names) is left out, and so is one with a
/// column this can't make a sample for: the second list says which, and why.
pub fn row_tests(m: &Module, o: &Options, skip: &[String]) -> (Option<String>, Vec<String>) {
    let mut left_out = Vec::new();
    let skip: Vec<String> = skip.iter().map(|q| short(q).to_string()).collect();
    let mut w = W { d: Defs::new(m), code: String::new(), probes: Vec::new(), n: 0, skip, modules: Vec::new() };
    prelude(&mut w, m, o);
    w.code.push_str(
        "fn assay_ask<T>(f: impl FnOnce() -> T) -> Result<T, String> {\n    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).map_err(|e| {\n        e.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| e.downcast_ref::<String>().cloned()).unwrap_or_else(|| \"a panic\".into())\n    })\n}\n\n",
    );
    let mut any = false;
    for (n, (_, t, q)) in row_items(m).into_iter().enumerate() {
        let name = short(&q).to_string();
        let Some(key) = t.columns.iter().position(|c| c.name == t.key) else { continue };
        if w.skip.contains(&name) {
            continue;
        }
        let mut why = None;
        let samples: Vec<String> = t
            .columns
            .iter()
            .enumerate()
            .filter_map(|(i, c)| match sample(m, &c.ty, &c.name, i) {
                Some(s) => Some(format!("{}: {s}", ident(&c.name))),
                None => {
                    why.get_or_insert(format!("column `{}` has a type this can't write a value for", c.name));
                    None
                }
            })
            .collect();
        if let Some(why) = why {
            left_out.push(format!("`{name}`: table, key and unique not checked: {why}"));
            continue;
        }
        // The key as text: the string itself, or the number.
        let expect = match &t.columns[key].ty.ty {
            Type::Prim { name } if name == "string" || name == "id" => format!("{:?}.to_string()", t.key),
            Type::Prim { name } if ["i32", "i64", "u32", "u64"].contains(&name.as_str()) => {
                format!("\"{}\".to_string()", key + 1)
            }
            _ => {
                left_out.push(format!(
                    "`{name}`: table, key and unique not checked: its key `{}` isn't a string, id or integer",
                    t.key
                ));
                continue;
            }
        };
        let mut unique: Vec<&str> = t.columns.iter().filter(|c| c.unique).map(|c| c.name.as_str()).collect();
        unique.sort();
        let list = unique.iter().map(|u| format!("{u:?}")).collect::<Vec<_>>().join(", ");
        // Each answer is asked inside `catch_unwind`: a row whose `key()` panics (a `todo!()`)
        // is one finding for that row, never an aborted run or a silent pass.
        let text = format!(
            r#"#[test]
fn row{n}() {{
    use assay_runtime::Row;
    let row = {name} {{ {fields} }};
    let say = |member: &str, msg: String| println!("ASSAY-ROW\t{q}\t{{member}}\t{{msg}}");
    match assay_ask(|| <{name} as Row>::TABLE) {{
        Ok(t) if t != {table:?} => say("table", format!("its table is `{{t}}`; the spec says `{table}`")),
        Ok(_) => {{}}
        Err(p) => say("table", format!("`Row::TABLE` panicked: {{p}}")),
    }}
    match assay_ask(|| row.key()) {{
        Ok(k) if k != {expect} => say("key", format!("its key is not the column `{key}`: `key()` gave {{k:?}}")),
        Ok(_) => {{}}
        Err(p) => say("key", format!("`key()` panicked: {{p}}")),
    }}
    match assay_ask(|| {{
        let mut u: Vec<String> = row.unique().into_iter().map(|(c, _)| c.to_string()).collect();
        u.sort();
        u
    }}) {{
        Ok(u) => {{
            let want: Vec<&str> = vec![{list}];
            let want: Vec<String> = want.into_iter().map(String::from).collect();
            if u != want {{
                say("unique", format!("its `unique()` names {{u:?}}; the spec's `@unique` columns are {{want:?}}"));
            }}
        }}
        Err(p) => say("unique", format!("`unique()` panicked: {{p}}")),
    }}
}}
"#,
            fields = samples.join(", "),
            table = t.name,
            key = t.key,
        );
        if w.skipped(&q, &text) {
            continue;
        }
        w.code.push_str(&text);
        any = true;
    }
    (any.then_some(w.code), left_out)
}

fn type_probes(w: &mut W, t: &TypeDef) {
    let name = short(&t.name).to_string();
    let q = t.name.as_str();
    w.probe(q, None, ProbeKind::Exists, |p| format!("fn {p}(_: &{name}) {{}}"));
    match &t.def {
        TypeBody::Record { fields, open } => {
            let mut all = true;
            let mut params = Vec::new();
            for f in fields {
                let Some(ft) = w.ty(&f.ty) else {
                    all = false;
                    continue;
                };
                let field = ident(&f.name);
                w.probe(q, Some(&f.name), ProbeKind::Field, |p| {
                    format!("fn {p}(x: &{name}) -> &{ft} {{\n    &x.{field}\n}}")
                });
                params.push((field, ft));
            }
            // An open record (`..`) may have more fields, so the tests don't build one.
            if all && !*open {
                let ps = params.iter().map(|(f, t)| format!("{f}: {t}")).collect::<Vec<_>>().join(", ");
                let fs = params.iter().map(|(f, _)| f.as_str()).collect::<Vec<_>>().join(", ");
                w.probe(q, None, ProbeKind::Build, |p| format!("fn {p}({ps}) -> {name} {{\n    {name} {{ {fs} }}\n}}"));
            }
            derives(w, q, &name);
        }
        TypeBody::Enum { variants } => {
            let mut arms = Vec::new();
            for v in variants {
                let vn = &v.name;
                let rv = ident(vn);
                if !v.fields.is_empty() {
                    let fs: Option<Vec<(String, String)>> =
                        v.fields.iter().map(|f| Some((ident(&f.name), w.ty(&f.ty)?))).collect();
                    let Some(fs) = fs else { continue };
                    let ps = fs.iter().map(|(f, t)| format!("{f}: {t}")).collect::<Vec<_>>().join(", ");
                    let init = fs.iter().map(|(f, _)| f.as_str()).collect::<Vec<_>>().join(", ");
                    w.probe(q, Some(vn), ProbeKind::Variant, |p| {
                        format!("fn {p}({ps}) -> {name} {{\n    {name}::{rv} {{ {init} }}\n}}")
                    });
                    arms.push(format!("{name}::{rv} {{ .. }} => {{}}"));
                } else if !v.values.is_empty() {
                    let ts: Option<Vec<String>> = v.values.iter().map(|t| w.ty(t)).collect();
                    let Some(ts) = ts else { continue };
                    let ps = ts.iter().enumerate().map(|(i, t)| format!("a{i}: {t}")).collect::<Vec<_>>().join(", ");
                    let args = (0..ts.len()).map(|i| format!("a{i}")).collect::<Vec<_>>().join(", ");
                    w.probe(q, Some(vn), ProbeKind::Variant, |p| {
                        format!("fn {p}({ps}) -> {name} {{\n    {name}::{rv}({args})\n}}")
                    });
                    arms.push(format!("{name}::{rv}(..) => {{}}"));
                } else {
                    w.probe(q, Some(vn), ProbeKind::Variant, |p| {
                        format!("fn {p}() -> {name} {{\n    {name}::{rv}\n}}")
                    });
                    arms.push(format!("{name}::{rv} => {{}}"));
                }
            }
            if arms.len() == variants.len() && !arms.is_empty() {
                let arms = arms.join("\n        ");
                w.probe(q, None, ProbeKind::Exhaustive, |p| {
                    format!("fn {p}(x: &{name}) {{\n    match x {{\n        {arms}\n    }}\n}}")
                });
            }
            derives(w, q, &name);
        }
        TypeBody::Opaque => {}
    }
}

fn derives(w: &mut W, q: &str, name: &str) {
    w.probe(q, None, ProbeKind::Derives, |p| {
        format!("fn {p}() {{\n    fn is<T: Clone + std::fmt::Debug>() {{}}\n    is::<{name}>();\n}}")
    });
}

/// A call as the tests make it: `recv.op(args)`, or `op(args)` for a free function.
fn call(w: &W, recv: Option<&str>, op: &OpDef) -> Option<(String, String, String)> {
    let mut ps = Vec::new();
    let mut args = Vec::new();
    for (i, p) in op.params.iter().enumerate() {
        ps.push(format!("a{i}: {}", w.arg_ty(&p.ty)?));
        args.push(format!("a{i}"));
    }
    let ret = w.ty(&op.ret)?;
    let target = match recv {
        Some(r) => format!("{r}.{}", ident(&op.name)),
        None => ident(&op.name),
    };
    let wait = if op.is_async { ".await" } else { "" };
    Some((ps.join(", "), format!("{target}({}){wait}", args.join(", ")), ret))
}

fn interface_probes(w: &mut W, i: &IfaceDef) {
    let name = short(&i.name).to_string();
    let q = i.name.as_str();
    w.probe(q, None, ProbeKind::Exists, |p| format!("fn {p}<T: {name} + ?Sized>() {{}}"));
    for op in &i.ops {
        let Some((ps, body, ret)) = call(w, Some("s"), op) else { continue };
        let asy = if op.is_async { "async " } else { "" };
        let comma = if ps.is_empty() { "" } else { ", " };
        w.probe(q, Some(&op.name), ProbeKind::Op, |p| {
            format!("{asy}fn {p}<T: {name}>(s: &T{comma}{ps}) -> {ret} {{\n    {body}\n}}")
        });
    }
}

/// The tests implement an external with a recording fake, so its trait must take the methods
/// the spec declares, with the stubs' signatures, and require no others.
fn external_probes(w: &mut W, i: &IfaceDef) {
    let name = short(&i.name).to_string();
    let q = i.name.as_str();
    w.probe(q, None, ProbeKind::Exists, |p| format!("fn {p}<T: {name} + ?Sized>() {{}}"));
    if w.skip.contains(&name) {
        return;
    }
    // The impl is one probe for the item; each method a probe of its own line.
    let fake = format!("Fake{name}");
    let start = w.line();
    let _ = writeln!(w.code, "struct {fake};\nimpl {name} for {fake} {{");
    w.probes.push(Probe { item: q.into(), member: None, kind: ProbeKind::Build, lines: (start, start + 1) });
    for op in &i.ops {
        let text = sig(&w.d, op);
        if w.skipped(q, &text) {
            continue;
        }
        let l = w.line();
        let _ = writeln!(w.code, "    {text} {{ unimplemented!() }}");
        w.probes.push(Probe { item: q.into(), member: Some(op.name.clone()), kind: ProbeKind::Op, lines: (l, l) });
    }
    w.code.push_str("}\n\n");
}

/// A component bound to a module isn't a type: the import line (probed with the bound paths)
/// says the module is there, and each operation is called as a function of it.
fn module_probes(w: &mut W, c: &IfaceDef) {
    let name = short(&c.name).to_string();
    for op in &c.ops {
        let Some((ps, _, ret)) = call(w, None, op) else { continue };
        let args = (0..op.params.len()).map(|i| format!("a{i}")).collect::<Vec<_>>().join(", ");
        let wait = if op.is_async { ".await" } else { "" };
        let asy = if op.is_async { "async " } else { "" };
        let body = format!("{}::{}({args}){wait}", ident(&name), ident(&op.name));
        w.probe(&c.name, Some(&op.name), ProbeKind::Op, |p| format!("{asy}fn {p}({ps}) -> {ret} {{\n    {body}\n}}"));
    }
}

fn component_probes(w: &mut W, c: &IfaceDef) {
    let name = short(&c.name).to_string();
    if w.modules.contains(&name) {
        return module_probes(w, c);
    }
    let q = c.name.as_str();
    let exts: Vec<&str> = c
        .uses
        .iter()
        .filter(|u| w.d.iface(u).is_some_and(|i| i.kind == IfaceKind::External))
        .map(|u| short(u))
        .collect();
    let generics = if exts.is_empty() {
        String::new()
    } else {
        format!("<{}>", exts.iter().map(|e| format!("T{e}: {e}")).collect::<Vec<_>>().join(", "))
    };
    let args = if exts.is_empty() {
        String::new()
    } else {
        format!("<{}>", exts.iter().map(|e| format!("T{e}")).collect::<Vec<_>>().join(", "))
    };
    let ty = format!("{name}{args}");
    w.probe(q, None, ProbeKind::Exists, |p| format!("fn {p}{generics}(_: &{ty}) {{}}"));

    // Built as the tests build it.
    let mut fields: Vec<(String, String)> = Vec::new();
    let mut ok = true;
    for p in &c.params {
        match w.ty(&p.ty) {
            Some(t) => fields.push((ident(&p.name), t)),
            None => ok = false,
        }
    }
    for e in &exts {
        fields.push((snake(e), format!("T{e}")));
    }
    let mut stores: Vec<&str> = c.writes.iter().map(|s| short(&s.store)).collect();
    stores.sort();
    stores.dedup();
    for s in stores {
        fields.push((ident(s), "assay_runtime::Db".into()));
    }
    if ok {
        let ps = fields.iter().map(|(f, t)| format!("{f}: {t}")).collect::<Vec<_>>().join(", ");
        let names = fields.iter().map(|(f, _)| f.as_str()).collect::<Vec<_>>().join(", ");
        let body = if concurrent(&w.d, c) && (!exts.is_empty() || !c.writes.is_empty()) {
            format!("{name}::new({names})")
        } else if concurrent(&w.d, c) {
            let sets: String = c.params.iter().map(|p| format!(" x.{0} = {0};", ident(&p.name))).collect();
            format!("{{ let mut x = {name}::default();{sets} x }}")
        } else {
            format!("{name} {{ {names} }}")
        };
        w.probe(q, None, ProbeKind::Build, |p| format!("fn {p}{generics}({ps}) -> {ty} {{\n    {body}\n}}"));
    }
    for i in &c.provides {
        let iname = short(i).to_string();
        w.probe(q, Some(i), ProbeKind::Provides, |p| {
            format!("fn {p}{generics}() {{\n    fn is<T: {iname} + ?Sized>() {{}}\n    is::<{ty}>();\n}}")
        });
        linearizable_probes(w, c, i, &generics, &ty);
    }
}

/// What `@concurrency(shared, linearizable: M)` asks of a component providing the interface
/// `i` (spec/bindings/rust.md): the component is `Send + Sync` and its operations are
/// synchronous, and `M` is `Default` (and `Debug`). The model runs on one thread, so it need
/// not be `Send` or `Sync`. Rustc's own error for each lands in generated test code, far from
/// the component; a probe each reads back as `C004` naming the component.
fn linearizable_probes(w: &mut W, c: &IfaceDef, i: &str, generics: &str, ty: &str) {
    let Some(def) = w.d.iface(i) else { return };
    let Some(model) = def.promises.linearizable.clone() else { return };
    let q = c.name.as_str();
    let ops: Vec<OpDef> = def.ops.iter().filter(|o| !o.is_async).cloned().collect();
    if short(&model) == short(&c.name) {
        w.probe(q, Some(i), ProbeKind::Model, |p| {
            format!("fn {p}() {{\n    fn is<T: Default + std::fmt::Debug>() {{}}\n    is::<{ty}>();\n}}")
        });
    } else {
        w.probe(q, Some(&format!("{i}: Send + Sync")), ProbeKind::Threads, |p| {
            format!("fn {p}{generics}() {{\n    fn is<T: Send + Sync>() {{}}\n    is::<{ty}>();\n}}")
        });
    }
    for op in ops {
        let Some((ps, body, _)) = call(w, Some("x"), &op) else { continue };
        let comma = if ps.is_empty() { "" } else { ", " };
        w.probe(q, Some(&op.name), ProbeKind::Blocking, |p| {
            format!(
                "fn {p}{generics}(x: &{ty}{comma}{ps}) {{\n    fn shown<T: std::fmt::Debug>(_: &T) {{}}\n    shown(&{body});\n}}"
            )
        });
    }
}

fn sketch_probe(w: &mut W, op: &OpDef, sketch: &str) {
    let Some((ps, body, ret)) = call(w, None, op) else { return };
    let asy = if op.is_async { "async " } else { "" };
    // The sketch's functions are items of the package: qualify by the package, not the sketch.
    let q = match sketch.rsplit_once("::") {
        Some((pkg, _)) => format!("{pkg}::{}", op.name),
        None => op.name.clone(),
    };
    w.probe(&q, None, ProbeKind::Op, |p| format!("{asy}fn {p}({ps}) -> {ret} {{\n    {body}\n}}"));
}

/// rustc's codes for "can't find it": the code lacks what the probe names.
const MISSING: &[&str] = &[
    "E0405", "E0412", "E0422", "E0425", "E0432", "E0433", "E0599", "E0609", "E0560", "E0407", "E0026", "E0531", "E0532",
];

/// Reads compiler errors back as findings, one per item or member at most. Probes without
/// errors conform. An item the code lacks hides what its members' probes say.
pub fn classify(shim: &Shim, errors: &[CompileError]) -> Vec<Finding> {
    let names: Vec<&str> = shim.probes.iter().map(|p| short(&p.item)).collect();
    let mut out: Vec<Finding> = Vec::new();
    for e in errors {
        let Some(probe) = shim.probes.iter().find(|p| p.lines.0 <= e.line && e.line <= p.lines.1) else { continue };
        let code = e.code.as_deref().unwrap_or("");
        let named = backticked(&e.message);
        let own = short(&probe.item);
        // A missing name that is another spec item is reported at that item.
        if MISSING.contains(&code) {
            if let Some(n) = named.first() {
                let n = n.trim_start_matches("&").rsplit("::").next().unwrap_or(n);
                if n != own
                    && names.contains(&n)
                    && probe.member.as_deref() != Some(n)
                    && probe.kind != ProbeKind::Provides
                {
                    continue;
                }
            }
        }
        let (member, status, message) = match (probe.kind, code) {
            (ProbeKind::Import, _) => (None, Status::Planned, format!("the binding's path doesn't resolve ({}): planned, or the binding is stale", e.message)),
            (ProbeKind::Exists, c) if MISSING.contains(&c) => (None, Status::Planned, format!("`{own}` isn't in the code yet")),
            (ProbeKind::Field, c) if MISSING.contains(&c) => (probe.member.clone(), Status::Planned, format!("`{own}` has no field `{}` yet", probe.member.as_deref().unwrap_or("?"))),
            (ProbeKind::Variant, c) if MISSING.contains(&c) => (probe.member.clone(), Status::Planned, format!("`{own}` has no variant `{}` yet", probe.member.as_deref().unwrap_or("?"))),
            (ProbeKind::Op, c) if MISSING.contains(&c) => match &probe.member {
                Some(m) => (Some(m.clone()), Status::Planned, format!("`{own}` has no operation `{m}` yet")),
                None => (None, Status::Planned, format!("`{own}` isn't in the code yet")),
            },
            (ProbeKind::Provides, "E0277") => (probe.member.clone(), Status::Planned, format!("`{own}` doesn't provide `{}` yet", short(probe.member.as_deref().unwrap_or("?")))),
            (ProbeKind::Threads, "E0277") => {
                // rustc reports `Send` and `Sync` separately; one finding says what's missing.
                let mut lacks: Vec<&str> = Vec::new();
                for x in errors.iter().filter(|x| probe.lines.0 <= x.line && x.line <= probe.lines.1) {
                    for (text, bound) in [("sent between threads", "Send"), ("shared between threads", "Sync")] {
                        if x.message.contains(text) && !lacks.contains(&bound) {
                            lacks.push(bound);
                        }
                    }
                }
                let what = if lacks.is_empty() { "`Send` and `Sync`".to_string() } else { lacks.iter().map(|b| format!("`{b}`")).collect::<Vec<_>>().join(" and ") };
                (probe.member.clone(), Status::Differs, format!("`{own}` isn't {what}, which `linearizable` needs: its operations are called from several threads at once ({})", e.message))
            }
            (ProbeKind::Model, "E0277") => (probe.member.clone(), Status::Differs, format!("the model `{own}` must implement `Default` and `Debug`: a fresh one is built for every order tried ({})", e.message)),
            (ProbeKind::Blocking, "E0277") => {
                let m = probe.member.as_deref().unwrap_or("?");
                if e.message.contains("Future") {
                    (probe.member.clone(), Status::Differs, format!("`{own}.{m}` is `async`, which `linearizable` doesn't allow: its operations must be synchronous"))
                } else {
                    (probe.member.clone(), Status::Differs, format!("`{own}.{m}` returns a type without `Debug`, which the tests print ({})", e.message))
                }
            }
            (ProbeKind::Build, "E0560") => {
                let m = named.get(1).cloned();
                (m.clone(), Status::Planned, format!("`{own}` has no field `{}` yet", m.as_deref().unwrap_or("?")))
            }
            (ProbeKind::Build, "E0063") => (None, Status::Differs, format!("`{own}` has fields the spec doesn't declare, so the tests can't build one ({})", e.message)),
            (ProbeKind::Build, "E0046") => (None, Status::Differs, format!("`{own}` requires operations the spec doesn't declare, so the tests' recording fake can't implement it ({})", e.message)),
            (ProbeKind::RowImpl, c) if MISSING.contains(&c) => (None, Status::Differs, format!("`{own}` can't implement `assay_runtime::Row`: the crate doesn't depend on `assay-runtime` (add it to the crate's `[dependencies]`)")),
            (ProbeKind::RowImpl, "E0277") => (None, Status::Differs, format!("`{own}` doesn't implement `assay_runtime::Row`: the store reads and writes its rows through it, so (as for `Clone + Debug`) it can't wait")),
            (ProbeKind::Exhaustive, "E0004") => (None, Status::More, format!("`{own}` has variants the spec doesn't declare ({})", e.message)),
            (ProbeKind::Derives, "E0277") => (None, Status::Differs, format!("`{own}` must implement `Clone` and `Debug`: the tests copy and print values")),
            (ProbeKind::Field, "E0616") => (probe.member.clone(), Status::Differs, format!("`{own}`'s field `{}` is private: the tests read it", probe.member.as_deref().unwrap_or("?"))),
            (ProbeKind::Build, "E0451") => (None, Status::Differs, format!("`{own}` has private fields, so the tests can't build one ({})", e.message)),
            (_, c) if MISSING.contains(&c) => continue,
            (ProbeKind::Op, "E0308") => {
                let what = match &probe.member {
                    Some(m) => format!("`{own}.{m}`"),
                    None => format!("`{own}`"),
                };
                let args = e.notes.iter().any(|n| n.contains("arguments to this"));
                let message = match (e.label.as_deref().and_then(expected_found), args) {
                    (Some((code, tests)), true) => format!("{what} takes `{code}` where the tests pass `{tests}` (spec/bindings/rust.md: numbers and `bool` by value, the rest by reference)"),
                    (Some((spec, code)), false) => format!("{what} returns `{code}`; the spec says `{spec}`"),
                    (None, _) => format!("{what} doesn't match the spec: {}", e.message),
                };
                (probe.member.clone(), Status::Differs, message)
            }
            (ProbeKind::Field, "E0308") if probe.member.is_some() => {
                let m = probe.member.clone().unwrap_or_default();
                let message = match e.label.as_deref().and_then(expected_found) {
                    Some((spec, code)) => format!("`{own}.{m}` is `{}` in the code; the spec says `{}`", code.trim_start_matches('&'), spec.trim_start_matches('&')),
                    None => format!("`{own}.{m}` doesn't have the type the spec says: {}", e.message),
                };
                (Some(m), Status::Differs, message)
            }
            _ => {
                let what = match &probe.member {
                    Some(m) => format!("`{own}.{m}`"),
                    None => format!("`{own}`"),
                };
                let label = e.label.as_deref().map(|l| format!(" ({l})")).unwrap_or_default();
                (probe.member.clone(), Status::Differs, format!("{what} doesn't match the spec: {}{label}", e.message))
            }
        };
        if out.iter().any(|f| f.item == probe.item && f.member == member) {
            continue;
        }
        out.push(Finding { item: probe.item.clone(), member, status, message });
    }
    // What a missing item's members say is noise; so is a record that can't be built because
    // a field it has differs or is missing, once the field says so.
    let gone: Vec<String> =
        out.iter().filter(|f| f.member.is_none() && f.status == Status::Planned).map(|f| f.item.clone()).collect();
    let by_member: Vec<String> = out.iter().filter(|f| f.member.is_some()).map(|f| f.item.clone()).collect();
    out.retain(|f| {
        if f.member.is_some() {
            return !gone.contains(&f.item);
        }
        !(f.status == Status::Differs && by_member.contains(&f.item) && f.message.contains("doesn't match the spec"))
    });
    out
}

/// `expected `&bool`, found `&f64`` → (`bool`, `f64`): what the spec says, what the code has.
fn expected_found(label: &str) -> Option<(String, String)> {
    let b = backticked(label);
    let (e, f) = (b.first()?, b.get(1)?);
    Some((e.to_string(), f.to_string()))
}

/// Whether `text` uses `name` as an identifier.
fn mentions(text: &str, name: &str) -> bool {
    let id = |c: char| c.is_alphanumeric() || c == '_';
    text.match_indices(name).any(|(i, _)| {
        let before = text[..i].chars().next_back();
        let after = text[i + name.len()..].chars().next();
        !before.is_some_and(id) && !after.is_some_and(id)
    })
}

/// The names in backticks in a rustc message, in order.
fn backticked(m: &str) -> Vec<String> {
    m.split('`').skip(1).step_by(2).map(str::to_string).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mentions_whole_identifiers() {
        assert!(mentions("fn p(x: &Hedger) {}", "Hedger"));
        assert!(!mentions("fn p(x: &HedgerX) {}", "Hedger"));
        assert!(!mentions("fn p(x: &MyHedger) {}", "Hedger"));
    }

    #[test]
    fn backticks() {
        assert_eq!(backticked("struct `Box` has no field named `w`"), vec!["Box", "w"]);
    }
}
