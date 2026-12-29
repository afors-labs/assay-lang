# Assay

Assay is a spec language for checks that run against code (Rust engine, tree-sitter grammar, VS Code extension).

- **Run `scripts/gate` before every PR.** It runs the checks in `CONTRIBUTING.md`: `cargo fmt --check`,
  build, clippy `-D warnings`, tests, `assay check` and `assay fmt --check` on `examples`, the
  tree-sitter grammar's `npm test` (when `node_modules` is installed), and a secret scan of the diff.
  It prints `GATE GREEN` or `GATE RED: <step>` (exit 0 or 1), and exits 2 if it can't run (for
  example crates not fetched: run `cargo fetch --locked`). It never downloads.
  `scripts/gate-selftest` checks the gate itself (`--full` adds the clean-tree run).
- **Run the gate outside any other cargo workspace.** A worktree under the main checkout (`.claude/worktrees/`) makes cargo reject `examples/*/`; the gate exits 2 and says so. Use a clone under `.scratch/`.
- **Rust builds:** set `CARGO_BUILD_JOBS`; the gate puts build output under `$(dev-cache)` when
  that command exists.
- **Tests:** every change and every command gets a test; a bug fix gets a test that fails before the
  fix. A syntax change touches the parser, `spec/grammar.ebnf` and the tree-sitter grammar together.
- **Formatting and lints:** `cargo fmt --all`; fix clippy warnings rather than silence them.
- **No copied code.** Write it here, or depend on a crate.
- **Secrets** never go in the repo, argv or logs.
- **Branches:** work from `dev` and open PRs against `dev`.
- **Plans and decisions live in the company repo** (`afors_labs`). No business, market or
  competitor text in this repo.
