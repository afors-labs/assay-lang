select case when expired({{ option.expiry }}) then 'Expired' end as err,
       tree_price({{ option.right }}, {{ option.strike }}, {{ option.expiry }}, {{ market.spot }}, {{ market.rate }}, {{ market.vol }}, {{ steps }}) as value
