//! Verdict records and the regression corpus (reference §12): explore runs add what they
//! find, every run replays it, and a record is written per entry.

use assay_runtime::gen::Int;
use assay_runtime::record::{self, Regression};
use assay_runtime::{check, ensure, Config, Status, Verdict};
use std::path::PathBuf;

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("assay-record-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// An entry that fails only at one value no generated case reaches.
fn needle(cfg: &Config) -> Verdict {
    check("needle", cfg, |case| {
        let x = case.input("x", &Int::new(0, 1_000_000))?;
        ensure(x != 424_242, || format!("x = {x}"))
    })
}

fn line(choices: &str, gen_version: u32) -> String {
    let r = Regression {
        package: "t".into(),
        entry: "needle".into(),
        binding: "rust".into(),
        gen_version,
        choices: choices.into(),
        run_seed: 9,
        message: "x = 424242".into(),
    };
    serde_json::to_string(&r).unwrap() + "\n"
}

#[test]
fn gate_replays_the_corpus_first() {
    let d = scratch("gate");
    let mut cfg = Config::gate("t", "needle", "rust");
    assert_eq!(needle(&cfg).status, Status::Holds, "the needle is out of the generators' reach");

    let corpus = d.join(record::CORPUS);
    std::fs::write(&corpus, line("424242", assay_runtime::GEN_VERSION)).unwrap();
    cfg.corpus = Some(corpus);
    let v = needle(&cfg);
    assert_eq!(v.status, Status::Violated, "{v}");
    assert_eq!(v.regressions, 1);
    let cx = v.counterexample.as_ref().unwrap();
    assert!(cx.from_corpus);
    assert_eq!(cx.message, "x = 424242");
    assert!(v.to_string().contains("1 from the regression corpus"), "{v}");
}

#[test]
fn lines_from_other_generators_are_skipped_and_counted() {
    let d = scratch("stale");
    let corpus = d.join(record::CORPUS);
    let other = format!("{}{}", line("424242", assay_runtime::GEN_VERSION + 1), line("424242", 0));
    std::fs::write(&corpus, other).unwrap();
    let mut cfg = Config::gate("t", "needle", "rust");
    cfg.corpus = Some(corpus);
    let v = needle(&cfg);
    assert_eq!(v.status, Status::Holds, "{v}");
    assert_eq!((v.regressions, v.stale_regressions), (0, 2));
    assert!(v.to_string().contains("2 regression cases skipped"), "{v}");
}

#[test]
fn other_entries_lines_are_ignored() {
    let d = scratch("other");
    let corpus = d.join(record::CORPUS);
    std::fs::write(&corpus, line("424242", assay_runtime::GEN_VERSION).replace("\"needle\"", "\"hay\"")).unwrap();
    let mut cfg = Config::gate("t", "needle", "rust");
    cfg.corpus = Some(corpus);
    let v = needle(&cfg);
    assert_eq!((v.status, v.regressions), (Status::Holds, 0), "{v}");
}

#[test]
fn explore_adds_what_it_finds_once_and_gate_then_fails() {
    let d = scratch("explore");
    let corpus = d.join(record::CORPUS);
    let big = |cfg: &Config| {
        check("big", cfg, |case| {
            let x = case.input("x", &Int::new(0, 1_000_000))?;
            ensure(x < 900_000, || format!("x = {x}"))
        })
    };
    let mut explore = Config::gate("t", "big", "rust");
    explore.explore = true;
    explore.corpus = Some(corpus.clone());
    let first = big(&explore);
    assert_eq!(first.status, Status::Violated);
    let lines = || std::fs::read_to_string(&corpus).unwrap().lines().count();
    assert_eq!(lines(), 1);
    let rs = record::load(&corpus, "t", "big", "rust");
    assert_eq!(rs[0].choices, first.counterexample.as_ref().unwrap().choices);
    assert_eq!(rs[0].gen_version, assay_runtime::GEN_VERSION);

    // Again: the corpus case fails first, and isn't added twice.
    let again = big(&explore);
    assert!(again.counterexample.as_ref().unwrap().from_corpus);
    assert_eq!(lines(), 1);

    // Gate mode never adds to the corpus, but replays it.
    let mut gate = Config::gate("t", "big", "rust");
    gate.corpus = Some(corpus.clone());
    let v = big(&gate);
    assert_eq!((v.status, v.regressions), (Status::Violated, 1));
    assert_eq!(lines(), 1);
}

#[test]
fn a_record_is_written_per_entry() {
    let d = scratch("records");
    let mut cfg = Config::gate("examples::t", "needle", "rust");
    cfg.records = Some(d.clone());
    let v = needle(&cfg);
    let text = std::fs::read_to_string(d.join("examples.t").join("needle.rust.json")).unwrap();
    let json: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(json["status"], "holds");
    assert_eq!(json["package"], "examples::t");
    assert_eq!(json["entry"], "needle");
    assert_eq!(json["binding"], "rust");
    assert_eq!(json["cases"], v.cases);
    assert_eq!(json["regressions"], 0);

    // Another binding for the same package & entry writes its own file.
    let mut py_cfg = Config::gate("examples::t", "needle", "python");
    py_cfg.records = Some(d.clone());
    let _ = needle(&py_cfg);
    assert!(d.join("examples.t").join("needle.rust.json").exists());
    assert!(d.join("examples.t").join("needle.python.json").exists());
}
