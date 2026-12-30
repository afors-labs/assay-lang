//! `module("crate")` is the crate root's own items, not its submodules'.

use assay_check::binding::binding_for;
use assay_check::Analysis;
use assay_facts::coverage::{coverage, Coverage, Status as Cov};
use assay_facts::rules::{read, Status, Verdict};
use assay_facts::*;
use std::path::PathBuf;

const SPEC: &str = r#"package app

component Root {}
component Net {}

rules {
    root_only_net: only_effect(Root, net)
    net_not_root: never_uses(Net, Root)
    net_excepted: never_uses(Net, Root) except { Root } because "root"
}

bind app = rust("x") {
    Root = module("crate")
    Net = module("crate::net")
}
"#;

fn at(line: u32) -> Loc {
    Loc { file: "src/lib.rs".into(), line, col: 1 }
}

fn func(name: &str, module: &str) -> Function {
    Function {
        id: format!("{module}/{name}"),
        name: name.into(),
        module: module.into(),
        owner: None,
        owner_id: None,
        implements: None,
        is_async: false,
        visibility: Visibility::Public,
        at: at(1),
        refs: Vec::new(),
        uses: Vec::new(),
        scopes: Vec::new(),
    }
}

/// A root function that is pure, and a `net` module that uses the network and calls nothing at
/// the root.
fn facts(net_calls_root: bool) -> Facts {
    let top = func("top", "");
    let mut call = func("call", "net");
    call.at = at(10);
    call.uses.push(Use { effect: "net".into(), via: "std::net::TcpStream::connect".into(), at: at(11) });
    if net_calls_root {
        call.refs.push(Ref { to: top.id.clone(), at: at(12) });
    }
    let item = |name: &str, module: &str| CodeItem {
        id: format!("{module}/{name}#"),
        name: name.into(),
        module: module.into(),
        kind: CodeKind::Type,
        at: at(2),
        visibility: Visibility::Public,
    };
    Facts {
        language: "rust".into(),
        package: "app".into(),
        items: vec![item("Top", ""), item("Wire", "net")],
        functions: vec![top, call],
        notes: Vec::new(),
        unread_modules: Vec::new(),
    }
}

fn analysis() -> (Analysis, assay_check::FileId) {
    let mut an = Analysis::new();
    an.set_files([(PathBuf::from("/t/app.assay"), SPEC.to_string())]);
    let f = an.file_id(std::path::Path::new("/t/app.assay")).unwrap();
    (an, f)
}

fn verdicts(net_calls_root: bool) -> Vec<Verdict> {
    let (an, f) = analysis();
    let binding = binding_for(&an, "app", "rust");
    read(&an, &[f], binding.as_ref()).check(Ok(&facts(net_calls_root)))
}

fn covered() -> Coverage {
    let (an, f) = analysis();
    let binding = binding_for(&an, "app", "rust");
    coverage(&[&read(&an, &[f], binding.as_ref())], &facts(false))
}

fn get<'a>(vs: &'a [Verdict], name: &str) -> &'a Verdict {
    vs.iter().find(|v| v.name == name).unwrap()
}

#[test]
fn the_root_does_not_cover_its_submodules() {
    let c = covered();
    let part = |n: &str| c.parts.iter().find(|p| p.name == n).unwrap();
    assert_eq!((part("top").status, part("top").by.as_str()), (Cov::Covered, "Root"));
    assert_eq!((part("Top").status, part("Top").by.as_str()), (Cov::Covered, "Root"));
    // `net` is Net's, not the root's.
    assert_eq!((part("call").status, part("call").by.as_str()), (Cov::Covered, "Net"));
    assert_eq!((part("Wire").status, part("Wire").by.as_str()), (Cov::Covered, "Net"));
}

#[test]
fn with_only_the_root_bound_the_submodules_are_not_covered() {
    let mut an = Analysis::new();
    let spec = SPEC.replace("    Net = module(\"crate::net\")\n", "");
    an.set_files([(PathBuf::from("/t/app.assay"), spec)]);
    let f = an.file_id(std::path::Path::new("/t/app.assay")).unwrap();
    let c = coverage(&[&read(&an, &[f], binding_for(&an, "app", "rust").as_ref())], &facts(false));
    let part = |n: &str| c.parts.iter().find(|p| p.name == n).unwrap();
    assert_eq!(part("top").status, Cov::Covered);
    assert_eq!(part("call").status, Cov::NotCovered);
    assert_eq!(part("Wire").status, Cov::NotCovered);
}

#[test]
fn except_on_the_root_does_not_except_a_submodule() {
    let vs = verdicts(true);
    // `net::call` refers to the root, and `except { Root }` is the root's own code, not net's.
    for n in ["net_not_root", "net_excepted"] {
        let v = get(&vs, n);
        assert_eq!(v.status, Status::Violated, "{n}: {v:?}");
        assert_eq!(v.sites.iter().map(|s| (s.at.line, s.excepted)).collect::<Vec<_>>(), vec![(12, false)], "{n}");
    }
}

#[test]
fn only_effect_on_the_root_flags_a_submodules_use() {
    let vs = verdicts(false);
    let v = get(&vs, "root_only_net");
    assert_eq!(v.status, Status::Violated, "{v:?}");
    assert_eq!(v.sites.iter().map(|s| s.at.line).collect::<Vec<_>>(), vec![11]);
}

#[test]
fn a_submodule_that_never_calls_the_root_does_not_use_it() {
    let vs = verdicts(false);
    assert_eq!(get(&vs, "net_not_root").status, Status::Holds);
}
