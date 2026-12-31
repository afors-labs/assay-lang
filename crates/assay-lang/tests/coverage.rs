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
    plant_crate(name, check, &[("src/lib.rs", LIB)])
}

/// The same, with the crate's own source files as given.
fn plant_crate(name: &str, check: &str, files: &[(&str, &str)]) -> PathBuf {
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
    for (path, text) in files {
        let file = dir.join("code").join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
    dir
}

fn assay(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_assay")).args(args).current_dir(dir).output().unwrap()
}

fn text(o: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

fn line_of(out: &str, what: &str) -> usize {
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
    let root = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("run under cargo")).join("../..");
    for spec in ["examples/shop/checkout.assay", "examples/pricing/options.assay"] {
        let o = assay(&root, &["coverage", spec, "--min", "100"]);
        assert!(o.status.success(), "{spec}: {}", text(&o));
        assert!(text(&o).contains("public items covered or reached"), "{spec}: {}", text(&o));
    }
}

/// `only_via` in the shop example is checked against its code: held, not unchecked.
#[test]
fn only_via_in_the_shop_example_holds() {
    let root = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("run under cargo")).join("../..");
    let o = assay(&root, &["rules", "examples/shop/checkout.assay"]);
    assert!(o.status.success(), "{}", text(&o));
    let out = text(&o);
    assert!(out.contains("holds      relay_not_payments"), "{out}");
    assert!(!out.contains("unchecked  relay_not_payments"), "{out}");
}

/// The visibility of each named part, from `--format json`.
fn visibilities(dir: &Path) -> std::collections::BTreeMap<String, String> {
    let o = assay(dir, &["coverage", "demo.assay", "--format", "json"]);
    assert!(o.status.success(), "{}", text(&o));
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    v["parts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| (p["name"].as_str().unwrap().to_string(), p["visibility"].as_str().unwrap().to_string()))
        .collect()
}

const TREE: &str = "\
mod internal {
    pub fn helper() {}
    pub struct Exported;
    pub struct Buried;
}
pub use internal::Exported;
pub mod open {
    pub fn api() {}
    mod deep {
        pub fn shown() {}
        pub fn kept() {}
    }
    pub use self::deep::shown;
}
pub struct Shop;
impl Shop {
    pub fn open(&self) {}
}
trait Secret {
    fn whisper(&self);
}
impl Secret for Shop {
    fn whisper(&self) {}
}
pub trait Loud {
    fn shout(&self);
}
impl Loud for Shop {
    fn shout(&self) {}
}
impl std::fmt::Display for Shop {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, \"shop\")
    }
}
impl Default for Shop {
    fn default() -> Self {
        Shop
    }
}
pub type Money = i64;
struct Hidden;
impl Hidden {
    pub fn looks_public(&self) {}
}
";

#[test]
fn visibility_is_effective_not_as_declared() {
    let dir = plant_crate("effective", "", &[("src/lib.rs", TREE)]);
    let v = visibilities(&dir);
    let at = |n: &str| v.get(n).unwrap_or_else(|| panic!("no `{n}` in {v:?}")).as_str();
    // `pub` inside a private module is `pub(crate)`, unless a reachable `pub use` names it.
    assert_eq!(at("helper"), "crate");
    assert_eq!(at("Buried"), "crate");
    assert_eq!(at("Exported"), "public");
    assert_eq!(at("api"), "public");
    assert_eq!(at("shown"), "public");
    assert_eq!(at("kept"), "crate");
    // A `pub` method on a private type isn't reachable either.
    assert_eq!(at("Hidden::looks_public"), "private");
    assert_eq!(at("Shop::open"), "public");
    // A private trait's method on a public type is no wider than the trait.
    assert_eq!(at("Shop::whisper"), "private");
    assert_eq!(at("Shop::shout"), "public");
    // The traits of other crates add no API of their own.
    assert_eq!(at("Shop::fmt"), "private");
    assert_eq!(at("Shop::default"), "private");
    // A `pub type` alias is a public item.
    assert_eq!(at("Money"), "public");
}

#[test]
fn the_minimum_moves_only_for_really_public_items() {
    let dir = plant_crate("really", "", &[("src/lib.rs", TREE)]);
    let pct = |d: &Path| {
        let o = assay(d, &["coverage", "demo.assay", "--min", "0"]);
        assert!(o.status.success(), "{}", text(&o));
        text(&o).lines().find(|l| l.starts_with("public items")).unwrap().to_string()
    };
    let before = pct(&dir);
    // More `pub` items inside a private module, and on a private type, change nothing.
    let more = format!("{TREE}mod more {{\n    pub fn extra() {{}}\n    pub struct Extra;\n}}\nimpl Hidden {{\n    pub fn another(&self) {{}}\n}}\n");
    std::fs::write(dir.join("code/src/lib.rs"), more).unwrap();
    assert_eq!(pct(&dir), before);
    // A public one does.
    std::fs::write(dir.join("code/src/lib.rs"), format!("{TREE}pub fn really_public() {{}}\n")).unwrap();
    assert_ne!(pct(&dir), before);
}

#[test]
fn a_glob_carries_the_modules_own_re_exports() {
    let lib = "mod inner {\n    pub fn f() {}\n    pub fn g() {}\n}\nmod outer {\n    pub use crate::inner::f;\n}\npub use outer::*;\n";
    let dir = plant_crate("glob", "", &[("src/lib.rs", lib)]);
    let v = visibilities(&dir);
    // `f` is re-exported through a private module's glob-exported `pub use`: reachable as `f`.
    assert_eq!(v["f"], "public");
    assert_eq!(v["g"], "crate");
}

#[test]
fn a_binary_has_no_public_items() {
    let dir = plant_crate("bin", "", &[("src/main.rs", "pub fn main() {}\npub struct Tool;\npub fn run() {}\n")]);
    let v = visibilities(&dir);
    assert!(v.values().all(|v| v != "public"), "{v:?}");
    let o = assay(&dir, &["coverage", "demo.assay", "--min", "100"]);
    assert!(o.status.success(), "{}", text(&o));
}

#[test]
fn the_rounded_percentage_never_reads_as_meeting_the_minimum() {
    let dir = plant("rounding", "");
    // 2 of 3 is 66.666…%: shown rounded down, so it can't look like 66.7.
    let o = assay(&dir, &["coverage", "demo.assay", "--min", "66.7"]);
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    assert!(text(&o).contains("(66.6%), minimum 66.7%"), "{}", text(&o));
}

#[test]
fn json_carries_the_gate_result() {
    let dir = plant("gatejson", "");
    let o = assay(&dir, &["coverage", "demo.assay", "--format", "json", "--min", "70"]);
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!((v["public"]["covered"].as_u64(), v["public"]["total"].as_u64()), (Some(2), Some(3)));
    assert!((v["public"]["percent"].as_f64().unwrap() - 66.666).abs() < 0.01, "{v}");
    assert_eq!((v["min"]["percent"].as_f64(), v["min"]["met"].as_bool()), (Some(70.0), Some(false)));
    // Without a minimum there is no verdict, only the numbers.
    let o = assay(&dir, &["coverage", "demo.assay", "--format", "json"]);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert!(v["min"].is_null() && v["public"]["total"] == 3, "{v}");
}

/// Every part's name and visibility (several parts may share a name).
fn parts(dir: &Path) -> Vec<(String, String)> {
    let o = assay(dir, &["coverage", "demo.assay", "--format", "json"]);
    assert!(o.status.success(), "{}", text(&o));
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    v["parts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| (p["name"].as_str().unwrap().to_string(), p["visibility"].as_str().unwrap().to_string()))
        .collect()
}

/// A crate of several files, as most are: `mod x;`, a file that starts with `//!` docs, a
/// `#[path]` module, a renamed re-export, a module re-export, a `pub use` in a `pub` module,
/// a `cfg`'d module and a method of a type that is only public through a `pub use`.
#[test]
fn out_of_line_modules_are_read_like_inline_ones() {
    let lib = "\
mod internal;
pub mod api;
#[path = \"sys/unix.rs\"]
mod sys;
mod hidden;
pub use hidden::Original as Renamed;
mod outer {
    pub mod inner {
        pub fn deep() {}
    }
}
pub use outer::inner as reexported;
#[cfg(feature = \"nope\")]
mod gated {
    pub fn off() {}
}
";
    let files = [
        ("src/lib.rs", lib),
        (
            "src/internal.rs",
            "//! Internal.\n#![allow(dead_code)]\npub fn helper() {}\npub struct Thing;\npub use crate::sys::raw;\n",
        ),
        ("src/api.rs", "pub use crate::internal::Thing;\n"),
        ("src/sys/unix.rs", "pub fn raw() {}\n"),
        ("src/hidden.rs", "pub struct Original;\nimpl Original {\n    pub fn go(&self) {}\n}\n"),
    ];
    let dir = plant_crate("multifile", "", &files);
    let o = assay(&dir, &["coverage", "demo.assay"]);
    assert!(!text(&o).contains("note:"), "a lookup missed: {}", text(&o));
    let v = visibilities(&dir);
    let at = |n: &str| v.get(n).unwrap_or_else(|| panic!("no `{n}` in {v:?}")).as_str();
    assert_eq!(at("helper"), "crate");
    assert_eq!(at("raw"), "crate");
    assert_eq!(at("Thing"), "public");
    assert_eq!(at("Original"), "public");
    assert_eq!(at("Original::go"), "public");
    assert_eq!(at("deep"), "public");
    // An inactive `cfg` has no code to count.
    assert!(!v.contains_key("off"), "{v:?}");
}

/// A binary's own modules (`mod cli;` in `main.rs`) aren't API, and its types don't cap the
/// library's of the same name.
#[test]
fn a_library_and_binary_keep_the_binarys_modules_out_of_the_api() {
    let dir = plant_crate(
        "libbin",
        "",
        &[
            ("src/lib.rs", "pub fn api() {}\npub struct Config;\nimpl Config {\n    pub fn new() {}\n}\n"),
            ("src/main.rs", "mod cli;\npub struct Config;\nimpl Config {\n    pub fn new() {}\n}\nfn main() {\n    cli::run();\n}\n"),
            ("src/cli.rs", "mod args;\npub fn run() {}\npub struct Args;\n"),
            ("src/cli/args.rs", "pub fn parse() {}\n"),
        ],
    );
    // The binary's nested module is still the binary's: no false "not in the index" note.
    let o = assay(&dir, &["coverage", "demo.assay"]);
    assert!(!text(&o).contains("note:"), "{}", text(&o));
    let v = parts(&dir);
    let vis = |n: &str| -> Vec<&str> { v.iter().filter(|(k, _)| k == n).map(|(_, v)| v.as_str()).collect() };
    assert_eq!(vis("api"), ["public"]);
    assert_eq!(vis("run"), ["crate"]);
    assert_eq!(vis("Args"), ["crate"]);
    assert_eq!(vis("parse"), ["crate"]);
    // The library's `Config` is public; the binary's is not.
    let mut c = vis("Config");
    c.sort_unstable();
    assert_eq!(c, ["crate", "public"], "{v:?}");
    // And so are their methods: each follows the `Config` on its own side.
    let mut n = vis("Config::new");
    n.sort_unstable();
    assert_eq!(n, ["crate", "public"], "{v:?}");
}

/// A re-export of another crate's module isn't a local module of the same name.
#[test]
fn a_re_export_of_another_crates_module_does_not_widen_a_local_one() {
    let lib = "mod error {\n    pub fn f() {}\n}\npub use std::fmt::*;\npub use std::error as e2;\n";
    let dir = plant_crate("foreign", "", &[("src/lib.rs", lib)]);
    assert_eq!(visibilities(&dir)["f"], "crate");
    let lib = "mod error {\n    pub fn f() {}\n}\npub use std::error::*;\n";
    std::fs::write(dir.join("code/src/lib.rs"), lib).unwrap();
    assert_eq!(visibilities(&dir)["f"], "crate");
}

/// A glob carries the module's `pub mod`s and its own globs and module re-exports.
#[test]
fn a_glob_follows_the_modules_children_and_its_own_globs() {
    let lib = "\
mod m {
    pub mod sub {
        pub fn in_sub() {}
    }
    pub use self::n::*;
    pub use self::p as q;
    pub mod p {
        pub fn in_p() {}
    }
    mod n {
        pub fn in_n() {}
    }
    pub use crate::far::deeper as r;
}
mod far {
    pub mod deeper {
        pub fn in_deeper() {}
    }
}
pub use m::*;
";
    let dir = plant_crate("globs", "", &[("src/lib.rs", lib)]);
    let v = visibilities(&dir);
    assert_eq!(v["in_sub"], "public");
    assert_eq!(v["in_p"], "public");
    assert_eq!(v["in_n"], "public");
    // `deeper` isn't a child of `m`: only `pub use crate::far::deeper as r` reaches it.
    assert_eq!(v["in_deeper"], "public");
}

/// A method belongs to the type its `impl` names, by symbol, not by a bare name.
#[test]
fn a_method_follows_its_type_by_symbol_not_by_name() {
    let lib = "\
pub mod v1 {
    pub struct Client;
}
pub mod v2 {
    pub struct Client;
}
impl v2::Client {
    pub fn send(&self) {}
}
";
    let dir = plant_crate("owners", "", &[("src/lib.rs", lib)]);
    let spec =
        "package demo\n\ncomponent Client {}\n\nbind demo = rust(\"code\") {\n    Client = module(\"demo::v1\")\n}\n";
    std::fs::write(dir.join("demo.assay"), spec).unwrap();
    let o = assay(&dir, &["coverage", "demo.assay", "--format", "json"]);
    assert!(o.status.success(), "{}", text(&o));
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    let send = v["parts"].as_array().unwrap().iter().find(|p| p["name"] == "v2::Client::send").unwrap();
    assert_eq!(send["status"], "not_covered", "{send}");
}

/// Items declared inside a function body can't be named from anywhere else, so they are never
/// public, whatever rust-analyzer calls them.
#[test]
fn items_inside_a_function_body_are_never_public() {
    let lib = "\
pub fn outer() {
    mod inner {
        pub fn g() {}
    }
    pub fn helper() {}
    struct S;
    impl S {
        pub fn m(&self) {}
    }
    inner::g();
    helper();
    S.m();
}
";
    let dir = plant_crate("bodies", "", &[("src/lib.rs", lib)]);
    let v = parts(&dir);
    // The nested `pub fn` is not merely capped, it is private.
    assert!(v.contains(&("helper".into(), "private".into())), "{v:?}");
    for (n, vis) in &v {
        if n != "outer" {
            assert_ne!(vis, "public", "{n} in {v:?}");
        }
    }
}

/// With nothing missed, the JSON has no `notes` (the miss itself, which rust-analyzer can't be
/// made to produce from a planted crate, is covered by `coverage.rs`'s unit test).
#[test]
fn the_json_has_no_notes_when_no_lookup_missed() {
    let dir = plant("nomiss", "");
    let o = assay(&dir, &["coverage", "demo.assay", "--format", "json"]);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert!(v.get("notes").is_none() && !text(&o).contains("note:"), "{}", text(&o));
}

/// A binary at a path of its own (`[[bin]] path = …`) is as much the binary's as `src/main.rs`.
#[test]
fn a_binary_at_its_own_path_has_no_public_items() {
    let dir = plant_crate(
        "binpath",
        "",
        &[
            ("src/lib.rs", "pub fn api() {}\n"),
            ("tools/x.rs", "mod helpers;\npub fn go() {}\nfn main() {}\n"),
            ("tools/helpers.rs", "pub fn help() {}\n"),
        ],
    );
    std::fs::write(
        dir.join("code/Cargo.toml"),
        "[package]\nname = \"demo\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[[bin]]\nname = \"x\"\npath = \"tools/x.rs\"\n",
    )
    .unwrap();
    let v = parts(&dir);
    let vis = |n: &str| -> Vec<&str> { v.iter().filter(|(k, _)| k == n).map(|(_, v)| v.as_str()).collect() };
    assert_eq!(vis("api"), ["public"], "{v:?}");
    assert_eq!(vis("go"), ["crate"], "{v:?}");
    assert_eq!(vis("help"), ["crate"], "{v:?}");
}
