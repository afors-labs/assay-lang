select case when expired({{ option.expiry }}) then 'Expired' end as err, price as value
from mc({{ option.right }}, {{ option.strike }}, {{ option.expiry }}, {{ market.spot }}, {{ market.rate }}, {{ market.vol }}, {{ paths }}, {{ seed }})
