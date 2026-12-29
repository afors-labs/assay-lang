//! `assay coverage`: visibility of what the spec doesn't cover, and the `--min` gate. Each
//! test plants a small crate and project under the target dir's temp folder (never in the
//! source tree) and runs the real binary. Needs rust-analyzer, as `assay coverage` does.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const SPEC: &str = "package demo\n\ncomponent Shop {}\n\nbind demo = rust(\"code\") {}\n";
const LIB: &str = "pub struct Shop;\nimpl Shop {\n    pub fn open(&self) {}\n}\n\
pub struct Stray;\nstruct Hidden;\npub(crate) fn helper() {}\nfn quiet() {}\n";

/// A fresh project: `assay.toml` (with `check`), `demo.assay` and `code/` with [`LIB`].
fn plant(name: &str, check: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("coverage").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("code/src")).unwrap();
    std::fs::write(dir.join("assay.toml"), format!("name = \"demo\"\nedition = \"0.1\"\n{check}")).unwrap();
    std::fs::write(dir.join("demo.assay"), SPEC).unwrap();
    std::fs::write(
        dir.join("code/Cargo.toml"),
        "[package]\nname = \"demo\"\nversion = \"0.0.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    std::fs::write(dir.join("code/src/lib.rs"), LIB).unwrap();
    dir
}

fn assay(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_assay")).args(args).current_dir(dir).output().unwrap()
}

fn text(o: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

fn line_of<'a>(out: &'a str, what: &str) -> usize {
    out.lines().position(|l| l.contains(what)).unwrap_or_else(|| panic!("no `{what}` in:\n{out}"))
}

#[test]
fn uncovered_public_items_come_first_with_their_visibility() {
    let dir = plant("sorted", "");
    let o = assay(&dir, &["coverage", "demo.assay"]);
    let out = text(&o);
    assert!(o.status.success(), "{out}");
    // `Hidden` is declared before `helper` and `quiet`, but `pub` goes first.
    assert!(line_of(&out, "pub type Stray") < line_of(&out, "pub(crate) fn helper"), "{out}");
    assert!(line_of(&out, "pub(crate) fn helper") < line_of(&out, "type Hidden"), "{out}");
    assert!(!out.contains("pub type Hidden") && !out.contains("pub(crate) type Hidden"), "{out}");
    // With no `--min`, no verdict line.
    assert!(!out.contains("public items covered"), "{out}");
}

#[test]
fn json_carries_the_visibility_of_each_part() {
    let dir = plant("json", "");
    let o = assay(&dir, &["coverage", "demo.assay", "--format", "json"]);
    assert!(o.status.success(), "{}", text(&o));
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    let vis = |n: &str| v["parts"].as_array().unwrap().iter().find(|p| p["name"] == n).unwrap()["visibility"].clone();
    assert_eq!(vis("Stray"), "public");
    assert_eq!(vis("Hidden"), "private");
    assert_eq!(vis("helper"), "crate");
    assert_eq!(vis("quiet"), "private");
    assert_eq!(vis("Shop::open"), "public");
}

#[test]
fn min_fails_below_the_threshold_and_lists_the_uncovered_public_items() {
    let dir = plant("min", "");
    // Public: Shop and Shop::open (covered), Stray (not): 2 of 3.
    let ok = assay(&dir, &["coverage", "demo.assay", "--min", "66"]);
    assert!(ok.status.success(), "{}", text(&ok));
    assert!(text(&ok).contains("2 of 3 (66.7%), minimum 66%"), "{}", text(&ok));
    let bad = assay(&dir, &["coverage", "demo.assay", "--min", "70"]);
    assert_eq!(bad.status.code(), Some(1), "{}", text(&bad));
    let out = text(&bad);
    let list = &out[out.find("below the minimum").unwrap_or_else(|| panic!("{out}"))..];
    assert!(list.contains("pub type Stray"), "{out}");
    // Private and `pub(crate)` items aren't in the gate's list.
    assert!(!list.contains("Hidden") && !list.contains("helper") && !list.contains("quiet"), "{out}");
}

#[test]
fn private_code_does_not_move_the_public_percentage() {
    let dir = plant("private", "");
    let pct = |d: &Path| {
        let o = assay(d, &["coverage", "demo.assay", "--min", "0"]);
        assert!(o.status.success(), "{}", text(&o));
        text(&o).lines().find(|l| l.starts_with("public items")).unwrap().to_string()
    };
    let before = pct(&dir);
    let lib = dir.join("code/src/lib.rs");
    std::fs::write(&lib, format!("{LIB}struct MoreHidden;\nfn more_quiet() {{}}\npub(crate) struct Inner;\n")).unwrap();
    assert_eq!(pct(&dir), before);
    // A new `pub` item the spec doesn't cover does.
    std::fs::write(&lib, format!("{LIB}pub fn stray_fn() {{}}\n")).unwrap();
    assert_ne!(pct(&dir), before);
    let o = assay(&dir, &["coverage", "demo.assay", "--min", "70"]);
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    assert!(text(&o).contains("pub fn stray_fn"), "{}", text(&o));
}

#[test]
fn the_manifest_sets_the_minimum_and_the_command_line_beats_it() {
    let dir = plant("manifest", "\n[check]\ncoverage_min = 90\n");
    let o = assay(&dir, &["coverage", "demo.assay"]);
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    assert!(text(&o).contains("minimum 90%"), "{}", text(&o));
    let o = assay(&dir, &["coverage", "demo.assay", "--min", "50"]);
    assert!(o.status.success(), "{}", text(&o));
}

#[test]
fn a_bad_minimum_is_refused() {
    let dir = plant("badmin", "");
    for bad in ["101", "-1", "lots", ""] {
        let o = assay(&dir, &["coverage", "demo.assay", "--min", bad]);
        assert_eq!(o.status.code(), Some(2), "{bad}: {}", text(&o));
        assert!(text(&o).contains("--min takes a percentage from 0 to 100"), "{bad}: {}", text(&o));
    }
    let o = assay(&dir, &["coverage", "demo.assay", "--min"]);
    assert_eq!(o.status.code(), Some(2), "{}", text(&o));
}

#[test]
fn a_coverage_min_out_of_range_is_a_manifest_error() {
    let dir = plant("badtoml", "\n[check]\ncoverage_min = 120\n");
    let o = assay(&dir, &["check", "."]);
    assert!(!o.status.success(), "{}", text(&o));
    assert!(text(&o).contains("coverage_min"), "{}", text(&o));
}

/// The example crates are fully covered or reached: the gate they would set is 100.
#[test]
fn the_examples_pass_a_full_gate() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for spec in ["examples/shop/checkout.assay", "examples/pricing/options.assay"] {
        let o = assay(&root, &["coverage", spec, "--min", "100"]);
        assert!(o.status.success(), "{spec}: {}", text(&o));
        assert!(text(&o).contains("public items covered or reached"), "{spec}: {}", text(&o));
    }
}
