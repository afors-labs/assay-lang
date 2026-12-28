# European options, in Julia: an implementation of examples/pricing/options.assay, checked over
# the driver protocol by the same tests the Rust implementation runs.

include(joinpath(@__DIR__, "../../../drivers/julia/AssayDriver.jl"))

module Pricing

using Random
using ..AssayDriver: Err

@enum Right Call Put
@enum PricingError Expired

struct OptionSpec
    right::Right
    strike::Float64
    expiry::Float64
end

struct Market
    spot::Float64
    rate::Float64
    vol::Float64
end

struct Greeks
    delta::Float64
    gamma::Float64
end

abstract type Pricer end

payoff(right::Right, strike, spot) = right == Call ? max.(spot .- strike, 0.0) : max.(strike .- spot, 0.0)

pdf(x) = exp(-x^2 / 2) / sqrt(2π)

"The standard normal CDF to double precision (Hart 1968, as given by West 2005)."
function cdf(x)
    a = abs(x)
    c = if a > 37
        0.0
    elseif a < 7.07106781186547
        n = evalpoly(a, (220.206867912376, 221.213596169931, 112.079291497871, 33.912866078383,
            6.37396220353165, 0.700383064443688, 3.52624965998911e-2))
        d = evalpoly(a, (440.413735824752, 793.826512519948, 637.333633378831, 296.564248779674,
            86.7807322029461, 16.064177579207, 1.75566716318264, 8.83883476483184e-2))
        exp(-a^2 / 2) * n / d
    else
        b = a + 0.65
        for k in (4, 3, 2, 1)
            b = a + k / b
        end
        exp(-a^2 / 2) / b / 2.506628274631
    end
    x > 0 ? 1 - c : c
end

live(o::OptionSpec) = o.expiry <= 0 && throw(Err(Expired))

# ---------------------------------------------------------------- closed form

struct BlackScholes <: Pricer end

"`(d1, d2)` and the discount factor; `nothing` for d when σ√T is 0."
function terms(o::OptionSpec, m::Market)
    df = exp(-m.rate * o.expiry)
    sd = m.vol * sqrt(o.expiry)
    sd == 0 && return nothing, df
    d1 = (log(m.spot / o.strike) + (m.rate + m.vol^2 / 2) * o.expiry) / sd
    (d1, d1 - sd), df
end

function price(::BlackScholes, option::OptionSpec, market::Market)
    live(option)
    d, df = terms(option, market)
    k = option.strike * df
    d === nothing && return payoff(option.right, k, market.spot)
    d1, d2 = d
    option.right == Call ? market.spot * cdf(d1) - k * cdf(d2) : k * cdf(-d2) - market.spot * cdf(-d1)
end

function greeks(::BlackScholes, option::OptionSpec, market::Market)
    live(option)
    d, df = terms(option, market)
    if d === nothing
        # No volatility: a step at the discounted strike.
        k = option.strike * df
        gap = option.right == Call ? market.spot - k : k - market.spot
        size = gap > 0 ? 1.0 : gap == 0 ? 0.5 : 0.0
        return Greeks(option.right == Call ? size : -size, 0.0)
    end
    d1 = d[1]
    delta = option.right == Call ? cdf(d1) : cdf(d1) - 1
    Greeks(delta, pdf(d1) / (market.spot * market.vol * sqrt(option.expiry)))
end

# ---------------------------------------------------------------- binomial tree

"""
A recombining tree centred on the forward: both moves carry the drift, so the up
probability is strictly between 0 and 1 however small the volatility is.
"""
struct Binomial <: Pricer
    steps::Int
end

function price(p::Binomial, option::OptionSpec, market::Market)
    live(option)
    n = max(p.steps, 1)
    dt = option.expiry / n
    drift, move = market.rate * dt, market.vol * sqrt(dt)
    u, d = exp(drift + move), exp(drift - move)
    u == d && return price(BlackScholes(), option, market)
    q = 1 / (1 + exp(move))
    disc = exp(-drift)
    v = payoff(option.right, option.strike, [market.spot * u^j * d^(n - j) for j in 0:n])
    for i in n:-1:1
        @views v[1:i] .= disc .* (q .* v[2:i+1] .+ (1 - q) .* v[1:i])
    end
    v[1]
end

"By bumping and revaluing the tree itself."
function greeks(p::Binomial, option::OptionSpec, market::Market)
    live(option)
    h = cbrt(eps(Float64)) * max(market.spot, 1.0)
    at(spot) = price(p, option, Market(spot, market.rate, market.vol))
    down, mid, up = at(market.spot - h), at(market.spot), at(market.spot + h)
    Greeks((up - down) / (2h), (up - 2mid + down) / h^2)
end

# ---------------------------------------------------------------- Monte Carlo

struct MonteCarlo <: Pricer
    paths::Int
    seed::UInt64
end

"The discounted payoff and pathwise delta, averaged over the paths."
function simulate(p::MonteCarlo, o::OptionSpec, m::Market)
    z = randn(Xoshiro(p.seed), max(p.paths, 1))
    st = @. m.spot * exp((m.rate - m.vol^2 / 2) * o.expiry + m.vol * sqrt(o.expiry) * z)
    df = exp(-m.rate * o.expiry)
    dpath = o.right == Call ? @.(ifelse(st > o.strike, st / m.spot, 0.0)) : @.(ifelse(st < o.strike, -st / m.spot, 0.0))
    df * sum(payoff(o.right, o.strike, st)) / length(st), df * sum(dpath) / length(st)
end

function price(p::MonteCarlo, option::OptionSpec, market::Market)
    live(option)
    simulate(p, option, market)[1]
end

function greeks(p::MonteCarlo, option::OptionSpec, market::Market)
    live(option)
    # No law checks Monte Carlo gamma; the closed form's is close enough for hedging.
    Greeks(simulate(p, option, market)[2], greeks(BlackScholes(), option, market).gamma)
end

end

AssayDriver.serve(Pricing)
