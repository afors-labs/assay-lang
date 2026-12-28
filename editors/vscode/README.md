# Assay for VS Code

Support for the Assay spec language (`.assay` files):

- **Highlighting**, with the three keyword groups in different colours: declarations
  (`interface`, `laws`, `store` …), member words (`fn`, `effects`, `uses` …) and clause words
  (`where`, `given`, `tol` …). Std functions, attributes and units are coloured too, and
  entry names (`idempotent:`, `stock:`) are coloured like variables. Effects (`net`, `await`) and scopes (`lock`, `executor`) are the language's
  own words, coloured like `per_key` and `exact` rather than like variables, in `effects` lines and in rules
  such as `not_inside(await, scope: lock)`.
- **Hover** on any keyword explains it, and for words with several roles (`where`, `for`,
  `in`, `except`) says which role it has at that spot. Hover on a name shows its type (with
  its unit, `rate: f64 @unit(1/year)`) and declaration; on a std function or attribute, its
  documentation.
- **Completion** after `.` lists what can follow: tables of a store, columns of a table,
  fields of a record, operations of an interface, recorded arguments of an external call,
  and row fields inside `where`. After `@`, `effects`, `tol` and `under` it lists the std
  vocabulary; at the start of a line, snippets for every construct.
- **Checks**: syntax errors with hints for older forms, unknown members, undeclared names,
  types and units (`m.spot - m.rate` mixes CCY and 1/year; `exp` of a value with a unit; a
  record missing a field; an argument of the wrong type), `except` without `because`, and
  `f64` equality without a tolerance.
- **Quick fixes** for what has one answer: a misspelt name, member, field, attribute or effect
  becomes the declared one it's nearest to (`Mony` → `Money`); an undeclared type or unit gets
  a declaration at the end of the file; an entry in an older form is rewritten, a `;` removed,
  and an open range put in brackets.
- **Lints** in five categories (suspicious, altitude, portability, determinism, style), set
  per project under `[lint]` in `assay.toml`. `@allow(float_compare, because: "…")` after an
  item, field or entry turns one off there; completion lists the lints and hover explains
  each. An `@allow` that suppresses nothing is flagged, with a fix that removes it.
- **Find references** and **rename**, across the project. Rename checks that the new name is a
  name and declares nothing else, and refuses when the result wouldn't check.
- **Semantic highlighting**: a name is coloured by what it refers to (a type, a variant, an
  effect, a std function), not only by where it stands.
- Go to definition, and an outline of items and named clauses.
- **A live contract map** beside the editor (**Assay: Open Graph to the Side**, or the graph
  button in the title bar): the package of the active file, drawn as its contracts. Each
  interface is a frame with its operations, what they return, and the components that provide
  it; callers, including other packages, are on the left, and stores and externals on the right. Chips are the named promises, dotted lines
  the checks between two things, and a dashed line with ✕ what must never be used.
  It redraws as you type and follows the cursor through every file of the package: what the
  cursor is in is highlighted with its lines and what they lead to. On a law, that's every
  provider it binds. Clicking a box, row, chip, line or note opens its declaration.
  Under the map, the **promise table** of the contract you're in has a row for each named
  entry and a column for each provider, marked where the entry applies to it. On a table with a
  state machine, the machine is drawn there, with the actions offered in each state. A
  package's views are a sitemap, each screen beside the one that opens it first: with the
  cursor in one, lines show the ways in, the screens it opens and the operations it calls.
  **System** shows the whole project instead: a box per subsystem or package, in
  layer order, with what each uses of the others. Clicking a box leads to its package's map.
  **Flow** shows what happens to one thing, such as an order, as people use the screens: the
  statuses it's in on each, and the actions that move it on. It starts with the one the cursor
  is about, and the list beside the button has the others. A dashed line with `?` is something the
  spec doesn't say. Clicking an action opens it.
  While the package has syntax errors, the last good map stays up, marked *stale*. Pinch or
  Ctrl/Cmd + scroll to zoom at the pointer, scroll or drag to move around, and use `+`, `−`,
  `0` (fit) and `1` (actual size). Each package keeps its zoom and place; when the cursor moves
  to something that's off screen, the map scrolls to it.

The language server is `assay-lsp`, built from this repository:

```sh
cargo install --path crates/assay-lsp
```
