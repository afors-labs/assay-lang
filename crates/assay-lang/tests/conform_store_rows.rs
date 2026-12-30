//! `assay conform` and a store's rows (spec/bindings/rust.md): each frame is a row type with the
//! frame's columns as fields and an `impl assay_runtime::Row` that names the table, its key and
//! its `@unique` columns. Each test plants one defect in a copy of the shop example's code and
//! runs the binary: the defect is reported once, with its code, and nothing else is.

use std::path::{Path, PathBuf};
use std::process::Command;

fn example() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/shop")
}

fn runtime() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../assay-runtime").canonicalize().unwrap()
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
