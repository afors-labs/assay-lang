"""The Python side of Assay's driver protocol (spec/bindings/driver.md).

A subject is ordinary Python: dataclasses for records, `enum.Enum` for enums, a class per
component whose constructor takes the component's parameters by name, and a method per
operation whose parameters are named as in the spec. Type hints say how to decode the
arguments. A fallible operation returns its `Ok` value and raises `Err(value)` for its `Err`.

    from assay_driver import Err, serve

    class BlackScholes:
        def price(self, option: OptionSpec, market: Market) -> float:
            if option.expiry <= 0:
                raise Err(PricingError.Expired)
            ...

    if __name__ == "__main__":
        serve({"BlackScholes": BlackScholes})

Anything else the subject raises is a `panic` reply, which fails the check with the message.
"""

import collections.abc
import dataclasses
import datetime
import decimal
import enum
import functools
import json
import math
import os
import sys
import traceback
import types
import typing

PROTOCOL = 1

_UNION_ORIGINS = (typing.Union, types.UnionType) if hasattr(types, "UnionType") else (typing.Union,)
_SEQ_ORIGINS = (list, typing.List, typing.Sequence, collections.abc.Sequence, set, frozenset)


class Err(Exception):
    """Raised by a fallible operation to return the spec's `Err(value)`."""

    def __init__(self, value):
        super().__init__(value)
        self.value = value


class ProtocolError(Exception):
    pass


@functools.lru_cache(maxsize=None)
def _hints(obj):
    """Cached `typing.get_type_hints(obj)`, returning `{}` if `obj` has no annotations."""
    try:
        return typing.get_type_hints(obj)
    except TypeError:
        return {}


def decode(value, hint):
    """A JSON value as the Python type `hint`."""
    if hint is None or hint is typing.Any:
        return value
    origin = typing.get_origin(hint)
    args = typing.get_args(hint)
    if origin in _UNION_ORIGINS:
        rest = [a for a in args if a is not type(None)]
        return None if value is None else decode(value, rest[0] if rest else None)
    if origin in _SEQ_ORIGINS:
        elem = args[0] if args else None
        items = [decode(v, elem) for v in value]
        return items if origin not in (set, frozenset) else origin(items)
    if origin is tuple:
        if len(args) == 2 and args[1] is Ellipsis:
            return tuple(decode(v, args[0]) for v in value)
        if not args or args == ((),):
            return tuple(value)
        return tuple(decode(v, t) for v, t in zip(value, args))
    if origin is dict:
        if len(args) == 2:
            return {decode(k, args[0]): decode(v, args[1]) for k, v in value.items()}
        return dict(value)
    if hint is list:
        return list(value)
    if hint is set:
        return set(value)
    if hint is frozenset:
        return frozenset(value)
    if hint is tuple:
        return tuple(value)
    if hint is dict:
        return dict(value)
    if isinstance(hint, type) and issubclass(hint, enum.Enum):
        if isinstance(value, str):
            return hint[value]
        raise ProtocolError(f"{hint.__name__}: a variant with values ({value}) has no Enum mapping")
    if dataclasses.is_dataclass(hint):
        hints = _hints(hint)
        return hint(**{f.name: decode(value[f.name], hints.get(f.name)) for f in dataclasses.fields(hint)})
    if hint is float:
        return float(value)
    if hint is int:
        return int(value)
    if hint is decimal.Decimal:
        return decimal.Decimal(value)
    if hint is datetime.date:
        return datetime.date.fromisoformat(value)
    return value


def encode(value):
    """A Python value as the protocol writes it."""
    if isinstance(value, enum.Enum):
        return value.name
    if dataclasses.is_dataclass(value) and not isinstance(value, type):
        return {f.name: encode(getattr(value, f.name)) for f in dataclasses.fields(value)}
    if isinstance(value, (list, tuple, set, frozenset)):
        return [encode(v) for v in value]
    if isinstance(value, dict):
        return {str(encode(k)): encode(v) for k, v in value.items()}
    if isinstance(value, decimal.Decimal):
        return str(value)
    if isinstance(value, datetime.date):
        return value.isoformat()
    if isinstance(value, float) and not math.isfinite(value):
        raise ProtocolError(f"returned {value}, which JSON can't carry")
    return value


def _call(fn, given):
    """Calls `fn` with the JSON arguments `given`, decoded by its type hints."""
    target = fn.__init__ if isinstance(fn, type) else getattr(fn, "__func__", fn)
    hints = _hints(target)
    return fn(**{k: decode(v, hints.get(k)) for k, v in given.items()})


def handle(components, request):
    """One request's reply."""
    if "protocol" in request:
        return {"protocol": PROTOCOL}
    name, op = request["component"], request["op"]
    try:
        if (name or op) not in components:
            raise ProtocolError(f"the subject has no {'component' if name else 'function'} `{name or op}`")
        if name:
            cls = components[name]
            subject = _call(cls, request.get("params") or {})
            fn = getattr(subject, op)
        else:
            fn = components[op]
        return {"ok": encode(_call(fn, request.get("args") or {}))}
    except Err as e:
        return {"err": encode(e.value)}
    except Exception as e:  # anything the spec doesn't declare
        tb = traceback.extract_tb(e.__traceback__)
        loc = f" ({os.path.basename(tb[-1].filename)}:{tb[-1].lineno})" if tb else ""
        return {"panic": f"{type(e).__name__}: {e}{loc}"}


def serve(components, stdin=None, stdout=None):
    """Answers requests, one JSON line each, until stdin closes. `components` maps a
    component's name to its class, and a sketch function's name to the function."""
    stdin = stdin or sys.stdin
    out = stdout or sys.stdout
    # Whatever the subject prints goes to stderr, so it can't break the protocol.
    prev_stdout = sys.stdout
    sys.stdout = sys.stderr
    try:
        for line in stdin:
            if not line.strip():
                continue
            try:
                request = json.loads(line)
            except json.JSONDecodeError as e:
                reply = {"panic": f"invalid JSON request: {e}"}
            else:
                reply = handle(components, request)
            try:
                text = json.dumps(reply, allow_nan=False)
            except ValueError as e:
                text = json.dumps({"panic": str(e)})
            out.write(text + "\n")
            out.flush()
    finally:
        sys.stdout = prev_stdout
