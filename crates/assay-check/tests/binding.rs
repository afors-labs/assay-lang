//! `bind` blocks: the package exists, entries name what it (or a package under it) declares,
//! and each entry's kind suits what it names.

use assay_check::binding::{binding_for, declared_kind};
use assay_check::project::Manifest;
use assay_check::{Analysis, Project};
use std::path::PathBuf;

const SPEC: &str = "package t\n\nrecord Box { w: f64 }\ninterface Area { fn area(b: Box) -> f64 }\ncomponent Square { provides Area }\nsketch \"s\" {\n    fn helper(b: Box) -> f64\n}\n";
const SUB: &str = "package t::sub\n\ninterface Deep { fn go() -> f64 }\n";

fn project(files: &[(&str, &str)]) -> Project {
    let mut an = Analysis::new();
    an.set_files(files.iter().map(|(p, t)| (PathBuf::from(format!("/t/{p}")), t.to_string())));
    Project { root: None, manifest: Manifest::parse("").expect("manifest"), manifest_error: None, an }
}

/// (code, the text the diagnostic points at) for the bind file.
fn check(bind: &str) -> Vec<(&'static str, String)> {
    let p = project(&[("a.assay", SPEC), ("sub/b.assay", SUB), ("bind.assay", bind)]);
    let f = p.an.file_id(std::path::Path::new("/t/bind.assay")).unwrap();
    p.diagnostics(f).into_iter().map(|d| (d.code, bind[d.span.range()].to_string())).collect()
}

#[test]
fn a_good_binding_is_clean() {
    let b = "package t\nbind t = rust(\"crates/t\") {\n    Area = trait(\"t::Area\")\n    Box = type(\"t::geo::Box\")\n    Square = type(\"t::Square\")\n    helper = function(\"t::helper\")\n    Deep = trait(\"t::sub::Deep\")\n}\n";
    assert_eq!(check(b), vec![]);
}

#[test]
fn an_undeclared_name_is_an_error_with_a_suggestion() {
    let d = check("package t\nbind t = rust(\"x\") {\n    Aera = trait(\"t::Area\")\n}\n");
    assert_eq!(d, vec![("N001", "Aera".to_string())]);
    let p = project(&[
        ("a.assay", SPEC),
        ("bind.assay", "package t\nbind t = rust(\"x\") {\n    Aera = trait(\"t::Area\")\n}\n"),
    ]);
    let f = p.an.file_id(std::path::Path::new("/t/bind.assay")).unwrap();
    assert!(p.diagnostics(f)[0].message.contains("did you mean `Area`"));
}

#[test]
fn the_kind_must_suit_the_item() {
    let d =
        check("package t\nbind t = rust(\"x\") {\n    Box = trait(\"t::Box\")\n    Area = function(\"t::area\")\n}\n");
    assert_eq!(d, vec![("C003", "trait".to_string()), ("C003", "function".to_string())]);
}

#[test]
fn unknown_languages_and_kinds_and_bad_arguments() {
    assert_eq!(
        check("package t\nbind t = rsut(\"x\") {\n    Area = trait(\"t::Area\")\n}\n"),
        vec![("C003", "rsut".to_string())]
    );
    assert_eq!(
        check("package t\nbind t = rust(\"x\") {\n    Area = trayt(\"t::Area\")\n}\n"),
        vec![("C003", "trayt".to_string())]
    );
    assert_eq!(check("package t\nbind t = rust(\"x\") {\n    Area = trait\n}\n"), vec![("C003", "trait".to_string())]);
    assert_eq!(check("package t\nbind t = rust(\"x\") {\n    Area = trait(1)\n}\n"), vec![("C003", "1".to_string())]);
}

#[test]
fn a_name_bound_twice_and_a_missing_package() {
    assert_eq!(
        check("package t\nbind t = rust(\"x\") {\n    Area = trait(\"a\")\n    Area = trait(\"b\")\n}\n"),
        vec![("N002", "Area".to_string())]
    );
    assert_eq!(
        check("package t\nbind q = rust(\"x\") {\n    Area = trait(\"a\")\n}\n"),
        vec![("N001", "q".to_string())]
    );
}

#[test]
fn python_pattern_and_argumentless_kinds() {
    let spec = "package s\n\nstore db: postgres { frame Order { total: decimal } }\ncomponent checkout {}\n";
    let p = project(&[("a.assay", spec), ("bind.assay", "package s\nbind s = python(\"src\") {\n    components = django_app(\"src/{name}\")\n    db = django_models\n}\n")]);
    let f = p.an.file_id(std::path::Path::new("/t/bind.assay")).unwrap();
    assert!(p.diagnostics(f).is_empty(), "{:?}", p.diagnostics(f));
    let bad = "package s\nbind s = python(\"src\") {\n    components = django_app(\"src\")\n    db = django_models(\"x\")\n}\n";
    let p = project(&[("a.assay", spec), ("bind.assay", bad)]);
    let f = p.an.file_id(std::path::Path::new("/t/bind.assay")).unwrap();
    assert_eq!(p.diagnostics(f).iter().map(|d| d.code).collect::<Vec<_>>(), vec!["C003", "C003"]);
}

#[test]
fn the_nearest_binding_covers_a_package() {
    let p = project(&[
        ("a.assay", SPEC),
        ("sub/b.assay", SUB),
        ("bind.assay", "package t\nbind t = rust(\"crates/t\") {\n    Deep = trait(\"t::sub::Deep\")\n}\n"),
    ]);
    let b = binding_for(&p.an, "t::sub", "rust").expect("t's binding covers t::sub");
    assert_eq!(b.root, "crates/t");
    assert_eq!(b.entry("Deep").and_then(|e| e.arg.as_deref()), Some("t::sub::Deep"));
    assert!(binding_for(&p.an, "t", "python").is_none());
    assert_eq!(declared_kind(&p.an, "t", "helper"), Ok(Some("fn")));
    assert_eq!(declared_kind(&p.an, "t", "Deep"), Ok(Some("interface")));
}

#[test]
fn a_module_bound_component_cannot_provide_an_interface() {
    // `Square` provides `Area`: a type can, a module can't.
    let d = check("package t\nbind t = rust(\"x\") {\n    Square = module(\"crate::square\")\n}\n");
    assert_eq!(d, vec![("C003", "module".to_string())]);
    // Bound to a type it is fine, and so is a module-bound component that provides nothing.
    assert_eq!(check("package t\nbind t = rust(\"x\") {\n    Square = type(\"t::Square\")\n}\n"), vec![]);
}
