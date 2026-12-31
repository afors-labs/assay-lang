//! A component that calls a synchronous external, checked end to end: the spec's laws and
//! invariants run against the recording fake of a `fn` (not `async fn`) operation, a planted
//! bug is reported, and the fixed crate holds.

use assay_bind_rust::conform::shim;
use assay_bind_rust::{emit, stubs, Options};
use assay_check::Analysis;
use std::path::{Path, PathBuf};

mod common;

const SPEC: &str = "\
package examples::ledger
enum EntryState { Pending, Posted }
enum BankError { Declined, Unavailable }
enum BillError { Declined, Unavailable }
store db: postgres {
    frame entries { id: id @key, state: EntryState, amount: i64, idem_key: string @unique }
}
external Bank { fn debit(amount: i64, idem_key: string) -> Result<id, BankError> }
interface Billing {
    async fn bill(amount: i64, idem_key: string) -> Result<id, BillError>
}
component Biller {
    provides Billing
    uses Bank
    effects db.write(entries)
}
machine EntryState for db.entries.state {
    Pending -> Posted
}
invariants {
    charged_once: for e in db.entries where e.state == Posted:
        count(Bank.debit where .idem_key == e.idem_key && .ok) == 1
}
laws for b: Biller, amount: i64 @range(1..=50), key: string
    where count(db.entries where .idem_key == key) == 0
    under faults(Bank), crash {
    idempotent: concurrently(b.bill(amount, key), b.bill(amount, key))
        then count(Bank.debit where .idem_key == key && .ok) <= 1
}
";

fn module() -> assay_ir::Module {
    let mut an = Analysis::new();
    let f = an.set_file(PathBuf::from("/examples/ledger.assay"), SPEC.to_string());
    assay_ir::lower_all(&an, &[f])
}

/// `bill`, written by hand. After a timeout the entry stays `Pending` and the caller never hears
/// back; a retry that sees it must not charge again. `charge_pending` plants the bug.
fn bill(charge_pending: bool) -> String {
    format!(
        r#"
        let mut id = format!("e-{{idem_key}}");
        loop {{
            let mut tx = self.db.begin();
            if let Some(e) = tx.all::<EntriesRow>().await.into_iter().find(|e| e.idem_key == idem_key) {{
                if !({charge_pending} && e.state == EntryState::Pending) {{
                    return Ok(e.id);
                }}
                id = e.id;
                break;
            }}
            tx.insert(EntriesRow {{ id: id.clone(), state: EntryState::Pending, amount, idem_key: idem_key.to_string() }});
            match tx.commit().await {{
                Ok(()) => break,
                Err(assay_runtime::StoreError::Conflict {{ .. }}) => continue,
                Err(_) => return Ok(id),
            }}
        }}
        match self.bank.debit(amount, idem_key) {{
            Ok(_) => {{
                let mut tx = self.db.begin();
                let mut e = tx.get::<EntriesRow>(&id).await.expect("reserved");
                e.state = EntryState::Posted;
                tx.update(e);
                tx.commit().await.map_err(|_| BillError::Unavailable)?;
                Ok(id)
            }}
            Err(BankError::Declined) => Err(BillError::Declined),
            Err(BankError::Unavailable) => Err(BillError::Unavailable),
        }}
"#
    )
}

/// Builds the crate (stubs with `bill` filled in, and the emitted tests) and runs its tests.
fn run(slug: &str, charge_pending: bool) -> (bool, String) {
    let m = module();
    // Each crate has its own name, so the two builds in the shared target never collide.
    let name = format!("ledger_{slug}");
    let opts = Options::new(&name);
    let target = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("emit-check");
    let dir = target.join(format!("sync-{slug}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::create_dir_all(dir.join("tests")).unwrap();
    let runtime = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("run under cargo")).join("../assay-runtime");
    std::fs::write(
        dir.join("Cargo.toml"),
        format!(
            "[package]\nname = \"{name}\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[dependencies]\nassay-runtime = {{ path = {:?} }}\n\n[workspace]\n",
            runtime.display().to_string()
        ),
    )
    .unwrap();
    let lib = stubs(&m, &opts);
    assert_eq!(lib.matches("        todo!()\n").count(), 1, "{lib}");
    let lib = lib.replace("        todo!()\n", &bill(charge_pending));
    std::fs::write(dir.join("src/lib.rs"), format!("#![allow(unused_variables, dead_code)]\n{lib}")).unwrap();
    let e = emit(&m, &opts);
    assert!(e.unchecked.is_empty(), "{:?}", e.unchecked);
    assert!(!e.code.contains("#[ignore"), "{}", e.code);
    std::fs::write(dir.join("tests/assay.rs"), &e.code).unwrap();
    common::lock_like_workspace(&dir);
    let out = std::process::Command::new(env!("CARGO"))
        .args(["test", "--offline", "--quiet", "--manifest-path"])
        .arg(dir.join("Cargo.toml"))
        .env("CARGO_TARGET_DIR", target.join("shared"))
        .env_remove("ASSAY_REPLAY")
        .env_remove("ASSAY_SEED")
        .env_remove("ASSAY_CASES")
        .env("ASSAY_CORPUS", dir.join("regressions"))
        .output()
        .expect("cargo runs");
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    (out.status.success(), text)
}

#[test]
fn a_synchronous_external_is_faked_and_its_laws_are_checked() {
    let m = module();
    let e = emit(&m, &Options::new("ledger"));
    assert!(e.tests.iter().any(|t| t == "idempotent"), "{:?}", e.unchecked);
    assert!(e.tests.iter().any(|t| t == "charged_once"), "{:?}", e.unchecked);
    assert!(e.code.contains("fn debit(&self, amount: i64, idem_key: &str)"), "{}", e.code);
    assert!(e.code.contains(".call_sync("), "{}", e.code);
    assert!(!e.code.contains("async fn debit"), "{}", e.code);
}

#[test]
fn a_double_charge_after_a_timeout_is_reported() {
    let (ok, text) = run("buggy", true);
    assert!(!ok, "the planted bug survived:\n{text}");
    assert!(text.contains("charged_once") || text.contains("idempotent"), "{text}");
    assert!(text.contains("timed out"), "the report should show the timeout:\n{text}");
}

#[test]
fn the_fixed_crate_holds() {
    let (ok, text) = run("fixed", false);
    assert!(ok, "{text}");
}

/// The conformance probes read a synchronous external's `fn` as the stubs write it.
#[test]
fn the_stubs_of_a_synchronous_external_conform() {
    let m = module();
    let target = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("emit-check");
    let dir = target.join("sync-conform");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    let runtime = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("run under cargo")).join("../assay-runtime");
    std::fs::write(
        dir.join("Cargo.toml"),
        format!(
            "[package]\nname = \"ledger_conform\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[dependencies]\nassay-runtime = {{ path = {:?} }}\n\n[workspace]\n",
            runtime.display().to_string()
        ),
    )
    .unwrap();
    let lib = format!(
        "#![allow(unused_variables, dead_code, async_fn_in_trait)]\n{}\nmod probes;\n",
        stubs(&m, &Options::new("ledger_conform"))
    );
    std::fs::write(dir.join("src/lib.rs"), lib).unwrap();
    std::fs::write(dir.join("src/probes.rs"), shim(&m, &Options::new("crate")).code).unwrap();
    common::lock_like_workspace(&dir);
    let out = std::process::Command::new(env!("CARGO"))
        .args(["check", "--offline", "--quiet", "--manifest-path"])
        .arg(dir.join("Cargo.toml"))
        .env("CARGO_TARGET_DIR", target.join("shared"))
        .output()
        .expect("cargo runs");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}
