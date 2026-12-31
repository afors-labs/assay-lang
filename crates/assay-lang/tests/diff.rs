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
    fixture_of(name, &[v1, v2])
}

/// A repository with one commit per version, tagged `v1`, `v2`, ...
fn fixture_of(name: &str, versions: &[&[(&str, &str)]]) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("diff").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    git(&dir, &["init", "-q", "-b", "main"]);
    for (i, files) in versions.iter().enumerate() {
        let tag = format!("v{}", i + 1);
        let _ = Command::new("git").args(["rm", "-rq", "--ignore-unmatch", "."]).current_dir(&dir).output();
        for (p, t) in files.iter() {
            let f = dir.join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, t).unwrap();
        }
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", &tag]);
        git(&dir, &["tag", &tag]);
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
    let path =
        Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("run under cargo")).join("tests/golden").join(name);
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
    assert!(text.contains("weakening     effects Meter_effects: effects none → net"), "{text}");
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

// ---------------------------------------------------------------- the review's fixes (PR #14)

/// One spec file, two versions; the changes between them.
fn spec_diff(name: &str, a: &str, b: &str, args: &[&str]) -> (Value, Option<i32>) {
    let dir = fixture(name, &[("demo.assay", a)], &[("demo.assay", b)]);
    let mut v = vec!["v1", "v2"];
    v.extend(args);
    json(&dir, &v)
}

const PRE: &str = "package demo\n\ninterface P {\n    fn price(n: u32) -> u32\n}\ncomponent C { provides P }\ncomponent D { provides P }\n";

fn ranges(narrow: &str, wide: &str, mixed: &str) -> String {
    format!(
        "{PRE}
record Fa {{ a: u32 @range({narrow}) }}
record Fb {{ a: u32 @range({wide}) }}
record Fc {{ a: u32 @range({mixed}) }}
laws for p: P, n: u32 @range({narrow}) {{
    la: p.price(n) >= 0
}}
laws for p: P, n: u32 @range({wide}) {{
    lb: p.price(n) >= 0
}}
laws for p: P, n: u32 @range({mixed}) {{
    lc: p.price(n) >= 0
}}
"
    )
}

#[test]
fn a_narrower_binder_range_weakens_and_a_narrower_field_range_strengthens() {
    let a = ranges("0..=100", "0..=100", "0..=100");
    let b = ranges("0..=10", "0..=1000", "10..=200");
    let (doc, _) = spec_diff("range_dirs", &a, &b, &["--no-code"]);
    // A law binder draws the cases: fewer cases is a weaker promise.
    assert_eq!(class(&doc, "demo::la"), "weakening", "{}", change(&doc, "demo::la"));
    assert_eq!(class(&doc, "demo::lb"), "strengthening");
    assert_eq!(class(&doc, "demo::lc"), "weakening", "narrower at one end: {}", change(&doc, "demo::lc"));
    // A record field's range is a promise about the data: narrower is stronger.
    assert_eq!(class(&doc, "demo::Fa"), "strengthening");
    assert_eq!(class(&doc, "demo::Fb"), "weakening");
    // Wider at one end and narrower at the other admits something new: weakening, not unclassified.
    assert_eq!(class(&doc, "demo::Fc"), "weakening", "{}", change(&doc, "demo::Fc"));
    assert!(change(&doc, "demo::Fc")["why"].as_str().unwrap().contains("wider at one end"));
}

#[test]
fn laws_except_dropped_or_added_back() {
    let spec = |ex: &str| format!("{PRE}\nlaws for p: P{ex}, n: u32 {{\n    l: p.price(n) >= 0\n}}\n");
    let (doc, _) = spec_diff("except_add", &spec(""), &spec(" except { D }"), &["--no-code"]);
    assert_eq!(class(&doc, "demo::l"), "weakening", "{}", change(&doc, "demo::l"));
    let (doc, _) = spec_diff("except_rm", &spec(" except { D }"), &spec(""), &["--no-code"]);
    assert_eq!(class(&doc, "demo::l"), "strengthening", "{}", change(&doc, "demo::l"));
    // One provider dropped and another added back is the worst of the two: weakening.
    let (doc, _) = spec_diff("except_swap", &spec(" except { D }"), &spec(" except { C }"), &["--no-code"]);
    assert_eq!(class(&doc, "demo::l"), "weakening", "{}", change(&doc, "demo::l"));
}

#[test]
fn tol_is_compared_by_mode_and_a_mixed_change_is_its_worst_part() {
    let spec = |tols: [&str; 6]| {
        let mut s = format!("{PRE}\nlaws for p: P, n: u32 {{\n");
        for (i, t) in tols.iter().enumerate() {
            let tol = if t.is_empty() { String::new() } else { format!(" tol {t}") };
            s += &format!("    t{i}: p.price(n) >= 0{tol}\n");
        }
        s + "}\n"
    };
    let a = spec(["", "abs(1e-6)", "rel(1e-9), abs(1e-12)", "rel(1e-9)", "rel(1e-9), abs(1e-6)", "abs(1e-6)"]);
    let b = spec([
        "abs(1e-3)",
        "",
        "abs(1e-12), rel(1e-9)",
        "rel(1e-9), abs(1)",
        "rel(1e-12), abs(1e-3)",
        "abs(1e-6), rel(1e-9)",
    ]);
    let (doc, _) = spec_diff("tol_modes", &a, &b, &["--no-code"]);
    assert_eq!(class(&doc, "demo::t0"), "weakening", "`tol` added: {}", change(&doc, "demo::t0"));
    assert_eq!(class(&doc, "demo::t1"), "strengthening", "`tol` removed");
    let all = doc["changes"].as_array().unwrap();
    assert!(all.iter().all(|c| c["entry"] != "demo::t2"), "a reordered disjunction is not a change: {all:?}");
    assert_eq!(class(&doc, "demo::t3"), "weakening", "a whole mode added");
    assert_eq!(class(&doc, "demo::t4"), "weakening", "tighter in one mode, wider in another");
    assert_eq!(class(&doc, "demo::t5"), "weakening", "a mode added to abs");
}

#[test]
fn effects_and_except_changed_both_ways_are_weakening() {
    let a = "package demo\ncomponent C { effects fs.read }\nrules {\n    r: never_uses(C, C) except { C::a }\n}\n";
    let b = "package demo\ncomponent C { effects net }\nrules {\n    r: never_uses(C, C) except { C::b }\n}\n";
    let (doc, _) = spec_diff("both_ways", a, b, &["--no-code"]);
    assert_eq!(class(&doc, "C_effects"), "weakening", "{}", change(&doc, "C_effects"));
    assert_eq!(class(&doc, "r"), "weakening", "{}", change(&doc, "r"));
}

#[test]
fn an_optional_field_made_required_is_breaking() {
    let (doc, _) =
        spec_diff("opt_req", "package demo\nrecord O { a: Option<u32> }\n", "package demo\nrecord O { a: u32 }\n", &[]);
    assert_eq!(class(&doc, "demo::O"), "breaking");
}

const STORE: &str = "store db: postgres {\n    frame orders { id: id @key, n: u32 }\n}\n";

#[test]
fn stores_machines_grain_and_bind_changes_are_never_neutral() {
    let a = format!(
        "package demo\nenum S {{ A, B, C }}\n{STORE}machine S for db.orders.n {{\n    A -> B | C\n}}\nframe F @grain(id) {{ id: id, x: u32 }}\n{BIND}"
    );
    let b = format!(
        "package demo\nenum S {{ A, B, C }}\nstore db: postgres {{\n    frame orders {{ id: id @key, n: u64 }}\n}}\nmachine S for db.orders.n {{\n    A -> B\n}}\nframe F @grain(x) {{ id: id, x: u32 }}\n{}",
        BIND.replace("demo::Meter", "demo::Other")
    );
    let (doc, code) = spec_diff("opaque", &a, &b, &["--no-code"]);
    // Slice 2 classifies a store, a machine and a frame; a `bind` entry pointed at other code is
    // the one that stays unclassified.
    for (e, kind, class_) in [
        ("demo::db", "store", "breaking"),
        ("demo::S", "machine", "breaking"),
        ("demo::F", "frame", "breaking"),
        ("demo::Meter", "bind", "unclassified"),
    ] {
        let c = change(&doc, e);
        assert_eq!(c["class"], class_, "{e}: {c}");
        assert_eq!(c["kind"], kind, "{e}");
    }
    let all = doc["changes"].as_array().unwrap();
    assert!(all.iter().all(|c| c["class"] != "neutral"), "{all:?}");
    // The plain run says so, and exits 0; `--fail-on weakening` fails closed.
    assert_eq!(code, Some(0));
    let dir = fixture("opaque_fail", &[("demo.assay", &a)], &[("demo.assay", &b)]);
    assert_eq!(json(&dir, &["v1", "v2", "--fail-on", "weakening"]).1, Some(1));
    // The store, machine and frame changes are breaking now; the `bind` one alone is not.
    assert_eq!(json(&dir, &["v1", "v2", "--fail-on", "breaking"]).1, Some(1));
    let o = assay(&dir, &["diff", "v1", "v2"]);
    assert!(String::from_utf8_lossy(&o.stdout).contains("may hide a weakening"));
    let findings = json(&dir, &["v1", "v2"]).0["findings"].clone();
    assert!(findings
        .as_array()
        .unwrap()
        .iter()
        .any(|f| f["code"] == "D004" && f["message"].as_str().unwrap().contains("may hide a weakening")));
}

#[test]
fn a_file_with_only_a_token_level_change_outside_the_entries_is_unclassified() {
    // A `subsystem` isn't an entry: a change to it is reported, never called formatting.
    let a = "package demo\ncomponent A {}\ncomponent B {}\nsubsystem S { A }\n";
    let b = "package demo\ncomponent A {}\ncomponent B {}\nsubsystem S { A, B }\n";
    let (doc, _) = spec_diff("subsystem_only", a, b, &[]);
    assert_eq!(class(&doc, "demo.assay"), "unclassified");
}

#[test]
fn a_rename_moves_only_its_own_effects_lines() {
    let spec = |n: &str, rule: &str| {
        format!(
            "package demo\ncomponent {n} {{ effects none }}\ncomponent Other {{}}\nrules {{\n    {rule}: never_uses(Other, Other)\n}}\nbind demo = rust(\"code\") {{\n    {n} = type(\"demo::Thing\")\n}}\n"
        )
    };
    let dir = fixture(
        "rename_effects",
        &[("demo.assay", &spec("Price", "Price_rounding"))],
        &[("demo.assay", &spec("Cost", "Price_rounding"))],
    );
    let (doc, code) = json(&dir, &["v1", "v2", "--fail-on", "weakening"]);
    assert_eq!(doc["changes"].as_array().unwrap().len(), 1, "only the rename: {doc}");
    assert_eq!(class(&doc, "demo::Cost"), "neutral");
    assert_eq!(code, Some(0), "no false weakening, no false D001");
}

#[test]
fn packages_do_not_hide_each_other() {
    let a = |eff: &str| format!("package one\ncomponent Store {{ effects {eff} }}\n");
    let two = |eff: &str| format!("package two\ncomponent Store {{ effects {eff} }}\n");
    let dir = fixture(
        "two_packages",
        &[("one.assay", &a("none")), ("two.assay", &two("none"))],
        &[("one.assay", &a("net")), ("two.assay", &two("net"))],
    );
    let (doc, _) = json(&dir, &["v1", "v2", "--no-code"]);
    let weak: Vec<_> = doc["changes"].as_array().unwrap().iter().filter(|c| c["class"] == "weakening").collect();
    assert_eq!(weak.len(), 2, "one weakening per package: {doc}");
}

#[test]
fn the_flag_follows_each_packages_own_bind() {
    // Both packages have a `Store`; only package `one`'s code changed.
    let spec = |pkg: &str, eff: &str, root: &str| {
        format!(
            "package {pkg}\ncomponent Store {{ effects {eff} }}\nbind {pkg} = rust(\"{root}\") {{\n    Store = type(\"{pkg}::Store\")\n}}\n"
        )
    };
    let dir = fixture_of(
        "two_binds",
        &[
            &[
                ("one.assay", &spec("one", "none", "c1")),
                ("two.assay", &spec("two", "none", "c2")),
                ("c1/src/lib.rs", "pub struct Store;\n"),
                ("c2/src/lib.rs", "pub struct Store;\n"),
            ],
            &[
                ("one.assay", &spec("one", "net", "c1")),
                ("two.assay", &spec("two", "net", "c2")),
                ("c1/src/lib.rs", "pub struct Store; // changed\n"),
                ("c2/src/lib.rs", "pub struct Store;\n"),
            ],
        ],
    );
    let (doc, _) = json(&dir, &["v1", "v2"]);
    let codes: Vec<(String, Vec<String>)> = doc["changes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["kind"] == "effects")
        .map(|c| {
            (
                c["file"].as_str().unwrap().to_string(),
                c["code"].as_array().unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect(),
            )
        })
        .collect();
    assert!(codes.contains(&("one.assay".into(), vec!["c1/src/lib.rs".into()])), "{codes:?}");
    assert!(codes.contains(&("two.assay".into(), vec![])), "{codes:?}");
}

#[test]
fn the_flag_looks_through_file_and_module_binds_and_across_commits() {
    let spec = |eff: &str| {
        format!(
            "package demo\ncomponent A {{ effects {eff} }}\ncomponent B {{ effects {eff} }}\nbind demo = rust(\"code\") {{\n    A = file(\"src/a.rs\")\n    B = module(\"demo::bmod\")\n}}\n"
        )
    };
    // v1 -> v2 weakens the spec; v2 -> v3 changes the code: the flag looks at `v1..v3`.
    let dir = fixture_of(
        "flag_commits",
        &[
            &[("demo.assay", &spec("none")), ("code/src/a.rs", "//1\n"), ("code/src/bmod.rs", "//1\n")],
            &[("demo.assay", &spec("net")), ("code/src/a.rs", "//1\n"), ("code/src/bmod.rs", "//1\n")],
            &[("demo.assay", &spec("net")), ("code/src/a.rs", "//2\n"), ("code/src/bmod.rs", "//2\n")],
        ],
    );
    let (doc, code) = json(&dir, &["v1", "v3"]);
    assert_eq!(change(&doc, "A_effects")["code"], serde_json::json!(["code/src/a.rs"]));
    assert_eq!(change(&doc, "B_effects")["code"], serde_json::json!(["code/src/bmod.rs"]));
    assert_eq!(code, Some(1));
    // Spec weakened, code not changed in `v1..v2`: not flagged.
    let (doc, code) = json(&dir, &["v1", "v2"]);
    assert_eq!(change(&doc, "A_effects")["flagged"], false);
    assert_eq!(code, Some(0));
}

#[test]
fn fail_on_breaking_does_not_fail_a_weakening_only_diff() {
    let a = "package demo\ncomponent C { effects none }\n";
    let b = "package demo\ncomponent C { effects net }\n";
    let (_, code) = spec_diff("breaking_only", a, b, &["--fail-on", "breaking"]);
    assert_eq!(code, Some(0));
    let (_, code) = spec_diff("breaking_only2", a, b, &["--fail-on", "weakening"]);
    assert_eq!(code, Some(1));
}

#[test]
fn a_removed_entry_is_marked_as_a_base_line() {
    let (doc, _) = spec_diff(
        "removed_side",
        "package demo\ncomponent A {}\ncomponent B {}\n",
        "package demo\ncomponent A {}\n",
        &[],
    );
    assert_eq!(change(&doc, "demo::B")["side"], "base");
    assert_eq!(change(&doc, "demo::B")["class"], "breaking");
    let f = doc["findings"].as_array().unwrap().iter().find(|f| f["code"] == "D003").unwrap();
    assert!(f["message"].as_str().unwrap().contains("in BASE at line 3"), "{f}");
    assert_eq!(f["line"], 1);
}

#[test]
fn an_ambiguous_head_is_refused_and_after_dashes_it_is_a_path() {
    let dir = classes("ambiguo");
    std::fs::create_dir_all(dir.join("v2")).unwrap();
    let o = assay(&dir, &["diff", "v1", "v2"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&o.stderr).contains("both a rev and a path"));
    let o = assay(&dir, &["diff", "v1", "--", "v2"]);
    assert!(o.status.code() != Some(2), "{}", String::from_utf8_lossy(&o.stderr));
}

#[cfg(unix)]
#[test]
fn the_working_tree_skips_symlinks_and_ignored_files_and_sees_untracked_code() {
    let dir = classes("worktree");
    git(&dir, &["checkout", "-q", "v1"]);
    // An ignored spec file, a symlink to a spec outside the repo and a symlink loop.
    std::fs::write(dir.join(".gitignore"), "ignored.assay\n").unwrap();
    std::fs::write(dir.join("ignored.assay"), "package gen\ncomponent G {}\n").unwrap();
    let outside = Path::new(env!("CARGO_TARGET_TMPDIR")).join("diff").join("outside.assay");
    std::fs::write(&outside, "package out\ncomponent O {}\n").unwrap();
    std::os::unix::fs::symlink(&outside, dir.join("link.assay")).unwrap();
    std::os::unix::fs::symlink(".", dir.join("loop")).unwrap();
    let (doc, _) = json(&dir, &["v1"]);
    let text = doc.to_string();
    assert!(!text.contains("gen::G") && !text.contains("out::O"), "{text}");
    // Untracked code that a weakened entry governs is a changed file.
    std::fs::write(dir.join("demo.assay"), format!("{V2}\n{BIND}")).unwrap();
    std::fs::write(dir.join("code/src/lib.rs"), "pub struct Meter;\n// changed\n").unwrap();
    let (doc, _) = json(&dir, &["v1", "--code"]);
    assert_eq!(change(&doc, "Meter_effects")["code"], serde_json::json!(["code/src/lib.rs"]));
}

// ------------------------------------------------------------------ slice 2

/// The class of each changed entry, between two versions of one spec file.
fn classes_of(name: &str, a: &str, b: &str) -> Value {
    spec_diff(name, &format!("package demo\n{a}"), &format!("package demo\n{b}"), &["--no-code"]).0
}

fn assert_class(doc: &Value, entry: &str, want: &str) {
    assert_eq!(class(doc, entry), want, "{entry}: {}", change(doc, entry));
}

/// One surface change per row of §16: `(name, base body, head body, class)`.
#[test]
fn a_surface_change_is_classified_by_row() {
    let rows: &[(&str, &str, &str, &str)] = &[
        ("route_added", "fn a(x: u32) -> u32", "fn a(x: u32) -> u32\n fn b() -> u32", "additive"),
        ("route_removed", "fn a(x: u32) -> u32\n fn b() -> u32", "fn a(x: u32) -> u32", "breaking"),
        ("route_renamed", "fn a(x: u32) -> u32", "fn z(x: u32) -> u32", "breaking"),
        ("field_added_optional", "fn a(x: u32) -> u32", "fn a(x: u32, y: Option<u32>) -> u32", "additive"),
        ("field_added_required", "fn a(x: u32) -> u32", "fn a(x: u32, y: u32) -> u32", "breaking"),
        ("field_removed", "fn a(x: u32, y: u32) -> u32", "fn a(x: u32) -> u32", "breaking"),
        ("field_renamed", "fn a(x: u32) -> u32", "fn a(y: u32) -> u32", "breaking"),
        ("field_reordered", "fn a(x: u32, y: u32) -> u32", "fn a(y: u32, x: u32) -> u32", "breaking"),
        ("field_type", "fn a(x: u32) -> u32", "fn a(x: string) -> u32", "breaking"),
        ("input_narrower", "fn a(x: u32 @range(0..100)) -> u32", "fn a(x: u32 @range(0..10)) -> u32", "breaking"),
        ("input_wider", "fn a(x: u32 @range(0..10)) -> u32", "fn a(x: u32 @range(0..100)) -> u32", "additive"),
        ("input_moved", "fn a(x: u32 @range(10..20)) -> u32", "fn a(x: u32 @range(5..15)) -> u32", "breaking"),
        ("input_optional", "fn a(x: u32) -> u32", "fn a(x: Option<u32>) -> u32", "additive"),
        ("input_required", "fn a(x: Option<u32>) -> u32", "fn a(x: u32) -> u32", "breaking"),
        ("method_async", "fn a(x: u32) -> u32", "async fn a(x: u32) -> u32", "breaking"),
        ("method_fallible", "fn a(x: u32) -> u32", "fn a(x: u32) -> Result<u32, string>", "breaking"),
        (
            "response_stricter",
            "type P = u32 @range(0..100)\n||fn a(x: u32) -> P",
            "type P = u32 @range(0..10)\n||fn a(x: u32) -> P",
            "strengthening",
        ),
        (
            "response_looser",
            "type P = u32 @range(0..10)\n||fn a(x: u32) -> P",
            "type P = u32 @range(0..100)\n||fn a(x: u32) -> P",
            "weakening",
        ),
        ("response_always", "fn a(x: u32) -> Option<u32>", "fn a(x: u32) -> u32", "strengthening"),
        ("response_maybe", "fn a(x: u32) -> u32", "fn a(x: u32) -> Option<u32>", "weakening"),
        ("response_type", "fn a(x: u32) -> u32", "fn a(x: u32) -> string", "breaking"),
        ("reworded", "fn a(x: u32) -> u32\n", "fn a(x: u32) -> u32 // note\n", "neutral"),
    ];
    for (name, a, b, want) in rows {
        let sp = |t: &str| {
            let (pre, body) = t.split_once("||").unwrap_or(("", t));
            format!("{pre}surface api @public(A) {{ {body} }}\n")
        };
        let doc = classes_of(&format!("surf_{name}"), &sp(a), &sp(b));
        if *want == "neutral" {
            // Only a comment changed: no entry, the file is neutral.
            assert_class(&doc, "demo.assay", "neutral");
        } else {
            assert_eq!(class(&doc, "demo::api"), *want, "{name}: {}", change(&doc, "demo::api"));
            assert_eq!(change(&doc, "demo::api")["kind"], "surface");
        }
    }
}

#[test]
fn a_surface_public_set_is_additive_when_grown_and_breaking_when_shrunk() {
    let s = |p: &str| format!("surface api @public({p}) {{}}\n");
    assert_class(&classes_of("pub_add", &s("A"), &s("A, B")), "demo::api", "additive");
    assert_class(&classes_of("pub_rm", &s("A, B"), &s("A")), "demo::api", "breaking");
}

const STORE2: &str = "store db: postgres {\n    frame orders { id: id @key, n: u32 }\n}\n";

#[test]
fn a_store_or_frame_change_is_classified_by_row() {
    let rows: &[(&str, &str, &str, &str, &str)] = &[
        (
            "col_added",
            "frame F @grain(id) { id: id, a: u32 }",
            "frame F @grain(id) { id: id, a: u32, b: u32 }",
            "demo::F",
            "additive",
        ),
        (
            "col_removed",
            "frame F @grain(id) { id: id, a: u32, b: u32 }",
            "frame F @grain(id) { id: id, a: u32 }",
            "demo::F",
            "breaking",
        ),
        (
            "col_type",
            "frame F @grain(id) { id: id, a: u32 }",
            "frame F @grain(id) { id: id, a: u64 }",
            "demo::F",
            "breaking",
        ),
        (
            "grain",
            "frame F @grain(id) { id: id, a: u32 }",
            "frame F @grain(a) { id: id, a: u32 }",
            "demo::F",
            "breaking",
        ),
        ("grain_added", "frame F { id: id, a: u32 }", "frame F @grain(id) { id: id, a: u32 }", "demo::F", "breaking"),
        // A top-level frame has no implicit key: the `@key` columns are compared as a set.
        ("key_added", "frame F { id: id, a: u32 }", "frame F { id: id, a: u32 @key }", "demo::F", "strengthening"),
        ("key_removed", "frame F { id: id, a: u32 @key }", "frame F { id: id, a: u32 }", "demo::F", "weakening"),
        (
            "key_explicit_on_id",
            "frame F { id: id, a: u32 }",
            "frame F { id: id @key, a: u32 }",
            "demo::F",
            "strengthening",
        ),
        ("key_implicit_on_id", "frame F { id: id @key, a: u32 }", "frame F { id: id, a: u32 }", "demo::F", "weakening"),
        (
            "key_to_other_column",
            "frame F { id: id, token: id }",
            "frame F { id: id, token: id @key }",
            "demo::F",
            "strengthening",
        ),
        (
            "two_keys_lose_one",
            "frame F { a: u32 @key, b: u32 @key }",
            "frame F { a: u32 @key, b: u32 }",
            "demo::F",
            "weakening",
        ),
        (
            "unique_added",
            "frame F { id: id, a: u32 }",
            "frame F { id: id, a: u32 @unique }",
            "demo::F",
            "strengthening",
        ),
        ("unique_removed", "frame F { id: id, a: u32 @unique }", "frame F { id: id, a: u32 }", "demo::F", "weakening"),
        ("key_moved", "frame F { id: id @key, a: u32 }", "frame F { id: id, a: u32 @key }", "demo::F", "weakening"),
        (
            "table_col_added",
            STORE2,
            "store db: postgres {\n    frame orders { id: id @key, n: u32, m: u32 }\n}\n",
            "demo::db",
            "additive",
        ),
        (
            "table_col_removed",
            STORE2,
            "store db: postgres {\n    frame orders { id: id @key }\n}\n",
            "demo::db",
            "breaking",
        ),
        (
            "table_col_type",
            STORE2,
            "store db: postgres {\n    frame orders { id: id @key, n: u64 }\n}\n",
            "demo::db",
            "breaking",
        ),
        (
            "table_added",
            STORE2,
            "store db: postgres {\n    frame orders { id: id @key, n: u32 }\n    frame more { id: id @key }\n}\n",
            "demo::db",
            "additive",
        ),
        ("table_removed", STORE2, "store db: postgres {\n}\n", "demo::db", "breaking"),
        (
            "table_unique_added",
            STORE2,
            "store db: postgres {\n    frame orders { id: id @key, n: u32 @unique }\n}\n",
            "demo::db",
            "strengthening",
        ),
        (
            "table_key_explicit_dropped",
            STORE2,
            "store db: postgres {\n    frame orders { id: id, n: u32 }\n}\n",
            "demo::db",
            "neutral",
        ),
        // A store's table has an `id` key even when no `id` column is written (L1).
        (
            "table_implicit_id_column_written",
            "store db: postgres {\n    frame orders { token: id }\n}\n",
            "store db: postgres {\n    frame orders { id: id, token: id }\n}\n",
            "demo::db",
            "additive",
        ),
        (
            "table_key_moved",
            STORE2,
            "store db: postgres {\n    frame orders { id: id, n: u32 @key }\n}\n",
            "demo::db",
            "breaking",
        ),
        ("open_changed", "frame F { id: id, .. }", "frame F { id: id }", "demo::F", "unclassified"),
    ];
    for (name, a, b, entry, want) in rows {
        let doc = classes_of(&format!("frame_{name}"), a, b);
        assert_class(&doc, entry, want);
    }
}

#[test]
fn a_machine_change_is_classified_by_row() {
    let m = |t: &str| format!("enum S {{ A, B, C, D }}\n{STORE2}machine S for db.orders.n {{\n{t}\n}}\n");
    // (name, base, head, class)
    let rows: &[(&str, &str, &str, &str)] = &[
        ("transition_added", "A -> B\nB -> C", "A -> B\nB -> C\nA -> C", "additive"),
        ("transition_removed", "A -> B\nB -> C\nA -> C", "A -> B\nB -> C", "breaking"),
        ("state_added", "A -> B", "A -> B\nB -> C", "additive"),
        ("state_removed", "A -> B\nB -> C", "A -> B", "breaking"),
        ("worst_wins", "A -> B\nB -> C\nB -> D", "A -> B\nB -> C\nA -> C", "breaking"),
    ];
    for (name, a, b, want) in rows {
        let doc = classes_of(&format!("mach_{name}"), &m(a), &m(b));
        assert_class(&doc, "demo::S", want);
    }
}

#[test]
fn the_worst_part_wins_across_a_surface_and_a_machine() {
    let spec = |route: &str, trans: &str| {
        format!("enum S {{ A, B, C }}\n{STORE2}machine S for db.orders.n {{\n{trans}\n}}\nsurface api @public(A) {{ {route} }}\n")
    };
    // The surface gains a route (additive) and loses a field (breaking); the machine gains a
    // transition (additive) and drops one (breaking).
    let doc = classes_of(
        "worst_both",
        &spec("fn a(x: u32, y: u32) -> u32", "A -> B\nB -> C"),
        &spec("fn a(x: u32) -> u32\n fn n() -> u32", "A -> B\nA -> C"),
    );
    assert_class(&doc, "demo::api", "breaking");
    assert_class(&doc, "demo::S", "breaking");
    let why = change(&doc, "demo::api")["why"].as_str().unwrap().to_string();
    assert!(why.contains("route `n` added") && why.contains("field `y` removed"), "{why}");
    // `--fail-on breaking` fails; the unclassified-only run of slice 1 did not.
    let dir = fixture(
        "worst_both_fail",
        &[("demo.assay", &format!("package demo\n{}", spec("fn a(x: u32, y: u32) -> u32", "A -> B\nB -> C")))],
        &[("demo.assay", &format!("package demo\n{}", spec("fn a(x: u32) -> u32", "A -> B\nA -> C")))],
    );
    assert_eq!(json(&dir, &["v1", "v2", "--fail-on", "breaking", "--no-code"]).1, Some(1));
}

#[test]
fn a_bind_pointed_at_other_code_stays_unclassified_and_a_relink_is_neutral() {
    let spec = |ty: &str| {
        format!(
            "package demo\nrecord Meter {{ a: u32 }}\nbind demo = rust(\"code\") {{\n    Meter = type(\"{ty}\")\n}}\n"
        )
    };
    let (doc, code) = spec_diff("bind_other", &spec("demo::Meter"), &spec("demo::Other"), &["--no-code"]);
    assert_class(&doc, "demo::Meter", "unclassified");
    assert!(change(&doc, "demo::Meter")["why"].as_str().unwrap().contains("different code"));
    assert_eq!(code, Some(0));
    assert_eq!(
        spec_diff(
            "bind_other_fail",
            &spec("demo::Meter"),
            &spec("demo::Other"),
            &["--no-code", "--fail-on", "weakening"]
        )
        .1,
        Some(1)
    );
}

#[test]
fn slice_two_goldens_json_and_sarif() {
    let a = format!(
        "package demo\ntype P = u32 @range(0..10)\nenum S {{ A, B, C }}\n{STORE2}machine S for db.orders.n {{\nA -> B\nB -> C\n}}\nframe F @grain(id) {{ id: id @key, x: u32 }}\nsurface api @public(A) {{ fn a(x: u32 @range(0..10), y: u32) -> P }}\n"
    );
    let b = "package demo\ntype P = u32 @range(0..20)\nenum S { A, B, C }\nstore db: postgres {\n    frame orders { id: id @key, n: u32, extra: u32 }\n}\nmachine S for db.orders.n {\nA -> B\nA -> C\n}\nframe F @grain(x) { id: id, x: u32 }\nsurface api @public(A) { fn a(x: u32 @range(0..5)) -> P }\n";
    let dir = fixture("golden2", &[("demo.assay", &a)], &[("demo.assay", b)]);
    let (doc, code) = json(&dir, &["v1", "v2", "--no-code"]);
    assert_eq!(code, Some(0));
    golden("diff2.json", &doc);
    let o = assay(&dir, &["diff", "v1", "v2", "--no-code", "--format", "sarif"]);
    let sarif: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(sarif_check::sarif_problems(&sarif), Vec::<String>::new());
    golden("diff2.sarif.json", &sarif);
}

// ------------------------------------------------------------------ slice 2, review fixes (PR #16)

const MACH_PRE: &str = "enum S { A, B, C }\nstore db: postgres {\n    frame orders { id: id @key, n: u32 }\n}\n";

/// H1: a whole surface, store, frame or machine removed is breaking, and added is additive.
#[test]
fn a_whole_surface_store_frame_or_machine_removed_is_breaking_and_added_is_additive() {
    let kinds: &[(&str, &str)] = &[
        ("surface", "surface api @public(A) { fn a(x: u32) -> u32 }\n"),
        ("store", "store db2: postgres {\n    frame t { id: id @key }\n}\n"),
        ("frame", "frame F { id: id, a: u32 }\n"),
        ("machine", "machine S for db.orders.n {\nA -> B\n}\n"),
    ];
    for (kind, text) in kinds {
        let base = format!("{MACH_PRE}{text}");
        let (rm, code) = spec_diff(
            &format!("whole_rm_{kind}"),
            &format!("package demo\n{base}"),
            &format!("package demo\n{MACH_PRE}"),
            &["--no-code", "--fail-on", "breaking"],
        );
        let entry = rm["changes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["kind"] == *kind)
            .unwrap_or_else(|| panic!("{kind}: {rm}"))
            .clone();
        assert_eq!(entry["class"], "breaking", "{kind} removed: {entry}");
        assert_eq!(code, Some(1), "{kind} removed must fail --fail-on breaking");
        let add = classes_of(&format!("whole_add_{kind}"), MACH_PRE, &base);
        let entry = add["changes"].as_array().unwrap().iter().find(|c| c["kind"] == *kind).unwrap();
        assert_eq!(entry["class"], "additive", "{kind} added: {entry}");
    }
}

/// H2: a breaking surface change made together with its bound code is flagged (D001); so is a
/// frame weakening with its bound code, and the machine follows the store its target names.
#[test]
fn surface_store_frame_and_machine_changes_are_flagged_with_their_bound_code() {
    let spec = |route: &str, key: &str, trans: &str| {
        format!(
            "package demo\nenum S {{ A, B, C }}\nstore db: postgres {{\n    frame orders {{ id: id, n: u32 {key} }}\n}}\nmachine S for db.orders.n {{\n{trans}\n}}\nsurface api @public(A) {{ {route} }}\nbind demo = rust(\"code\") {{\n    api = file(\"api.graphql\")\n    db = file(\"db.sql\")\n    orders = file(\"orders.rs\")\n    S = file(\"s.rs\")\n}}\n"
        )
    };
    let code = |n: &str| {
        vec![
            ("code/api.graphql", n.to_string()),
            ("code/db.sql", n.to_string()),
            ("code/orders.rs", n.to_string()),
            ("code/s.rs", n.to_string()),
        ]
    };
    let mk = |spec: String, n: &str| {
        let mut v = vec![("demo.assay".to_string(), spec)];
        v.extend(code(n).into_iter().map(|(p, t)| (p.to_string(), t)));
        v
    };
    let (v1, v2) = (
        mk(spec("fn a(x: u32, y: u32) -> u32", "", "A -> B\nB -> C"), "1"),
        mk(spec("fn a(x: u32) -> u32", "@key", "A -> B"), "2"),
    );
    let borrow = |v: &Vec<(String, String)>| -> Vec<(String, String)> { v.clone() };
    let (a, b) = (borrow(&v1), borrow(&v2));
    let ar: Vec<(&str, &str)> = a.iter().map(|(p, t)| (p.as_str(), t.as_str())).collect();
    let br: Vec<(&str, &str)> = b.iter().map(|(p, t)| (p.as_str(), t.as_str())).collect();
    let dir = fixture("flag_new_kinds", &ar, &br);
    let (doc, status) = json(&dir, &["v1", "v2"]);
    for e in ["demo::api", "demo::db", "demo::S"] {
        assert_eq!(change(&doc, e)["flagged"], true, "{e}: {}", change(&doc, e));
    }
    assert_eq!(change(&doc, "demo::api")["code"], serde_json::json!(["code/api.graphql"]));
    assert_eq!(status, Some(1));
    // The same spec change with the code untouched is not flagged.
    let same: Vec<(String, String)> = {
        let mut v = vec![("demo.assay".to_string(), b[0].1.clone())];
        v.extend(code("1").into_iter().map(|(p, t)| (p.to_string(), t)));
        v
    };
    let sr: Vec<(&str, &str)> = same.iter().map(|(p, t)| (p.as_str(), t.as_str())).collect();
    let dir = fixture("flag_new_kinds_quiet", &ar, &sr);
    let (doc, status) = json(&dir, &["v1", "v2"]);
    assert_eq!(change(&doc, "demo::api")["flagged"], false);
    assert_eq!(status, Some(0));
}

/// H3: `@requires` on a route is compared on its own, even when another route changed too.
#[test]
fn a_routes_requires_is_compared_even_when_the_file_has_other_changes() {
    let s = |attrs: &str, extra: &str| format!("surface api @public(A) {{ fn a(x: u32) -> u32 {attrs}\n{extra} }}\n");
    let base = s("@requires(A)", "");
    let added = classes_of("req_with_add", &base, &s("@requires(A && B)", "fn b() -> u32"));
    assert_class(&added, "demo::api", "additive");
    assert!(change(&added, "demo::api")["why"].as_str().unwrap().contains("tightened"));
    assert_class(
        &classes_of("req_loose", &s("@requires(A && B)", ""), &s("@requires(A)", "fn b() -> u32")),
        "demo::api",
        "weakening",
    );
    assert_class(&classes_of("req_tight", &base, &s("@requires(A && B)", "")), "demo::api", "strengthening");
    assert_class(&classes_of("req_new", &s("", ""), &s("@requires(A)", "")), "demo::api", "strengthening");
    assert_class(&classes_of("req_gone", &base, &s("", "")), "demo::api", "weakening");
    assert_class(&classes_of("req_other", &base, &s("@requires(B)", "")), "demo::api", "unclassified");
    // Another attribute changed alongside an added route: still reported.
    let doc = classes_of("attr_with_add", &s("@calls(X)", ""), &s("@calls(Y)", "fn b() -> u32"));
    assert!(change(&doc, "demo::api")["why"].as_str().unwrap().contains("attributes of `a` changed"));
}

/// M2: a transition into a start state takes the start away.
#[test]
fn a_transition_that_removes_a_start_state_is_breaking() {
    let m = |t: &str| format!("{MACH_PRE}machine S for db.orders.n {{\n{t}\n}}\n");
    let doc = classes_of("start_lost", &m("A -> B\nC -> B"), &m("A -> B\nC -> B\nC -> A"));
    assert_class(&doc, "demo::S", "breaking");
    assert!(change(&doc, "demo::S")["why"].as_str().unwrap().contains("state `A` can no longer start a row"));
    // Taking a transition away can give a state back the start: reported as a part (the removal
    // is breaking on its own).
    let doc = classes_of("start_gained", &m("C -> A\nA -> B"), &m("A -> B\nC -> B"));
    assert!(change(&doc, "demo::S")["why"].as_str().unwrap().contains("state `A` can now start a row"));
}

/// M3: a surface whose bound code changed is `unclassified`, naming that code.
#[test]
fn a_surface_whose_bound_code_changed_is_unclassified_and_names_it() {
    let spec = "package demo\nsurface api @public(A) { fn a(x: u32) -> u32 }\nbind demo = rust(\"code\") {\n    api = file(\"api.graphql\")\n}\n";
    let dir = fixture(
        "surface_code",
        &[("demo.assay", spec), ("code/api.graphql", "1")],
        &[("demo.assay", spec), ("code/api.graphql", "2")],
    );
    let (doc, _) = json(&dir, &["v1", "v2"]);
    assert_class(&doc, "demo::api", "unclassified");
    assert_eq!(change(&doc, "demo::api")["code"], serde_json::json!(["code/api.graphql"]));
    // Code untouched: nothing to report.
    let dir = fixture(
        "surface_code_same",
        &[("demo.assay", spec), ("code/api.graphql", "1")],
        &[("demo.assay", spec), ("code/api.graphql", "1"), ("code/other.txt", "x")],
    );
    assert!(json(&dir, &["v1", "v2"]).0["changes"].as_array().unwrap().is_empty());
}

/// M4: a record a surface route names changed: the surface is `unclassified`.
#[test]
fn a_record_used_by_a_surface_route_marks_the_surface_unclassified() {
    let s = |r: &str| {
        format!("record Order {{ qty: u32 @range({r}) }}\nsurface api @public(A) {{ fn create(o: Order) -> u32 }}\n")
    };
    let doc = classes_of("surface_record", &s("1..=100"), &s("1..=10"));
    assert_class(&doc, "demo::Order", "strengthening");
    assert_class(&doc, "demo::api", "unclassified");
    assert!(change(&doc, "demo::api")["why"].as_str().unwrap().contains("type `demo::Order` used by the surface"));
}

/// L1: a surface that a check uses is one entry, not two.
#[test]
fn a_surface_a_check_uses_is_indexed_once() {
    let s = |r: &str| {
        format!("surface api @public(A) {{ fn a(x: u32) -> u32 {r} }}\nlaws for s: api, n: u32 {{\n    used: s.a(n) >= 0\n}}\n")
    };
    let doc = classes_of("surface_once", &s(""), &s("\nfn b() -> u32"));
    let n = doc["changes"].as_array().unwrap().iter().filter(|c| c["entry"] == "demo::api").count();
    assert_eq!(n, 1, "{doc}");
    assert_class(&doc, "demo::api", "additive");
}

/// The rows §16 names that had no test: promises, `@where`, a non-numeric bound, the machine's
/// `for` target, the store's kind, frame attributes, and a `Result` response.
#[test]
fn the_remaining_unclassified_and_result_rows() {
    let sf = |r: &str| format!("surface api @public(A) {{ {r} }}\n");
    assert_class(
        &classes_of(
            "u_promises",
            &sf("@concurrency(shared) fn a(x: u32) -> u32"),
            &sf("@concurrency(exclusive) fn a(x: u32) -> u32"),
        ),
        "demo::api",
        "unclassified",
    );
    assert_class(
        &classes_of("u_where", &sf("fn a(x: u32 @where(x > 1)) -> u32"), &sf("fn a(x: u32 @where(x > 2)) -> u32")),
        "demo::api",
        "unclassified",
    );
    assert_class(
        &classes_of("u_bound", &sf("fn a(x: u32 @range(0..N)) -> u32"), &sf("fn a(x: u32 @range(0..M)) -> u32")),
        "demo::api",
        "unclassified",
    );
    let m = |t: &str| format!("{MACH_PRE}machine S for {t} {{\nA -> B\n}}\n");
    assert_class(&classes_of("u_target", &m("db.orders.n"), &m("db.orders.id")), "demo::S", "unclassified");
    assert_class(&classes_of("u_kind", MACH_PRE, &MACH_PRE.replace("postgres", "sqlite")), "demo::db", "unclassified");
    assert_class(
        &classes_of("u_frame_attr", "frame F { id: id }", "frame F @x(1) { id: id }"),
        "demo::F",
        "unclassified",
    );
    let r = |range: &str, err: &str| {
        format!("type P = u32 @range({range})\n{}", sf(&format!("fn a(x: u32) -> Result<P, {err}>")))
    };
    assert_class(&classes_of("res_ok", &r("0..100", "string"), &r("0..10", "string")), "demo::api", "strengthening");
    assert_class(&classes_of("res_err", &r("0..100", "string"), &r("0..100", "u32")), "demo::api", "breaking");
}

/// The worst part wins: a surface that is only additive and a machine that is only breaking (and
/// the reverse) both fail `--fail-on breaking`.
#[test]
fn either_kind_alone_decides_the_exit_status() {
    let spec = |route: &str, trans: &str| {
        format!(
            "package demo\n{MACH_PRE}machine S for db.orders.n {{\n{trans}\n}}\nsurface api @public(A) {{ {route} }}\n"
        )
    };
    let run = |name: &str, a: String, b: String| {
        json(
            &fixture(name, &[("demo.assay", &a)], &[("demo.assay", &b)]),
            &["v1", "v2", "--fail-on", "breaking", "--no-code"],
        )
    };
    let (doc, status) = run(
        "only_machine",
        spec("fn a(x: u32) -> u32", "A -> B\nB -> C"),
        spec("fn a(x: u32) -> u32\nfn n() -> u32", "A -> B"),
    );
    assert_eq!(
        (class(&doc, "demo::api"), class(&doc, "demo::S"), status),
        ("additive".into(), "breaking".into(), Some(1))
    );
    let (doc, status) = run(
        "only_surface",
        spec("fn a(x: u32, y: u32) -> u32", "A -> B"),
        spec("fn a(x: u32) -> u32", "A -> B\nB -> C"),
    );
    assert_eq!(
        (class(&doc, "demo::api"), class(&doc, "demo::S"), status),
        ("breaking".into(), "additive".into(), Some(1))
    );
}

// ------------------------------------------------------------------ slice 2, second fix round (PR #16)

/// R1: a top-level frame has no implicit key, so a `@key` change on it is never neutral.
#[test]
fn a_top_level_frames_key_change_is_never_neutral() {
    let doc = classes_of("r1_id", "frame F { id: id @key, a: u32 }", "frame F { id: id, a: u32 }");
    assert_class(&doc, "demo::F", "weakening");
    assert!(change(&doc, "demo::F")["why"].as_str().unwrap().contains("`@key` removed from `id`"));
    let doc = classes_of("r1_two", "frame F { a: u32 @key, b: u32 @key }", "frame F { a: u32 @key, b: u32 }");
    assert_class(&doc, "demo::F", "weakening");
    let doc = classes_of("r1_add", "frame F { id: id, a: u32 }", "frame F { id: id @key, a: u32 }");
    assert_class(&doc, "demo::F", "strengthening");
    // A store's table keeps the neutral row.
    let doc = classes_of(
        "r1_table",
        "store db: postgres {\n    frame t { id: id @key, n: u32 }\n}\n",
        "store db: postgres {\n    frame t { id: id, n: u32 }\n}\n",
    );
    assert_class(&doc, "demo::db", "neutral");
}

/// R2: a route's `effects`, and a surface's own `uses` and `effects`, are compared even when
/// another route was added in the same change.
#[test]
fn a_routes_effects_and_a_surfaces_members_are_not_hidden_by_another_change() {
    let s = |eff: &str, extra: &str| {
        format!("surface api @public(A) {{ fn a(x: u32) -> u32 {{ effects {eff} }}\n{extra} }}\n")
    };
    let doc = classes_of("r2_effects", &s("net", ""), &s("net, fs.write", "fn b() -> u32"));
    assert_class(&doc, "demo::api", "unclassified");
    assert!(change(&doc, "demo::api")["why"].as_str().unwrap().contains("effects of `a` changed"));
    let m =
        |member: &str, extra: &str| format!("surface api @public(A) {{ {member}\nfn a(x: u32) -> u32\n{extra} }}\n");
    let doc = classes_of("r2_uses", &m("uses X", ""), &m("uses X, Y", "fn b() -> u32"));
    assert_class(&doc, "demo::api", "unclassified");
    let doc = classes_of("r2_member_effects", &m("effects net", ""), &m("effects net, fs.write", "fn b() -> u32"));
    assert_class(&doc, "demo::api", "unclassified");
    // The per-route guard: a route's text changed, nothing else compared it.
    let g = |tail: &str| format!("surface api @public(A) {{ fn a(x: u32) -> u32 {tail}\n}}\n");
    let doc = classes_of("r2_guard", &g(""), &g("{ effects none }"));
    assert_class(&doc, "demo::api", "unclassified");
    // Formatting and comments alone stay neutral (no change at all).
    let doc = classes_of("r2_format", &g(""), &g("// note"));
    assert!(doc["changes"].as_array().unwrap().iter().all(|c| c["class"] == "neutral"), "{doc}");
}

/// R3: a record named only by another record a route names, or by a surface `param`, counts.
#[test]
fn a_nested_record_or_a_surface_param_marks_the_surface_unclassified() {
    let n = |r: &str| {
        format!(
            "record Line {{ qty: u32 @range({r}) }}\nrecord Order {{ lines: List<Line> }}\nsurface api @public(A) {{ fn create(o: Order) -> u32 }}\n"
        )
    };
    let doc = classes_of("r3_nested", &n("1..=100"), &n("1..=10"));
    assert_class(&doc, "demo::Line", "strengthening");
    assert_class(&doc, "demo::api", "unclassified");
    let p = |r: &str| {
        format!("record Cfg {{ n: u32 @range({r}) }}\nsurface api @public(A) {{ param c: Cfg\nfn a(x: u32) -> u32 }}\n")
    };
    let doc = classes_of("r3_param", &p("1..=100"), &p("1..=10"));
    assert_class(&doc, "demo::api", "unclassified");
}

/// Nits: equal `@requires` term sets give no part, and a promise change is reported once.
#[test]
fn equal_requires_sets_are_no_change_and_a_promise_is_reported_once() {
    let s = |r: &str| format!("surface api @public(A) {{ fn a(x: u32) -> u32 {r} }}\n");
    let doc = classes_of("nit_req_order", &s("@requires(A && B)"), &s("@requires(B && A)"));
    assert_class(&doc, "demo::api", "neutral");
    let doc = classes_of("nit_promise", &s("@ordering(fifo)"), &s("@ordering(unordered)"));
    let why = change(&doc, "demo::api")["why"].as_str().unwrap().to_string();
    assert_eq!(why.matches("promises of `a`").count(), 1, "{why}");
    assert!(!why.contains("attributes of `a` changed"), "{why}");
}

/// L2: the two indirect subjects on their own. A machine follows the store its `for` target
/// names, and a store follows its tables: each is flagged by that code alone.
#[test]
fn a_machine_follows_its_store_and_a_store_follows_its_table() {
    let spec = |bind: &str, cols: &str, trans: &str| {
        format!(
            "package demo\nenum S {{ A, B, C }}\nstore db: postgres {{\n    frame orders {{ id: id, n: u32{cols} }}\n}}\nmachine S for db.orders.n {{\n{trans}\n}}\nbind demo = rust(\"code\") {{\n    {bind}\n}}\n"
        )
    };
    let run = |name: &str, bind: &str, file: &str, cols: (&str, &str), trans: (&str, &str)| {
        let a = [
            ("demo.assay", spec(bind, cols.0, trans.0)),
            ("code/db.sql", "1".to_string()),
            ("code/orders.rs", "1".to_string()),
        ];
        let mut b = [
            ("demo.assay", spec(bind, cols.1, trans.1)),
            ("code/db.sql", "1".to_string()),
            ("code/orders.rs", "1".to_string()),
        ];
        b.iter_mut().filter(|(p, _)| p.ends_with(file)).for_each(|(_, t)| *t = "2".to_string());
        let ar: Vec<(&str, &str)> = a.iter().map(|(p, t)| (*p, t.as_str())).collect();
        let br: Vec<(&str, &str)> = b.iter().map(|(p, t)| (*p, t.as_str())).collect();
        json(&fixture(name, &ar, &br), &["v1", "v2"]).0
    };
    // Only `db.sql` changes, `S` itself is unbound: the machine is flagged through its store.
    let doc = run("l2_machine", "db = file(\"db.sql\")", "db.sql", ("", ""), ("A -> B\nB -> C", "A -> B"));
    assert_eq!(change(&doc, "demo::S")["flagged"], true, "{doc}");
    // Only `orders.rs` changes: the store is flagged through its table.
    let doc = run("l2_store", "orders = file(\"orders.rs\")", "orders.rs", (", m: u32", ""), ("A -> B", "A -> B"));
    assert_eq!(change(&doc, "demo::db")["flagged"], true, "{doc}");
}
