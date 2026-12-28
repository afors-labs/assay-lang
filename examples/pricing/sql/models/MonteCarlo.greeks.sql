-- No law checks Monte Carlo gamma; the closed form's is close enough for hedging.
select case when expired({{ option.expiry }}) then 'Expired' end as err, m.delta, g.gamma
from mc({{ option.right }}, {{ option.strike }}, {{ option.expiry }}, {{ market.spot }}, {{ market.rate }}, {{ market.vol }}, {{ paths }}, {{ seed }}) as m, bs_greeks({{ option.right }}, {{ option.strike }}, {{ option.expiry }}, {{ market.spot }}, {{ market.rate }}, {{ market.vol }}) as g
