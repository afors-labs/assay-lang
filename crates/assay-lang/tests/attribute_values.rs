//! N010: an attribute's argument that isn't one of its `values` in the vocabulary, for every
//! attribute that lists them (`@ordering`, `@concurrency`, `@delivery`, `@unimplemented`).

use std::path::Path;
use std::process::Command;

fn check(name: &str, spec: &str) -> (Option<i32>, String) {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("attribute-values").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("assay.toml"), "name = \"demo\"\nedition = \"0.1\"\n").unwrap();
    std::fs::write(dir.join("demo.assay"), format!("package demo\n\n{spec}\n")).unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_assay")).args(["check", "demo.assay"]).current_dir(&dir).output().unwrap();
    (o.status.code(), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
}

#[test]
fn a_value_the_vocabulary_does_not_list_is_an_error() {
    for (attr, listed) in [
        ("@ordering(bogus)", "`unordered`, `total`, `per_key`"),
        ("@concurrency(loud)", "`shared`, `exclusive`, `immutable`"),
        ("@delivery(sometimes)", "`at_most_once`"),
        ("@ordering(1)", "`total`"),
    ] {
        let (code, out) = check("bad", &format!("interface Events {attr} {{ fn go() }}"));
        assert_eq!(code, Some(1), "{attr}: {out}");
        assert!(out.contains("N010") && out.contains(listed), "{attr}: {out}");
    }
}

#[test]
fn listed_values_and_named_arguments_pass() {
    for attr in [
        "@delivery(at_least_once, send: go, receive: go) @ordering(per_key)",
        "@concurrency(shared)",
        "@concurrency(exclusive, linearizable: Model)",
        "@delivery(at_most_once, send: go, receive: go)",
    ] {
        let (code, out) = check("good", &format!("component Model {{}}\ninterface Events {attr} {{ fn go() }}"));
        assert_eq!(code, Some(0), "{attr}: {out}");
        assert!(!out.contains("N010"), "{attr}: {out}");
    }
}
