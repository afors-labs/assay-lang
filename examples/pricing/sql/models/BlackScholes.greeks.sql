select case when expired({{ option.expiry }}) then 'Expired' end as err, delta, gamma
from bs_greeks({{ option.right }}, {{ option.strike }}, {{ option.expiry }}, {{ market.spot }}, {{ market.rate }}, {{ market.vol }})
