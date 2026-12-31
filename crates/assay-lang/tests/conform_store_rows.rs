//! `assay conform` and a store's rows (spec/bindings/rust.md): each frame is a row type with the
//! frame's columns as fields and an `impl assay_runtime::Row` that names the table, its key and
//! its `@unique` columns. Each test plants one defect in a copy of the shop example's code and
//! runs the binary: the defect is reported once, with its code, and nothing else is.

use std::path::{Path, PathBuf};
use std::process::Command;

fn example() -> PathBuf {
    Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("run under cargo")).join("../../examples/shop")
}

fn runtime() -> PathBuf {
    Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("run under cargo"))
        .join("../assay-runtime")
        .canonicalize()
        .unwrap()
}

/// A copy of the shop example, its spec and its code changed by `spec` and `code` (each `from`
/// must be there). The code has to keep building, since `conform` stops at a crate that doesn't:
/// a defect is a spec that asks for something else, or code that has something more.
fn plant(name: &str, spec: &[(&str, &str)], code: &[(&str, &str)]) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("conform-store-rows").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("code/src")).unwrap();
    std::fs::write(dir.join("assay.toml"), "name = \"demo\"\nedition = \"0.1\"\n").unwrap();
    std::fs::write(dir.join("checkout.assay"), edited(&example().join("checkout.assay"), spec)).unwrap();
    std::fs::write(dir.join("bind.rust.assay"), "package examples::shop\n\nbind examples::shop = rust(\"code\") {}\n")
        .unwrap();
    std::fs::write(
        dir.join("code/Cargo.toml"),
        format!(
            "[package]\nname = \"shop\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[dependencies]\nassay-runtime = {{ path = {:?} }}\n\n[workspace]\n",
            runtime().display().to_string()
        ),
    )
    .unwrap();
    std::fs::write(dir.join("code/src/lib.rs"), edited(&example().join("rust/src/lib.rs"), code)).unwrap();
    dir
}

fn edited(path: &Path, edits: &[(&str, &str)]) -> String {
    let mut text = std::fs::read_to_string(path).unwrap();
    for (from, to) in edits {
        assert!(text.contains(from), "{} no longer has `{from}`: update this test", path.display());
        text = text.replacen(from, to, 1);
    }
    text
}

fn conform(dir: &Path) -> (Option<i32>, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_assay"))
        .args(["conform", "checkout.assay"])
        .current_dir(dir)
        .env("CARGO_TARGET_DIR", Path::new(env!("CARGO_TARGET_TMPDIR")).join("conform-store-rows-target"))
        .output()
        .unwrap();
    (o.status.code(), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
}

/// The findings about rows (`Api` is planned in the example, and not about rows).
fn findings(out: &str) -> Vec<&str> {
    out.lines().filter(|l| (l.starts_with("error[") || l.starts_with("info[")) && l.contains("Row")).collect()
}

fn one(out: &str, code: &str, parts: &[&str]) {
    let f = findings(out);
    assert_eq!(f.len(), 1, "{out}");
    assert!(f[0].contains(&format!("[{code}]")), "{out}");
    for p in parts {
        assert!(f[0].contains(p), "`{p}` not in: {out}");
    }
}

#[test]
fn the_untouched_example_conforms() {
    let (code, out) = conform(&plant("ok", &[], &[]));
    assert_eq!(code, Some(0), "{out}");
    assert!(findings(&out).is_empty(), "{out}");
    assert!(!out.contains("C004"), "{out}");
}

#[test]
fn a_missing_column_is_planned() {
    // The spec's `stock` frame asks for a column the row doesn't have.
    let dir = plant("missing", &[("available: i64 }", "available: i64, note: string }")], &[]);
    let (_, out) = conform(&dir);
    one(&out, "C001", &["StockRow", "note"]);
}

#[test]
fn a_wrong_column_type_differs() {
    let dir = plant("type", &[("available: i64 }", "available: u32 }")], &[]);
    let (code, out) = conform(&dir);
    assert_eq!(code, Some(1), "{out}");
    one(&out, "C004", &["StockRow.available", "i64", "u32"]);
}

#[test]
fn an_extra_field_differs() {
    // A new frame `audit` with one column; the row has a second, so the tests can't build one.
    let dir = plant(
        "extra",
        &[("    frame stock {", "    frame audit { id: id @key }\n    frame stock {")],
        &[(
            "/// A row of `db.stock`.",
            "#[derive(Clone, Debug, PartialEq)]\npub struct AuditRow {\n    pub id: String,\n    pub extra: bool,\n}\n\nimpl Row for AuditRow {\n    const TABLE: &'static str = \"audit\";\n    fn key(&self) -> String {\n        self.id.clone()\n    }\n    fn column(&self, name: &str) -> Option<String> {\n        (name == \"id\").then(|| self.id.clone())\n    }\n}\n\n/// A row of `db.stock`.",
        )],
    );
    let (code, out) = conform(&dir);
    assert_eq!(code, Some(1), "{out}");
    one(&out, "C004", &["AuditRow", "fields the spec doesn't declare"]);
}

#[test]
fn a_wrong_key_differs() {
    // The spec keys `outbox` on `order`; the row's `key()` is its `id`.
    let dir = plant("key", &[("id: id @key, order: id,", "id: id, order: id @key,")], &[]);
    let (code, out) = conform(&dir);
    assert_eq!(code, Some(1), "{out}");
    one(&out, "C004", &["OutboxRow", "key", "`order`"]);
}

#[test]
fn a_wrong_table_name_differs() {
    let dir =
        plant("table", &[], &[("const TABLE: &'static str = \"stock\";", "const TABLE: &'static str = \"stocks\";")]);
    let (code, out) = conform(&dir);
    assert_eq!(code, Some(1), "{out}");
    one(&out, "C004", &["StockRow", "stocks", "stock"]);
}

#[test]
fn a_missing_unique_differs() {
    // The spec marks `stock.available` `@unique`; the row's `unique()` doesn't list it.
    let dir = plant("unique", &[("available: i64 }", "available: i64 @unique }")], &[]);
    let (code, out) = conform(&dir);
    assert_eq!(code, Some(1), "{out}");
    one(&out, "C004", &["StockRow", "unique", "available"]);
}

#[test]
fn a_row_without_row_impl_differs() {
    // A new frame whose row type is there, with no `impl Row`.
    let dir = plant(
        "norow",
        &[("    frame stock {", "    frame audit { id: id @key }\n    frame stock {")],
        &[("/// A row of `db.stock`.", "#[derive(Clone, Debug, PartialEq)]\npub struct AuditRow {\n    pub id: String,\n}\n\n/// A row of `db.stock`.")],
    );
    let (code, out) = conform(&dir);
    assert_eq!(code, Some(1), "{out}");
    one(&out, "C004", &["AuditRow", "assay_runtime::Row"]);
}

#[test]
fn a_missing_row_type_is_planned() {
    let dir = plant("gone", &[("    frame stock {", "    frame audit { id: id @key }\n    frame stock {")], &[]);
    let (_, out) = conform(&dir);
    one(&out, "C001", &["`AuditRow` isn't in the code yet"]);
}

#[test]
fn a_panicking_key_is_one_finding() {
    // `key()` is still `todo!()`: that row has a finding, and conform neither aborts nor passes it.
    let dir = plant(
        "keypanic",
        &[],
        &[("fn key(&self) -> String {\n        self.sku.clone()", "fn key(&self) -> String {\n        todo!()")],
    );
    let (code, out) = conform(&dir);
    assert_eq!(code, Some(1), "{out}");
    one(&out, "C004", &["StockRow", "`key()` panicked", "not yet implemented"]);
}

#[test]
fn a_panicking_unique_is_one_finding_even_beside_another_finding() {
    // `unique()` panics on one row while another row differs: both are reported, each once.
    let dir = plant(
        "uniquepanic",
        &[("id: id @key, order: id,", "id: id, order: id @key,")],
        &[(
            "vec![(\"idem_key\", format!(\"{:?}\", self.idem_key))]",
            "{\n            let none: Option<u8> = None;\n            none.unwrap();\n            Vec::new()\n        }",
        )],
    );
    let (code, out) = conform(&dir);
    assert_eq!(code, Some(1), "{out}");
    let f = findings(&out);
    assert_eq!(f.len(), 2, "{out}");
    assert!(f.iter().any(|l| l.contains("OutboxRow") && l.contains("`order`")), "{out}");
    assert!(f.iter().any(|l| l.contains("OrdersRow") && l.contains("`unique()` panicked")), "{out}");
}

#[test]
fn a_crate_without_the_runtime_gets_a_finding_not_an_abort() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("conform-store-rows").join("noruntime");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("code/src")).unwrap();
    std::fs::write(dir.join("assay.toml"), "name = \"demo\"\nedition = \"0.1\"\n").unwrap();
    std::fs::write(
        dir.join("a.assay"),
        "package examples::shop\n\nstore db: postgres {\n    frame stock { sku: id @key, available: i64 }\n}\n",
    )
    .unwrap();
    std::fs::write(dir.join("bind.rust.assay"), "package examples::shop\n\nbind examples::shop = rust(\"code\") {}\n")
        .unwrap();
    std::fs::write(
        dir.join("code/Cargo.toml"),
        "[package]\nname = \"shop\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[workspace]\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("code/src/lib.rs"),
        "#[derive(Clone, Debug)]\npub struct StockRow {\n    pub sku: String,\n    pub available: i64,\n}\n",
    )
    .unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_assay"))
        .args(["conform", "a.assay"])
        .current_dir(&dir)
        .env("CARGO_TARGET_DIR", Path::new(env!("CARGO_TARGET_TMPDIR")).join("conform-store-rows-target"))
        .output()
        .unwrap();
    let out = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    assert_eq!(o.status.code(), Some(1), "{out}");
    one(&out, "C004", &["StockRow", "doesn't depend on `assay-runtime`"]);
}

#[test]
fn the_enum_decimal_and_unique_column_is_asked() {
    // Only `orders` has an enum, a decimal alias and a `@unique` column: dropping its `@unique`
    // shows its row test runs (the other plants use rows of strings, integers and bools).
    let dir = plant("ordersunique", &[("idem_key: string @unique", "idem_key: string")], &[]);
    let (code, out) = conform(&dir);
    assert_eq!(code, Some(1), "{out}");
    one(&out, "C004", &["OrdersRow", "unique", "idem_key"]);
}

#[test]
fn two_unique_columns_are_compared_as_a_set() {
    let dir = plant("twounique", &[("customer: id, state", "customer: id @unique, state")], &[]);
    let (code, out) = conform(&dir);
    assert_eq!(code, Some(1), "{out}");
    one(&out, "C004", &["OrdersRow", "unique", "customer", "idem_key"]);
}

#[test]
fn an_integer_key_is_asked() {
    // `available` (an `i64`) is the key in the spec; the row's `key()` is its `sku`.
    let dir = plant("intkey", &[("sku: id @key, available: i64", "sku: id, available: i64 @key")], &[]);
    let (code, out) = conform(&dir);
    assert_eq!(code, Some(1), "{out}");
    one(&out, "C004", &["StockRow", "key", "`available`"]);
}

#[test]
fn a_date_column_is_sampled_so_its_key_is_asked() {
    // `audit` has a `date` column and a row whose `key()` is wrong. It used to be left out.
    let dir = plant(
        "datecol",
        &[("    frame stock {", "    frame audit { id: id @key, at: date }\n    frame stock {")],
        &[(
            "/// A row of `db.stock`.",
            "#[derive(Clone, Debug, PartialEq)]\npub struct AuditRow {\n    pub id: String,\n    pub at: assay_runtime::Date,\n}\n\nimpl Row for AuditRow {\n    const TABLE: &'static str = \"audit\";\n    fn key(&self) -> String {\n        \"wrong\".into()\n    }\n    fn column(&self, _: &str) -> Option<String> {\n        None\n    }\n}\n\n/// A row of `db.stock`.",
        )],
    );
    let (code, out) = conform(&dir);
    assert_eq!(code, Some(1), "{out}");
    one(&out, "C004", &["AuditRow", "key", "wrong"]);
    assert!(!out.contains("not checked"), "{out}");
}

#[test]
fn a_key_that_never_returns_is_stopped() {
    let dir = plant(
        "hang",
        &[],
        &[(
            "fn key(&self) -> String {\n        self.sku.clone()",
            "fn key(&self) -> String {\n        loop {\n            std::hint::spin_loop();\n        }",
        )],
    );
    std::fs::write(dir.join("assay.toml"), "name = \"demo\"\nedition = \"0.1\"\n\n[check]\nconform_timeout = 20\n")
        .unwrap();
    let started = std::time::Instant::now();
    let (code, out) = conform(&dir);
    assert_eq!(code, Some(2), "{out}");
    assert!(out.contains("conform_timeout"), "{out}");
    assert!(started.elapsed().as_secs() < 150, "{out}");
}
