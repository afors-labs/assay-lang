# Rust binding

How a spec's names map to Rust, and what `assay emit rust` writes. The reference (§13) leaves
entry kinds and options to each language's binding document; this is Rust's.

## The `bind` block

```
bind examples::pricing::options = rust("pricing/rust") {
    Pricer = trait("pricing::Pricer")
    BlackScholes = type("crate::models::Bs")
}
```

- **The root** is the crate's folder, relative to the project (the folder of `assay.toml`), or
  to the bind file's folder for a file outside every project. `assay test` runs there unless
  `--crate-dir` says otherwise. When that is a different package, such as the driver crate for
  another language's implementation, the block doesn't apply to it.
- **Entries** give the path of an item the code names or places differently. A path starts
  with the crate's name or `crate::`. The tests import it under the spec's name
  (`use pricing::models::Bs as BlackScholes;`), so the rest of the mapping below applies
  unchanged. Names with no entry are at the crate root under the spec's name.

| Kind | Names | Example |
|---|---|---|
| `trait` | an `interface` or `external` | `Pricer = trait("pricing::Pricer")` |
| `type` | a `record`, `enum`, `component` or `type` | `BlackScholes = type("pricing::models::Bs")` |
| `function` | a sketch's `fn` | `categorise = function("categorise::core::categorise")` |
| `module` | a `component` or `subsystem` (for code facts); `assay conform` checks that the module exists and calls each operation as a function of it (`Net::ping(host)`); a component bound to a module can't `provides` an interface (`C003`); `module("crate")` is the crate root's own items, not its submodules' | `checkout = module("shop::checkout")` |
| `file` | a `surface` | `graphql_schema = file("schema.graphql")` |

Operations, fields and variants keep the spec's names.

## Conformance

`assay conform FILE…` compares the spec with the crate its `bind` block names (or
`--crate-dir DIR`). It writes a small crate under `target/assay/conform` that depends on
yours, with one *probe* per thing to check, and runs `cargo check` on it. For a store's rows it then builds the probe crate and *runs* it
(`cargo test --lib`), which calls your rows' `Row` methods, so `conform` runs code of yours as
`assay test` does. Each cargo step is stopped after `[check] conform_timeout` seconds (default
300). What it finds can't break your own build. Each probe uses the code exactly as the emitted tests do:

| Probe | Planned (`C001`) when | Differs (`C004`) when |
|---|---|---|
| an item exists | rustc can't find it | |
| a record's field, read as `&x.f` | there is no such field | it has another type, or is private |
| a record built from its fields, `R { f, … }` | | the struct has fields the spec doesn't declare |
| an enum's variant, built | there is no such variant | its values have other types |
| an enum matched on every variant | | (the code has more variants: `C005`, a note) |
| an interface's operation, called as the tests call it (`s.op(&a, 1.0)`) | the trait has no such method | it takes or returns something else |
| an external, implemented by a fake with the stubs' signatures | the trait has no such method | it requires methods the spec doesn't declare |
| a component, built as the tests build it, and its `provides` | it doesn't implement the interface yet | it has other fields, or no `new`/`Default` where one is needed |
| a record or enum is `Clone + Debug` | | it isn't |
| a store's frame: its row type (`OrdersRow`) exists, and each column is read as `&x.col` | the type, or the field, is missing | a column has another type or is private |
| a row built from its columns, `OrdersRow { col, … }` | | the struct has fields the frame doesn't declare |
| a row type is `assay_runtime::Row` | | it doesn't implement it, or the crate doesn't depend on `assay-runtime` (an error, as for `Clone + Debug`: the store can't hold the row without it, so its checks can't wait) |
| a row's `Row::TABLE`, `key()` and `unique()`, asked of a sample row (below) | | the table name differs, `key()` isn't the `@key` column (or `id`), or `unique()` doesn't name exactly the `@unique` columns |

**Store rows.** The first three row probes work as for a record. `TABLE`, `key()` and `unique()`
can't be probed by compiling: `key` and `unique` are methods that need a row, and a `const`
can't call one or compare two strings on stable Rust. So after the probes pass, `assay conform`
adds one `#[test]` per row to the same small crate (`cargo test --lib`), which builds a row with
a distinct sample value in each column, asks it, and prints what differs from the spec; each
shows as one `C004` naming the row and the answer. Each answer is asked under `catch_unwind`:
a `key()` or `unique()` that panics (a `todo!()`) is one `C004` for that row, never an aborted
run. A row that already has a finding gets the probes only, and so does one with a column of a
type it can't make a sample for (an enum with no plain variant, an opaque type) or a key that
isn't a string, `id` or integer column; `assay conform` prints a `note:` line on stderr for each of
these rows, with the reason. A `date`, a relation and a record of such columns are sampled.

`assay conform` now builds and runs a probe crate, which is a full extra build for a large crate.
`assay test` compares first, so it inherits this and the findings. A wrong key or `unique()`
stops `assay test` with exit 1.

rustc stops at names it can't resolve before it checks types, so `assay conform` runs in passes:
each leaves out what the last found missing, and every probe that mentions it. The stubs
(`--stubs`) conform by construction; a test checks that for every example.

`assay test` compares first. A check that needs something planned is emitted as an ignored test
and reported **planned**, with what it waits for; the others run. If anything differs, it stops
before running and prints the findings instead of compile errors in generated code.

## Code facts

`rules` and `effects` are checked statically, against facts read from the crate (reference
§5.1, §9): `assay rules FILE…`, and `assay test` with the other checks. rust-analyzer's SCIP
index (`rust-analyzer scip`, kept in `target/assay/facts` until a source file changes) says
what every name in the code refers to, across crates; a syntax pass adds what the index
doesn't record. Only the crate's own source is read: not `tests/`, `benches/`, `examples/`, or
`#[cfg(test)]` and `#[test]` code. `assay rules --facts` prints what was read, as JSON.

| Fact | From |
|---|---|
| a function, and the type and trait of its `impl` | the index's definitions |
| a call or reference to the crate's own code | the index's references |
| an effect | a call into another crate that has one (below) |
| `await` | each `.await`, also inside macros such as `select!` |
| a **lock** scope | a call the index resolves to `Mutex` or `RwLock` (`std`, `tokio`, `parking_lot`, …) `lock`, `read`, `write` and the like. A guard bound by `let` is held to `drop(guard)` or the end of its block; any other guard is a temporary, held to the end of the statement (all of a `match` or `if let`) |
| a **db.transaction** scope | a closure passed to a client's `transaction(…)`; or a transaction bound by `let` (`pool.begin()`), until its `commit()`, `rollback()` or the end of the block |
| an **executor** scope | an `async fn` body, `async` block or async closure, less any closure handed to `spawn_blocking`, `block_in_place` or a thread |

Calls into other crates have these effects; `std` is matched by its public module and the
function's name, since its own modules move between releases:

| Effect | Calls |
|---|---|
| `blocks` | `std::thread::sleep`, `join`, `recv` and `wait` in `std::sync`, `std::fs`, `std::net`, `block_on`, `reqwest::blocking`, `ureq`, the synchronous database clients |
| `net` | `std::net`, `tokio::net`, `reqwest`, `hyper`, `tonic`, `tungstenite`, `lettre`, … |
| `fs.read`, `fs.write` | `std::fs`, `tokio::fs` (writes: `write`, `create`, `remove_*`, `rename`, `copy`, …) |
| `db.read(t)`, `db.write(t)`, `db.write(t.col)`, `db.connect`, `db` | `sqlx`, `diesel`, `postgres`, `tokio-postgres`, `rusqlite`, `sea-orm`, `mongodb`, `redis`, `sled`: see **Database tables** below |
| `http.serve` | `axum::serve`, `actix_web`'s and `warp`'s servers, `hyper::server`, `rocket` |
| `clock` | `now` and `elapsed` in `std::time`, `tokio::time`, `chrono`'s `now` |
| `random` | entropy only: `thread_rng`, `OsRng`, `from_entropy`, `getrandom`, `Uuid::new_v4` (a seeded generator is pure) |
| `env`, `process` | `std::env`, `dotenvy`; `std::process` and `tokio::process` |

**Database tables.** A call into one of those clients is read for the SQL it is given, so the
effect names the tables (reference §5.1):

- **Reads a fact only from a call it fully understands.** The SQL must be **one string literal**
  (`"…"`, `r#"…"#`, `&"…"`) passed **directly as the query argument** of a statement call of a SQL client
  (`sqlx`, `postgres`, `tokio-postgres`, `deadpool-postgres`, `rusqlite`, `diesel::sql_query`,
  `sea-orm`'s `Statement::from_string` / `from_sql_and_values`): `query`, `query_as`, `query_scalar`, `execute`,
  `execute_batch`, `prepare`, `query_row`, … (the list is in `facts/mod.rs`, `is_statement`). Concatenation,
  `concat!`, `format!`, a constant from elsewhere, a literal that isn't the query argument (the first
  argument; the second of `Statement::from_string`), or a literal given to `open`, `connect` or a
  `query_file!` macro (a path or a URL) is **`db`**. The strings of `mongodb`, `redis` and `sled` are never
  scanned. An invocation of any macro of a SQL client crate (`sqlx::query!`, `query_as!`, `query_scalar!`,
  `query_unchecked!`, `query_file!`, `migrate!`, …) is a database use (deny by default; only `params!` and
  `named_params!` run nothing), expanded or not (without `DATABASE_URL` or `.sqlx`
  data the index holds no call for it): precise only when it is a `query`-family macro called by its own name (a renamed import such as
  `use sqlx::query as q` is coarse) and its whole query is one string literal the scanner reads (for
  `query_as!`, the literal after the output type), **`db`** otherwise. A call chained on the macro follows
  the same rules as one chained on `query(…)`. An invocation of a crate's own `macro_rules!` whose body names a SQL client is **`db`** too, since its
  expansion isn't read.
- **The scanner reads an accepted subset of SQL** (reference §5.1): one statement, plain
  `SELECT … FROM … [JOIN …]`, `INSERT INTO t`, `UPDATE t SET col = <simple expression>, …`,
  `DELETE FROM t`. `INSERT INTO t` and `UPDATE t` and `DELETE FROM t` are `db.write(t)`; `FROM t` and `JOIN t`
  are `db.read(t)`. `UPDATE t SET a = …` is `db.write(t.a)`; every other column form (`INSERT INTO t (a, b)`,
  `SET (a, b) = …`, `SET x.a = …`) stays `db.write(t)`. Quoted names (`"t"`: letters, digits, `_`) are read as
  written; unquoted ones are folded to lower case. A word after a `.` is always a name.
- **Anything outside the subset is unreadable, so any table:** `$` other than `$n`, `[`, backticks, `#`, `@`,
  a backslash, `\r` and other control characters, `E'`/`N'`/`X'`/`U&` prefixes, non-ASCII outside strings and
  comments, `WITH`, `MERGE`, `REPLACE`, `UNION`/`INTERSECT`/`EXCEPT`, `USING`, `INTO` outside `INSERT INTO`,
  `RETURNING`, `ON CONFLICT`, `EXECUTE`, `PREPARE`, `COPY`, `TABLE`, DDL, `STRAIGHT_JOIN`, a modifier such as
  `LOW_PRIORITY`, a number glued to a word (`1INTO`, `0x1F`), `/*! … */` and `/*M! … */` comments, `x IN name`
  without parentheses, a clause word used as an alias or column name (`FROM a offset, b`), a subquery in `SET`, a schema-qualified name
  (`audit.orders`: schemas are not yet supported), a table list the scanner can't follow, more than one
  statement.
- SQL **functions, procedures and triggers are out of scope**: `SELECT purge_orders() FROM a` is
  `db.read(a)`, and what the function's body does isn't seen.
- The calls chained on that statement (`.bind(x)`, `.execute(&pool)`, `.fetch_all(&pool)`) add
  nothing, and neither does a string given to `bind…` (a value, not SQL). That holds only when the first
  call of the chain is a builder (a free `query(…)`, or `prepare`) whose literal was read, every call after it
  is a method of a statement type (`Query`, `QueryAs`, `Map`, `Statement`, `SqlQuery`, …) on a short allow-list
  (`bind`, `map`, `try_map`, `persistent`, then one executor such as `execute` or `fetch_*`, then `get`/`try_get`
  on a row). `connect("postgres://…")?.execute(&sql)`, `self.conn("…").execute(&sql)`,
  `query_row("…", …)?.execute(&sql)`, and any call that can add SQL (`sql`, `push`, `into_boxed`, `bind_raw`)
  are `db`. A closure passed to a call is ordinary code: its own calls give their own facts.
- Effects inside `macro_rules!` bodies (other than a body that names a SQL client, above) and `cfg(not(rust_analyzer))` code aren't seen.
- A trait method called through a generic bound (`fn run<E: Executor>(e: E)`) resolves to the trait, so the
  impl's own SQL isn't seen.
- Calls that only open or close (`begin`, `commit`, `rollback`, `connect`, `acquire`, `close`, `open`, …)
  and have no SQL are `db.connect`: not a table, allowed by any `effects` entry for `db`.
- **Anything else stays `db`, any table, and fails closed:** SQL built at runtime (`format!`,
  concatenation, a variable, a constant), a literal the scanner can't read as one of those statements
  (DDL, `TRUNCATE`, `COPY`, `CALL`, a table named by a placeholder, a table function), or a call through a
  query builder or ORM. Such a site is never read as "no write": it breaks
  `effects db.write(orders)` and matches `only_effect(Outbox, db.write(outbox))`. Only a bare `db`,
  or a bare `db.read` together with a bare `db.write`, allows it; `effects db.read` alone does not.
  Each is listed in the facts' `notes`
  (`assay coverage`, `assay rules --facts`) as "may touch any table", with where and why.

A function's effects include those of what it calls, when the call is static: a function, an
inherent method, or a trait method on a known type. A call through `dyn Trait` or a generic
bound isn't followed: what it does is the interface's business, checked at each
implementation against the interface's own `effects`.

The spec's names reach the code through `bind` as the tests do: a component is the type a
`type(…)` entry names (its methods), or every function in the module a `module(…)` entry
names; an interface is the trait a `trait(…)` entry names, and its implementations; a name
with no entry is the type or trait of that name.

**Coverage** (`assay coverage FILE…`, reference §13) reads the same facts. A record, enum,
opaque `type` or component covers its type and the type's methods; an interface, its trait,
the trait's declarations and every implementation's methods (credited to the implementing type
when the spec names it too); a store's `frame orders`, the row type `OrdersRow`; a sketch's
`fn f`, the free function `f` (or what a `function(…)` entry names); a component or subsystem
bound to a module, everything in the module. A refinement such as `type Money = decimal
@unit(GBP)` is its base type, so has no code of its own. Reached code is found by following
references from covered functions, and a type reached brings its methods. A type the spec
doesn't name that implements an interface it does is reported with a hint: a component for it
would bring it under the tests. `--all` lists every type, trait and function with its status;
`--format json` gives the same as data.

## Drafting a spec from code

`assay draft --from-code DIR [--package NAME] [--out FILE.assay] [--force]` writes a first spec
for a library crate (reference §13): the crate's public items, from its source, and the direct
effects of each function, from the same facts as `assay rules`. `--package` picks a crate in a
folder that holds several. The `bind` root is the crate's folder relative to the project, or to
the spec's folder.

| Code | Draft |
|---|---|
| a struct with named fields, deriving (or implementing) `Clone` and `Debug` | a `record` of its public fields; open (`..`) when it has private fields or a field with no spelling, which is a comment |
| any other struct (tuple, no public fields, no `Clone` or `Debug`) | an opaque `type`, with a comment saying why |
| an enum | an `enum`; a variant with no spelling is a comment; an enum without `Clone` and `Debug` is an opaque `type` |
| `pub type A = T` | `type A = T`, opaque when `T` has no spelling |
| a trait | an `interface` of the methods the tests could call: `&self`, numbers and `bool` by value, the rest by reference, an owned result. The others are comments with the reason |
| a public module's free functions | a `component` named after the module, bound with `module(…)`, one operation each |
| a type from `std` with no spelling here (`Duration`) | an opaque `type` bound to its path |
| generic items, `Arc<T>`, `impl Trait`, `usize`, … | a comment with the Rust declaration and the bounds |

Only items a user of the crate can name are written: `pub` ones in `pub` modules, or re-exported
by a `pub use` at the root. Private, `pub(crate)` and test-only items are left out. Names that
two modules share are prefixed by the module's.

The draft reads the crate with rust-analyzer, which runs the crate's build scripts and proc
macros, and runs `git rev-parse` and `git status` in the crate's folder for the header, so that
folder's git configuration (for example `core.fsmonitor`) runs too: draft only code you would
build. Text from the code that goes into a comment is put on one line, bind strings are escaped,
the package name must be letters, digits, `-` and `_`, and the draft is parsed before it is
written and refused (by the library as well as the command) if it holds anything but
declarations and the `bind` block. Only the crate's own source is read: a `#[path]` that names a
file outside the crate is skipped, with a comment that gives the attribute's value, never the
machine's own path.

Each function's direct effects are written as `// observed effects: net, clock` (`none` when the
facts show none); a call through a function the code doesn't follow isn't included, so the
comment says what was seen, not what is true. The draft has no `effects` lines for the author
to inherit by accident.

## Type mapping

Every name is the spec's own, found at the root of the crate under test (`use <crate>::*`).

| Spec | Rust |
|---|---|
| `record R { f: T, … }` | `pub struct R { pub f: T, … }`, deriving `Clone` and `Debug` |
| `enum E { A, B(T), C { f: T } }` | `pub enum E { A, B(T), C { f: T } }`, deriving `Clone` and `Debug` |
| `interface I { fn op(a: A) -> Result<R, E> }` | `pub trait I { fn op(&self, a: &A) -> Result<R, E>; }` |
| `component C { provides I  param p: T }` | `pub struct C { pub p: T }` (no parameters: `pub struct C {}`), deriving `Debug`, with `impl I for C` |
| `external X { async fn op(…) }` or `{ fn op(…) }` | `pub trait X { async fn op(&self, …); }`, or `pub trait X { fn op(&self, …) -> …; }`: the tests pass a recording fake |
| a component that `uses X` (an external) | a type parameter and a field named after it: `pub struct Shop<TPayments> { pub payments: TPayments, … }`, with `impl<TPayments: Payments> Checkout for Shop<TPayments>` |
| a component whose `effects` write a store `db` | a field `pub db: assay_runtime::Db` |
| a component that writes a store and provides nothing | runs in the background: `pub async fn step(&self) -> bool` does one unit of work and returns `false` when there was none |
| `store db { frame orders { … } }` | `pub struct OrdersRow { … }` with `impl assay_runtime::Row`: the table's name, its key (the `@key` column, or `id`), its `@unique` columns, and each column as text |
| a sketch's `fn f(a: A) -> R` | `pub fn f(a: &A) -> R` at the crate root |
| `f64`, `i32`, `i64`, `u32`, `u64`, `bool` | the same |
| `string`, `id` | `String` |
| `bytes` | `Vec<u8>` (passed as `&[u8]`) |
| `decimal` | `assay_runtime::Dec` (exact; `+`, `-`, `*`, `sum`) |
| `date` | `assay_runtime::Date` (a day count; `Date::parse("2026-10-03")`) |
| `List<T>`, `Set<T>`, `Map<K, V>` | `Vec<T>`, `BTreeSet<T>`, `BTreeMap<K, V>` |
| `Option<T>`, `Result<T, E>`, `(A, B)` | the same |

- **Arguments:** numbers and `bool` are passed by value, everything else by reference (a list
  as a slice, `&[T]`, and text as `&str`, in the stubs; the tests pass `&Vec<T>` and
  `&String`, which coerce).
- **Fallibility:** a fallible operation returns `Result`. Its `Err` fails a case where its result
  is used (reference §7.3).
- **Units** are erased: `f64 @unit(CCY)` is `f64`.
- **Async:** an `async fn` is an `async fn` in the trait (static dispatch; the stubs allow
  `async_fn_in_trait`).
- **Not mapped yet:** `timestamp` and `duration`.
  `decimal` and `date` use the runtime's own types for now, so a spec with them needs
  `assay-runtime` as a dependency, not only a dev-dependency. Options to map them to
  `rust_decimal` or `chrono` belong in the `bind` block.

`assay emit rust FILE --crate NAME --stubs` writes these items with `todo!()` bodies, as a
starting point for an implementation.

## Emitted tests

`assay emit rust FILE --crate NAME --out tests/assay.rs` writes one `#[test]` per check. Each
test runs on `assay-runtime` (a dev-dependency), in gate mode by default.

- **Binders:**
  - A generated input draws from its type's generator, narrowed by the entry's `where`
    comparisons with a constant and fixed by its `given`.
  - `given f is Ids(ids)` draws only that variant, generating what's inside, and binds the
    pattern's names with `let Filter::Ids(ids) = f.clone() else { unreachable!(…) };` before
    the property. Variants with named fields aren't supported yet.
  - An interface binder draws one of the components that provide it (less `except`), with
    their parameters drawn from their ranges.
- **Bodies:**
  - Each conjunct is checked on its own, so a failure names the comparison and both sides.
  - Comparisons of `f64` values use the entry's tolerance.
  - The relational forms call the runtime (`rel::increasing`, `rel::homogeneous`, `rel::slope`, …).
- **Formula checks:**
  - `reference` builds the subject with the parameters in `at:`.
  - `stderr:`/`seeds:` set the subject's `seed` parameter.
  - `converges` compares against the formula's own `reference`.
- **Stateful checks** (below) run in an `assay_runtime::World`.
- **Concurrency and delivery checks** (below) run on a controlled scheduler where there is one.
- **What can't run yet:** budgets, data binders (`x in C`), a stateful law over an
  interface several components provide, and
  `@cancel_safe` on an operation other than a delivery's receive are emitted as `#[ignore = "unchecked: …"]` tests that
  give the reason, so they show as unchecked instead of disappearing.

### Stateful checks

A law `under faults(…)`/`crash`, a law that reads the store, recorded calls or calls an async
operation, and every invariant run in a **world** (reference §8.6), built fresh for each case:

- **The store** is in memory: one table per frame, with keys, `@unique` columns and the
  transitions of every `machine`. A transaction (`db.begin()`) reads a snapshot taken at its
  first read; `commit` applies all its writes or none, and fails with
  `StoreError::Conflict` if a row it writes changed since it read (as Postgres'
  `REPEATABLE READ` does), or `StoreError::Duplicate` for a key or `@unique` value taken.
- **Externals** are recording fakes, emitted with the tests. Each call is recorded with its
  arguments and `ok`. The response is the `given` one, or a generated `Ok`; under
  `faults(X)` one call in four instead returns a generated declared `Err`, or times out: it
  takes effect, and its caller never hears back. An operation that isn't `async` is faked
  the same way, by a synchronous call (`World::call_sync`) with the same choices and records.
  It has no await point to stop at, so a timeout, a crash after the call, or a case that runs
  out of choices cuts the action short by unwinding with a private panic payload (no panic
  hook, no output); `World::run` and `concurrently` catch it and carry on as they do for an
  `async` call that never returns (the action's result is `None`; a crash restarts). Any other
  panic is re-raised unchanged, so a real panic in the code under test still fails the case.
  **The subject must not catch it**: a `catch_unwind`, or a thread pool or `spawn_blocking`
  that turns a panic into an error, around a call to an external swallows the marker. Whether
  the action then returns, awaits, or calls another external, the case fails with "the subject
  caught assay's timeout unwind".

  Limitations of cutting a synchronous call short by unwinding (a real cancellation or restart
  drops the future or starts a fresh process; neither unwinds):
  - A lock the cut-short call held is poisoned, and the component is the same one after a
    restart (components aren't rebuilt on restart yet; follow-up ASSAY-RESTART-REBUILD). A later
    panic that is a `PoisonError`, in a case where assay cut a call short and where no other real
    panic happened on that thread, therefore makes the case **inconclusive** with that reason,
    never a violation; the reason is shown on every verdict that has such cases, not only a
    vacuous one. A `Drop` that branches on
    `std::thread::panicking()` takes its panic branch where a real cancellation wouldn't.
  - A `Drop` that panics, or an `extern "C"` frame, between the action and the call aborts the
    process during the unwind. The panic hook prints a line saying why, but the case can't be
    reported.
  - A `Drop` that calls a synchronous external while the unwind is in flight has its call
    recorded and gets its response; it is never cut short again. If the case has run out of
    choices there, the process aborts (a line says why). A destructor's call after a crash is
    also recorded, though a real crash runs no destructors (ASSAY-RESTART-REBUILD).
  - A synchronous call made outside `World::run` (a `then` check, a `where` condition) that is
    cut short leaves the case inconclusive, with that reason. It also draws choices, can be the
    crash point and is recorded, so a `then` that counts that operation's calls counts the
    check's own. If the subject swallows the marker there, or panics before its poll returns,
    the case fails as "caught", not as a value the check judged.

- **The scheduler** runs `concurrently(…)`'s actions one step at a time, choosing at every
  await point (a read, a commit, a call to an `async` external) which goes next. A
  synchronous call to an external is a crash point and a fault point, never a switch point:
  nothing else runs during it, so a `concurrently` that holds over synchronous externals has
  not explored races between them. That needs a runtime that controls threads (decision D13).
- **Crash points:** under `crash`, one case in four stops after one effectful operation (a
  commit or a call), drops everything not committed, restarts, and runs the background
  components until they're idle.
- **The starting state** is generated: keyed tables draw a row for most ids of the pool, so
  the ids a case draws usually exist; a machine's column starts in one of its initial states;
  columns are bounded by the invariants' simple comparisons. It is drawn again, up to 16
  times, until every invariant and the law's `where` hold.

A law's test checks every invariant after every effectful step, runs the body (an action
cut short by a crash or a timeout makes the case inconclusive, unless it is the left of
`then`), then lets the background components finish and checks the `eventually` invariants.
An invariant's own test is a random walk: up to three steps of one or two concurrent calls to
the operations of the components that write the store, with only that invariant checked.

Every schedule, response, fault and crash point is a choice of the case, so a failure shrinks
and replays like any other, and the report lists the steps it took:

```
idempotent: violated (58 cases, 5 edge cases)
  invariant `charged` broken after commit ~orders[order:a] +outbox[order:a:paid]: …
    key = "a"
    db.stock = [StockRow { sku: "id0", available: 1 }]
    steps = commit +orders[order:a] ~stock[id0]; Payments.charge PaymentsCharge { …, ok: true }, timed out; …
```

[examples/shop/rust](../../examples/shop/rust) is a worked example.

### Concurrency and delivery checks

A component that provides an interface with `@concurrency` or `@delivery` holds state beyond
its parameters (locks, a queue). It derives `Debug` and `Default` instead of `Clone`, and the
tests build it with `C::default()`, then set its parameters, so its private fields are its own.
If it also uses externals or writes a store, the stubs give it a constructor instead,
`pub fn new(params…, externals…, stores…) -> Self`, which sets its own fields too, and the
tests build it with that.

- **`linearizable: M`** (reference §5.4): up to four generated calls run one at a time, then
  two or three threads of one to three calls each run on one component at once. The results
  must match some one-at-a-time order on a fresh `M::default()`. The component must be
  `Send + Sync`, and the operations synchronous. Each case tries four schedules, each on a
  fresh component.
  - `assay conform` checks this, so a miss reads as `C004` naming the component instead of
    rustc's error in generated test code: one probe that each component providing the
    interface is `Send + Sync` (the finding says which it lacks: an `Rc` field isn't `Send`, a
    `Cell` isn't `Sync`); one per operation that it isn't `async` (an `async fn` returns a
    future, which the tests can't print); and one that `M` is `Default` and `Debug`. The
    model runs on one thread, so it needs no `Send` or `Sync`: it may hold a `RefCell`.
  - With the runtime's `shuttle` feature, the threads are [shuttle](https://docs.rs/shuttle)'s
    and every switch between them is a choice of the case, so a failure shrinks and replays.
    Switches inside an operation are explored only where it uses `shuttle::sync`'s locks, so
    an implementation switches its `Mutex` under a feature of its own:
    ```toml
    [features]
    shuttle = ["dep:shuttle", "assay-runtime/shuttle"]
    ```
    ```rust
    #[cfg(feature = "shuttle")]
    use shuttle::sync::Mutex;
    #[cfg(not(feature = "shuttle"))]
    use std::sync::Mutex;
    ```
  - Without it, the threads are the operating system's. The verdict records
    `"threads": "real"`, and a failure can't be replayed.
- **`@delivery`, `@ordering` and `@cancel_safe`** run in a world. One to three senders call
  `send:` with one to four generated messages each, at once. The scheduler chooses who goes
  next at every await point. Messages arrive one of two ways:
  - `receive:`: one receiver calls it alongside the sends. Once every send has returned,
    receiving stops when a receive has waited 16 polls for nothing;
  - `to: X.op`: the component calls `X.op` on its recording fake, under `faults(X)`, so one
    call in four fails with a declared `Err` or times out. A call answered `Ok` is an arrival.

  Then:
  - delivery compares what was sent with what arrived, as the mode says;
  - ordering compares first arrivals for every pair of sends where one returned before the
    other started;
  - cancel safety drops one call in three after one or two polls (the receive, or the send if
    `@cancel_safe` is on the send), then checks delivery. A dropped send's message may arrive
    or not, but whole.

  A receive that waits must yield to the scheduler rather than block the thread.
  [examples/concurrency/rust](../../examples/concurrency/rust) is a worked example.

`assay test FILE --crate-dir DIR` does both steps: it writes `DIR/tests/assay.rs`, runs it with
cargo and reports each check as holds, violated, vacuous or unchecked, with the runtime's
report for each failure. It exits 1 if any check is violated or vacuous. Each check writes its
verdict record, as JSON, to a directory for the run under `DIR/target/assay`, as
`<package>/<entry>.<binding>.json`, and the report is read from those. `--seed N` explores with run seed N; `--cases N` changes the case count.

`measure(cmd)` in a sketch runs the command with `sh -c` from the crate's directory and reads
one number from the last line of its output.

A failing test prints the shrunk counterexample, the seed and an `ASSAY_REPLAY=…` value that
replays it. `ASSAY_SEED=n` explores with another run seed, and `ASSAY_CASES=n` changes the case
count.

**The regression corpus** is `assay.regressions` beside the crate's `Cargo.toml`
(`ASSAY_CORPUS` names another file, or none if empty). Commit it. It has one JSON object per
line: package, entry, binding, generator version, choices, the run seed that found it, and the
failure's first line. An explore run appends each counterexample it finds, unless that line is
already there. Every run, gate or explore, replays an entry's lines before its generated cases.
A line recorded by another generator version is skipped, and the count of skipped lines is
reported.

For code in another language, `--driver CMD` writes these items as proxies that send each call
to a process running it ([the driver protocol](driver.md)).

[examples/pricing/rust](../../examples/pricing/rust) is a worked example: an implementation of
the pricing spec with its emitted tests. [examples/shop/rust](../../examples/shop/rust) is one
with a store, externals and a background component.
