//! Facts about code, and the `rules` and `effects` checked against them (reference §5.1, §9).
//!
//! A binding reads the code it names into [`Facts`]: each function, what it refers to in the
//! code, the effects it has itself (a call into the network, a `.await`), and the scopes it
//! opens (a lock held, a database transaction, an async body run by an executor). The model
//! is the same for every language; [`rules::check`] checks a spec's `rules` entries and
//! `effects` lines against it, without knowing which language the facts came from.
//!
//! What a function does through a call is followed when the call is static (a function, an
//! inherent method, a trait method on a known type). A call through a trait object or a
//! generic bound isn't followed: what it does is the interface's business, checked at each
//! implementation against the interface's own `effects`.

pub mod coverage;
pub mod rules;

use serde::{Deserialize, Serialize};

/// What a binding read from the code.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Facts {
    /// The binding language (`rust`).
    pub language: String,
    /// The code's own name for itself (the crate), so bound paths can be read against it.
    pub package: String,
    /// The types and traits the code declares.
    pub items: Vec<CodeItem>,
    /// Every function and method, tests left out.
    pub functions: Vec<Function>,
    /// What the binding could not read, and what it did instead (a module it couldn't find
    /// counts as private).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    /// Modules whose items the binding couldn't place (the index doesn't know the `mod`, say a
    /// macro made it). Their items count as private for everything but the coverage minimum, which
    /// counts them as public so they can't lift it (fail closed).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unread_modules: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CodeKind {
    Type,
    Trait,
}

/// How far code outside the crate can name an item: its **effective** visibility. It is the
/// declared one, narrowed by each private `mod` around it, and widened again by a `pub use`
/// that can be reached from outside. A crate with no library has no public items.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Visibility {
    /// `pub`.
    Public,
    /// `pub(crate)`, `pub(super)`, `pub(in path)`.
    Crate,
    /// No modifier, or `pub(self)`. Also an implementation of another crate's trait
    /// (`Display::fmt`): it is no API of its own and is covered with its type.
    #[default]
    Private,
}

impl Visibility {
    pub fn as_str(self) -> &'static str {
        match self {
            Visibility::Public => "pub",
            Visibility::Crate => "pub(crate)",
            Visibility::Private => "private",
        }
    }
}

/// A type or trait the code declares.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct CodeItem {
    /// The binding's own identifier for it, as [`Ref::to`] names it.
    pub id: String,
    pub name: String,
    /// The module it is in, `::`-separated; empty at the root.
    pub module: String,
    pub kind: CodeKind,
    pub at: Loc,
    #[serde(default)]
    pub visibility: Visibility,
}

/// A function or method.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Function {
    pub id: String,
    /// How a person would name it: `ShardedInventory::reserve`, `shard`.
    pub name: String,
    pub module: String,
    /// For a method, the type it is on (`ShardedInventory`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    /// The id of that type (or, for a trait's own method, of the trait), when the binding could
    /// resolve it: two types of one name in different modules stay apart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_id: Option<String>,
    /// For a method of a trait implementation, the trait (`Inventory`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub implements: Option<String>,
    pub is_async: bool,
    pub at: Loc,
    /// A method of a trait has its trait's visibility; one of a trait implementation, the narrower
    /// of the trait's and the type's (a trait of another crate adds none: private); an inherent
    /// method, its own, narrowed to its type's.
    #[serde(default)]
    pub visibility: Visibility,
    /// What it refers to in the code itself: functions it calls, types and traits it names.
    pub refs: Vec<Ref>,
    /// The effects it has directly.
    pub uses: Vec<Use>,
    /// The scopes it opens, with what happens inside each.
    pub scopes: Vec<Scope>,
}

/// A reference from a function to an item or function of the code.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Ref {
    /// A [`Function::id`] or [`CodeItem::id`].
    pub to: String,
    pub at: Loc,
}

/// An effect a function has itself.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Use {
    /// The effect, in the spec's words: `net`, `fs.read`, `db`, `blocks`, `await`, …
    /// (`db` is any database access; which table isn't known).
    pub effect: String,
    /// What has it, as written in the code: `std::thread::sleep`, `.await`.
    pub via: String,
    pub at: Loc,
}

/// A scope a function opens: a lock held, a transaction, an async body.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Scope {
    /// `lock`, `db.transaction` or `executor`.
    pub kind: String,
    /// What opened it: `Mutex::lock`, `async fn`, `async block`.
    pub via: String,
    pub at: Loc,
    /// Where it ends (for a lock, where the guard is dropped).
    pub end: Loc,
    /// Indices into the function's `refs` and `uses` of what happens inside it.
    pub refs: Vec<usize>,
    pub uses: Vec<usize>,
}

/// A place in the code: a path relative to the binding's root, and a 1-based line and column.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Loc {
    pub file: String,
    pub line: u32,
    pub col: u32,
}

impl std::fmt::Display for Loc {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}:{}", self.file, self.line, self.col)
    }
}

/// Whether an effect the spec names (`net`, `db.write(orders)`, `fs`) allows one the code has.
/// `db` in the code is any database access, so any `db.…` allows it; `net(X)` allows `net`.
pub fn allows(spec: &str, code: &str) -> bool {
    let spec = spec.split('(').next().unwrap_or(spec).trim();
    spec == code || (code == "db" && spec.starts_with("db")) || code.starts_with(&format!("{spec}."))
}

/// How a report says what an effect is: "awaits", "uses the network".
pub fn phrase(effect: &str) -> String {
    match effect {
        "await" => "awaits".into(),
        "net" => "uses the network".into(),
        "blocks" => "blocks the thread".into(),
        "db" => "uses the database".into(),
        "fs.read" => "reads files".into(),
        "fs.write" => "writes files".into(),
        "clock" => "reads the clock".into(),
        "random" => "uses randomness".into(),
        "env" => "reads the environment".into(),
        "process" => "starts processes".into(),
        "http.serve" => "serves HTTP".into(),
        e => format!("has effect `{e}`"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_spec_effect_allows() {
        assert!(allows("net", "net"));
        assert!(allows("net(Payments)", "net"));
        assert!(allows("db.write(orders, stock)", "db"));
        assert!(allows("db.read", "db"));
        assert!(allows("fs", "fs.read"));
        assert!(!allows("fs.read", "fs.write"));
        assert!(!allows("net", "blocks"));
    }
}
