//! `assay diff` (reference §16): a fixture repository is built in the test (git init, two
//! commits, each with the whole spec and its code), and the real binary classifies what changed
//! between them. Golden JSON and SARIF are in `tests/golden`; set `ASSAY_UPDATE_GOLDEN=1` to
//! rewrite them. Nothing here uses the source tree: the repositories are under the target dir.

#[path = "support/sarif_check.rs"]
mod sarif_check;

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn git(dir: &Path, args: &[&str]) {
    let o = Command::new("git")
        .args(["-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null"])
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .output()
        .unwrap();
    assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
}

/// A repository with `v1` and `v2`: each a full set of `(path, text)` files.
fn fixture(name: &str, v1: &[(&str, &str)], v2: &[(&str, &str)]) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("diff").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    git(&dir, &["init", "-q", "-b", "main"]);
    for (tag, files) in [("v1", v1), ("v2", v2)] {
        let _ = Command::new("git").args(["rm", "-rq", "--ignore-unmatch", "."]).current_dir(&dir).output();
        for (p, t) in files.iter() {
            let f = dir.join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, t).unwrap();
        }
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", tag]);
        git(&dir, &["tag", tag]);
    }
    dir
}

fn assay(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_assay")).args(args).current_dir(dir).output().unwrap()
}

fn json(dir: &Path, args: &[&str]) -> (Value, Option<i32>) {
    let mut a = vec!["diff", "--format", "json"];
    a.extend(args);
    let o = assay(dir, &a);
    let v = serde_json::from_slice(&o.stdout).unwrap_or_else(|e| {
        panic!("{e}: {}\n{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
    });
    (v, o.status.code())
}

fn change<'a>(doc: &'a Value, entry: &str) -> &'a Value {
    doc["changes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["entry"] == entry)
        .unwrap_or_else(|| panic!("no change for {entry}: {}", doc["changes"]))
}

fn class(doc: &Value, entry: &str) -> String {
    change(doc, entry)["class"].as_str().unwrap().to_string()
}

fn golden(name: &str, doc: &Value) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden").join(name);
    let text = serde_json::to_string_pretty(doc).unwrap() + "\n";
    if std::env::var_os("ASSAY_UPDATE_GOLDEN").is_some() {
        std::fs::write(&path, &text).unwrap();
    }
    let want = std::fs::read_to_string(&path).unwrap_or_else(|_| panic!("no golden {}", path.display()));
    assert_eq!(text, want, "{name} differs; rerun with ASSAY_UPDATE_GOLDEN=1 if it should");
}

const BIND: &str =
    "bind demo = rust(\"code\") {\n    Meter = type(\"demo::Meter\")\n    Quiet = type(\"demo::Quiet\")\n}\n";

const V1: &str = r#"package demo

record Opt { a: u32 }
record Req { a: u32 }
record Rm { a: u32, b: u32 }
enum Mode { A, B }

interface Pricer {
    fn price(n: u32) -> u32
}
interface Gauge {
    fn read(n: u32) -> u32
}
interface Sig {
    fn s(n: u32) -> u32
}
interface Old {
    fn go(n: u32) -> u32
}

component Meter {
    provides Pricer
    effects none
}
component Quiet {
    effects none
}
component Shop {}
component Api {}

laws for p: Pricer, n: u32 @range(0..=100) {
    loosened: p.price(n) >= n tol abs(1e-6)
    tightened: p.price(n) >= n tol abs(1e-3)
    narrowed: p.price(n) >= 0
    gone: p.price(n) >= 1
    body: p.price(n) >= 2
}
laws for p: Pricer, m: u32 @range(0..=10) {
    unchanged: p.price(m) >= 0
}

rules {
    excepted_now: never_uses(Api, Shop)
    excepted_before: never_uses(Shop, Api) except { Shop::run } because "moving"
}
"#;

const V2: &str = r#"package demo

record Opt { a: u32, b: Option<u32> }
record Req { a: u32, b: u32 }
record Rm { a: u32 }
enum Mode { A }

interface Pricer {
    fn price(n: u32) -> u32
}
interface Sig {
    fn s(n: u64) -> u32
}
interface Gauge {
    fn read(n: u32) -> u32
    fn extra(n: u32) -> u32
}
interface Newer {
    fn go(n: u32) -> u32
}

component Meter {
    provides Pricer
    effects net
}
component Quiet {
    effects net
}
component Shop {}
component Api {}

laws for p: Pricer, n: u32 @range(0..=100) {
    loosened: p.price(n) >= n tol abs(1e-3)
    tightened: p.price(n) >= n tol abs(1e-6)
    narrowed: p.price(n) >= 0
    body: p.price(n) >= 3
    fresh: p.price(n) >= 4
}
laws for p: Pricer, m: u32 @range(0..=10) {
    unchanged: p.price(m) >= 0
}

rules {
    excepted_now: never_uses(Api, Shop) except { Api::run } because "moving"
    excepted_before: never_uses(Shop, Api)
}
"#;

fn files<'a>(spec: &'a str, meter: &'a str, quiet: &'a str) -> Vec<(&'a str, String)> {
    vec![
        ("demo.assay", format!("{spec}\n{BIND}")),
        ("code/src/lib.rs", meter.to_string()),
        ("code/src/quiet.rs", quiet.to_string()),
    ]
}

fn borrow(v: &[(&str, String)]) -> Vec<(String, String)> {
    v.iter().map(|(a, b)| (a.to_string(), b.clone())).collect()
}

fn run(name: &str, v1: Vec<(&str, String)>, v2: Vec<(&str, String)>) -> PathBuf {
    let (a, b) = (borrow(&v1), borrow(&v2));
    let a: Vec<(&str, &str)> = a.iter().map(|(p, t)| (p.as_str(), t.as_str())).collect();
    let b: Vec<(&str, &str)> = b.iter().map(|(p, t)| (p.as_str(), t.as_str())).collect();
    fixture(name, &a, &b)
}

fn classes(tag: &str) -> PathBuf {
    run(
        &format!("classes_{tag}"),
        files(V1, "pub struct Meter;\n", "pub struct Quiet;\n"),
        files(V2, "pub struct Meter;\nimpl Meter { pub fn net(&self) {} }\n", "pub struct Quiet;\n"),
    )
}

#[test]
fn each_class_of_change() {
    let dir = classes("each_cla");
    let (doc, code) = json(&dir, &["v1", "v2"]);
    let want = [
        ("demo::loosened", "weakening"),
        ("demo::tightened", "strengthening"),
        ("demo::gone", "weakening"),
        ("demo::fresh", "strengthening"),
        ("demo::body", "unclassified"),
        ("demo::Opt", "additive"),
        ("demo::Req", "breaking"),
        ("demo::Rm", "breaking"),
        ("demo::Mode", "breaking"),
        ("demo::Sig", "breaking"),
        ("demo::Gauge", "additive"),
        ("demo::Old", "breaking"),
        ("demo::Newer", "additive"),
        ("Meter_effects", "weakening"),
        ("Quiet_effects", "weakening"),
        ("excepted_now", "weakening"),
        ("excepted_before", "strengthening"),
    ];
    for (entry, class_) in want {
        assert_eq!(class(&doc, entry), class_, "{entry}: {}", change(&doc, entry));
    }
    // `narrowed` and `unchanged` didn't change at all.
    for gone in ["demo::unchanged", "demo::narrowed"] {
        assert!(doc["changes"].as_array().unwrap().iter().all(|c| c["entry"] != gone), "{gone}");
    }
    assert_eq!(code, Some(1));
}

#[test]
fn a_weakening_with_its_code_changed_is_flagged_and_one_without_is_not() {
    let (doc, code) = json(&classes("a_weaken"), &["v1", "v2"]);
    let meter = change(&doc, "Meter_effects");
    assert_eq!(meter["flagged"], true);
    assert_eq!(meter["code"], serde_json::json!(["code/src/lib.rs"]));
    assert_eq!(change(&doc, "Quiet_effects")["flagged"], false);
    assert_eq!(code, Some(1));
    let finding = doc["findings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["code"] == "D001" && f["message"].as_str().unwrap().contains("`Meter_effects`"))
        .unwrap();
    assert!(finding["message"].as_str().unwrap().contains("Meter_effects"));
    assert_eq!(finding["related"][0]["file"], "code/src/lib.rs");
}

#[test]
fn nothing_flagged_exits_0_and_fail_on_weakening_fails() {
    let dir = run(
        "unflagged",
        files(V1, "pub struct Meter;\n", "pub struct Quiet;\n"),
        files(V2, "pub struct Meter;\n", "pub struct Quiet;\n"),
    );
    let (doc, code) = json(&dir, &["v1", "v2"]);
    assert_eq!(change(&doc, "Meter_effects")["flagged"], false);
    assert_eq!(code, Some(0));
    assert_eq!(json(&dir, &["v1", "v2", "--fail-on", "weakening"]).1, Some(1));
    // Breaking changes are in this fixture too, so `breaking` fails as well.
    assert_eq!(json(&dir, &["v1", "v2", "--fail-on", "breaking"]).1, Some(1));
}

#[test]
fn no_code_turns_the_flag_off() {
    let (doc, code) = json(&classes("no_code_"), &["v1", "v2", "--no-code"]);
    assert_eq!(change(&doc, "Meter_effects")["flagged"], false);
    assert_eq!(code, Some(0));
}

#[test]
fn the_working_tree_is_the_default_head() {
    let dir = classes("the_work");
    git(&dir, &["checkout", "-q", "v1"]);
    std::fs::write(dir.join("demo.assay"), format!("{V2}\n{BIND}")).unwrap();
    let (doc, _) = json(&dir, &["v1"]);
    assert_eq!(class(&doc, "Meter_effects"), "weakening");
    // Not flagged: the flag is off for a working-tree head unless asked.
    assert_eq!(change(&doc, "Meter_effects")["flagged"], false);
}

#[test]
fn a_change_in_formatting_only_is_neutral() {
    let a = "package demo\n\ncomponent A {}\ncomponent B {}\n";
    let b = "package demo\n\n// reworded\ncomponent   A {  }\n\ncomponent B {}\n";
    let dir = fixture("format", &[("a.assay", a)], &[("a.assay", b)]);
    let (doc, code) = json(&dir, &["v1", "v2"]);
    assert_eq!(doc["changes"].as_array().unwrap().len(), 1, "{doc}");
    assert_eq!(class(&doc, "a.assay"), "neutral");
    assert_eq!(code, Some(0));
}

const RENAME_V1: &str = "package demo\n\nrecord Price { a: u32 }\n\ninterface Quote {\n    fn q(p: Price) -> u32\n}\n";
const RENAME_V2: &str = "package demo\n\nrecord Cost { a: u32 }\n\ninterface Quote {\n    fn q(p: Cost) -> u32\n}\n";

#[test]
fn a_rename_is_neutral_only_when_bind_links_old_to_new() {
    let linked = |n: &str| format!("bind demo = rust(\"code\") {{\n    {n} = type(\"demo::money::Amount\")\n}}\n");
    let dir = fixture(
        "rename_linked",
        &[("demo.assay", &format!("{RENAME_V1}\n{}", linked("Price")))],
        &[("demo.assay", &format!("{RENAME_V2}\n{}", linked("Cost")))],
    );
    let (doc, code) = json(&dir, &["v1", "v2"]);
    assert_eq!(class(&doc, "demo::Cost"), "neutral", "{doc}");
    assert!(change(&doc, "demo::Cost")["why"].as_str().unwrap().contains("demo::Price"));
    assert_eq!(doc["changes"].as_array().unwrap().len(), 1, "the reference in `Quote` follows: {doc}");
    assert_eq!(code, Some(0));

    // Bound to different code, or not bound at all: a removal and an addition.
    let other = "bind demo = rust(\"code\") {\n    Cost = type(\"demo::money::Other\")\n}\n";
    let dir = fixture(
        "rename_relinked_elsewhere",
        &[("demo.assay", &format!("{RENAME_V1}\n{}", linked("Price")))],
        &[("demo.assay", &format!("{RENAME_V2}\n{other}"))],
    );
    let (doc, _) = json(&dir, &["v1", "v2"]);
    assert_eq!(class(&doc, "demo::Price"), "breaking");
    assert_eq!(class(&doc, "demo::Cost"), "additive");
    let dir = fixture("rename_unbound", &[("demo.assay", RENAME_V1)], &[("demo.assay", RENAME_V2)]);
    let (doc, _) = json(&dir, &["v1", "v2"]);
    assert_eq!(class(&doc, "demo::Price"), "breaking");
    assert_eq!(class(&doc, "demo::Cost"), "additive");
}

#[test]
fn paths_limit_the_files_and_a_bad_rev_is_refused() {
    let dir = classes("paths_li");
    let (doc, _) = json(&dir, &["v1", "v2", "--", "nowhere"]);
    assert!(doc["changes"].as_array().unwrap().is_empty());
    let o = assay(&dir, &["diff", "--output=x"]);
    assert_eq!(o.status.code(), Some(2));
    let o = assay(&dir, &["diff", "-x"]);
    assert_eq!(o.status.code(), Some(2));
    let o = assay(&dir, &["diff", "nosuchrev"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&o.stderr).contains("isn't a git rev"));
}

#[test]
fn text_has_a_line_per_entry() {
    let o = assay(&classes("text_has"), &["diff", "v1", "v2"]);
    let text = String::from_utf8_lossy(&o.stdout);
    assert!(text.contains("weakening    effects Meter_effects") || text.contains("weakening"), "{text}");
    assert!(text.contains("D001 flagged"), "{text}");
    assert!(text.contains("changes:"), "{text}");
    assert_eq!(o.status.code(), Some(1));
}

#[test]
fn golden_json_and_sarif() {
    let dir = classes("golden_j");
    let (doc, _) = json(&dir, &["v1", "v2"]);
    golden("diff.json", &doc);
    let o = assay(&dir, &["diff", "v1", "v2", "--format", "sarif"]);
    let sarif: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(sarif_check::sarif_problems(&sarif), Vec::<String>::new());
    let text = String::from_utf8_lossy(&o.stdout);
    for bad in [dir.to_str().unwrap(), env!("CARGO_TARGET_TMPDIR"), "/home/", "/tmp"] {
        assert!(!text.contains(bad), "`{bad}` is in the SARIF");
    }
    let flagged = sarif["runs"][0]["results"].as_array().unwrap().iter().find(|r| r["ruleId"] == "D001").unwrap();
    assert_eq!(flagged["level"], "error");
    golden("diff.sarif.json", &sarif);
    assert_eq!(o.status.code(), Some(1));
}
