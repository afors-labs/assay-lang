//! The linter: each lint fires on what it describes and not on the fixed spec; `[lint]` and
//! `@allow` change what's reported.

use assay_check::diagnostics::Severity;
use assay_check::project::Manifest;
use assay_check::{Analysis, Project};
use std::path::PathBuf;

const HEAD: &str = "package t\n\n/// Boxes.\nrecord Box { w: f64, h: f64 }\n\n/// Areas.\ninterface Area {\n    fn area(b: Box) -> f64\n}\n";

fn project(toml: &str, files: &[(&str, &str)]) -> Project {
    let mut an = Analysis::new();
    an.set_files(files.iter().map(|(p, t)| (PathBuf::from(format!("/t/{p}")), t.to_string())));
    Project { root: None, manifest: Manifest::parse(toml).expect("manifest"), manifest_error: None, an }
}

/// (code, severity, the text the diagnostic points at) for one file of `HEAD` + `body`.
fn lints_with(toml: &str, body: &str) -> Vec<(&'static str, Severity, String)> {
    let text = format!("{HEAD}{body}");
    let p = project(toml, &[("a.assay", &text)]);
    let f = p.an.file_ids()[0];
    p.diagnostics(f).into_iter().map(|d| (d.code, d.severity, text[d.span.range()].to_string())).collect()
}

fn lints(body: &str) -> Vec<(&'static str, Severity, String)> {
    lints_with("", body)
}

fn codes(body: &str) -> Vec<&'static str> {
    lints(body).into_iter().map(|d| d.0).collect()
}

const LAWS: &str = "laws for a: Area, b: Box {\n    pos: a.area(b) >= 0.0\n}\n";

#[test]
fn a_clean_spec_has_no_lints() {
    assert_eq!(lints(LAWS), vec![]);
}

#[test]
fn allow_suppresses_only_its_lint_where_it_is() {
    let body = "laws for a: Area, b: Box {\n    exact: a.area(b) == b.w * b.h @allow(float_compare, because: \"whole numbers\")\n    loose: a.area(b) == b.h * b.w\n}\n";
    let got = lints(body);
    assert_eq!(got.iter().map(|d| (d.0, d.2.as_str())).collect::<Vec<_>>(), vec![("L001", "a.area(b) == b.h * b.w")]);
}

#[test]
fn an_unused_allow_is_a_lint_and_fix_removes_it() {
    let body =
        "laws for a: Area, b: Box {\n    pos: a.area(b) >= 0.0 @allow(float_compare, because: \"not needed\")\n}\n";
    let text = format!("{HEAD}{body}");
    let p = project("", &[("a.assay", &text)]);
    let ds = p.diagnostics(p.an.file_ids()[0]);
    assert_eq!(ds.len(), 1);
    assert_eq!(ds[0].code, "L015");
    let fix = &ds[0].fixes[0];
    assert!(fix.safe);
    let mut out = text.clone();
    for (s, t) in &fix.edits {
        out.replace_range(s.range(), t);
    }
    assert!(out.ends_with("    pos: a.area(b) >= 0.0\n}\n"), "{out}");
}

#[test]
fn allow_needs_a_known_lint_and_a_reason() {
    let got = lints("laws for a: Area, b: Box {\n    p: a.area(b) >= 0.0 @allow(float_compar, because: \"x\")\n    q: a.area(b) >= 0.0 @allow(float_compare)\n    r: a.area(b) == 1.0 @allow(L001, because: \"x\")\n}\n");
    let codes: Vec<(&str, &str)> = got.iter().map(|d| (d.0, d.2.as_str())).collect();
    assert!(codes.contains(&("N001", "float_compar")), "{codes:?}");
    assert!(codes.contains(&("R003", "@allow(float_compare)")), "{codes:?}");
    assert!(codes.contains(&("N001", "L001")), "{codes:?}");
}

#[test]
fn allow_covers_items_and_fields() {
    let body = "record Wide { n: u64 @allow(wide_integer, because: \"never above 2^40\") }\n";
    let on = "[lint]\nportability = \"warn\"\n";
    assert_eq!(lints_with(on, body), vec![]);
    assert_eq!(lints_with(on, "record Wide { n: u64 }\n").iter().map(|d| d.0).collect::<Vec<_>>(), vec!["L018"]);
}

#[test]
fn config_sets_levels_by_category_and_lint() {
    let body = "laws for a: Area, b: Box {\n    e: a.area(b) == b.w * b.h\n}\n";
    assert_eq!(lints_with("[lint]\nfloat_compare = \"deny\"\n", body)[0].1, Severity::Error);
    assert_eq!(lints_with("[lint]\nsuspicious = \"allow\"\n", body), vec![]);
    // The lint's own level wins over its category's.
    assert_eq!(
        lints_with("[lint]\nsuspicious = \"allow\"\n\"assay::float_compare\" = \"info\"\n", body)[0].1,
        Severity::Info
    );
    assert!(Manifest::parse("[lint]\nfloat_compar = \"deny\"\n").unwrap_err().contains("did you mean `float_compare`"));
    assert!(Manifest::parse("[lint]\nstyle = \"loud\"\n").is_err());
}

#[test]
fn self_compare() {
    let got = lints("laws for a: Area, b: Box {\n    s: b.w <= b.w\n    det: a.area(b) == a.area(b) tol exact\n}\n");
    assert_eq!(got.iter().map(|d| (d.0, d.2.as_str())).collect::<Vec<_>>(), vec![("L016", "b.w <= b.w")]);
}

#[test]
fn unused_binder() {
    assert_eq!(
        lints("laws for a: Area, b: Box, c: Box {\n    pos: a.area(b) >= 0.0\n}\n")
            .iter()
            .map(|d| (d.0, d.2.as_str()))
            .collect::<Vec<_>>(),
        vec![("L017", "c")]
    );
    // A field called `c` isn't a use of `c`.
    assert_eq!(
        lints("record D { c: f64 }\nlaws for d: D, c: Box {\n    pos: d.c >= 0.0\n}\n")
            .iter()
            .map(|d| (d.0, d.2.as_str()))
            .collect::<Vec<_>>(),
        vec![("L017", "c")]
    );
}

#[test]
fn examples_only() {
    let ex = "laws for a: Area, b: Box {\n    square: a.area(b) == 1.0 given b = Box(1.0, 1.0) tol exact\n    wide: a.area(b) == 2.0 given b = Box(2.0, 1.0) tol exact\n}\n";
    assert_eq!(lints(ex).iter().map(|d| (d.0, d.1)).collect::<Vec<_>>(), vec![("L019", Severity::Info)]);
    // One entry over generated boxes is enough.
    let mixed = ex.replace("}\n", "    pos: a.area(b) >= 0.0\n}\n");
    assert_eq!(codes(&mixed), Vec::<&str>::new());
}

#[test]
fn formulas_need_a_reference_and_a_seed() {
    let base = "/// Pricers.\ninterface P {\n    fn price(x: f64) -> f64\n}\n/// Exact.\ncomponent Exact {\n    provides P\n}\n/// Sampled.\ncomponent Sampled {\n    provides P\n    param paths: u32\n}\n";
    let got =
        lints(&format!("{base}formula Sampled.price {{\n    near: reference(Exact.price, stderr: 3, seeds: 8)\n}}\n"));
    assert_eq!(got.iter().map(|d| (d.0, d.2.as_str())).collect::<Vec<_>>(), vec![("L021", "stderr")]);
    let got = lints(&format!(
        "{base}formula Sampled.price {{\n    order: converges(paths, order: 0.5, over: [10, 100, 1000])\n}}\n"
    ));
    assert_eq!(got.iter().map(|d| (d.0, d.2.as_str())).collect::<Vec<_>>(), vec![("L022", "converges")]);
}

#[test]
fn naming() {
    let on = "";
    let got = lints_with(on, "record order_line { unitPrice: f64 }\nenum Perm { MANAGE_USERS, view_only }\n");
    let names: Vec<&str> = got.iter().filter(|d| d.0 == "L023").map(|d| d.2.as_str()).collect();
    assert_eq!(names, vec!["order_line", "unitPrice", "view_only"]);
}

#[test]
fn missing_docs_is_off_until_asked_for() {
    let body = "interface Bare {\n    fn f() -> f64\n}\n";
    assert_eq!(codes(body), Vec::<&str>::new());
    assert_eq!(
        lints_with("[lint]\nmissing_docs = \"warn\"\n", body).iter().map(|d| (d.0, d.2.as_str())).collect::<Vec<_>>(),
        vec![("L024", "Bare")]
    );
}

#[test]
fn every_lint_is_explained_and_named_uniquely() {
    let mut names = std::collections::HashSet::new();
    for l in assay_check::lints::LINTS {
        assert!(names.insert(l.name), "{} twice", l.name);
        assert!(!l.explain.is_empty() && !l.summary.is_empty());
        assert_eq!(assay_check::lints::find(&format!("assay::{}", l.name)).map(|x| x.code), Some(l.code));
    }
}

/// The operation's inputs are in scope in a formula's `reference` and `converges` entries, with
/// their fields checked, and nowhere else in the block.
#[test]
fn formula_entries_can_name_the_operations_inputs() {
    let spec = |entry: &str| {
        format!("/// Exact.\ncomponent Exact {{ provides Area }}\n/// Near.\ncomponent Near {{\n    provides Area\n    param steps: u32\n}}\nformula Near.area {{\n    {entry}\n}}\n")
    };
    assert_eq!(lints(&spec("near: reference(Exact.area, at: { steps: 9 }) where b.w >= 0.5 tol abs(0.1)")), vec![]);
    assert_eq!(
        codes(&spec("near: reference(Exact.area, at: { steps: 9 }) where b.width >= 0.5 tol abs(0.1)")),
        vec!["N001"]
    );
    assert!(codes(&spec("one: area(Box(1.0, 1.0)) == 1.0 where b.w >= 0.5 tol abs(0.1)")).contains(&"N001"));
}

/// `@unimplemented` is read by its own function, not the vocabulary's list: every level the
/// vocabulary lists must be one it reads, or N010 would reject a value the editor completes.
#[test]
fn every_unimplemented_level_the_vocabulary_lists_is_accepted() {
    let attr = assay_check::vocab::vocab().attribute.iter().find(|a| a.name == "unimplemented").unwrap();
    assert!(!attr.values.is_empty());
    for v in &attr.values {
        let got = lints(&format!("\n@unimplemented({v})\ncomponent X {{}}\n"));
        assert!(!got.iter().any(|d| d.0 == "N010"), "{v}: {got:?}");
    }
}

#[test]
fn a_table_has_one_key() {
    let two = lints("\nstore db: postgres {\n    frame t { a: id @key, b: id @key, c: i64 }\n}\n");
    assert_eq!(two, vec![("N011", Severity::Error, "b".to_string())]);
    let one = lints("\nstore db: postgres {\n    frame t { a: id @key, c: i64 }\n}\n");
    assert_eq!(one, vec![]);
}
