-- European options, in SQL (DuckDB): the macros the queries share. The driver runs this
-- once per process.

create macro payoff(option_right, strike, spot) as
    case when option_right = 'Call' then greatest(spot - strike, 0) else greatest(strike - spot, 0) end;

create macro pdf(x) as exp(-x * x / 2) / sqrt(2 * pi());

-- The standard normal CDF to double precision (Hart 1968, as given by West 2005).
create macro cdf_tail(a) as
    case
        when a > 37 then 0
        when a < 7.07106781186547 then exp(-a * a / 2)
            * ((((((0.0352624965998911 * a + 0.700383064443688) * a + 6.37396220353165) * a
                + 33.912866078383) * a + 112.079291497871) * a + 221.213596169931) * a + 220.206867912376)
            / (((((((0.0883883476483184 * a + 1.75566716318264) * a + 16.064177579207) * a
                + 86.7807322029461) * a + 296.564248779674) * a + 637.333633378831) * a
                + 793.826512519948) * a + 440.413735824752)
        else exp(-a * a / 2) / (a + 1 / (a + 2 / (a + 3 / (a + 4 / (a + 0.65))))) / 2.506628274631
    end;
create macro cdf(x) as case when x > 0 then 1 - cdf_tail(abs(x)) else cdf_tail(abs(x)) end;

create macro expired(expiry) as expiry <= 0;

-- ---------------------------------------------------------------- closed form

-- d1, d2, the discounted strike and σ√T; d1 and d2 are null when σ√T is 0.
create macro bs_terms(strike, expiry, spot, rate, vol) as table
    select d1, d1 - sd as d2, k, sd
    from (
        select sd, strike * exp(-rate * expiry) as k,
               (ln(spot / strike) + (rate + vol * vol / 2) * expiry) / nullif(sd, 0) as d1
        from (select vol * sqrt(expiry) as sd)
    );

create macro bs_price(option_right, strike, expiry, spot, rate, vol) as (
    select case
        when sd = 0 then payoff(option_right, k, spot)
        when option_right = 'Call' then spot * cdf(d1) - k * cdf(d2)
        else k * cdf(-d2) - spot * cdf(-d1)
    end
    from bs_terms(strike, expiry, spot, rate, vol)
);

create macro bs_greeks(option_right, strike, expiry, spot, rate, vol) as table
    select
        case
            when sd > 0 and option_right = 'Call' then cdf(d1)
            when sd > 0 then cdf(d1) - 1
            -- No volatility: a step at the discounted strike.
            when option_right = 'Call' then (sign(spot - k) + 1) / 2
            else -(sign(k - spot) + 1) / 2
        end as delta,
        case when sd > 0 then pdf(d1) / (spot * vol * sqrt(expiry)) else 0 end as gamma
    from bs_terms(strike, expiry, spot, rate, vol);

-- ---------------------------------------------------------------- binomial tree

-- A recombining tree centred on the forward: both moves carry the drift, so the up
-- probability p is strictly between 0 and 1 however small the volatility is. Summed over the
-- leaves instead of rolled back: leaf j (j up moves) weighs C(n, j) p^j (1 - p)^(n - j), with
-- ln C(n, j) as a running sum. With no spread between the moves there is no tree (p is null).
create macro tree_price(option_right, strike, expiry, spot, rate, vol, steps) as (
    with tree as (
        select n, u, d, case when u > d then 1 / (1 + exp(move)) end as p
        from (
            select n, move, exp(drift + move) as u, exp(drift - move) as d
            from (
                select n, rate * expiry / n as drift, vol * sqrt(expiry / n) as move
                from (select greatest(steps, 1) as n)
            )
        )
    ),
    leaf as (
        select j, payoff(option_right, strike, spot * pow(u, j) * pow(d, n - j)) as leaf_value,
               sum(case when j = 0 then 0 else ln((n - j + 1)::double / j) end) over (order by j) as ln_choose,
               n, p
        from tree, generate_series(0, greatest(steps, 1)) as g(j)
    )
    select case
        when (select p from tree) is null then bs_price(option_right, strike, expiry, spot, rate, vol)
        else exp(-rate * expiry)
            * (select sum(leaf_value * exp(ln_choose + j * ln(p) + (n - j) * ln(1 - p))) from leaf)
    end
);

-- The bump for finite differences: ∛ε, scaled by the spot.
create macro bump(spot) as cbrt(2.220446049250313e-16) * greatest(spot, 1);

-- ---------------------------------------------------------------- Monte Carlo

-- A uniform in [0, 1) from the seed and a counter: a hash, so no draw depends on the order
-- rows are made in.
create macro uniform(seed, i) as (hash(seed::ubigint, i) >> 11)::double / 9007199254740992;

-- The discounted payoff and pathwise delta, averaged over the paths; normals by Box–Muller.
-- An expired option has no paths to run: its price is an error, whatever `paths` says.
create macro mc(option_right, strike, expiry, spot, rate, vol, paths, seed) as table
    with draw as (
        select uniform(seed, 2 * i) as u1, uniform(seed, 2 * i + 1) as u2
        from generate_series(1, case when expired(expiry) then 1 else greatest(paths, 1) end) as g(i)
    ),
    path as (
        select spot * exp((rate - vol * vol / 2) * expiry
                          + vol * sqrt(expiry) * sqrt(-2 * ln(1 - u1)) * cos(2 * pi() * u2)) as st
        from draw
    )
    select exp(-rate * expiry) * avg(payoff(option_right, strike, st)) as price,
           exp(-rate * expiry) * avg(case
               when option_right = 'Call' and st > strike then st / spot
               when option_right = 'Put' and st < strike then -st / spot
               else 0
           end) as delta
    from path;
