//! `--format json|sarif` on every command that reports findings: a golden SARIF per command, the
//! required SARIF 2.1.0 properties, relative paths only, and exit codes that `--format` never
//! changes. Each test plants a small project under the target dir's temp folder (never in the
//! source tree) and runs the real binary. `rules`, `coverage` and `test` need rust-analyzer and
//! cargo, as they do for people. Set `ASSAY_UPDATE_GOLDEN=1` to rewrite the golden files.

#[path = "support/sarif_check.rs"]
mod sarif_check;

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const SPEC: &str = r#"package demo

component Shop {}
component Api {}
component Later {}
interface Pricer {
    fn price(n: u32) -> u32
}
component Meter {
    provides Pricer
}

laws for p: Pricer, n: u32 @range(0..=100) {
    never_below: p.price(n) >= n
    never_free: p.price(n) == 0
}

rules {
    api_not_shop: never_uses(Api, Shop)
    moved: never_uses(Api, Shop) except { Api::handle } because "being moved"
}

bind demo = rust("code") {}
"#;

const LIB: &str = r#"pub struct Shop;
impl Shop {
    pub fn open(&self) {}
}
pub struct Api;
impl Api {
    pub fn handle(&self, s: &Shop) {
        s.open()
    }
    pub fn other(&self, s: &Shop) {
        s.open()
    }
}
pub struct Stray;
pub trait Pricer {
    fn price(&self, n: u32) -> u32;
}
#[derive(Debug, Default)]
pub struct Meter;
impl Pricer for Meter {
    fn price(&self, n: u32) -> u32 {
        n + 1
    }
}
"#;

/// A fresh project: `assay.toml`, `demo.assay` and a crate in `code/`.
fn plant(name: &str, spec: &str, lib: &str) -> PathBuf {
    let tmp = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let dir = tmp.join("sarif").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("code/src")).unwrap();
    std::fs::write(dir.join("assay.toml"), "name = \"demo\"\nedition = \"0.1\"\n").unwrap();
    std::fs::write(dir.join("demo.assay"), spec).unwrap();
    let runtime = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("run under cargo")).join("../assay-runtime");
    std::fs::write(
        dir.join("code/Cargo.toml"),
        format!(
            "[package]\nname = \"demo\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n\
             [dev-dependencies]\nassay-runtime = {{ path = {:?} }}\n",
            runtime.canonicalize().unwrap().display().to_string()
        ),
    )
    .unwrap();
    std::fs::write(dir.join("code/src/lib.rs"), lib).unwrap();
    dir
}

fn assay(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_assay"))
        .args(args)
        .current_dir(dir)
        .env("CARGO_TARGET_DIR", Path::new(env!("CARGO_TARGET_TMPDIR")).join("sarif-target"))
        .output()
        .unwrap()
}

/// The command's stdout as JSON.
fn json_of(o: &Output) -> Value {
    serde_json::from_slice(&o.stdout).unwrap_or_else(|e| {
        panic!("{e}: not JSON:\n{}\n{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
    })
}

/// Compares `doc` with `tests/golden/<name>.sarif.json`.
fn golden(name: &str, doc: &Value) {
    let path = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("run under cargo"))
        .join("tests/golden")
        .join(format!("{name}.sarif.json"));
    let text = serde_json::to_string_pretty(doc).unwrap() + "\n";
    if std::env::var_os("ASSAY_UPDATE_GOLDEN").is_some() {
        std::fs::write(&path, &text).unwrap();
    }
    let want = std::fs::read_to_string(&path).unwrap_or_else(|_| panic!("no golden {}", path.display()));
    assert_eq!(text, want, "{name} differs from {}; rerun with ASSAY_UPDATE_GOLDEN=1 if it should", path.display());
}

/// The SARIF of `args`, validated, with no absolute path anywhere in it.
fn sarif(dir: &Path, args: &[&str]) -> (Value, Option<i32>) {
    let o = assay(dir, args);
    let doc = json_of(&o);
    assert_eq!(sarif_check::sarif_problems(&doc), Vec::<String>::new(), "{doc}");
    let text = String::from_utf8_lossy(&o.stdout).to_string();
    for bad in [dir.to_str().unwrap(), env!("CARGO_TARGET_TMPDIR"), "/home/", "/tmp"] {
        assert!(!text.contains(bad), "`{bad}` is in the SARIF:\n{text}");
    }
    (doc, o.status.code())
}

/// The exit code with each format must be the text one.
fn same_exit(dir: &Path, args: &[&str]) {
    let code = |f: &str| {
        let mut a: Vec<&str> = args.to_vec();
        a.extend(["--format", f]);
        assay(dir, &a).status.code()
    };
    let text = code("text");
    assert_eq!(code("json"), text, "{args:?} --format json");
    assert_eq!(code("sarif"), text, "{args:?} --format sarif");
}

fn results(doc: &Value) -> &Vec<Value> {
    doc["runs"][0]["results"].as_array().unwrap()
}

fn codes(doc: &Value) -> Vec<&str> {
    results(doc).iter().map(|r| r["ruleId"].as_str().unwrap()).collect()
}

#[test]
fn check_sarif_has_a_rule_and_a_location_for_each_finding() {
    let dir = plant("check", "package demo\n\ninterface Pricer {\n    fn price(n: Nope) -> u32\n}\n", LIB);
    let (doc, code) = sarif(&dir, &["check", "--format", "sarif", "demo.assay"]);
    assert_eq!(code, Some(1));
    assert_eq!(codes(&doc), ["N001"]);
    assert_eq!(doc["runs"][0]["tool"]["driver"]["name"], "assay");
    assert_eq!(doc["runs"][0]["tool"]["driver"]["rules"][0]["id"], "N001");
    golden("check", &doc);
    // The JSON is still the bare array it was.
    let o = assay(&dir, &["check", "--format", "json", "demo.assay"]);
    let j = json_of(&o);
    assert_eq!(j[0]["code"], "N001");
    assert_eq!(j[0]["file"], "demo.assay");
    assert!(j.as_array().is_some());
    same_exit(&dir, &["check", "demo.assay"]);
}

#[test]
fn conform_sarif_puts_what_is_planned_at_the_spec() {
    let dir = plant("conform", SPEC, LIB);
    let (doc, code) = sarif(&dir, &["conform", "--format", "sarif", "demo.assay"]);
    assert_eq!(code, Some(0));
    assert_eq!(codes(&doc), ["C001"]);
    assert_eq!(results(&doc)[0]["level"], "note");
    assert_eq!(results(&doc)[0]["locations"][0]["physicalLocation"]["artifactLocation"]["uri"], "demo.assay");
    assert_eq!(
        results(&doc)[0]["relatedLocations"][0]["physicalLocation"]["artifactLocation"]["uri"],
        "code/Cargo.toml"
    );
    golden("conform", &doc);
    let j = json_of(&assay(&dir, &["conform", "--format", "json", "demo.assay"]));
    assert_eq!(j["projects"][0]["planned"], 1);
    assert_eq!(j["findings"].as_array().unwrap().len(), 1);
    same_exit(&dir, &["conform", "demo.assay"]);
}

#[test]
fn conform_json_and_sarif_mark_a_difference_as_an_error() {
    let dir = plant(
        "conform-differs",
        SPEC,
        &LIB.replace("n: u32) -> u32", "n: u32) -> u64").replace("n + 1", "u64::from(n) + 1"),
    );
    let o = assay(&dir, &["conform", "--format", "sarif", "demo.assay"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(codes(&json_of(&o)).contains(&"C004"));
    same_exit(&dir, &["conform", "demo.assay"]);
}

#[test]
fn rules_sarif_locates_each_site_in_the_code_and_suppresses_excepted_ones() {
    let dir = plant("rules", SPEC, LIB);
    let (doc, code) = sarif(&dir, &["rules", "--format", "sarif", "demo.assay"]);
    assert_eq!(code, Some(1));
    let rs = results(&doc);
    assert!(rs.iter().all(|r| r["ruleId"] == "V001" || r["ruleId"] == "C001"));
    let suppressed: Vec<&Value> = rs.iter().filter(|r| r.get("suppressions").is_some()).collect();
    // `moved` excepts `Api::handle`: its two sites there.
    assert_eq!(suppressed.len(), 2);
    assert_eq!(suppressed[0]["suppressions"][0]["kind"], "inSource");
    let at = &suppressed[0]["locations"][0]["physicalLocation"];
    assert_eq!(at["artifactLocation"]["uri"], "code/src/lib.rs");
    assert_eq!(at["region"]["startLine"], 7);
    assert_eq!(suppressed[0]["relatedLocations"][0]["physicalLocation"]["artifactLocation"]["uri"], "demo.assay");
    golden("rules", &doc);
    let j = json_of(&assay(&dir, &["rules", "--format", "json", "demo.assay"]));
    assert_eq!(j["verdicts"][0]["name"], "api_not_shop");
    assert_eq!(j["verdicts"][0]["status"], "violated");
    assert_eq!(j["findings"][0]["excepted"], Value::Null);
    same_exit(&dir, &["rules", "demo.assay"]);
}

#[test]
fn coverage_sarif_has_the_uncovered_code_and_keeps_the_json_fields() {
    let dir = plant("coverage", SPEC, LIB);
    let (doc, code) = sarif(&dir, &["coverage", "--format", "sarif", "demo.assay"]);
    assert_eq!(code, Some(0));
    assert!(codes(&doc).contains(&"K001") && codes(&doc).contains(&"C001"));
    let stray = results(&doc).iter().find(|r| r["message"]["text"].as_str().unwrap().contains("Stray")).unwrap();
    assert_eq!(stray["level"], "warning");
    assert_eq!(stray["locations"][0]["physicalLocation"]["artifactLocation"]["uri"], "code/src/lib.rs");
    golden("coverage", &doc);
    let j = json_of(&assay(&dir, &["coverage", "--format", "json", "demo.assay"]));
    for key in ["parts", "missing", "public", "findings"] {
        assert!(j.get(key).is_some(), "no `{key}` in {j}");
    }
    // Below `--min` it still exits 1 whatever the format, and the SARIF is still on stdout.
    same_exit(&dir, &["coverage", "--min", "100", "demo.assay"]);
    assert_eq!(assay(&dir, &["coverage", "--min", "100", "--format", "sarif", "demo.assay"]).status.code(), Some(1));
}

#[test]
fn test_sarif_has_what_failed_when_run() {
    let dir = plant("test", SPEC, LIB);
    let args = ["test", "--cases", "8", "--seed", "1", "demo.assay"];
    let mut a = args.to_vec();
    a.extend(["--format", "sarif"]);
    let (doc, code) = sarif(&dir, &a);
    assert_eq!(code, Some(1));
    let c = codes(&doc);
    assert!(c.contains(&"V002") && c.contains(&"V001"), "{c:?}");
    // `never_below` holds: no finding.
    assert!(!results(&doc).iter().any(|r| r["message"]["text"].as_str().unwrap().contains("never_below")));
    // The sarif run was the first: it wrote counterexamples to the corpus and says so.
    assert!(doc["runs"][0]["properties"]["corpus_added"].as_u64().unwrap() >= 1, "sarif run properties");
    golden("test", &doc);
    let mut a = args.to_vec();
    a.extend(["--format", "json"]);
    let j = json_of(&assay(&dir, &a));
    let names: Vec<&str> = j["results"].as_array().unwrap().iter().map(|r| r["name"].as_str().unwrap()).collect();
    assert!(names.contains(&"never_below") && names.contains(&"never_free"));
    // Same exit code for each format, and for text.
    let text = assay(&dir, &args).status.code();
    assert_eq!(text, Some(1));
}

#[test]
fn test_json_says_when_it_added_counterexamples_to_the_corpus() {
    let dir = plant("test_corpus", SPEC, LIB);
    let args = ["test", "--cases", "8", "--seed", "1", "demo.assay", "--format", "json"];
    let first = assay(&dir, &args);
    let j = json_of(&first);
    assert!(j["corpus_added"].as_u64().unwrap() >= 1, "{j}");
    // The notice the text format prints is kept on stderr, so a CI log still says to commit it.
    assert!(String::from_utf8_lossy(&first.stderr).contains("commit it"), "{}", String::from_utf8_lossy(&first.stderr));
    // A second run replays the corpus and finds nothing new.
    let again = json_of(&assay(&dir, &args));
    assert_eq!(again["corpus_added"], 0);
}

#[test]
fn a_bad_format_is_a_usage_error_for_every_command() {
    let dir = plant("bad-format", SPEC, LIB);
    for cmd in ["check", "conform", "rules", "coverage", "test"] {
        let o = assay(&dir, &[cmd, "--format", "xml", "demo.assay"]);
        assert_eq!(o.status.code(), Some(2), "{cmd}");
        assert!(String::from_utf8_lossy(&o.stderr).contains("--format takes text, json or sarif"), "{cmd}");
        let o = assay(&dir, &[cmd, "--format"]);
        assert_eq!(o.status.code(), Some(2), "{cmd} with no value");
    }
}
