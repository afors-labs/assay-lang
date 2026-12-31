//! Facts read from a real crate with rust-analyzer, and the concurrency example's rules checked
//! against them: they hold on the example, and each planted fault is found where it is.
//! Skipped, with a note, where rust-analyzer isn't installed (CI installs it).

use assay_bind_rust::facts::extract;
use assay_check::Analysis;
use assay_facts::coverage::{self, coverage};
use assay_facts::rules::{read, Status};
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("run under cargo")).join("../..")
}

fn have_rust_analyzer() -> bool {
    let ok = std::process::Command::new("rust-analyzer").arg("--version").output().is_ok_and(|o| o.status.success());
    if !ok {
        eprintln!("skipped: rust-analyzer isn't installed (`rustup component add rust-analyzer`)");
    }
    ok
}

/// (entry, status, the sites' line numbers) for the concurrency spec against `dir`.
fn check(dir: &Path) -> Vec<(String, Status, Vec<u32>)> {
    let facts = extract(dir, "concurrency").expect("facts");
    let mut an = Analysis::new();
    let spec = std::fs::read_to_string(root().join("examples/concurrency/inventory.assay")).unwrap();
    let f = an.set_file(PathBuf::from("/examples/inventory.assay"), spec);
    let mut out: Vec<_> = read(&an, &[f], None)
        .check(Ok(&facts))
        .into_iter()
        .map(|v| (v.name, v.status, v.sites.iter().map(|s| s.at.line).collect()))
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

#[test]
fn the_concurrency_example_keeps_its_rules() {
    if !have_rust_analyzer() {
        return;
    }
    let dir = root().join("examples/concurrency/rust");
    let facts = extract(&dir, "concurrency").expect("facts");
    let f = |name: &str| facts.functions.iter().find(|f| f.name == name).unwrap_or_else(|| panic!("no {name}"));
    // A guard bound by `let` lives to the end of its block; a temporary, to the end of its statement.
    let reserve = f("ShardedInventory::reserve");
    assert_eq!(
        reserve.scopes.iter().map(|s| (s.kind.as_str(), s.via.as_str(), s.at.line, s.end.line)).collect::<Vec<_>>(),
        vec![("lock", "Mutex::lock", 103, 110)]
    );
    let release = f("ShardedInventory::release");
    assert_eq!(release.scopes.iter().map(|s| (s.at.line, s.end.line)).collect::<Vec<_>>(), vec![(112, 112)]);
    let next = f("QueueEvents::next");
    assert!(
        next.is_async
            && next.uses.iter().any(|u| u.effect == "await")
            && next.scopes.iter().any(|s| s.kind == "executor")
    );
    assert!(
        facts.functions.iter().all(|f| f.at.file.starts_with("src/")),
        "only the crate's own source, not its tests"
    );
    let all = check(&dir);
    assert!(all.iter().all(|(_, s, _)| *s == Status::Holds), "{all:?}");
    // The spec covers every type and function, but for a future `QueueEvents::next` awaits.
    let mut an = Analysis::new();
    let spec = std::fs::read_to_string(root().join("examples/concurrency/inventory.assay")).unwrap();
    let file = an.set_file(PathBuf::from("/examples/inventory.assay"), spec);
    let c = coverage(&[&read(&an, &[file], None)], &facts);
    let not: Vec<&str> =
        c.parts.iter().filter(|p| p.status != coverage::Status::Covered).map(|p| p.name.as_str()).collect();
    assert_eq!(not, vec!["YieldNow", "YieldNow::poll"]);
    assert!(c
        .parts
        .iter()
        .filter(|p| p.status != coverage::Status::Covered)
        .all(|p| p.status == coverage::Status::Reached && p.by == "QueueEvents::next"));
    assert!(c.missing.is_empty(), "{:?}", c.missing);
}

#[test]
fn planted_faults_break_the_rules_where_they_are() {
    if !have_rust_analyzer() {
        return;
    }
    // A copy of the example with three faults: a guard held across `.await`, a sleep in an
    // async fn, and a network call made while a lock is held.
    let src = root().join("examples/concurrency/rust");
    let dir = std::env::temp_dir().join(format!("assay-facts-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    let runtime = root().join("crates/assay-runtime").canonicalize().unwrap();
    let manifest = std::fs::read_to_string(src.join("Cargo.toml"))
        .unwrap()
        .replace("../../../crates/assay-runtime", &runtime.display().to_string());
    std::fs::write(dir.join("Cargo.toml"), manifest).unwrap();
    std::fs::copy(src.join("Cargo.lock"), dir.join("Cargo.lock")).unwrap();
    let lib = std::fs::read_to_string(src.join("src/lib.rs")).unwrap();
    let edits = [
        ("    queue: RefCell<VecDeque<(String, Event)>>,\n", "    queue: RefCell<VecDeque<(String, Event)>>,\n    gate: std::sync::Mutex<()>,\n"),
        ("            YieldNow(false).await;\n", "            let _g = self.gate.lock().unwrap();\n            YieldNow(false).await;\n"),
        (
            "        self.queue.borrow_mut().push_back((key.to_string(), e.clone()));\n",
            "        self.queue.borrow_mut().push_back((key.to_string(), e.clone()));\n        std::thread::sleep(std::time::Duration::from_millis(1));\n",
        ),
        ("        let mut s = self.shard(sku).lock().unwrap();\n", "        let mut s = self.shard(sku).lock().unwrap();\n        notify();\n"),
    ];
    let mut planted = lib.clone();
    for (old, new) in edits {
        assert!(planted.contains(old), "the example changed: {old}");
        planted = planted.replacen(old, new, 1);
    }
    planted += "\nfn notify() {\n    let _ = std::net::TcpStream::connect(\"127.0.0.1:9\");\n}\n";
    std::fs::write(dir.join("src/lib.rs"), &planted).unwrap();
    let line = |needle: &str| planted.lines().position(|l| l.contains(needle)).map(|i| i as u32 + 1).unwrap();
    let got = check(&dir);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(
        got,
        vec![
            ("no_await_in_lock".to_string(), Status::Violated, vec![line("YieldNow(false).await")]),
            ("no_block_async".to_string(), Status::Violated, vec![line("std::thread::sleep")]),
            ("no_net_in_lock".to_string(), Status::Violated, vec![line("        notify();")]),
        ]
    );
}
