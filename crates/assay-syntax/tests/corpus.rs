//! Every example spec must parse without errors, and every reject case must fail.

use std::path::{Path, PathBuf};

fn assay_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            assay_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "assay") {
            out.push(p);
        }
    }
}

fn root() -> PathBuf {
    Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("run under cargo")).join("../..")
}

#[test]
fn examples_parse() {
    let mut files = Vec::new();
    assay_files(&root().join("examples"), &mut files);
    assert!(files.len() >= 5);
    for f in files {
        let src = std::fs::read_to_string(&f).unwrap();
        let p = assay_syntax::parse(&src);
        assert!(p.errors.is_empty(), "{}: {:?}", f.display(), p.errors);
    }
}

#[test]
fn rejects_fail() {
    let mut files = Vec::new();
    assay_files(&root().join("tests/corpus/reject"), &mut files);
    assert!(files.len() >= 21);
    for f in files {
        let src = std::fs::read_to_string(&f).unwrap();
        let p = assay_syntax::parse(&src);
        assert!(!p.errors.is_empty(), "{} parsed but must be rejected", f.display());
    }
}

fn first_entry(src: &str) -> assay_syntax::ast::Entry {
    use assay_syntax::ast::{ItemKind, Stmt};
    let p = assay_syntax::parse(src);
    assert!(p.errors.is_empty(), "{:?}", p.errors);
    for item in p.file.items {
        if let ItemKind::Laws(l) = item.kind {
            for s in l.stmts {
                if let Stmt::Entry(e) = s {
                    return e;
                }
            }
        }
    }
    panic!("no entry")
}

#[test]
fn qualifiers_follow_the_property() {
    use assay_syntax::ast::{ExprKind, Mod};
    let e = first_entry("package t\nlaws for a: A {\n    p: a.v > 0 given a.k = 1, a.j = 2 where a.v < 9 tol abs(1e-3) because \"r\"\n}\n");
    assert!(matches!(e.mods[..], [Mod::Given(ref g), Mod::Where(_)] if g.len() == 2), "{:?}", e.mods);
    assert!(e.tol.is_some() && e.because.is_some());
    assert!(matches!(e.body.kind, ExprKind::Compare(..)));
    // A `where` in brackets is a filter; one at the outer level of the body is the entry's.
    let e = first_entry("package t\nlaws for a: A {\n    p: count(a.xs where .v > 1) == 1 where a.v > 0\n}\n");
    assert!(matches!(e.mods[..], [Mod::Where(_)]));
    let e = first_entry("package t\nlaws for a: A {\n    p: for x in a.xs where x.v > 1: x.v > 0 where a.v > 0\n}\n");
    assert!(matches!(e.mods[..], [Mod::Where(_)]));
    assert!(matches!(e.body.kind, ExprKind::Forall { filter: Some(_), .. }));
    let e = first_entry("package t\nlaws for a: A {\n    p: (a.xs where .v > 1) == []\n}\n");
    assert!(e.mods.is_empty());
}

#[test]
fn old_and_misordered_qualifiers_say_what_to_write() {
    let p = assay_syntax::parse("package t\nlaws for a: A {\n    p given a.k = 1, a.j = 2: a.v > 0\n}\n");
    let e = &p.errors[0];
    assert_eq!(e.message, "an entry's `given` and `where` now follow its property");
    assert_eq!(e.hint.as_deref(), Some("write `p: a.v > 0 given a.k = 1, a.j = 2`"));
    let p = assay_syntax::parse("package t\nlaws for a: A {\n    p: a.v > 0 tol abs(1) where a.v < 9\n}\n");
    assert_eq!(p.errors[0].message, "`where` goes before `tol`");
    let p = assay_syntax::parse("package t\nlaws for a: A {\n    p: a.v > 0 where a.v < 9 where a.v > 1\n}\n");
    assert_eq!(p.errors[0].message, "`where` appears twice");
    let p = assay_syntax::parse("package t\nlaws for a: A {\n    p: a.v > 0 tol abs(1) under crash\n}\n");
    assert_eq!(p.errors[0].message, "`under` goes before `tol`");
}

#[test]
fn only_a_law_entry_runs_under_faults() {
    let e =
        first_entry("package t\nlaws for a: A {\n    p: a.v > 0 given a.k = 1 under faults(X), crash tol abs(1)\n}\n");
    assert!(e.tol.is_some());
    assert!(matches!(e.mods.last(), Some(assay_syntax::ast::Mod::Under(u)) if u.len() == 2), "{:?}", e.mods);
    let p = assay_syntax::parse("package t\ninvariants {\n    p: 1 > 0 under crash\n}\n");
    assert_eq!(p.errors[0].message, "only a law's entry runs `under` faults or a crash");
}
