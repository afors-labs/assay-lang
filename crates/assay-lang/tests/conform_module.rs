//! `assay conform` on a component bound with `module(…)`: the module has to exist (else the
//! component is planned, `C001`), and each of its operations is called as a function of it.
//! Plants a small project and runs the binary.

use std::path::{Path, PathBuf};
use std::process::Command;

const CODE: &str = "pub mod net {\n    pub fn ping(host: &str) -> bool {\n        !host.is_empty()\n    }\n}\n";

fn plant(name: &str, spec: &str, module: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("conform-module").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("code/src")).unwrap();
    std::fs::write(dir.join("assay.toml"), "name = \"demo\"\nedition = \"0.1\"\n").unwrap();
    std::fs::write(
        dir.join("demo.assay"),
        format!("package demo\n\n{spec}\nbind demo = rust(\"code\") {{\n    Net = module(\"{module}\")\n}}\n"),
    )
    .unwrap();
    std::fs::write(
        dir.join("code/Cargo.toml"),
        "[package]\nname = \"demo\"\nversion = \"0.0.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    std::fs::write(dir.join("code/src/lib.rs"), CODE).unwrap();
    dir
}

fn conform(dir: &Path) -> (Option<i32>, String) {
    let o =
        Command::new(env!("CARGO_BIN_EXE_assay")).args(["conform", "demo.assay"]).current_dir(dir).output().unwrap();
    (o.status.code(), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
}

#[test]
fn a_module_that_is_there_with_its_operations_conforms() {
    let dir = plant("ok", "component Net {\n    fn ping(host: string) -> bool\n}\n", "crate::net");
    let (code, out) = conform(&dir);
    assert_eq!(code, Some(0), "{out}");
    assert!(!out.contains("C001") && !out.contains("C004"), "{out}");
}

#[test]
fn a_module_the_code_lacks_is_planned() {
    let dir = plant("missing", "component Net {\n    fn ping(host: string) -> bool\n}\n", "crate::nope");
    let (code, out) = conform(&dir);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("C001") && out.contains("Net"), "{out}");
}

#[test]
fn an_operation_the_module_lacks_is_planned_and_one_of_another_shape_differs() {
    let dir = plant("op", "component Net {\n    fn pong(host: string) -> bool\n}\n", "crate::net");
    let (code, out) = conform(&dir);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("C001") && out.contains("no operation `pong`"), "{out}");
    let dir = plant("shape", "component Net {\n    fn ping(host: string) -> u32\n}\n", "crate::net");
    let (code, out) = conform(&dir);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("C004") && out.contains("ping"), "{out}");
}
