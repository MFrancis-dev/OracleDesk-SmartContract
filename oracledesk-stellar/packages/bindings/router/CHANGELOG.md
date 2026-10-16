# Changelog

## 0.3.0

- Added `create_and_reveal` / `agent_create_and_reveal` and the new
  `ResolutionSpec` variants (`CategoricalSigners`, `Scalar`) and config types
  from #6/#7; regenerated from source.

Breaking interface changes (from `interface-manifest check`):

- type ChainArgs: removed
- type SigArgs: removed
- type TraceArgs: definition changed

## 0.2.0

- **Breaking:** `buy_and_publish_trace` no longer takes `action: string`; it is now a deprecated wrapper returning `TradeTraceResult` and using `TraceAction::Buy` with unbounded price and the current ledger timestamp as deadline.
- **Breaking:** the trace `action` is a typed `TraceAction` union (`Buy`, `Sell`, `Other`, …) rather than `string`.
- Added `trade_and_publish_trace` with `Side`, `TradeBounds`, typed `TraceArgs` (optional chained and signed publishing) and `TradeTraceResult`.
- Added `agent_trade_and_publish_trace` for trades routed through a verified treasury.
- Added errors `ActionMismatch` (6), `InvalidTradeResult` (7) and `TreasuryMismatch` (8), and the `TradeTraced` event.

## 0.1.0

Initial versioned interface manifest and semantic compatibility baseline.
