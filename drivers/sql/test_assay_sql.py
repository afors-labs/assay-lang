"""Tests for assay_sql: `python3 -m unittest` in this directory. The end-to-end tests need the
`duckdb` package and are skipped without it."""

import os
import tempfile
import unittest

from assay_sql import Panic, handle, prepare, shape

try:
    import duckdb  # noqa: F401

    HAVE_DUCKDB = True
except ImportError:
    HAVE_DUCKDB = False


class Prepare(unittest.TestCase):
    def test_placeholders_become_typed_parameters(self):
        sql, types, args = prepare(
            "select {{ option.strike }} * {{ steps }}, {{ option.right }}, {{ steps }}",
            {"steps": 3, "option": {"strike": 1.5, "right": "Call"}},
        )
        self.assertEqual(sql, "select ($1::DOUBLE) * ($2::BIGINT), ($3::VARCHAR), ($2::BIGINT)")
        self.assertEqual(types, ("DOUBLE", "BIGINT", "VARCHAR"))
        self.assertEqual(args, ["1.5", "3", "'Call'"])

    def test_values(self):
        _, types, args = prepare(
            "{{ a }} {{ b }} {{ c }} {{ d }} {{ e }}", {"a": 2**64 - 1, "b": "it's", "c": None, "d": True, "e": [1]}
        )
        self.assertEqual(types, ("UBIGINT", "VARCHAR", "NULL", "BOOLEAN", "JSON"))
        self.assertEqual(args, [str(2**64 - 1), "'it''s'", "NULL", "true", "'[1]'"])

    def test_a_missing_name_is_a_panic(self):
        with self.assertRaisesRegex(Panic, "option.strike"):
            prepare("select {{ option.strike }}", {"option": {}})

    def test_non_finite_numbers_cant_be_sent(self):
        with self.assertRaises(Panic):
            prepare("select {{ x }}", {"x": float("inf")})


class Shape(unittest.TestCase):
    def test_value_column(self):
        self.assertEqual(shape({"err": None, "value": 2.5}), {"ok": 2.5})

    def test_columns_are_a_record(self):
        self.assertEqual(shape({"err": None, "delta": 0.5, "gamma": 0.1}), {"ok": {"delta": 0.5, "gamma": 0.1}})

    def test_err(self):
        self.assertEqual(shape({"err": "Expired", "value": None}), {"err": "Expired"})

    def test_non_finite_results_panic(self):
        with self.assertRaises(Panic):
            shape({"value": float("nan")})


@unittest.skipUnless(HAVE_DUCKDB, "needs duckdb")
class EndToEnd(unittest.TestCase):
    def setUp(self):
        from assay_sql import Subject

        self.dir = tempfile.TemporaryDirectory()
        files = {
            "setup.sql": "create macro twice(x) as 2 * x;",
            "Book.total.sql": "select twice({{ scale }}) * {{ x }} as value",
            "Book.first.sql": "select case when {{ n }} = 0 then 'Empty' end as err, {{ n }} as a, 'b' as b",
            "Book.many.sql": "select 1 as value union all select 2",
            "Book.broken.sql": "select no_such_function() as value",
        }
        for name, text in files.items():
            with open(os.path.join(self.dir.name, name), "w") as f:
                f.write(text)
        subject = Subject(self.dir.name)
        self.call = lambda op, **args: handle(lambda: subject, {"component": "Book", "params": {"scale": 3}, "op": op, "args": args})

    def tearDown(self):
        self.dir.cleanup()

    def test_calls(self):
        self.assertEqual(self.call("total", x=1.5), {"ok": 9.0})
        self.assertEqual(self.call("total", x=2.0), {"ok": 12.0})
        self.assertEqual(self.call("first", n=2), {"ok": {"a": 2, "b": "b"}})
        self.assertEqual(self.call("first", n=0), {"err": "Empty"})

    def test_panics(self):
        self.assertIn("2 rows", self.call("many")["panic"])
        self.assertIn("no_such_function", self.call("broken")["panic"])
        self.assertIn("no query `Book.nope.sql`", self.call("nope")["panic"])

    def test_handshake(self):
        self.assertEqual(handle(None, {"protocol": 1}), {"protocol": 1})


if __name__ == "__main__":
    unittest.main()
