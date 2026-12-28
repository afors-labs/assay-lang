# tree-sitter-assay

A [tree-sitter](https://tree-sitter.github.io) grammar for Assay, with highlight queries, for
editors other than VS Code (Neovim, Helix, Zed) and for tools that read tree-sitter trees.
VS Code uses the extension in `editors/vscode` and the language server.

It follows `spec/grammar.ebnf`. It accepts every spec in `examples/` and rejects every case in
`tests/corpus/reject/`, the same as the Rust parser. The tree is for highlighting, folding and
navigation. What a spec means, and its errors and warnings, come from `assay check` and the
language server.

```sh
npm install
npm test      # generate the parser, run test/corpus, then parse examples/ and the reject cases
```

The parser (`src/`) is generated and not committed, so `npm test` or `npx tree-sitter generate`
comes first. Highlights are in `queries/highlights.scm`:

| What | Capture |
|---|---|
| Names of declarations (types, records, interfaces, components, frames, machines) | `@type` |
| Clause names (`bounds:`) | `@label` |
| Attributes (`@range`) | `@attribute` |
| Variants and machine states | `@constant` |
| Effects (`net`, `db.write`) | `@constant.builtin` |
| Binders, parameters, named arguments | `@variable.parameter` |
| Fields, row fields (`.status`) | `@property` |
| `///` doc comments | `@comment.documentation` |

## Changing the grammar

Change `spec/grammar.ebnf`, the Rust parser and `grammar.js` together. `grammar.js` declares no
conflicts, and should stay that way. A conflict means the language needs a separator or a keyword
that it doesn't have. Expressions come in three families, built by `layers()`:

- full expressions;
- an entry's body, where an outer `where` belongs to the entry;
- conditions in clause heads, where `{` opens the block instead of a record.

All three give the same node types.
