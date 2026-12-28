//! Stubs: the Rust items a spec implies, ready to implement (`assay emit rust --stubs`); or
//! the same items as proxies for a subject in another language (`--driver CMD`), whose
//! operations go to that process over the driver protocol (spec/bindings/driver.md).

use crate::{free_sig, ident, short, sig, Defs, Options};
use assay_ir::{IfaceKind, Module, TypeBody};
use std::fmt::Write;

/// The records, enums, traits and component structs the module's checks use, with
/// `todo!()` bodies.
pub fn stubs(m: &Module, o: &Options) -> String {
    items(m, o, None)
}

/// The same items, each operation calling the subject `command` runs (in the crate's
/// directory) over the driver protocol. Values derive serde's traits through the runtime.
pub fn proxies(m: &Module, o: &Options, command: &str) -> String {
    items(m, o, Some(command))
}

fn items(m: &Module, _o: &Options, driver: Option<&str>) -> String {
    let d = Defs::new(m);
    let mut out = String::new();
    let package = m.checks.first().map(|c| c.origin.package.as_str()).unwrap_or("?");
    match driver {
        None => {
            let _ = writeln!(
                out,
                "//! Stubs for `{package}`, from `assay emit rust --stubs`: what the spec's checks call."
            );
            let _ = writeln!(out, "//! Implement each `todo!()`; the generated tests then run against this code.\n");
        }
        Some(cmd) => {
            let _ = writeln!(
                out,
                "//! Proxies for `{package}`, from `assay emit rust --driver`: what the spec's checks call,"
            );
            let _ = writeln!(out, "//! answered by `{cmd}` over the driver protocol. Don't edit; regenerate.\n");
            let _ = writeln!(
                out,
                "/// The subject: `ASSAY_DRIVER` replaces the command.\npub const SUBJECT: assay_runtime::driver::Subject = assay_runtime::driver::Subject {{\n    package: {package:?},\n    command: {cmd:?},\n    dir: env!(\"CARGO_MANIFEST_DIR\"),\n}};\n"
            );
        }
    }
    let derive = |extra: &str| {
        match driver {
        None => format!("#[derive({extra})]"),
        Some(_) => format!(
            "#[derive({extra}, assay_runtime::serde::Serialize, assay_runtime::serde::Deserialize)]\n#[serde(crate = \"assay_runtime::serde\")]"
        ),
    }
    };
    // An operation's body: `todo!()`, or a call to the subject.
    let body = |component: &str, op: &assay_ir::OpDef| -> String {
        let Some(_) = driver else { return "todo!()".into() };
        let args: Vec<String> = op
            .params
            .iter()
            .map(|p| format!("({:?}, assay_runtime::driver::wire(&{}))", p.name, ident(&p.name)))
            .collect();
        let what = if component.is_empty() { op.name.clone() } else { format!("{component}.{}", op.name) };
        let finish = if matches!(op.ret.ty, assay_ir::Type::Result { .. }) { "result" } else { "value" };
        let params = if component.is_empty() { "&()" } else { "self" };
        format!(
            "assay_runtime::driver::call(&SUBJECT, {component:?}, {params}, {:?}, vec![{}]).{finish}({what:?})",
            op.name,
            args.join(", ")
        )
    };
    let ty = |t: &assay_ir::TypeRef| d.rty(t).unwrap_or_else(|e| format!("() /* {e} */"));

    for t in &m.types {
        if let Some(doc) = &t.doc {
            for l in doc.lines() {
                let _ = writeln!(out, "/// {l}");
            }
        }
        let name = short(&t.name);
        match &t.def {
            TypeBody::Record { fields, .. } => {
                let _ = writeln!(out, "{}\npub struct {name} {{", derive("Clone, Debug, PartialEq"));
                for f in fields {
                    let _ = writeln!(out, "    pub {}: {},", ident(&f.name), ty(&f.ty));
                }
                let _ = writeln!(out, "}}\n");
            }
            TypeBody::Enum { variants } => {
                let _ = writeln!(out, "{}\npub enum {name} {{", derive("Clone, Debug, PartialEq"));
                for v in variants {
                    if !v.fields.is_empty() {
                        let fs: Vec<String> =
                            v.fields.iter().map(|f| format!("{}: {}", ident(&f.name), ty(&f.ty))).collect();
                        let _ = writeln!(out, "    {} {{ {} }},", v.name, fs.join(", "));
                    } else if !v.values.is_empty() {
                        let vs: Vec<String> = v.values.iter().map(&ty).collect();
                        let _ = writeln!(out, "    {}({}),", v.name, vs.join(", "));
                    } else {
                        let _ = writeln!(out, "    {},", v.name);
                    }
                }
                let _ = writeln!(out, "}}\n");
            }
            TypeBody::Opaque => {
                let _ =
                    writeln!(out, "{}\npub struct {name}; // opaque in the spec\n", derive("Clone, Debug, PartialEq"));
            }
        }
    }

    // A sketch's functions are free functions.
    for i in m.ifaces.iter().filter(|i| i.kind == IfaceKind::Sketch) {
        for op in &i.ops {
            let _ = writeln!(out, "pub {} {{\n    {}\n}}\n", free_sig(&d, op), body("", op));
        }
    }
    for i in m.ifaces.iter().filter(|i| !matches!(i.kind, IfaceKind::Component | IfaceKind::Sketch)) {
        if i.ops.iter().any(|o| o.is_async) {
            let _ = writeln!(out, "#[allow(async_fn_in_trait)]");
        }
        let _ = writeln!(out, "pub trait {} {{", short(&i.name));
        for op in &i.ops {
            let _ = writeln!(out, "    {};", sig(&d, op));
        }
        let _ = writeln!(out, "}}\n");
    }
    // A store's rows (§8.6): one struct per table, with its `Row` impl.
    for st in &m.stores {
        for t in &st.tables {
            let rt = crate::row_type(&t.name);
            let _ = writeln!(
                out,
                "/// A row of `{}.{}`.\n#[derive(Clone, Debug, PartialEq)]\npub struct {rt} {{",
                short(&st.name),
                t.name
            );
            for c in &t.columns {
                let _ = writeln!(out, "    pub {}: {},", ident(&c.name), ty(&c.ty));
            }
            let _ = writeln!(out, "}}\n");
            let unique: Vec<String> = t
                .columns
                .iter()
                .filter(|c| c.unique)
                .map(|c| format!("({:?}, format!(\"{{:?}}\", self.{}))", c.name, ident(&c.name)))
                .collect();
            let cols: Vec<String> = t
                .columns
                .iter()
                .map(|c| format!("            {:?} => Some(format!(\"{{:?}}\", self.{})),", c.name, ident(&c.name)))
                .collect();
            let _ = writeln!(
                out,
                "impl assay_runtime::Row for {rt} {{\n    const TABLE: &'static str = {:?};\n    fn key(&self) -> String {{\n        self.{}.clone()\n    }}\n    fn unique(&self) -> Vec<(&'static str, String)> {{\n        vec![{}]\n    }}\n    fn column(&self, name: &str) -> Option<String> {{\n        match name {{\n{}\n            _ => None,\n        }}\n    }}\n}}\n",
                t.name,
                ident(&t.key),
                unique.join(", "),
                cols.join("\n")
            );
        }
    }
    for c in m.ifaces.iter().filter(|i| i.kind == IfaceKind::Component) {
        let name = short(&c.name);
        // One type parameter per external it uses: the tests pass recording fakes.
        let exts: Vec<&str> = c
            .uses
            .iter()
            .filter(|u| d.iface(u).is_some_and(|i| i.kind == IfaceKind::External))
            .map(|u| short(u))
            .collect();
        let generics = if exts.is_empty() {
            String::new()
        } else {
            format!("<{}>", exts.iter().map(|e| format!("T{e}")).collect::<Vec<_>>().join(", "))
        };
        let bounds = if exts.is_empty() {
            String::new()
        } else {
            format!("<{}>", exts.iter().map(|e| format!("T{e}: {e}")).collect::<Vec<_>>().join(", "))
        };
        let mut fields: Vec<String> =
            c.params.iter().map(|p| format!("    pub {}: {},", ident(&p.name), ty(&p.ty))).collect();
        for e in &exts {
            fields.push(format!("    pub {}: T{e},", crate::snake(e)));
        }
        let mut stores: Vec<&str> = c.writes.iter().map(|w| short(&w.store)).collect();
        stores.sort();
        stores.dedup();
        for st in stores {
            fields.push(format!("    pub {}: assay_runtime::Db,", ident(st)));
        }
        // A component with state of its own and externals or a store is built with `new`.
        let built = crate::concurrent(&d, c) && (!exts.is_empty() || !c.writes.is_empty());
        // Through a driver, a component is its parameters: the subject builds its own.
        let comp_derive = if driver.is_some() && exts.is_empty() && c.writes.is_empty() {
            "#[derive(Clone, Debug, assay_runtime::serde::Serialize)]\n#[serde(crate = \"assay_runtime::serde\")]"
        } else if built {
            "/// Holds state between calls (it is shared, or carries messages): add it as more fields,\n/// and set them in `new`, which the tests build it with."
        } else if crate::concurrent(&d, c) {
            "/// Holds state between calls (it is shared, or carries messages): add it as more fields;\n/// the tests fill the parameters and leave the rest to `Default`.\n#[derive(Debug, Default)]"
        } else {
            "#[derive(Clone, Debug)]"
        };
        if fields.is_empty() {
            let _ = writeln!(out, "{comp_derive}\npub struct {name} {{}}\n");
        } else {
            let _ = writeln!(out, "{comp_derive}\npub struct {name}{generics} {{\n{}\n}}\n", fields.join("\n"));
        }
        if built {
            let args: Vec<String> =
                fields.iter().map(|f| f.trim().trim_start_matches("pub ").trim_end_matches(',').to_string()).collect();
            let names: Vec<&str> = args.iter().map(|a| a.split(':').next().unwrap_or("").trim()).collect();
            let _ = writeln!(
                out,
                "impl{bounds} {name}{generics} {{\n    pub fn new({}) -> Self {{\n        {name} {{ {} }}\n    }}\n}}\n",
                args.join(", "),
                names.join(", ")
            );
        }
        for prov in &c.provides {
            let Some(iface) = d.iface(prov) else { continue };
            let _ = writeln!(out, "impl{bounds} {} for {name}{generics} {{", short(&iface.name));
            for op in &iface.ops {
                let b = if driver.is_some() && (!exts.is_empty() || !c.writes.is_empty()) {
                    "todo!(\"a component with a store or externals isn't driven yet\")".to_string()
                } else {
                    body(name, op)
                };
                let _ = writeln!(out, "    {} {{\n        {b}\n    }}", sig(&d, op));
            }
            let _ = writeln!(out, "}}\n");
        }
        if c.provides.is_empty() && !c.writes.is_empty() {
            let _ = writeln!(
                out,
                "impl{bounds} {name}{generics} {{\n    /// One unit of background work; `false` when there was none.\n    pub async fn step(&self) -> bool {{\n        todo!()\n    }}\n}}\n"
            );
        }
    }
    out.trim_end().to_string() + "\n"
}
