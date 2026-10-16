# Changelog

## 0.1.2

Additive regeneration for categorical (#6), scalar (#7) and dynamic-fee (#9)
support: new categorical/scalar/fee entrypoints and views (`create_categorical_market`,
`buy_cat`, `sell_cat`, `resolve_cat`, `redeem_cat`, `claim_pool_remainder_cat`,
`get_cat_market`, `get_cat_position`, `get_prices_cat`, `create_scalar_market`,
`resolve_scalar`, `get_scalar_meta`, `create_market_with_fees`, `quote_buy_at`,
`current_fee_bps`, `fee_schedule`, `set_default_fee_schedule`, `market_kind`),
new types (`CatMarket`, `CatPosition`, `CatStatus`, `MarketKind`, `FeeSchedule`,
`ScalarMeta`, `CatSignerConfig`, `ScalarPriceConfig`) and appended `MarketStatus`
and `ResolutionSpec` variants. Also refreshes the manifest for already-merged
develop entrypoints and events.

## 0.1.1

Add Error::CollateralShortfall (code 32) for inbound collateral balance-delta verification on create_market and uy (#137).

## 0.1.0

Initial versioned interface manifest and semantic compatibility baseline.

## Unreleased

- Added lifecycle and closure views, closed-position zeroing, closed-market
  transfer guards, batch `Closed` skips, and permissionless position purging.
