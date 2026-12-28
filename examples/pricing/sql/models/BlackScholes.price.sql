-- The closed form.
select case when expired({{ option.expiry }}) then 'Expired' end as err,
       bs_price({{ option.right }}, {{ option.strike }}, {{ option.expiry }}, {{ market.spot }}, {{ market.rate }}, {{ market.vol }}) as value
