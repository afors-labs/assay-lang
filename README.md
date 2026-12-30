# Assay

Assay is a small, language-agnostic spec language for stating what must be true of code:
interfaces, effects, laws, formulas and prototype intent. It is **checked** against the
code by deterministic generated tests and static conformance checks. A clause that can't
be checked is reported as *unchecked*, never as passing.

**Status: pre-alpha.** The language and the tools change together, and nothing is stable yet.
The draft language reference is in [spec/reference.md](spec/reference.md), with the grammar in
[spec/grammar.ebnf](spec/grammar.ebnf): 45 keywords, with the vocabulary in a standard
library. A spec is closed: every name it uses is declared in it, and the code is a layer on
top. The workspace tools (parser, checker, IR, runtime, Rust binding, driver protocol,
graphs, language server, CLI and VS Code extension) are below.

Examples:
- [examples/pricing/options.assay](examples/pricing/options.assay): option pricers, with
  no-arbitrage laws, reference comparisons and convergence order.
- [examples/sketch/categorise.assay](examples/sketch/categorise.assay): a prototype
  described as a sketch.
- [examples/shop/checkout.assay](examples/shop/checkout.assay): a backend with a database,
  payments and email, with crash and concurrency laws.
- [examples/concurrency/inventory.assay](examples/concurrency/inventory.assay): sharing,
  linearizability, cancellation and delivery contracts.

## Tools (early)

The pieces of the Rust engine are here: an error-recovering parser
([crates/assay-syntax](crates/assay-syntax)), semantic checking, type/unit inference and
diagnostics ([crates/assay-check](crates/assay-check)), spec-derived maps, flows and
renderers ([crates/assay-graph](crates/assay-graph)), editor features
([crates/assay-ide](crates/assay-ide)), a language server ([crates/assay-lsp](crates/assay-lsp)),
the core IR that tests are made from ([crates/assay-ir](crates/assay-ir)), the runtime those
tests run on: seeded generators with edge cases first, shrinking, tolerances, the relational
law forms, formula statistics and verdicts ([crates/assay-runtime](crates/assay-runtime)),
the Rust binding that writes those tests ([crates/assay-bind-rust](crates/assay-bind-rust),
[spec/bindings/rust.md](spec/bindings/rust.md)), the driver protocol that runs the same tests
against code in other languages ([spec/bindings/driver.md](spec/bindings/driver.md), Python
side in [drivers/python](drivers/python)), a CLI ([crates/assay-lang](crates/assay-lang)) and
a VS Code extension ([editors/vscode](editors/vscode)).

```sh
cargo build --release
./target/release/assay check examples        # errors and warnings (default: .)
./target/release/assay graph examples        # the spec's graphs, as text
./target/release/assay graph examples --html graphs.html   # the same, drawn, in one page
./target/release/assay graph examples/shop --view contracts   # who calls, provides and promises what
./target/release/assay graph --view flow     # what happens to an order, say, as people use the screens
./target/release/assay graph --view system   # the packages or subsystems of a project, and what each uses of the others
./target/release/assay fmt examples          # lay specs out one way (--check to only list)
./target/release/assay ir examples/pricing/options.assay   # the checks lowered to the core IR (--format json)
./target/release/assay emit rust examples/pricing/options.assay --crate pricing --stubs   # the Rust items to implement
./target/release/assay emit rust examples/pricing/options.assay --crate pricing --out examples/pricing/rust/tests/assay.rs
./target/release/assay conform examples/pricing/options.assay   # what of the spec the Rust code has: conforms, planned or differs
./target/release/assay rules examples/concurrency/inventory.assay   # `rules` and `effects` against the code (needs rust-analyzer and rust-src)
./target/release/assay coverage examples/pricing/options.assay   # the code the spec doesn't cover, and what it does (--all: everything)
./target/release/assay draft --from-code examples/pricing/rust --out pricing.assay   # a first spec for existing Rust code: public items, effects as comments, claims nothing
./target/release/assay test examples/pricing/options.assay   # emit, run, report (the crate from the `bind` block)
./target/release/assay test examples/pricing/options.assay --crate-dir examples/pricing/rust --seed 7   # explore
./target/release/assay test examples/pricing/options.assay --crate-dir examples/pricing/python   # the same checks, on pricing.py
./target/release/assay explain where         # what a keyword or std name means
./target/release/assay keywords              # all 45 keywords, one line each
```

The VS Code extension highlights the three keyword groups in different colours, explains every
keyword and std name on hover, completes what can follow a `.` (tables of a store, columns,
fields, operations, recorded call arguments, row fields inside `where`), reports syntax
and name errors, and formats a file (Format Document) as `assay fmt` does. **Assay: Open Graph
to the Side** (or the graph button in the editor's title bar) shows a live map of the file's package:
its contracts, who calls and provides them, what they touch and what's promised of each, with
what's under the cursor highlighted and everything clickable. Buttons switch to a map of the whole project, or to the flow of one thing (an order, say) through the screens. To install it: `cargo build --release -p assay-lsp`, then
`cd editors/vscode && npm install && python3 package_vsix.py`, then install the `.vsix`.

Files analyse together per project: the nearest `assay.toml` above a file, filtered by its
`specs` globs ([examples/assay.toml](examples/assay.toml)). The editor checks a file outside
every project, such as the reject cases in `tests/corpus/reject`, only while it is open.

## Contributing and licence

See [CONTRIBUTING.md](CONTRIBUTING.md). Assay is licensed under either of the
[Apache License, Version 2.0](LICENSE-APACHE) or the [MIT licence](LICENSE-MIT), at your option.
