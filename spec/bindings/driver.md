# Driver protocol

How the checks reach a subject written in a language with no binding of its own. The tests are
the Rust ones `assay emit rust` writes, unchanged. In place of the code under test, a harness
crate holds generated proxies: each operation sends a request to a process that runs the
subject, and the process sends back the result. Generators, shrinking, tolerances and verdicts
stay in Rust. The subject only has to answer calls.

## Setting it up

```sh
assay emit rust spec.assay --crate NAME --driver "python3 subject.py" --out DIR/src/lib.rs
assay test spec.assay --crate-dir DIR
```

`DIR` is a crate named `NAME`, with `assay-runtime` as its only dependency. The proxies
(`--driver`) are the [Rust binding](rust.md)'s stubs, with every body replaced by a call to the
subject. Records and enums also derive serde's traits, through `assay_runtime::serde`.
`ASSAY_DRIVER` replaces the command for one run. Planting a fault in a copy of the subject
needs no rebuild.

[examples/pricing/python](../../examples/pricing/python) is a worked example: the pricing spec
implemented with numpy, checked by the same 15 tests as the Rust implementation.

## Messages

The command runs with `sh -c` in the crate's directory. It reads requests from stdin and
writes replies to stdout, each one JSON object on one line. Each test thread starts its own
process on first use and keeps it, so a subject never sees two requests at once.

```text
→ {"protocol":1,"package":"examples::pricing::options"}
← {"protocol":1}
→ {"component":"Binomial","params":{"steps":100},"op":"price","args":{"option":{…},"market":{…}}}
← {"ok":10.45}
```

| Reply | Meaning |
|---|---|
| `{"protocol":1}` | the answer to the handshake, the first request. Any other version fails the check |
| `{"ok": value}` | the operation returned `value` (a fallible one: its `Ok`) |
| `{"err": value}` | a fallible operation returned `Err(value)` |
| `{"panic": "message"}` | the subject raised something the spec doesn't declare. The check fails with the message, and the next call starts a new process |

A request names the component (`""` for a sketch's function), its parameters by name, the
operation and its arguments by the spec's parameter names. The subject builds the component
from its parameters on each call. Anything else is also a failure, and the report names the
cause:
- a reply that isn't JSON, or has none of `ok`, `err` or `panic`;
- a value that doesn't decode as the spec's type;
- an `err` from an operation that can't fail;
- a process that exits.

Components with a store or externals aren't driven yet. Their proxies are `todo!()`.

## Values

| Spec | JSON |
|---|---|
| numbers, `bool` | numbers, `true` / `false`; non-finite numbers can't be sent, and a subject that returns one has raised |
| `string`, `id` | strings |
| `decimal` | a string, `"12.34"` (exact) |
| `date` | a string, `"2026-10-03"` |
| `record R { f: T }` | an object by field name, `{"f": …}` |
| `enum`: a variant without values | its name, `"Call"` |
| `enum`: `B(T)` / `B(T, U)` / `C { f: T }` | `{"B": …}` / `{"B": [ …, … ]}` / `{"C": {"f": …}}` |
| `List<T>`, `Set<T>`, `(A, B)` | arrays |
| `Map<K, V>` | an object; keys are strings |
| `Option<T>` | `null` or the value |

## Drivers

Each language's side is a small library with no dependencies beyond the language's own (SQL
needs DuckDB). [examples/pricing](../../examples/pricing) implements the pricing spec in
each, with a harness crate per language, and every one passes the same 15 checks.

| Language | Driver | Component | Operation | `Err` |
|---|---|---|---|---|
| Python | [drivers/python](../../drivers/python/assay_driver.py) | class, constructor takes the parameters by name | method; arguments decoded by type hints | `raise Err(v)` |
| TypeScript | [drivers/typescript](../../drivers/typescript/src/index.ts) | class, constructor takes the parameters as one object | method; arguments in order, not decoded (types are erased and structural) | `throw new Err(v)` |
| Java (17+) | [drivers/java](../../drivers/java/src/assay/Driver.java) | `record` of the parameters | public method; arguments decoded by its generic parameter types | `throw new Err(v)` |
| Haskell | [drivers/haskell](../../drivers/haskell/Assay/Driver.hs) | record of the parameters, registered with `component` | function, often a type-class method; arguments decoded by its type (`Callable`) | `Left e` from `Either e a` |
| C++17 | [drivers/cpp](../../drivers/cpp/assay_driver.hpp) | struct of the parameters (`ASSAY_RECORD`) | member function registered with `.op`; arguments decoded by its signature | `throw assay::Err(v)` |
| Go | [drivers/go](../../drivers/go/driver.go) | struct of the parameters (`encoding/json` matches names) | method, the spec's name with a capital (`price` is `Price`); arguments decoded by reflection | `return …, assay.Err(v)`, also wrapped with `%w` |
| Elixir (1.18+) | [drivers/elixir](../../drivers/elixir/assay_driver.ex) | struct module of the parameters | function in that module taking the struct first; values arrive as maps with atom keys | `{:error, reason}`; an atom names a variant (`:expired` is `"Expired"`) |
| Julia | [drivers/julia](../../drivers/julia/AssayDriver.jl) | struct of the parameters | function taking the component first, picked by multiple dispatch; arguments decoded by the method's signature | `throw(Err(v))` |
| SQL (DuckDB) | [drivers/sql](../../drivers/sql/assay_sql.py) | none: its parameters fill `{{ name }}` placeholders | a query per operation, `Component.op.sql`, in the style of dbt models; shared code is macros in `setup.sql` | a non-null `err` column |

In every language but Python, an operation's arguments come in the spec's order, which the
request keeps. Records and enums map the way the language would read JSON anyway: dataclasses,
records, structs or maps, and enums by their variants' names.

What the trials found, for the native bindings to come:
- **Java has no unsigned integers.** A `u32` needs a `long`: the first Java run failed
  `expired` with `paths: 2147483648`, which an `int` can't hold. A `u64` fits a `long` by
  wrapping, as Java's unsigned arithmetic expects.
- **TypeScript rounds integers above 2^53** (a `u64` seed). Distinct seeds can arrive equal.
- **BEAM floats have no infinity.** Where IEEE arithmetic gives ±∞ and lets `cdf` saturate,
  Elixir raises: the first Elixir run failed 10 checks at `vol: 5e-324`, a subnormal that
  makes `d1` overflow. The subject takes the limit itself (the zero-vol step). The protocol
  can't carry non-finite numbers either, so a binding for a language with IEEE floats still
  has to decide what an infinite result means.
- **SQL is the one paradigm the binomial tree doesn't port to as written:** rolling a tree
  back is a loop. The SQL subject sums over the leaves instead (log-binomial weights from a
  window function), which is the same price. DuckDB plans each call afresh, at 10 to 50 ms a
  call, so the SQL trial is the slowest.

### Python

[drivers/python/assay_driver.py](../../drivers/python/assay_driver.py) is the Python side, with
no dependencies:
- records are dataclasses and enums are `enum.Enum`;
- a component is a class whose constructor takes its parameters by name;
- an operation is a method whose parameters are named as in the spec;
- type hints say how to decode arguments;
- a fallible operation returns its `Ok` value and raises `Err(value)` for its `Err`.

```python
from assay_driver import Err, serve

class BlackScholes:
    def price(self, option: OptionSpec, market: Market) -> float:
        if option.expiry <= 0:
            raise Err(PricingError.Expired)
        ...

if __name__ == "__main__":
    serve({"BlackScholes": BlackScholes, "Binomial": Binomial})
```

`print` inside the subject goes to stderr, so it can't break the protocol. Enum variants with
values have no `Enum` mapping yet.
