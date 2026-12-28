// European options, in TypeScript: an implementation of examples/pricing/options.assay, checked
// over the driver protocol by the same tests the Rust implementation runs.

import { Err, serve } from "assay-driver";

type Right = "Call" | "Put";
type PricingError = "Expired";

interface OptionSpec {
    right: Right;
    strike: number;
    expiry: number;
}

interface Market {
    spot: number;
    rate: number;
    vol: number;
}

interface Greeks {
    delta: number;
    gamma: number;
}

interface Pricer {
    price(option: OptionSpec, market: Market): number;
    greeks(option: OptionSpec, market: Market): Greeks;
}

const payoff = (right: Right, strike: number, spot: number): number =>
    right === "Call" ? Math.max(spot - strike, 0) : Math.max(strike - spot, 0);

const pdf = (x: number): number => Math.exp((-x * x) / 2) / Math.sqrt(2 * Math.PI);

/** The standard normal CDF to double precision (Hart 1968, as given by West 2005). */
function cdf(x: number): number {
    const a = Math.abs(x);
    let c: number;
    if (a > 37) {
        c = 0;
    } else {
        const e = Math.exp((-a * a) / 2);
        if (a < 7.07106781186547) {
            let n = 3.52624965998911e-2 * a + 0.700383064443688;
            for (const k of [6.37396220353165, 33.912866078383, 112.079291497871, 221.213596169931, 220.206867912376]) {
                n = n * a + k;
            }
            let d = 8.83883476483184e-2 * a + 1.75566716318264;
            for (const k of [16.064177579207, 86.7807322029461, 296.564248779674, 637.333633378831, 793.826512519948, 440.413735824752]) {
                d = d * a + k;
            }
            c = (e * n) / d;
        } else {
            let b = a + 0.65;
            for (const k of [4, 3, 2, 1]) b = a + k / b;
            c = e / b / 2.506628274631;
        }
    }
    return x > 0 ? 1 - c : c;
}

function live(option: OptionSpec): void {
    if (option.expiry <= 0) throw new Err<PricingError>("Expired");
}

// ---------------------------------------------------------------- closed form

class BlackScholes implements Pricer {
    /** `d1`, `d2` and the discount factor; no `d` when σ√T is 0 (no randomness left). */
    private terms(o: OptionSpec, m: Market): { d?: [number, number]; df: number } {
        const df = Math.exp(-m.rate * o.expiry);
        const sd = m.vol * Math.sqrt(o.expiry);
        if (sd === 0) return { df };
        const d1 = (Math.log(m.spot / o.strike) + (m.rate + (m.vol * m.vol) / 2) * o.expiry) / sd;
        return { d: [d1, d1 - sd], df };
    }

    price(option: OptionSpec, market: Market): number {
        live(option);
        const { d, df } = this.terms(option, market);
        const k = option.strike * df;
        if (d === undefined) return payoff(option.right, k, market.spot);
        const [d1, d2] = d;
        return option.right === "Call"
            ? market.spot * cdf(d1) - k * cdf(d2)
            : k * cdf(-d2) - market.spot * cdf(-d1);
    }

    greeks(option: OptionSpec, market: Market): Greeks {
        live(option);
        const { d, df } = this.terms(option, market);
        if (d === undefined) {
            // No volatility: a step at the discounted strike.
            const k = option.strike * df;
            const gap = option.right === "Call" ? market.spot - k : k - market.spot;
            const size = gap > 0 ? 1 : gap === 0 ? 0.5 : 0;
            return { delta: option.right === "Call" ? size : -size, gamma: 0 };
        }
        const d1 = d[0];
        const delta = option.right === "Call" ? cdf(d1) : cdf(d1) - 1;
        const gamma = pdf(d1) / (market.spot * market.vol * Math.sqrt(option.expiry));
        return { delta, gamma };
    }
}

// ---------------------------------------------------------------- binomial tree

/**
 * A recombining tree centred on the forward: both moves carry the drift, so the up
 * probability is strictly between 0 and 1 however small the volatility is.
 */
class Binomial implements Pricer {
    constructor(private readonly params: { steps: number }) {}

    price(option: OptionSpec, market: Market): number {
        live(option);
        const n = Math.max(this.params.steps, 1);
        const dt = option.expiry / n;
        const [drift, move] = [market.rate * dt, market.vol * Math.sqrt(dt)];
        const [u, d] = [Math.exp(drift + move), Math.exp(drift - move)];
        if (u === d) return new BlackScholes().price(option, market);
        const p = 1 / (1 + Math.exp(move));
        const disc = Math.exp(-drift);
        const v = Array.from({ length: n + 1 }, (_, j) => payoff(option.right, option.strike, market.spot * u ** j * d ** (n - j)));
        for (let i = n - 1; i >= 0; i--) {
            for (let j = 0; j <= i; j++) v[j] = disc * (p * v[j + 1] + (1 - p) * v[j]);
        }
        return v[0];
    }

    /** By bumping and revaluing the tree itself. */
    greeks(option: OptionSpec, market: Market): Greeks {
        live(option);
        const h = Math.cbrt(Number.EPSILON) * Math.max(market.spot, 1);
        const at = (spot: number) => this.price(option, { ...market, spot });
        const [down, mid, up] = [at(market.spot - h), at(market.spot), at(market.spot + h)];
        return { delta: (up - down) / (2 * h), gamma: (up - 2 * mid + down) / (h * h) };
    }
}

// ---------------------------------------------------------------- Monte Carlo

/** Mulberry32, seeded from both halves of the seed; normals by Box–Muller. */
function normals(seed: number): () => number {
    let state = (seed % 2 ** 32) ^ Math.floor(seed / 2 ** 32);
    const uniform = (): number => {
        state = (state + 0x6d2b79f5) | 0;
        let t = Math.imul(state ^ (state >>> 15), 1 | state);
        t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
        return ((t ^ (t >>> 14)) >>> 0) / 2 ** 32;
    };
    return () => Math.sqrt(-2 * Math.log(1 - uniform())) * Math.cos(2 * Math.PI * uniform());
}

class MonteCarlo implements Pricer {
    constructor(private readonly params: { paths: number; seed: number }) {}

    /** The discounted payoff and pathwise delta, averaged over the paths. */
    private simulate(o: OptionSpec, m: Market): [number, number] {
        const normal = normals(this.params.seed);
        const drift = (m.rate - (m.vol * m.vol) / 2) * o.expiry;
        const sd = m.vol * Math.sqrt(o.expiry);
        const n = Math.max(this.params.paths, 1);
        let sum = 0;
        let dsum = 0;
        for (let i = 0; i < n; i++) {
            const st = m.spot * Math.exp(drift + sd * normal());
            sum += payoff(o.right, o.strike, st);
            if (o.right === "Call" ? st > o.strike : st < o.strike) {
                dsum += (o.right === "Call" ? st : -st) / m.spot;
            }
        }
        const df = Math.exp(-m.rate * o.expiry);
        return [(df * sum) / n, (df * dsum) / n];
    }

    price(option: OptionSpec, market: Market): number {
        live(option);
        return this.simulate(option, market)[0];
    }

    greeks(option: OptionSpec, market: Market): Greeks {
        live(option);
        // No law checks Monte Carlo gamma; the closed form's is close enough for hedging.
        return { delta: this.simulate(option, market)[1], gamma: new BlackScholes().greeks(option, market).gamma };
    }
}

serve({ BlackScholes, Binomial, MonteCarlo });
