# Contributing to Assay

Assay is pre-alpha. The language and the tools change together, and nothing is stable yet.
Issues that report a spec Assay can't express, a check that passed when it shouldn't have,
or a confusing diagnostic are the most useful contributions at this stage.

## Building and testing

You need a stable Rust toolchain, with rust-analyzer and the standard library's source
(`rustup component add rust-analyzer rust-src`):
`rules` and `effects` are checked against what it reads from the code, and the tests that do
so are skipped without it. Node.js is needed only for the tree-sitter grammar and the VS Code
extension.

```sh
cargo build --workspace
cargo test --workspace          # some tests build generated crates with --offline: run `cargo fetch` once first, here and in each `examples/*/` crate
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo run -p assay-lang -- check examples
cargo run -p assay-lang -- fmt --check examples
(cd editors/tree-sitter-assay && npm ci && npm test)
```

Open pull requests against `dev`. `main` holds what has been released, and only takes merges from
`dev`.

CI runs the same steps on every pull request. Run `cargo fmt --all` before you commit: the
settings are in `rustfmt.toml`.

## Where things are

- `spec/reference.md` is the language reference, and `spec/grammar.ebnf` the grammar.
  `spec/bindings/` describes how checks reach code: the Rust binding and the driver protocol.
- `crates/` holds the engine: `assay-syntax` (parser and formatter), `assay-check` (names,
  types, units, diagnostics and lints), `assay-ide` and `assay-lsp` (editor support),
  `assay-ir` (checks lowered to a core form), `assay-runtime` (generators, shrinking,
  verdicts), `assay-bind-rust` (writes the Rust tests and reads facts from Rust code),
  `assay-facts` (checks `rules` and `effects` against those facts, and works out coverage, in any language),
  `assay-graph` and `assay-lang` (the `assay` command).
- `examples/` holds specs and the code they are checked against, in several languages.
- `tests/corpus/reject/` holds specs that must fail to parse.
- `drivers/` holds the driver for each language the protocol supports.
- `editors/` holds the VS Code extension and the tree-sitter grammar.

## Changing the language

A change to the syntax touches three places that must stay in step: the parser in
`crates/assay-syntax`, `spec/grammar.ebnf`, and `editors/tree-sitter-assay/grammar.js` (with
a corpus case in `test/corpus/`). Describe the change in `spec/reference.md` too, and add a
reject case to `tests/corpus/reject` when it makes something invalid.

A new diagnostic gets a code and a row in the table in reference §15. A new lint also gets an
entry in `crates/assay-check/src/lints.rs`, with a name, category, default level and
explanation.

## Licence

Assay is licensed under either of the [Apache License, Version 2.0](LICENSE-APACHE) or the
[MIT licence](LICENSE-MIT), at your option. Unless you explicitly state otherwise, any
contribution intentionally submitted for inclusion in the work by you, as defined in the
Apache-2.0 licence, shall be dual licensed as above, without any additional terms or
conditions.
