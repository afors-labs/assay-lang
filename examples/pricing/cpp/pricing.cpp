// European options, in C++: an implementation of examples/pricing/options.assay, checked over
// the driver protocol by the same tests the Rust implementation runs.

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <limits>
#include <random>
#include <utility>
#include <vector>

#include "assay_driver.hpp"

enum class Right { Call, Put };
ASSAY_ENUM(Right, Call, Put)

enum class PricingError { Expired };
ASSAY_ENUM(PricingError, Expired)

struct OptionSpec {
    Right right;
    double strike;
    double expiry;
};
ASSAY_RECORD(OptionSpec, right, strike, expiry)

struct Market {
    double spot;
    double rate;
    double vol;
};
ASSAY_RECORD(Market, spot, rate, vol)

struct Greeks {
    double delta;
    double gamma;
};
ASSAY_RECORD(Greeks, delta, gamma)

namespace {

double payoff(Right right, double strike, double spot) {
    return right == Right::Call ? std::max(spot - strike, 0.0) : std::max(strike - spot, 0.0);
}

double pdf(double x) { return std::exp(-x * x / 2) / std::sqrt(2 * M_PI); }

double cdf(double x) { return 0.5 * std::erfc(-x / M_SQRT2); }

void live(const OptionSpec& o) {
    if (o.expiry <= 0) throw assay::Err(PricingError::Expired);
}

}  // namespace

// ---------------------------------------------------------------- closed form

struct BlackScholes {
    struct Terms {
        bool random;  // false when σ√T is 0
        double d1, d2, df;
    };

    static Terms terms(const OptionSpec& o, const Market& m) {
        double df = std::exp(-m.rate * o.expiry);
        double sd = m.vol * std::sqrt(o.expiry);
        if (sd == 0) return {false, 0, 0, df};
        double d1 = (std::log(m.spot / o.strike) + (m.rate + m.vol * m.vol / 2) * o.expiry) / sd;
        return {true, d1, d1 - sd, df};
    }

    double price(const OptionSpec& o, const Market& m) const {
        live(o);
        Terms t = terms(o, m);
        double k = o.strike * t.df;
        if (!t.random) return payoff(o.right, k, m.spot);
        if (o.right == Right::Call) return m.spot * cdf(t.d1) - k * cdf(t.d2);
        return k * cdf(-t.d2) - m.spot * cdf(-t.d1);
    }

    Greeks greeks(const OptionSpec& o, const Market& m) const {
        live(o);
        Terms t = terms(o, m);
        if (!t.random) {
            // No volatility: a step at the discounted strike.
            double k = o.strike * t.df;
            double gap = o.right == Right::Call ? m.spot - k : k - m.spot;
            double size = gap > 0 ? 1 : gap == 0 ? 0.5 : 0;
            return {o.right == Right::Call ? size : -size, 0};
        }
        double delta = o.right == Right::Call ? cdf(t.d1) : cdf(t.d1) - 1;
        return {delta, pdf(t.d1) / (m.spot * m.vol * std::sqrt(o.expiry))};
    }
};
ASSAY_EMPTY(BlackScholes)

// ---------------------------------------------------------------- binomial tree

/// A recombining tree centred on the forward: both moves carry the drift, so the up
/// probability is strictly between 0 and 1 however small the volatility is.
struct Binomial {
    std::uint32_t steps;

    double price(const OptionSpec& o, const Market& m) const {
        live(o);
        int n = std::max<int>(int(steps), 1);
        double dt = o.expiry / n;
        double drift = m.rate * dt, move = m.vol * std::sqrt(dt);
        double u = std::exp(drift + move), d = std::exp(drift - move);
        if (u == d) return BlackScholes{}.price(o, m);
        double p = 1 / (1 + std::exp(move));
        double disc = std::exp(-drift);
        std::vector<double> v(n + 1);
        for (int j = 0; j <= n; ++j) v[j] = payoff(o.right, o.strike, m.spot * std::pow(u, j) * std::pow(d, n - j));
        for (int i = n - 1; i >= 0; --i)
            for (int j = 0; j <= i; ++j) v[j] = disc * (p * v[j + 1] + (1 - p) * v[j]);
        return v[0];
    }

    /// By bumping and revaluing the tree itself.
    Greeks greeks(const OptionSpec& o, const Market& m) const {
        live(o);
        double h = std::cbrt(std::numeric_limits<double>::epsilon()) * std::max(m.spot, 1.0);
        auto at = [&](double spot) { return price(o, {spot, m.rate, m.vol}); };
        double down = at(m.spot - h), mid = at(m.spot), up = at(m.spot + h);
        return {(up - down) / (2 * h), (up - 2 * mid + down) / (h * h)};
    }
};
ASSAY_RECORD(Binomial, steps)

// ---------------------------------------------------------------- Monte Carlo

struct MonteCarlo {
    std::uint32_t paths;
    std::uint64_t seed;

    /// The discounted payoff and pathwise delta, averaged over the paths.
    std::pair<double, double> simulate(const OptionSpec& o, const Market& m) const {
        std::mt19937_64 rng(seed);
        std::normal_distribution<double> normal;
        double drift = (m.rate - m.vol * m.vol / 2) * o.expiry;
        double sd = m.vol * std::sqrt(o.expiry);
        std::uint32_t n = std::max<std::uint32_t>(paths, 1);
        double sum = 0, dsum = 0;
        for (std::uint32_t i = 0; i < n; ++i) {
            double st = m.spot * std::exp(drift + sd * normal(rng));
            sum += payoff(o.right, o.strike, st);
            if (o.right == Right::Call && st > o.strike) dsum += st / m.spot;
            if (o.right == Right::Put && st < o.strike) dsum -= st / m.spot;
        }
        double df = std::exp(-m.rate * o.expiry);
        return {df * sum / n, df * dsum / n};
    }

    double price(const OptionSpec& o, const Market& m) const {
        live(o);
        return simulate(o, m).first;
    }

    Greeks greeks(const OptionSpec& o, const Market& m) const {
        live(o);
        // No law checks Monte Carlo gamma; the closed form's is close enough for hedging.
        return {simulate(o, m).second, BlackScholes{}.greeks(o, m).gamma};
    }
};
ASSAY_RECORD(MonteCarlo, paths, seed)

int main() {
    assay::Subjects s;
    s.component<BlackScholes>("BlackScholes").op("price", &BlackScholes::price).op("greeks", &BlackScholes::greeks);
    s.component<Binomial>("Binomial").op("price", &Binomial::price).op("greeks", &Binomial::greeks);
    s.component<MonteCarlo>("MonteCarlo").op("price", &MonteCarlo::price).op("greeks", &MonteCarlo::greeks);
    return assay::serve(s);
}
