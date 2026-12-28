"""Tests for assay_driver: `python3 -m unittest` in this directory."""

import collections.abc
import datetime
import decimal
import enum
import io
import json
import sys
import unittest
from dataclasses import dataclass
from typing import List, Optional, Sequence

from assay_driver import Err, decode, encode, handle, serve


class Right(enum.Enum):
    Call = "Call"
    Put = "Put"


@dataclass
class Leg:
    right: Right
    strike: float
    lots: List[int]
    note: Optional[str] = None


class Book:
    def __init__(self, scale: int):
        self.scale = scale

    def total(self, legs: List[Leg]) -> float:
        return self.scale * sum(l.strike for l in legs)

    def first(self, legs: List[Leg]) -> Leg:
        if not legs:
            raise Err("Empty")
        return legs[0]

    def broken(self) -> float:
        return 1 / 0

    def loud(self) -> float:
        print("not on stdout")
        return float("nan")


class TypedParams:
    def __init__(self, rate: decimal.Decimal, as_of: datetime.date, right: Right):
        self.rate = rate
        self.as_of = as_of
        self.right = right

    def describe(self) -> str:
        return f"{type(self.rate).__name__}:{self.rate}|{type(self.as_of).__name__}:{self.as_of.isoformat()}|{self.right.name}"


@dataclass
class DataclassComponent:
    rate: decimal.Decimal
    as_of: datetime.date
    right: Right

    def describe(self) -> str:
        return f"{type(self.rate).__name__}:{self.rate}|{self.as_of.isoformat()}|{self.right.name}"


def shout(word: str) -> str:
    return word.upper()


COMPONENTS = {
    "Book": Book,
    "TypedParams": TypedParams,
    "DataclassComponent": DataclassComponent,
    "shout": shout,
}
LEG = {"right": "Put", "strike": 2.5, "lots": [1, 2], "note": None}


def call(component, op, params=None, **args):
    return handle(COMPONENTS, {"component": component, "params": params or {}, "op": op, "args": args})


class Values(unittest.TestCase):
    def test_round_trip(self):
        leg = decode(LEG, Leg)
        self.assertEqual(leg, Leg(Right.Put, 2.5, [1, 2], None))
        self.assertEqual(encode(leg), LEG)

    def test_text_forms(self):
        self.assertEqual(decode("12.30", decimal.Decimal), decimal.Decimal("12.30"))
        self.assertEqual(encode(decimal.Decimal("12.30")), "12.30")
        self.assertEqual(decode("2026-10-03", datetime.date), datetime.date(2026, 10, 3))
        self.assertEqual(encode(datetime.date(2026, 10, 3)), "2026-10-03")

    def test_pep604_union_and_containers(self):
        self.assertIsNone(decode(None, decimal.Decimal | None))
        self.assertEqual(decode("1.50", decimal.Decimal | None), decimal.Decimal("1.50"))
        self.assertEqual(
            decode(["1.0", "2.5"], collections.abc.Sequence[decimal.Decimal]),
            [decimal.Decimal("1.0"), decimal.Decimal("2.5")],
        )
        self.assertEqual(
            decode(["Call", "Put"], Sequence[Right]),
            [Right.Call, Right.Put],
        )
        self.assertEqual(decode([1, 2, 3], tuple[int, ...]), (1, 2, 3))
        self.assertEqual(decode(["1.25", "2.50"], tuple[decimal.Decimal, ...]), (decimal.Decimal("1.25"), decimal.Decimal("2.50")))
        self.assertEqual(decode([1, "2026-10-03"], tuple[int, datetime.date]), (1, datetime.date(2026, 10, 3)))
        self.assertEqual(decode([1, 2], tuple), (1, 2))
        self.assertEqual(decode({"a": 1}, dict), {"a": 1})
        self.assertEqual(decode([1, 2], list), [1, 2])
        self.assertEqual(decode([1, 2, 2], set), {1, 2})


class Replies(unittest.TestCase):
    def test_ok_err_and_panic(self):
        self.assertEqual(call("Book", "total", {"scale": 2}, legs=[LEG, LEG]), {"ok": 10.0})
        self.assertEqual(call("Book", "first", {"scale": 1}, legs=[]), {"err": "Empty"})
        self.assertEqual(call("Book", "first", {"scale": 1}, legs=[LEG]), {"ok": LEG})
        self.assertIn("ZeroDivisionError", call("Book", "broken", {"scale": 1})["panic"])

    def test_typed_init_and_dataclass_component_params(self):
        params = {"rate": "0.05", "as_of": "2026-10-03", "right": "Call"}
        self.assertEqual(
            call("TypedParams", "describe", params),
            {"ok": "Decimal:0.05|date:2026-10-03|Call"},
        )
        self.assertEqual(
            call("DataclassComponent", "describe", params),
            {"ok": "Decimal:0.05|2026-10-03|Call"},
        )

    def test_a_sketch_function_has_no_component(self):
        self.assertEqual(call("", "shout", word="hi"), {"ok": "HI"})

    def test_unknown_names_and_non_finite_numbers_panic(self):
        self.assertIn("no component `Nope`", call("Nope", "f")["panic"])
        self.assertIn("can't carry", call("Book", "loud", {"scale": 1})["panic"])

    def test_serve_speaks_lines_restores_stdout_and_handles_bad_json(self):
        requests = [{"protocol": 1, "package": "t"}, {"component": "Book", "params": {"scale": 1}, "op": "loud", "args": {}}]
        raw = "".join(json.dumps(r) + "\n" for r in requests) + "{not json\n"
        out = io.StringIO()
        before_stdout = sys.stdout
        serve(COMPONENTS, io.StringIO(raw), out)
        self.assertIs(sys.stdout, before_stdout)
        lines = out.getvalue().splitlines()
        self.assertEqual(json.loads(lines[0]), {"protocol": 1})
        self.assertIn("panic", json.loads(lines[1]))
        self.assertIn("invalid JSON", json.loads(lines[2])["panic"])
        self.assertEqual(len(lines), 3)


if __name__ == "__main__":
    unittest.main()
