//! Facts about a Rust crate, for `rules` and `effects` (reference §5.1, §9): rust-analyzer's
//! SCIP index says what each name in the code refers to, across crates; a syntax pass says
//! where `.await` is and how long a lock guard lives. The index is kept in
//! `target/assay/facts` and rebuilt when a source file changes.
//!
//! - A **function** is every `fn` the crate defines outside its tests, `tests/`, `benches/`
//!   and `examples/`.
//! - Its **refs** are references to the crate's own functions, types and traits; its **uses**
//!   are calls into other crates that have an effect ([`effects`]) and each `.await`.
//! - A **lock** scope starts at a `Mutex` or `RwLock` call. If a `let` binds the guard, it ends
//!   at `drop(guard)` or the end of the block; otherwise the guard is a temporary, dropped at
//!   the end of the statement (for `match` and `if let`, after the whole of it).
//! - A **db.transaction** scope is a closure passed to a client's `transaction(…)`, or a `let`
//!   bound transaction until its `commit()`, `rollback()` or the end of the block.
//! - A part's **visibility** is effective: how far code outside the crate can name it. Each
//!   item is narrowed to its least visible enclosing `mod` (and a method to its type), then
//!   widened again by a `pub use` that can itself be reached. See [`tree`].
//! - An **executor** scope is an `async fn` body, `async` block or closure, less any closure it
//!   hands to `spawn_blocking`, `block_in_place` or a thread.

pub mod effects;
pub mod scip;
pub mod sql;
pub mod syntax;
mod tree;

use assay_facts::{CodeItem, CodeKind, Facts, Function, Loc, Ref, Scope, Use, Visibility};
use std::path::Path;
use syntax::Pos;

/// Read the facts of the crate in `dir`, whose `[package] name` is `package`.
pub fn extract(dir: &Path, package: &str) -> Result<Facts, String> {
    let index = index(dir)?;
    let docs = scip::decode(&index)?;
    let package = package.replace('-', "_");
    let mut facts = Facts { language: "rust".into(), package: package.clone(), ..Facts::default() };
    let mut tree = tree::Tree::default();
    let targets = targets(dir);
    tree.set_bin_roots(targets.bins);
    let mut read = Vec::new();
    let mut wrappers = std::collections::HashSet::new();
    for d in &docs {
        if !in_scope(&d.path) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(dir.join(&d.path)) else { continue };
        let syn = syntax::read(&text).map_err(|e| format!("{}: {e}", d.path))?;
        wrappers.extend(syn.wrappers.iter().cloned());
        read.push((d, syn));
    }
    // A `macro_rules!` wrapper is seen by name across the crate's files, whichever file defines it.
    for (d, syn) in &read {
        document(d, syn, &wrappers, &package, &mut facts, &mut tree);
    }
    tree.resolve(&mut facts, targets.has_lib);
    Ok(facts)
}

/// What `Cargo.toml` says about the crate's targets.
struct Targets {
    /// Whether the crate has a library, so that it has public items at all.
    has_lib: bool,
    /// The root files of binaries with a `path` of their own (`[[bin]] path = "tools/x.rs"`).
    bins: Vec<String>,
}

fn targets(dir: &Path) -> Targets {
    let manifest: Option<toml::Table> =
        std::fs::read_to_string(dir.join("Cargo.toml")).ok().and_then(|t| t.parse().ok());
    let has_lib = dir.join("src/lib.rs").is_file() || manifest.as_ref().is_some_and(|m| m.contains_key("lib"));
    let bins = manifest
        .as_ref()
        .and_then(|m| m.get("bin"))
        .and_then(|b| b.as_array())
        .into_iter()
        .flatten()
        .filter_map(|b| b.get("path")?.as_str())
        .map(|p| p.trim_start_matches("./").to_string())
        .collect();
    Targets { has_lib, bins }
}

/// The crate's own source, not its tests, benches or examples, nor path dependencies.
fn in_scope(path: &str) -> bool {
    !path.starts_with("../")
        && !path.starts_with('/')
        && !["tests/", "benches/", "examples/", "target/"].iter().any(|p| path.starts_with(p))
        && path != "build.rs"
}

fn within(p: Pos, (s, e): (Pos, Pos)) -> bool {
    s <= p && p < e
}

/// A function being read: what it covers, and where each of its refs and uses is.
struct Reading {
    f: Function,
    range: (Pos, Pos),
    refs: Vec<Pos>,
    uses: Vec<Pos>,
}

/// The innermost function a position is in: of those around it, the one that starts last.
fn innermost(fns: &[Reading], p: Pos) -> Option<usize> {
    fns.iter().enumerate().filter(|(_, r)| within(p, r.range)).max_by_key(|(_, r)| r.range.0).map(|(i, _)| i)
}

fn document(
    d: &scip::Document,
    syn: &syntax::Syntax,
    wrappers: &std::collections::HashSet<String>,
    package: &str,
    facts: &mut Facts,
    tree: &mut tree::Tree,
) {
    let loc = |p: Pos| Loc { file: d.path.clone(), line: p.0 + 1, col: p.1 + 1 };
    let in_test = |p: Pos| syn.tests.iter().any(|&r| within(p, r));
    tree.document(d, syn, package);
    // Functions, and the ranges they cover.
    let first_item = facts.items.len();
    let mut fns: Vec<Reading> = Vec::new();
    for o in d.occurrences.iter().filter(|o| o.definition) {
        let Some(sym) = scip::parse_symbol(&o.symbol) else { continue };
        if sym.package != package || in_test(o.start) {
            continue;
        }
        if sym.is_function() {
            let Some(range) = o.enclosing else { continue };
            let (owner, implements) = sym.owner();
            let name = match &owner {
                Some(t) => format!("{t}::{}", sym.name()),
                None => sym.name().to_string(),
            };
            let is_async = syn.fns.iter().any(|&(p, a)| p == o.start && a);
            let f = Function {
                id: o.symbol.clone(),
                name,
                module: sym.module(),
                owner,
                owner_id: None,
                implements,
                is_async,
                at: loc(o.start),
                visibility: syn.vis.iter().find(|&&(p, _)| p == o.start).map(|&(_, v)| v).unwrap_or_default(),
                refs: Vec::new(),
                uses: Vec::new(),
                scopes: Vec::new(),
            };
            if let Some((_, owner)) = syn.owners.iter().find(|(p, _)| *p == o.start) {
                tree.link(d, &f.id, owner);
            }
            fns.push(Reading { f, range, refs: Vec::new(), uses: Vec::new() });
        } else if matches!(sym.descs.last(), Some(scip::Desc::Type(n)) if n != "impl")
            && sym.descs[..sym.descs.len() - 1].iter().all(|x| matches!(x, scip::Desc::Namespace(_)))
        {
            let kind = match d.symbols.iter().find(|s| s.symbol == o.symbol) {
                Some(s) if s.kind == scip::KIND_TRAIT => CodeKind::Trait,
                _ => CodeKind::Type,
            };
            facts.items.push(CodeItem {
                id: o.symbol.clone(),
                name: sym.name().to_string(),
                module: sym.module(),
                kind,
                at: loc(o.start),
                visibility: syn.vis.iter().find(|&&(p, _)| p == o.start).map(|&(_, v)| v).unwrap_or_default(),
            });
        }
    }
    // The function each call position names, for reading a call chain's first call.
    let callees: std::collections::HashMap<Pos, Callee> = d
        .occurrences
        .iter()
        .filter(|o| !o.definition)
        .filter_map(|o| {
            let sym = scip::parse_symbol(&o.symbol)?;
            (sym.is_function() || is_client_macro(&sym)).then(|| {
                let owner = sym.owner().0.unwrap_or_default();
                (o.start, Callee { path: sym.path(), name: sym.name().to_string(), owner })
            })
        })
        .collect();
    // What each function refers to, and the effects it has itself.
    let mut seen = std::collections::HashSet::new();
    for o in d.occurrences.iter().filter(|o| !o.definition) {
        let Some(i) = innermost(&fns, o.start) else { continue };
        let Some(sym) = scip::parse_symbol(&o.symbol) else { continue };
        if !seen.insert((o.start, o.symbol.as_str())) {
            continue;
        }
        let Reading { f, refs, uses, .. } = &mut fns[i];
        if sym.package == package {
            if o.symbol != f.id {
                f.refs.push(Ref { to: o.symbol.clone(), at: loc(o.start) });
                refs.push(o.start);
            }
            // An invocation of the crate's own `macro_rules!` that names a SQL client in its body:
            // its expansion isn't read, so it may touch any table.
            if matches!(sym.descs.last(), Some(scip::Desc::Macro(n)) if wrappers.contains(n.as_str())) {
                let via = format!("{}!", sym.name());
                facts.notes.push(format!(
                    "{}: `{via}` may touch any table: its body names a database client, and the effects of a `macro_rules!` aren't seen",
                    loc(o.start)
                ));
                f.uses.push(Use { effect: "db".into(), via, at: loc(o.start) });
                uses.push(o.start);
            }
        } else if sym.is_function() || is_client_macro(&sym) {
            for e in effects::of(&sym.path()) {
                let found = if *e == "db" {
                    database(syn, &callees, &sym.path(), sym.name(), &sym.owner().0.unwrap_or_default(), o.start)
                } else {
                    vec![e.to_string()]
                };
                if found.len() == 1 && found[0] == "db" {
                    facts.notes.push(coarse_note(syn, &loc(o.start), &sym.shown(), o.start));
                }
                for effect in found {
                    f.uses.push(Use { effect, via: sym.shown(), at: loc(o.start) });
                    uses.push(o.start);
                }
            }
        }
    }
    for &p in &syn.awaits {
        if let Some(i) = innermost(&fns, p) {
            let Reading { f, uses, .. } = &mut fns[i];
            f.uses.push(Use { effect: "await".into(), via: ".await".into(), at: loc(p) });
            uses.push(p);
        }
    }
    // Scopes: locks and transactions from the calls the index resolves, async bodies.
    let mut scopes: Vec<(String, String, Pos, Pos)> = Vec::new();
    for c in &syn.calls {
        let Some(sym) =
            d.occurrences.iter().find(|o| o.start == c.at && !o.definition).and_then(|o| scip::parse_symbol(&o.symbol))
        else {
            continue;
        };
        let (owner, _) = sym.owner();
        let kind = if owner.as_deref().is_some_and(|o| effects::takes_lock(o, sym.name())) {
            "lock"
        } else if effects::opens_transaction(&sym.path()) {
            "db.transaction"
        } else {
            continue;
        };
        let (start, end) = match (&c.closure, &c.binding) {
            (Some(body), _) if kind == "db.transaction" => *body,
            (_, Some((name, at))) if binds(d, *at, kind) => {
                let end = syn
                    .ends
                    .iter()
                    .filter(|(n, p)| n == name && *p > c.at && *p < c.block_end)
                    .map(|(_, p)| *p)
                    .min()
                    .unwrap_or(c.block_end);
                (c.at, end)
            }
            _ => (c.at, c.stmt_end),
        };
        scopes.push((kind.into(), sym.shown(), start, end));
    }
    for &(s, e, via) in &syn.executors {
        scopes.push(("executor".into(), via.into(), s, e));
    }
    for (kind, via, start, end) in scopes {
        let Some(i) = innermost(&fns, start) else { continue };
        let executor = kind == "executor";
        let offloaded = |p: Pos| executor && syn.offloads.iter().any(|&r| within(p, r));
        let Reading { f, refs, uses, .. } = &mut fns[i];
        let inside = |p: Pos| within(p, (start, end)) && !offloaded(p);
        let scope = Scope {
            kind,
            via,
            at: loc(start),
            end: loc(end),
            refs: refs.iter().enumerate().filter(|(_, p)| inside(**p)).map(|(k, _)| k).collect(),
            uses: uses.iter().enumerate().filter(|(_, p)| inside(**p)).map(|(k, _)| k).collect(),
        };
        f.scopes.push(scope);
    }
    // rust-analyzer names what a function body declares by its module (`demo/helper().`), as if
    // the body weren't there. Nothing outside the body can name it, so it is never public.
    let bodies: Vec<(Pos, Pos)> = fns.iter().map(|r| r.range).collect();
    let pos = |l: &Loc| (l.line - 1, l.col - 1);
    for r in &mut fns {
        // Inside another function's range, not just inside its own.
        if bodies.iter().any(|&(s, e)| s < r.range.0 && r.range.1 <= e) {
            r.f.visibility = Visibility::Private;
        }
    }
    for i in &mut facts.items[first_item..] {
        let p = pos(&i.at);
        if bodies.iter().any(|&(s, e)| s <= p && p < e) {
            i.visibility = Visibility::Private;
        }
    }
    facts.functions.extend(fns.into_iter().map(|r| r.f));
}

/// What a call into a database client does, from the SQL it was given:
/// `db.read(t)` / `db.write(t)` for each table a literal names, nothing for the rest of a
/// statement that did (`.bind(x)`, `.execute(&pool)`), `db.connect` for a call that only opens,
/// commits or closes, and `db`, any table, for the rest.
///
/// **Fail closed.** A fact is read only when the SQL is one string literal passed directly as the
/// query argument of a known statement call of a SQL client, and the scanner understands it. A
/// call chained on that statement is silent only when every call of the chain, from the first,
/// belongs to a SQL client and the first is such a statement call. Anything else (a literal that
/// isn't the query argument, `concat!`, `format!`, a const, a chain that starts at an application
/// method, an `open("…")` whose literal is a path) is coarse `db`.
fn database(
    syn: &syntax::Syntax,
    callees: &std::collections::HashMap<Pos, Callee>,
    path: &str,
    name: &str,
    owner: &str,
    at: Pos,
) -> Vec<String> {
    if let Some(call) = syn.sql_at.get(&at).map(|&i| &syn.sql[i]) {
        // A macro's literal was found from the name as written; a renamed import
        // (`use sqlx::query as query_as`) can make that differ from the resolved name, so it
        // reads as coarse.
        let renamed = call.macro_name.as_deref().is_some_and(|w| w != name);
        match statement_literal(path, name, call).filter(|_| !renamed) {
            Some(lit) => {
                if let Some(access) = sql::scan(lit) {
                    return access.iter().map(sql::Access::effect).collect();
                }
            }
            // Not a statement's own literal: a call on a statement a literal gave.
            None if in_sql_client(path)
                && !CONNECTION.contains(&name)
                && chained_on_statement(syn, callees, call, name, owner) =>
            {
                return Vec::new();
            }
            None => {}
        }
    }
    if CONNECTION.contains(&name) {
        return vec!["db.connect".into()];
    }
    vec!["db".into()]
}

/// A macro of a SQL client crate: a database use whether or not rust-analyzer could expand it
/// (without `DATABASE_URL` or `.sqlx` data it can't, and the index then holds no call at all).
/// Deny by default: only the macros of `NO_DATABASE` run nothing. `migrate!` is a database use.
fn is_client_macro(sym: &scip::Symbol) -> bool {
    const NO_DATABASE: &[&str] = &["params", "named_params"];
    matches!(sym.descs.last(), Some(scip::Desc::Macro(n)) if !NO_DATABASE.contains(&n.as_str()))
        && in_sql_client(&sym.path())
}

/// The literal of a call that is a statement call of a SQL client, when it is its query argument.
fn statement_literal<'a>(path: &str, name: &str, call: &'a syntax::SqlCall) -> Option<&'a str> {
    if speaks_sql(path, name) && is_statement(name) {
        call.literal.as_deref()
    } else {
        None
    }
}

/// A call the index resolved: the function's path, its name, and the type it is a method of
/// (empty for a free function).
struct Callee {
    path: String,
    name: String,
    owner: String,
}

/// The statement types of the SQL clients: a call chained on a statement is silent only as a
/// method of one of these (`Connection`, `Pool`, `Client`, `Transaction` and `Executor` run any
/// SQL they are given, so a call on them is never silent).
const STATEMENT_TYPES: &[&str] = &[
    "Query",
    "QueryAs",
    "QueryScalar",
    "Map",
    "RawSql",
    "Statement",
    "CachedStatement",
    "SqlQuery",
    "UncheckedBind",
    "RunQueryDsl",
];

/// Row types: reading a column of a row the statement returned is silent.
const ROW_TYPES: &[&str] = &["Row", "PgRow", "SqliteRow", "MySqlRow", "Rows"];

/// Methods on a statement that take values and add no SQL (an allow-list: anything else in a
/// chain, `sql`, `push`, `push_str`, `into_boxed`, `bind_raw`, an unknown method, is coarse).
const BINDERS: &[&str] = &["bind", "persistent", "map", "try_map"];

/// Methods on a statement that run it.
const EXECUTORS: &[&str] = &[
    "execute",
    "fetch",
    "fetch_all",
    "fetch_one",
    "fetch_optional",
    "fetch_many",
    "load",
    "get_result",
    "get_results",
    "first",
    "query",
    "query_map",
    "query_and_then",
    "query_row",
    "insert",
    "exists",
];

/// Reading the rows an executor returned.
const ROW_READERS: &[&str] = &["get", "try_get", "get_unchecked", "try_get_unchecked"];

/// A call chained on a statement, silent only when the chain reads:
/// 1. the first call is a statement call of a SQL client with a literal the scanner reads, and it
///    only builds a statement (a free function such as `query`, or `prepare`), it doesn't run one;
/// 2. then calls that only bind values, each a method of a statement type and on the allow-list
///    `BINDERS`;
/// 3. then, at most one executor, a method of a statement type in `EXECUTORS`;
/// 4. then reads of a row.
///
/// The call being decided (`name`, `owner`) is the last of the sequence. A call that adds SQL, a
/// call on a connection or on whatever an earlier executor returned, or an unknown method, ends
/// the silence: the call is coarse `db`.
fn chained_on_statement(
    syn: &syntax::Syntax,
    callees: &std::collections::HashMap<Pos, Callee>,
    call: &syntax::SqlCall,
    name: &str,
    owner: &str,
) -> bool {
    let Some(first) = call.chain.first() else { return false };
    let lit = syn.sql_at.get(first).and_then(|&i| syn.sql[i].literal.as_deref());
    let Some(head) = callees.get(first) else { return false };
    let builds = head.owner.is_empty() || head.name == "prepare" || head.name == "prepare_cached";
    if !(speaks_sql(&head.path, &head.name) && is_statement(&head.name) && builds && lit.and_then(sql::scan).is_some())
    {
        return false;
    }
    // Stage 0: binders; 1: after an executor, rows.
    let mut ran = false;
    let rest =
        call.chain[1..].iter().map(|p| callees.get(p).map(|c| (c.path.as_str(), c.name.as_str(), c.owner.as_str())));
    for step in rest.chain(std::iter::once(Some(("", name, owner)))) {
        let Some((cp, n, o)) = step else { return false };
        // The call being decided has been checked to be in a client by the caller.
        if !cp.is_empty() && !in_sql_client(cp) {
            return false;
        }
        let statement = STATEMENT_TYPES.contains(&o);
        if !ran && statement && BINDERS.contains(&n) {
            continue;
        }
        if !ran && statement && EXECUTORS.contains(&n) {
            ran = true;
        } else if ran && ROW_TYPES.contains(&o) && ROW_READERS.contains(&n) {
        } else {
            return false;
        }
    }
    true
}

/// The calls whose query argument is SQL: `query`, `execute`, `prepare`… (never `open`, `connect`
/// or a method that takes a path, a URL or a name; `query_file!` takes a path).
fn is_statement(name: &str) -> bool {
    const STATEMENTS: &[&str] = &[
        "query",
        "query_as",
        "query_scalar",
        "query_with",
        "query_as_with",
        "query_scalar_with",
        "query_unchecked",
        "query_as_unchecked",
        "query_scalar_unchecked",
        "query_row",
        "query_map",
        "query_and_then",
        "query_one",
        "query_opt",
        "query_raw",
        "execute",
        "execute_batch",
        "execute_raw",
        "batch_execute",
        "simple_query",
        "prepare",
        "prepare_cached",
        "prepare_typed",
        "raw_sql",
        "sql_query",
        "from_string",
        "from_sql_and_values",
    ];
    STATEMENTS.contains(&name)
}

/// Whether the symbol is in a SQL client crate.
fn in_sql_client(path: &str) -> bool {
    const SQL: &[&str] = &[
        "sqlx::",
        "sqlx_core::",
        "sqlx_postgres::",
        "sqlx_sqlite::",
        "sqlx_mysql::",
        "sqlx_macros::",
        "postgres::",
        "tokio_postgres::",
        "deadpool_postgres::",
        "rusqlite::",
    ];
    SQL.iter().any(|p| path.starts_with(p)) || path.starts_with("diesel::") || path.starts_with("sea_orm::")
}

/// Whether the call is into a client whose string arguments are SQL.
fn speaks_sql(path: &str, name: &str) -> bool {
    in_sql_client(path)
        && (!path.starts_with("diesel::") || name == "sql_query")
        && (!path.starts_with("sea_orm::") || matches!(name, "from_string" | "from_sql_and_values"))
}

/// Calls into a client that touch no table: opening and closing connections and transactions.
const CONNECTION: &[&str] = &[
    "begin",
    "commit",
    "rollback",
    "connect",
    "connect_with",
    "connect_lazy",
    "connect_lazy_with",
    "acquire",
    "close",
    "ping",
    "transaction",
    "build_transaction",
    "begin_transaction",
    "start_transaction",
    "begin_with",
    "transaction_async",
    "open",
    "open_in_memory",
    "establish",
    "new",
];

/// Why a database call is coarse, for the facts' notes.
fn coarse_note(syn: &syntax::Syntax, at: &Loc, via: &str, pos: Pos) -> String {
    let why = match syn.sql_at.get(&pos).map(|&i| &syn.sql[i]) {
        Some(c) if c.literal.is_some() => "its SQL isn't a statement on named tables the scanner reads",
        _ => "it has no SQL string literal (built at runtime, or a query builder)",
    };
    format!("{at}: `{via}` may touch any table: {why}")
}

/// Whether the `let` binding at `at` holds the guard or transaction (its type says so), so the
/// scope lasts as long as the binding.
fn binds(d: &scip::Document, at: Pos, kind: &str) -> bool {
    let Some(o) = d.occurrences.iter().find(|o| o.definition && o.start == at) else { return false };
    let Some(s) = d.symbols.iter().find(|s| s.symbol == o.symbol) else { return false };
    let ty = s.signature.split_once(':').map(|(_, t)| t).unwrap_or(&s.signature);
    match kind {
        "lock" => ty.contains("Guard"),
        _ => ty.contains("Transaction"),
    }
}

/// Checks that rust-analyzer can read the standard library. Without its source, calls such as
/// `Mutex::lock` and `thread::sleep` go unseen, and broken rules would seem to hold.
fn std_source(dir: &Path) -> Result<(), String> {
    if std::env::var_os("RUST_SRC_PATH").is_some_and(|p| Path::new(&p).is_dir()) {
        return Ok(());
    }
    let out = std::process::Command::new("rustc")
        .args(["--print", "sysroot"])
        .current_dir(dir)
        .output()
        .map_err(|e| format!("rustc: {e}"))?;
    if !out.status.success() {
        return Err(format!("rustc --print sysroot failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    has_std_source(Path::new(String::from_utf8_lossy(&out.stdout).trim()))
}

fn has_std_source(sysroot: &Path) -> Result<(), String> {
    if sysroot.join("lib/rustlib/src/rust/library/std").is_dir() {
        Ok(())
    } else {
        Err("the standard library's source isn't installed (`rustup component add rust-src`)".into())
    }
}

/// The SCIP index of the crate, from the cache if no source file changed since.
fn index(dir: &Path) -> Result<Vec<u8>, String> {
    std_source(dir)?;
    let cache = dir.join("target/assay/facts");
    let (file, keyfile) = (cache.join("index.scip"), cache.join("index.key"));
    let key = fingerprint(dir);
    if std::fs::read_to_string(&keyfile).is_ok_and(|k| k == key) {
        if let Ok(b) = std::fs::read(&file) {
            return Ok(b);
        }
    }
    std::fs::create_dir_all(&cache).map_err(|e| format!("{}: {e}", cache.display()))?;
    let out = std::process::Command::new("rust-analyzer")
        .arg("scip")
        .arg(dir)
        .arg("--output")
        .arg(&file)
        .current_dir(dir)
        .output();
    let out = match out {
        Ok(o) => o,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err("rust-analyzer isn't installed (`rustup component add rust-analyzer`)".into())
        }
        Err(e) => return Err(format!("rust-analyzer: {e}")),
    };
    // A rustup proxy without the component installed exits with an error and says so.
    if !out.status.success() || !file.is_file() {
        let err = String::from_utf8_lossy(&out.stderr);
        let last = err.lines().rfind(|l| !l.trim().is_empty()).unwrap_or("no output");
        return Err(format!("rust-analyzer scip failed: {last}"));
    }
    let _ = std::fs::write(&keyfile, key);
    std::fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))
}

/// The sources' paths, sizes and modification times: when any changes, the index is rebuilt.
/// Tests, benches and examples aren't read, so they don't count.
fn fingerprint(dir: &Path) -> String {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().into_owned();
            if p.is_dir() {
                // Tests aren't read, and `assay test` rewrites `tests/assay.rs` every run.
                if !matches!(name.as_str(), "target" | ".git" | "node_modules" | "tests" | "benches" | "examples") {
                    stack.push(p);
                }
            } else if name.ends_with(".rs") || name == "Cargo.toml" || name == "Cargo.lock" {
                let m = e.metadata().ok();
                let len = m.as_ref().map(|m| m.len()).unwrap_or(0);
                let t = m
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_nanos())
                    .unwrap_or(0);
                out.push(format!("{} {len} {t}", p.strip_prefix(dir).unwrap_or(&p).display()));
            }
        }
    }
    out.sort();
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_toolchain_without_the_standard_librarys_source_is_refused() {
        let dir = std::env::temp_dir().join(format!("assay-sysroot-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(has_std_source(&dir).unwrap_err().contains("rust-src"));
        std::fs::create_dir_all(dir.join("lib/rustlib/src/rust/library/std")).unwrap();
        assert_eq!(has_std_source(&dir), Ok(()));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
