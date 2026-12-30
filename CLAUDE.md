# Assay

Assay is a spec language for checks that run against code (Rust engine, tree-sitter grammar, VS Code extension).

- **Run `scripts/gate` before every PR.** It runs the checks in `CONTRIBUTING.md`: `cargo fmt --check`,
  build, clippy `-D warnings`, tests, `assay check` and `assay fmt --check` on `examples`, the
  tree-sitter grammar's `npm test` (when `node_modules` is installed), and a secret scan of the diff.
  It prints `GATE GREEN` or `GATE RED: <step>` (exit 0 or 1), and exits 2 if it can't run (for
  example crates not fetched: run `cargo fetch --locked`). It never downloads.
  `scripts/gate-selftest` checks the gate itself (`--full` adds the clean-tree run).
- **The gate runs in your worktree** (`.claude/worktrees/`): each example crate is its own cargo workspace root, so an enclosing checkout doesn't matter.
- **Rust builds:** set `CARGO_BUILD_JOBS`. The gate puts build output in
  `$(dev-cache)/assay-target/gate` when `dev-cache` exists, and in the checkout's `target/` when it
  doesn't. The tests' generated crates go under that same target dir (`CARGO_TARGET_TMPDIR`), so
  a gate run leaves nothing in the worktree's source tree.
- **Tests:** every change and every command gets a test; a bug fix gets a test that fails before the
  fix. A syntax change touches the parser, `spec/grammar.ebnf` and the tree-sitter grammar together.
- **Formatting and lints:** `cargo fmt --all`; fix clippy warnings rather than silence them.
- **No copied code.** Write it here, or depend on a crate.
- **Secrets** never go in the repo, argv or logs.
- **The gate finds the secret scanner through one setting, `AFORS_SECRET_SCANNER`** (C25): the path
  of the scanner binary (`vaksam`). If it's set but isn't an executable file, the gate exits 2; it
  never falls back. Unset, it uses the build of vaksam's `origin/dev` under
  `~/src/afors-labs/vaksam/.local/scanner/`, then the newest build there, then `vaksam` or `thane`
  on PATH. With none found it prints a notice and skips the scan.
- **Branches:** work from `dev` and open PRs against `dev`.
- **Plans and decisions live in the company repo** (`afors_labs`). No business, market or
  competitor text in this repo.
