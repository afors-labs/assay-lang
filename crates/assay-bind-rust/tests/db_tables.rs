//! Table-level database facts, read from SQL string literals in a real crate with rust-analyzer.
//! The database clients are stub crates named `sqlx` and `redis` (no download): the binding knows
//! a client by its package name. Fails where rust-analyzer isn't installed, unless `ASSAY_ALLOW_SKIP` is set.

use assay_bind_rust::facts::extract;
use std::collections::BTreeMap;

const STUB: &str = r#"
pub struct Query;
pub struct Pool;
pub struct Tx;
pub fn query(_sql: &str) -> Query { Query }
pub fn connect(_url: &str) -> Pool { Pool }
pub fn open(_path: &str) -> Pool { Pool }
pub fn query_as<T>(_sql: &str) -> Query { Query }
impl Query {
    pub fn bind<T>(self, _v: T) -> Query { self }
    pub fn execute(self, _p: &Pool) {}
    pub fn fetch_all(self, _p: &Pool) {}
    pub fn fetch_one(self, _p: &Pool) -> Row { Row }
    pub fn sql(self, _more: &str) -> Query { self }
    pub fn into_boxed(self) -> Query { self }
}
pub struct Row;
impl Row {
    pub fn get(&self, _i: usize) -> i32 { 0 }
    pub fn sql(&self, _s: &str) {}
}
impl Pool {
    pub fn begin(&self) -> Tx { Tx }
    pub fn execute_batch(&self, _sql: &str) {}
    pub fn execute(&self, _sql: &str) {}
    pub fn query_row<T>(&self, _sql: &str, _f: impl Fn(&Row) -> T) -> T { _f(&Row) }
    pub fn exec2(&self, _a: &str, _b: &str) {}
}
impl Tx { pub fn commit(self) {} }
"#;

const REDIS: &str = r#"
pub struct Con;
impl Con {
    pub fn del(&self, _key: &str) {}
}
"#;

const CODE: &str = r##"
use sqlx::{query, query_as, Pool};

pub fn insert(p: &Pool) { query("INSERT INTO orders (id) VALUES ($1)").bind(1).execute(p); }
pub fn update(p: &Pool) { query("UPDATE orders SET status = 'paid' WHERE id = $1").execute(p); }
pub fn delete(p: &Pool) { query("DELETE FROM stock WHERE n = 0").execute(p); }
pub fn merge(p: &Pool) { query("MERGE INTO stock s USING incoming i ON s.id = i.id WHEN MATCHED THEN UPDATE SET n = 1").execute(p); }
pub fn replace(p: &Pool) { query("REPLACE INTO kv VALUES (1, 2)").execute(p); }
pub fn select(p: &Pool) { query_as::<i32>("SELECT id FROM orders o JOIN stock s ON s.id = o.sid").fetch_all(p); }
pub fn formatted(p: &Pool, t: &str) { query(&format!("INSERT INTO {t} VALUES (1)")).execute(p); }
pub fn variable(p: &Pool, sql: &str) { query(sql).execute(p); }
pub fn commented(p: &Pool) { query("SELECT 1 FROM orders -- INSERT INTO secret\n").execute(p); }
pub fn only_comment(p: &Pool) { query("/* INSERT INTO orders */").execute(p); }
pub fn quoted(p: &Pool) { query(r#"INSERT INTO "Orders" VALUES (1)"#).execute(p); }
pub fn schema(p: &Pool) { query("UPDATE public.orders SET a = 1, b = 2").execute(p); }
pub fn transaction(p: &Pool) { let tx = p.begin(); query("DELETE FROM stock").execute(p); tx.commit(); }
pub fn connection_only(p: &Pool) { p.begin().commit(); }
pub fn method_with_literal(p: &Pool) { p.execute_batch("INSERT INTO outbox VALUES (1)"); }
pub fn connected(sql: &str) { sqlx::connect("postgres://h/db").execute(sql); }
pub fn second_literal(p: &Pool, sql: &str) { p.exec2(sql, "DELETE FROM x"); }
pub fn not_sql(c: &redis::Con) { c.del("SELECT 1 FROM cache"); }
pub struct App;
impl App { pub fn conn(&self, _url: &str) -> Pool { Pool } }
pub fn n1_application_head(a: &App, sql: &str) { a.conn("SELECT 1 FROM a").execute(sql); }
pub fn n1_open_with_a_sql_looking_path(sql: &str) { sqlx::open("SELECT 1 FROM a").execute(sql); }
pub fn not_the_query_argument(p: &Pool) { p.execute_batch(concat!("INSERT INTO ", "outbox VALUES (1)")); }
pub fn bound_text(p: &Pool) { query("SELECT 1 FROM orders").bind("DELETE FROM everything").execute(p); }
"##;

const COARSE: [&str; 12] = [
    "schema",
    "formatted",
    "variable",
    "only_comment",
    "connected",
    "second_literal",
    "not_sql",
    "n1_application_head",
    "n1_open_with_a_sql_looking_path",
    "merge",
    "replace",
    "not_the_query_argument",
];

/// Each function's effects, and the facts' notes.
type Read = (BTreeMap<String, Vec<String>>, Vec<String>);

fn effects_of(code: &str) -> Option<Read> {
    effects_with(STUB, code)
}

fn effects_with(stub: &str, code: &str) -> Option<Read> {
    let ok = std::process::Command::new("rust-analyzer").arg("--version").output().is_ok_and(|o| o.status.success());
    if !ok {
        // A skip inside a passing test never shows in libtest's output: fail instead, unless the
        // run says it can do without (`ASSAY_ALLOW_SKIP=1`).
        assert!(
            std::env::var_os("ASSAY_ALLOW_SKIP").is_some(),
            "rust-analyzer isn't installed (`rustup component add rust-analyzer`); set ASSAY_ALLOW_SKIP=1 to skip this test"
        );
        return None;
    }
    // Under the target directory, never in `/tmp` or the source tree.
    let dir =
        std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("assay-db-tables-{}-{}", std::process::id(), {
            static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        }));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("sqlx/src")).unwrap();
    std::fs::create_dir_all(dir.join("app/src")).unwrap();
    std::fs::create_dir_all(dir.join("redis/src")).unwrap();
    std::fs::write(
        dir.join("redis/Cargo.toml"),
        "[package]\nname = \"redis\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n",
    )
    .unwrap();
    std::fs::write(dir.join("redis/src/lib.rs"), REDIS).unwrap();
    std::fs::write(
        dir.join("sqlx/Cargo.toml"),
        "[package]\nname = \"sqlx\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n",
    )
    .unwrap();
    std::fs::write(dir.join("sqlx/src/lib.rs"), stub).unwrap();
    std::fs::write(
        dir.join("app/Cargo.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[dependencies]\nsqlx = { path = \"../sqlx\" }\nredis = { path = \"../redis\" }\n\n[workspace]\n",
    )
    .unwrap();
    std::fs::write(dir.join("app/src/lib.rs"), code).unwrap();
    let facts = extract(&dir.join("app"), "app");
    let _ = std::fs::remove_dir_all(&dir);
    let facts = facts.expect("facts");
    let by_fn = facts
        .functions
        .iter()
        .map(|f| {
            let mut e: Vec<String> = f.uses.iter().map(|u| u.effect.clone()).collect();
            e.sort();
            e.dedup();
            (f.name.clone(), e)
        })
        .collect();
    Some((by_fn, facts.notes))
}

#[test]
fn sql_in_literals_gives_table_level_effects() {
    let Some((got, notes)) = effects_of(CODE) else { return };
    let want = |f: &str, e: &[&str]| {
        assert_eq!(
            got.get(f).map(|v| v.as_slice()),
            Some(&e.iter().map(|s| s.to_string()).collect::<Vec<_>>()[..]),
            "{f}: {got:?}"
        )
    };
    want("insert", &["db.write(orders)"]);
    want("update", &["db.write(orders.status)"]);
    want("delete", &["db.write(stock)"]);
    // MERGE and REPLACE are outside the subset: any table.
    want("merge", &["db"]);
    want("replace", &["db"]);
    want("select", &["db.read(orders)", "db.read(stock)"]);
    // Runtime SQL stays coarse: any table.
    want("formatted", &["db"]);
    want("variable", &["db"]);
    want("only_comment", &["db"]);
    // A comment holding INSERT isn't a write; a quoted name and a schema prefix are read.
    want("commented", &["db.read(orders)"]);
    want("quoted", &["db.write(Orders)"]);
    // Schemas are not yet supported: a qualified name is any table.
    want("schema", &["db"]);
    // A transaction's own calls touch no table.
    want("transaction", &["db.connect", "db.write(stock)"]);
    want("connection_only", &["db.connect"]);
    want("method_with_literal", &["db.write(outbox)"]);
    // A bound value is data, not SQL.
    want("bound_text", &["db.read(orders)"]);
    // A call chained on a connection opened with a literal URL is not that statement; a later
    // literal argument isn't the SQL; a key-value store's strings aren't SQL.
    want("connected", &["db", "db.connect"]);
    want("second_literal", &["db"]);
    want("not_sql", &["db"]);
    // N1: a chain whose first call isn't a SQL client's statement call is never silent; a path
    // given to `open` isn't SQL.
    want("n1_application_head", &["db"]);
    want("n1_open_with_a_sql_looking_path", &["db", "db.connect"]);
    // (A macro such as `query!` gives no fact at all: rust-analyzer's index has no function for
    // it. `macro_lit` is unit-tested in `syntax.rs`.)
    want("not_the_query_argument", &["db"]);
    // The coarse sites are named.
    for f in COARSE {
        let line = CODE.lines().position(|l| l.contains(&format!("fn {f}("))).unwrap() + 1;
        assert!(
            notes.iter().any(|n| n.starts_with(&format!("src/lib.rs:{line}:")) && n.contains("may touch any table")),
            "{f}: {notes:?}"
        );
    }
    // Nothing else is reported as coarse: each note is on one of those lines.
    let coarse: Vec<usize> =
        COARSE.iter().map(|f| CODE.lines().position(|l| l.contains(&format!("fn {f}("))).unwrap() + 1).collect();
    assert!(notes.iter().all(|n| coarse.iter().any(|l| n.starts_with(&format!("src/lib.rs:{l}:")))), "{notes:?}");
}

const CHAINS: &str = r##"
use sqlx::{query, Pool, Row};

pub fn bound_executor(p: &Pool) { query("UPDATE t SET a = 1").bind(1).bind(2).execute(p); }
pub fn row_read(p: &Pool) -> i32 { query("SELECT 1 FROM a").fetch_one(p).get(0) }
pub fn p1_sql_appended(p: &Pool) { query("UPDATE t SET a = 1").into_boxed().sql(", b = 2").execute(p); }
pub fn p1_tail(p: &Pool, tail: &str) { query("SELECT 1 FROM a WHERE x = ").sql(tail).execute(p); }
pub fn p6_query_row(p: &Pool, other: &Pool, sql: &str) { p.query_row("SELECT 1 FROM a", |_| other).execute(sql); }
pub fn p6_after_executor(p: &Pool, sql: &str) { query("SELECT 1 FROM a").fetch_one(p).get(0); query("SELECT 1 FROM a").fetch_one(p).sql(sql); }
pub fn closure_is_scanned(p: &Pool, q: &Pool) { p.query_row("SELECT 1 FROM a", |_| q.execute("DELETE FROM b")); }
"##;

#[test]
fn chained_calls_are_silent_only_when_they_add_no_sql() {
    let Some((got, notes)) = effects_of(CHAINS) else { return };
    let want = |f: &str, e: &[&str]| {
        assert_eq!(
            got.get(f).map(|v| v.as_slice()),
            Some(&e.iter().map(|s| s.to_string()).collect::<Vec<_>>()[..]),
            "{f}: {got:?}"
        )
    };
    want("bound_executor", &["db.write(t.a)"]);
    want("row_read", &["db.read(a)"]);
    // P1: a chained call that adds SQL is coarse, whatever the head scanned to.
    want("p1_sql_appended", &["db", "db.write(t.a)"]);
    want("p1_tail", &["db", "db.read(a)"]);
    // P6: the head isn't a statement builder, or a later call is on what an executor returned.
    want("p6_query_row", &["db", "db.read(a)"]);
    want("p6_after_executor", &["db", "db.read(a)"]);
    // A closure's own calls give their own facts.
    want("closure_is_scanned", &["db.read(a)", "db.write(b)"]);
    for f in ["p1_sql_appended", "p1_tail", "p6_query_row", "p6_after_executor"] {
        let line = CHAINS.lines().position(|l| l.contains(&format!("fn {f}("))).unwrap() + 1;
        assert!(notes.iter().any(|n| n.starts_with(&format!("src/lib.rs:{line}:"))), "{f}: {notes:?}");
    }
}

/// The sqlx stub with the query macros. `expanding` is how rust-analyzer sees a build with
/// `DATABASE_URL` or `.sqlx` data (each macro expands to a call into the crate); otherwise the
/// macros expand to no call at all, as when the proc macro can't run.
fn macro_stub(expanding: bool) -> String {
    // Not expanding: the proc macro failed, so the expression has no type and `.execute` no symbol.
    let body =
        |call: &str| if expanding { call.to_string() } else { "compile_error!(\"no DATABASE_URL\")".to_string() };
    let mut s = STUB.to_string();
    s.push_str("pub fn query_scalar(_sql: &str) -> Query { Query }\n");
    s.push_str("pub fn query_file(_path: &str) -> Query { Query }\n");
    s.push_str(&format!(
        "#[macro_export] macro_rules! query {{ ($sql:literal $(, $a:expr)* $(,)?) => {{ {} }}; ($($t:tt)*) => {{ {} }} }}\n",
        body("$crate::query($sql)"),
        body("$crate::Query")
    ));
    s.push_str(&format!(
        "#[macro_export] macro_rules! query_as {{ ($ty:ty, $sql:literal $(, $a:expr)* $(,)?) => {{ {} }}; ($($t:tt)*) => {{ {} }} }}\n",
        body("$crate::query($sql)"),
        body("$crate::Query")
    ));
    s.push_str(&format!(
        "#[macro_export] macro_rules! query_scalar {{ ($sql:literal $(, $a:expr)* $(,)?) => {{ {} }}; ($($t:tt)*) => {{ {} }} }}\n",
        body("$crate::query_scalar($sql)"),
        body("$crate::Query")
    ));
    s.push_str(&format!(
        "#[macro_export] macro_rules! query_file {{ ($path:literal $(, $a:expr)* $(,)?) => {{ {} }} }}\n",
        body("$crate::query_file($path)")
    ));
    for (name, call) in
        [("query_unchecked", "$crate::query($sql)"), ("query_scalar_unchecked", "$crate::query_scalar($sql)")]
    {
        s.push_str(&format!(
            "#[macro_export] macro_rules! {name} {{ ($sql:literal $(, $a:expr)* $(,)?) => {{ {} }}; ($($t:tt)*) => {{ {} }} }}\n",
            body(call),
            body("$crate::Query")
        ));
    }
    s.push_str(&format!(
        "#[macro_export] macro_rules! query_as_unchecked {{ ($ty:ty, $sql:literal $(, $a:expr)* $(,)?) => {{ {} }}; ($($t:tt)*) => {{ {} }} }}\n",
        body("$crate::query($sql)"),
        body("$crate::Query")
    ));
    s.push_str(&format!(
        "#[macro_export] macro_rules! query_file_as {{ ($ty:ty, $path:literal $(, $a:expr)* $(,)?) => {{ {} }} }}\n",
        body("$crate::query_file($path)")
    ));
    s.push_str(&format!(
        "#[macro_export] macro_rules! query_file_unchecked {{ ($path:literal $(, $a:expr)* $(,)?) => {{ {} }} }}\n",
        body("$crate::query_file($path)")
    ));
    // Not a query, but a database use all the same (deny by default).
    s.push_str("#[macro_export] macro_rules! migrate { ($path:literal) => { 0 } }\n");
    // A client macro that runs nothing.
    s.push_str("#[macro_export] macro_rules! params { ($($t:tt)*) => { 0 } }\n");
    s
}

const MACROS: &str = r##"
use sqlx::query as q;
use sqlx::query as query_as;
use sqlx::Pool;

pub fn m_write(p: &Pool) { sqlx::query!("INSERT INTO orders (id) VALUES ($1)", 1).execute(p); }
pub fn m_read(p: &Pool) { sqlx::query!("SELECT id FROM orders").fetch_all(p); }
pub fn m_row(p: &Pool) -> i32 { sqlx::query!("SELECT id FROM orders").fetch_one(p).get(0) }
pub fn m_bound(p: &Pool) { sqlx::query!("UPDATE t SET a = 1").bind(1).execute(p); }
pub fn m_as(p: &Pool) { sqlx::query_as!(i32, "DELETE FROM stock WHERE n = 0").execute(p); }
pub fn m_scalar(p: &Pool) { sqlx::query_scalar!("SELECT count(*) FROM stock").fetch_one(p); }
pub fn m_bare(_p: &Pool) { sqlx::query!("INSERT INTO outbox VALUES (1)"); }
pub fn m_bare_as(_p: &Pool) { sqlx::query_as!(i32, "INSERT INTO outbox VALUES (1)"); }
pub fn m_merge(p: &Pool) { sqlx::query!("MERGE INTO stock s USING i ON s.id = i.id WHEN MATCHED THEN UPDATE SET n = 1").execute(p); }
pub fn m_schema(p: &Pool) { sqlx::query!("UPDATE public.orders SET a = 1").execute(p); }
pub fn m_concat(p: &Pool) { sqlx::query!("INSERT INTO a " + "VALUES (1)").execute(p); }
pub fn m_concat_macro(p: &Pool) { sqlx::query!(concat!("DELETE FROM ", "a")).execute(p); }
pub fn m_const(p: &Pool) { sqlx::query!(SQL).execute(p); }
pub fn m_file(p: &Pool) { sqlx::query_file!("queries/purge.sql").execute(p); }
pub fn m_as_nonliteral(p: &Pool) { sqlx::query_as!(i32, SQL).execute(p); }
pub fn m_appended(p: &Pool, tail: &str) { sqlx::query!("SELECT 1 FROM a").sql(tail).execute(p); }
pub fn m_migrate() -> i32 { sqlx::migrate!("./migrations") }
pub fn m_params() -> i32 { sqlx::params!(1) }
pub fn m_unchecked(p: &Pool) { sqlx::query_unchecked!("DELETE FROM a").execute(p); }
pub fn m_scalar_unchecked(p: &Pool) { sqlx::query_scalar_unchecked!("SELECT 1 FROM b").fetch_one(p); }
pub fn m_as_unchecked(p: &Pool) { sqlx::query_as_unchecked!(i32, "UPDATE c SET a = 1").execute(p); }
pub fn m_file_as(p: &Pool) { sqlx::query_file_as!(i32, "x.sql").execute(p); }
pub fn m_file_unchecked(p: &Pool) { sqlx::query_file_unchecked!("x.sql").execute(p); }
pub fn m_renamed(p: &Pool) { q!("DELETE FROM b").execute(p); }
pub fn m_renamed_as(p: &Pool) { query_as!("DELETE FROM orders WHERE id = $1", "SELECT 1 FROM audit").execute(p); }
pub fn m_inside_macro() { println!("{:?}", sqlx::query!("DELETE FROM b")); }
macro_rules! sel { ($s:literal) => { sqlx::query!($s) } }
pub fn m_wrapper(p: &Pool) { sel!("DELETE FROM b").execute(p); }
const SQL: &str = "DELETE FROM x";
"##;

const MACRO_COARSE: [&str; 16] = [
    "m_renamed",
    "m_merge",
    "m_schema",
    "m_concat",
    "m_concat_macro",
    "m_const",
    "m_file",
    "m_as_nonliteral",
    "m_appended",
    "m_bare_unreadable",
    "m_migrate",
    "m_file_as",
    "m_file_unchecked",
    "m_renamed_as",
    "m_inside_macro",
    "m_wrapper",
];

#[test]
fn query_macros_are_database_use_expanded_or_not() {
    let code = format!("{MACROS}pub fn m_bare_unreadable(_p: &Pool) {{ sqlx::query!(\"INSERT INTO\"); }}\n");
    for expanding in [true, false] {
        let Some((got, notes)) = effects_with(&macro_stub(expanding), &code) else { return };
        let want = |f: &str, e: &[&str]| {
            assert_eq!(
                got.get(f).map(|v| v.as_slice()),
                Some(&e.iter().map(|s| s.to_string()).collect::<Vec<_>>()[..]),
                "expanding={expanding} {f}: {got:?}"
            )
        };
        // Precise only for one literal in the scanner's subset.
        want("m_write", &["db.write(orders)"]);
        want("m_read", &["db.read(orders)"]);
        want("m_row", &["db.read(orders)"]);
        want("m_bound", &["db.write(t.a)"]);
        want("m_as", &["db.write(stock)"]);
        want("m_scalar", &["db.read(stock)"]);
        want("m_bare", &["db.write(outbox)"]);
        want("m_bare_as", &["db.write(outbox)"]);
        // Anything else is coarse `db`, never nothing.
        for f in ["m_merge", "m_schema", "m_concat", "m_concat_macro", "m_const", "m_file", "m_as_nonliteral"] {
            want(f, &["db"]);
        }
        want("m_bare_unreadable", &["db"]);
        // A call that adds SQL to the macro's statement is coarse too, beside the macro's own fact.
        // (Not expanded, the added call has no symbol at all: nothing to read, and the macro's fact stands.)
        if expanding {
            assert!(got["m_appended"].contains(&"db".to_string()), "{got:?}");
        } else {
            assert!(got["m_appended"].contains(&"db.read(a)".to_string()), "{got:?}");
        }
        want("m_unchecked", &["db.write(a)"]);
        want("m_scalar_unchecked", &["db.read(b)"]);
        want("m_as_unchecked", &["db.write(c.a)"]);
        // A renamed import is coarse (the brief: a precise fact needs the written name to be the resolved one).
        want("m_renamed", &["db"]);
        // F1: `query` renamed `query_as` must not read the second literal as the query.
        want("m_renamed_as", &["db"]);
        want("m_file_as", &["db"]);
        want("m_file_unchecked", &["db"]);
        want("m_inside_macro", &["db"]);
        // Deny by default: every client macro is a database use, but the ones that run nothing.
        want("m_migrate", &["db"]);
        want("m_params", &[]);
        // A `macro_rules!` wrapper naming a client is coarse, expanded or not.
        assert!(got["m_wrapper"].contains(&"db".to_string()), "{got:?}");
        // The coarse sites are named.
        for f in MACRO_COARSE.iter().filter(|f| expanding || **f != "m_appended") {
            let line = code.lines().position(|l| l.contains(&format!("fn {f}("))).unwrap() + 1;
            assert!(
                notes
                    .iter()
                    .any(|n| n.starts_with(&format!("src/lib.rs:{line}:")) && n.contains("may touch any table")),
                "expanding={expanding} {f}: {notes:?}"
            );
        }
    }
}
