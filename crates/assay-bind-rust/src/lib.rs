//! The Rust binding (spec/bindings/rust.md): how a spec's names map to Rust, the stubs that
//! mapping implies, and the emitter that turns the core IR into `#[test]`s over
//! `assay-runtime`.
//!
//! The mapping, in short:
//! - a `record` is a struct with public fields of the same names; an `enum` is an enum with
//!   the same variants (positional values as tuple variants, named ones as struct variants);
//!   both derive `Clone` and `Debug`;
//! - an `interface` is a trait; each operation is a `&self` method taking numbers and `bool`
//!   by value and everything else by reference; a fallible operation returns `Result`;
//! - a `component` is a struct whose public fields are its parameters (none: a unit-like
//!   struct written `Name {}`), deriving `Debug`, implementing the traits it provides;
//! - `f64`, `i32`, `i64`, `u32`, `u64`, `bool` are themselves; `string` and `id` are
//!   `String`; `decimal` is `assay_runtime::Dec`; `List`, `Set`, `Map`, `Option`, `Result`
//!   are `Vec`, `BTreeSet`, `BTreeMap`, `Option`, `Result`. Units are erased.
//!
//! Every name is the spec's own, found at the root of the crate under test unless the `bind`
//! block gives its path ([`Options::paths`]).

pub mod conform;
pub mod draft;
mod emit;
pub mod facts;
mod stubs;

pub use emit::{emit, Emitted};
pub use stubs::{proxies, stubs};

pub(crate) use assay_ir::short;

use assay_ir::{IfaceDef, Module, OpDef, Type, TypeDef, TypeRef};
use std::collections::HashMap;

/// What the binding needs to know about the code.
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// The crate under test, as `use`d by the tests (`pricing`).
    pub krate: String,
    /// Names the `bind` block maps elsewhere: the spec's name and its Rust path
    /// (`("BlackScholes", "pricing::models::Bs")`). The rest are at the crate root.
    pub paths: Vec<(String, String)>,
    /// Components bound with `module(…)`: the spec's name and the module's path. They aren't
    /// types, so `assay conform` probes the module's import and each operation as a function.
    pub modules: Vec<(String, String)>,
    /// What the code doesn't have yet (`assay conform`): an item by its short name, or one of
    /// its fields, variants or operations. Checks that need them are emitted as planned.
    pub planned: Vec<(String, Option<String>)>,
}

impl Options {
    pub fn new(krate: impl Into<String>) -> Self {
        Options { krate: krate.into(), paths: Vec::new(), modules: Vec::new(), planned: Vec::new() }
    }

    /// `use` lines for the bound names: each path under the spec's name, so the code may name
    /// and place its items as it likes. `crate::` means the crate under test.
    pub(crate) fn imports(&self) -> String {
        let mut out = String::new();
        for (name, path) in &self.paths {
            let path = match path.strip_prefix("crate::") {
                Some(rest) => format!("{}::{rest}", self.krate),
                None => path.clone(),
            };
            out.push_str(&format!("use {path} as {};\n", ident(name)));
        }
        out
    }
}

const KEYWORDS: &[&str] = &[
    "abstract", "as", "async", "await", "become", "box", "break", "const", "continue", "do", "dyn", "else", "enum",
    "extern", "false", "final", "fn", "for", "gen", "if", "impl", "in", "let", "loop", "macro", "match", "mod", "move",
    "mut", "override", "priv", "pub", "ref", "return", "static", "struct", "trait", "true", "try", "type", "typeof",
    "unsafe", "unsized", "use", "virtual", "where", "while", "yield",
];

/// A Rust identifier for a spec name: appends `_` for keywords that cannot be raw identifiers
/// (`crate`, `self`, `Self`, `super`), and uses `r#` for other Rust keywords.
pub(crate) fn ident(name: &str) -> String {
    match name {
        "crate" | "self" | "Self" | "super" => format!("{name}_"),
        _ if KEYWORDS.contains(&name) => format!("r#{name}"),
        _ => name.to_string(),
    }
}

/// Names the emitted tests use for their own locals.
const RESERVED: &[&str] = &["case", "w", "tol", "cfg", "before"];

/// A Rust local for a spec variable (a binder, `let`, quantifier or pattern variable): like
/// [`ident`], with a `_` after names the emitted tests use for themselves.
pub(crate) fn local(name: &str) -> String {
    if RESERVED.contains(&name) {
        format!("{name}_")
    } else {
        ident(name)
    }
}

pub(crate) fn snake(name: &str) -> String {
    let mut out = String::new();
    for (i, ch) in name.chars().enumerate() {
        if ch.is_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.extend(ch.to_lowercase());
        } else {
            out.push(ch);
        }
    }
    out
}

/// Converts a `snake_case` name to `PascalCase`.
pub(crate) fn pascal(s: &str) -> String {
    let mut out = String::new();
    let mut up = true;
    for ch in s.chars() {
        if ch == '_' {
            up = true;
        } else if up {
            out.extend(ch.to_uppercase());
            up = false;
        } else {
            out.push(ch);
        }
    }
    out
}

/// The module's definitions by short name.
pub(crate) struct Defs<'a> {
    pub types: HashMap<String, &'a TypeDef>,
    pub ifaces: HashMap<String, &'a IfaceDef>,
}

impl<'a> Defs<'a> {
    pub fn new(m: &'a Module) -> Defs<'a> {
        Defs {
            types: m.types.iter().map(|t| (short(&t.name).to_string(), t)).collect(),
            ifaces: m.ifaces.iter().map(|i| (short(&i.name).to_string(), i)).collect(),
        }
    }

    pub fn ty(&self, name: &str) -> Option<&'a TypeDef> {
        self.types.get(short(name)).copied()
    }

    pub fn iface(&self, name: &str) -> Option<&'a IfaceDef> {
        self.ifaces.get(short(name)).copied()
    }

    /// The Rust type for a spec type.
    pub fn rty(&self, t: &TypeRef) -> Result<String, String> {
        Ok(match &t.ty {
            Type::Prim { name } => match name.as_str() {
                "f64" | "i32" | "i64" | "u32" | "u64" | "bool" => name.clone(),
                "string" | "id" => "String".into(),
                "bytes" => "Vec<u8>".into(),
                "decimal" => "assay_runtime::Dec".into(),
                "date" => "assay_runtime::Date".into(),
                "()" => "()".into(),
                other => return Err(format!("no Rust mapping for `{other}` yet")),
            },
            Type::Named { name } => short(name).to_string(),
            Type::List { of } => format!("Vec<{}>", self.rty(of)?),
            Type::Set { of } => format!("std::collections::BTreeSet<{}>", self.rty(of)?),
            Type::Map { key, value } => {
                format!("std::collections::BTreeMap<{}, {}>", self.rty(key)?, self.rty(value)?)
            }
            Type::Option { of } => format!("Option<{}>", self.rty(of)?),
            Type::Result { ok, err } => format!("Result<{}, {}>", self.rty(ok)?, self.rty(err)?),
            Type::Tuple { items } => {
                let xs: Result<Vec<_>, _> = items.iter().map(|i| self.rty(i)).collect();
                let xs = xs?;
                if xs.len() == 1 {
                    format!("({},)", xs[0])
                } else {
                    format!("({})", xs.join(", "))
                }
            }
            Type::Iface { name } => format!("Box<dyn {}>", short(name)),
            // A relation: the row's key.
            Type::Row { .. } => "String".into(),
            Type::Unknown { text } => return Err(format!("unknown type `{text}`")),
        })
    }

    /// Passed by value (numbers and `bool`); everything else is passed by reference.
    pub fn by_value(t: &TypeRef) -> bool {
        matches!(&t.ty, Type::Prim { name } if ["f64", "i32", "i64", "u32", "u64", "bool", "()"].contains(&name.as_str()))
    }
}

/// Whether a component is shared between threads or carries messages (its own `@concurrency`
/// or `@delivery`, or that of an interface it provides). Such a component holds state beyond
/// its parameters: it derives `Default` instead of `Clone`, and the tests build it with
/// `C::default()`, then set its parameters.
pub(crate) fn concurrent(d: &Defs, c: &IfaceDef) -> bool {
    let stateful = |p: &assay_ir::Promises| p.sharing.is_some() || p.linearizable.is_some() || p.delivery.is_some();
    stateful(&c.promises) || c.provides.iter().filter_map(|p| d.iface(p)).any(|i| stateful(&i.promises))
}

fn fn_sig(d: &Defs, op: &OpDef, receiver: bool) -> String {
    let ty = |t: &TypeRef| d.rty(t).unwrap_or_else(|e| format!("() /* {e} */"));
    let mut ps: Vec<String> = Vec::with_capacity(op.params.len() + usize::from(receiver));
    if receiver {
        ps.push("&self".into());
    }
    for p in &op.params {
        let t = ty(&p.ty);
        let arg = match &p.ty.ty {
            _ if Defs::by_value(&p.ty) => format!("{}: {t}", ident(&p.name)),
            Type::List { of } => format!("{}: &[{}]", ident(&p.name), ty(of)),
            _ if t == "Vec<u8>" => format!("{}: &[u8]", ident(&p.name)),
            _ if t == "String" => format!("{}: &str", ident(&p.name)),
            _ => format!("{}: &{t}", ident(&p.name)),
        };
        ps.push(arg);
    }
    let ret = ty(&op.ret);
    let asy = if op.is_async { "async " } else { "" };
    let ret = if ret == "()" { String::new() } else { format!(" -> {ret}") };
    format!("{asy}fn {}({}){ret}", ident(&op.name), ps.join(", "))
}

/// An operation's method signature: `&self`, numbers and `bool` by value, a list as a slice,
/// text as `&str`, anything else by reference.
pub(crate) fn sig(d: &Defs, op: &OpDef) -> String {
    fn_sig(d, op, true)
}

/// A free function's signature (a sketch's operation, with no `&self`).
pub(crate) fn free_sig(d: &Defs, op: &OpDef) -> String {
    fn_sig(d, op, false)
}

/// `orders` → `OrdersRow`: the Rust type of a stored table's rows.
pub(crate) fn row_type(table: &str) -> String {
    format!("{}Row", pascal(table))
}

/// `Payments.charge` → `PaymentsCharge`: the Rust type of a recorded call.
pub(crate) fn call_type(external: &str, op: &str) -> String {
    format!("{}{}", short(external), pascal(op))
}

#[cfg(test)]
mod tests {
    use super::*;
    use assay_ir::{FieldDef, Promises};

    fn empty_defs<'a>(m: &'a Module) -> Defs<'a> {
        Defs::new(m)
    }

    fn empty_module() -> Module {
        Module {
            checks: Vec::new(),
            types: Vec::new(),
            ifaces: Vec::new(),
            stores: Vec::new(),
            machines: Vec::new(),
            notes: Vec::new(),
        }
    }

    #[test]
    fn ident_handles_non_raw_and_raw_keywords() {
        assert_eq!(ident("crate"), "crate_");
        assert_eq!(ident("self"), "self_");
        assert_eq!(ident("Self"), "Self_");
        assert_eq!(ident("super"), "super_");
        assert_eq!(ident("type"), "r#type");
        assert_eq!(ident("abstract"), "r#abstract");
        assert_eq!(ident("override"), "r#override");
        assert_eq!(ident("gen"), "r#gen");
        assert_eq!(ident("normal"), "normal");
    }

    #[test]
    fn sig_omits_trailing_comma_for_zero_params() {
        let m = empty_module();
        let d = empty_defs(&m);
        let op = OpDef {
            name: "next".into(),
            params: Vec::new(),
            ret: TypeRef::of(Type::Prim { name: "i64".into() }),
            fallible: false,
            is_async: true,
            promises: Promises::default(),
        };
        assert_eq!(sig(&d, &op), "async fn next(&self) -> i64");
        assert_eq!(free_sig(&d, &op), "async fn next() -> i64");

        let op1 = OpDef {
            name: "echo".into(),
            params: vec![FieldDef { name: "x".into(), ty: TypeRef::of(Type::Prim { name: "i64".into() }) }],
            ret: TypeRef::of(Type::Prim { name: "()".into() }),
            fallible: false,
            is_async: false,
            promises: Promises::default(),
        };
        assert_eq!(sig(&d, &op1), "fn echo(&self, x: i64)");
        assert_eq!(free_sig(&d, &op1), "fn echo(x: i64)");
    }

    #[test]
    fn rty_emits_one_element_tuple_with_trailing_comma() {
        let m = empty_module();
        let d = empty_defs(&m);
        let t = TypeRef::of(Type::Tuple { items: vec![TypeRef::of(Type::Prim { name: "i64".into() })] });
        assert_eq!(d.rty(&t).unwrap(), "(i64,)");
        let t2 = TypeRef::of(Type::Tuple {
            items: vec![
                TypeRef::of(Type::Prim { name: "i64".into() }),
                TypeRef::of(Type::Prim { name: "bool".into() }),
            ],
        });
        assert_eq!(d.rty(&t2).unwrap(), "(i64, bool)");
    }
}
