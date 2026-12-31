//! Generated crates that tests build offline.

use std::path::Path;

/// Gives the crate in `dir` the workspace's `Cargo.lock`, so it builds with the versions
/// already fetched. Resolving afresh would fail offline whenever one of them has been yanked.
pub fn lock_like_workspace(dir: &Path) {
    let lock = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("run under cargo")).join("../../Cargo.lock");
    std::fs::copy(lock, dir.join("Cargo.lock")).unwrap();
}
