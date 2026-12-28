"""European options, in Python: an implementation of examples/pricing/options.assay, checked
over the driver protocol by the same tests the Rust implementation runs."""

import enum
import math
import os
import sys
from dataclasses import dataclass

import numpy as np

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../../drivers/python"))
from assay_driver import Err, serve  # noqa: E402


class Right(enum.Enum):
    Call = "Call"
    Put = "Put"


class PricingError(enum.Enum):
    Expired = "Expired"


@dataclass
class OptionSpec:
    right: Right
    strike: float
    expiry: float


@dataclass
class Market:
    spot: float
    rate: float
    vol: float


@dataclass
class Greeks:
    delta: float
    gamma: float


def payoff(right, strike, spot):
    """Works on floats and on numpy arrays of spots."""
    return np.maximum(spot - strike, 0.0) if right is Right.Call else np.maximum(strike - spot, 0.0)


def norm_cdf(x):
    return 0.5 * math.erfc(-x / math.sqrt(2.0))


def norm_pdf(x):
    return math.exp(-x * x / 2.0) / math.sqrt(2.0 * math.pi)


def live(option):
    if option.expiry <= 0.0:
        raise Err(PricingError.Expired)


class BlackScholes:
    def _terms(self, o, m):
        df = math.exp(-m.rate * o.expiry)
        sd = m.vol * math.sqrt(o.expiry)
        if sd == 0.0:
            return None, df
        d1 = (math.log(m.spot / o.strike) + (m.rate + m.vol * m.vol / 2.0) * o.expiry) / sd
        return (d1, d1 - sd), df

    def price(self, option: OptionSpec, market: Market) -> float:
        live(option)
        d, df = self._terms(option, market)
        k = option.strike * df
        if d is None:
            return float(payoff(option.right, k, market.spot))
        d1, d2 = d
        if option.right is Right.Call:
            return market.spot * norm_cdf(d1) - k * norm_cdf(d2)
        return k * norm_cdf(-d2) - market.spot * norm_cdf(-d1)

    def greeks(self, option: OptionSpec, market: Market) -> Greeks:
        live(option)
        d, df = self._terms(option, market)
        if d is None:
            k = option.strike * df
            gap = market.spot - k if option.right is Right.Call else k - market.spot
            size = 1.0 if gap > 0 else 0.5 if gap == 0 else 0.0
            return Greeks(size if option.right is Right.Call else -size, 0.0)
        d1 = d[0]
        delta = norm_cdf(d1) if option.right is Right.Call else norm_cdf(d1) - 1.0
        gamma = norm_pdf(d1) / (market.spot * market.vol * math.sqrt(option.expiry))
        return Greeks(delta, gamma)


class Binomial:
    """A recombining tree centred on the forward: both moves carry the drift, so the up
    probability is strictly between 0 and 1 however small the volatility is."""

    def __init__(self, steps: int):
        self.steps = steps

    def price(self, option: OptionSpec, market: Market) -> float:
        live(option)
        n = max(self.steps, 1)
        dt = option.expiry / n
        drift, move = market.rate * dt, market.vol * math.sqrt(dt)
        u, d = math.exp(drift + move), math.exp(drift - move)
        if u == d:
            return BlackScholes().price(option, market)
        p = 1.0 / (1.0 + math.exp(move))
        disc = math.exp(-drift)
        j = np.arange(n + 1)
        v = payoff(option.right, option.strike, market.spot * u ** j * d ** (n - j))
        for i in range(n, 0, -1):
            v = disc * (p * v[1 : i + 1] + (1.0 - p) * v[:i])
        return float(v[0])

    def greeks(self, option: OptionSpec, market: Market) -> Greeks:
        live(option)
        h = np.finfo(float).eps ** (1 / 3) * max(market.spot, 1.0)

        def at(spot):
            return self.price(option, Market(spot, market.rate, market.vol))

        down, mid, up = at(market.spot - h), at(market.spot), at(market.spot + h)
        return Greeks((up - down) / (2 * h), (up - 2 * mid + down) / (h * h))


class MonteCarlo:
    def __init__(self, paths: int, seed: int):
        self.paths = paths
        self.seed = seed

    def _simulate(self, o, m):
        z = np.random.default_rng(self.seed).standard_normal(max(self.paths, 1))
        st = m.spot * np.exp((m.rate - m.vol * m.vol / 2.0) * o.expiry + m.vol * math.sqrt(o.expiry) * z)
        df = math.exp(-m.rate * o.expiry)
        if o.right is Right.Call:
            dpath = np.where(st > o.strike, st / m.spot, 0.0)
        else:
            dpath = np.where(st < o.strike, -st / m.spot, 0.0)
        return df * float(payoff(o.right, o.strike, st).mean()), df * float(dpath.mean())

    def price(self, option: OptionSpec, market: Market) -> float:
        live(option)
        return self._simulate(option, market)[0]

    def greeks(self, option: OptionSpec, market: Market) -> Greeks:
        live(option)
        return Greeks(self._simulate(option, market)[1], 0.0)


if __name__ == "__main__":
    serve({"BlackScholes": BlackScholes, "Binomial": Binomial, "MonteCarlo": MonteCarlo})
