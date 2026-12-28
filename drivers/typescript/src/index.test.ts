// Tests for the driver: `npm test` in this directory.

import { strict as assert } from "node:assert";
import { test } from "node:test";

import { encode, Err, handle } from "./index";

type Right = "Call" | "Put";
interface Leg {
    right: Right;
    strike: number;
    lots: number[];
}

class Book {
    constructor(readonly p: { scale: number }) {}
    total(legs: Leg[]): number {
        return this.p.scale * legs.reduce((s, l) => s + l.strike, 0);
    }
    first(legs: Leg[]): Leg {
        if (legs.length === 0) throw new Err("Empty");
        return legs[0];
    }
    async later(x: number, y: number): Promise<number> {
        return x - y;
    }
    broken(): number {
        throw new RangeError("out of range");
    }
    infinite(): number {
        return Infinity;
    }
}

const double = (x: number): number => 2 * x;
const subjects = { Book, double };
const leg: Leg = { right: "Call", strike: 10, lots: [1, 2] };

test("handshake", async () => {
    assert.deepEqual(await handle(subjects, { protocol: 1, package: "p" }), { protocol: 1 });
});

test("a component is built from its params and called", async () => {
    const r = await handle(subjects, { component: "Book", params: { scale: 3 }, op: "total", args: { legs: [leg, leg] } });
    assert.deepEqual(r, { ok: 60 });
});

test("records come back as objects", async () => {
    const r = await handle(subjects, { component: "Book", params: { scale: 1 }, op: "first", args: { legs: [leg] } });
    assert.deepEqual(r, { ok: leg });
});

test("arguments go in the spec's order, and async results are awaited", async () => {
    const r = await handle(subjects, { component: "Book", params: { scale: 1 }, op: "later", args: { x: 5, y: 2 } });
    assert.deepEqual(r, { ok: 3 });
});

test("Err is the spec's error", async () => {
    const r = await handle(subjects, { component: "Book", params: { scale: 1 }, op: "first", args: { legs: [] } });
    assert.deepEqual(r, { err: "Empty" });
});

test("anything else thrown is a panic", async () => {
    const r = await handle(subjects, { component: "Book", params: { scale: 1 }, op: "broken", args: {} });
    assert.ok("panic" in r && r.panic.startsWith("RangeError: out of range"), JSON.stringify(r));
});

test("non-finite numbers can't be sent", async () => {
    const r = await handle(subjects, { component: "Book", params: { scale: 1 }, op: "infinite", args: {} });
    assert.ok("panic" in r && r.panic.includes("Infinity"), JSON.stringify(r));
});

test("sketch functions and unknown names", async () => {
    assert.deepEqual(await handle(subjects, { component: "", op: "double", args: { x: 4 } }), { ok: 8 });
    const r = await handle(subjects, { component: "Nope", op: "x", args: {} });
    assert.ok("panic" in r && r.panic.includes("no component `Nope`"));
});

test("encode", () => {
    assert.deepEqual(encode(new Set([1, 2])), [1, 2]);
    assert.deepEqual(encode(new Map([["a", 1]])), { a: 1 });
    assert.deepEqual(encode(new Date("2026-10-03T00:00:00Z")), "2026-10-03");
    assert.equal(encode(undefined), null);
});
