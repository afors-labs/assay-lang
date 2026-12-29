//! `@unimplemented(level)` on a spec item overrides `[check] unimplemented` for that item's
//! planned (`C001`) findings in `assay conform`. Plants a small project and runs the binary.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// `Shop` has code; `Later` and `Soon` don't yet.
fn plant(name: &str, check: &str, spec: &str) -> PathBuf {
    plant_code(name, check, spec, "pub struct Shop;\n")
}

fn plant_code(name: &str, check: &str, spec: &str, lib: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("unimplemented").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("code/src")).unwrap();
    std::fs::write(dir.join("assay.toml"), format!("name = \"demo\"\nedition = \"0.1\"\n{check}")).unwrap();
    std::fs::write(dir.join("demo.assay"), format!("package demo\n\n{spec}\nbind demo = rust(\"code\") {{}}\n"))
        .unwrap();
    std::fs::write(
        dir.join("code/Cargo.toml"),
        "[package]\nname = \"demo\"\nversion = \"0.0.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    std::fs::write(dir.join("code/src/lib.rs"), lib).unwrap();
    dir
}

fn run(dir: &Path, cmd: &str) -> (Option<i32>, String) {
    let o: Output =
        Command::new(env!("CARGO_BIN_EXE_assay")).args([cmd, "demo.assay"]).current_dir(dir).output().unwrap();
    (o.status.code(), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
}

const THREE: &str = "component Shop {}\ncomponent Later @unimplemented(error) {}\ncomponent Soon {}\n";

#[test]
fn an_item_can_make_its_own_planned_finding_an_error() {
    let dir = plant("error", "", THREE);
    let (code, out) = run(&dir, "conform");
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("error[C001]") && out.contains("Later"), "{out}");
    // `Soon` has no override: the project's default (info) applies.
    let soon = out.split("\n\n").find(|b| b.contains("Soon")).unwrap_or_else(|| panic!("{out}"));
    assert!(soon.starts_with("info[C001]"), "{out}");
}

#[test]
fn an_item_can_relax_a_strict_project() {
    let spec = "component Shop {}\ncomponent Later @unimplemented(info) {}\n";
    let dir = plant("relax", "\n[check]\nunimplemented = \"error\"\n", spec);
    let (code, out) = run(&dir, "conform");
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("info[C001]") && !out.contains("error[C001]"), "{out}");
    // Without the attribute the project's level stands.
    let dir = plant("strict", "\n[check]\nunimplemented = \"error\"\n", "component Shop {}\ncomponent Later {}\n");
    let (code, out) = run(&dir, "conform");
    assert_eq!(code, Some(1), "{out}");
}

#[test]
fn a_bad_level_is_an_error_in_the_spec() {
    for bad in ["loud", "info, error", "level: error", "", "(error)"] {
        let dir = plant("bad", "", &format!("component Shop {{}}\ncomponent Later @unimplemented({bad}) {{}}\n"));
        let (code, out) = run(&dir, "check");
        assert_eq!(code, Some(1), "{bad}: {out}");
        assert!(out.contains("N010") && out.contains("takes one level"), "{bad}: {out}");
    }
}

#[test]
fn a_bare_attribute_is_an_error_too() {
    let dir = plant("bare", "", "component Shop {}\ncomponent Later @unimplemented {}\n");
    let (code, out) = run(&dir, "check");
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("N010"), "{out}");
}

#[test]
fn it_describes_components_and_interfaces_only() {
    let dir = plant("placement", "", "component Shop {}\ninterface Api @unimplemented(error) { fn go() }\n");
    let (code, out) = run(&dir, "check");
    assert_eq!(code, Some(0), "{out}");
    let dir = plant("view", "", "view V @unimplemented(error) {}\n");
    let (code, out) = run(&dir, "check");
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("N007") && out.contains("@unimplemented"), "{out}");
}

/// The override reaches an interface's operations, not only the whole item: `go` has code, `later`
/// doesn't, and only `later` is planned.
#[test]
fn an_interface_override_reaches_its_operations() {
    let spec = "component Shop {}\ninterface Api @unimplemented(error) { fn go() fn later() }\n";
    let lib = "pub struct Shop;\npub trait Api {\n    fn go(&self);\n}\n";
    let dir = plant_code("interface", "", spec, lib);
    let (code, out) = run(&dir, "conform");
    assert_eq!(code, Some(1), "{out}");
    let later = out.split("\n\n").find(|b| b.contains("later")).unwrap_or_else(|| panic!("{out}"));
    assert!(later.starts_with("error[C001]"), "{out}");
}
