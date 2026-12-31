//! The emitter over the examples. The pricing example's emitted tests and stubs are checked
//! in (`examples/pricing/rust`); set `UPDATE_SNAPSHOTS=1` to rewrite them after an intended
//! change, then review the diff.

use assay_bind_rust::{emit, proxies, stubs, Options};
use assay_check::Analysis;
use std::path::{Path, PathBuf};

mod common;

fn root() -> PathBuf {
    PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("run under cargo")).join("../..")
}

fn module(rel: &str) -> assay_ir::Module {
    let path = root().join(rel);
    let src = std::fs::read_to_string(&path).unwrap();
    source(&Path::new(rel).file_name().unwrap().to_string_lossy(), src)
}

fn source(name: &str, src: String) -> assay_ir::Module {
    let mut an = Analysis::new();
    let f = an.set_file(PathBuf::from(format!("/examples/{name}")), src);
    assay_ir::lower(&an, &[f])
}

fn opts(krate: &str) -> Options {
    Options::new(krate)
}

fn snapshot(rel: &str, got: &str) {
    let path = root().join(rel);
    if std::env::var("UPDATE_SNAPSHOTS").is_ok() {
        std::fs::write(&path, got).unwrap();
        return;
    }
    let want = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(got == want, "{rel} is out of date; review and rerun with UPDATE_SNAPSHOTS=1\n--- got\n{got}");
}

/// The options `assay test` uses for the pricing example: its `bind` block's paths.
fn pricing_bound() -> Options {
    let mut an = Analysis::new();
    for f in ["options.assay", "bind.rust.assay"] {
        let src = std::fs::read_to_string(root().join("examples/pricing").join(f)).unwrap();
        an.set_file(PathBuf::from(format!("/examples/pricing/{f}")), src);
    }
    let b = assay_check::binding::binding_for(&an, "examples::pricing::options", "rust")
        .expect("the pricing example binds Rust");
    let mut o = opts("pricing");
    o.paths = b.entries.iter().filter_map(|e| Some((e.name.clone(), e.arg.clone()?))).collect();
    o
}

#[test]
fn the_pricing_tests_are_current() {
    let m = module("examples/pricing/options.assay");
    let e = emit(&m, &pricing_bound());
    assert!(e.unchecked.is_empty(), "{:?}", e.unchecked);
    assert_eq!(e.tests.len(), m.checks.len());
    snapshot("examples/pricing/rust/tests/assay.rs", &e.code);
    snapshot("crates/assay-bind-rust/tests/snapshots/pricing_stubs.rs", &stubs(&m, &opts("pricing")));
}

/// The same checks over the driver protocol: proxies for `pricing.py`, and the emitted tests
/// against them (examples/pricing/python).
#[test]
fn the_pricing_driver_crate_is_current() {
    let m = module("examples/pricing/options.assay");
    let p = proxies(&m, &opts("pricing_python"), "python3 pricing.py");
    // Every operation goes to the subject; nothing is left to implement.
    assert!(!p.contains("todo!()"), "{p}");
    assert!(p.contains("assay_runtime::driver::call(&SUBJECT, \"Binomial\", self, \"price\""), "{p}");
    assert!(p.contains(".result(\"BlackScholes.greeks\")"), "{p}");
    snapshot("examples/pricing/python/src/lib.rs", &p);
    snapshot("examples/pricing/python/tests/assay.rs", &emit(&m, &opts("pricing_python")).code);
}

#[test]
fn what_cant_run_yet_is_an_ignored_test_with_a_reason() {
    let e = emit(&module("examples/shop/checkout.assay"), &opts("shop"));
    assert_eq!(e.unchecked.len(), 1, "{:?}", e.unchecked);
    assert!(e.unchecked[0].1.contains("budgets"));
    assert!(e.code.contains("#[ignore = \"unchecked: budgets"));
    let e = emit(&module("examples/concurrency/inventory.assay"), &opts("inventory"));
    assert!(e.tests.iter().any(|t| t == "Inventory_linearizable"), "{:?}", e.tests);
    let reduce = e.unchecked.iter().find(|(n, _)| n == "matches_sequential").expect("matches_sequential unchecked");
    assert!(reduce.1.contains("no component provides `Reduce`"), "{:?}", e.unchecked);
    for t in ["Events_delivery", "Events_ordering", "Events_next_cancel_safe"] {
        assert!(e.tests.iter().any(|n| n == t), "{t}: {:?}", e.unchecked);
    }
    assert!(e.code.contains("assay_runtime::delivery::Promise::Ordering(assay_runtime::delivery::Order::PerKey)"));
}

/// Delivery through an external runs against its recording fake, under faults; a send may be
/// `@cancel_safe`; `@cancel_safe` on an operation that carries no message stays unchecked.
#[test]
fn delivery_through_an_external() {
    let m = source(
        "hooks.assay",
        "package examples::hooks\n\
         external Receivers { async fn receive(key: id, body: string) -> Result<(), Refused> }\n\
         type Refused\n\
         interface Hooks @delivery(at_least_once, send: deliver, to: Receivers.receive) {\n\
         \x20   async fn deliver(key: id, body: string, to: id) @cancel_safe\n\
         \x20   async fn flush() @cancel_safe\n\
         }\n\
         component Queue {\n\
         \x20   provides Hooks\n\
         \x20   uses Receivers\n\
         }\n"
        .into(),
    );
    let e = emit(&m, &opts("hooks"));
    for t in ["Hooks_delivery", "Hooks_deliver_cancel_safe"] {
        assert!(e.tests.iter().any(|n| n == t), "{t}: {:?}", e.unchecked);
    }
    assert!(e.code.contains("w.faults(\"Receivers\");"), "{}", e.code);
    assert!(e.code.contains("assay_runtime::delivery::check_to("), "{}", e.code);
    assert!(e.code.contains("Queue::new(FakeReceivers(w.clone()))"), "{}", e.code);
    // The message is what `receive` takes, by name: the key and the body, not the address.
    assert!(e.code.contains("format!(\"{:?}\", (&m.0, &m.1))"), "{}", e.code);
    assert!(e.code.contains("Promise::CancelSafeSend("), "{}", e.code);
    let why = e.unchecked.iter().find(|(t, _)| t == "Hooks_flush_cancel_safe").map(|(_, w)| w.as_str()).unwrap_or("");
    assert!(why.contains("only the operations `@delivery` sends and receives with"), "{:?}", e.unchecked);
    // The component holds state and uses an external: its stub is built with `new`.
    let st = stubs(&m, &opts("hooks"));
    assert!(st.contains("pub fn new(receivers: TReceivers) -> Self"), "{st}");
}

/// A synchronous external is faked like an async one, so its laws are checked, not ignored; and
/// delivery through a synchronous `to: X.op` runs against that fake.
#[test]
fn synchronous_externals_are_faked() {
    let m = source(
        "hooks.assay",
        "package examples::hooks\n\
         external Receivers { fn receive(key: id, body: string) -> Result<(), Refused> }\n\
         enum Refused { Full }\n\
         interface Hooks @delivery(at_least_once, send: deliver, to: Receivers.receive) {\n\
         \x20   async fn deliver(key: id, body: string, to: id) @cancel_safe\n\
         }\n\
         component Queue {\n\
         \x20   provides Hooks\n\
         \x20   uses Receivers\n\
         }\n"
        .into(),
    );
    let e = emit(&m, &opts("hooks"));
    assert!(e.unchecked.is_empty(), "{:?}", e.unchecked);
    assert!(!e.code.contains("#[ignore"), "{}", e.code);
    for t in ["Hooks_delivery", "Hooks_deliver_cancel_safe"] {
        assert!(e.tests.iter().any(|n| n == t), "{t}: {:?}", e.unchecked);
    }
    // The fake is a plain `fn`, through the synchronous call, and the world records it.
    assert!(e.code.contains("fn receive(&self, key: &str, body: &str) -> Result<(), Refused> {"), "{}", e.code);
    assert!(!e.code.contains("async fn receive"), "{}", e.code);
    assert!(e.code.contains(".call_sync(") && e.code.contains("\"Receivers.receive\""), "{}", e.code);
    assert!(e.code.contains("assay_runtime::delivery::check_to("), "{}", e.code);
    // The stub's signature is the fake's.
    let st = stubs(&m, &opts("hooks"));
    assert!(st.contains("fn receive(&self, key: &str, body: &str) -> Result<(), Refused>;"), "{st}");
    assert!(!st.contains("async fn receive"), "{st}");
}

/// The stateful law over a synchronous external the shop's `charge` would be: no `unchecked`.
#[test]
fn a_synchronous_external_keeps_stateful_laws_checked() {
    let m = source(
        "pay.assay",
        "package examples::pay\n\
         enum PayError { Declined }\n\
         external Payments { fn charge(amount: i64, key: string) -> Result<id, PayError> }\n\
         interface Checkout { async fn place(amount: i64, key: string) -> Result<id, PayError> }\n\
         component Shop {\n\
         \x20   provides Checkout\n\
         \x20   uses Payments\n\
         }\n\
         laws for s: Shop, amount: i64, key: string under faults(Payments) {\n\
         \x20   once: s.place(amount, key) is Err(Declined)\n\
         \x20       given Payments.charge = Err(Declined)\n\
         }\n"
        .into(),
    );
    let e = emit(&m, &opts("pay"));
    assert!(e.unchecked.is_empty(), "{:?}", e.unchecked);
    assert!(e.tests.iter().any(|n| n == "once"), "{:?}", e.tests);
    assert!(e.code.contains("fn charge(&self, amount: i64, key: &str)"), "{}", e.code);
    assert!(e.code.contains(".call_sync("), "{}", e.code);
}

/// The shop's stateful checks: run in a world, with fakes for its externals, its machine and
/// invariants, and the laws' `where` over the store conditioning the starting state.
#[test]
fn the_shop_tests_are_current() {
    let m = module("examples/shop/checkout.assay");
    let e = emit(&m, &opts("shop"));
    snapshot("examples/shop/rust/tests/assay.rs", &e.code);
    let code = &e.code;
    assert!(code.contains("struct FakePayments(World);"));
    assert!(code.contains("w.machine(\"OrderState\", \"orders\", \"state\""));
    let law = &code[code.find("fn declined()").unwrap()..];
    let law = &law[..law.find("\n}\n").unwrap()];
    for want in [
        "w.faults(\"Payments\");",
        "w.crash()?;",
        "w.fix(\"Payments.charge\", || -> Result<String, PayError> { Err(PayError::Declined) });",
        "w.unchanged(&before, &[\"orders\", \"stock\"])",
        "w.settle()?;",
    ] {
        assert!(law.contains(want), "{want}\n{law}");
    }
    // An invariant is a random walk over the operations of the components that write the store.
    let inv = &code[code.find("fn stock()").unwrap()..];
    assert!(inv.contains("x.place(&a0, &a1, &a2).await"), "{inv}");
    cargo_build(&root().join("examples/shop/rust/Cargo.toml"), None);
}

#[test]
fn laws_draw_their_bounds_and_fixes_into_the_generators() {
    let code = emit(&module("examples/pricing/options.assay"), &opts("pricing")).code;
    let spot = &code[code.find("fn spot()").unwrap()..];
    let spot = &spot[..spot.find("\n}\n").unwrap()];
    // `given o.right = Call`, `where o.expiry > 0.0` (open), and the types' own ranges.
    assert!(spot.contains("right: gen::Just(Right::Call)"), "{spot}");
    assert!(spot.contains("expiry: gen::Float::range(0.0_f64, true, 10.0_f64, false)"), "{spot}");
    assert!(spot.contains("rel::increasing("), "{spot}");
    // Every pricer except Monte Carlo, with its parameters drawn from their ranges.
    assert!(spot.contains("Binomial { steps: case.draw(&gen::Int::new(10, 5000).map(|v| v as u32))? }"));
    assert!(!spot.contains("MonteCarlo"));
    let delta = &code[code.find("fn delta()").unwrap()..];
    assert!(delta.contains("gen::Float::range(0.1_f64, false, 10.0_f64, false)"), "the tighter bound wins");
}

/// The emitted pricing tests compile against the example implementation.
#[test]
fn the_pricing_tests_compile() {
    let manifest = root().join("examples/pricing/rust/Cargo.toml");
    cargo_build(&manifest, None);
}

/// For every example, the stubs and the emitted tests compile together: the two halves of the
/// mapping agree.
#[test]
fn stubs_and_tests_agree() {
    let target = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("emit-check");
    for (name, rel) in [
        ("pricing", "examples/pricing/options.assay"),
        ("shop", "examples/shop/checkout.assay"),
        ("sketch", "examples/sketch/categorise.assay"),
    ] {
        let m = module(rel);
        let dir = target.join(format!("crate-{name}"));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::create_dir_all(dir.join("tests")).unwrap();
        let runtime = root().join("crates/assay-runtime");
        std::fs::write(
            dir.join("Cargo.toml"),
            format!(
                "[package]\nname = \"{name}\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[dependencies]\nassay-runtime = {{ path = {:?} }}\n\n[workspace]\n",
                runtime.display().to_string()
            ),
        )
        .unwrap();
        let lib = format!("#![allow(unused_variables, dead_code, async_fn_in_trait)]\n{}", stubs(&m, &opts(name)));
        std::fs::write(dir.join("src/lib.rs"), lib).unwrap();
        std::fs::write(dir.join("tests/assay.rs"), emit(&m, &opts(name)).code).unwrap();
        common::lock_like_workspace(&dir);
        cargo_build(&dir.join("Cargo.toml"), Some(&target.join("shared")));
    }
}

fn cargo_build(manifest: &Path, target: Option<&Path>) {
    let mut cmd = std::process::Command::new(env!("CARGO"));
    cmd.args(["build", "--tests", "--offline", "--quiet", "--manifest-path"]).arg(manifest);
    if let Some(t) = target {
        cmd.env("CARGO_TARGET_DIR", t);
    }
    let out = cmd.output().expect("cargo runs");
    assert!(out.status.success(), "{}: {}", manifest.display(), String::from_utf8_lossy(&out.stderr));
}

#[test]
fn sketch_functions_are_free_functions() {
    let e = emit(&module("examples/sketch/categorise.assay"), &opts("sketch"));
    assert!(e.unchecked.is_empty(), "{:?}", e.unchecked);
    assert!(e.code.contains("monthly_totals(&txns)"), "{}", e.code);
    assert!(e.code.contains("assay_runtime::measure(\"python scripts/accuracy.py fixtures/sample.csv\")?"));
    let s = stubs(&module("examples/sketch/categorise.assay"), &opts("sketch"));
    assert!(
        s.contains("pub fn monthly_totals(txns: &[Txn]) -> std::collections::BTreeMap<String, assay_runtime::Dec>"),
        "{s}"
    );
}

const GIVEN_SHAPE: &str = r#"package t::export

enum Filter { All, Ids(List<id>) }
enum Pick { One(i64), Many(List<i64>, bool) }

interface Exporter {
    fn export(filter: Filter, rows: List<id>) -> List<id>
    effects none
}

component Csv { provides Exporter }

laws for x: Exporter, f: Filter, rows: List<id> {
    complete: len(x.export(f, rows)) == len(rows) given f = All
    selected: for v in x.export(f, rows): v in ids given f is Ids(ids)
    bounded: len(x.export(f, rows)) <= len(ids) given f is Ids(ids)
}

laws for p: Pick {
    nested: len(xs) <= 8 given p is Many(xs, _)
}
"#;

/// `given f is Ids(ids)` fixes the variant, generates what's inside, and binds `ids` for the
/// whole entry (reference §8.4). The tests run: a correct exporter holds, and one that ignores
/// the filter is caught by the two laws that use `ids`.
#[test]
fn given_patterns_fix_the_variant_and_bind_its_names() {
    let mut an = Analysis::new();
    let f = an.set_file(PathBuf::from("/t/export.assay"), GIVEN_SHAPE.into());
    let m = assay_ir::lower(&an, &[f]);
    let e = emit(&m, &opts("export"));
    assert!(e.unchecked.is_empty(), "{:?}", e.unchecked);
    assert!(e.code.contains("Ok(Filter::Ids(gen::list("), "{}", e.code);
    assert!(e.code.contains("let Filter::Ids(ids) = f.clone() else"), "{}", e.code);
    assert!(e.code.contains("let Pick::Many(xs, _) = p.clone() else"), "{}", e.code);

    let target = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("emit-check");
    let dir = target.join("crate-given-shape");
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::create_dir_all(dir.join("tests")).unwrap();
    std::fs::write(
        dir.join("Cargo.toml"),
        format!(
            "[package]\nname = \"export\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[dependencies]\nassay-runtime = {{ path = {:?} }}\n\n[workspace]\n",
            root().join("crates/assay-runtime").display().to_string()
        ),
    )
    .unwrap();
    std::fs::write(dir.join("tests/assay.rs"), &e.code).unwrap();
    common::lock_like_workspace(&dir);
    let stub = stubs(&m, &opts("export"));
    let todo = "    fn export(&self, filter: &Filter, rows: &[String]) -> Vec<String> {\n        todo!()\n    }";
    assert!(stub.contains(todo), "{stub}");
    let run = |ids_arm: &str| {
        let body = format!(
            "    fn export(&self, filter: &Filter, rows: &[String]) -> Vec<String> {{\n        match filter {{\n            Filter::All => rows.to_vec(),\n            {ids_arm}\n        }}\n    }}"
        );
        std::fs::write(dir.join("src/lib.rs"), format!("#![allow(unused_variables)]\n{}", stub.replace(todo, &body)))
            .unwrap();
        let out = std::process::Command::new(env!("CARGO"))
            .args(["test", "--offline", "--quiet", "--manifest-path"])
            .arg(dir.join("Cargo.toml"))
            .env("CARGO_TARGET_DIR", target.join("shared"))
            .env("ASSAY_CORPUS", "")
            .output()
            .expect("cargo runs");
        (out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned())
    };
    let (ok, out) = run("Filter::Ids(ids) => ids.iter().filter(|i| rows.contains(i)).cloned().collect::<std::collections::BTreeSet<_>>().into_iter().collect(),");
    assert!(ok, "the correct exporter fails:\n{out}");
    let (ok, out) = run("Filter::Ids(_) => rows.to_vec(),");
    assert!(!ok, "ignoring the filter isn't caught:\n{out}");
    assert!(out.contains("selected: violated") && out.contains("bounded: violated"), "{out}");
    assert!(!out.contains("complete: violated"), "{out}");
    // Keeping duplicate rows returns more than `ids` holds: found because ids come from a
    // small pool, so `rows` repeats values and shares them with `ids`.
    let (ok, out) = run("Filter::Ids(ids) => rows.iter().filter(|r| ids.contains(r)).cloned().collect(),");
    assert!(!ok && out.contains("bounded: violated"), "duplicate rows aren't caught:\n{out}");
}

#[test]
fn forall_over_primitives_where_ne_and_float_sort_emit_valid_rust() {
    let src = r#"package t::misc

laws for xs: List<i64 @range(0..=1000)>, fs: List<f64>, x: i64, d: decimal {
    non_zero: x != 0 where x != 0
    dec_bounds: d >= 10.00 && d <= 20.00 where d >= 10.00 && d <= 20.00
    dec_strict: d > 0.00 where d > 0.00
    prim_forall: for v in xs: v + 1 > v
    float_sort: len(sort(fs)) == len(fs)
}
"#;
    let mut an = Analysis::new();
    let f = an.set_file(PathBuf::from("/t/misc.assay"), src.into());
    let m = assay_ir::lower(&an, &[f]);
    let e = emit(&m, &opts("misc"));
    assert!(e.unchecked.is_empty(), "{:?}", e.unchecked);
    // `where x != 0` emitted as `assume` (never dropped).
    let nz = &e.code[e.code.find("fn non_zero()").unwrap()..];
    let nz = &nz[..nz.find("\n}\n").unwrap()];
    assert!(nz.contains("assume((x != 0_i64))?;"), "{nz}");
    // `decimal` refines narrow `gen::Decimal::new` without `f64` round-trip.
    let db = &e.code[e.code.find("fn dec_bounds()").unwrap()..];
    let db = &db[..db.find("\n}\n").unwrap()];
    assert!(
        db.contains("gen::Decimal::new(assay_runtime::Dec::parse(\"10.00\"), assay_runtime::Dec::parse(\"20.00\"), 2)"),
        "{db}"
    );
    // Strict `decimal` bound keeps an `assume(...)` guard so exact boundary hits are filtered.
    let ds = &e.code[e.code.find("fn dec_strict()").unwrap()..];
    let ds = &ds[..ds.find("\n}\n").unwrap()];
    assert!(ds.contains("assume((d.clone() > assay_runtime::Dec::parse(\"0.00\").unwrap()))?;"), "{ds}");
    // `Forall` over `List<i64>` binds `|&v|` so primitive arithmetic/comparisons compile.
    let pf = &e.code[e.code.find("fn prim_forall()").unwrap()..];
    let pf = &pf[..pf.find("\n}\n").unwrap()];
    assert!(pf.contains(".iter().all(|&v|"), "{pf}");
    // `sort` on `List<f64>` uses `f64::total_cmp`.
    let fs_fn = &e.code[e.code.find("fn float_sort()").unwrap()..];
    let fs_fn = &fs_fn[..fs_fn.find("\n}\n").unwrap()];
    assert!(fs_fn.contains("sort_by(f64::total_cmp)"), "{fs_fn}");

    // Compile and run the generated crate to prove everything compiles and passes!
    let target = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("emit-check");
    let dir = target.join("crate-misc");
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::create_dir_all(dir.join("tests")).unwrap();
    std::fs::write(
        dir.join("Cargo.toml"),
        format!(
            "[package]\nname = \"misc\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[dependencies]\nassay-runtime = {{ path = {:?} }}\n\n[workspace]\n",
            root().join("crates/assay-runtime").display().to_string()
        ),
    )
    .unwrap();
    std::fs::write(dir.join("src/lib.rs"), "").unwrap();
    std::fs::write(dir.join("tests/assay.rs"), &e.code).unwrap();
    common::lock_like_workspace(&dir);
    let out = std::process::Command::new(env!("CARGO"))
        .args(["test", "--offline", "--quiet", "--manifest-path"])
        .arg(dir.join("Cargo.toml"))
        .env("CARGO_TARGET_DIR", target.join("shared"))
        .env("ASSAY_CORPUS", "")
        .output()
        .expect("cargo runs");
    assert!(
        out.status.success(),
        "generated misc tests failed:\n{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn bound_paths_are_imported_under_the_spec_names() {
    let mut o = opts("pricing");
    o.paths =
        vec![("BlackScholes".into(), "crate::models::Bs".into()), ("Pricer".into(), "pricing::api::Pricer".into())];
    let e = emit(&module("examples/pricing/options.assay"), &o);
    assert!(
        e.code.contains(
            "use pricing::*;\nuse pricing::models::Bs as BlackScholes;\nuse pricing::api::Pricer as Pricer;\n"
        ),
        "{}",
        &e.code[..1200]
    );
}

/// Checks that need what the code lacks are emitted as planned; a type with a planned field
/// loses its generator, and the checks that draw it wait.
#[test]
fn planned_code_makes_its_checks_wait() {
    let m = module("examples/pricing/options.assay");
    let mut o = opts("pricing");
    o.planned = vec![("Pricer".into(), Some("greeks".into())), ("Market".into(), Some("vol".into()))];
    let e = emit(&m, &o);
    assert!(e.code.contains("// no generator for Market: planned (`Market` has no field `vol` yet)"), "{}", e.code);
    assert!(!e.code.contains("fn gen_market("));
    assert!(
        e.planned
            .iter()
            .any(|(n, why)| n == "delta" && why.contains("no operation `greeks`") || why.contains("no field `vol`")),
        "{:?}",
        e.planned
    );
    assert!(e.code.contains("#[ignore = \"planned: "));
    // Every check that ran before is now either a test or planned.
    assert_eq!(e.tests.len() + e.planned.len() + e.unchecked.len(), m.checks.len());
    let none = emit(&m, &opts("pricing"));
    assert!(none.planned.is_empty());
}

/// A `then` check that calls a synchronous component operation runs it outside `World::run`: the
/// emitted test still reaches the crate's own mapping of a cut-short call (inconclusive, not a panic).
#[test]
fn a_then_check_calling_a_synchronous_operation_is_emitted_outside_run() {
    let m = source(
        "ledger.assay",
        "package examples::ledger\n\
         enum BankError { Declined }\n\
         external Bank { fn debit(amount: i64, key: string) -> Result<id, BankError> }\n\
         interface Billing {\n\
         \x20   async fn bill(amount: i64, key: string) -> Result<id, BankError>\n\
         \x20   fn billed(key: string) -> i64\n\
         }\n\
         component Biller { provides Billing\n    uses Bank }\n\
         laws for b: Biller, amount: i64 @range(1..=50), key: string under faults(Bank) {\n\
         \x20   counted: b.bill(amount, key) then b.billed(key) <= 1\n\
         }\n"
        .into(),
    );
    let e = emit(&m, &opts("ledger"));
    assert!(e.unchecked.is_empty(), "{:?}", e.unchecked);
    assert!(e.tests.iter().any(|t| t == "counted"), "{:?}", e.unchecked);
    // The check's call comes after the action's `w.run(..)` has ended, so the runtime's own
    // mapping of a cut-short call (tested in assay-runtime's `world.rs`) is what handles it.
    let run_end = e.code.find("})?;\n        if let Some(__r) = __acted").expect("the run's end");
    let call = e.code.find("b.billed(&key)").expect("the check's call");
    assert!(call > run_end, "{}", e.code);
}
