-- By bumping and revaluing the tree itself.
select case when expired({{ option.expiry }}) then 'Expired' end as err,
       (up - down) / (2 * h) as delta,
       (up - 2 * mid + down) / (h * h) as gamma
from (
    select bump({{ market.spot }}) as h,
           tree_price({{ option.right }}, {{ option.strike }}, {{ option.expiry }}, {{ market.spot }} - bump({{ market.spot }}), {{ market.rate }}, {{ market.vol }}, {{ steps }}) as down,
           tree_price({{ option.right }}, {{ option.strike }}, {{ option.expiry }}, {{ market.spot }}, {{ market.rate }}, {{ market.vol }}, {{ steps }}) as mid,
           tree_price({{ option.right }}, {{ option.strike }}, {{ option.expiry }}, {{ market.spot }} + bump({{ market.spot }}), {{ market.rate }}, {{ market.vol }}, {{ steps }}) as up
)
