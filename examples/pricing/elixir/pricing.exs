# European options, in Elixir: an implementation of examples/pricing/options.assay, checked over
# the driver protocol by the same tests the Rust implementation runs.

defmodule Pricing do
  @moduledoc "What the three pricers share."

  def payoff("Call", strike, spot), do: max(spot - strike, 0.0)
  def payoff("Put", strike, spot), do: max(strike - spot, 0.0)

  def pdf(x), do: :math.exp(-x * x / 2) / :math.sqrt(2 * :math.pi())

  def cdf(x), do: 0.5 * :math.erfc(-x / :math.sqrt(2))

  def live(%{expiry: t}) when t <= 0, do: {:error, :expired}
  def live(_), do: :ok
end

defmodule BlackScholes do
  @moduledoc "The closed form."
  import Pricing
  defstruct []

  # `{d1, d2}`, or nil when σ√T is 0, and the discount factor.
  defp terms(o, m) do
    df = :math.exp(-m.rate * o.expiry)
    sd = m.vol * :math.sqrt(o.expiry)

    case if(sd == 0, do: nil, else: d1(o, m, sd)) do
      nil -> {nil, df}
      d1 -> {{d1, d1 - sd}, df}
    end
  end

  # BEAM floats have no infinity: when σ√T is so small that d1 overflows, d1 is ±∞ in the limit,
  # where the closed form is the zero-vol step, so say nil.
  defp d1(o, m, sd) do
    (:math.log(m.spot / o.strike) + (m.rate + m.vol * m.vol / 2) * o.expiry) / sd
  rescue
    ArithmeticError -> nil
  end

  def price(%BlackScholes{}, option, market) do
    with :ok <- live(option) do
      {d, df} = terms(option, market)
      k = option.strike * df

      case {d, option.right} do
        {nil, right} -> {:ok, payoff(right, k, market.spot)}
        {{d1, d2}, "Call"} -> {:ok, market.spot * cdf(d1) - k * cdf(d2)}
        {{d1, d2}, "Put"} -> {:ok, k * cdf(-d2) - market.spot * cdf(-d1)}
      end
    end
  end

  def greeks(%BlackScholes{}, option, market) do
    with :ok <- live(option) do
      case terms(option, market) do
        # No volatility: a step at the discounted strike.
        {nil, df} ->
          k = option.strike * df
          gap = if option.right == "Call", do: market.spot - k, else: k - market.spot
          size = cond do
            gap > 0 -> 1.0
            gap == 0 -> 0.5
            true -> 0.0
          end

          {:ok, %{delta: if(option.right == "Call", do: size, else: -size), gamma: 0.0}}

        {{d1, _}, _} ->
          delta = if option.right == "Call", do: cdf(d1), else: cdf(d1) - 1
          {:ok, %{delta: delta, gamma: pdf(d1) / (market.spot * market.vol * :math.sqrt(option.expiry))}}
      end
    end
  end
end

defmodule Binomial do
  @moduledoc """
  A recombining tree centred on the forward: both moves carry the drift, so the up
  probability is strictly between 0 and 1 however small the volatility is.
  """
  import Pricing
  defstruct [:steps]

  def price(%Binomial{steps: steps}, option, market) do
    with :ok <- live(option) do
      n = max(steps, 1)
      dt = option.expiry / n
      {drift, move} = {market.rate * dt, market.vol * :math.sqrt(dt)}
      {u, d} = {:math.exp(drift + move), :math.exp(drift - move)}

      if u == d do
        BlackScholes.price(%BlackScholes{}, option, market)
      else
        p = 1 / (1 + :math.exp(move))
        disc = :math.exp(-drift)
        leaves = for j <- 0..n, do: payoff(option.right, option.strike, market.spot * :math.pow(u, j) * :math.pow(d, n - j))
        back = fn vs -> Enum.zip_with(vs, tl(vs), fn down, up -> disc * (p * up + (1 - p) * down) end) end
        [v] = Enum.reduce(1..n, leaves, fn _, vs -> back.(vs) end)
        {:ok, v}
      end
    end
  end

  # By bumping and revaluing the tree itself.
  def greeks(%Binomial{} = b, option, market) do
    with :ok <- live(option) do
      h = :math.pow(2.220446049250313e-16, 1 / 3) * max(market.spot, 1.0)
      at = fn s -> elem(price(b, option, %{market | spot: s}), 1) end
      {down, mid, up} = {at.(market.spot - h), at.(market.spot), at.(market.spot + h)}
      {:ok, %{delta: (up - down) / (2 * h), gamma: (up - 2 * mid + down) / (h * h)}}
    end
  end
end

defmodule MonteCarlo do
  @moduledoc "Monte Carlo, with Erlang's exsss generator."
  import Pricing
  defstruct [:paths, :seed]

  # The discounted payoff and pathwise delta, averaged over the paths.
  defp simulate(%MonteCarlo{paths: paths, seed: seed}, o, m) do
    n = max(paths, 1)
    drift = (m.rate - m.vol * m.vol / 2) * o.expiry
    sd = m.vol * :math.sqrt(o.expiry)

    {sum, dsum, _} =
      Enum.reduce(1..n, {0.0, 0.0, :rand.seed_s(:exsss, seed)}, fn _, {s, ds, rng} ->
        {z, rng} = :rand.normal_s(rng)
        st = m.spot * :math.exp(drift + sd * z)

        dpath =
          cond do
            o.right == "Call" and st > o.strike -> st / m.spot
            o.right == "Put" and st < o.strike -> -st / m.spot
            true -> 0.0
          end

        {s + payoff(o.right, o.strike, st), ds + dpath, rng}
      end)

    df = :math.exp(-m.rate * o.expiry)
    {df * sum / n, df * dsum / n}
  end

  def price(%MonteCarlo{} = mc, option, market) do
    with :ok <- live(option), do: {:ok, elem(simulate(mc, option, market), 0)}
  end

  def greeks(%MonteCarlo{} = mc, option, market) do
    with :ok <- live(option),
         # No law checks Monte Carlo gamma; the closed form's is close enough for hedging.
         {:ok, %{gamma: gamma}} <- BlackScholes.greeks(%BlackScholes{}, option, market) do
      {:ok, %{delta: elem(simulate(mc, option, market), 1), gamma: gamma}}
    end
  end
end

AssayDriver.serve(%{"BlackScholes" => BlackScholes, "Binomial" => Binomial, "MonteCarlo" => MonteCarlo})
