//! A `bind` block's paths are for the crate it names, not for whichever crate is being tested.

use std::path::{Path, PathBuf};
use std::process::Command;

fn root() -> PathBuf {
    Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("run under cargo")).join("../..")
}

fn emitted(krate: &str) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_assay"))
        .args(["emit", "rust", "examples/pricing/options.assay", "--crate", krate])
        .current_dir(root())
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn a_bind_block_applies_only_to_its_own_crate() {
    assert!(emitted("pricing").contains("use pricing::BlackScholes as BlackScholes;"));
    let python = emitted("pricing_python");
    assert!(python.contains("use pricing_python::*;") && !python.contains("use pricing::"), "{}", &python[..1000]);
}

/// The driver crate for another language's implementation conforms: its proxies are the
/// spec's own names, whatever the Rust implementation's `bind` block says.
#[test]
fn another_crate_dir_is_compared_without_the_bind_block() {
    let out = Command::new(env!("CARGO_BIN_EXE_assay"))
        .args(["conform", "examples/pricing/options.assay", "--crate-dir", "examples/pricing/python"])
        .current_dir(root())
        .output()
        .unwrap();
    assert!(out.status.success(), "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
}
