# Assay language reference (draft, 0.1)

**Status:** draft. Nothing here is stable. The grammar is in [grammar.ebnf](grammar.ebnf). It
is LALR(1) with no conflicts and has **45 keywords**. It is checked mechanically against every
example and against a set of inputs it must reject. Normative words (**must**, **should**,
**may**) have their usual RFC meaning.

Assay is **0.1** until its first release. There is no versioning before then: specs, tools
and this reference all describe one language.

Two principles shape it:
- **The spec is closed.** Every name a spec uses is declared in the spec, so it can be read,
  checked and planned against with no code at all. The code is a layer on top: a `bind` maps
  spec names to code, and the binding checks that the code conforms (§13). It never supplies
  a name the spec depends on.
- **The grammar holds structure, and the vocabulary lives in `std`.** Rule kinds, law kinds,
  faults, tolerance modes and interface properties are library functions and attributes
  (§14). They're documented, autocompleted and shown on hover, and new ones are library
  additions rather than grammar changes.

## 1. Scope

Assay states what must be true of code, without saying how the code is written. A spec is
**checked**: every clause compiles to a static check, a generated test, or both. A clause
that can't be checked is reported as *unchecked*. It is never treated as passing.

The semantics belong to no implementation language. The syntax is Rust-flavoured, and
nothing in a spec refers to memory, ownership, classes or type classes. Bindings (§13)
decide those.

A spec is **closed**: it declares every name it uses. "Closed" doesn't mean
exhaustive. A spec declares only what its clauses talk about, such as the 15 tables of
Saleor's 114 that its laws read. Code the spec doesn't mention is the binding's coverage
report, not an error.

**Reserved for later:** `lawkind` (user-defined law templates), and
matrix and tensor types with symbolic dimensions.

## 2. Files and packages

- A spec file has the extension `.assay`, is UTF-8, and starts with `package path`. Files
  that declare the same package merge. Identifiers are ASCII.
- `assay.toml` at the project root holds `name`, `edition` (`"0.1"` until the first release;
  it lets syntax change later without breaking old specs) and `specs` (file globs relative to
  the root; the default is every `.assay` file). A file belongs to the project of the nearest
  `assay.toml` above it, if a glob matches it. Packages merge only within one project. A file
  in no project is checked on its own.
- `[check]` in `assay.toml` sets conformance policy. `unimplemented = "info" | "warning" |
  "error"` (default `info`) decides how items the spec declares but the code doesn't have
  yet are reported (§5.2); a component or interface can set its own level with
  `@unimplemented(info | warning | error)` (§13). `coverage_min = N` (a number from 0 to 100,
  default none) makes `assay coverage` fail when less than N% of the code's public items are
  covered or reached (§13). A `coverage_min` out of range is an error (`E002`). `conform_timeout = SECONDS` (default
  300) limits each cargo build or run of the probe crate that `assay conform` makes (§13).
- Paths use `::`, as in `saleor::commerce`. Members use `.`, as in `m.spot` and
  `db.Order.status`. `std` is always available.
- **Imports:** `use saleor::inventory::warehouse` brings one item into scope,
  `use saleor::{db, PaymentApps}` several, and `use saleor::commerce::*` all of a package.
  Paths always start at a top package: there is no `self`, `super` or `crate`, no re-export
  and no visibility, since every item can be imported. A `use` that names nothing is an error
  (`N001`). Imports name packages, not files: the files that declare a package can be anywhere
  in the project.
- **Folders follow packages:** below the project's top package, a file's package matches its
  folders or names one more level, so `inventory/stock.assay` declares `saleor::inventory`
  or `saleor::inventory::stock`, and `api.assay` may declare `saleor::api` (`L005`).
- A large system is split by subsystem: one folder per subsystem, holding the `subsystem`
  declaration, its components and the detail that matters there; then a one-page
  `system.assay` that imports the subsystems and states what spans them (stores, externals,
  layering rules).

## 3. Lexical structure

- **Comments:** `//` runs to the end of the line. `///` is a doc comment that attaches to the
  next item, member or entry. In a sketch, a doc comment on an entry is its question text.
- **Free form.** Line breaks, indentation and spacing never change what a spec means, and
  nothing separates clauses or members: every member and clause starts with a keyword or
  `name:`, so none is needed. There is no `;`. Lay a spec out however reads best;
  `assay fmt` gives every spec the same layout (§18).
- **An attribute follows what it describes**, so there is one place for each:
  - after an item's or frame's name: `view Orders @requires(MANAGE_ORDERS) { … }`,
    `frame Row @grain(id) { … }`;
  - after a `fn`'s signature: `fn cancel() @calls(OrderApi.cancel) @when(…)`;
  - after a type: `quantity: u32 @range(1..)`.

  Attributes written in front of something are an error that shows where they go.
  Attributes after a signature are the operation's, so a return type takes none: give it a
  type alias (`type Price = f64 @range(0..)`). A `fn`'s braces hold only its own effects:
  `fn fetch(id: id) -> Rate { effects net }`; `effects` in a body is the whole interface's
  or component's.
- **Open ranges go in brackets.** A range with no upper bound (`0..`) is written only as a
  whole argument or list element: `@range(0..)`, `x in (0..)`. Anywhere else the next word
  would be read as its upper bound.
- **Literals:** integers `42`, `1_000`; numbers `0.05`, `1e-9`; strings `"…"` with escapes;
  `true`, `false`.
- **Unit suffix:** a number immediately followed by `[unit]`: `500[ms]`, `50[req/s]`.
- **Keywords (45).** `package use unit type record enum interface external component
  subsystem store frame surface view machine invariants laws formula rules budgets sketch bind
  open free fn async provides uses param effects none let for in is where given with under tol
  except because then true false`. They group as:
  - 24 declarations;
  - 7 member words: `fn async provides uses param effects none`;
  - 14 clause and expression words: `let for in is where given with under tol except because
    then true false`.

  After `::`, `.`, `@`, and as a binding kind, any word may be used: `examples::sketch`,
  `.order`, `type("pricing::Pricer")`. The Rust parser is expected to treat declaration and
  member words as contextual too. The checking grammar is stricter until then.

## 4. Types

### 4.1 Built-in types

| Type | Meaning |
|---|---|
| `bool`; `i32`, `i64`, `u32`, `u64`; `f64` | |
| `decimal` | exact decimal |
| `string`, `bytes`, `id` | `id` is opaque and compared only for equality |
| `date`, `timestamp`, `duration` | |
| `Option<T>` (`Some(x)`, `None`), `Result<T, E>` (`Ok(x)`, `Err(e)`) | |
| `List<T>`, `Set<T>`, `Map<K, V>`, tuples `(A, B)`, unit `()` | |

There is no `null`, and no `f32`.

### 4.2 Declarations
- `type Name = T @attr…` declares an alias. `type Name` alone declares an **opaque** type: one
  the spec names but never looks inside (`type PaymentInput`). It has no members.
- `record Name { field: T, … }` declares a product type. Ending it with `..` makes it **open**:
  `record PaymentRequest { amount: decimal, currency: string, .. }` lists only the fields known
  or relevant so far, and more may exist. Clauses may use an undeclared field of an open
  record (a hint, `N006`, notes it); on a closed record that's an error. Use `..` while
  drafting, or when the code's type has fields the spec doesn't care about.
- `enum Name { A, B(T), C { f: T } }` declares a closed sum type. Adding a variant is a breaking
  change.
- **Construction:** by name, `Market { spot: 100.0, rate: 0.05, vol: 0.2 }`; by position, in
  declaration order, `Market(100, 0.05, 0.2)`; as an anonymous record where the type is known,
  `{ steps: 2000 }`. Update with `m with { vol: 0.3 }`.
- **Variant inference:** where the expected type is known, write `Call` instead of `Right::Call`.
  An ambiguous name is an error (`N003`).

### 4.3 Type attributes
Attributes follow the type and constrain the **contract**: what callers may pass, and what
generators produce.

| Attribute | Meaning |
|---|---|
| `@unit(u)` | unit of measure (§6). `u` is an expression over units: `@unit(1/year^(1/2))` |
| `@range(a..b)`, `a..=b`, `a..`, `..=b` | Rust range semantics. Bounds may be negative |
| `@where(pred)` | predicate over `self`. Comparisons with literals become generator bounds |
| `@key`, `@unique` | on frame fields |
| `@tz("UTC")` | time zone of a `timestamp` |

## 5. Interfaces, externals, components and structure

```
interface Pricer {
    fn price(option: OptionSpec, market: Market) -> Result<Price, PricingError>
    effects none
}
external PaymentApps { fn process(request: PaymentRequest) -> Result<PaymentResult, PaymentError> }
component Binomial {
    provides Pricer
    param steps: u32 @range(10..=5000)
}
```

- An **interface** is a set of operations, with no receiver (`self`). An operation that can
  fail returns `Result`.
- An **external** is an interface that something outside the codebase implements. Its
  declared `Err` variants are what fault injection produces.
- A **component** is a unit of implementation, with `provides`, `uses`, `param` and `effects`.
- **Attributes** carry properties: of the whole item after its name, of one operation after
  its signature (§3):
  `interface Inventory @concurrency(shared, linearizable: SimpleInventory) { … }`,
  `@delivery(at_least_once, send: publish, receive: next)`, `@ordering(per_key)`,
  `@retries(5, backoff: exponential(10[s]))`, `async fn next() -> Event @cancel_safe`. What the
  concurrency and delivery attributes promise is in §5.4.

### 5.1 Effects
`effects none` means pure. Otherwise `effects` lists what is allowed, and anything not listed
is forbidden. With no `effects` line, a component or interface states nothing about its
effects: they are unchecked until declared. Declare them only when the list is complete,
since a partial list forbids the rest:
- `net`, `net(X)`;
- `fs.read`, `fs.write`;
- `db.read(T, …)`, `db.write(T, …)`, including columns (`db.write(outbox.sent)`); `db.read` and
  `db.write` without a table; `db` for any access; `db.connect` (opening, committing or closing a
  connection or transaction: it touches no table, and any `db…` entry allows it);
- `http.serve`;
- `clock`, `random`, `env`, `process`, `storage.local`;
- `blocks`, `await`.

`db.write(orders)` allows writes to `orders` and to any of its columns; `db.write(outbox.sent)`
allows only that column. `db.read` and `db.write` without a table allow reads and writes of any
table the code names, and `db` any access.

A SQL client's query macro (`sqlx::query!` and its relatives) counts as a call by the same rule, and
any other macro of a client is `db`. Effects inside a `macro_rules!` body, or in code a binding
can't see (`cfg(not(rust_analyzer))`), aren't seen, except that a `macro_rules!` whose body names a
client makes each invocation `db`.

With a binding, a call whose SQL names the tables is held to the list by table; one whose tables
the binding can't tell (SQL built at runtime, a query builder, SQL outside the accepted subset)
could touch any table, read and write. It is allowed only by a bare `db`, or by a list holding
both a bare `db.read` and a bare `db.write`: `effects db.read` alone doesn't allow it, since the
code might write. It breaks every other `effects` list, and `only_effect(C, db.write(t))` counts
it as a write to `t` outside `C` (the Rust binding: `spec/bindings/rust.md`).

**The accepted subset (an allow-list).** A binding reads a table from SQL only when it fully
understands it, and only when the SQL is one string literal passed directly as the query argument
of a known driver call. The subset is one statement (a single closing `;` is allowed) of the form
`SELECT … FROM … [JOIN …]` (with subqueries in `FROM` and in expressions), `INSERT INTO t …`,
`UPDATE t SET col = <simple expression>, … [FROM …]` and `DELETE FROM t [WHERE …]`, with unquoted or
double-quoted names, single-quoted strings (`''` escapes), `--` and `/* */` comments, and the
parameters `?`, `$n` and `:name`. Everything else is unreadable and counts as **any table**: other
statements, `WITH`, `MERGE`, `UNION`, `USING`, `RETURNING`, `ON CONFLICT`, `[…]`, backticks, `$tag$`
strings, backslashes, `E'…'`-style prefixes, numbers glued to a word, `/*! */` and `/*M! */` comments, `x IN name`, non-ASCII outside strings and comments, a subquery in
`SET`, more than one statement. So a project with complex SQL gets a false alarm, never a silent
pass; the subset grows only with tests.

**Names.** Unquoted table and column names in the spec are folded to lower case, as a database
folds the code's (`db.write(Orders)` is `db.write(orders)`); a name the code quotes with capitals
(`"Orders"`) is exact, so a list can't name it and `effects` fails closed on it. **Schemas: not yet
supported.** A name in the spec is `table` or `table.column`; one with three parts
(`db.write(public.orders.status)`) is refused (the entry is unchecked, with that reason). Two
parts are always table and column: `db.write(audit.orders)` means column `orders` of table `audit`,
never schema `audit`. A
schema-qualified name in the code (`audit.orders`) isn't matched to a bare `orders`: it counts as
any table. An argument that isn't a name (`db.write("orders")`, `db.write(1)`) makes the entry
unchecked; it is never dropped to a wider effect. SQL functions, procedures and triggers are out
of scope: what their bodies do isn't seen.

Seeded pseudo-randomness is pure. **Data ownership follows from effects:** a table may only be
written by components whose effects include `db.write` for it.

With a binding, each `effects` line is checked against the code (§13): a component's code,
and every implementation of an interface or external, does only what the list allows, itself
or through what it calls. The line is an entry, `Item_effects` (`Item_op_effects` for one
operation's), reported like any other (§8.7). `await` needs no listing: `async fn` says it.

### 5.2 System structure
- `subsystem Commerce { checkout, order, payment }` groups components, for layering rules and
  overview diagrams. Members resolve like any other name, through the file's package and
  `use`. A member that resolves to a `component` is linked to it; one that resolves to another
  kind of item is an error (`N004`), and one that resolves to nothing is an error too (`N005`).
  To link a component declared in another package, import it:
  `use saleor::inventory::warehouse` then `subsystem Inventory { warehouse }`.
- **Spec first:** to plan a component before its code exists, declare it and import it. When
  the binding reads the code, the spec and the code are compared:

  | In the spec | In the code | Result |
  |---|---|---|
  | declared | yes | conforms |
  | declared | no | **planned** (`C001`), reported at the `[check] unimplemented` level, or the item's own `@unimplemented` (§13) |
  | not declared | either | an error in the spec itself (`N001`, `N005`) |

  Vaguer plans go in a `sketch`, which never needs code.
- `store db: postgres { frame Order { status: OrderStatus, total: decimal } }` declares a
  database or object store, and `store tasks: celery` a task queue. Its frames are the tables
  the spec uses, each with **only the columns the spec uses**: the real table may have more.
  A table has an `id: id` key unless a column is marked `@key` (`token: id @key`). A column
  typed with another frame of the store refers to a row (`order: Order`,
  `gift_cards: List<GiftCard>`) and compares equal to that row's key. `assay conform` checks
  each frame against its row type in the code (§13, and spec/bindings/rust.md for Rust): the
  type, its columns and types, and its table name, key and `@unique` columns. The
  database table may have more columns; the Rust row may not, even for a frame that ends with
  `..`, because the tests build a row from the frame's columns. A table has one key: two `@key`
  columns on a frame are an error (`N011`).
- `frame Name @grain(variant) { field: T, .. }` at top level declares a table-shaped
  value: what one row means, its fields, and (`..`) whether other columns pass through. A
  table in a store may also end with `..`, so clauses can use columns not declared yet.
- `surface graphql_schema @public(A, B) {}` declares a public surface, locked: every change to
  it is classified (§16). Its contents come from the code, so they are the one thing a spec
  reads without declaring; the binding names the file (`graphql_schema = file("…")`).
- A **code path** such as `plugins::manager` or `checkout::complete_checkout_with_payment`
  names a part of a declared component. Its first segment must be declared; the binding
  resolves the rest.
- `machine OrderState for db.orders.state { Pending -> Paid | Cancelled }` declares states
  and transitions. With `for`, every write to that field in a test run must be a declared
  transition, and a new row must start in a state with no incoming transitions (a start). If
  every state has one, a row may start in any state. A state with no outgoing transitions is
  terminal.

### 5.3 Views
A `view` is a screen of a user interface. It states what's worth checking in a UI and nothing
else: who may open it, what it offers, and what that calls. Layout, styling and wording are
out of scope.

```
// who may open it, and the states the screen is shown in
view OrderDetails @requires(MANAGE_ORDERS) @when(order.status != Draft) {
    param order: Order // what it shows
    uses NoteApi // API it offers to anyone who opens it

    fn cancel() @calls(OrderApi.cancel) @when(order.status != Canceled)
    fn refund() @calls(PaymentApi) @requires(HANDLE_PAYMENTS)
}

interface OrderApi @requires(MANAGE_ORDERS) {
    fn cancel(order: Order) -> Result<Order, ApiError> @to(Canceled)
    fn fulfill(order: Order) -> Result<Order, ApiError> @to(Fulfilled, PartiallyFulfilled)
    fn edit_lines(order: Order) -> Result<Order, ApiError> @from(Draft, Unconfirmed)
}
interface ChannelApi { fn activate(channel: Channel) -> Result<Channel, ApiError> @to(true) }
```

- `@requires(…)` is a formula over permission names (`&&` all of, `||` any of). On a view:
  who may open it. On an action: what it needs beyond the view. On an interface or operation:
  what the API demands. Permission names are declared, for example as an enum.
- `uses X` offers every operation of `X` to anyone who opens the view. An **action** is a `fn`
  with `@calls(X.op)` (or `@calls(X)` for any of `X`'s operations), offered only under its own
  `@requires` and `@when`.
- An operation states where it may be called in one of two ways, never both:
  - `@to(S, …)`: it moves its row to `S` (or to one of several, depending on the data). It may
    be called from states with a transition into every one of them, so that follows from the
    machine and isn't written again. On a boolean flag, `@to(true)` / `@to(false)`: refused
    when the flag already has that value.
  - `@from(S, …)` or `@from(!S, …)`: it doesn't change the state (an edit, a delete), and
    needs one of these states, or any but these.
- `@when` exists only on views: on an action, the UI's rule for when to offer it; on the view,
  the states the whole screen is shown in. Both apply. An action with no `@when` is offered in
  every state its view is shown in.
- A comparison in `@when` counts for an operation only if its other side has that
  operation's state type, so `order.status != Canceled` says nothing about a fulfilment's
  `Canceled`.
- Attributes follow what they describe (§3): the view's or interface's after its name, an
  action's or operation's after its signature. One after something it doesn't describe
  (`@calls` after a view's name, `@entry` after a `fn`) is an error (`N007`).

**Navigation.** A **link** is an action that opens another view instead of calling an API:

```
view Sidebar @entry { // a way in
    fn orders() @opens(Orders) @requires(MANAGE_ORDERS)
}
view Orders @requires(MANAGE_ORDERS) {
    fn view_order(order: Order) @opens(OrderDetails) @when(order.status != Draft)
    fn view_draft(order: Order) @opens(OrderDraft) @when(order.status == Draft)
}
// `@lists(p)`: each row of a list it shows
view Extensions @lists(installation) { param installation: AppInstallation }
```

- `@opens(V)` names the view a link opens. Its `@requires` and `@when` say who sees it and
  when, as for any action.
- The link's parameters, or its view's params, fill the target's params by name or type. A
  param whose table refers to a filled one comes with it: a `Fulfillment` has
  `order: Order`, so a page opened with an order has its fulfilments. `@lists(p)` marks a
  param that is each row of a list the view shows, which no link supplies.
- `@entry` marks a way in: a menu, or a page people open by its address. Once any view is
  an `@entry`, every view must be reachable from one.

**Forms.** An action's parameters are what the user gives it: typed into a form, or picked.
Together with the view's params, they fill the inputs of the operation it calls:

```
record GrantRefundInput {
    amount: Positive, reason: string @where(len(self) <= 255), lines: List<OrderLine>, ..
}
interface GrantedRefundApi {
    fn grant(order: Order, input: GrantRefundInput) -> Result<OrderGrantedRefund, ApiError>
}
type Positive = decimal @where(self > 0)

view OrderGrantRefund {
    param order: Order
    fn grant(amount: decimal @range(0..), reason: Option<string>, lines: List<OrderLine>)
        @calls(GrantedRefundApi.grant)
}
```

- An input is filled by a field of the same name, or by the page: a view param of that name.
  A row, record or enum may also be filled by its type alone; two strings say nothing about
  each other, so plain values go by name.
- An input whose type is a record is filled whole, or field by field: `amount` fills
  `input.amount`. An `Option` input may be left out.
- A field's limits are its type's attributes, through aliases: `@range`, and `@where`
  comparisons of `self` or `len(self)` with numbers. Other `@where` predicates are left to the
  binding's generated tests.

Every view is checked, with no laws to write:
- **permitted** (`L006`): anyone who can open a view may perform what it offers. The view's
  `@requires`, with an action's own, must imply the operation's. Decided exactly.
- **valid** (`L007`): an action is offered only in states its operation allows: every state
  its `@when` (and its view's) admits is one the operation's `@to` or `@from` accepts.
  Decided exactly when `@when` compares the state with variants or tests the flag; otherwise
  left to the binding's generated tests.
- **reachable** (binding): a generated UI test per role and state that every offered action
  succeeds.

And every link:
- **openable** (`L008`): anyone shown the link may open its target. The link's gate (its
  view's `@requires` and its own) must imply the target's.
- **not hidden** (`L009`): when a view's links to a target all have their own `@requires`,
  together they must cover everyone the target lets in. Otherwise the target is open by its
  address to people its links hide it from: a menu gated more tightly than its page.
- **shown** (`L010`): a link is followed only in states its target is shown in: every state
  the link's `@when` (and its view's) admits passes the target's `@when`.
- **filled** (`N008`): every param of the target is supplied.
- **reached** (`L011`): every view is an `@entry` or opened by a link.

And every form:
- **complete** (`N009`): every input the operation requires is filled, by the form or the page.
- **typed** (`T001`): a field has its input's type (`Option` aside).
- **required** (`L012`): a field may be left empty (`Option<T>`) only where the input may.
- **used** (`L013`): every field fills an input. A field that fills none is dropped on submit.
- **within limits** (`L014`): a field accepts only values its input does: its limits are
  inside the input's. Decided exactly for the limits above.

### 5.4 Concurrency and delivery

```
interface Inventory @concurrency(shared, linearizable: SimpleInventory) { … }

interface Events @delivery(at_least_once, send: publish, receive: next) @ordering(per_key) {
    async fn publish(key: id, e: Event)
    async fn next() -> (id, Event) @cancel_safe
}
```

- **`@concurrency(shared, linearizable: M)`**: calls made at once from several threads give
  results that some one-at-a-time order of the same calls gives on a fresh `M`. That order
  keeps a call that returned before another started ahead of it. `M` is a component that
  provides the interface and takes no params.
- **`@delivery(mode, send: s, receive: r)`**: a **message** is the arguments of one call to
  `s`. `r` gives one back: the single argument, or a tuple of all of them in order. Two
  messages are the same when they are equal. The `mode` says how often each message sent
  arrives: `at_least_once` (never lost, maybe repeated), `at_most_once` (never repeated,
  maybe lost) or `exactly_once` (both). A send that returns `Err` sent nothing: its message
  may arrive, but need not. With `to: X.op` in place of `receive:`, messages leave through the
  external operation `X.op`: a message is then the send's arguments that `X.op` takes, by
  name, and a call `X.op` answers `Ok` is an arrival
  (`send: deliver(event, payload, to: id), to: Receivers.receive(event, payload)`).
- **`@ordering(order)`** orders what `@delivery` carries. When one send returns before
  another starts, the first message arrives first: for every pair (`total`), or for pairs
  under the same key (`per_key`). A message's key is the send's parameter named `key`, or
  else its first. `unordered` promises nothing.
- **`@cancel_safe`** on an async operation: dropping it part way is as if it never ran, or
  as if it ran to the end. For the receive of `@delivery`, a dropped receive takes nothing, so
  the message still arrives later, as the mode says. For the send, a dropped send's message
  arrives whole or not at all, and the other messages arrive as the mode says.

`P001` checks that `@delivery` names its operations, that `X.op` takes only arguments the
send has, of the same types, and that `@ordering` comes with `@delivery`.

## 6. Units

- `unit U` declares a base unit, and `unit U = expr` a derived one (`unit month = year / 12`).
  `std::units` has SI base units, `ms`, `s`, `min`, `h`, `day`, `year`, `month` and `req`.
  Distinct base units never convert. `ms`, `min`, `h` and `day` convert to `s`, and `month`
  converts to `year`. `year` is its own base unit, because a year in seconds depends on a day
  count convention.
- A unit is written with unit names, `*`, `/` and `^` with a constant power:
  `@unit(1/year^(1/2))`, `50[req/s]`.
- A number declared without `@unit` is **dimensionless**. A `duration` is a time, in `s`.
  Units follow aliases (`type Price = f64 @unit(CCY)`) and collections: `List<Price>` holds
  numbers in `CCY`, so `sum(prices)` is in `CCY`.
- `+`, `-`, `%`, comparisons, `in`, `min` and `max` need equal units (`U001`). `*` and `/` combine
  them, and `^` raises them to integer or rational powers. `sqrt` halves them, and
  `slope(e, x)` is in the unit of `e` divided by that of `x`. `exp`, `log`, trigonometric
  functions and exponents need dimensionless arguments (`U002`). A field, argument, `given` or
  typed `let` must get the unit it declares (`U003`). `count` and `len` are dimensionless.
- **Literals take their unit from context.** Next to `+`, `-`, a comparison, `min` or `max`, a
  literal takes the other side's unit. As a field, argument or typed `let`, it takes the
  declared unit. Otherwise it's dimensionless. In a `decimal` context it is read exactly.
- Hover shows a number's unit where a clause uses it: `rate: f64 @unit(1/year)`.
- **Limit:** units are static. A currency chosen at run time can't be a unit, so state it as a
  law instead: `result.currency == m.currency`.

## 7. Expressions

### 7.1 Precedence (lowest first)

| Form | Notes |
|---|---|
| `a then b` | run `a` (an action), then check `b`. Right-associative |
| `a => b` | implication. Pattern bindings from `a` are visible in `b` |
| `for x in C [where p]: e` | true when `e` holds for every element |
| `C where p` | filter (§7.2) |
| `\|\|`, then `&&` | |
| comparisons, chained: `a <= b <= c`; `is pattern`; `in` | |
| ranges `a..b`, `a..=b`, `a..`, `..=b` | |
| `+ -`, then `* / %`, then unary `- !`, then `^` | |
| `.field`, call `f(…)` with optional named arguments `f(x, order: 1)`, `x with { … }` | |

### 7.2 Collections, filters and row fields
- Field access on a collection projects it: `txns.amount`, `db.Order.checkout_token`.
- `C where p` keeps the rows of `C` for which `p` holds. Inside `p`, **`.field` is a field of the
  current row**, and other names keep their outer meaning.
- In `R.f where p`, the filter applies to `R`'s rows before projection:
  `sum(db.Allocation.quantity_allocated where .stock == s.id)`.
- Relations navigate like fields: `o.channel.currency_code`.
- Recorded calls to externals are collections: `count(Payments.charge where .idem_key == k)`.
  A recorded call has the operation's arguments as fields, by name, and `ok`: `false` if it
  returned `Err`. A call that timed out took effect, so its `ok` is `true`. To count the
  charges made rather than the requests, write `count(Payments.charge where .idem_key == k
  && .ok)`.
- On sets, `<=` means subset.

### 7.3 Arithmetic, failure and patterns
- `f64` arithmetic is IEEE-754 in source order, with no reassociation or fused multiply-add.
  `decimal` is exact. Integer overflow fails the case. A NaN or infinity produced by spec
  arithmetic fails the case.
- A call returning `Result` evaluates to its `Ok` value, and `Err` fails the case, unless the
  call is the left side of `is`, or an action whose result isn't used (an argument of
  `concurrently`, or the left of `then`): under `faults(…)`, an action may fail. Such failures
  are counted, and an entry where no such action ever succeeded is vacuous (§8.5).
- In `r is Ok(o) => o.total == …`, a lower-case name in a pattern binds, and a capitalised name
  matches a variant.
- There are no user-defined functions. `let` is the only abstraction.

### 7.4 Types
Clauses are type-checked (`T001`, `T002`); what the spec can't know (code, opaque and
extracted types) is never reported.
- Comparisons and `in` need values of one type. Integers widen to `f64` and `decimal`, but
  `f64` and `decimal` don't mix. A numeric literal fits any number type, and a text literal
  fits `string` and `id` (it is how a spec writes a particular id). A relation compares with
  its key (`id`).
- `<`, `<=`, `>`, `>=` need an order: numbers, text, dates, times and durations; on sets,
  subset. Not `bool`, `id`, enums or records.
- Arithmetic needs numbers (or dates, times and durations).
- Conditions (`where`, `&&`, `||`, `!`, `=>`, `for`, and every clause's body) are `bool`.
- A call to an operation passes one argument per parameter, each of its declared type.
- A record built by name or by position gives every field (`T002`); `x with { … }` gives
  some. A field the record doesn't declare is `N001`, unless the record is open (`..`).
- `x is V(…)` with a variant of another enum can never match.

## 8. Checked clauses

### 8.1 One shape everywhere
Every checked clause is a **named entry** in a container (`laws`, `invariants`, `formula`,
`rules`, `budgets`, `sketch`):

```
name: body [given …] [where …] [under …] [tol …] [except { … }] [because "…"]
```

The property comes first, then its qualifiers, in this order and each at most once. Only an
entry in `laws` takes `under` (§8.4); elsewhere it is `S001`. In the
body, a `where` at the outer level (not in brackets) is the entry's condition, not a filter:
the body is a `bool`, and a `bool` isn't filtered. So `p: count(C where q) == 1 where r` filters
`C` by `q` and tests the entry where `r` holds. An entry written as in earlier drafts, with its
conditions before the colon (`name given …: body`), is an error (`S001`) whose hint shows it
rewritten.

Names are unique within a package. A name is the clause's identity in status reports, diffs
(§16), suppressions and diagrams. An entry with no free binders is an **example**.

Every entry lowers to one **core form**, which the runtime and every emitter work from:
*for inputs drawn from these binders, with these inputs fixed (`given`) and bounded (simple
`where` comparisons with a constant), keeping the cases the other `where` conditions allow,
the body holds within the tolerance*. Lowering resolves and qualifies names, builds records
field by field in declaration order, gives each literal the type and unit it meets, splits
comparison chains, and turns `increasing`, `convex`, `homogeneous` and `slope` into functions
of the input they vary, with `let`s inlined (`increasing(x ↦ p.price(o, m with { spot: x }),
along m.spot)`). `assay ir FILE` prints it (`--format json` for tools). Only a spec without
errors is lowered; `rules` aren't, since they're checked against the code.

### 8.2 Tolerances
A comparison between `f64` values **must** state a tolerance (`L001`). `decimal` comparisons
may take `abs`, for currency rounding. The modes are std functions:
- `abs(x)`: may differ by `x` in the operands' unit;
- `rel(x)`: may differ by `x · max(|a|, |b|)`;
- `ulps(n)`: may differ by `n` units in the last place;
- `exact`: bitwise equality, stated explicitly.

`tol rel(1e-9), abs(1e-12)` passes if any mode passes. For `< <= > >=`, the tolerance is
slack in the permissive direction. A container may set a default (`invariants tol abs(0.01) {`),
which an entry's own `tol` replaces.

### 8.3 `invariants`
Entries that must hold of stored state **after every step** of every stateful law, including
after a crash and restart. Use `eventually(…)` for state a background process repairs.

### 8.4 `laws`
```
laws for p: Pricer except { MonteCarlo }, o: OptionSpec, m: Market
    where o.expiry > 0.0 tol rel(1e-9), abs(1e-12) {
    let v = p.price(o, m)
    spot: increasing(v, m.spot) given o.right = Call
}
```
- **Binders:**
  - `x: T` draws **generated** values. If `T` is an interface, it draws every component that
    provides it, with that component's parameters generated. `except { … }` removes some.
  - `x in C` draws **existing data**: table rows (`k in db.Checkout`) or bound items
    (`t in tasks.*`).
- **Modifiers**, on the container or after one entry's property, where they replace the
  container's `under` and `tol` and add to its `where` and `given`:
  - `where cond` filters cases. Simple comparisons condition the generator instead.
  - `given path = v`, or `given path is Pattern`, fixes an input, a stored value or an
    external's response (`given PaymentApps.process = Err(Declined)`, or
    `given X.receive = fails(3)`: the first 3 calls fail, with an `Err` drawn from those
    `X.receive` declares, or with `e` in `fails(3, e)`). The names a `given` pattern binds are in
    scope for the whole entry, including the property written before the `given`
    (`selected: set(x.export(f, fields).variant_id) <= set(ids) given f is Ids(ids)`). On the
    container they're in scope in every entry.
  - `under faults(X, …), crash` makes the law **stateful** (§8.6).
  - `tol …` sets the default tolerance.
- A condition must not contain a bare record literal. Parenthesise it.

### 8.5 Generators, vacuity and contract
- Every type has a deterministic generator. Values come from the refined range, and edge
  cases always run first: bounds, 0, the smallest step above each bound, large magnitudes.
  Random floats are half drawn evenly over the range, a third are whole numbers near 0, and a
  sixth are drawn by magnitude, so values far smaller than the range's top turn up too.
  Enums cover every variant. Collections include empty and singleton.
- Lists repeat values on purpose: at random, about one element in four copies an earlier one,
  and the longest edge case is one value repeated, since code that mishandles duplicates is a
  common bug and two random values rarely collide. `id`s come from a small pool, so keys
  collide within and across inputs.
- The default is 256 cases per entry, edge cases included. The edge phase runs until every
  catalogue has been walked once (at most 64 cases); random cases still take an edge one time
  in eight.
- A case is recorded as the choices that build its values, in one canonical encoding whether
  a value came from a catalogue or at random. Replaying the choices rebuilds the case, and a
  failure is **shrunk** by making them shorter and smaller: integers towards the origin,
  floats towards whole numbers and then smaller magnitudes, lists by dropping elements and
  turning copies back into fresh values.
- An entry is **vacuous** if more than 50% of its cases didn't run the body: rejected by
  `where`, outside the contract, too large, or cut short by a crash or timeout (§8.6). It is
  also vacuous if it has actions whose
  result isn't used (§7.3) and none of them ever returned `Ok`: `count(…) <= 1` after two
  calls that always fail holds without testing anything.
- A value built inside a law that breaks its type's attributes is **outside the contract**. It
  is skipped and counts towards vacuity.
- The relational forms compare the case's value of the varied input with a second value drawn
  from the same generator: `increasing` and `decreasing` order `f` at the two, `convex` and
  `concave` compare `f` at their midpoint with the chord. `homogeneous` scales every listed
  input by a drawn `k > 0` (kept so the scaled inputs stay in range) and expects `k · f`.
  `slope` is a central difference with step `∛ε · max(|x|, 1)`, one-sided at a bound of `x`'s
  range.

### 8.6 Stateful laws
`under faults(…)`/`crash` runs real code against a fixture: a test database, the bound
components, and **generated recording fakes** for every external. So does a law that reads
the store or recorded calls, and every invariant.
- `faults(X)` injects each declared `Err` variant, plus a timeout, at every call. A call that
  times out took effect; its caller never hears back, and the action waiting on it is
  cancelled.
- `crash` stops the process after an effectful operation (a commit, or a call to an
  external), restarts it, and runs background components (those that write a store and
  provide nothing) until idle.
- Invariants are checked after every step, and `eventually` ones once the background
  components are idle.
- `concurrently(a, b)` explores a bounded set of interleavings at await points,
  deterministically. It finds races; it doesn't prove there are none.
- **The starting state** is generated. Rows take keys from the same small pool as generated
  ids, so a case's ids usually name rows; a column with a `machine` starts in a state with no
  transition into it; the invariants' simple comparisons (`s.available >= 0`) bound their
  columns. It is drawn again until every invariant and the law's `where` hold, so a law
  states what it assumes of the store: `where count(db.orders where .idem_key == key) == 0`.
- An action cut short by a crash or a timeout leaves the body nothing to check: the case is
  inconclusive (§8.5), unless the action is the left of `then`, whose right is checked
  against the state after the restart.
- Schedules, responses, faults and crash points are choices of the case (§8.5), so a failure
  shrinks and replays, and is reported with the steps it took.

### 8.7 Status
| Status | Meaning |
|---|---|
| **holds** | every case passed |
| **violated** | a case failed; the shrunk counterexample, seed, schedule and a repro command are reported |
| **vacuous** | too few cases exercised the entry |
| **unchecked** | it couldn't run (no binding, fixture or extractor) |
| **planned** | it needs something the code doesn't have yet (`C001`); it runs once the code does |
| **excepted** | a rule matched only `except` sites, which have a reason |
| **stale** | the binding no longer resolves |

## 9. Formulas, rules and budgets

**Formulas** check one operation of one component. Inside the block, the operation's name is
in scope. A `reference` or `converges` entry generates the operation's inputs, so its `where` and
`given` can name them (`where market.vol >= 0.05`), to leave out inputs where the check has
nothing to measure or its statistics don't apply.
```
formula Binomial.price {
    matches_closed_form: reference(BlackScholes.price, at: { steps: 2000 }) tol rel(5e-3), abs(2e-3)
    first_order: converges(steps, order: 1, over: [50, 100, 200, 400, 800, 1600])
        where market.vol >= 0.05 && option.expiry >= 0.1
}
```

- `reference(op, at: {…})`: the subject, with the parameters in `at`, and the reference
  operation give the same outcome: equal `Err`s agree, one `Err` alone fails the case, and two
  values must agree within the tolerance.
- `reference(…, stderr: k, seeds: n)`: the subject runs once per seed (its `seed` parameter;
  the seeds are fixed per entry, never shrunk). The mean must lie within `k` standard errors
  (`s / √n`) of the reference, or within the tolerance. Some cases miss by chance (Student's
  t, `n - 1` degrees of freedom), so the entry is violated only when more cases miss than a
  binomial bound allows at one in a million, or when one case is improbable even once across
  the entry. A case whose seeds all give the same estimate passes only if that estimate is
  right to rounding; otherwise it is inconclusive, even within the tolerance. If the seeds
  never differ in any case, the entry is vacuous: the subject probably ignores its seed.
- `converges(param, order: p, over: […], tol: t)`: the error against the formula's reference
  at each value of `param` (for a seeded subject, the root mean square over 8 seeds) is made
  monotone, taking at each point the largest error at that value or beyond, and fitted on
  log–log axes. Real methods oscillate, so one case's fit is noisy: the entry is violated
  when more than half the informative cases converge slower than `p - t` (`t` defaults to
  0.2). Errors at rounding level carry no information; a case with fewer than three
  informative points is inconclusive.
- Inconclusive cases count towards vacuity, like rejected ones (§8.5).

**Rules** are checked statically against extracted code facts. Each entry calls a std rule
predicate (§14):
```
rules {
    layering: layers(Api, Extensions, Commerce, Platform)
    no_net_in_tx: not_inside(net, scope: db.transaction)
        except { checkout::complete_checkout_with_payment }
        because "row locks stop a second concurrent completion"
}
```
An `except` without `because` is linted (`R001`).

Rules are checked against facts the binding reads from the code (`assay rules`, and `assay
test` with the other checks), each entry by its name (§8.7):
- `not_inside(e, scope: s)`: nothing inside a scope of kind `s` has effect `e`, itself or
  through what it calls; `await` counts only where it is written. In an `executor` scope a
  call to another async function isn't followed, since that function is a scope of its own.
- `never_uses(A, B)`: A's code doesn't refer to B's; for a store, A has no database access.
- `layers(A, B, …)`, top first: no layer's code refers to a layer above it.
- `only_effect(A, e)`: no code outside A has effect `e` itself.
- `only_via(A, B, via: [X, …])`: every reference from A's code to B's goes through a listed X.
  A reference is through X when the referring function is in X's code (X is a component, and
  the call is made from it), or when what it refers to is X itself (`B::op`, an operation or
  type of B). Any other reference from A to B is a violation, reported at its site with what
  it reached; a path A → helper in A → B is one, at the helper's reference. For a store B,
  A's direct database access is the reference. A reference through a trait object or a
  generic bound isn't followed, as for `never_uses`: only static calls and uses are seen.
  A must be code: with a store as A, `never_uses` and `only_via` are **unchecked**, not holds.

A site in code an `except` names (`C` for all of component `C`, `C::f` for its function `f`)
is excepted, and an entry whose every site is excepted is **excepted**. An entry about a
component the code doesn't have yet is **planned**. `every_declares` isn't
checked against code yet, and is reported **unchecked**.

**Budgets** are threshold checks under load, with a margin. They are **not deterministic** and
are reported in their own category:
`place_p99: latency(Checkout.place, p99, load: 50[req/s]) <= 300[ms]`.

## 10. Sketches

The light tier for prototypes: intent plus cheap checks, **not a contract**.
```
sketch "categorise bank transactions" {
    goal: "Upload a bank CSV, categorise rows by keyword, show monthly totals"
    /// Can keyword rules alone categorise at least 80% of rows correctly?
    keyword_accuracy: measure("python scripts/accuracy.py fixtures/sample.csv") >= 0.80
    fn categorise(txn: Txn) -> Category
    effects fs.read
    tesco: categorise(Txn(day, "TESCO STORES 3297", -23.10)) == Groceries
    skip: ["auth", "persistence"]
    open "Refunds: own category, or netted off?"
}
```
- `goal` and `skip` are entry names with a fixed meaning inside a sketch.
- `measure(cmd)` runs the command and reads one number from the last line of its output.
- A missing binding or type is a warning, not an error.

## 11. Decisions

- `open "question"` records a decision **not yet made**. Tool policy decides what that means.
- `free "topic" { "bound" … }` leaves a choice deliberately to the implementer, within text
  bounds.

Neither names an agent. The language is the same whether people or tools implement the spec.

## 12. Determinism

Given the same spec, code, toolchain and run seed, a check **must** give the same verdict.
1. Pure expressions have no I/O, clock or randomness, and always terminate.
2. Seeds are derived from (run seed, package, entry name, binding) and recorded.
3. Generators are versioned and pinned in `assay.lock`.
4. Case counts are fixed. Nothing stops on a time budget.
5. *Gate* mode uses fixed seeds. *Explore* mode uses fresh seeds, and adds shrunk
   counterexamples to a committed regression corpus that every run replays first. A
   counterexample is recorded as its choices, which only the generator version that drew them
   can replay; lines from another version are skipped and counted, never reinterpreted.
   `assay test --format json|sarif` says when a run added to the corpus, so CI can tell people to
   commit it: `corpus_added` in the JSON (and the SARIF run's `properties`), and the same line
   as the text format on stderr.
6. The subject runs with a fixed clock, time zone and locale, no network, seeded randomness,
   and, for stateful laws, enumerated crash points and recorded schedules. A subject that
   answers differently for the same input is reported as **non-deterministic subject**.
7. No LLM takes part in a verdict.
8. Every run writes a **verdict record** per entry: its status, the seed, the generator version,
   the case counts (edge, rejected, outside the contract, too large, inconclusive, replayed from
   the corpus) and the counterexample.

Budgets, and concurrency runs without a controlled scheduler, are the declared exceptions.
Delivery, ordering and cancel safety run on the binding's own scheduler, whose every choice
is a choice of the case, so they are deterministic.

## 13. Bindings

```
bind saleor = python("saleor") {
    components = django_app("saleor/{name}")
    CheckoutCompletion = function("saleor.checkout.complete_checkout:complete_checkout")
}
```
A binding covers its package and every package under it (`bind saleor` binds
`saleor::commerce` too). Each entry maps a name declared there to code; an entry naming
something undeclared is an error (`N001`), and so is a kind that doesn't suit what it names
(a `trait` for a record) or an argument the kind doesn't take (`C003`). A component bound with
`module(…)` is a module, not a type, so it may not `provides` an interface (`C003`). Entry kinds
(`function`, `trait`, `type`, `django_app`, `file`, …), what each may name and their options
are defined by each language's binding document ([Rust](bindings/rust.md)); the root is
relative to the project. Conformance is checked **up to equivalence**: any idiomatic shape that
satisfies the spec conforms. `assay conform` compares the spec with the code (it runs `cargo check`, and for store rows `cargo test --lib` on a probe crate, which calls your rows' `Row` methods): each item, field,
variant and operation conforms, is planned (`C001`, at the `[check] unimplemented` level), or
differs (`C004`, an error). A component or interface may carry `@unimplemented(info | warning |
error)` after its name: its own planned findings, and those of its operations, are reported at
that level instead of the project's, so a spec can run ahead of its code in one place and be strict
in another. Any other value is an error (`N010`). A component bound with `module(…)` is checked
as a module: the module has to exist (else the component is planned, `C001`), and each operation
is called as a function of it (missing: planned; another shape: `C004`). Each frame of a store
is checked as a row: its type (`OrdersRow`) exists (else planned), each column is a field of the
spec's type, the type implements `assay_runtime::Row`, and the row's table name, key and
`@unique` columns are the spec's (otherwise `C004`). A check that needs
something planned is itself reported planned (§8.7), so a spec can run ahead of its code.

The binding is the **code layer**. It maps names the spec declares to code, and everything it
reads from the code (tables, columns, functions, imports) is used to check conformance, never
to define names the spec uses. A table or column the spec declares but the code lacks is
*planned* (`C001`).

**Coverage** goes the other way: of the code, what the spec speaks for (`assay coverage`, and
a line in `assay test`'s summary). Each type, trait and function of the code is **covered**
(a declared name is bound to it), **reached** (not named, but covered code uses it, so the
tests run it and `effects` lines follow calls into it) or **not covered** (neither). What isn't
covered is listed with the effects it has, since those are what the spec can't see; it is a
report, never an error (§1). Names the spec declares that no code has are listed as planned.
Each part carries its **effective** visibility: how far code outside the crate can name it
(`pub`, `pub(crate)`, or private; the JSON field `visibility` is `public`, `crate` or `private`),
and what isn't covered is listed `pub` first. It is worked out from the code's module tree, from
`lib.rs`:

- An item is narrowed to its least visible enclosing `mod`: `pub fn helper()` in a private
  `mod internal` is `pub(crate)`. An inherent method is narrowed to its type's visibility.
- A `pub use` that is itself reachable from outside widens what it names back up to the item's
  own declared visibility; `pub use m::*` does so for each `pub` item directly in `m`.
- A method of a trait has the trait's visibility. A method of a trait implementation has the
  narrower of the trait's and the type's, for a trait of the same crate. Methods that implement
  another crate's trait (`Display::fmt`, `From::from`, `Default::default`, `Drop::drop`) are
  private: they are covered when their type is. Types and traits are matched by their full path,
  not by name, for visibility and for the type a method belongs to; an interface is matched to
  its trait by name.
- A `pub(super)` or `pub(in …)` item counts as `pub(crate)`.
- A crate with no library, and anything in `main.rs` or `src/bin/`, has no public items: what is
  `pub` there counts as `pub(crate)`.

**The coverage gate.** `assay coverage --min PERCENT` (or `[check] coverage_min` in `assay.toml`;
the command line wins, and of several projects the strictest applies) exits 1 when less than
PERCENT of the `pub` types, traits and functions are covered or reached, and lists the `pub` ones
that are not. "`pub`" means effective visibility, above. Private and `pub(crate)` code never
counts toward the percentage, covered or not; code with no `pub` items is 100%. The exception
is code in a module the index couldn't read (a macro made it): its visibility is unknown, so it
shows as private but counts as `pub` toward the minimum, and a note says so (fail closed).
Without a minimum, coverage is a report only.

**Drafting** goes from code to a first spec (`assay draft --from-code DIR [--package NAME] [--out
FILE.assay] [--force]`). It writes what the code publicly declares, in this syntax, with a `bind`
block, so `assay check`, `assay fmt --check` and `assay conform` pass on the untouched draft. It
is a starting point for a person to edit and claims nothing: no `rules`, laws or `effects` lines
(what each function was seen to do directly is a comment, `// observed effects: net, clock`, for
the author to promote), and a header comment says it is unreviewed and from which commit. Anything
the language can't write is a comment or an opaque `type` that names the Rust type. With `--out`
it refuses (exit 1) to touch a file that exists unless `--force` is given; it never edits a spec
in place. How it reads Rust is in [the Rust binding](bindings/rust.md#drafting-a-spec-from-code).

## 14. Standard vocabulary (`std`)

These are ordinary names, not grammar. The language server documents them on hover and
offers them in completion. New kinds are added here, not in the grammar.

| Area | Names |
|---|---|
| Type attributes | `@unit`, `@range`, `@where`, `@key`, `@unique`, `@tz` |
| Interface attributes | `@concurrency(shared \| exclusive \| immutable, linearizable: M)`, `@delivery(at_most_once \| at_least_once \| exactly_once, send: op, receive: op \| to: X.op)`, `@ordering(unordered \| total \| per_key)`, `@retries(n, backoff: …)`, `@cancel_safe`, `@public(…)` |
| Interface and component attributes | `@unimplemented(info \| warning \| error)`: the level of this item's planned (`C001`) findings, over `[check] unimplemented` |
| Frame attributes | `@grain(field \| (a, b))` |
| Law forms | `increasing(e, x)`, `decreasing`, `convex`, `concave`, `homogeneous(e, x, y, …)`, `slope(e, x)`, `idempotent(call)` |
| Formula checks | `reference(op, at: {…}[, stderr: k, seeds: n])`, `converges(param, order: p, over: […][, tol: t])` |
| Tolerances | `abs(x)`, `rel(x)`, `ulps(n)`, `exact` |
| Stateful | `concurrently(a, …)`, `eventually(e)`, `old(e)`, `unchanged(t, …)`, `now()`, `faults(X, …)`, `crash`, `fails(n[, e])` |
| Aggregates | `count`, `sum`, `min`, `max`, `len`, `unique`, `one`, `set`, `reverse`, `sort`, `keys`, `values` |
| Rule predicates | `layers(A, B, …)`, `never_uses(A, B)`, `only_via(A, B, via: […])`, `only_effect(A, e)`, `not_inside(e, scope: s)`, `every_declares(kind, property)` |
| Budgets | `latency(op, p50 \| p95 \| p99, load: r)` |
| Sketch | `measure(cmd)`, and the entry names `goal` and `skip` |
| Maths and values | `abs`, `exp`, `log`, `sqrt`, `pow`, `sin`, `cos`; `date("…")`, `timestamp("…")`, `duration("…")`; `exponential(d)`, `linear(d)` |

Effect scopes for `not_inside` are `db.transaction` (any store's), `lock` and `executor`. The scope
is always named, `not_inside(await, scope: lock)`, so the effect and the scope can't be swapped
(`R002`). Effects and scopes are the language's own words, like `true`: they need no `use`.

## 15. Diagnostics

Every diagnostic has a stable code, a span and, where possible, a fix. Every diagnostic is
available as JSON and SARIF (`assay check --format json|sarif`), and so is every other finding
(§15.2). The `L` codes are lints
(§15.1), each also named `assay::<name>`; the other codes are the language's own errors and
can't be turned off.

| Code | Meaning |
|---|---|
| `S001` / `S002` | unexpected token / unclosed delimiter. For forms from earlier drafts, suggest the current one |
| `E001` / `E002` | an edition this tool doesn't check / a broken `assay.toml` |
| `N001` / `N002` / `N003` | unresolved name or `use` / duplicate name / ambiguous variant |
| `N004` / `N005` / `N006` | subsystem member that isn't a component / subsystem member not declared / a field an open (`..`) record or frame doesn't declare yet (a hint) |
| `N007` | an attribute after something it doesn't describe (`@calls` after a view's name, `@entry` after a `fn`) |
| `N008` | a link that doesn't supply a param of the view it opens |
| `N009` | a form (an action) that doesn't fill an input its operation requires |
| `N010` | an attribute's argument isn't one of its `values` (§14); `@unimplemented` also takes exactly one level: `info`, `warning` or `error` |
| `N011` | a store frame with two `@key` columns: a table has one key |
| `T001` / `T002` | type mismatch / record construction missing a field |
| `U001` / `U002` / `U003` | incompatible units / non-dimensionless argument / wrong result unit |
| `L001` | `f64` comparison without a tolerance |
| `L003` | `except` names something not in the binder or rule |
| `L004` | a `given` value breaks the field's attributes |
| `L005` | a file's folder doesn't match its package |
| `L006` / `L007` | a view offers what its users may not be permitted to do / an action in a state its operation doesn't allow |
| `L008` / `L009` | a link shown to people its target refuses / a target open to people all its links are hidden from |
| `L010` / `L011` | a link followed in a state its target isn't shown in / a view nothing opens |
| `L012` / `L013` / `L014` | a form field that may be left empty for a required input / a field that fills no input / a field that accepts values its input refuses |
| `L015` | an `@allow` that suppresses nothing |
| `L016` / `L017` | a comparison of a value with itself / a block's input no entry uses |
| `L018` | a `u64` or `i64` that may exceed 2^53 (lossy in JavaScript and many JSON decoders) |
| `L019` | a `laws` block whose every entry fixes every input with `given` (examples only) |
| `L020` | a stateful function (`concurrently`, `eventually`, `old`, `now`) in a pure law (planned) |
| `L021` / `L022` | `stderr:` without a `seed` parameter / `converges` without a `reference` |
| `L023` / `L024` | a name against the naming convention / an interface, external or component with no `///` |
| `R001` | `except` without `because` |
| `R002` | `not_inside` without its scope named (`not_inside(await, scope: lock)`) |
| `R003` | `@allow` without `because:` |
| `P001` | `@delivery` without `send:` and one of `receive:` or `to:` naming operations, a `to:` operation taking what the send doesn't send, or `@ordering` without `@delivery` (§5.4) |
| `C001` | declared but not in the code yet (planned) |
| `C003` | a `bind` entry whose kind doesn't exist in its language or doesn't suit what it names, or whose argument the kind doesn't take; a `module(…)` component that `provides`; a binding language that doesn't exist |
| `C004` | the code has it, in a shape the tests can't use: a field of another type, an operation taking or returning something else, a component or record with fields the spec doesn't declare, an external requiring operations it doesn't declare |
| `C005` | the code has more than the spec declares (an enum's other variants): a coverage note |
| `V001` | the code breaks a `rules` or `effects` entry (`assay rules`, `assay test`): one finding per site; a site an `except` accepts is suppressed |
| `V002` / `V003` | a check that fails when run / a check that every case rejected, so it tested nothing (`assay test`) |
| `D001` | a weakened or breaking entry whose governed code changed in the same diff (`assay diff`): an error |
| `D002` | an entry weakened (`assay diff`): a warning |
| `D003` | a breaking change to an entry (`assay diff`): a warning |
| `D004` | a change `assay diff` can't classify yet: a note |
| `K001` | code the spec doesn't cover (`assay coverage`): a warning for a `pub` item, a note for the rest |

### 15.1 Lints

A lint reports something legal that is probably wrong, or that will cost later. Each lint
has a code, a name, a category and a default level; `assay lints` lists them, and `assay
explain <name>` says why each matters and what to do.

| Category | Reports | Default |
|---|---|---|
| suspicious | checks that don't test what they seem to: `float_compare`, `self_compare`, `unused_binder`, `given_out_of_range`, the view and form checks, `unused_allow` | warn |
| altitude | a spec at the wrong level: `examples_only` | info |
| portability | what some languages can't hold: `wide_integer` | allow |
| determinism | what would make a verdict depend on more than §12 allows: `stderr_without_seed`, `converges_without_reference` | warn |
| style | `naming`, `package_folder` (warn); `missing_docs` (allow) | |

**Levels** are `allow`, `info`, `warn` and `deny` (an error). `assay.toml` sets them by
category or by lint, and a lint's own setting wins:
```toml
[lint]
suspicious = "deny"
float_compare = "warn"
portability = "warn"     # the binding targets TypeScript
```
An unknown name or level in `[lint]` is an error in the manifest (`E002`).

**Suppressions.** `@allow(name, because: "…")` turns one lint off for what the attribute
follows, like any attribute (§3): an item, an operation, a field (on its type) or an entry
(after its qualifiers).
```
exact_cents: total(o) == sum(o.lines.price)
    @allow(float_compare, because: "prices are whole cents")
```
The reason is required (`R003`), the lint is named, not numbered (`N001`), and one
`@allow` names one lint. An `@allow` that suppresses nothing is itself a lint
(`unused_allow`), so suppressions don't outlive what they excused.

**Naming.** Types, records, enums, interfaces, externals, views, subsystems and machines are
UpperCamelCase; variants UpperCamelCase or SCREAMING_SNAKE_CASE (constants such as
permissions); fields, parameters, operations, entries and `let`s snake_case. Components,
stores, frames and surfaces are named after the code they stand for, so they aren't
checked.

**Fixes.** A fix that is certainly right (removing an unused `@allow`, a stray `;`, the
rewrite of an old entry form) is applied by `assay check --fix`. A guess (the nearest name)
or a choice (declare it, or change the use) is offered only as an editor quick fix.

### 15.2 JSON and SARIF output

`check`, `conform`, `rules`, `coverage` and `test` take `--format text|json|sarif` (default `text`).
With `json` or `sarif`, stdout holds only that document (notes go to stderr), and the exit code is
the one the text format would give. They all build the same finding: a code, a severity, a message,
a place and, where there is another side, a second place.

**JSON.** `check` prints an array of findings, as it always has: `file`, `line`, `column`,
`end_line`, `end_column`, `severity`, `code`, `message`, and for a lint `lint` and `category`. A
finding with another side adds `related` (a list of `file`, `line`, `column`, `message`), and one an
`except` accepts adds `excepted`. The other commands print an object whose `findings` key holds the
same objects: `conform` adds `projects` (per project: `items`, `conform`, `planned`,
`partly_planned`, `differ`), `rules` adds `verdicts` (each entry's `name`, `status`, `why` and
`spec` place), `coverage` keeps every field it had (`parts`, `missing`, `public`, `min`, `notes`),
and `test` adds `results` (`name`, `status`).

**SARIF 2.1.0.** One `run` per command; `properties.command` names it and `tool.driver.name` is
`assay`. `tool.driver.rules` has an entry for each code reported (`id`, `name`, `shortDescription`,
`fullDescription`, `help`; for a lint also its category). Each result has `ruleId`, `level` (`error`,
`warning`, or `note` for an informational finding or a planned item), `message.text` and
`locations[0].physicalLocation`: the spec span for `check`, `conform`, a planned item and a failed
check, and the code site for `rules` and `coverage`. `relatedLocations` hold the other side: the
spec entry for a code site, and for `conform` the crate compared. A site an `except` accepts is
a result with `suppressions: [{ "kind": "inSource" }]`.

Every path is relative to the directory the command ran in (with `..` for a file outside it) and
uses `/`; there is never an absolute path in the SARIF.

### 15.3 The MCP server

`assay mcp [--root DIR] [--pass-env NAME]...` serves the commands to an AI client over the Model Context Protocol, on
stdio: one JSON-RPC 2.0 message per line on stdin, replies on stdout, logs on stderr. There is no
network listener. `--root` (default `.`) is the project directory; every path a client gives is
relative to it.

**Environment.** A tool's child process (and the cargo, rust-analyzer and generated test
processes under it) starts with an empty environment, not the client's. It keeps only `PATH`,
`HOME`, `CARGO_HOME`, `RUSTUP_HOME`, `RUSTUP_TOOLCHAIN`, `CARGO_TARGET_DIR`, `CARGO_BUILD_JOBS`,
`TMPDIR`, `LANG`, `LC_*` and `ASSAY_*`, and `ASSAY_CONFINE` is set by assay. `--pass-env NAME`
(repeatable) lets one more variable through, for a build that needs it; the client can't add names
itself. The CLI commands outside MCP mode keep the full environment.

A client config, for any client that starts an MCP server from a command:

```json
{ "mcpServers": { "assay": { "command": "assay", "args": ["mcp", "--root", "/path/to/project"] } } }
```

`initialize` answers protocol version `2025-06-18` (or the client's, if it is `2025-03-26` or
`2024-11-05`), the `tools` and `resources` capabilities and `serverInfo` with assay's version. An
unknown method is error -32601, bad parameters -32602.

**Tools.** `check`, `conform`, `rules`, `coverage` and `test` take what the command takes: `paths`
(spec files or directories), `crate_dir`, and for `coverage` `all` and `min`, for `test` `seed` and
`cases`. Each runs the command with `--format json` and returns the §15.2 report as
`structuredContent.report` (with the command's `exit_code`), the same JSON as text content, and a
one-line summary. `draft_from_code` takes `from_code`, `package` and `out`. `ir`, `graph`, `fmt` and
`check --fix` are not tools.

**Resources.** `assay://reference` is this document and `assay://codes` its §15 (the codes and the
lints), both read-only.

**Safety.**
- Every path is resolved with `realpath` and refused (-32602) if it is outside the root, by `..`,
  an absolute path or a symlink.
- Only `check` is read-only and runs no project code. `conform`, `rules`, `coverage`, `test` and
  `draft_from_code` build the crate with cargo or rust-analyzer, which runs its build scripts and
  proc macros, and `conform` and `test` also run test binaries; each writes the crate's `target/`.
  `test` also overwrites `tests/assay.rs` and writes `assay.regressions`. Beyond that, the only
  file a tool creates is the `out` of `draft_from_code`: a new `.assay` file in a visible folder
  inside the root, never over an existing one. Tool descriptions say this, and tool annotations
  mark only `check` `readOnlyHint`.
- The commands are confined too, not only the arguments: a directory walk doesn't enter symlinked
  directories and skips any file whose real path is outside the root, and a spec's `bind … =
  rust("DIR")` that leads outside the root is refused.
- Each tool runs in its own process group; past the 30-minute limit the whole group is killed.
- A request line over 16 MiB is refused (-32600) and skipped.
- `conform` keeps `[check] conform_timeout`, and no call runs longer than 30 minutes.
- Tools run the project's own code (above), so open only projects you trust.

## 16. Change classification

`assay diff` classifies each change by entry name:

| Class | Examples |
|---|---|
| strengthening | a new entry, a narrower range, a tighter `tol`, a removed `except` |
| neutral | formatting, a rename that is re-linked |
| additive | a new interface, item or optional field |
| weakening | a removed entry, a wider `tol` or range, `effects none` → `net`, a new `except` |
| breaking | a changed signature, a removed variant, a changed `@grain`, a breaking change to a `surface`, a removed column or state |

A weakening in the same change as the implementation it governs is flagged.

`assay diff BASE [HEAD] [PATH…] [--format text|json|sarif] [--fail-on weakening|breaking]
[--code|--no-code]` runs it. `BASE` and `HEAD` are git revs (`HEAD` defaults to the working
tree); each spec file is read with `git show REV:PATH`, nothing is checked out, and both sides are
lowered to the IR and compared by entry name, never as text. Paths limit which spec files are read
(a path that is also a rev name goes after `--`). It prints one line per changed entry with its
class and why; paths are relative to the repository root. JSON and SARIF use the shared finding
shape (§15.2): `changes` in the JSON lists every change, the findings only those that need a
reader (`D001`–`D004`).

Slice 1 classifies:

| Change | Class |
|---|---|
| a check, `rules` entry or `effects` line added | strengthening |
| one removed | weakening |
| an interface, component, external, record or enum added | additive |
| one removed | breaking |
| a `tol` narrower / wider (parts are compared by mode, since they are a disjunction; plain numbers; `exact` is the tightest); a mode removed / added; `tol` removed / added (none compares exactly) | strengthening / weakening |
| a range on a **record field** narrower / wider | strengthening / weakening |
| a range on a **law binder** (`forall x in 0..100`, `n: u32 @range(…)`) narrower / wider: a narrower one draws fewer cases, so the law is promised over less | weakening / strengthening |
| a range that moved both ways (narrower at one end, wider at the other) | weakening |
| a provider a `laws` binder checks dropped / added back (an `except` added / removed, or the provider gone) | weakening / strengthening |
| a `rules` entry's `except` added / removed | weakening / strengthening |
| an `effects` line: `none` → something, or more allowed / the reverse | weakening / strengthening |
| an operation's signature (parameters, result, `async`, fallible) changed, or an operation removed | breaking |
| an operation added | additive |
| a record field removed, changed in type, or added required | breaking |
| an optional (`Option`) record field added | additive |
| an enum variant removed or changed / added | breaking / additive |
| a rename of an item whose `bind` entry has the same kind and code path on both sides, with an otherwise equal definition | neutral |
| a file that changed with no entry changing (formatting, comments), a `because` or doc reworded | neutral |
| a `bind` entry added, removed or pointed at different code (below); a file that changed in a way outside every row here | unclassified |
| anything else, including a check's body or `given` (below) | unclassified |

`unclassified` is never guessed, and it is **never neutral**: a change to a `bind` entry, or to
anything outside the rows of this section, is reported, not called formatting. A file is neutral
("formatting or comments only") only when its tokens, without spaces, comments and blank lines,
are the same on both sides.

A rename of a surface, store, frame or machine is a removal plus an addition (breaking plus
additive): only items are re-linked by `bind`. A weakening or breaking surface, store, frame or
machine entry is flagged (D001) when the code it governs changed, as items are: a machine also
governs the store its `for` target names, and a store its tables. A change in the tokens of one
of these entries that its value leaves out (an attribute the table doesn't compare, a `@public`
reordered) is `unclassified`, never neutral.

A rename the binding doesn't link (no `bind` entry on both sides naming the same code) is a
removal plus an addition. When an entry has several changes its class is the **worst** of them,
whatever the order: any weakening part makes the entry weakening and any breaking part makes it
breaking (a range narrowed at one end and widened at the other, a `tol` tighter in one mode and
wider in another, an `effects` line that allows and forbids, an `except` added and removed, a
provider dropped and another added). A rename re-links only the item's own `effects` lines, not
a user rule that is merely named `Old_…`. Entries are keyed by package, so two packages with a
component of the same name don't hide each other.

Slice 2 adds the rows below (same rules: the worst part wins, and what isn't a row fails closed).

**A `surface`** (its routes are the operations its body declares, a route's fields its
parameters, and its response its result; `@public(A, B)` is a set). A caller sends the fields and
reads the response, so the direction of a range matters:

| Change | Class |
|---|---|
| a route added | additive |
| a route removed, or renamed (a rename is a removal and an addition) | breaking |
| an optional (`Option`) field added to a route | additive |
| a required field added, a field removed or renamed, fields reordered, a field's type changed | breaking |
| the accepted range of a field narrower, or narrower at one end | breaking |
| the accepted range of a field wider; a required field made optional | additive |
| an optional field made required | breaking |
| the route's method changed (`async`, or fallible) | breaking |
| a response range narrower (a stricter guarantee); an optional response made always present | strengthening |
| a response range wider, or wider at one end; a response that may now be absent | weakening |
| the response's type (or a `Result`'s error type) changed | breaking |
| a name added to / removed from `@public(…)` | additive / breaking |
| a route's `@requires` with conditions added / dropped (conditions joined by `&&`) | strengthening / weakening |
| the same `@requires` conditions written in another order | neutral |
| a route's promises, a `@where` on a field, other attributes (and a `@requires` that isn't plainly looser or tighter), or a range with bounds that aren't plain numbers | unclassified |
| a route's `effects`, or the surface's own `uses` or `effects` members, changed | unclassified |
| any other change to a route's text that none of the rows above classified | unclassified |
| a record or enum the surface names, in a route or a `param`, or that one of those records names in turn, changed (its effect on callers isn't compared) | unclassified |
| the code the surface is bound to changed in `BASE..HEAD` (with `--code`; the surface extracted from the code isn't compared yet) | unclassified, naming the code |
| a whole surface added / removed | additive / breaking |

A tightened `@requires` is strengthening although it accepts fewer callers, like a narrower input range
being breaking: `@requires` is a permission formula, so tightening it is stricter access control, and a
view or link in the spec that no longer satisfies it fails L006 / L008, so callers in the spec aren't
silently broken.

Fields reordered is breaking because calls may be positional; for named calls it is noise, kept
conservative. The brief's "method" is read as `async` or fallible, since the language has no HTTP
method.

**A `machine`:** a state or transition added is additive; a state or transition removed is
breaking. A new row starts in a state with no incoming transition, or in any state when every
state has one (§5.2): a state that can no longer start a row is breaking, one that now can is
additive. A whole machine added / removed is additive / breaking. A machine has no guards in the language yet, so there is no row for a guard that is
loosened or tightened: it will land with the syntax. A changed `for` target is `unclassified`.

**A store or frame** (a store's tables are compared as frames):

| Change | Class |
|---|---|
| a table added to a store; a column added | additive |
| a table removed; a column removed; a column's type, range or unit changed; a `@grain` added, removed or changed | breaking |
| a store's table: the key moved (the `@key` column, or `id` when none is marked); a whole store or frame removed | breaking |
| a top-level frame, which has no implicit key: a `@key` added / removed | strengthening / weakening |
| `@unique` added / removed | strengthening / weakening |
| in a store's table, an explicit `@key` written or dropped on the column that is the key anyway (`id`) | neutral |
| a whole store or frame added | additive |
| other attributes changed; `..` (open) added or removed; the store's kind changed | unclassified |

**`bind`:** a re-link that maps an old name to a new one, with the same kind and code path on
both sides, is neutral (as in slice 1, a rename). A binding added, removed or pointed at different
code is `unclassified`: it can't be judged without the code. `--code` names the changed code the
item governs.

**A check's body or `given`** stays `unclassified`: only a binder's narrowed or widened range
(slice 1) is classified. The same goes for what isn't a row: a file whose tokens changed outside
every entry (a `subsystem`, a `view`, a column reordered) is `unclassified`, never neutral.

**The flag.** With `--code` (the default when `HEAD` is a rev), a weakening or breaking entry is
flagged (`D001`, an error, exit 1) when code it governs changed between `BASE` and `HEAD`. The
code is found through `bind`: the entry's item (an `effects` line's component, a rule's
arguments, a check's subject and the interfaces and components it binds) is looked up in the
`bind` blocks of both sides; a `file` entry governs that file, a `module` entry the files of that
module, any other entry the `.rs` files under the binding's root that mention its last path
segment. The finding names the entry and those code paths. A weakening with no governed code
changed is not flagged. `--fail-on weakening` also exits 1 for any weakening or breaking entry
**and for any unclassified one**: it fails closed, because an unclassified change may hide a
weakening. The plain run reports each unclassified entry (`D004`) with a note saying so, and
names the governed code that changed with it. `--fail-on breaking` exits 1 for breaking ones only.

A positional that is both a rev and an existing path is refused as ambiguous (put paths after
`--`). The working tree is what git tracks plus what it doesn't ignore; symlinks aren't followed.
A removed entry has no place in HEAD: the JSON says `"side": "base"` and its line is a BASE line
(SARIF points at line 1 of the file).

Known limit: BASE and HEAD are compared as endpoints (`git diff BASE HEAD`). When BASE isn't an
ancestor of HEAD, changes made only on BASE's side show as reversed; comparing from the merge base
is for a later slice.

Laws and checks beyond the rows above, `view`s and `subsystem`s aren't classified.

## 17. Graphs

`assay graph [paths] [--view V]… [--format F] [--html FILE] [--out DIR]` draws a project's
graphs. They're computed from the spec alone: nothing is read from the code or the binding,
so the same spec always gives the same picture, with no external layout engine.

| View | Shows |
|---|---|
| `system` | the whole project in one picture: a box per subsystem or package, in layer order, with what each calls, provides and writes of the others (below). Drawn when the packages touch each other |
| `contracts` | a map per package: its contracts, who calls and provides them, what that touches, and what's promised of each (below) |
| `flow` | what happens to one thing (an order, a fulfilment) as people use the screens: a drawing per `machine` that some view is about (below) |
| `interfaces` | a table, not a drawing: every interface and external, what it's for (its `///` comment), its operations and the state each moves to or needs, who provides and uses it, what it writes or calls, and the permission it needs |
| `structure` | subsystems and components, and what they provide, use, write (with the tables) and call out to. Interfaces, externals and stores no component reaches are listed apart as *not connected*, so nothing declared is left out |
| `machines` | each machine, with the view actions offered in each state written under it (red where `L007`), and a grid of every action against every state. An enum with no machine, and a flag set with `@to(true)`/`@to(false)`, get the same graph without transitions when actions are checked against them |
| `layers` | the `layers(…)` rule as a stack, each layer with its components, and the dependencies the spec declares between layers, each saying what it is; red where they go up |
| `matrix` | every component against every other, ordered by layer; red cells go up. Drawn only when components declare dependencies on each other |
| `navigation` | what opens what, as a sitemap: each view under the first view that links to it, from the `@entry` views, with who may open it and other links to it alongside; red where `L008`–`L011`. A table lists every link |
| `forms` | a table, not a drawing: each form with every input of the operation it calls and what fills it (a field, the page, or nothing); red where `N009`, `T001` or `L012`–`L014` |
| `screens` | views with who may open them, the API they call, and what each API area needs; red where `L006`. A table lists each screen's actions and findings, `L007` included |

A machine graph uses UML's markers: a start (no way in) is entered from a filled dot, and an
end (no way out) leads to a ringed dot; these follow from the transitions, since a machine
doesn't declare where records begin. The
grid marks each action ✓ (offered and allowed), ✗ (offered where the operation is refused),
○ (allowed, but the screen doesn't offer it) or blank. Every drawing carries a key for what it
uses.

A dependency is declared by `uses I` (on each component that provides `I`), or by `provides I`
for an interface another subsystem declares (on that subsystem).

Formats: `text` (the default, for the terminal), `dot`, `mermaid`, `json` and `svg`. `--html`
writes one self-contained page that says each thing once: the findings first, each linking to
where it shows, then the system map, the contract maps with their promise tables, the flows, navigation, screens and forms (as tables), lifecycles (one key for all), interfaces,
components, layers and the matrix. Drawing formats skip the `interfaces` and `forms` tables.

Red marks are only ever findings that `assay check` reports, or dependencies against the
spec's own `layers(…)` rule, so a graph never shows a problem the spec doesn't.

### The contract map

`--view contracts` draws each package as its contracts: one map per package with a file among
the paths given. Editors show the map of the active file's package live (in VS Code, **Assay:
Open Graph to the Side**). It links what the spec says, not where it's written: no file appears
in it, and splitting a package over more files changes nothing.

An interface is the unit. The map reads left to right, as a request travels: who calls, the
contract, who answers, what that touches.

| Mark | Means |
|---|---|
| a shaded frame | a contract: an `interface` or `surface`, its operations as rows and the components that provide it inside |
| a dashed frame | an `external`: a contract provided outside the system |
| a plain box | a component that provides nothing, a view (a row per action, with the screen it opens or the operation it calls) or a store (a row per table, with the transitions of a machine over one of its columns, or its number of states when there are more than three lines) |
| a box with a tab | another package: on the left, one that uses something declared here, with what in it does; on the right, one whose contracts the views call, a row each |
| a dotted frame | a `sketch`: its goal, its functions and its checks |
| a solid arrow | a call (`uses`, `net(…)`, `@calls`), a write or a read, labelled with the operation or the tables |
| a dashed arrow | a component provides this contract too, besides the one it's drawn in |
| a dotted line | a check between two things, named by its entry: `reference(…)` between providers, a provider against the `linearizable:` model of its contract, or (with no arrow) an invariant that ties two things together |
| a dashed line with ✕ | a prohibition: `never_uses(A, B)` |
| a chip | a named promise: an entry of `laws`, `invariants`, `rules`, `budgets` or `formula`, on what it's about. Dashed, it holds for some of the contract's providers only |

Records, enums, types and units aren't drawn: an operation's signature names them. Something
from another package is drawn when the package calls, writes or makes a promise about it,
labelled with its package and showing only the operations or tables reached. The components
that provide a contract are drawn in it whichever package they're in.

Use from outside is drawn too. Another package that calls, writes or reads something declared
here is one box on the left, with a line to each operation it calls; past a dozen lines, one to
each contract, whose label in the text form lists the operations. A table that other packages
also write says which, since an invariant on it is theirs to keep as well.

An operation's row ends with what it returns: `Order or CheckoutError` for a
`Result<Order, CheckoutError>`, `ok` for `()`, and `or none` for an `Option`.

Where a promise sits follows from the spec:

- **`laws`** over an interface (`p: Pricer`) sit on it and bind every provider but those in
  `except`. One that binds a single provider of several is drawn on that provider. Over a component (`s: Shop`), they bind that component and sit on the contract
  whose operation they call. Over neither, they go by the operations they name.
- **`formula C.op`** binds `C` and sits on the contract of `op`. `reference(X.op, …)` is also
  a dotted line from `C` to `X`, labelled with the entry's name; the text form adds the
  tolerance or `stderr`.
- **`invariants`** and **`budgets`** sit on the tables and operations they name. An invariant
  that names one row of each of two things is a dotted line between them. One over a single
  store sits on the table it claims something of, not the one it only ranges over: `for o in
  db.orders: count(db.outbox where …) == 1` is about `outbox`.
- **`rules`**: `never_uses(A, B)` is a line. Any other rule sits on what it names that's drawn.

Whatever has nothing to sit on is a note under the map, with `open` questions, `free` choices
and what a sketch skips. A component that nothing links to or promises anything about is listed
by name under the map instead of taking a box. So everything the package names shows somewhere.

Each contract has a **promise table**: a row per entry, under its block's conditions, and a
column per provider, marked where the entry binds it. The text form and `--html` print it, and
an editor shows it under the map for the contract the cursor is in. Where the map can't fit
every chip, it counts the rest and the table has them all.

Columns follow the calls: a caller is left of what it calls, as close as it can be, and stores
and externals come last. Within a column things are in the order they're declared (views
aside: see below). What's linked to nothing else goes below. A box, row or promise is red when `assay check` reports an
error or warning in it.

#### Views

A package's views are laid out as a sitemap, left of everything they call.

- **A column per step.** The ways in come first: the `@entry` views, and any that another
  package opens. In a package with no `@entry`, they're the views no other view opens. A view's
  column is the fewest `@opens` steps from there. It's drawn once, beside the view that opens
  it first, level with that action where there's room. Views one screen opens are in the order
  of its actions, whichever file each is in. The text form is the same tree, indented,
  and says `opened by:` for each.
- **Not reached.** A view no steps lead to is listed under the map with that heading. It may be
  red (`L011`) or not: two views that only open each other aren't reported.
- **What a row says.** An action ends with the screen it opens (`→ OrderDetails`) or the
  operation it calls (`OrderApi.cancel`), after its `@when` if there's room. A view's `uses`
  follows its name: `Products · ProductApi`.
- **Who may open it** is beside the name: its `@requires`, or the first permission and how many
  others would do (`MANAGE_ORDERS +1`). What's cut short is whole in the tooltip and the text.
- **Lines on selection.** The lines for opening a screen aren't drawn, since each row names its
  screen. Nor are calls from views when there are more than a dozen. An editor shows both for
  the view or action the cursor is in.
- **One box for an API.** When views call more than six contracts of one other package, those
  are one box for it, with a row per contract and what it requires. A contract that something
  other than a view uses, or that a promise is about, keeps its own frame.

### The system map

`--view system` draws the whole project with the same marks; in VS Code, the **System** button
shows it, and clicking a box leads to that package's contract map. A box is a subsystem,
or a package that belongs to none, with its components, contracts and screens, and how many
promises and findings it has. Subsystems are stacked in the order of the `layers(…)` rule, with
the packages that use them on the left, and stores and externals on the right.

A line stands for every use of its kind between two boxes: contracts called or provided, tables
written or read. It names up to two and counts more; the text form lists them all. A line from a
lower layer to a higher one is red. `never_uses(A, B)` and `only_via(A, B, via: […])` between
subsystems are lines as well, and any other rule about a subsystem is a chip on it. A store
shows only the tables that more than one box writes.

The map is drawn when the project has subsystems, or when its packages use each other or a
store or external in common. Otherwise each package's own map says everything.

### Flows

`--view flow` follows one thing through the screens. The contract map says which screens there
are and what opens them; a flow says what happens when somebody does something there. There's
one per `machine` whose enum some view's `@when` or action is about, named after the record it's
over: `machine OrderStatus for db.Order.status` is the flow of `Order`. In VS Code, **Flow**
shows the one the cursor is about, and a list beside it has the others.

Nothing is written for it. It joins what views, operations and the machine already say:

| Mark | Means |
|---|---|
| a frame | a screen |
| a rounded box in it | a status the thing is in while you're on that screen |
| an arrow between statuses | a transition of the machine, named after the actions that do it: those offered in the first status whose operation has the second in its `@to`. Where the second is in another screen, so are you |
| an arrow between screens | an action that `@opens` the other |
| a dashed arrow with `?` | something the spec leaves out (below) |
| `✗ cancel()`, red | the action is offered in that status, but its operation is refused (`L007`) |
| a red frame | a screen nothing opens (`L011`) |

- **Where a status goes.** A screen holds the thing when a `param` is a record with a field of
  the enum. A status is drawn in the one whose own `@when` says it's shown then, or else in the
  one with the most actions about it. A status on no screen is in a dashed frame that says so.
- **Other screens.** On the left are screens that don't hold it but lead to one that does, or
  create one. Below are the others that hold it, such as a page for returning an order's lines.
- **Status stays the same.** The foot of a screen lists the actions whose operation needs a
  status (`@from`) and doesn't change it. Those that aren't about its status are counted.

A `?` marks one of two gaps: a transition that no action on a screen does, where the tooltip and
the text form name an operation that could; or an action that calls something from a screen on
the left or below, after which nothing says where you are. A gap isn't a finding (a background job may
make the transition), so it isn't red and `assay check` doesn't report it.

Formats, for the maps and flows: `text`, `json`, `svg` and `--html`, but not `dot` or `mermaid`.

## 18. Formatting

`assay fmt [paths] [--check]` lays every spec out one way, in place; `--check` only lists the
files that would change. Editors run the same formatter (Format Document). Since layout never
changes what a spec means (§3), the formatter is free to choose it. It keeps comments and the
author's line breaks, except that it joins an attribute's arguments, a `fn`'s parameters, and
attributes written on lines of their own onto what they describe, and then:

- indents four spaces per level: one inside each `{`, `(` or `[` (brackets opened on one line
  count once), and one more for a line that continues a clause (an operator, an attribute);
- uses single spaces: no column alignment, no trailing spaces;
- keeps at most one blank line, and none just inside `{` or `}`; an empty body is `{}`;
- starts and ends a body that spans lines on lines of its own, and opens a one-line body
  with more than one member, one member per line;
- starts an entry's `where` on an indented line of its own, so it can't be read as a filter,
  and then each of that entry's other qualifiers too, so they read as a list below the
  property;
- wraps a line over 100 characters:
  - a long header puts its attributes on indented lines below its name (and its `{` on a
    line of its own);
  - a `fn` whose signature alone is too long puts its parameters one per line;
  - a long entry puts its qualifiers (`given`, `under`, `tol`, `except`, `because`) one per
    line below its property;
  - a long property breaks before its outermost operators, the loosest first (`then`, `=>`,
    `||`, `&&`, comparisons, `+` and `-`, then `*`, `/` and `%`), as many pieces to a line as
    fit, and a piece still too long breaks again at the next level;
  - a long list in braces goes one element per line;
  - a long `||` or `&&` formula in brackets (or argument list) breaks before its operators
    (after its commas).

```
long_entry_name: p.price(o with { right: Call }, m)
    - p.price(o with { right: Put }, m)
    == m.spot
    given o.right = Call
    where m.vol > 0.1
    tol abs(1e-9)
```

A file with syntax errors isn't formatted. The formatted file is parsed again and must give
the same tree; if it wouldn't, the file is left as it is.
