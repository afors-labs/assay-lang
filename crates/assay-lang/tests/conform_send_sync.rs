//! `assay conform` and `@concurrency(shared, linearizable: M)` (spec/bindings/rust.md): a
//! component that provides the interface must be `Send + Sync` with synchronous operations, and
//! the model must be `Default`. Each is a probe, so a failure reads `C004` naming the
//! component, not rustc's error in generated test code. Each test plants one defect in a copy of
//! the concurrency example's code and runs the binary.

use std::path::{Path, PathBuf};
use std::process::Command;

fn example() -> PathBuf {
    Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("run under cargo")).join("../../examples/concurrency")
}

/// A copy of the concurrency example, its code changed by `edit` (each `from` must be there).
fn plant(name: &str, edits: &[(&str, &str)]) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("conform-send-sync").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("code/src")).unwrap();
    std::fs::write(dir.join("assay.toml"), "name = \"demo\"\nedition = \"0.1\"\n").unwrap();
    std::fs::copy(example().join("inventory.assay"), dir.join("inventory.assay")).unwrap();
    std::fs::write(
        dir.join("bind.rust.assay"),
        "package examples::concurrency\n\nbind examples::concurrency = rust(\"code\") {}\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("code/Cargo.toml"),
        "[package]\nname = \"concurrency\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[features]\nshuttle = []\n\n[workspace]\n",
    )
    .unwrap();
    let mut lib = std::fs::read_to_string(example().join("rust/src/lib.rs")).unwrap();
    for (from, to) in edits {
        assert!(lib.contains(from), "the example no longer has `{from}`: update this test");
        lib = lib.replacen(from, to, 1);
    }
    std::fs::write(dir.join("code/src/lib.rs"), lib).unwrap();
    dir
}

fn conform(dir: &Path) -> (Option<i32>, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_assay"))
        .args(["conform", "inventory.assay"])
        .current_dir(dir)
        .env("CARGO_TARGET_DIR", Path::new(env!("CARGO_TARGET_TMPDIR")).join("conform-send-sync-target"))
        .output()
        .unwrap();
    (o.status.code(), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
}

/// Adds a field to the sharded inventory, built by `Default` (what the tests build it with).
const FIELD: (&str, &str) = (
    "    locks: Vec<Mutex<BTreeMap<String, i64>>>,\n}",
    "    locks: Vec<Mutex<BTreeMap<String, i64>>>,\n    extra: FIELD_TYPE,\n}",
);
const INIT: (&str, &str) =
    ("ShardedInventory { shards: 1, locks:", "ShardedInventory { shards: 1, extra: Default::default(), locks:");

fn with_field(ty: &str) -> [(&'static str, String); 2] {
    [(FIELD.0, FIELD.1.replace("FIELD_TYPE", ty)), (INIT.0, INIT.1.to_string())]
}

fn plant_field(name: &str, ty: &str) -> PathBuf {
    let edits = with_field(ty);
    let edits: Vec<(&str, &str)> = edits.iter().map(|(a, b)| (*a, b.as_str())).collect();
    plant(name, &edits)
}

fn findings(out: &str) -> Vec<&str> {
    out.lines().filter(|l| l.contains("C004")).collect()
}

#[test]
fn the_untouched_example_conforms() {
    let (code, out) = conform(&plant("ok", &[]));
    assert_eq!(code, Some(0), "{out}");
    assert!(!out.contains("C004") && !out.contains("C001"), "{out}");
}

#[test]
fn a_component_that_is_not_send_differs() {
    let (code, out) = conform(&plant_field("rc", "std::rc::Rc<u8>"));
    assert_eq!(code, Some(1), "{out}");
    let f = findings(&out);
    assert_eq!(f.len(), 1, "{out}");
    assert!(f[0].contains("ShardedInventory") && f[0].contains("`Send` and `Sync`"), "{out}");
}

#[test]
fn a_component_that_is_not_sync_differs() {
    let (code, out) = conform(&plant_field("cell", "std::cell::Cell<u8>"));
    assert_eq!(code, Some(1), "{out}");
    let f = findings(&out);
    assert_eq!(f.len(), 1, "{out}");
    assert!(f[0].contains("ShardedInventory") && f[0].contains("isn't `Sync`"), "{out}");
}

#[test]
fn an_async_operation_differs() {
    // An inherent `async fn` is what the tests' calls on the component reach first.
    let (code, out) = conform(&plant(
        "async",
        &[(
            "impl ShardedInventory {\n",
            "impl ShardedInventory {\n    pub async fn available(&self, sku: &str) -> i64 {\n        Inventory::available(self, sku)\n    }\n",
        )],
    ));
    assert_eq!(code, Some(1), "{out}");
    let f = findings(&out);
    assert_eq!(f.len(), 1, "{out}");
    assert!(f[0].contains("ShardedInventory") && f[0].contains("available") && f[0].contains("async"), "{out}");
}

#[test]
fn a_model_without_default_differs() {
    let (code, out) = conform(&plant(
        "nodefault",
        &[("#[derive(Debug, Default)]\npub struct SimpleInventory", "#[derive(Debug)]\npub struct SimpleInventory")],
    ));
    assert_eq!(code, Some(1), "{out}");
    let f = findings(&out);
    assert_eq!(f.len(), 1, "{out}");
    assert!(f[0].contains("SimpleInventory") && f[0].contains("Default"), "{out}");
}
