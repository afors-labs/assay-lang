//! Conformance probes: the stubs conform to their own spec, and compiler errors are read back
//! as planned, differs or more.

use assay_bind_rust::conform::{classify, shim, shim_without, CompileError, Finding, ProbeKind, Status};
use assay_bind_rust::{stubs, Options};
use assay_check::Analysis;
use std::path::{Path, PathBuf};

mod common;

fn root() -> PathBuf {
    PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("run under cargo")).join("../..")
}

fn all(name: &str, src: &str) -> assay_ir::Module {
    let mut an = Analysis::new();
    let f = an.set_file(PathBuf::from(format!("/examples/{name}")), src.to_string());
    assay_ir::lower_all(&an, &[f])
}

fn example(rel: &str) -> assay_ir::Module {
    let src = std::fs::read_to_string(root().join(rel)).unwrap();
    all(&Path::new(rel).file_name().unwrap().to_string_lossy(), &src)
}

/// For every example, what `--stubs` writes conforms: the shim compiles against it with no
/// error, so the two halves of the mapping agree.
#[test]
fn stubs_conform_to_their_spec() {
    let target = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("emit-check");
    for (name, rel) in [
        ("pricing", "examples/pricing/options.assay"),
        ("shop", "examples/shop/checkout.assay"),
        ("sketch", "examples/sketch/categorise.assay"),
        ("concurrency", "examples/concurrency/inventory.assay"),
    ] {
        let m = example(rel);
        let dir = target.join(format!("conform-{name}"));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        let runtime = root().join("crates/assay-runtime");
        std::fs::write(
            dir.join("Cargo.toml"),
            format!(
                "[package]\nname = \"{name}\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[dependencies]\nassay-runtime = {{ path = {:?} }}\n\n[workspace]\n",
                runtime.display().to_string()
            ),
        )
        .unwrap();
        let lib = format!(
            "#![allow(unused_variables, dead_code, async_fn_in_trait)]\n{}\nmod probes;\n",
            stubs(&m, &Options::new(name))
        );
        std::fs::write(dir.join("src/lib.rs"), lib).unwrap();
        std::fs::write(dir.join("src/probes.rs"), shim(&m, &Options::new("crate")).code).unwrap();
        common::lock_like_workspace(&dir);
        let out = std::process::Command::new(env!("CARGO"))
            .args(["check", "--offline", "--quiet", "--manifest-path"])
            .arg(dir.join("Cargo.toml"))
            .env("CARGO_TARGET_DIR", target.join("shared"))
            .output()
            .expect("cargo runs");
        assert!(out.status.success(), "{name}: {}", String::from_utf8_lossy(&out.stderr));
    }
}

const SPEC: &str = "package t\n\nrecord Box { w: f64, h: f64 }\nenum Shape { Square, Round(f64) }\ninterface Area { fn area(b: Box) -> f64 }\ncomponent Unit { provides Area\n    param scale: f64 }\n";

fn probe_line(s: &assay_bind_rust::conform::Shim, kind: ProbeKind, member: Option<&str>) -> usize {
    s.probes.iter().find(|p| p.kind == kind && p.member.as_deref() == member).map(|p| p.lines.0).expect("a probe")
}

fn err(code: &str, message: &str, line: usize) -> CompileError {
    CompileError { code: Some(code.into()), message: message.into(), line, label: None, notes: Vec::new() }
}

#[test]
fn every_declared_thing_gets_a_probe() {
    let s = shim(&all("t.assay", SPEC), &Options::new("t"));
    let kinds: Vec<(ProbeKind, Option<&str>)> = s.probes.iter().map(|p| (p.kind, p.member.as_deref())).collect();
    for want in [
        (ProbeKind::Field, Some("w")),
        (ProbeKind::Build, None),
        (ProbeKind::Variant, Some("Round")),
        (ProbeKind::Exhaustive, None),
        (ProbeKind::Op, Some("area")),
        (ProbeKind::Provides, Some("t::Area")),
    ] {
        assert!(kinds.contains(&want), "{want:?} in {kinds:?}");
    }
    assert!(s.code.contains("fn p"), "{}", s.code);
    assert!(s.code.contains("s.area(a0)"), "the tests' call: {}", s.code);
    assert!(s.code.contains("Unit { scale }"), "built from its parameters: {}", s.code);
}

#[test]
fn missing_is_planned_and_a_missing_item_hides_its_members() {
    let s = shim(&all("t.assay", SPEC), &Options::new("t"));
    let f = classify(
        &s,
        &[
            err("E0412", "cannot find type `Box` in this scope", probe_line(&s, ProbeKind::Exists, None)),
            err("E0609", "no field `w` on type `&Box`", probe_line(&s, ProbeKind::Field, Some("w"))),
            err("E0599", "no method named `area` found", probe_line(&s, ProbeKind::Op, Some("area"))),
        ],
    );
    assert_eq!(
        f,
        vec![
            Finding {
                item: "t::Box".into(),
                member: None,
                status: Status::Planned,
                message: "`Box` isn't in the code yet".into()
            },
            Finding {
                item: "t::Area".into(),
                member: Some("area".into()),
                status: Status::Planned,
                message: "`Area` has no operation `area` yet".into()
            },
        ]
    );
}

#[test]
fn a_different_shape_differs_and_extra_variants_are_more() {
    let s = shim(&all("t.assay", SPEC), &Options::new("t"));
    let mut wrong = err("E0308", "mismatched types", probe_line(&s, ProbeKind::Field, Some("h")));
    wrong.label = Some("expected `&f64`, found `&String`".into());
    let f = classify(
        &s,
        &[
            wrong,
            err(
                "E0004",
                "non-exhaustive patterns: `&t::Shape::Star` not covered",
                probe_line(&s, ProbeKind::Exhaustive, None),
            ),
            err(
                "E0063",
                "missing field `cache` in initializer of `t::Unit`",
                s.probes.iter().find(|p| p.kind == ProbeKind::Build && p.item == "t::Unit").unwrap().lines.0,
            ),
        ],
    );
    assert_eq!(f.len(), 3, "{f:?}");
    assert_eq!(f[0].message, "`Box.h` is `String` in the code; the spec says `f64`");
    assert_eq!(f[1].status, Status::More);
    assert_eq!(f[2].status, Status::Differs);
    assert!(f[2].message.contains("can't build one"));
}

#[test]
fn a_second_pass_leaves_out_what_is_missing() {
    let m = all("t.assay", SPEC);
    let s = shim_without(&m, &Options::new("t"), &["t::Box".to_string()]);
    assert!(!s.probes.iter().any(|p| p.item == "t::Box"));
    // The operation takes a Box, so its probe goes too; the component's don't.
    assert!(!s.probes.iter().any(|p| p.member.as_deref() == Some("area")));
    assert!(s.probes.iter().any(|p| p.item == "t::Unit"));
}

#[test]
fn bound_paths_are_probed_on_their_own_lines() {
    let mut o = Options::new("t");
    o.paths = vec![("Box".into(), "crate::geo::Rect".into())];
    let s = shim(&all("t.assay", SPEC), &o);
    assert!(s.code.contains("use t::geo::Rect as Box;\n"), "{}", s.code);
    let l = probe_line(&s, ProbeKind::Import, None);
    let f = classify(&s, &[err("E0432", "unresolved import `t::geo::Rect`", l)]);
    assert_eq!(f[0].item, "t::Box");
    assert!(f[0].message.contains("binding's path doesn't resolve"), "{}", f[0].message);
}

/// `linearizable: M` asks more of the components providing the interface: `Send + Sync` and
/// synchronous operations for each, `Default` for the model (which runs on one thread, so
/// needs no `Send` or `Sync`).
#[test]
fn a_linearizable_interface_gets_thread_probes() {
    let s = shim(&example("examples/concurrency/inventory.assay"), &Options::new("t"));
    let of = |kind: ProbeKind, item: &str| s.probes.iter().filter(|p| p.kind == kind && p.item.ends_with(item)).count();
    assert_eq!(of(ProbeKind::Threads, "::ShardedInventory"), 1);
    assert_eq!(of(ProbeKind::Threads, "::SimpleInventory"), 0, "the model isn't shared");
    assert_eq!(of(ProbeKind::Model, "::SimpleInventory"), 1);
    assert_eq!(of(ProbeKind::Model, "::ShardedInventory"), 0);
    // One per operation of `Inventory`, on each component providing it.
    assert_eq!(of(ProbeKind::Blocking, "::ShardedInventory"), 3);
    assert_eq!(of(ProbeKind::Blocking, "::SimpleInventory"), 3);
    // Not for an interface without `linearizable`.
    assert_eq!(of(ProbeKind::Threads, "::QueueEvents"), 0);
}
