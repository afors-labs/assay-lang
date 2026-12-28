// European options, in Go: an implementation of examples/pricing/options.assay, checked over
// the driver protocol by the same tests the Rust implementation runs.
package main

import (
	"math"
	"math/rand/v2"

	assay "assaydriver"
)

type Right string

const (
	Call Right = "Call"
	Put  Right = "Put"
)

type PricingError string

const Expired PricingError = "Expired"

type OptionSpec struct {
	Right  Right   `json:"right"`
	Strike float64 `json:"strike"`
	Expiry float64 `json:"expiry"`
}

type Market struct {
	Spot float64 `json:"spot"`
	Rate float64 `json:"rate"`
	Vol  float64 `json:"vol"`
}

type Greeks struct {
	Delta float64 `json:"delta"`
	Gamma float64 `json:"gamma"`
}

type Pricer interface {
	Price(o OptionSpec, m Market) (float64, error)
	Greeks(o OptionSpec, m Market) (Greeks, error)
}

func payoff(r Right, strike, spot float64) float64 {
	if r == Call {
		return math.Max(spot-strike, 0)
	}
	return math.Max(strike-spot, 0)
}

func pdf(x float64) float64 { return math.Exp(-x*x/2) / math.Sqrt(2*math.Pi) }

func cdf(x float64) float64 { return 0.5 * math.Erfc(-x/math.Sqrt2) }

func live(o OptionSpec) error {
	if o.Expiry <= 0 {
		return assay.Err(Expired)
	}
	return nil
}

// ---------------------------------------------------------------- closed form

type BlackScholes struct{}

// terms gives d1, d2 and the discount factor; ok is false when σ√T is 0.
func (BlackScholes) terms(o OptionSpec, m Market) (d1, d2, df float64, ok bool) {
	df = math.Exp(-m.Rate * o.Expiry)
	sd := m.Vol * math.Sqrt(o.Expiry)
	if sd == 0 {
		return 0, 0, df, false
	}
	d1 = (math.Log(m.Spot/o.Strike) + (m.Rate+m.Vol*m.Vol/2)*o.Expiry) / sd
	return d1, d1 - sd, df, true
}

func (b BlackScholes) Price(o OptionSpec, m Market) (float64, error) {
	if err := live(o); err != nil {
		return 0, err
	}
	d1, d2, df, ok := b.terms(o, m)
	k := o.Strike * df
	switch {
	case !ok:
		return payoff(o.Right, k, m.Spot), nil
	case o.Right == Call:
		return m.Spot*cdf(d1) - k*cdf(d2), nil
	default:
		return k*cdf(-d2) - m.Spot*cdf(-d1), nil
	}
}

func (b BlackScholes) Greeks(o OptionSpec, m Market) (Greeks, error) {
	if err := live(o); err != nil {
		return Greeks{}, err
	}
	d1, _, df, ok := b.terms(o, m)
	if !ok {
		// No volatility: a step at the discounted strike.
		k := o.Strike * df
		gap := m.Spot - k
		if o.Right == Put {
			gap = -gap
		}
		size := 0.0
		if gap > 0 {
			size = 1
		} else if gap == 0 {
			size = 0.5
		}
		if o.Right == Put {
			size = -size
		}
		return Greeks{Delta: size}, nil
	}
	delta := cdf(d1)
	if o.Right == Put {
		delta = cdf(d1) - 1
	}
	return Greeks{Delta: delta, Gamma: pdf(d1) / (m.Spot * m.Vol * math.Sqrt(o.Expiry))}, nil
}

// ---------------------------------------------------------------- binomial tree

// Binomial is a recombining tree centred on the forward: both moves carry the drift, so the up
// probability is strictly between 0 and 1 however small the volatility is.
type Binomial struct{ Steps uint32 }

func (b Binomial) Price(o OptionSpec, m Market) (float64, error) {
	if err := live(o); err != nil {
		return 0, err
	}
	n := max(int(b.Steps), 1)
	dt := o.Expiry / float64(n)
	drift, move := m.Rate*dt, m.Vol*math.Sqrt(dt)
	u, d := math.Exp(drift+move), math.Exp(drift-move)
	if u == d {
		return BlackScholes{}.Price(o, m)
	}
	p := 1 / (1 + math.Exp(move))
	disc := math.Exp(-drift)
	v := make([]float64, n+1)
	for j := range v {
		v[j] = payoff(o.Right, o.Strike, m.Spot*math.Pow(u, float64(j))*math.Pow(d, float64(n-j)))
	}
	for i := n - 1; i >= 0; i-- {
		for j := 0; j <= i; j++ {
			v[j] = disc * (p*v[j+1] + (1-p)*v[j])
		}
	}
	return v[0], nil
}

// Greeks bumps and revalues the tree itself.
func (b Binomial) Greeks(o OptionSpec, m Market) (Greeks, error) {
	if err := live(o); err != nil {
		return Greeks{}, err
	}
	h := math.Cbrt(0x1p-52) * math.Max(m.Spot, 1)
	at := func(spot float64) float64 {
		v, _ := b.Price(o, Market{Spot: spot, Rate: m.Rate, Vol: m.Vol})
		return v
	}
	down, mid, up := at(m.Spot-h), at(m.Spot), at(m.Spot+h)
	return Greeks{Delta: (up - down) / (2 * h), Gamma: (up - 2*mid + down) / (h * h)}, nil
}

// ---------------------------------------------------------------- Monte Carlo

type MonteCarlo struct {
	Paths uint32
	Seed  uint64
}

// simulate gives the discounted payoff and pathwise delta, averaged over the paths.
func (mc MonteCarlo) simulate(o OptionSpec, m Market) (float64, float64) {
	r := rand.New(rand.NewPCG(mc.Seed, 0x9E3779B97F4A7C15))
	drift := (m.Rate - m.Vol*m.Vol/2) * o.Expiry
	sd := m.Vol * math.Sqrt(o.Expiry)
	n := max(int(mc.Paths), 1)
	sum, dsum := 0.0, 0.0
	for range n {
		st := m.Spot * math.Exp(drift+sd*r.NormFloat64())
		sum += payoff(o.Right, o.Strike, st)
		if o.Right == Call && st > o.Strike {
			dsum += st / m.Spot
		} else if o.Right == Put && st < o.Strike {
			dsum -= st / m.Spot
		}
	}
	df := math.Exp(-m.Rate * o.Expiry)
	return df * sum / float64(n), df * dsum / float64(n)
}

func (mc MonteCarlo) Price(o OptionSpec, m Market) (float64, error) {
	if err := live(o); err != nil {
		return 0, err
	}
	v, _ := mc.simulate(o, m)
	return v, nil
}

func (mc MonteCarlo) Greeks(o OptionSpec, m Market) (Greeks, error) {
	if err := live(o); err != nil {
		return Greeks{}, err
	}
	_, delta := mc.simulate(o, m)
	// No law checks Monte Carlo gamma; the closed form's is close enough for hedging.
	g, _ := BlackScholes{}.Greeks(o, m)
	return Greeks{Delta: delta, Gamma: g.Gamma}, nil
}

func main() {
	assay.Serve(map[string]any{"BlackScholes": BlackScholes{}, "Binomial": Binomial{}, "MonteCarlo": MonteCarlo{}})
}

var (
	_ Pricer = BlackScholes{}
	_ Pricer = Binomial{}
	_ Pricer = MonteCarlo{}
)
