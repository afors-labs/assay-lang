/**
 * The TypeScript side of Assay's driver protocol (spec/bindings/driver.md).
 *
 * TypeScript's types are structural and erased, so values need no decoding: a record arrives
 * as a plain object with the spec's field names, an enum variant without values as its name
 * (a string union such as `"Call" | "Put"`), a variant with values as `{ B: … }`, a list as an
 * array, `decimal` and `date` as strings.
 *
 * A component is a class whose constructor takes its parameters as one object, by name. An
 * operation is a method whose parameters come in the spec's order. A fallible operation
 * returns its `Ok` value and throws `new Err(value)` for its `Err`. It may also be `async`.
 *
 *     import { Err, serve } from "assay-driver";
 *
 *     class Binomial {
 *         constructor(readonly p: { steps: number }) {}
 *         price(option: OptionSpec, market: Market): number {
 *             if (option.expiry <= 0) throw new Err("Expired");
 *             …
 *         }
 *     }
 *
 *     serve({ Binomial });
 *
 * Anything else the subject throws is a `panic` reply, which fails the check with the message.
 *
 * Numbers are JavaScript numbers: an integer above 2^53 (a `u64` seed, say) arrives rounded.
 */

import * as readline from "node:readline";

export const PROTOCOL = 1;

/** Thrown by a fallible operation to return the spec's `Err(value)`. */
export class Err<E = unknown> extends Error {
    constructor(readonly value: E) {
        super(`Err(${JSON.stringify(value)})`);
    }
}

// eslint-disable-next-line @typescript-eslint/no-explicit-any
type Ctor = new (params: any) => object;
// eslint-disable-next-line @typescript-eslint/no-explicit-any
type Fn = (...args: any[]) => unknown;

/** A component's class, or a sketch function, by the spec's name. */
export type Subjects = Record<string, Ctor | Fn>;

type Request =
    | { protocol: number; package?: string }
    | { component: string; params?: Record<string, unknown>; op: string; args?: Record<string, unknown> };

type Reply = { protocol: number } | { ok: unknown } | { err: unknown } | { panic: string };

/** A value as the protocol writes it: sets and arrays as arrays, maps as objects. */
export function encode(value: unknown): unknown {
    if (typeof value === "number" && !Number.isFinite(value)) {
        throw new Error(`returned ${value}, which JSON can't carry`);
    }
    if (typeof value === "bigint") return Number(value);
    if (value instanceof Set || Array.isArray(value)) return [...value].map(encode);
    if (value instanceof Map) {
        return Object.fromEntries([...value].map(([k, v]) => [String(encode(k)), encode(v)]));
    }
    if (value instanceof Date) return value.toISOString().slice(0, 10);
    if (value !== null && typeof value === "object") {
        return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, encode(v)]));
    }
    return value === undefined ? null : value;
}

function isClass(f: Ctor | Fn): f is Ctor {
    return /^class[\s{]/.test(Function.prototype.toString.call(f));
}

/** One request's reply. */
export async function handle(subjects: Subjects, request: Request): Promise<Reply> {
    if ("protocol" in request) return { protocol: PROTOCOL };
    const { component, op } = request;
    const args = Object.values(request.args ?? {});
    try {
        const found = subjects[component || op];
        if (found === undefined) {
            throw new Error(`the subject has no ${component ? "component" : "function"} \`${component || op}\``);
        }
        let result: unknown;
        if (component) {
            if (!isClass(found)) throw new Error(`\`${component}\` is not a class`);
            const subject = new found(request.params ?? {}) as Record<string, unknown>;
            const method = subject[op];
            if (typeof method !== "function") throw new Error(`${component} has no method \`${op}\``);
            result = await (method as Fn).apply(subject, args);
        } else {
            result = await (found as Fn)(...args);
        }
        return { ok: encode(result) };
    } catch (e) {
        if (e instanceof Err) return { err: encode(e.value) };
        return { panic: describe(e) };
    }
}

function describe(e: unknown): string {
    if (!(e instanceof Error)) return `threw ${JSON.stringify(e)}`;
    const at = e.stack?.split("\n").find((l) => /^\s+at /.test(l))?.trim();
    const where = at?.match(/([^/\\(]+:\d+):\d+\)?$/)?.[1];
    return `${e.name}: ${e.message}${where ? ` (${where})` : ""}`;
}

/**
 * Answers requests, one JSON line each, until stdin closes. `subjects` maps a component's name
 * to its class, and a sketch function's name to the function.
 */
export async function serve(subjects: Subjects): Promise<void> {
    const out = process.stdout;
    // Whatever the subject logs goes to stderr, so it can't break the protocol.
    console.log = console.error;
    console.info = console.error;
    const lines = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
    for await (const line of lines) {
        if (!line.trim()) continue;
        let reply: Reply;
        try {
            reply = await handle(subjects, JSON.parse(line) as Request);
        } catch (e) {
            reply = { panic: `invalid JSON request: ${describe(e)}` };
        }
        out.write(JSON.stringify(reply) + "\n");
    }
}
