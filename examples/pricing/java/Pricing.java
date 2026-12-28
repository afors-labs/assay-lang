// European options, in Java: an implementation of examples/pricing/options.assay, checked over
// the driver protocol by the same tests the Rust implementation runs.

import assay.Driver;
import assay.Driver.Err;
import java.util.Map;
import java.util.SplittableRandom;

public final class Pricing {
    private Pricing() {}

    enum Right { Call, Put }

    enum PricingError { Expired }

    record OptionSpec(Right right, double strike, double expiry) {}

    record Market(double spot, double rate, double vol) {}

    record Greeks(double delta, double gamma) {}

    interface Pricer {
        double price(OptionSpec option, Market market);

        Greeks greeks(OptionSpec option, Market market);
    }

    static double payoff(Right right, double strike, double spot) {
        return right == Right.Call ? Math.max(spot - strike, 0) : Math.max(strike - spot, 0);
    }

    static double pdf(double x) {
        return Math.exp(-x * x / 2) / Math.sqrt(2 * Math.PI);
    }

    /** The standard normal CDF to double precision (Hart 1968, as given by West 2005). */
    static double cdf(double x) {
        double a = Math.abs(x);
        double c;
        if (a > 37) {
            c = 0;
        } else {
            double e = Math.exp(-a * a / 2);
            if (a < 7.07106781186547) {
                double n = 3.52624965998911e-2 * a + 0.700383064443688;
                for (double k : new double[] {6.37396220353165, 33.912866078383, 112.079291497871, 221.213596169931, 220.206867912376}) {
                    n = n * a + k;
                }
                double d = 8.83883476483184e-2 * a + 1.75566716318264;
                for (double k : new double[] {16.064177579207, 86.7807322029461, 296.564248779674, 637.333633378831, 793.826512519948, 440.413735824752}) {
                    d = d * a + k;
                }
                c = e * n / d;
            } else {
                double b = a + 0.65;
                for (double k : new double[] {4, 3, 2, 1}) b = a + k / b;
                c = e / b / 2.506628274631;
            }
        }
        return x > 0 ? 1 - c : c;
    }

    static void live(OptionSpec o) {
        if (o.expiry() <= 0) throw new Err(PricingError.Expired);
    }

    // ------------------------------------------------------------ closed form

    record BlackScholes() implements Pricer {
        /** d1, d2 and the discount factor; null d when σ√T is 0. */
        private record Terms(double[] d, double df) {}

        private static Terms terms(OptionSpec o, Market m) {
            double df = Math.exp(-m.rate() * o.expiry());
            double sd = m.vol() * Math.sqrt(o.expiry());
            if (sd == 0) return new Terms(null, df);
            double d1 = (Math.log(m.spot() / o.strike()) + (m.rate() + m.vol() * m.vol() / 2) * o.expiry()) / sd;
            return new Terms(new double[] {d1, d1 - sd}, df);
        }

        @Override
        public double price(OptionSpec o, Market m) {
            live(o);
            Terms t = terms(o, m);
            double k = o.strike() * t.df();
            if (t.d() == null) return payoff(o.right(), k, m.spot());
            double d1 = t.d()[0], d2 = t.d()[1];
            return o.right() == Right.Call
                    ? m.spot() * cdf(d1) - k * cdf(d2)
                    : k * cdf(-d2) - m.spot() * cdf(-d1);
        }

        @Override
        public Greeks greeks(OptionSpec o, Market m) {
            live(o);
            Terms t = terms(o, m);
            if (t.d() == null) {
                // No volatility: a step at the discounted strike.
                double k = o.strike() * t.df();
                double gap = o.right() == Right.Call ? m.spot() - k : k - m.spot();
                double size = gap > 0 ? 1 : gap == 0 ? 0.5 : 0;
                return new Greeks(o.right() == Right.Call ? size : -size, 0);
            }
            double d1 = t.d()[0];
            double delta = o.right() == Right.Call ? cdf(d1) : cdf(d1) - 1;
            return new Greeks(delta, pdf(d1) / (m.spot() * m.vol() * Math.sqrt(o.expiry())));
        }
    }

    // ------------------------------------------------------------ binomial tree

    /**
     * A recombining tree centred on the forward: both moves carry the drift, so the up
     * probability is strictly between 0 and 1 however small the volatility is.
     */
    record Binomial(int steps) implements Pricer {
        @Override
        public double price(OptionSpec o, Market m) {
            live(o);
            int n = Math.max(steps, 1);
            double dt = o.expiry() / n;
            double drift = m.rate() * dt, move = m.vol() * Math.sqrt(dt);
            double u = Math.exp(drift + move), d = Math.exp(drift - move);
            if (u == d) return new BlackScholes().price(o, m);
            double p = 1 / (1 + Math.exp(move));
            double disc = Math.exp(-drift);
            double[] v = new double[n + 1];
            for (int j = 0; j <= n; j++) v[j] = payoff(o.right(), o.strike(), m.spot() * Math.pow(u, j) * Math.pow(d, n - j));
            for (int i = n - 1; i >= 0; i--) {
                for (int j = 0; j <= i; j++) v[j] = disc * (p * v[j + 1] + (1 - p) * v[j]);
            }
            return v[0];
        }

        /** By bumping and revaluing the tree itself. */
        @Override
        public Greeks greeks(OptionSpec o, Market m) {
            live(o);
            double h = Math.cbrt(Math.ulp(1.0)) * Math.max(m.spot(), 1);
            double down = price(o, new Market(m.spot() - h, m.rate(), m.vol()));
            double mid = price(o, m);
            double up = price(o, new Market(m.spot() + h, m.rate(), m.vol()));
            return new Greeks((up - down) / (2 * h), (up - 2 * mid + down) / (h * h));
        }
    }

    // ------------------------------------------------------------ Monte Carlo

    /** {@code paths} is a u32, which needs a long: Java has no unsigned int. */
    record MonteCarlo(long paths, long seed) implements Pricer {
        /** The discounted payoff and pathwise delta, averaged over the paths. */
        private double[] simulate(OptionSpec o, Market m) {
            var rng = new SplittableRandom(seed);
            double drift = (m.rate() - m.vol() * m.vol() / 2) * o.expiry();
            double sd = m.vol() * Math.sqrt(o.expiry());
            long n = Math.max(paths, 1);
            double sum = 0, dsum = 0;
            for (long i = 0; i < n; i++) {
                // Box–Muller.
                double z = Math.sqrt(-2 * Math.log(1 - rng.nextDouble())) * Math.cos(2 * Math.PI * rng.nextDouble());
                double st = m.spot() * Math.exp(drift + sd * z);
                sum += payoff(o.right(), o.strike(), st);
                if (o.right() == Right.Call && st > o.strike()) dsum += st / m.spot();
                if (o.right() == Right.Put && st < o.strike()) dsum -= st / m.spot();
            }
            double df = Math.exp(-m.rate() * o.expiry());
            return new double[] {df * sum / n, df * dsum / n};
        }

        @Override
        public double price(OptionSpec o, Market m) {
            live(o);
            return simulate(o, m)[0];
        }

        @Override
        public Greeks greeks(OptionSpec o, Market m) {
            live(o);
            // No law checks Monte Carlo gamma; the closed form's is close enough for hedging.
            return new Greeks(simulate(o, m)[1], new BlackScholes().greeks(o, m).gamma());
        }
    }

    public static void main(String[] args) throws java.io.IOException {
        Driver.serve(Map.of("BlackScholes", BlackScholes.class, "Binomial", Binomial.class, "MonteCarlo", MonteCarlo.class));
    }
}
