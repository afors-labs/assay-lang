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
    /// The effect, in the spec's words: `net`, `fs.read`, `blocks`, `await`, … For the database:
    /// `db.read(orders)`, `db.write(orders)`, `db.write(orders.status)` where the code's SQL
    /// names the table; `db.connect` for a call that opens, commits or closes a connection
    /// or transaction and touches no table; and `db`, any access to any table, where the SQL
    /// can't be read (built at runtime, a query builder).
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

/// An effect split into its head and its arguments: `db.write(orders, stock.qty)` is
/// `("db.write", ["orders", "stock.qty"])`.
fn split(effect: &str) -> (&str, Vec<&str>) {
    match effect.split_once('(') {
        Some((head, rest)) => {
            let inner = rest.trim_end().trim_end_matches(')');
            (head.trim(), inner.split(',').map(str::trim).filter(|a| !a.is_empty()).collect())
        }
        None => (effect.trim(), Vec::new()),
    }
}

/// Stands in an effect's text for an argument that isn't a name (`db.write("orders")`), so the
/// entry is reported unchecked rather than read as the wider one without it.
pub const NOT_A_NAME: &str = "‹not a name›";

/// Whether `head` is the database's effect, `db` or `db.…` (not `dbcache`).
fn is_db(head: &str) -> bool {
    head == "db" || head.starts_with("db.")
}

/// What is wrong with an effect a spec names, if anything: an argument that isn't a name, or a
/// table named with a schema (`db.write(public.orders.status)`). The entry is then unchecked.
pub fn effect_problem(effect: &str) -> Option<String> {
    let (head, args) = split(effect);
    for a in args {
        if a.contains(NOT_A_NAME) {
            return Some(format!("`{head}` has an argument that isn't a name"));
        }
        if is_db(head) && a.split('.').count() > 2 {
            return Some(format!(
                "`{a}` names a schema: schemas are not yet supported (use `table` or `table.column`)"
            ));
        }
    }
    None
}

/// `table` or `table.column`, as a pair.
fn target(t: &str) -> (&str, Option<&str>) {
    match t.split_once('.') {
        Some((table, col)) => (table, Some(col)),
        None => (t, None),
    }
}

/// Whether the effect named `spec` is the one in `code`, or one that could be (what
/// `not_inside` and `only_effect` look for). `db` in the code is any database access, so any
/// `db.…` spec matches it; `net(X)` matches `net`; `db.write(outbox)` matches
/// `db.write(outbox.sent)` and `db.write(outbox)` but not `db.write(stock)`.
pub fn allows(spec: &str, code: &str) -> bool {
    let (sh, sargs) = split(spec);
    let (ch, cargs) = split(code);
    if ch == "db" {
        return is_db(sh);
    }
    if !(sh == ch || ch.starts_with(&format!("{sh}."))) {
        return false;
    }
    if !ch.starts_with("db.") || sargs.is_empty() || cargs.is_empty() {
        return true;
    }
    // Both name tables: the same table, and the same column when both name one. This is what
    // could be it, so case never tells two apart (the code's quoted `Orders` and the spec's
    // folded `orders` are taken for one).
    let same = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
    sargs.iter().any(|s| {
        cargs.iter().any(|c| {
            let ((st, sc), (ct, cc)) = (target(s), target(c));
            same(st, ct) && (sc.is_none() || cc.is_none() || same(sc.unwrap_or(""), cc.unwrap_or("")))
        })
    })
}

/// Whether the effects `allowed`, one `effects` line, let the code do `code`. Access whose table
/// isn't known (`db`) is allowed only by a bare `db`, or by both a bare `db.read` and a bare
/// `db.write`: unreadable SQL could write anything, so `db.read` alone never allows it.
pub fn permits_any(allowed: &[String], code: &str) -> bool {
    if split(code).0 == "db" {
        let bare = |name: &str| allowed.iter().any(|a| split(a) == (name, Vec::new()));
        return bare("db") || (bare("db.read") && bare("db.write"));
    }
    allowed.iter().any(|a| permits(a, code))
}

/// Whether the effect `allowed`, one entry of an `effects` line, lets the code do `code` (see
/// [`permits_any`] for access to any table). `db.write(orders)` allows writes to `orders` and
/// its columns, not to `orders` through a column-level entry, and not to any other table. Names
/// the spec writes unquoted are folded to lower case, as the code's are; the code's quoted
/// names (`"Orders"`) are exact, so a table list can't name one with capitals.
pub fn permits(allowed: &str, code: &str) -> bool {
    let (sh, sargs) = split(allowed);
    let (ch, cargs) = split(code);
    if ch == "db" {
        return false; // only the whole line says: `permits_any`
    }
    if ch == "db.connect" {
        return is_db(sh);
    }
    if !(sh == ch || ch.starts_with(&format!("{sh}."))) {
        return false;
    }
    if !ch.starts_with("db.") || sargs.is_empty() {
        return true;
    }
    cargs.iter().all(|c| {
        sargs.iter().any(|s| {
            let ((st, sc), (ct, cc)) = (target(s), target(c));
            st.to_ascii_lowercase() == ct && (sc.is_none() || sc.map(str::to_ascii_lowercase).as_deref() == cc)
        })
    })
}

/// `table `orders`` or `column `orders.status`` from `db.write(orders.status)`.
fn db_target(effect: &str) -> String {
    let (_, args) = split(effect);
    let t = args.first().copied().unwrap_or("");
    if t.contains('.') {
        format!("column `{t}`")
    } else {
        format!("table `{t}`")
    }
}

/// How a report says what an effect is: "awaits", "uses the network".
pub fn phrase(effect: &str) -> String {
    match effect {
        "await" => "awaits".into(),
        "net" => "uses the network".into(),
        "blocks" => "blocks the thread".into(),
        "db" => "uses the database".into(),
        "db.connect" => "connects to the database".into(),
        e if e.starts_with("db.read(") => format!("reads {}", db_target(e)),
        e if e.starts_with("db.write(") => format!("writes {}", db_target(e)),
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

    #[test]
    fn tables_tell_database_effects_apart() {
        // What `not_inside` and `only_effect` look for: a use that could be it.
        assert!(allows("db.write(outbox)", "db.write(outbox)"));
        assert!(allows("db.write(outbox)", "db.write(outbox.sent)"));
        assert!(allows("db.write(outbox.sent)", "db.write(outbox)"));
        assert!(!allows("db.write(outbox.sent)", "db.write(outbox.body)"));
        assert!(!allows("db.write(outbox)", "db.write(stock)"));
        assert!(!allows("db.write(outbox)", "db.read(outbox)"));
        assert!(allows("db.write", "db.write(stock)"));
        assert!(allows("db", "db.read(stock)"));
        assert!(allows("db.write(outbox)", "db"), "unreadable SQL could write anything");
        // What an `effects` line lets the code do.
        assert!(permits("db.write(orders, stock)", "db.write(stock)"));
        assert!(permits("db.write(orders)", "db.write(orders.status)"));
        assert!(!permits("db.write(orders.status)", "db.write(orders)"));
        assert!(!permits("db.write(orders)", "db.write(stock)"));
        assert!(!permits("db.write(orders)", "db.read(orders)"));
        assert!(permits("db.write", "db.write(stock)"));
        assert!(permits("db", "db.read(stock)"));
        assert!(!permits("db.write(orders)", "db"), "unreadable SQL fails closed");
        assert!(!permits("db.read", "db"));
        assert!(permits("db.write(orders)", "db.connect"));
        assert!(!permits("net", "db.connect"));
    }

    fn list(l: &[&str]) -> Vec<String> {
        l.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn m4_only_a_whole_database_allows_any_table() {
        assert!(permits_any(&list(&["db"]), "db"));
        assert!(permits_any(&list(&["db.read", "db.write"]), "db"));
        assert!(permits_any(&list(&["net", "db.write", "db.read"]), "db"));
        assert!(!permits_any(&list(&["db.read"]), "db"), "a read-only line allowed a write built at run time");
        assert!(!permits_any(&list(&["db.write"]), "db"));
        assert!(!permits_any(&list(&["db.read", "db.write(orders)"]), "db"));
        assert!(!permits_any(&list(&["db.read(orders)", "db.write(orders)"]), "db"));
        assert!(!permits_any(&[], "db"));
        // Other effects are as before.
        assert!(permits_any(&list(&["db.read"]), "db.read(stock)"));
        assert!(!permits_any(&list(&["db.read"]), "db.write(stock)"));
        assert!(permits_any(&list(&["db.read"]), "db.connect"));
    }

    #[test]
    fn l3_only_the_database_is_db() {
        assert!(!allows("dbcache", "db"));
        assert!(!allows("dbx.read", "db"));
        assert!(!permits("dbcache", "db.connect"));
        assert!(!permits("dbx", "db.connect"));
        assert!(permits("db.read", "db.connect"));
        assert!(allows("db", "db"));
    }

    #[test]
    fn m6_names_fold_to_lower_case() {
        // The code's `INSERT INTO Orders` is `orders`; so is the spec's `Orders`.
        assert!(permits("db.write(Orders)", "db.write(orders)"));
        assert!(permits("db.write(Orders.Status)", "db.write(orders.status)"));
        assert!(allows("db.write(Orders)", "db.write(orders)"));
        // A quoted name with capitals in the code is exact: a table list can't name it, so
        // `effects` fails closed; `only_effect` and `not_inside` still see it.
        assert!(!permits("db.write(Orders)", "db.write(Orders)"));
        assert!(!permits("db.write(orders)", "db.write(Orders)"));
        assert!(allows("db.write(Orders)", "db.write(Orders)"));
        assert!(allows("db.write(orders)", "db.write(Orders)"));
    }

    #[test]
    fn m5_m6_a_spec_effect_with_a_bad_argument_is_a_problem() {
        assert_eq!(effect_problem("db.write(orders, stock.qty)"), None);
        assert_eq!(effect_problem("net(Payments)"), None);
        assert!(effect_problem(&format!("db.write({NOT_A_NAME})")).unwrap().contains("isn't a name"));
        assert!(effect_problem("db.write(public.orders.status)").unwrap().contains("schemas are not yet supported"));
        assert!(effect_problem("db.write(a.b.c)").is_some());
    }
}
