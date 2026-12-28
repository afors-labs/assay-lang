"""The SQL side of Assay's driver protocol (spec/bindings/driver.md), for DuckDB.

A subject is a directory of queries, one per operation, named `Component.op.sql` (a sketch's
function: `op.sql`), in the style of dbt models: the request's values are placed into the
query wherever it says `{{ name }}`, as typed parameters (each query is prepared once). A parameter or argument is `{{ steps }}`,
a record's field `{{ option.strike }}`. Numbers arrive as `DOUBLE`, or as integers when the
spec sends them so; strings and enum variants as text; anything else as `JSON`.

The query returns one row:
  - a column `value` is the operation's result; otherwise the row's columns are the fields of
    the record it returns;
  - a column `err` that isn't null is the spec's `Err(err)` instead.
Anything else, such as an error the query raises or a result that isn't one row, is a `panic`
reply, which fails the check with the message.

An optional `setup.sql` runs once per process, so the queries can share macros
(`create macro payoff(...) as ...`). Each process has its own in-memory database.

    python3 assay_sql.py DIR

Needs the `duckdb` package (`pip install duckdb`).
"""

import json
import math
import os
import re
import sys

PROTOCOL = 1
PLACEHOLDER = re.compile(r"\{\{\s*([A-Za-z_][A-Za-z0-9_]*(?:\.[A-Za-z_][A-Za-z0-9_]*)*)\s*\}\}")


class Panic(Exception):
    pass


def literal(value):
    """A JSON value as a SQL literal, with its type: `(text, type)`."""
    if value is None:
        return "NULL", "NULL"
    if isinstance(value, bool):
        return ("true" if value else "false"), "BOOLEAN"
    if isinstance(value, int):
        if -(2**63) <= value < 2**63:
            return str(value), "BIGINT"
        return str(value), "UBIGINT" if 0 <= value < 2**64 else "HUGEINT"
    if isinstance(value, float):
        if not math.isfinite(value):
            raise Panic(f"can't send {value}")
        return repr(value), "DOUBLE"
    if isinstance(value, str):
        return "'" + value.replace("'", "''") + "'", "VARCHAR"
    return "'" + json.dumps(value).replace("'", "''") + "'", "JSON"


def lookup(values, path):
    v = values
    for part in path.split("."):
        if not isinstance(v, dict) or part not in v:
            raise Panic(f"the query asks for `{{{{ {path} }}}}`, which the request doesn't have")
        v = v[part]
    return v


def prepare(template, values):
    """`template` with each `{{ name }}` replaced by a typed parameter, and the arguments in
    order: `(sql, types, args)`. The types are part of the statement, so a query is prepared
    once per combination of them."""
    order, types, args = {}, [], []

    def param(m):
        path = m.group(1)
        if path not in order:
            text, kind = literal(lookup(values, path))
            order[path] = len(order) + 1
            types.append(kind)
            args.append(text)
        k = order[path]
        return f"${k}" if types[k - 1] == "NULL" else f"(${k}::{types[k - 1]})"

    return PLACEHOLDER.sub(param, template), tuple(types), args


def plain(value):
    """A value DuckDB returned, as JSON can carry it."""
    if isinstance(value, float) and not math.isfinite(value):
        raise Panic(f"the query returned {value}, which JSON can't carry")
    if isinstance(value, (list, tuple)):
        return [plain(v) for v in value]
    if isinstance(value, dict):
        return {str(k): plain(v) for k, v in value.items()}
    if hasattr(value, "isoformat"):
        return value.isoformat()
    if type(value).__name__ == "Decimal":
        return str(value)
    return value


def shape(row):
    """A query's row, by column name, as a protocol reply."""
    if row.get("err") is not None:
        return {"err": plain(row["err"])}
    row = {k: v for k, v in row.items() if k != "err"}
    if "value" in row:
        return {"ok": plain(row["value"])}
    return {"ok": plain(row)}


class Subject:
    def __init__(self, directory):
        import duckdb

        self.duckdb = duckdb
        self.dir = directory
        self.queries = {}
        self.prepared = {}
        # One thread: each process answers one request at a time, and the test harness
        # already runs a process per test thread.
        self.db = duckdb.connect(":memory:", config={"threads": 1})
        setup = os.path.join(directory, "setup.sql")
        if os.path.exists(setup):
            self.db.execute(open(setup).read())

    def query(self, component, op):
        name = f"{component}.{op}" if component else op
        if name not in self.queries:
            path = os.path.join(self.dir, name + ".sql")
            if not os.path.exists(path):
                raise Panic(f"the subject has no query `{name}.sql`")
            self.queries[name] = open(path).read().strip().rstrip(";")
        return self.queries[name]

    def call(self, request):
        values = dict(request.get("params") or {})
        values.update(request.get("args") or {})
        name = f"{request['component']}.{request['op']}" if request["component"] else request["op"]
        sql, types, args = prepare(self.query(request["component"], request["op"]), values)
        try:
            key = (name, types)
            if key not in self.prepared:
                self.prepared[key] = f"q{len(self.prepared)}"
                self.db.execute(f"prepare {self.prepared[key]} as {sql}")
            given = f"({', '.join(args)})" if args else ""
            cursor = self.db.execute(f"execute {self.prepared[key]}{given}")
            rows = cursor.fetchall()
        except self.duckdb.Error as e:
            raise Panic(f"{type(e).__name__}: {e}") from None
        if len(rows) != 1:
            raise Panic(f"the query returned {len(rows)} rows, not one")
        return shape(dict(zip([c[0] for c in cursor.description], rows[0])))


def handle(subject, request):
    """One request's reply."""
    if "protocol" in request:
        return {"protocol": PROTOCOL}
    try:
        return subject().call(request)
    except Panic as e:
        return {"panic": str(e)}
    except Exception as e:  # anything else, the driver's own failures included
        return {"panic": f"{type(e).__name__}: {e}"}


def main():
    if len(sys.argv) != 2:
        sys.exit("usage: assay_sql.py DIR")
    made = []

    def subject():
        if not made:
            made.append(Subject(sys.argv[1]))
        return made[0]

    for line in sys.stdin:
        if not line.strip():
            continue
        try:
            reply = handle(subject, json.loads(line))
        except json.JSONDecodeError as e:
            reply = {"panic": f"invalid JSON request: {e}"}
        sys.stdout.write(json.dumps(reply, allow_nan=False) + "\n")
        sys.stdout.flush()


if __name__ == "__main__":
    main()
