import { Buffer } from "buffer";
import { Address } from "@stellar/stellar-sdk";
import {
  AssembledTransaction,
  Client as ContractClient,
  ClientOptions as ContractClientOptions,
  MethodOptions,
  Result,
  Spec as ContractSpec,
} from "@stellar/stellar-sdk/contract";
import type {
  u32,
  i32,
  u64,
  i64,
  u128,
  i128,
  u256,
  i256,
  Option,
  Timepoint,
  Duration,
} from "@stellar/stellar-sdk/contract";
export * from "@stellar/stellar-sdk";
export * as contract from "@stellar/stellar-sdk/contract";
export * as rpc from "@stellar/stellar-sdk/rpc";

if (typeof window !== "undefined") {
  //@ts-ignore Buffer exists
  window.Buffer = window.Buffer || Buffer;
}




export const Errors = {
  1: {message:"NotInitialized"},
  2: {message:"Paused"},
  3: {message:"InvalidFee"},
  4: {message:"InvalidAmount"},
  5: {message:"InvalidProbability"},
  6: {message:"InvalidCloseTime"},
  7: {message:"MarketNotFound"},
  8: {message:"MarketNotOpen"},
  9: {message:"MarketClosed"},
  10: {message:"NotClosedYet"},
  11: {message:"NotFinal"},
  12: {message:"SlippageExceeded"},
  13: {message:"InsufficientShares"},
  14: {message:"InsufficientLiquidity"},
  15: {message:"MarketTooLarge"},
  16: {message:"NothingToRedeem"},
  17: {message:"AlreadyClaimed"},
  18: {message:"Overflow"},
  /**
   * `buy_v2` / `sell_v2` called with `env.ledger().timestamp() > deadline`.
   */
  19: {message:"DeadlineExpired"},
  /**
   * `buy_v2` / `sell_v2` average execution price worse than the limit.
   */
  20: {message:"LimitPriceExceeded"},
  /**
   * A single trade would move the price more than `max_impact_bps`.
   * (Both this and the band reject the whole invocation, so their events,
   * if any, roll back with it — see the note on `BreakerConfig`.)
   */
  21: {message:"PriceImpactTooHigh"},
  /**
   * Cumulative same-ledger movement would exceed `band_bps`.
   */
  22: {message:"PriceBandExceeded"},
  23: {message:"NoPendingWiring"},
  24: {message:"InvalidWiring"},
  /**
   * `accept_admin`/`cancel_admin_transfer` called with nothing proposed.
   */
  25: {message:"NoPendingAdmin"},
  /**
   * A proposed admin handover was not accepted within its `expires_at`.
   */
  26: {message:"PendingAdminExpired"},
  /**
   * `observe` / `twap` asked for a time older than every surviving
   * observation of the market (the ring keeps the most recent 16).
   */
  27: {message:"ObservationTooOld"},
  /**
   * `finalize_market` called before the redemption deadline.
   */
  28: {message:"RedemptionWindowOpen"},
  /**
   * Market already closed by `finalize_market`; redemption is over.
   */
  29: {message:"RedemptionClosed"},
  /**
   * Legacy market created before `SettleState` existed: outstanding shares
   * cannot be reconstructed on-chain, so it has no deadline and cannot be
   * finalized (still fully redeemable).
   */
  30: {message:"NotSupported"},
  /**
   * A batch call carried no ids or more than `MAX_BATCH` of them.
   */
  31: {message:"BatchTooLarge"},
  /**
   * Inbound collateral transfer delivered fewer (or different) units than
   * expected, e.g. a fee-on-transfer or under-delivering token (#137).
   */
  32: {message:"CollateralShortfall"},
  /**
   * Allow-list parameters failed validation (decimals, seed bounds).
   */
  33: {message:"InvalidCollateralParams"},
  34: {message:"ResolverMismatch"},
  35: {message:"NoPendingMarketResolver"},
  36: {message:"MarketResolverNotReady"},
  37: {message:"MarketResolverExpired"},
  38: {message:"OldResolverConsentRequired"},
  /**
   * `create_market` used a token missing from, or disabled in, the
   * admin collateral allow-list (#151).
   */
  39: {message:"CollateralNotAllowed"},
  /**
   * The market was closed out and its remaining value swept.
   */
  40: {message:"MarketClosedOut"},
  41: {message:"InvalidOutcomeIndex"}
}



export interface Config {
  admin: string;
  collateral: string;
  default_fee_bps: u32;
  paused: boolean;
  protocol_fee_share_bps: u32;
  resolver: string;
  treasury: string;
}


export interface Market {
  category: Category;
  /**
 * Unix seconds (ledger timestamp). Trading stops at this time.
 */
close_time: u64;
  creator: string;
  fee_bps: u32;
  /**
 * Trading fees waiting for `sweep_fees`.
 */
fees_accrued: i128;
  /**
 * Creator has withdrawn the pool remainder after finality.
 */
lp_claimed: boolean;
  /**
 * IPFS CID / URI of the question metadata.
 */
meta_uri: string;
  /**
 * sha256 of the canonical question JSON stored off-chain (IPFS), so a
 * client can prove the text it shows is the text that was committed.
 */
question_hash: Buffer;
  reserve_no: i128;
  reserve_yes: i128;
  /**
 * Commitment to how this market will be resolved, fixed at creation so
 * the creator cannot pick favorable resolution rules after seeing
 * trading activity. The resolver contract verifies a revealed spec
 * against this hash before configuring itself for the market. See
 * `docs/adr/0001-resolution-commitment.md`.
 */
resolution_hash: Buffer;
  /**
 * Complete sets in existence == collateral locked for this market.
 */
sets_minted: i128;
  status: MarketStatus;
}

export type DataKey = {tag: "Admin", values: void} | {tag: "PendingAdmin", values: void} | {tag: "Collateral", values: void} | {tag: "Treasury", values: void} | {tag: "Resolver", values: void} | {tag: "PendingResolver", values: void} | {tag: "ResolverSnapshotFrom", values: void} | {tag: "PendingMarketResolver", values: readonly [u64]} | {tag: "PendingTreasury", values: void} | {tag: "DefaultFeeBps", values: void} | {tag: "ProtocolFeeShareBps", values: void} | {tag: "DefaultBreaker", values: void} | {tag: "Paused", values: void} | {tag: "NextId", values: void} | {tag: "DefaultRedeemHorizon", values: void} | {tag: "DefaultLpExpiry", values: void} | {tag: "DefaultBreakerV2", values: void} | {tag: "DefaultOracleBucket", values: void} | {tag: "Market", values: readonly [u64]} | {tag: "Position", values: readonly [u64, string]} | {tag: "Settle", values: readonly [u64]} | {tag: "Oracle", values: readonly [u64]} | {tag: "OracleV2", values: readonly [u64]} | {tag: "Obs", values: readonly [u64, u32]} | {tag: "FeeTerms", values: readonly [u64]} | {tag: "SweepTerms", values: readonly [u64]} | {tag: "LpFees", values: readonly [u64]} | {tag: "Breaker", values: readonly [u64]} | {tag: "BreakerV2", values: readonly [u64]} | {tag: "MarketResolver", values: readonly [u64]} | {tag: "CollateralParams", values: readonly [string]} | {tag: "MarketCollateral", values: readonly [u64]} | {tag: "Locked", values: readonly [string]} | {tag: "Band", values: readonly [u64]} | {tag: "Kind", values: readonly [u64]} | {tag: "CatMarket", values: readonly [u64]} | {tag: "CatPosition", values: readonly [u64, string]} | {tag: "Scalar", values: readonly [u64]} | {tag: "FeeSchedule", values: readonly [u64]} | {tag: "DefaultFeeSchedule", values: void};



/**
 * Fee destination and split, snapshotted per market at creation as a side
 * entry (`DataKey::FeeTerms`) so `Market`'s XDR shape never changes.
 * 
 * Markets created before this entry existed have no `FeeTerms` and keep the
 * legacy behaviour: `sweep_fees` pays whatever `DataKey::Treasury` holds at
 * sweep time, with the protocol keeping 100% of the fee. That fallback is
 * documented in `sweep_fees` and makes the upgrade migration-free.
 */
export interface FeeTerms {
  /**
 * Protocol's share of each trade fee in bps; the rest is the LP's.
 * 0..=BPS. At BPS (the default) the split is exactly today's behaviour.
 */
protocol_share_bps: u32;
  /**
 * Where the protocol's fee share is swept. Frozen at creation: later
 * `set_treasury` calls never redirect fees already earned.
 */
recipient: string;
}


export interface Position {
  no: i128;
  yes: i128;
}




/**
 * Temporary (one ledger) band reference for a market.
 */
export interface BandState {
  ledger_seq: u32;
  ref_price_bps: u32;
}


/**
 * One market's outcome inside a `BatchResult`, in request order.
 */
export interface BatchItem {
  market_id: u64;
  payout: i128;
  status: BatchStatus;
}


export interface CatMarket {
  category: Category;
  close_time: u64;
  creator: string;
  fee_bps: u32;
  fees_accrued: i128;
  lp_claimed: boolean;
  meta_uri: string;
  question_hash: Buffer;
  reserves: Array<i128>;
  resolution_hash: Buffer;
  sets_minted: i128;
  status: CatStatus;
}

export type CatStatus = {tag: "Open", values: void} | {tag: "Resolved", values: readonly [u32]} | {tag: "Void", values: void};

export type Lifecycle = {tag: "Open", values: void} | {tag: "Final", values: void} | {tag: "Closed", values: void};

/**
 * A trade's side and size, for `breaker_check` (issue #373): mirrors
 * `do_buy`/`do_sell`'s own inputs so a preview matches the real call.
 */
export type TradeSide = {tag: "Buy", values: readonly [i128]} | {tag: "Sell", values: readonly [i128]};



/**
 * What the band's reference price tracks (issue #373). `LedgerOpen` is the
 * original, single-ledger-only anchor (see `BreakerConfig`); `Twap(w)`
 * anchors to the market's own `w`-second time-weighted average instead, so
 * walking the price over many ledgers (each individually under
 * `max_impact_bps`) is bounded by `band_bps` from the average rather than
 * resetting every ledger.
 */
export type BandAnchor = {tag: "LedgerOpen", values: void} | {tag: "Twap", values: readonly [u64]};

export type MarketKind = {tag: "Binary", values: void} | {tag: "Categorical", values: readonly [u32]};


export interface MarketView {
  lifecycle: Lifecycle;
  market: Market;
  redeem_deadline: Option<u64>;
}

/**
 * Why a market in a batch call did not settle. `Duplicate` is reserved:
 * ids are validated strictly ascending first, so a duplicate is rejected
 * as `InvalidAmount` before the batch runs and never reaches a skip.
 */
export type SkipReason = {tag: "NotFound", values: void} | {tag: "NotFinal", values: void} | {tag: "NothingToRedeem", values: void} | {tag: "AlreadyClaimed", values: void} | {tag: "NotCreator", values: void} | {tag: "Duplicate", values: void} | {tag: "Closed", values: void};


export interface SweepTerms {
  lp_expiry: LpExpiryPolicy;
  /**
 * Where expired user claims and void rounding dust go.
 */
residual_recipient: string;
}


/**
 * Result of `redeem_many` / `claim_pool_remainders`: `total` is the single
 * aggregated transfer, `items` has one entry per requested market in the
 * same order.
 */
export interface BatchResult {
  items: Array<BatchItem>;
  total: i128;
}

export type BatchStatus = {tag: "Settled", values: void} | {tag: "Skipped", values: readonly [SkipReason]};


export interface CatPosition {
  balances: Array<i128>;
}


export interface FeeSchedule {
  base_bps: u32;
  max_bps: u32;
  ramp_secs: u64;
  skew_mult_bps: u32;
}


/**
 * One point in the TWAP ring buffer. At most one per distinct timestamp,
 * except a placeholder pre-initialised by `grow_oracle` (`ts: 0`): it
 * sits outside the active `[oldest, oldest + obs_count)` range until a
 * real trade advances into it, so `observe_at`'s scan never reads it as
 * if it were a genuine observation.
 */
export interface Observation {
  /**
 * `OracleState::price_cumulative` as of `ts`.
 */
cumulative: i128;
  ts: u64;
}


export interface OracleState {
  /**
 * YES price in bps as of the most recent trade.
 */
last_price_bps: u32;
  /**
 * Timestamp the accumulator was last advanced to (the timestamp of the
 * most recent trade). The last traded price holds from here onward.
 */
last_ts: u64;
  /**
 * Observations written so far, capped at `ORACLE_RING`.
 */
obs_count: u32;
  /**
 * Ring slot of the newest observation, in `0..ORACLE_RING`.
 */
obs_index: u32;
  /**
 * Running sum of `last_price_bps * seconds_elapsed` since creation.
 */
price_cumulative: i128;
}


/**
 * Per-market settlement bookkeeping (issue #14). Lives in its own entry so
 * the `Market` XDR stays unchanged.
 */
export interface SettleState {
  /**
 * `finalize_market` has swept the market's remaining balance; no
 * redemption or claim can ever pay out again.
 */
closed: boolean;
  /**
 * Timestamp of `resolve` / `void_market`; 0 while the market is Open.
 */
finalized_at: u64;
  /**
 * Redemption window, snapshotted at creation from the admin default.
 * `redeem_deadline = finalized_at + horizon_secs`.
 */
horizon_secs: u64;
  outstanding_no: i128;
  /**
 * Outcome shares held outside the pool (user positions), still
 * redeemable. `redeem` decrements the redeeming holder's shares on both
 * sides, so a losing-side redemption (payout 0) still clears here.
 */
outstanding_yes: i128;
  /**
 * Share/pool collateral already paid to holders and the LP (`redeem`
 * payouts + the pool value of `claim_pool_remainder`); tracks what of
 * `sets_minted` has left the market. LP fees paid alongside the pool
 * remainder are **not** counted here: they never entered `sets_minted`
 * (issue #276, see docs/formal-verification.md "Settlement").
 */
paid_out: i128;
}



/**
 * Which source actually produced a `BreakerVerdict`'s anchor.
 */
export type AnchorSource = {tag: "LedgerOpen", values: void} | {tag: "Twap", values: void};


/**
 * A proposed admin handover (#62). Absent when no transfer is pending.
 */
export interface PendingAdmin {
  address: string;
  expires_at: u64;
}


/**
 * Per-market circuit breakers, snapshotted at creation from
 * `DataKey::DefaultBreaker`. 0 disables each check. A market without a
 * `Breaker` entry (created before breakers existed) is never checked.
 */
export interface BreakerConfig {
  /**
 * Maximum |post-price - ledger-open price| cumulative movement in bps.
 */
band_bps: u32;
  /**
 * Maximum |post-price - pre-price| a single trade may move in bps.
 */
max_impact_bps: u32;
}


/**
 * Replaces `OracleState` (issue #374): at most one *new* observation slot
 * per `bucket_secs`, so busy trading no longer erases history by cycling
 * through all `ORACLE_RING = 16` slots in under two minutes. `Obs(u64,
 * u32)` slots are reused; growing or shrinking `ORACLE_RING` only ever
 * meant growing the *fixed* ring before, where V2's `cardinality` is a
 * runtime, per-market, growable size up to `MAX_CARDINALITY`.
 */
export interface OracleStateV2 {
  /**
 * Seconds per bucket: at most one new slot is written per bucket per
 * market. Snapshotted at creation from `DefaultOracleBucket`.
 */
bucket_secs: u32;
  /**
 * Slots currently in rotation. Grows to `cardinality_next` only when
 * `obs_index` wraps back to the start of the ring (Uniswap v3
 * semantics): growing mid-ring would break the sorted order
 * `observe_at` relies on.
 */
cardinality: u32;
  /**
 * Grown-to size requested via `grow_oracle`, applied at the next wrap.
 */
cardinality_next: u32;
  last_price_bps: u32;
  last_ts: u64;
  /**
 * Observations written so far, capped at `cardinality`.
 */
obs_count: u32;
  /**
 * Ring slot of the newest observation, in `0..cardinality`.
 */
obs_index: u32;
  price_cumulative: i128;
}






/**
 * Structured reason a `breaker_check` would or would not trip, for any
 * side (issue #373). Since a revert cannot itself emit an event, this is
 * the observability path for *why*, not just whether.
 */
export interface BreakerVerdict {
  anchor_bps: u32;
  anchor_source: AnchorSource;
  /**
 * `band_bps - |post_bps - anchor_bps|`; negative exactly when the band
 * trips. (`max_impact_bps` has no separate headroom field: a single
 * trade either does or does not clear it, and the band is the
 * manipulation-resistant check this issue is about.)
 */
headroom_bps: i32;
  post_bps: u32;
  pre_bps: u32;
  /**
 * The error the real call would fail with, when `trips`.
 */
reason: Option<u32>;
  trips: boolean;
}

/**
 * What `finalize_market` does with the LP-owned parts of its sweep (the
 * unclaimed pool remainder and unclaimed LP fees) once the deadline has
 * passed without the LP claiming them (issue #372).
 */
export type LpExpiryPolicy = {tag: "PayLp", values: void} | {tag: "SweepToResidual", values: void};



/**
 * Per-market circuit breakers, snapshotted at creation from
 * `DataKey::DefaultBreakerV2` (issue #373). Supersedes `BreakerConfig` for
 * markets that have one; `breaker_config_v2` synthesises `anchor =
 * LedgerOpen` for a market with only the legacy `BreakerConfig`.
 */
export interface BreakerConfigV2 {
  anchor: BandAnchor;
  band_bps: u32;
  max_impact_bps: u32;
  /**
 * Under `Twap`, the minimum ring observation count before the TWAP
 * anchor is trusted; below it, `LedgerOpen` is used instead (a fresh
 * market's only "observation" is its seed price, which is not yet a
 * time-weighted average of anything).
 */
min_twap_obs: u32;
}


/**
 * The computed destination of each part of a `finalize_market` sweep,
 * without executing it (issue #372). `finalize_preview` returns this so a
 * keeper or UI can show who gets what before calling.
 */
export interface FinalizePreview {
  lp_amount: i128;
  lp_recipient: string;
  protocol_fees: i128;
  protocol_recipient: string;
  residual: i128;
  residual_recipient: string;
  swept: i128;
}















export interface PendingMarketResolver {
  eta: u64;
  expires_at: u64;
  new_resolver: string;
}








/**
 * One leg of an atomic multi-leg trade bundle.
 * 
 * Duplicate `(market_id, outcome, kind)` triples are rejected with
 * `Error::DuplicateLeg` to prevent circumventing `max_market` caps and
 * to keep the auth tree unambiguous.
 */
export interface Leg {
  /**
 * Collateral in (BuyExactIn) or collateral out (SellExactOut).
 */
amount: i128;
  /**
 * Min shares out (BuyExactIn) or max shares in (SellExactOut).
 */
bound: i128;
  kind: LegKind;
  /**
 * Slippage ceiling; 0 means no limit.
 */
limit_price_bps: u32;
  market_id: u64;
  outcome: Outcome;
}

/**
 * Direction of a single leg in an atomic multi-leg trade bundle.
 */
export type LegKind = {tag: "BuyExactIn", values: void} | {tag: "SellExactOut", values: void};

export type Outcome = {tag: "Yes", values: void} | {tag: "No", values: void};

export type Category = {tag: "Crypto", values: void} | {tag: "Macro", values: void} | {tag: "Geopolitics", values: void} | {tag: "Sports", values: void} | {tag: "Culture", values: void} | {tag: "Other", values: void};


/**
 * Per-leg result returned by `execute_legs` / `agent_execute_legs`.
 */
export interface LegResult {
  /**
 * Net collateral flow for this leg (positive = received, negative = spent).
 */
collateral: i128;
  market_id: u64;
  shares: i128;
}


export interface PriceData {
  price: i128;
  timestamp: u64;
}

/**
 * Who rules on a dispute.
 */
export type Escalation = {tag: "Guardian", values: void} | {tag: "Committee", values: readonly [Array<string>, u32]};


export interface ScalarMeta {
  lower: i128;
  upper: i128;
}

export type OracleAsset = {tag: "Stellar", values: readonly [string]} | {tag: "Other", values: readonly [string]};


export interface PriceConfig {
  asset: OracleAsset;
  direction: PriceDirection;
  max_staleness: u64;
  reflector: string;
  threshold: i128;
}


export interface WeightedKey {
  /**
 * Raw Ed25519 public key. For a `G...` account address this is
 * `StrKey.decodeEd25519PublicKey(address)`; `C...` addresses have none.
 */
pubkey: Buffer;
  weight: u32;
}


/**
 * Binds a market to a reusable committee registry subject to rotation bounds.
 */
export interface CommitteeRef {
  committee_id: u64;
  dispute_window: u64;
  max_rotation_delta: u32;
  min_epoch: u32;
}


/**
 * Dual-path resolution mode: price feed first, falling back to signers.
 */
export interface HybridConfig {
  fallback: SignerConfig;
  fallback_after: u64;
  price: PriceConfig;
}

export type MarketStatus = {tag: "Open", values: void} | {tag: "Resolved", values: readonly [Outcome]} | {tag: "Void", values: void} | {tag: "ResolvedScalar", values: readonly [u32]};


export interface SignerConfig {
  dispute_window: u64;
  signers: Array<string>;
  threshold: u32;
}


/**
 * Extended hybrid mode: price feed first, falling back to any attested
 * authority after `fallback_after` seconds past `close_time`.
 * 
 * A separate struct (not an in-place update to `HybridConfig`) because
 * `HybridConfig` is consensus-critical — existing commitment hashes must
 * continue to verify.
 */
export interface HybridConfigV2 {
  fallback: FallbackAuthority;
  fallback_after: u64;
  price: PriceConfig;
}

export type PriceDirection = {tag: "Above", values: void} | {tag: "AtOrAbove", values: void} | {tag: "Below", values: void} | {tag: "AtOrBelow", values: void};

/**
 * The full resolution rule a market's `resolution_hash` commits to. Hashing
 * this (rather than the bare `PriceConfig`/`SignerConfig`) keeps the two
 * modes in disjoint hash spaces even if their field encodings could
 * otherwise collide. See `docs/adr/0001-resolution-commitment.md`.
 */
export type ResolutionSpec = {tag: "Price", values: readonly [PriceConfig]} | {tag: "Signers", values: readonly [SignerConfig]} | {tag: "WeightedKeys", values: readonly [WeightedKeyConfig]} | {tag: "SignersDisputable", values: readonly [DisputableSignerConfig]} | {tag: "Committee", values: readonly [CommitteeRef]} | {tag: "Hybrid", values: readonly [HybridConfig]} | {tag: "HybridV2", values: readonly [HybridConfigV2]} | {tag: "CategoricalSigners", values: readonly [CatSignerConfig]} | {tag: "Scalar", values: readonly [ScalarPriceConfig]};


export interface CatSignerConfig {
  dispute_window: u64;
  outcome_count: u32;
  signers: Array<string>;
  threshold: u32;
}


/**
 * Versioned commitment envelope. Unlike a bare [`ResolutionSpec`] it binds the
 * network and the market-core instance, and carries a creator-chosen `salt`
 * that makes a pre-reveal brute-force of the (low-entropy) rule infeasible.
 */
export interface ResolutionSpecV2 {
  market_core: string;
  /**
 * `sha256(network passphrase)`, i.e. `env.ledger().network_id()`.
 */
network_id: Buffer;
  rule: ResolutionSpec;
  salt: Buffer;
  version: u32;
}


/**
 * V3 commitment envelope.
 * 
 * Commitment domain: `sha256("oracledesk:resolution-spec-v3" || XDR(ResolutionSpecV3))`.
 * The domain prefix differs from V2 (`"oracledesk:resolution-spec"`) so a V3
 * preimage with `invalid_threshold = 0` cannot collide with the corresponding V2 hash.
 * 
 * Fields `version`, `network_id`, `market_core`, `salt` and `rule` carry
 * identical semantics to [`ResolutionSpecV2`].  The additions are the two
 * Invalid-policy fields below.
 */
export interface ResolutionSpecV3 {
  /**
 * Only meaningful when `invalid_threshold > 0`; must be `false` otherwise.
 * When `false`, an Invalid quorum can never displace a pending Yes/No
 * proposal.  When `true`, at most one displacement is permitted per market
 * (tracked by `DataKey::InvalidDisplaced`).
 */
invalid_allow_displacement: boolean;
  /**
 * Minimum Invalid-attestation count (address count, committee members, or
 * weight threshold) for an Invalid quorum.  `0` means no Invalid policy:
 * legacy V2 semantics, where Invalid uses the Yes/No threshold and
 * displacement is unrestricted.  A real policy threshold is always at least
 * 1, so `0` is an unambiguous sentinel.
 * 
 * When non-zero it must be strictly greater than the Yes/No threshold of
 * `rule` and at most the member count (enforced by `validate_invalid_policy`).
 * Price / WeightedKeys rules reject a non-zero value (`InvalidConfig`).
 */
invalid_threshold: u32;
  market_core: string;
  /**
 * `sha256(network passphrase)`, i.e. `env.ledger().network_id()`.
 */
network_id: Buffer;
  rule: ResolutionSpec;
  salt: Buffer;
  /**
 * Must be 3; `register_spec_v3` rejects any other value.
 */
version: u32;
}

/**
 * Richer fallback authority for `HybridV2`: any attested resolution mode
 * that can produce a quorum, not just bare signers.
 * 
 * Variants are intentionally additive and appended after `Signers` so that
 * existing discriminant positions are stable (Soroban encodes as positional).
 */
export type FallbackAuthority = {tag: "Signers", values: readonly [SignerConfig]} | {tag: "Committee", values: readonly [CommitteeRef]} | {tag: "WeightedKeys", values: readonly [WeightedKeyConfig]};


export interface ScalarPriceConfig {
  asset: OracleAsset;
  lower: i128;
  max_staleness: u64;
  reflector: string;
  upper: i128;
}


export interface WeightedKeyConfig {
  dispute_window: u64;
  signers: Array<WeightedKey>;
  /**
 * Total weight that must sign one outcome. Choose it above half the total
 * weight so two outcomes can never both reach it.
 */
weight_threshold: u32;
}


/**
 * Attested resolution whose proposal can be challenged with a bond during
 * the dispute window. Hashed as `ResolutionSpec::SignersDisputable`, a
 * separate variant, so existing `Signers` commitments are unaffected.
 */
export interface DisputableSignerConfig {
  /**
 * Collateral escrowed by `dispute`; must be positive.
 */
dispute_bond: i128;
  dispute_window: u64;
  escalation: Escalation;
  /**
 * Seconds after a dispute opens before anyone may void it unresolved.
 */
escalation_timeout: u64;
  signers: Array<string>;
  threshold: u32;
}

export interface Client {
  /**
   * Construct and simulate a buy transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   * Spend `collateral_in` to buy `outcome` shares. Returns shares received.
   * Reverts if fewer than `min_shares_out` would be received.
   * 
   * Legacy entrypoint: no deadline and no limit price, so a signed bound
   * can execute at any later time. Prefer `buy_v2`.
   */
  buy: ({trader, market_id, outcome, collateral_in, min_shares_out}: {trader: string, market_id: u64, outcome: Outcome, collateral_in: i128, min_shares_out: i128}, options?: MethodOptions) => Promise<AssembledTransaction<Result<i128>>>

  /**
   * Construct and simulate a sell transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   * Receive exactly `collateral_out` by selling `outcome` shares. Returns
   * shares sold. Reverts if more than `max_shares_in` would be needed.
   * Clients turn "sell N shares" into `collateral_out` off-chain
   * (see `math::calc_sell` docs) and add a slippage margin to `max_shares_in`.
   * 
   * Legacy entrypoint: no deadline and no limit price. Prefer `sell_v2`.
   */
  sell: ({trader, market_id, outcome, collateral_out, max_shares_in}: {trader: string, market_id: u64, outcome: Outcome, collateral_out: i128, max_shares_in: i128}, options?: MethodOptions) => Promise<AssembledTransaction<Result<i128>>>

  /**
   * Construct and simulate a twap transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   * Time-weighted average YES price in bps over the trailing
   * `window_secs`, floored. Rejects a zero window (`InvalidAmount`).
   * A window reaching before the oldest observation fails with
   * `ObservationTooOld`. The accumulator is frozen at `close_time`
   * (issue #374), so a window extending past it keeps averaging the
   * final price instead of extrapolating indefinitely.
   */
  twap: ({market_id, window_secs}: {market_id: u64, window_secs: u64}, options?: MethodOptions) => Promise<AssembledTransaction<Result<u32>>>

  /**
   * Construct and simulate a admin transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   */
  admin: (options?: MethodOptions) => Promise<AssembledTransaction<Result<string>>>

  /**
   * Construct and simulate a buy_v2 transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   * `buy` plus a deadline (`env.ledger().timestamp()` seconds — network
   * time, not the client clock) and an average-price limit
   * (`limit_price_bps` per share, 1.0 = BPS; 0 = no limit).
   * 
   * The average price includes the fee (`fee` is part of `collateral_in`)
   * and, for a NO buy, is compared against the NO price. Because the
   * deadline check runs before `require_auth`, an expired transaction
   * fails cheaply. A limit above BPS can never pass for a buy and is
   * rejected as invalid.
   */
  buy_v2: ({trader, market_id, outcome, collateral_in, min_shares_out, limit_price_bps, deadline}: {trader: string, market_id: u64, outcome: Outcome, collateral_in: i128, min_shares_out: i128, limit_price_bps: u32, deadline: u64}, options?: MethodOptions) => Promise<AssembledTransaction<Result<i128>>>

  /**
   * Construct and simulate a redeem transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   * Pays out `holder`'s position for a final market and clears it.
   * Losing positions clear with a payout of 0.
   */
  redeem: ({holder, market_id}: {holder: string, market_id: u64}, options?: MethodOptions) => Promise<AssembledTransaction<Result<i128>>>

  /**
   * Construct and simulate a buy_cat transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   */
  buy_cat: ({trader, market_id, outcome_index, collateral_in, min_shares_out}: {trader: string, market_id: u64, outcome_index: u32, collateral_in: i128, min_shares_out: i128}, options?: MethodOptions) => Promise<AssembledTransaction<Result<i128>>>

  /**
   * Construct and simulate a observe transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   * Cumulative YES-price-seconds as of `now - seconds_ago`.
   * 
   * The accumulator is piecewise linear in time (the price only moves when
   * a trade lands), so between observations the value is interpolated
   * along the chord, and times after the last trade extrapolate at the
   * last traded price. Fails with `ObservationTooOld` when `seconds_ago`
   * reaches before the oldest surviving observation (the ring keeps the
   * most recent 16), and with `NotSupported` for markets created before
   * the accumulator existed. A missing (archived) ring slot is skipped,
   * never a panic.
   */
  observe: ({market_id, seconds_ago}: {market_id: u64, seconds_ago: u64}, options?: MethodOptions) => Promise<AssembledTransaction<Result<i128>>>

  /**
   * Construct and simulate a resolve transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   */
  resolve: ({market_id, outcome}: {market_id: u64, outcome: Outcome}, options?: MethodOptions) => Promise<AssembledTransaction<Result<void>>>

  /**
   * Construct and simulate a sell_v2 transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   * `sell` plus a deadline (ledger timestamp, seconds) and a minimum
   * average execution price (`limit_price_bps` per share, 1.0 = BPS).
   * 
   * A zero limit is trivially satisfied for sells — unlike buys, where 0
   * means "no limit" — and a limit above BPS can never pass, so neither
   * needs a special case. The average includes the fee, which the trader
   * pays out of the gross.
   */
  sell_v2: ({trader, market_id, outcome, collateral_out, max_shares_in, limit_price_bps, deadline}: {trader: string, market_id: u64, outcome: Outcome, collateral_out: i128, max_shares_in: i128, limit_price_bps: u32, deadline: u64}, options?: MethodOptions) => Promise<AssembledTransaction<Result<i128>>>

  /**
   * Construct and simulate a sell_cat transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   */
  sell_cat: ({trader, market_id, outcome_index, collateral_out, max_shares_in}: {trader: string, market_id: u64, outcome_index: u32, collateral_out: i128, max_shares_in: i128}, options?: MethodOptions) => Promise<AssembledTransaction<Result<i128>>>

  /**
   * Construct and simulate a get_price transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   * Spot price of `outcome` in bps (0..=10_000). YES + NO ~ 10_000.
   */
  get_price: ({market_id, outcome}: {market_id: u64, outcome: Outcome}, options?: MethodOptions) => Promise<AssembledTransaction<Result<u32>>>

  /**
   * Construct and simulate a is_closed transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   */
  is_closed: ({market_id}: {market_id: u64}, options?: MethodOptions) => Promise<AssembledTransaction<boolean>>

  /**
   * Construct and simulate a max_batch transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   * Largest accepted `market_ids` length for `redeem_many` /
   * `claim_pool_remainders`. Frontends should chunk work into strictly
   * ascending batches of at most this size (see
   * `docs/frontend-integration.md`).
   */
  max_batch: (options?: MethodOptions) => Promise<AssembledTransaction<u32>>

  /**
   * Construct and simulate a quote_buy transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   */
  quote_buy: ({market_id, outcome, collateral_in}: {market_id: u64, outcome: Outcome, collateral_in: i128}, options?: MethodOptions) => Promise<AssembledTransaction<Result<i128>>>

  /**
   * Construct and simulate a get_config transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   */
  get_config: (options?: MethodOptions) => Promise<AssembledTransaction<Result<Config>>>

  /**
   * Construct and simulate a get_market transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   */
  get_market: ({market_id}: {market_id: u64}, options?: MethodOptions) => Promise<AssembledTransaction<Result<Market>>>

  /**
   * Construct and simulate a quote_sell transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   */
  quote_sell: ({market_id, outcome, collateral_out}: {market_id: u64, outcome: Outcome, collateral_out: i128}, options?: MethodOptions) => Promise<AssembledTransaction<Result<i128>>>

  /**
   * Construct and simulate a redeem_cat transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   */
  redeem_cat: ({holder, market_id}: {holder: string, market_id: u64}, options?: MethodOptions) => Promise<AssembledTransaction<Result<i128>>>

  /**
   * Construct and simulate a set_paused transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   */
  set_paused: ({paused}: {paused: boolean}, options?: MethodOptions) => Promise<AssembledTransaction<Result<void>>>

  /**
   * Construct and simulate a sweep_fees transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   * Anyone can move accrued protocol fees to the market's fee recipient.
   * 
   * Sends to the recipient snapshotted in `FeeTerms` at creation. Markets
   * created before `FeeTerms` existed have none and keep the legacy
   * behaviour: the `DataKey::Treasury` of the moment of the sweep.
   */
  sweep_fees: ({market_id}: {market_id: u64}, options?: MethodOptions) => Promise<AssembledTransaction<Result<i128>>>

  /**
   * Construct and simulate a would_trip transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   * True when a `buy` of `collateral_in` would be rejected by the
   * market's breakers right now. Thin wrapper over `breaker_check`.
   */
  would_trip: ({market_id, outcome, collateral_in}: {market_id: u64, outcome: Outcome, collateral_in: i128}, options?: MethodOptions) => Promise<AssembledTransaction<Result<boolean>>>

  /**
   * Construct and simulate a grow_oracle transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   * Pre-initialises ring slots `[cardinality_next, new_next)` so later
   * trades only overwrite them instead of paying a new-entry cost
   * (issue #374). Permissionless otherwise: `payer` only signs for the
   * rent its own slots cost (no tokens move). Growth applies at the
   * next ring wrap, not immediately (see `OracleStateV2::cardinality`).
   * Returns the market's `cardinality_next` after this call.
   */
  grow_oracle: ({payer, market_id, new_next}: {payer: string, market_id: u64, new_next: u32}, options?: MethodOptions) => Promise<AssembledTransaction<Result<u32>>>

  /**
   * Construct and simulate a market_kind transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   */
  market_kind: ({market_id}: {market_id: u64}, options?: MethodOptions) => Promise<AssembledTransaction<Result<MarketKind>>>

  /**
   * Construct and simulate a redeem_many transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   * Redeems `holder`'s positions across up to `MAX_BATCH` final markets
   * with one collateral transfer. `market_ids` must be strictly ascending
   * (`InvalidAmount` otherwise; empty or over-cap is `BatchTooLarge`) so
   * the footprint is deterministic and duplicates are impossible.
   * 
   * Markets that cannot pay do not abort the batch; they come back in
   * `items` with a `SkipReason`. In particular an archived `Market` entry
   * is NOT `NotFound` — the transaction fails at footprint time and the
   * market must be restored first (simulation shows this before
   * submission). `holder.require_auth()` covers the whole batch: the
   * signed payload is the `market_ids` vector itself.
   */
  redeem_many: ({holder, market_ids}: {holder: string, market_ids: Array<u64>}, options?: MethodOptions) => Promise<AssembledTransaction<Result<BatchResult>>>

  /**
   * Construct and simulate a resolve_cat transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   */
  resolve_cat: ({market_id, outcome_index}: {market_id: u64, outcome_index: u32}, options?: MethodOptions) => Promise<AssembledTransaction<Result<void>>>

  /**
   * Construct and simulate a sweep_terms transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   * The market's snapshotted `finalize_market` destinations (issue
   * #372). `None` for a market created before this entry existed —
   * `finalize_preview`/`finalize_market` still work for it, through the
   * legacy fallback documented on `SweepTerms`.
   */
  sweep_terms: ({market_id}: {market_id: u64}, options?: MethodOptions) => Promise<AssembledTransaction<Result<Option<SweepTerms>>>>

  /**
   * Construct and simulate a transfer_lp transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   * Transfers the single LP role (the right to `claim_pool_remainder` and
   * `claim_lp_fees`) to `new_creator`. Only until the remainder has been
   * claimed; after that the role has no remaining value.
   */
  transfer_lp: ({market_id, new_creator}: {market_id: u64, new_creator: string}, options?: MethodOptions) => Promise<AssembledTransaction<Result<void>>>

  /**
   * Construct and simulate a void_market transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   */
  void_market: ({market_id}: {market_id: u64}, options?: MethodOptions) => Promise<AssembledTransaction<Result<void>>>

  /**
   * Construct and simulate a accept_admin transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   */
  accept_admin: (options?: MethodOptions) => Promise<AssembledTransaction<Result<void>>>

  /**
   * Construct and simulate a fee_schedule transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   */
  fee_schedule: ({market_id}: {market_id: u64}, options?: MethodOptions) => Promise<AssembledTransaction<Result<Option<FeeSchedule>>>>

  /**
   * Construct and simulate a get_position transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   * Returns zero for a closed market. Historical amounts must be recovered
   * from `Redeemed`, `PositionTransferred`, and `MarketFinalized` events.
   */
  get_position: ({market_id, holder}: {market_id: u64, holder: string}, options?: MethodOptions) => Promise<AssembledTransaction<Position>>

  /**
   * Construct and simulate a market_count transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   */
  market_count: (options?: MethodOptions) => Promise<AssembledTransaction<u64>>

  /**
   * Construct and simulate a quote_buy_at transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   */
  quote_buy_at: ({market_id, outcome, collateral_in, at_timestamp}: {market_id: u64, outcome: Outcome, collateral_in: i128, at_timestamp: u64}, options?: MethodOptions) => Promise<AssembledTransaction<Result<i128>>>

  /**
   * Construct and simulate a settle_state transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   * Outstanding-share accounting for a market (issue #14).
   * `NotSupported` for markets created before this bookkeeping existed.
   */
  settle_state: ({market_id}: {market_id: u64}, options?: MethodOptions) => Promise<AssembledTransaction<Result<SettleState>>>

  /**
   * Construct and simulate a twap_between transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   * `twap`'s general form: the time-weighted average YES price in bps
   * between `start` and `end` (each clamped to `close_time`), floored
   * (issue #374). `twap(window)` is `twap_between(now - window, now)`.
   */
  twap_between: ({market_id, start, end}: {market_id: u64, start: u64, end: u64}, options?: MethodOptions) => Promise<AssembledTransaction<Result<u32>>>

  /**
   * Construct and simulate a breaker_check transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   * Structured preview of whether a `Buy`/`Sell` would be rejected by
   * the market's breakers right now, for either side (issue #373).
   * Read-only: never writes band state (same discipline as the old
   * `would_trip`), so a dry run does not itself set the `LedgerOpen`
   * reference a subsequent real trade would use.
   */
  breaker_check: ({market_id, outcome, side}: {market_id: u64, outcome: Outcome, side: TradeSide}, options?: MethodOptions) => Promise<AssembledTransaction<Result<BreakerVerdict>>>

  /**
   * Construct and simulate a breaker_state transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   * The current ledger's band reference, if a band check has run this
   * ledger. `None` means the next trade sets the reference (to its own
   * pre-trade price, which equals the ledger-open price).
   */
  breaker_state: ({market_id}: {market_id: u64}, options?: MethodOptions) => Promise<AssembledTransaction<Result<Option<BandState>>>>

  /**
   * Construct and simulate a claim_lp_fees transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   * The creator (the LP) claims their share of accrued trade fees at any
   * time, including before finality. Returns the amount claimed (0 when
   */
  claim_lp_fees: ({market_id}: {market_id: u64}, options?: MethodOptions) => Promise<AssembledTransaction<Result<i128>>>

  /**
   * Construct and simulate a create_market transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   * Creates a market and seeds the pool. `creator` becomes the sole LP.
   * `initial_yes_bps` in [100, 9900] sets the opening YES probability;
   * the creator receives the leftover shares of the likelier outcome.
   */
  create_market: ({creator, question_hash, resolution_hash, meta_uri, category, close_time, seed_amount, initial_yes_bps}: {creator: string, question_hash: Buffer, resolution_hash: Buffer, meta_uri: string, category: Category, close_time: u64, seed_amount: i128, initial_yes_bps: u32}, options?: MethodOptions) => Promise<AssembledTransaction<Result<u64>>>

  /**
   * Construct and simulate a pending_admin transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   * The pending admin proposal, including its expiry, if one exists.
   */
  pending_admin: (options?: MethodOptions) => Promise<AssembledTransaction<Option<PendingAdmin>>>

  /**
   * Construct and simulate a propose_admin transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   * Starts a two-step handover of the admin role. The new admin must call
   * `accept_admin` itself, so a typo cannot hand control to an address
   * nobody holds.
   */
  propose_admin: ({new_admin}: {new_admin: string}, options?: MethodOptions) => Promise<AssembledTransaction<Result<void>>>

  /**
   * Construct and simulate a quote_buy_cat transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   */
  quote_buy_cat: ({market_id, outcome_index, collateral_in}: {market_id: u64, outcome_index: u32, collateral_in: i128}, options?: MethodOptions) => Promise<AssembledTransaction<Result<i128>>>

  /**
   * Construct and simulate a breaker_config transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   * The market's snapshotted breakers (`None` for legacy markets created
   * before breakers existed — those are never checked).
   */
  breaker_config: ({market_id}: {market_id: u64}, options?: MethodOptions) => Promise<AssembledTransaction<Result<Option<BreakerConfig>>>>

  /**
   * Construct and simulate a get_cat_market transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   */
  get_cat_market: ({market_id}: {market_id: u64}, options?: MethodOptions) => Promise<AssembledTransaction<Result<CatMarket>>>

  /**
   * Construct and simulate a get_prices_cat transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   */
  get_prices_cat: ({market_id}: {market_id: u64}, options?: MethodOptions) => Promise<AssembledTransaction<Result<Array<u32>>>>

  /**
   * Construct and simulate a resolve_scalar transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   */
  resolve_scalar: ({market_id, payout_long_bps}: {market_id: u64, payout_long_bps: u32}, options?: MethodOptions) => Promise<AssembledTransaction<Result<void>>>

  /**
   * Construct and simulate a accept_resolver transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   */
  accept_resolver: (options?: MethodOptions) => Promise<AssembledTransaction<Result<void>>>

  /**
   * Construct and simulate a accept_treasury transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   */
  accept_treasury: (options?: MethodOptions) => Promise<AssembledTransaction<Result<void>>>

  /**
   * Construct and simulate a current_fee_bps transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   */
  current_fee_bps: ({market_id}: {market_id: u64}, options?: MethodOptions) => Promise<AssembledTransaction<Result<u32>>>

  /**
   * Construct and simulate a finalize_market transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   */
  finalize_market: ({market_id}: {market_id: u64}, options?: MethodOptions) => Promise<AssembledTransaction<Result<i128>>>

  /**
   * Construct and simulate a get_market_view transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   * Returns the market and its lifecycle. Integrators must use this view
   * rather than `get_market` when deciding whether positions have value.
   */
  get_market_view: ({market_id}: {market_id: u64}, options?: MethodOptions) => Promise<AssembledTransaction<Result<MarketView>>>

  /**
   * Construct and simulate a get_scalar_meta transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   */
  get_scalar_meta: ({market_id}: {market_id: u64}, options?: MethodOptions) => Promise<AssembledTransaction<Result<ScalarMeta>>>

  /**
   * Construct and simulate a market_resolver transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   */
  market_resolver: ({market_id}: {market_id: u64}, options?: MethodOptions) => Promise<AssembledTransaction<Result<string>>>

  /**
   * Construct and simulate a redeem_deadline transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   * Timestamp after which unredeemed shares are forfeit (see
   * `finalize_market`). `None` while the market is still Open — its
   * deadline is not known yet — and for legacy markets, which have no
   * deadline and cannot be finalized.
   */
  redeem_deadline: ({market_id}: {market_id: u64}, options?: MethodOptions) => Promise<AssembledTransaction<Option<u64>>>

  /**
   * Construct and simulate a would_trip_sell transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   * `would_trip`'s counterpart for a `sell` of exactly `collateral_out`.
   * Sellers — including the treasury's `agent_sell_v2` and the agents'
   * exit and arbitrage paths — previously had no way to learn this
   * ahead of time (issue #373).
   */
  would_trip_sell: ({market_id, outcome, collateral_out}: {market_id: u64, outcome: Outcome, collateral_out: i128}, options?: MethodOptions) => Promise<AssembledTransaction<Result<boolean>>>

  /**
   * Construct and simulate a finalize_preview transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   * Computes what `finalize_market` would pay and to whom, without
   * executing it (issue #372). Fails the same way `finalize_market`
   * would for a market that is not yet eligible (`NotFinal`, legacy
   * `NotSupported`), but does not check the redemption deadline — a
   * caller can preview the eventual split before it opens.
   */
  finalize_preview: ({market_id}: {market_id: u64}, options?: MethodOptions) => Promise<AssembledTransaction<Result<FinalizePreview>>>

  /**
   * Construct and simulate a get_cat_position transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   */
  get_cat_position: ({market_id, holder}: {market_id: u64, holder: string}, options?: MethodOptions) => Promise<AssembledTransaction<Result<CatPosition>>>

  /**
   * Construct and simulate a price_cumulative transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   * Cumulative `price_bps * seconds` for YES since creation, extrapolated
   * to now: `observe(market_id, 0)`. Ready-made for consumers that store
   * their own checkpoints and compute TWAPs off-chain.
   */
  price_cumulative: ({market_id}: {market_id: u64}, options?: MethodOptions) => Promise<AssembledTransaction<Result<i128>>>

  /**
   * Construct and simulate a propose_resolver transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   */
  propose_resolver: ({resolver}: {resolver: string}, options?: MethodOptions) => Promise<AssembledTransaction<Result<void>>>

  /**
   * Construct and simulate a propose_treasury transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   * Affects markets created after the call and the legacy fallback in
   * `sweep_fees`. Markets with a snapshotted `FeeTerms` keep paying their
   * original recipient.
   */
  propose_treasury: ({treasury}: {treasury: string}, options?: MethodOptions) => Promise<AssembledTransaction<Result<void>>>

  /**
   * Construct and simulate a breaker_config_v2 transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   * The market's effective V2 breaker config (issue #373): its own
   * `BreakerV2` if snapshotted, else the legacy `BreakerConfig`
   * synthesised with `anchor = LedgerOpen`, else `None`.
   */
  breaker_config_v2: ({market_id}: {market_id: u64}, options?: MethodOptions) => Promise<AssembledTransaction<Result<Option<BreakerConfigV2>>>>

  /**
   * Construct and simulate a extend_market_ttl transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   * Permissionless maintenance call (issue #371): extends `market_id`'s
   * own entries (`Market`, `SettleState`) and each listed holder's
   * `Position` (if one exists) toward the market's lifecycle TTL target
   * — the redemption deadline once final, see `ttl::TtlClass`. Loading
   * each entry already bumps it (every `load_*` in this contract does),
   * so this call's only distinct job is to do that for holders who are
   * not otherwise touching the market right now.
   * 
   * No auth is required: extending TTL only costs the caller rent, and
   * no collateral moves. `holders` may be empty (it still extends the
   * market's own entries). Rejects more than `MAX_TTL_BATCH` holders;
   * a holder with no `Position` entry costs only the existence check.
   * Returns how many entries were extended.
   */
  extend_market_ttl: ({market_id, holders}: {market_id: u64, holders: Array<string>}, options?: MethodOptions) => Promise<AssembledTransaction<Result<u32>>>

  /**
   * Construct and simulate a transfer_position transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   * Moves `amount` shares of `outcome` from `from` to `to`.
   */
  transfer_position: ({from, to, market_id, outcome, amount}: {from: string, to: string, market_id: u64, outcome: Outcome, amount: i128}, options?: MethodOptions) => Promise<AssembledTransaction<Result<void>>>

  /**
   * Construct and simulate a set_default_breaker transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   * Sets the breaker defaults copied into markets created after the call.
   * `band_bps < max_impact_bps` (both non-zero) is rejected: a single
   * trade that is allowed by the impact cap could then never fit inside
   * the band, locking trading.
   */
  set_default_breaker: ({breaker}: {breaker: BreakerConfig}, options?: MethodOptions) => Promise<AssembledTransaction<Result<void>>>

  /**
   * Construct and simulate a set_default_fee_bps transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   * Affects markets created after the call; existing markets keep their fee.
   */
  set_default_fee_bps: ({fee_bps}: {fee_bps: u32}, options?: MethodOptions) => Promise<AssembledTransaction<Result<void>>>

  /**
   * Construct and simulate a claim_pool_remainder transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   * Creator (the LP) withdraws whatever the pool still holds once final,
   * plus any unclaimed LP fees. Returns the total paid out.
   */
  claim_pool_remainder: ({market_id}: {market_id: u64}, options?: MethodOptions) => Promise<AssembledTransaction<Result<i128>>>

  /**
   * Construct and simulate a create_scalar_market transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   */
  create_scalar_market: ({creator, question_hash, resolution_hash, meta_uri, category, close_time, seed_amount, initial_yes_bps, lower, upper}: {creator: string, question_hash: Buffer, resolution_hash: Buffer, meta_uri: string, category: Category, close_time: u64, seed_amount: i128, initial_yes_bps: u32, lower: i128, upper: i128}, options?: MethodOptions) => Promise<AssembledTransaction<Result<u64>>>

  /**
   * Construct and simulate a cancel_admin_transfer transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   */
  cancel_admin_transfer: (options?: MethodOptions) => Promise<AssembledTransaction<Result<void>>>

  /**
   * Construct and simulate a claim_pool_remainders transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   * Claims the LP pool remainder for up to `MAX_BATCH` markets the
   * `creator` owns, with one collateral transfer. Same ordering and skip
   * semantics as `redeem_many`. A market closed by `finalize_market`
   * reports `AlreadyClaimed` — the sweep already took the remainder.
   */
  claim_pool_remainders: ({creator, market_ids}: {creator: string, market_ids: Array<u64>}, options?: MethodOptions) => Promise<AssembledTransaction<Result<BatchResult>>>

  /**
   * Construct and simulate a set_default_lp_expiry transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   * Sets the LP-expiry policy snapshotted into markets created after the
   * call (issue #372). Existing markets keep whichever policy they were
   * created with (or the legacy fallback documented on `SweepTerms`, for
   * markets created before this entry existed).
   */
  set_default_lp_expiry: ({policy}: {policy: LpExpiryPolicy}, options?: MethodOptions) => Promise<AssembledTransaction<Result<void>>>

  /**
   * Construct and simulate a accept_market_resolver transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   */
  accept_market_resolver: ({market_id}: {market_id: u64}, options?: MethodOptions) => Promise<AssembledTransaction<Result<void>>>

  /**
   * Construct and simulate a cancel_market_resolver transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   */
  cancel_market_resolver: ({market_id}: {market_id: u64}, options?: MethodOptions) => Promise<AssembledTransaction<Result<void>>>

  /**
   * Construct and simulate a purge_closed_positions transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   * Removes valueless position entries from a closed market. This is
   * permissionless and does not refund rent; it only reduces live state.
   */
  purge_closed_positions: ({market_id, holders}: {market_id: u64, holders: Array<string>}, options?: MethodOptions) => Promise<AssembledTransaction<Result<u32>>>

  /**
   * Construct and simulate a set_default_breaker_v2 transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   * Sets the V2 breaker defaults copied into markets created after the
   * call (issue #373): same bps validation as `set_default_breaker`,
   * plus bounds on the anchor itself. A `Twap` window must be between
   * 60 seconds and 24 hours (long enough to be a real average, short
   * enough to stay responsive), and `min_twap_obs` must not exceed the
   * ring's own capacity.
   */
  set_default_breaker_v2: ({breaker}: {breaker: BreakerConfigV2}, options?: MethodOptions) => Promise<AssembledTransaction<Result<void>>>

  /**
   * Construct and simulate a create_market_with_fees transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   */
  create_market_with_fees: ({creator, question_hash, resolution_hash, meta_uri, category, close_time, seed_amount, initial_yes_bps, schedule}: {creator: string, question_hash: Buffer, resolution_hash: Buffer, meta_uri: string, category: Category, close_time: u64, seed_amount: i128, initial_yes_bps: u32, schedule: FeeSchedule}, options?: MethodOptions) => Promise<AssembledTransaction<Result<u64>>>

  /**
   * Construct and simulate a propose_market_resolver transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   */
  propose_market_resolver: ({market_id, new_resolver}: {market_id: u64, new_resolver: string}, options?: MethodOptions) => Promise<AssembledTransaction<Result<void>>>

  /**
   * Construct and simulate a claim_pool_remainder_cat transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   */
  claim_pool_remainder_cat: ({market_id}: {market_id: u64}, options?: MethodOptions) => Promise<AssembledTransaction<Result<i128>>>

  /**
   * Construct and simulate a set_default_fee_schedule transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   */
  set_default_fee_schedule: ({schedule}: {schedule: FeeSchedule}, options?: MethodOptions) => Promise<AssembledTransaction<Result<void>>>

  /**
   * Construct and simulate a snapshot_legacy_resolver transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   */
  snapshot_legacy_resolver: ({market_id}: {market_id: u64}, options?: MethodOptions) => Promise<AssembledTransaction<Result<string>>>

  /**
   * Construct and simulate a create_categorical_market transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   */
  create_categorical_market: ({creator, question_hash, resolution_hash, meta_uri, category, close_time, seed_amount, probs_bps}: {creator: string, question_hash: Buffer, resolution_hash: Buffer, meta_uri: string, category: Category, close_time: u64, seed_amount: i128, probs_bps: Array<u32>}, options?: MethodOptions) => Promise<AssembledTransaction<Result<u64>>>

  /**
   * Construct and simulate a set_default_oracle_bucket transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   * Sets the `OracleStateV2::bucket_secs` snapshotted into markets
   * created after the call (issue #374). Must be within [5, 3600]
   * seconds: long enough that busy trading cannot cycle through the
   * whole ring in minutes, short enough to stay a meaningful recent
   * history.
   */
  set_default_oracle_bucket: ({secs}: {secs: u32}, options?: MethodOptions) => Promise<AssembledTransaction<Result<void>>>

  /**
   * Construct and simulate a set_default_redeem_horizon transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   * Affects markets created after the call; existing markets keep the
   * horizon snapshotted at their creation. Must be within
   * [180 days, 1825 days].
   */
  set_default_redeem_horizon: ({secs}: {secs: u64}, options?: MethodOptions) => Promise<AssembledTransaction<Result<void>>>

  /**
   * Construct and simulate a set_protocol_fee_share_bps transaction. Returns an `AssembledTransaction` object which will have a `result` field containing the result of the simulation. If this transaction changes contract state, you will need to call `signAndSend()` on the returned object.
   * Affects markets created after the call; existing markets keep the
   * split they snapshotted at creation.
   */
  set_protocol_fee_share_bps: ({share_bps}: {share_bps: u32}, options?: MethodOptions) => Promise<AssembledTransaction<Result<void>>>

}
export class Client extends ContractClient {
  static async deploy<T = Client>(
        /** Constructor/Initialization Args for the contract's `__constructor` method */
        {admin, collateral, treasury, resolver, default_fee_bps, protocol_fee_share_bps}: {admin: string, collateral: string, treasury: string, resolver: string, default_fee_bps: u32, protocol_fee_share_bps: u32},
    /** Options for initializing a Client as well as for calling a method, with extras specific to deploying. */
    options: MethodOptions &
      Omit<ContractClientOptions, "contractId"> & {
        /** The hash of the Wasm blob, which must already be installed on-chain. */
        wasmHash: Buffer | string;
        /** Salt used to generate the contract's ID. Passed through to {@link Operation.createCustomContract}. Default: random. */
        salt?: Buffer | Uint8Array;
        /** The format used to decode `wasmHash`, if it's provided as a string. */
        format?: "hex" | "base64";
      }
  ): Promise<AssembledTransaction<T>> {
    return ContractClient.deploy({admin, collateral, treasury, resolver, default_fee_bps, protocol_fee_share_bps}, options)
  }
  constructor(public readonly options: ContractClientOptions) {
    super(
      new ContractSpec([ "AAAABAAAAAAAAAAAAAAABUVycm9yAAAAAAAAKQAAAAAAAAAOTm90SW5pdGlhbGl6ZWQAAAAAAAEAAAAAAAAABlBhdXNlZAAAAAAAAgAAAAAAAAAKSW52YWxpZEZlZQAAAAAAAwAAAAAAAAANSW52YWxpZEFtb3VudAAAAAAAAAQAAAAAAAAAEkludmFsaWRQcm9iYWJpbGl0eQAAAAAABQAAAAAAAAAQSW52YWxpZENsb3NlVGltZQAAAAYAAAAAAAAADk1hcmtldE5vdEZvdW5kAAAAAAAHAAAAAAAAAA1NYXJrZXROb3RPcGVuAAAAAAAACAAAAAAAAAAMTWFya2V0Q2xvc2VkAAAACQAAAAAAAAAMTm90Q2xvc2VkWWV0AAAACgAAAAAAAAAITm90RmluYWwAAAALAAAAAAAAABBTbGlwcGFnZUV4Y2VlZGVkAAAADAAAAAAAAAASSW5zdWZmaWNpZW50U2hhcmVzAAAAAAANAAAAAAAAABVJbnN1ZmZpY2llbnRMaXF1aWRpdHkAAAAAAAAOAAAAAAAAAA5NYXJrZXRUb29MYXJnZQAAAAAADwAAAAAAAAAPTm90aGluZ1RvUmVkZWVtAAAAABAAAAAAAAAADkFscmVhZHlDbGFpbWVkAAAAAAARAAAAAAAAAAhPdmVyZmxvdwAAABIAAABHYGJ1eV92MmAgLyBgc2VsbF92MmAgY2FsbGVkIHdpdGggYGVudi5sZWRnZXIoKS50aW1lc3RhbXAoKSA+IGRlYWRsaW5lYC4AAAAAD0RlYWRsaW5lRXhwaXJlZAAAAAATAAAAQmBidXlfdjJgIC8gYHNlbGxfdjJgIGF2ZXJhZ2UgZXhlY3V0aW9uIHByaWNlIHdvcnNlIHRoYW4gdGhlIGxpbWl0LgAAAAAAEkxpbWl0UHJpY2VFeGNlZWRlZAAAAAAAFAAAAMVBIHNpbmdsZSB0cmFkZSB3b3VsZCBtb3ZlIHRoZSBwcmljZSBtb3JlIHRoYW4gYG1heF9pbXBhY3RfYnBzYC4KKEJvdGggdGhpcyBhbmQgdGhlIGJhbmQgcmVqZWN0IHRoZSB3aG9sZSBpbnZvY2F0aW9uLCBzbyB0aGVpciBldmVudHMsCmlmIGFueSwgcm9sbCBiYWNrIHdpdGggaXQg4oCUIHNlZSB0aGUgbm90ZSBvbiBgQnJlYWtlckNvbmZpZ2AuKQAAAAAAABJQcmljZUltcGFjdFRvb0hpZ2gAAAAAABUAAAA4Q3VtdWxhdGl2ZSBzYW1lLWxlZGdlciBtb3ZlbWVudCB3b3VsZCBleGNlZWQgYGJhbmRfYnBzYC4AAAARUHJpY2VCYW5kRXhjZWVkZWQAAAAAAAAWAAAAAAAAAA9Ob1BlbmRpbmdXaXJpbmcAAAAAFwAAAAAAAAANSW52YWxpZFdpcmluZwAAAAAAABgAAABEYGFjY2VwdF9hZG1pbmAvYGNhbmNlbF9hZG1pbl90cmFuc2ZlcmAgY2FsbGVkIHdpdGggbm90aGluZyBwcm9wb3NlZC4AAAAOTm9QZW5kaW5nQWRtaW4AAAAAABkAAABDQSBwcm9wb3NlZCBhZG1pbiBoYW5kb3ZlciB3YXMgbm90IGFjY2VwdGVkIHdpdGhpbiBpdHMgYGV4cGlyZXNfYXRgLgAAAAATUGVuZGluZ0FkbWluRXhwaXJlZAAAAAAaAAAAfWBvYnNlcnZlYCAvIGB0d2FwYCBhc2tlZCBmb3IgYSB0aW1lIG9sZGVyIHRoYW4gZXZlcnkgc3Vydml2aW5nCm9ic2VydmF0aW9uIG9mIHRoZSBtYXJrZXQgKHRoZSByaW5nIGtlZXBzIHRoZSBtb3N0IHJlY2VudCAxNikuAAAAAAAAEU9ic2VydmF0aW9uVG9vT2xkAAAAAAAAGwAAADhgZmluYWxpemVfbWFya2V0YCBjYWxsZWQgYmVmb3JlIHRoZSByZWRlbXB0aW9uIGRlYWRsaW5lLgAAABRSZWRlbXB0aW9uV2luZG93T3BlbgAAABwAAAA/TWFya2V0IGFscmVhZHkgY2xvc2VkIGJ5IGBmaW5hbGl6ZV9tYXJrZXRgOyByZWRlbXB0aW9uIGlzIG92ZXIuAAAAABBSZWRlbXB0aW9uQ2xvc2VkAAAAHQAAALBMZWdhY3kgbWFya2V0IGNyZWF0ZWQgYmVmb3JlIGBTZXR0bGVTdGF0ZWAgZXhpc3RlZDogb3V0c3RhbmRpbmcgc2hhcmVzCmNhbm5vdCBiZSByZWNvbnN0cnVjdGVkIG9uLWNoYWluLCBzbyBpdCBoYXMgbm8gZGVhZGxpbmUgYW5kIGNhbm5vdCBiZQpmaW5hbGl6ZWQgKHN0aWxsIGZ1bGx5IHJlZGVlbWFibGUpLgAAAAxOb3RTdXBwb3J0ZWQAAAAeAAAAPUEgYmF0Y2ggY2FsbCBjYXJyaWVkIG5vIGlkcyBvciBtb3JlIHRoYW4gYE1BWF9CQVRDSGAgb2YgdGhlbS4AAAAAAAANQmF0Y2hUb29MYXJnZQAAAAAAAB8AAACISW5ib3VuZCBjb2xsYXRlcmFsIHRyYW5zZmVyIGRlbGl2ZXJlZCBmZXdlciAob3IgZGlmZmVyZW50KSB1bml0cyB0aGFuCmV4cGVjdGVkLCBlLmcuIGEgZmVlLW9uLXRyYW5zZmVyIG9yIHVuZGVyLWRlbGl2ZXJpbmcgdG9rZW4gKCMxMzcpLgAAABNDb2xsYXRlcmFsU2hvcnRmYWxsAAAAACAAAABAQWxsb3ctbGlzdCBwYXJhbWV0ZXJzIGZhaWxlZCB2YWxpZGF0aW9uIChkZWNpbWFscywgc2VlZCBib3VuZHMpLgAAABdJbnZhbGlkQ29sbGF0ZXJhbFBhcmFtcwAAAAAhAAAAAAAAABBSZXNvbHZlck1pc21hdGNoAAAAIgAAAAAAAAAXTm9QZW5kaW5nTWFya2V0UmVzb2x2ZXIAAAAAIwAAAAAAAAAWTWFya2V0UmVzb2x2ZXJOb3RSZWFkeQAAAAAAJAAAAAAAAAAVTWFya2V0UmVzb2x2ZXJFeHBpcmVkAAAAAAAAJQAAAAAAAAAaT2xkUmVzb2x2ZXJDb25zZW50UmVxdWlyZWQAAAAAACYAAABiYGNyZWF0ZV9tYXJrZXRgIHVzZWQgYSB0b2tlbiBtaXNzaW5nIGZyb20sIG9yIGRpc2FibGVkIGluLCB0aGUKYWRtaW4gY29sbGF0ZXJhbCBhbGxvdy1saXN0ICgjMTUxKS4AAAAAABRDb2xsYXRlcmFsTm90QWxsb3dlZAAAACcAAAA4VGhlIG1hcmtldCB3YXMgY2xvc2VkIG91dCBhbmQgaXRzIHJlbWFpbmluZyB2YWx1ZSBzd2VwdC4AAAAPTWFya2V0Q2xvc2VkT3V0AAAAACgAAAAAAAAAE0ludmFsaWRPdXRjb21lSW5kZXgAAAAAKQ==",
        "AAAABQAAAAAAAAAAAAAABVRyYWRlAAAAAAAAAQAAAAV0cmFkZQAAAAAAAAkAAAAAAAAACW1hcmtldF9pZAAAAAAAAAYAAAABAAAAAAAAAAZ0cmFkZXIAAAAAABMAAAABAAAAAAAAAAdvdXRjb21lAAAAB9AAAAAHT3V0Y29tZQAAAAAAAAAAAAAAAAZpc19idXkAAAAAAAEAAAAAAAAAAAAAAApjb2xsYXRlcmFsAAAAAAALAAAAAAAAAAAAAAAGc2hhcmVzAAAAAAALAAAAAAAAAAAAAAADZmVlAAAAAAsAAAAAAAAAAAAAAAtyZXNlcnZlX3llcwAAAAALAAAAAAAAAAAAAAAKcmVzZXJ2ZV9ubwAAAAAACwAAAAAAAAAC",
        "AAAAAQAAAAAAAAAAAAAABkNvbmZpZwAAAAAABwAAAAAAAAAFYWRtaW4AAAAAAAATAAAAAAAAAApjb2xsYXRlcmFsAAAAAAATAAAAAAAAAA9kZWZhdWx0X2ZlZV9icHMAAAAABAAAAAAAAAAGcGF1c2VkAAAAAAABAAAAAAAAABZwcm90b2NvbF9mZWVfc2hhcmVfYnBzAAAAAAAEAAAAAAAAAAhyZXNvbHZlcgAAABMAAAAAAAAACHRyZWFzdXJ5AAAAEw==",
        "AAAAAQAAAAAAAAAAAAAABk1hcmtldAAAAAAADQAAAAAAAAAIY2F0ZWdvcnkAAAfQAAAACENhdGVnb3J5AAAAPFVuaXggc2Vjb25kcyAobGVkZ2VyIHRpbWVzdGFtcCkuIFRyYWRpbmcgc3RvcHMgYXQgdGhpcyB0aW1lLgAAAApjbG9zZV90aW1lAAAAAAAGAAAAAAAAAAdjcmVhdG9yAAAAABMAAAAAAAAAB2ZlZV9icHMAAAAABAAAACZUcmFkaW5nIGZlZXMgd2FpdGluZyBmb3IgYHN3ZWVwX2ZlZXNgLgAAAAAADGZlZXNfYWNjcnVlZAAAAAsAAAA4Q3JlYXRvciBoYXMgd2l0aGRyYXduIHRoZSBwb29sIHJlbWFpbmRlciBhZnRlciBmaW5hbGl0eS4AAAAKbHBfY2xhaW1lZAAAAAAAAQAAAChJUEZTIENJRCAvIFVSSSBvZiB0aGUgcXVlc3Rpb24gbWV0YWRhdGEuAAAACG1ldGFfdXJpAAAAEAAAAIZzaGEyNTYgb2YgdGhlIGNhbm9uaWNhbCBxdWVzdGlvbiBKU09OIHN0b3JlZCBvZmYtY2hhaW4gKElQRlMpLCBzbyBhCmNsaWVudCBjYW4gcHJvdmUgdGhlIHRleHQgaXQgc2hvd3MgaXMgdGhlIHRleHQgdGhhdCB3YXMgY29tbWl0dGVkLgAAAAAADXF1ZXN0aW9uX2hhc2gAAAAAAAPuAAAAIAAAAAAAAAAKcmVzZXJ2ZV9ubwAAAAAACwAAAAAAAAALcmVzZXJ2ZV95ZXMAAAAACwAAAS9Db21taXRtZW50IHRvIGhvdyB0aGlzIG1hcmtldCB3aWxsIGJlIHJlc29sdmVkLCBmaXhlZCBhdCBjcmVhdGlvbiBzbwp0aGUgY3JlYXRvciBjYW5ub3QgcGljayBmYXZvcmFibGUgcmVzb2x1dGlvbiBydWxlcyBhZnRlciBzZWVpbmcKdHJhZGluZyBhY3Rpdml0eS4gVGhlIHJlc29sdmVyIGNvbnRyYWN0IHZlcmlmaWVzIGEgcmV2ZWFsZWQgc3BlYwphZ2FpbnN0IHRoaXMgaGFzaCBiZWZvcmUgY29uZmlndXJpbmcgaXRzZWxmIGZvciB0aGUgbWFya2V0LiBTZWUKYGRvY3MvYWRyLzAwMDEtcmVzb2x1dGlvbi1jb21taXRtZW50Lm1kYC4AAAAAD3Jlc29sdXRpb25faGFzaAAAAAPuAAAAIAAAAEBDb21wbGV0ZSBzZXRzIGluIGV4aXN0ZW5jZSA9PSBjb2xsYXRlcmFsIGxvY2tlZCBmb3IgdGhpcyBtYXJrZXQuAAAAC3NldHNfbWludGVkAAAAAAsAAAAAAAAABnN0YXR1cwAAAAAH0AAAAAxNYXJrZXRTdGF0dXM=",
        "AAAAAAAAAPdTcGVuZCBgY29sbGF0ZXJhbF9pbmAgdG8gYnV5IGBvdXRjb21lYCBzaGFyZXMuIFJldHVybnMgc2hhcmVzIHJlY2VpdmVkLgpSZXZlcnRzIGlmIGZld2VyIHRoYW4gYG1pbl9zaGFyZXNfb3V0YCB3b3VsZCBiZSByZWNlaXZlZC4KCkxlZ2FjeSBlbnRyeXBvaW50OiBubyBkZWFkbGluZSBhbmQgbm8gbGltaXQgcHJpY2UsIHNvIGEgc2lnbmVkIGJvdW5kCmNhbiBleGVjdXRlIGF0IGFueSBsYXRlciB0aW1lLiBQcmVmZXIgYGJ1eV92MmAuAAAAAANidXkAAAAABQAAAAAAAAAGdHJhZGVyAAAAAAATAAAAAAAAAAltYXJrZXRfaWQAAAAAAAAGAAAAAAAAAAdvdXRjb21lAAAAB9AAAAAHT3V0Y29tZQAAAAAAAAAADWNvbGxhdGVyYWxfaW4AAAAAAAALAAAAAAAAAA5taW5fc2hhcmVzX291dAAAAAAACwAAAAEAAAPpAAAACwAAAAM=",
        "AAAAAgAAAAAAAAAAAAAAB0RhdGFLZXkAAAAAKAAAAAAAAAAAAAAABUFkbWluAAAAAAAAAAAAAAAAAAAMUGVuZGluZ0FkbWluAAAAAAAAAAAAAAAKQ29sbGF0ZXJhbAAAAAAAAAAAAAAAAAAIVHJlYXN1cnkAAAAAAAAAAAAAAAhSZXNvbHZlcgAAAAAAAAAAAAAAD1BlbmRpbmdSZXNvbHZlcgAAAAAAAAAAAAAAABRSZXNvbHZlclNuYXBzaG90RnJvbQAAAAEAAAAAAAAAFVBlbmRpbmdNYXJrZXRSZXNvbHZlcgAAAAAAAAEAAAAGAAAAAAAAAAAAAAAPUGVuZGluZ1RyZWFzdXJ5AAAAAAAAAAAAAAAADURlZmF1bHRGZWVCcHMAAAAAAAAAAAAAAAAAABNQcm90b2NvbEZlZVNoYXJlQnBzAAAAAAAAAAAAAAAADkRlZmF1bHRCcmVha2VyAAAAAAAAAAAAAAAAAAZQYXVzZWQAAAAAAAAAAAAAAAAABk5leHRJZAAAAAAAAAAAAAAAAAAURGVmYXVsdFJlZGVlbUhvcml6b24AAAAAAAAAgmBMcEV4cGlyeVBvbGljeWAgc25hcHNob3R0ZWQgaW50byBtYXJrZXRzIGNyZWF0ZWQgYWZ0ZXIgdGhlIGNhbGwKKGlzc3VlICMzNzIpLiBBYnNlbnQgbWVhbnMgYFBheUxwYCAoc2VlIGBzZXRfZGVmYXVsdF9scF9leHBpcnlgKS4AAAAAAA9EZWZhdWx0THBFeHBpcnkAAAAAAAAAAKpgQnJlYWtlckNvbmZpZ1YyYCBkZWZhdWx0IChpc3N1ZSAjMzczKS4gQWJzZW50IG1lYW5zIG5vIGBCcmVha2VyVjJgCmlzIHNuYXBzaG90dGVkIGludG8gbmV3IG1hcmtldHMgKHRoZXkgbWF5IHN0aWxsIGdldCB0aGUgbGVnYWN5CmBCcmVha2VyQ29uZmlnYCBmcm9tIGBEZWZhdWx0QnJlYWtlcmApLgAAAAAAEERlZmF1bHRCcmVha2VyVjIAAAAAAAAAhkRlZmF1bHQgYE9yYWNsZVN0YXRlVjI6OmJ1Y2tldF9zZWNzYCBzbmFwc2hvdHRlZCBpbnRvIG1hcmtldHMKY3JlYXRlZCBhZnRlciB0aGUgY2FsbCAoaXNzdWUgIzM3NCkuIEFic2VudCBtZWFucwpgREVGQVVMVF9CVUNLRVRfU0VDU2AuAAAAAAATRGVmYXVsdE9yYWNsZUJ1Y2tldAAAAAABAAAAAAAAAAZNYXJrZXQAAAAAAAEAAAAGAAAAAQAAAAAAAAAIUG9zaXRpb24AAAACAAAABgAAABMAAAABAAAAAAAAAAZTZXR0bGUAAAAAAAEAAAAGAAAAAQAAAE5MZWdhY3kgVFdBUCBhY2N1bXVsYXRvciAoY2xvc2VkICMxMSkuIFJlYWQgb25seSBmb3IgbWlncmF0aW9uOyBzZWUKYE9yYWNsZVYyYC4AAAAAAAZPcmFjbGUAAAAAAAEAAAAGAAAAAQAAAHBgT3JhY2xlU3RhdGVWMmAgKGlzc3VlICMzNzQpLiBgT2JzKHU2NCwgdTMyKWAgc2xvdHMgYXJlIHNoYXJlZCB3aXRoCnRoZSBsZWdhY3kgYE9yYWNsZWAgZW50cnkgdGhleSBtaWdyYXRlIGZyb20uAAAACE9yYWNsZVYyAAAAAQAAAAYAAAABAAAAAAAAAANPYnMAAAAAAgAAAAYAAAAEAAAAAQAAAAAAAAAIRmVlVGVybXMAAAABAAAABgAAAAEAAAC0YFN3ZWVwVGVybXNgIHNuYXBzaG90dGVkIGF0IGNyZWF0aW9uIChpc3N1ZSAjMzcyKS4gQWJzZW50IGZvcgptYXJrZXRzIGNyZWF0ZWQgYmVmb3JlIGl0IGV4aXN0ZWQ7IGBmaW5hbGl6ZV9tYXJrZXRgIGZhbGxzIGJhY2sgdG8KdGhlIGxlZ2FjeSBkZXN0aW5hdGlvbnMgZG9jdW1lbnRlZCBvbiBgU3dlZXBUZXJtc2AuAAAAClN3ZWVwVGVybXMAAAAAAAEAAAAGAAAAAQAAAAAAAAAGTHBGZWVzAAAAAAABAAAABgAAAAEAAAAAAAAAB0JyZWFrZXIAAAAAAQAAAAYAAAABAAAA8GBCcmVha2VyQ29uZmlnVjJgIHNuYXBzaG90dGVkIGF0IGNyZWF0aW9uIChpc3N1ZSAjMzczKSwgaW5kZXBlbmRlbnQKb2YgdGhlIGxlZ2FjeSBgQnJlYWtlcmAgZW50cnkuIEFic2VudCBtZWFucyB0aGUgbWFya2V0IGhhcyBubyBWMgpjb25maWc7IGBicmVha2VyX2NvbmZpZ192MmAgdGhlbiBzeW50aGVzaXNlcyBvbmUgd2l0aCBgYW5jaG9yID0KTGVkZ2VyT3BlbmAgZnJvbSBgQnJlYWtlcmAsIGlmIHRoYXQgZXhpc3RzLgAAAAlCcmVha2VyVjIAAAAAAAABAAAABgAAAAEAAAAAAAAADk1hcmtldFJlc29sdmVyAAAAAAABAAAABgAAAAEAAAAAAAAAEENvbGxhdGVyYWxQYXJhbXMAAAABAAAAEwAAAAEAAAAAAAAAEE1hcmtldENvbGxhdGVyYWwAAAABAAAABgAAAAEAAAAAAAAABkxvY2tlZAAAAAAAAQAAABMAAAABAAAAAAAAAARCYW5kAAAAAQAAAAYAAAABAAAAAAAAAARLaW5kAAAAAQAAAAYAAAABAAAAAAAAAAlDYXRNYXJrZXQAAAAAAAABAAAABgAAAAEAAAAAAAAAC0NhdFBvc2l0aW9uAAAAAAIAAAAGAAAAEwAAAAEAAAAAAAAABlNjYWxhcgAAAAAAAQAAAAYAAAABAAAAAAAAAAtGZWVTY2hlZHVsZQAAAAABAAAABgAAAAAAAAAAAAAAEkRlZmF1bHRGZWVTY2hlZHVsZQAA",
        "AAAAAAAAAVZSZWNlaXZlIGV4YWN0bHkgYGNvbGxhdGVyYWxfb3V0YCBieSBzZWxsaW5nIGBvdXRjb21lYCBzaGFyZXMuIFJldHVybnMKc2hhcmVzIHNvbGQuIFJldmVydHMgaWYgbW9yZSB0aGFuIGBtYXhfc2hhcmVzX2luYCB3b3VsZCBiZSBuZWVkZWQuCkNsaWVudHMgdHVybiAic2VsbCBOIHNoYXJlcyIgaW50byBgY29sbGF0ZXJhbF9vdXRgIG9mZi1jaGFpbgooc2VlIGBtYXRoOjpjYWxjX3NlbGxgIGRvY3MpIGFuZCBhZGQgYSBzbGlwcGFnZSBtYXJnaW4gdG8gYG1heF9zaGFyZXNfaW5gLgoKTGVnYWN5IGVudHJ5cG9pbnQ6IG5vIGRlYWRsaW5lIGFuZCBubyBsaW1pdCBwcmljZS4gUHJlZmVyIGBzZWxsX3YyYC4AAAAAAARzZWxsAAAABQAAAAAAAAAGdHJhZGVyAAAAAAATAAAAAAAAAAltYXJrZXRfaWQAAAAAAAAGAAAAAAAAAAdvdXRjb21lAAAAB9AAAAAHT3V0Y29tZQAAAAAAAAAADmNvbGxhdGVyYWxfb3V0AAAAAAALAAAAAAAAAA1tYXhfc2hhcmVzX2luAAAAAAAACwAAAAEAAAPpAAAACwAAAAM=",
        "AAAAAAAAAWZUaW1lLXdlaWdodGVkIGF2ZXJhZ2UgWUVTIHByaWNlIGluIGJwcyBvdmVyIHRoZSB0cmFpbGluZwpgd2luZG93X3NlY3NgLCBmbG9vcmVkLiBSZWplY3RzIGEgemVybyB3aW5kb3cgKGBJbnZhbGlkQW1vdW50YCkuCkEgd2luZG93IHJlYWNoaW5nIGJlZm9yZSB0aGUgb2xkZXN0IG9ic2VydmF0aW9uIGZhaWxzIHdpdGgKYE9ic2VydmF0aW9uVG9vT2xkYC4gVGhlIGFjY3VtdWxhdG9yIGlzIGZyb3plbiBhdCBgY2xvc2VfdGltZWAKKGlzc3VlICMzNzQpLCBzbyBhIHdpbmRvdyBleHRlbmRpbmcgcGFzdCBpdCBrZWVwcyBhdmVyYWdpbmcgdGhlCmZpbmFsIHByaWNlIGluc3RlYWQgb2YgZXh0cmFwb2xhdGluZyBpbmRlZmluaXRlbHkuAAAAAAAEdHdhcAAAAAIAAAAAAAAACW1hcmtldF9pZAAAAAAAAAYAAAAAAAAAC3dpbmRvd19zZWNzAAAAAAYAAAABAAAD6QAAAAQAAAAD",
        "AAAABQAAAAAAAAAAAAAAB1RyYWRlVjIAAAAAAQAAAAh0cmFkZV92MgAAAAoAAAAAAAAACW1hcmtldF9pZAAAAAAAAAYAAAABAAAAAAAAAAZ0cmFkZXIAAAAAABMAAAABAAAAAAAAAAdvdXRjb21lAAAAB9AAAAAHT3V0Y29tZQAAAAAAAAAAAAAAAAZpc19idXkAAAAAAAEAAAAAAAAAAAAAAApjb2xsYXRlcmFsAAAAAAALAAAAAAAAAAAAAAAGc2hhcmVzAAAAAAALAAAAAAAAAAAAAAADZmVlAAAAAAsAAAAAAAAAAAAAAAdmZWVfYnBzAAAAAAQAAAAAAAAAAAAAAAtyZXNlcnZlX3llcwAAAAALAAAAAAAAAAAAAAAKcmVzZXJ2ZV9ubwAAAAAACwAAAAAAAAAC",
        "AAAAAQAAAahGZWUgZGVzdGluYXRpb24gYW5kIHNwbGl0LCBzbmFwc2hvdHRlZCBwZXIgbWFya2V0IGF0IGNyZWF0aW9uIGFzIGEgc2lkZQplbnRyeSAoYERhdGFLZXk6OkZlZVRlcm1zYCkgc28gYE1hcmtldGAncyBYRFIgc2hhcGUgbmV2ZXIgY2hhbmdlcy4KCk1hcmtldHMgY3JlYXRlZCBiZWZvcmUgdGhpcyBlbnRyeSBleGlzdGVkIGhhdmUgbm8gYEZlZVRlcm1zYCBhbmQga2VlcCB0aGUKbGVnYWN5IGJlaGF2aW91cjogYHN3ZWVwX2ZlZXNgIHBheXMgd2hhdGV2ZXIgYERhdGFLZXk6OlRyZWFzdXJ5YCBob2xkcyBhdApzd2VlcCB0aW1lLCB3aXRoIHRoZSBwcm90b2NvbCBrZWVwaW5nIDEwMCUgb2YgdGhlIGZlZS4gVGhhdCBmYWxsYmFjayBpcwpkb2N1bWVudGVkIGluIGBzd2VlcF9mZWVzYCBhbmQgbWFrZXMgdGhlIHVwZ3JhZGUgbWlncmF0aW9uLWZyZWUuAAAAAAAAAAhGZWVUZXJtcwAAAAIAAACGUHJvdG9jb2wncyBzaGFyZSBvZiBlYWNoIHRyYWRlIGZlZSBpbiBicHM7IHRoZSByZXN0IGlzIHRoZSBMUCdzLgowLi49QlBTLiBBdCBCUFMgKHRoZSBkZWZhdWx0KSB0aGUgc3BsaXQgaXMgZXhhY3RseSB0b2RheSdzIGJlaGF2aW91ci4AAAAAABJwcm90b2NvbF9zaGFyZV9icHMAAAAAAAQAAAB7V2hlcmUgdGhlIHByb3RvY29sJ3MgZmVlIHNoYXJlIGlzIHN3ZXB0LiBGcm96ZW4gYXQgY3JlYXRpb246IGxhdGVyCmBzZXRfdHJlYXN1cnlgIGNhbGxzIG5ldmVyIHJlZGlyZWN0IGZlZXMgYWxyZWFkeSBlYXJuZWQuAAAAAAlyZWNpcGllbnQAAAAAAAAT",
        "AAAAAQAAAAAAAAAAAAAACFBvc2l0aW9uAAAAAgAAAAAAAAACbm8AAAAAAAsAAAAAAAAAA3llcwAAAAAL",
        "AAAAAAAAAAAAAAAFYWRtaW4AAAAAAAAAAAAAAQAAA+kAAAATAAAAAw==",
        "AAAABQAAAAAAAAAAAAAACENhdFRyYWRlAAAAAQAAAAljYXRfdHJhZGUAAAAAAAAIAAAAAAAAAAltYXJrZXRfaWQAAAAAAAAGAAAAAQAAAAAAAAAGdHJhZGVyAAAAAAATAAAAAQAAAAAAAAANb3V0Y29tZV9pbmRleAAAAAAAAAQAAAAAAAAAAAAAAAZpc19idXkAAAAAAAEAAAAAAAAAAAAAAApjb2xsYXRlcmFsAAAAAAALAAAAAAAAAAAAAAAGc2hhcmVzAAAAAAALAAAAAAAAAAAAAAADZmVlAAAAAAsAAAAAAAAAAAAAAAhyZXNlcnZlcwAAA+oAAAALAAAAAAAAAAI=",
        "AAAABQAAAAAAAAAAAAAACFJlZGVlbWVkAAAAAQAAAAhyZWRlZW1lZAAAAAMAAAAAAAAACW1hcmtldF9pZAAAAAAAAAYAAAABAAAAAAAAAAZob2xkZXIAAAAAABMAAAABAAAAAAAAAAZwYXlvdXQAAAAAAAsAAAAAAAAAAg==",
        "AAAAAQAAADNUZW1wb3JhcnkgKG9uZSBsZWRnZXIpIGJhbmQgcmVmZXJlbmNlIGZvciBhIG1hcmtldC4AAAAAAAAAAAlCYW5kU3RhdGUAAAAAAAACAAAAAAAAAApsZWRnZXJfc2VxAAAAAAAEAAAAAAAAAA1yZWZfcHJpY2VfYnBzAAAAAAAABA==",
        "AAAAAQAAAD5PbmUgbWFya2V0J3Mgb3V0Y29tZSBpbnNpZGUgYSBgQmF0Y2hSZXN1bHRgLCBpbiByZXF1ZXN0IG9yZGVyLgAAAAAAAAAAAAlCYXRjaEl0ZW0AAAAAAAADAAAAAAAAAAltYXJrZXRfaWQAAAAAAAAGAAAAAAAAAAZwYXlvdXQAAAAAAAsAAAAAAAAABnN0YXR1cwAAAAAH0AAAAAtCYXRjaFN0YXR1cwA=",
        "AAAAAQAAAAAAAAAAAAAACUNhdE1hcmtldAAAAAAAAAwAAAAAAAAACGNhdGVnb3J5AAAH0AAAAAhDYXRlZ29yeQAAAAAAAAAKY2xvc2VfdGltZQAAAAAABgAAAAAAAAAHY3JlYXRvcgAAAAATAAAAAAAAAAdmZWVfYnBzAAAAAAQAAAAAAAAADGZlZXNfYWNjcnVlZAAAAAsAAAAAAAAACmxwX2NsYWltZWQAAAAAAAEAAAAAAAAACG1ldGFfdXJpAAAAEAAAAAAAAAANcXVlc3Rpb25faGFzaAAAAAAAA+4AAAAgAAAAAAAAAAhyZXNlcnZlcwAAA+oAAAALAAAAAAAAAA9yZXNvbHV0aW9uX2hhc2gAAAAD7gAAACAAAAAAAAAAC3NldHNfbWludGVkAAAAAAsAAAAAAAAABnN0YXR1cwAAAAAH0AAAAAlDYXRTdGF0dXMAAAA=",
        "AAAAAgAAAAAAAAAAAAAACUNhdFN0YXR1cwAAAAAAAAMAAAAAAAAAAAAAAARPcGVuAAAAAQAAAAAAAAAIUmVzb2x2ZWQAAAABAAAABAAAAAAAAAAAAAAABFZvaWQ=",
        "AAAAAgAAAAAAAAAAAAAACUxpZmVjeWNsZQAAAAAAAAMAAAAAAAAAAAAAAARPcGVuAAAAAAAAAAAAAAAFRmluYWwAAAAAAAAAAAAAAAAAAAZDbG9zZWQAAA==",
        "AAAAAgAAAIZBIHRyYWRlJ3Mgc2lkZSBhbmQgc2l6ZSwgZm9yIGBicmVha2VyX2NoZWNrYCAoaXNzdWUgIzM3Myk6IG1pcnJvcnMKYGRvX2J1eWAvYGRvX3NlbGxgJ3Mgb3duIGlucHV0cyBzbyBhIHByZXZpZXcgbWF0Y2hlcyB0aGUgcmVhbCBjYWxsLgAAAAAAAAAAAAlUcmFkZVNpZGUAAAAAAAACAAAAAQAAAAAAAAADQnV5AAAAAAEAAAALAAAAAQAAAAAAAAAEU2VsbAAAAAEAAAAL",
        "AAAAAAAAAdRgYnV5YCBwbHVzIGEgZGVhZGxpbmUgKGBlbnYubGVkZ2VyKCkudGltZXN0YW1wKClgIHNlY29uZHMg4oCUIG5ldHdvcmsKdGltZSwgbm90IHRoZSBjbGllbnQgY2xvY2spIGFuZCBhbiBhdmVyYWdlLXByaWNlIGxpbWl0CihgbGltaXRfcHJpY2VfYnBzYCBwZXIgc2hhcmUsIDEuMCA9IEJQUzsgMCA9IG5vIGxpbWl0KS4KClRoZSBhdmVyYWdlIHByaWNlIGluY2x1ZGVzIHRoZSBmZWUgKGBmZWVgIGlzIHBhcnQgb2YgYGNvbGxhdGVyYWxfaW5gKQphbmQsIGZvciBhIE5PIGJ1eSwgaXMgY29tcGFyZWQgYWdhaW5zdCB0aGUgTk8gcHJpY2UuIEJlY2F1c2UgdGhlCmRlYWRsaW5lIGNoZWNrIHJ1bnMgYmVmb3JlIGByZXF1aXJlX2F1dGhgLCBhbiBleHBpcmVkIHRyYW5zYWN0aW9uCmZhaWxzIGNoZWFwbHkuIEEgbGltaXQgYWJvdmUgQlBTIGNhbiBuZXZlciBwYXNzIGZvciBhIGJ1eSBhbmQgaXMKcmVqZWN0ZWQgYXMgaW52YWxpZC4AAAAGYnV5X3YyAAAAAAAHAAAAAAAAAAZ0cmFkZXIAAAAAABMAAAAAAAAACW1hcmtldF9pZAAAAAAAAAYAAAAAAAAAB291dGNvbWUAAAAH0AAAAAdPdXRjb21lAAAAAAAAAAANY29sbGF0ZXJhbF9pbgAAAAAAAAsAAAAAAAAADm1pbl9zaGFyZXNfb3V0AAAAAAALAAAAAAAAAA9saW1pdF9wcmljZV9icHMAAAAABAAAAAAAAAAIZGVhZGxpbmUAAAAGAAAAAQAAA+kAAAALAAAAAw==",
        "AAAAAAAAAGlQYXlzIG91dCBgaG9sZGVyYCdzIHBvc2l0aW9uIGZvciBhIGZpbmFsIG1hcmtldCBhbmQgY2xlYXJzIGl0LgpMb3NpbmcgcG9zaXRpb25zIGNsZWFyIHdpdGggYSBwYXlvdXQgb2YgMC4AAAAAAAAGcmVkZWVtAAAAAAACAAAAAAAAAAZob2xkZXIAAAAAABMAAAAAAAAACW1hcmtldF9pZAAAAAAAAAYAAAABAAAD6QAAAAsAAAAD",
        "AAAABQAAAAAAAAAAAAAACUZlZXNTd2VwdAAAAAAAAAEAAAAKZmVlc19zd2VwdAAAAAAAAgAAAAAAAAAJbWFya2V0X2lkAAAAAAAABgAAAAEAAAAAAAAABmFtb3VudAAAAAAACwAAAAAAAAAC",
        "AAAABQAAACVWMSBldmVudDogbWFya2V0IHBhdXNlIHN0YXRlIGNoYW5nZWQuAAAAAAAAAAAAAAlQYXVzZWRTZXQAAAAAAAABAAAACnBhdXNlZF9zZXQAAAAAAAIAAAAAAAAAB3ZlcnNpb24AAAAABAAAAAEAAAAAAAAABnBhdXNlZAAAAAAAAQAAAAAAAAAC",
        "AAAAAgAAAXNXaGF0IHRoZSBiYW5kJ3MgcmVmZXJlbmNlIHByaWNlIHRyYWNrcyAoaXNzdWUgIzM3MykuIGBMZWRnZXJPcGVuYCBpcyB0aGUKb3JpZ2luYWwsIHNpbmdsZS1sZWRnZXItb25seSBhbmNob3IgKHNlZSBgQnJlYWtlckNvbmZpZ2ApOyBgVHdhcCh3KWAKYW5jaG9ycyB0byB0aGUgbWFya2V0J3Mgb3duIGB3YC1zZWNvbmQgdGltZS13ZWlnaHRlZCBhdmVyYWdlIGluc3RlYWQsIHNvCndhbGtpbmcgdGhlIHByaWNlIG92ZXIgbWFueSBsZWRnZXJzIChlYWNoIGluZGl2aWR1YWxseSB1bmRlcgpgbWF4X2ltcGFjdF9icHNgKSBpcyBib3VuZGVkIGJ5IGBiYW5kX2Jwc2AgZnJvbSB0aGUgYXZlcmFnZSByYXRoZXIgdGhhbgpyZXNldHRpbmcgZXZlcnkgbGVkZ2VyLgAAAAAAAAAACkJhbmRBbmNob3IAAAAAAAIAAAAAAAAAAAAAAApMZWRnZXJPcGVuAAAAAAABAAAAIVdpbmRvdyBpbiBzZWNvbmRzLCBmZWQgdG8gYHR3YXBgLgAAAAAAAARUd2FwAAAAAQAAAAY=",
        "AAAAAgAAAAAAAAAAAAAACk1hcmtldEtpbmQAAAAAAAIAAAAAAAAAAAAAAAZCaW5hcnkAAAAAAAEAAAAAAAAAC0NhdGVnb3JpY2FsAAAAAAEAAAAE",
        "AAAAAQAAAAAAAAAAAAAACk1hcmtldFZpZXcAAAAAAAMAAAAAAAAACWxpZmVjeWNsZQAAAAAAB9AAAAAJTGlmZWN5Y2xlAAAAAAAAAAAAAAZtYXJrZXQAAAAAB9AAAAAGTWFya2V0AAAAAAAAAAAAD3JlZGVlbV9kZWFkbGluZQAAAAPoAAAABg==",
        "AAAAAgAAAM9XaHkgYSBtYXJrZXQgaW4gYSBiYXRjaCBjYWxsIGRpZCBub3Qgc2V0dGxlLiBgRHVwbGljYXRlYCBpcyByZXNlcnZlZDoKaWRzIGFyZSB2YWxpZGF0ZWQgc3RyaWN0bHkgYXNjZW5kaW5nIGZpcnN0LCBzbyBhIGR1cGxpY2F0ZSBpcyByZWplY3RlZAphcyBgSW52YWxpZEFtb3VudGAgYmVmb3JlIHRoZSBiYXRjaCBydW5zIGFuZCBuZXZlciByZWFjaGVzIGEgc2tpcC4AAAAAAAAAAApTa2lwUmVhc29uAAAAAAAHAAAAAAAAAAAAAAAITm90Rm91bmQAAAAAAAAAAAAAAAhOb3RGaW5hbAAAAAAAAAAAAAAAD05vdGhpbmdUb1JlZGVlbQAAAAAAAAAAAAAAAA5BbHJlYWR5Q2xhaW1lZAAAAAAAAAAAAAAAAAAKTm90Q3JlYXRvcgAAAAAAAAAAAAAAAAAJRHVwbGljYXRlAAAAAAAAAAAAAAAAAAAGQ2xvc2VkAAA=",
        "AAAAAQAAAAAAAAAAAAAAClN3ZWVwVGVybXMAAAAAAAIAAAAAAAAACWxwX2V4cGlyeQAAAAAAB9AAAAAOTHBFeHBpcnlQb2xpY3kAAAAAADRXaGVyZSBleHBpcmVkIHVzZXIgY2xhaW1zIGFuZCB2b2lkIHJvdW5kaW5nIGR1c3QgZ28uAAAAEnJlc2lkdWFsX3JlY2lwaWVudAAAAAAAEw==",
        "AAAAAAAAAAAAAAAHYnV5X2NhdAAAAAAFAAAAAAAAAAZ0cmFkZXIAAAAAABMAAAAAAAAACW1hcmtldF9pZAAAAAAAAAYAAAAAAAAADW91dGNvbWVfaW5kZXgAAAAAAAAEAAAAAAAAAA1jb2xsYXRlcmFsX2luAAAAAAAACwAAAAAAAAAObWluX3NoYXJlc19vdXQAAAAAAAsAAAABAAAD6QAAAAsAAAAD",
        "AAAAAAAAAiRDdW11bGF0aXZlIFlFUy1wcmljZS1zZWNvbmRzIGFzIG9mIGBub3cgLSBzZWNvbmRzX2Fnb2AuCgpUaGUgYWNjdW11bGF0b3IgaXMgcGllY2V3aXNlIGxpbmVhciBpbiB0aW1lICh0aGUgcHJpY2Ugb25seSBtb3ZlcyB3aGVuCmEgdHJhZGUgbGFuZHMpLCBzbyBiZXR3ZWVuIG9ic2VydmF0aW9ucyB0aGUgdmFsdWUgaXMgaW50ZXJwb2xhdGVkCmFsb25nIHRoZSBjaG9yZCwgYW5kIHRpbWVzIGFmdGVyIHRoZSBsYXN0IHRyYWRlIGV4dHJhcG9sYXRlIGF0IHRoZQpsYXN0IHRyYWRlZCBwcmljZS4gRmFpbHMgd2l0aCBgT2JzZXJ2YXRpb25Ub29PbGRgIHdoZW4gYHNlY29uZHNfYWdvYApyZWFjaGVzIGJlZm9yZSB0aGUgb2xkZXN0IHN1cnZpdmluZyBvYnNlcnZhdGlvbiAodGhlIHJpbmcga2VlcHMgdGhlCm1vc3QgcmVjZW50IDE2KSwgYW5kIHdpdGggYE5vdFN1cHBvcnRlZGAgZm9yIG1hcmtldHMgY3JlYXRlZCBiZWZvcmUKdGhlIGFjY3VtdWxhdG9yIGV4aXN0ZWQuIEEgbWlzc2luZyAoYXJjaGl2ZWQpIHJpbmcgc2xvdCBpcyBza2lwcGVkLApuZXZlciBhIHBhbmljLgAAAAdvYnNlcnZlAAAAAAIAAAAAAAAACW1hcmtldF9pZAAAAAAAAAYAAAAAAAAAC3NlY29uZHNfYWdvAAAAAAYAAAABAAAD6QAAAAsAAAAD",
        "AAAAAAAAAAAAAAAHcmVzb2x2ZQAAAAACAAAAAAAAAAltYXJrZXRfaWQAAAAAAAAGAAAAAAAAAAdvdXRjb21lAAAAB9AAAAAHT3V0Y29tZQAAAAABAAAD6QAAAAIAAAAD",
        "AAAAAAAAAWxgc2VsbGAgcGx1cyBhIGRlYWRsaW5lIChsZWRnZXIgdGltZXN0YW1wLCBzZWNvbmRzKSBhbmQgYSBtaW5pbXVtCmF2ZXJhZ2UgZXhlY3V0aW9uIHByaWNlIChgbGltaXRfcHJpY2VfYnBzYCBwZXIgc2hhcmUsIDEuMCA9IEJQUykuCgpBIHplcm8gbGltaXQgaXMgdHJpdmlhbGx5IHNhdGlzZmllZCBmb3Igc2VsbHMg4oCUIHVubGlrZSBidXlzLCB3aGVyZSAwCm1lYW5zICJubyBsaW1pdCIg4oCUIGFuZCBhIGxpbWl0IGFib3ZlIEJQUyBjYW4gbmV2ZXIgcGFzcywgc28gbmVpdGhlcgpuZWVkcyBhIHNwZWNpYWwgY2FzZS4gVGhlIGF2ZXJhZ2UgaW5jbHVkZXMgdGhlIGZlZSwgd2hpY2ggdGhlIHRyYWRlcgpwYXlzIG91dCBvZiB0aGUgZ3Jvc3MuAAAAB3NlbGxfdjIAAAAABwAAAAAAAAAGdHJhZGVyAAAAAAATAAAAAAAAAAltYXJrZXRfaWQAAAAAAAAGAAAAAAAAAAdvdXRjb21lAAAAB9AAAAAHT3V0Y29tZQAAAAAAAAAADmNvbGxhdGVyYWxfb3V0AAAAAAALAAAAAAAAAA1tYXhfc2hhcmVzX2luAAAAAAAACwAAAAAAAAAPbGltaXRfcHJpY2VfYnBzAAAAAAQAAAAAAAAACGRlYWRsaW5lAAAABgAAAAEAAAPpAAAACwAAAAM=",
        "AAAAAQAAAJtSZXN1bHQgb2YgYHJlZGVlbV9tYW55YCAvIGBjbGFpbV9wb29sX3JlbWFpbmRlcnNgOiBgdG90YWxgIGlzIHRoZSBzaW5nbGUKYWdncmVnYXRlZCB0cmFuc2ZlciwgYGl0ZW1zYCBoYXMgb25lIGVudHJ5IHBlciByZXF1ZXN0ZWQgbWFya2V0IGluIHRoZQpzYW1lIG9yZGVyLgAAAAAAAAAAC0JhdGNoUmVzdWx0AAAAAAIAAAAAAAAABWl0ZW1zAAAAAAAD6gAAB9AAAAAJQmF0Y2hJdGVtAAAAAAAAAAAAAAV0b3RhbAAAAAAAAAs=",
        "AAAAAgAAAAAAAAAAAAAAC0JhdGNoU3RhdHVzAAAAAAIAAAAAAAAAMFRoZSBtYXJrZXQgc2V0dGxlZCBhbmQgcGFpZCBgQmF0Y2hJdGVtOjpwYXlvdXRgLgAAAAdTZXR0bGVkAAAAAAEAAAAxVGhlIG1hcmtldCB3YXMgc2tpcHBlZDsgYEJhdGNoSXRlbTo6cGF5b3V0YCBpcyAwLgAAAAAAAAdTa2lwcGVkAAAAAAEAAAfQAAAAClNraXBSZWFzb24AAA==",
        "AAAAAQAAAAAAAAAAAAAAC0NhdFBvc2l0aW9uAAAAAAEAAAAAAAAACGJhbGFuY2VzAAAD6gAAAAs=",
        "AAAAAQAAAAAAAAAAAAAAC0ZlZVNjaGVkdWxlAAAAAAQAAAAAAAAACGJhc2VfYnBzAAAABAAAAAAAAAAHbWF4X2JwcwAAAAAEAAAAAAAAAAlyYW1wX3NlY3MAAAAAAAAGAAAAAAAAAA1za2V3X211bHRfYnBzAAAAAAAABA==",
        "AAAAAQAAATdPbmUgcG9pbnQgaW4gdGhlIFRXQVAgcmluZyBidWZmZXIuIEF0IG1vc3Qgb25lIHBlciBkaXN0aW5jdCB0aW1lc3RhbXAsCmV4Y2VwdCBhIHBsYWNlaG9sZGVyIHByZS1pbml0aWFsaXNlZCBieSBgZ3Jvd19vcmFjbGVgIChgdHM6IDBgKTogaXQKc2l0cyBvdXRzaWRlIHRoZSBhY3RpdmUgYFtvbGRlc3QsIG9sZGVzdCArIG9ic19jb3VudClgIHJhbmdlIHVudGlsIGEKcmVhbCB0cmFkZSBhZHZhbmNlcyBpbnRvIGl0LCBzbyBgb2JzZXJ2ZV9hdGAncyBzY2FuIG5ldmVyIHJlYWRzIGl0IGFzCmlmIGl0IHdlcmUgYSBnZW51aW5lIG9ic2VydmF0aW9uLgAAAAAAAAAAC09ic2VydmF0aW9uAAAAAAIAAAArYE9yYWNsZVN0YXRlOjpwcmljZV9jdW11bGF0aXZlYCBhcyBvZiBgdHNgLgAAAAAKY3VtdWxhdGl2ZQAAAAAACwAAAAAAAAACdHMAAAAAAAY=",
        "AAAAAQAAAAAAAAAAAAAAC09yYWNsZVN0YXRlAAAAAAUAAAAtWUVTIHByaWNlIGluIGJwcyBhcyBvZiB0aGUgbW9zdCByZWNlbnQgdHJhZGUuAAAAAAAADmxhc3RfcHJpY2VfYnBzAAAAAAAEAAAAhlRpbWVzdGFtcCB0aGUgYWNjdW11bGF0b3Igd2FzIGxhc3QgYWR2YW5jZWQgdG8gKHRoZSB0aW1lc3RhbXAgb2YgdGhlCm1vc3QgcmVjZW50IHRyYWRlKS4gVGhlIGxhc3QgdHJhZGVkIHByaWNlIGhvbGRzIGZyb20gaGVyZSBvbndhcmQuAAAAAAAHbGFzdF90cwAAAAAGAAAANU9ic2VydmF0aW9ucyB3cml0dGVuIHNvIGZhciwgY2FwcGVkIGF0IGBPUkFDTEVfUklOR2AuAAAAAAAACW9ic19jb3VudAAAAAAAAAQAAAA5UmluZyBzbG90IG9mIHRoZSBuZXdlc3Qgb2JzZXJ2YXRpb24sIGluIGAwLi5PUkFDTEVfUklOR2AuAAAAAAAACW9ic19pbmRleAAAAAAAAAQAAABBUnVubmluZyBzdW0gb2YgYGxhc3RfcHJpY2VfYnBzICogc2Vjb25kc19lbGFwc2VkYCBzaW5jZSBjcmVhdGlvbi4AAAAAAAAQcHJpY2VfY3VtdWxhdGl2ZQAAAAs=",
        "AAAAAQAAAGpQZXItbWFya2V0IHNldHRsZW1lbnQgYm9va2tlZXBpbmcgKGlzc3VlICMxNCkuIExpdmVzIGluIGl0cyBvd24gZW50cnkgc28KdGhlIGBNYXJrZXRgIFhEUiBzdGF5cyB1bmNoYW5nZWQuAAAAAAAAAAAAC1NldHRsZVN0YXRlAAAAAAYAAABqYGZpbmFsaXplX21hcmtldGAgaGFzIHN3ZXB0IHRoZSBtYXJrZXQncyByZW1haW5pbmcgYmFsYW5jZTsgbm8KcmVkZW1wdGlvbiBvciBjbGFpbSBjYW4gZXZlciBwYXkgb3V0IGFnYWluLgAAAAAABmNsb3NlZAAAAAAAAQAAAENUaW1lc3RhbXAgb2YgYHJlc29sdmVgIC8gYHZvaWRfbWFya2V0YDsgMCB3aGlsZSB0aGUgbWFya2V0IGlzIE9wZW4uAAAAAAxmaW5hbGl6ZWRfYXQAAAAGAAAAc1JlZGVtcHRpb24gd2luZG93LCBzbmFwc2hvdHRlZCBhdCBjcmVhdGlvbiBmcm9tIHRoZSBhZG1pbiBkZWZhdWx0LgpgcmVkZWVtX2RlYWRsaW5lID0gZmluYWxpemVkX2F0ICsgaG9yaXpvbl9zZWNzYC4AAAAADGhvcml6b25fc2VjcwAAAAYAAAAAAAAADm91dHN0YW5kaW5nX25vAAAAAAALAAAAw091dGNvbWUgc2hhcmVzIGhlbGQgb3V0c2lkZSB0aGUgcG9vbCAodXNlciBwb3NpdGlvbnMpLCBzdGlsbApyZWRlZW1hYmxlLiBgcmVkZWVtYCBkZWNyZW1lbnRzIHRoZSByZWRlZW1pbmcgaG9sZGVyJ3Mgc2hhcmVzIG9uIGJvdGgKc2lkZXMsIHNvIGEgbG9zaW5nLXNpZGUgcmVkZW1wdGlvbiAocGF5b3V0IDApIHN0aWxsIGNsZWFycyBoZXJlLgAAAAAPb3V0c3RhbmRpbmdfeWVzAAAAAAsAAAFKU2hhcmUvcG9vbCBjb2xsYXRlcmFsIGFscmVhZHkgcGFpZCB0byBob2xkZXJzIGFuZCB0aGUgTFAgKGByZWRlZW1gCnBheW91dHMgKyB0aGUgcG9vbCB2YWx1ZSBvZiBgY2xhaW1fcG9vbF9yZW1haW5kZXJgKTsgdHJhY2tzIHdoYXQgb2YKYHNldHNfbWludGVkYCBoYXMgbGVmdCB0aGUgbWFya2V0LiBMUCBmZWVzIHBhaWQgYWxvbmdzaWRlIHRoZSBwb29sCnJlbWFpbmRlciBhcmUgKipub3QqKiBjb3VudGVkIGhlcmU6IHRoZXkgbmV2ZXIgZW50ZXJlZCBgc2V0c19taW50ZWRgCihpc3N1ZSAjMjc2LCBzZWUgZG9jcy9mb3JtYWwtdmVyaWZpY2F0aW9uLm1kICJTZXR0bGVtZW50IikuAAAAAAAIcGFpZF9vdXQAAAAL",
        "AAAAAAAAAAAAAAAIc2VsbF9jYXQAAAAFAAAAAAAAAAZ0cmFkZXIAAAAAABMAAAAAAAAACW1hcmtldF9pZAAAAAAAAAYAAAAAAAAADW91dGNvbWVfaW5kZXgAAAAAAAAEAAAAAAAAAA5jb2xsYXRlcmFsX291dAAAAAAACwAAAAAAAAANbWF4X3NoYXJlc19pbgAAAAAAAAsAAAABAAAD6QAAAAsAAAAD",
        "AAAABQAAALFTYW1lIHN3ZWVwIGFzIGBGZWVzU3dlcHRgIHBsdXMgdGhlIGFjdHVhbCByZWNpcGllbnQuIE5ldyBldmVudCByYXRoZXIKdGhhbiBuZXcgZmllbGRzIHNvIHRoZSBleGlzdGluZyBgRmVlc1N3ZXB0YCBYRFIgc3RheXMgc3RhYmxlIGZvcgppbmRleGVyczsgYm90aCBhcmUgZW1pdHRlZCBvbiBldmVyeSBzd2VlcC4AAAAAAAAAAAAAC0ZlZXNTd2VwdFRvAAAAAAEAAAANZmVlc19zd2VwdF90bwAAAAAAAAMAAAAAAAAACW1hcmtldF9pZAAAAAAAAAYAAAABAAAAAAAAAAlyZWNpcGllbnQAAAAAAAATAAAAAAAAAAAAAAAGYW1vdW50AAAAAAALAAAAAAAAAAI=",
        "AAAABQAAAHpgZ3Jvd19vcmFjbGVgIHByZS1pbml0aWFsaXNlZCBzbG90cyB1cCB0byBgY2FyZGluYWxpdHlfbmV4dGAgKGlzc3VlCiMzNzQpLiBBcHBsaWVkIGF0IHRoZSBuZXh0IHJpbmcgd3JhcCwgbm90IGltbWVkaWF0ZWx5LgAAAAAAAAAAAAtPcmFjbGVHcm93bgAAAAABAAAADG9yYWNsZV9ncm93bgAAAAIAAAAAAAAACW1hcmtldF9pZAAAAAAAAAYAAAABAAAAAAAAABBjYXJkaW5hbGl0eV9uZXh0AAAABAAAAAAAAAAC",
        "AAAAAgAAADtXaGljaCBzb3VyY2UgYWN0dWFsbHkgcHJvZHVjZWQgYSBgQnJlYWtlclZlcmRpY3RgJ3MgYW5jaG9yLgAAAAAAAAAADEFuY2hvclNvdXJjZQAAAAIAAAAAAAAAAAAAAApMZWRnZXJPcGVuAAAAAAAAAAAAAAAAAARUd2Fw",
        "AAAAAQAAAERBIHByb3Bvc2VkIGFkbWluIGhhbmRvdmVyICgjNjIpLiBBYnNlbnQgd2hlbiBubyB0cmFuc2ZlciBpcyBwZW5kaW5nLgAAAAAAAAAMUGVuZGluZ0FkbWluAAAAAgAAAAAAAAAHYWRkcmVzcwAAAAATAAAAAAAAAApleHBpcmVzX2F0AAAAAAAG",
        "AAAAAAAAAD9TcG90IHByaWNlIG9mIGBvdXRjb21lYCBpbiBicHMgKDAuLj0xMF8wMDApLiBZRVMgKyBOTyB+IDEwXzAwMC4AAAAACWdldF9wcmljZQAAAAAAAAIAAAAAAAAACW1hcmtldF9pZAAAAAAAAAYAAAAAAAAAB291dGNvbWUAAAAH0AAAAAdPdXRjb21lAAAAAAEAAAPpAAAABAAAAAM=",
        "AAAAAAAAAAAAAAAJaXNfY2xvc2VkAAAAAAAAAQAAAAAAAAAJbWFya2V0X2lkAAAAAAAABgAAAAEAAAAB",
        "AAAAAAAAAMhMYXJnZXN0IGFjY2VwdGVkIGBtYXJrZXRfaWRzYCBsZW5ndGggZm9yIGByZWRlZW1fbWFueWAgLwpgY2xhaW1fcG9vbF9yZW1haW5kZXJzYC4gRnJvbnRlbmRzIHNob3VsZCBjaHVuayB3b3JrIGludG8gc3RyaWN0bHkKYXNjZW5kaW5nIGJhdGNoZXMgb2YgYXQgbW9zdCB0aGlzIHNpemUgKHNlZQpgZG9jcy9mcm9udGVuZC1pbnRlZ3JhdGlvbi5tZGApLgAAAAltYXhfYmF0Y2gAAAAAAAAAAAAAAQAAAAQ=",
        "AAAAAAAAAAAAAAAJcXVvdGVfYnV5AAAAAAAAAwAAAAAAAAAJbWFya2V0X2lkAAAAAAAABgAAAAAAAAAHb3V0Y29tZQAAAAfQAAAAB091dGNvbWUAAAAAAAAAAA1jb2xsYXRlcmFsX2luAAAAAAAACwAAAAEAAAPpAAAACwAAAAM=",
        "AAAAAQAAAMJQZXItbWFya2V0IGNpcmN1aXQgYnJlYWtlcnMsIHNuYXBzaG90dGVkIGF0IGNyZWF0aW9uIGZyb20KYERhdGFLZXk6OkRlZmF1bHRCcmVha2VyYC4gMCBkaXNhYmxlcyBlYWNoIGNoZWNrLiBBIG1hcmtldCB3aXRob3V0IGEKYEJyZWFrZXJgIGVudHJ5IChjcmVhdGVkIGJlZm9yZSBicmVha2VycyBleGlzdGVkKSBpcyBuZXZlciBjaGVja2VkLgAAAAAAAAAAAA1CcmVha2VyQ29uZmlnAAAAAAAAAgAAAERNYXhpbXVtIHxwb3N0LXByaWNlIC0gbGVkZ2VyLW9wZW4gcHJpY2V8IGN1bXVsYXRpdmUgbW92ZW1lbnQgaW4gYnBzLgAAAAhiYW5kX2JwcwAAAAQAAABATWF4aW11bSB8cG9zdC1wcmljZSAtIHByZS1wcmljZXwgYSBzaW5nbGUgdHJhZGUgbWF5IG1vdmUgaW4gYnBzLgAAAA5tYXhfaW1wYWN0X2JwcwAAAAAABA==",
        "AAAAAQAAAZlSZXBsYWNlcyBgT3JhY2xlU3RhdGVgIChpc3N1ZSAjMzc0KTogYXQgbW9zdCBvbmUgKm5ldyogb2JzZXJ2YXRpb24gc2xvdApwZXIgYGJ1Y2tldF9zZWNzYCwgc28gYnVzeSB0cmFkaW5nIG5vIGxvbmdlciBlcmFzZXMgaGlzdG9yeSBieSBjeWNsaW5nCnRocm91Z2ggYWxsIGBPUkFDTEVfUklORyA9IDE2YCBzbG90cyBpbiB1bmRlciB0d28gbWludXRlcy4gYE9icyh1NjQsCnUzMilgIHNsb3RzIGFyZSByZXVzZWQ7IGdyb3dpbmcgb3Igc2hyaW5raW5nIGBPUkFDTEVfUklOR2Agb25seSBldmVyCm1lYW50IGdyb3dpbmcgdGhlICpmaXhlZCogcmluZyBiZWZvcmUsIHdoZXJlIFYyJ3MgYGNhcmRpbmFsaXR5YCBpcyBhCnJ1bnRpbWUsIHBlci1tYXJrZXQsIGdyb3dhYmxlIHNpemUgdXAgdG8gYE1BWF9DQVJESU5BTElUWWAuAAAAAAAAAAAAAA1PcmFjbGVTdGF0ZVYyAAAAAAAACAAAAH5TZWNvbmRzIHBlciBidWNrZXQ6IGF0IG1vc3Qgb25lIG5ldyBzbG90IGlzIHdyaXR0ZW4gcGVyIGJ1Y2tldCBwZXIKbWFya2V0LiBTbmFwc2hvdHRlZCBhdCBjcmVhdGlvbiBmcm9tIGBEZWZhdWx0T3JhY2xlQnVja2V0YC4AAAAAAAtidWNrZXRfc2VjcwAAAAAEAAAA0FNsb3RzIGN1cnJlbnRseSBpbiByb3RhdGlvbi4gR3Jvd3MgdG8gYGNhcmRpbmFsaXR5X25leHRgIG9ubHkgd2hlbgpgb2JzX2luZGV4YCB3cmFwcyBiYWNrIHRvIHRoZSBzdGFydCBvZiB0aGUgcmluZyAoVW5pc3dhcCB2MwpzZW1hbnRpY3MpOiBncm93aW5nIG1pZC1yaW5nIHdvdWxkIGJyZWFrIHRoZSBzb3J0ZWQgb3JkZXIKYG9ic2VydmVfYXRgIHJlbGllcyBvbi4AAAALY2FyZGluYWxpdHkAAAAABAAAAERHcm93bi10byBzaXplIHJlcXVlc3RlZCB2aWEgYGdyb3dfb3JhY2xlYCwgYXBwbGllZCBhdCB0aGUgbmV4dCB3cmFwLgAAABBjYXJkaW5hbGl0eV9uZXh0AAAABAAAAAAAAAAObGFzdF9wcmljZV9icHMAAAAAAAQAAAAAAAAAB2xhc3RfdHMAAAAABgAAADVPYnNlcnZhdGlvbnMgd3JpdHRlbiBzbyBmYXIsIGNhcHBlZCBhdCBgY2FyZGluYWxpdHlgLgAAAAAAAAlvYnNfY291bnQAAAAAAAAEAAAAOVJpbmcgc2xvdCBvZiB0aGUgbmV3ZXN0IG9ic2VydmF0aW9uLCBpbiBgMC4uY2FyZGluYWxpdHlgLgAAAAAAAAlvYnNfaW5kZXgAAAAAAAAEAAAAAAAAABBwcmljZV9jdW11bGF0aXZlAAAACw==",
        "AAAAAAAAAAAAAAAKZ2V0X2NvbmZpZwAAAAAAAAAAAAEAAAPpAAAH0AAAAAZDb25maWcAAAAAAAM=",
        "AAAAAAAAAAAAAAAKZ2V0X21hcmtldAAAAAAAAQAAAAAAAAAJbWFya2V0X2lkAAAAAAAABgAAAAEAAAPpAAAH0AAAAAZNYXJrZXQAAAAAAAM=",
        "AAAAAAAAAAAAAAAKcXVvdGVfc2VsbAAAAAAAAwAAAAAAAAAJbWFya2V0X2lkAAAAAAAABgAAAAAAAAAHb3V0Y29tZQAAAAfQAAAAB091dGNvbWUAAAAAAAAAAA5jb2xsYXRlcmFsX291dAAAAAAACwAAAAEAAAPpAAAACwAAAAM=",
        "AAAAAAAAAAAAAAAKcmVkZWVtX2NhdAAAAAAAAgAAAAAAAAAGaG9sZGVyAAAAAAATAAAAAAAAAAltYXJrZXRfaWQAAAAAAAAGAAAAAQAAA+kAAAALAAAAAw==",
        "AAAAAAAAAAAAAAAKc2V0X3BhdXNlZAAAAAAAAQAAAAAAAAAGcGF1c2VkAAAAAAABAAAAAQAAA+kAAAACAAAAAw==",
        "AAAAAAAAAQpBbnlvbmUgY2FuIG1vdmUgYWNjcnVlZCBwcm90b2NvbCBmZWVzIHRvIHRoZSBtYXJrZXQncyBmZWUgcmVjaXBpZW50LgoKU2VuZHMgdG8gdGhlIHJlY2lwaWVudCBzbmFwc2hvdHRlZCBpbiBgRmVlVGVybXNgIGF0IGNyZWF0aW9uLiBNYXJrZXRzCmNyZWF0ZWQgYmVmb3JlIGBGZWVUZXJtc2AgZXhpc3RlZCBoYXZlIG5vbmUgYW5kIGtlZXAgdGhlIGxlZ2FjeQpiZWhhdmlvdXI6IHRoZSBgRGF0YUtleTo6VHJlYXN1cnlgIG9mIHRoZSBtb21lbnQgb2YgdGhlIHN3ZWVwLgAAAAAACnN3ZWVwX2ZlZXMAAAAAAAEAAAAAAAAACW1hcmtldF9pZAAAAAAAAAYAAAABAAAD6QAAAAsAAAAD",
        "AAAAAAAAAH1UcnVlIHdoZW4gYSBgYnV5YCBvZiBgY29sbGF0ZXJhbF9pbmAgd291bGQgYmUgcmVqZWN0ZWQgYnkgdGhlCm1hcmtldCdzIGJyZWFrZXJzIHJpZ2h0IG5vdy4gVGhpbiB3cmFwcGVyIG92ZXIgYGJyZWFrZXJfY2hlY2tgLgAAAAAAAAp3b3VsZF90cmlwAAAAAAADAAAAAAAAAAltYXJrZXRfaWQAAAAAAAAGAAAAAAAAAAdvdXRjb21lAAAAB9AAAAAHT3V0Y29tZQAAAAAAAAAADWNvbGxhdGVyYWxfaW4AAAAAAAALAAAAAQAAA+kAAAABAAAAAw==",
        "AAAABQAAAC5WMSBldmVudDogZGVmYXVsdCBmZWUgZm9yIG5ldyBtYXJrZXRzIGNoYW5nZWQuAAAAAAAAAAAADURlZmF1bHRGZWVTZXQAAAAAAAABAAAAD2RlZmF1bHRfZmVlX3NldAAAAAADAAAAAAAAAAd2ZXJzaW9uAAAAAAQAAAABAAAAAAAAAAtvbGRfZmVlX2JwcwAAAAAEAAAAAAAAAAAAAAALbmV3X2ZlZV9icHMAAAAABAAAAAAAAAAC",
        "AAAABQAAAAAAAAAAAAAADUxwRmVlc0NsYWltZWQAAAAAAAABAAAAD2xwX2ZlZXNfY2xhaW1lZAAAAAADAAAAAAAAAAltYXJrZXRfaWQAAAAAAAAGAAAAAQAAAAAAAAAHY3JlYXRvcgAAAAATAAAAAQAAAAAAAAAGYW1vdW50AAAAAAALAAAAAAAAAAI=",
        "AAAABQAAAAAAAAAAAAAADUxwVHJhbnNmZXJyZWQAAAAAAAABAAAADmxwX3RyYW5zZmVycmVkAAAAAAADAAAAAAAAAAltYXJrZXRfaWQAAAAAAAAGAAAAAQAAAAAAAAAEZnJvbQAAABMAAAAAAAAAAAAAAAJ0bwAAAAAAEwAAAAAAAAAC",
        "AAAABQAAAAAAAAAAAAAADU1hcmtldENyZWF0ZWQAAAAAAAABAAAADm1hcmtldF9jcmVhdGVkAAAAAAAGAAAAAAAAAAltYXJrZXRfaWQAAAAAAAAGAAAAAQAAAAAAAAAHY3JlYXRvcgAAAAATAAAAAAAAAAAAAAAIY2F0ZWdvcnkAAAfQAAAACENhdGVnb3J5AAAAAAAAAAAAAAAKY2xvc2VfdGltZQAAAAAABgAAAAAAAAAAAAAAC3NlZWRfYW1vdW50AAAAAAsAAAAAAAAAAAAAAA9pbml0aWFsX3llc19icHMAAAAABAAAAAAAAAAC",
        "AAAAAQAAAL9TdHJ1Y3R1cmVkIHJlYXNvbiBhIGBicmVha2VyX2NoZWNrYCB3b3VsZCBvciB3b3VsZCBub3QgdHJpcCwgZm9yIGFueQpzaWRlIChpc3N1ZSAjMzczKS4gU2luY2UgYSByZXZlcnQgY2Fubm90IGl0c2VsZiBlbWl0IGFuIGV2ZW50LCB0aGlzIGlzCnRoZSBvYnNlcnZhYmlsaXR5IHBhdGggZm9yICp3aHkqLCBub3QganVzdCB3aGV0aGVyLgAAAAAAAAAADkJyZWFrZXJWZXJkaWN0AAAAAAAHAAAAAAAAAAphbmNob3JfYnBzAAAAAAAEAAAAAAAAAA1hbmNob3Jfc291cmNlAAAAAAAH0AAAAAxBbmNob3JTb3VyY2UAAAD1YGJhbmRfYnBzIC0gfHBvc3RfYnBzIC0gYW5jaG9yX2Jwc3xgOyBuZWdhdGl2ZSBleGFjdGx5IHdoZW4gdGhlIGJhbmQKdHJpcHMuIChgbWF4X2ltcGFjdF9icHNgIGhhcyBubyBzZXBhcmF0ZSBoZWFkcm9vbSBmaWVsZDogYSBzaW5nbGUKdHJhZGUgZWl0aGVyIGRvZXMgb3IgZG9lcyBub3QgY2xlYXIgaXQsIGFuZCB0aGUgYmFuZCBpcyB0aGUKbWFuaXB1bGF0aW9uLXJlc2lzdGFudCBjaGVjayB0aGlzIGlzc3VlIGlzIGFib3V0LikAAAAAAAAMaGVhZHJvb21fYnBzAAAABQAAAAAAAAAIcG9zdF9icHMAAAAEAAAAAAAAAAdwcmVfYnBzAAAAAAQAAAA2VGhlIGVycm9yIHRoZSByZWFsIGNhbGwgd291bGQgZmFpbCB3aXRoLCB3aGVuIGB0cmlwc2AuAAAAAAAGcmVhc29uAAAAAAPoAAAABAAAAAAAAAAFdHJpcHMAAAAAAAAB",
        "AAAAAgAAAL1XaGF0IGBmaW5hbGl6ZV9tYXJrZXRgIGRvZXMgd2l0aCB0aGUgTFAtb3duZWQgcGFydHMgb2YgaXRzIHN3ZWVwICh0aGUKdW5jbGFpbWVkIHBvb2wgcmVtYWluZGVyIGFuZCB1bmNsYWltZWQgTFAgZmVlcykgb25jZSB0aGUgZGVhZGxpbmUgaGFzCnBhc3NlZCB3aXRob3V0IHRoZSBMUCBjbGFpbWluZyB0aGVtIChpc3N1ZSAjMzcyKS4AAAAAAAAAAAAADkxwRXhwaXJ5UG9saWN5AAAAAAACAAAAAAAAACtQYXkgYE1hcmtldDo6Y3JlYXRvcmAgYXQgZmluYWxpemF0aW9uIHRpbWUuAAAAAAVQYXlMcAAAAAAAAAAAAAAyU3dlZXAgdG8gYFN3ZWVwVGVybXM6OnJlc2lkdWFsX3JlY2lwaWVudGAgaW5zdGVhZC4AAAAAAA9Td2VlcFRvUmVzaWR1YWwA",
        "AAAAAAAAAYBQcmUtaW5pdGlhbGlzZXMgcmluZyBzbG90cyBgW2NhcmRpbmFsaXR5X25leHQsIG5ld19uZXh0KWAgc28gbGF0ZXIKdHJhZGVzIG9ubHkgb3ZlcndyaXRlIHRoZW0gaW5zdGVhZCBvZiBwYXlpbmcgYSBuZXctZW50cnkgY29zdAooaXNzdWUgIzM3NCkuIFBlcm1pc3Npb25sZXNzIG90aGVyd2lzZTogYHBheWVyYCBvbmx5IHNpZ25zIGZvciB0aGUKcmVudCBpdHMgb3duIHNsb3RzIGNvc3QgKG5vIHRva2VucyBtb3ZlKS4gR3Jvd3RoIGFwcGxpZXMgYXQgdGhlCm5leHQgcmluZyB3cmFwLCBub3QgaW1tZWRpYXRlbHkgKHNlZSBgT3JhY2xlU3RhdGVWMjo6Y2FyZGluYWxpdHlgKS4KUmV0dXJucyB0aGUgbWFya2V0J3MgYGNhcmRpbmFsaXR5X25leHRgIGFmdGVyIHRoaXMgY2FsbC4AAAALZ3Jvd19vcmFjbGUAAAAAAwAAAAAAAAAFcGF5ZXIAAAAAAAATAAAAAAAAAAltYXJrZXRfaWQAAAAAAAAGAAAAAAAAAAhuZXdfbmV4dAAAAAQAAAABAAAD6QAAAAQAAAAD",
        "AAAAAAAAAAAAAAALbWFya2V0X2tpbmQAAAAAAQAAAAAAAAAJbWFya2V0X2lkAAAAAAAABgAAAAEAAAPpAAAH0AAAAApNYXJrZXRLaW5kAAAAAAAD",
        "AAAAAAAAAopSZWRlZW1zIGBob2xkZXJgJ3MgcG9zaXRpb25zIGFjcm9zcyB1cCB0byBgTUFYX0JBVENIYCBmaW5hbCBtYXJrZXRzCndpdGggb25lIGNvbGxhdGVyYWwgdHJhbnNmZXIuIGBtYXJrZXRfaWRzYCBtdXN0IGJlIHN0cmljdGx5IGFzY2VuZGluZwooYEludmFsaWRBbW91bnRgIG90aGVyd2lzZTsgZW1wdHkgb3Igb3Zlci1jYXAgaXMgYEJhdGNoVG9vTGFyZ2VgKSBzbwp0aGUgZm9vdHByaW50IGlzIGRldGVybWluaXN0aWMgYW5kIGR1cGxpY2F0ZXMgYXJlIGltcG9zc2libGUuCgpNYXJrZXRzIHRoYXQgY2Fubm90IHBheSBkbyBub3QgYWJvcnQgdGhlIGJhdGNoOyB0aGV5IGNvbWUgYmFjayBpbgpgaXRlbXNgIHdpdGggYSBgU2tpcFJlYXNvbmAuIEluIHBhcnRpY3VsYXIgYW4gYXJjaGl2ZWQgYE1hcmtldGAgZW50cnkKaXMgTk9UIGBOb3RGb3VuZGAg4oCUIHRoZSB0cmFuc2FjdGlvbiBmYWlscyBhdCBmb290cHJpbnQgdGltZSBhbmQgdGhlCm1hcmtldCBtdXN0IGJlIHJlc3RvcmVkIGZpcnN0IChzaW11bGF0aW9uIHNob3dzIHRoaXMgYmVmb3JlCnN1Ym1pc3Npb24pLiBgaG9sZGVyLnJlcXVpcmVfYXV0aCgpYCBjb3ZlcnMgdGhlIHdob2xlIGJhdGNoOiB0aGUKc2lnbmVkIHBheWxvYWQgaXMgdGhlIGBtYXJrZXRfaWRzYCB2ZWN0b3IgaXRzZWxmLgAAAAAAC3JlZGVlbV9tYW55AAAAAAIAAAAAAAAABmhvbGRlcgAAAAAAEwAAAAAAAAAKbWFya2V0X2lkcwAAAAAD6gAAAAYAAAABAAAD6QAAB9AAAAALQmF0Y2hSZXN1bHQAAAAAAw==",
        "AAAAAAAAAAAAAAALcmVzb2x2ZV9jYXQAAAAAAgAAAAAAAAAJbWFya2V0X2lkAAAAAAAABgAAAAAAAAANb3V0Y29tZV9pbmRleAAAAAAAAAQAAAABAAAD6QAAAAIAAAAD",
        "AAAAAAAAAO9UaGUgbWFya2V0J3Mgc25hcHNob3R0ZWQgYGZpbmFsaXplX21hcmtldGAgZGVzdGluYXRpb25zIChpc3N1ZQojMzcyKS4gYE5vbmVgIGZvciBhIG1hcmtldCBjcmVhdGVkIGJlZm9yZSB0aGlzIGVudHJ5IGV4aXN0ZWQg4oCUCmBmaW5hbGl6ZV9wcmV2aWV3YC9gZmluYWxpemVfbWFya2V0YCBzdGlsbCB3b3JrIGZvciBpdCwgdGhyb3VnaCB0aGUKbGVnYWN5IGZhbGxiYWNrIGRvY3VtZW50ZWQgb24gYFN3ZWVwVGVybXNgLgAAAAALc3dlZXBfdGVybXMAAAAAAQAAAAAAAAAJbWFya2V0X2lkAAAAAAAABgAAAAEAAAPpAAAD6AAAB9AAAAAKU3dlZXBUZXJtcwAAAAAAAw==",
        "AAAAAAAAAL9UcmFuc2ZlcnMgdGhlIHNpbmdsZSBMUCByb2xlICh0aGUgcmlnaHQgdG8gYGNsYWltX3Bvb2xfcmVtYWluZGVyYCBhbmQKYGNsYWltX2xwX2ZlZXNgKSB0byBgbmV3X2NyZWF0b3JgLiBPbmx5IHVudGlsIHRoZSByZW1haW5kZXIgaGFzIGJlZW4KY2xhaW1lZDsgYWZ0ZXIgdGhhdCB0aGUgcm9sZSBoYXMgbm8gcmVtYWluaW5nIHZhbHVlLgAAAAALdHJhbnNmZXJfbHAAAAAAAgAAAAAAAAAJbWFya2V0X2lkAAAAAAAABgAAAAAAAAALbmV3X2NyZWF0b3IAAAAAEwAAAAEAAAPpAAAAAgAAAAM=",
        "AAAAAAAAAAAAAAALdm9pZF9tYXJrZXQAAAAAAQAAAAAAAAAJbWFya2V0X2lkAAAAAAAABgAAAAEAAAPpAAAAAgAAAAM=",
        "AAAABQAAAAAAAAAAAAAADk1hcmtldFJlc29sdmVkAAAAAAABAAAAD21hcmtldF9yZXNvbHZlZAAAAAACAAAAAAAAAAltYXJrZXRfaWQAAAAAAAAGAAAAAQAAACFOb25lIG1lYW5zIHRoZSBtYXJrZXQgd2FzIHZvaWRlZC4AAAAAAAAHb3V0Y29tZQAAAAPoAAAH0AAAAAdPdXRjb21lAAAAAAAAAAAC",
        "AAAAAQAAAQJQZXItbWFya2V0IGNpcmN1aXQgYnJlYWtlcnMsIHNuYXBzaG90dGVkIGF0IGNyZWF0aW9uIGZyb20KYERhdGFLZXk6OkRlZmF1bHRCcmVha2VyVjJgIChpc3N1ZSAjMzczKS4gU3VwZXJzZWRlcyBgQnJlYWtlckNvbmZpZ2AgZm9yCm1hcmtldHMgdGhhdCBoYXZlIG9uZTsgYGJyZWFrZXJfY29uZmlnX3YyYCBzeW50aGVzaXNlcyBgYW5jaG9yID0KTGVkZ2VyT3BlbmAgZm9yIGEgbWFya2V0IHdpdGggb25seSB0aGUgbGVnYWN5IGBCcmVha2VyQ29uZmlnYC4AAAAAAAAAAAAPQnJlYWtlckNvbmZpZ1YyAAAAAAQAAAAAAAAABmFuY2hvcgAAAAAH0AAAAApCYW5kQW5jaG9yAAAAAAAAAAAACGJhbmRfYnBzAAAABAAAAAAAAAAObWF4X2ltcGFjdF9icHMAAAAAAAQAAADpVW5kZXIgYFR3YXBgLCB0aGUgbWluaW11bSByaW5nIG9ic2VydmF0aW9uIGNvdW50IGJlZm9yZSB0aGUgVFdBUAphbmNob3IgaXMgdHJ1c3RlZDsgYmVsb3cgaXQsIGBMZWRnZXJPcGVuYCBpcyB1c2VkIGluc3RlYWQgKGEgZnJlc2gKbWFya2V0J3Mgb25seSAib2JzZXJ2YXRpb24iIGlzIGl0cyBzZWVkIHByaWNlLCB3aGljaCBpcyBub3QgeWV0IGEKdGltZS13ZWlnaHRlZCBhdmVyYWdlIG9mIGFueXRoaW5nKS4AAAAAAAAMbWluX3R3YXBfb2JzAAAABA==",
        "AAAAAQAAAL9UaGUgY29tcHV0ZWQgZGVzdGluYXRpb24gb2YgZWFjaCBwYXJ0IG9mIGEgYGZpbmFsaXplX21hcmtldGAgc3dlZXAsCndpdGhvdXQgZXhlY3V0aW5nIGl0IChpc3N1ZSAjMzcyKS4gYGZpbmFsaXplX3ByZXZpZXdgIHJldHVybnMgdGhpcyBzbyBhCmtlZXBlciBvciBVSSBjYW4gc2hvdyB3aG8gZ2V0cyB3aGF0IGJlZm9yZSBjYWxsaW5nLgAAAAAAAAAAD0ZpbmFsaXplUHJldmlldwAAAAAHAAAAAAAAAAlscF9hbW91bnQAAAAAAAALAAAAAAAAAAxscF9yZWNpcGllbnQAAAATAAAAAAAAAA1wcm90b2NvbF9mZWVzAAAAAAAACwAAAAAAAAAScHJvdG9jb2xfcmVjaXBpZW50AAAAAAATAAAAAAAAAAhyZXNpZHVhbAAAAAsAAAAAAAAAEnJlc2lkdWFsX3JlY2lwaWVudAAAAAAAEwAAAAAAAAAFc3dlcHQAAAAAAAAL",
        "AAAAAAAAAAAAAAAMYWNjZXB0X2FkbWluAAAAAAAAAAEAAAPpAAAAAgAAAAM=",
        "AAAAAAAAAAAAAAAMZmVlX3NjaGVkdWxlAAAAAQAAAAAAAAAJbWFya2V0X2lkAAAAAAAABgAAAAEAAAPpAAAD6AAAB9AAAAALRmVlU2NoZWR1bGUAAAAAAw==",
        "AAAAAAAAAIxSZXR1cm5zIHplcm8gZm9yIGEgY2xvc2VkIG1hcmtldC4gSGlzdG9yaWNhbCBhbW91bnRzIG11c3QgYmUgcmVjb3ZlcmVkCmZyb20gYFJlZGVlbWVkYCwgYFBvc2l0aW9uVHJhbnNmZXJyZWRgLCBhbmQgYE1hcmtldEZpbmFsaXplZGAgZXZlbnRzLgAAAAxnZXRfcG9zaXRpb24AAAACAAAAAAAAAAltYXJrZXRfaWQAAAAAAAAGAAAAAAAAAAZob2xkZXIAAAAAABMAAAABAAAH0AAAAAhQb3NpdGlvbg==",
        "AAAAAAAAAAAAAAAMbWFya2V0X2NvdW50AAAAAAAAAAEAAAAG",
        "AAAAAAAAAAAAAAAMcXVvdGVfYnV5X2F0AAAABAAAAAAAAAAJbWFya2V0X2lkAAAAAAAABgAAAAAAAAAHb3V0Y29tZQAAAAfQAAAAB091dGNvbWUAAAAAAAAAAA1jb2xsYXRlcmFsX2luAAAAAAAACwAAAAAAAAAMYXRfdGltZXN0YW1wAAAABgAAAAEAAAPpAAAACwAAAAM=",
        "AAAAAAAAAHpPdXRzdGFuZGluZy1zaGFyZSBhY2NvdW50aW5nIGZvciBhIG1hcmtldCAoaXNzdWUgIzE0KS4KYE5vdFN1cHBvcnRlZGAgZm9yIG1hcmtldHMgY3JlYXRlZCBiZWZvcmUgdGhpcyBib29ra2VlcGluZyBleGlzdGVkLgAAAAAADHNldHRsZV9zdGF0ZQAAAAEAAAAAAAAACW1hcmtldF9pZAAAAAAAAAYAAAABAAAD6QAAB9AAAAALU2V0dGxlU3RhdGUAAAAAAw==",
        "AAAAAAAAAMZgdHdhcGAncyBnZW5lcmFsIGZvcm06IHRoZSB0aW1lLXdlaWdodGVkIGF2ZXJhZ2UgWUVTIHByaWNlIGluIGJwcwpiZXR3ZWVuIGBzdGFydGAgYW5kIGBlbmRgIChlYWNoIGNsYW1wZWQgdG8gYGNsb3NlX3RpbWVgKSwgZmxvb3JlZAooaXNzdWUgIzM3NCkuIGB0d2FwKHdpbmRvdylgIGlzIGB0d2FwX2JldHdlZW4obm93IC0gd2luZG93LCBub3cpYC4AAAAAAAx0d2FwX2JldHdlZW4AAAADAAAAAAAAAAltYXJrZXRfaWQAAAAAAAAGAAAAAAAAAAVzdGFydAAAAAAAAAYAAAAAAAAAA2VuZAAAAAAGAAAAAQAAA+kAAAAEAAAAAw==",
        "AAAABQAAAAAAAAAAAAAAD01hcmtldEZpbmFsaXplZAAAAAABAAAAEG1hcmtldF9maW5hbGl6ZWQAAAAEAAAAAAAAAAltYXJrZXRfaWQAAAAAAAAGAAAAAQAAASRFdmVyeXRoaW5nIHN3ZXB0IG91dCBvZiB0aGUgbWFya2V0OiBleHBpcmVkIHVzZXIgY2xhaW1zLCBhbgp1bmNsYWltZWQgTFAgcmVtYWluZGVyLCByb3VuZGluZyBkdXN0IGFuZCBhY2NydWVkIGZlZXMuIEtlcHQKdW5jaGFuZ2VkIGZvciBjb21wYXRpYmlsaXR5OyBgTWFya2V0RmluYWxpemVkU3BsaXRgIChpc3N1ZSAjMzcyKQpyZXBvcnRzIHdoZXJlIGVhY2ggcGFydCBhY3R1YWxseSB3ZW50IOKAlCBpdCBpcyBubyBsb25nZXIgbmVjZXNzYXJpbHkKb25lIHNpbmdsZSB0cmFuc2ZlciB0byB0aGUgdHJlYXN1cnkuAAAABXN3ZXB0AAAAAAAACwAAAAAAAABAVGhlIHBhcnQgb2YgYHN3ZXB0YCB0aGF0IHdhcyByZXNlcnZlZCBmb3Igc2hhcmVzIG5ldmVyIHJlZGVlbWVkLgAAAA51bmNsYWltZWRfdXNlcgAAAAAACwAAAAAAAABDUm91bmRpbmcgbGVmdCBvdmVyIGFmdGVyIHBlci1ob2xkZXIgdm9pZCBmbG9vcnMgd2VyZSBhY2NvdW50ZWQgZm9yLgAAAAAEZHVzdAAAAAsAAAAAAAAAAg==",
        "AAAABQAAAAAAAAAAAAAAD1Bvc2l0aW9uc1B1cmdlZAAAAAABAAAAEHBvc2l0aW9uc19wdXJnZWQAAAACAAAAAAAAAAltYXJrZXRfaWQAAAAAAAAGAAAAAQAAAAAAAAAFY291bnQAAAAAAAAEAAAAAAAAAAI=",
        "AAAABQAAAAAAAAAAAAAAD1Jlc29sdmVyQ2hhbmdlZAAAAAABAAAAEHJlc29sdmVyX2NoYW5nZWQAAAACAAAAAAAAAANvbGQAAAAAEwAAAAAAAAAAAAAAA25ldwAAAAATAAAAAAAAAAI=",
        "AAAABQAAAAAAAAAAAAAAD1RyZWFzdXJ5Q2hhbmdlZAAAAAABAAAAEHRyZWFzdXJ5X2NoYW5nZWQAAAACAAAAAAAAAANvbGQAAAAAEwAAAAAAAAAAAAAAA25ldwAAAAATAAAAAAAAAAI=",
        "AAAAAAAAAQhSdW5zIGF0b21pY2FsbHkgYXQgZGVwbG95IHRpbWUsIHNvIG5vYm9keSBjYW4gZnJvbnQtcnVuIGluaXRpYWxpemF0aW9uLgpgcHJvdG9jb2xfZmVlX3NoYXJlX2Jwc2AgaXMgdGhlIGRlZmF1bHQgcHJvdG9jb2wvTFAgc3BsaXQgZm9yIG5ldwptYXJrZXRzOyAxMF8wMDAga2VlcHMgdGhlIHdob2xlIGZlZSB3aXRoIHRoZSBwcm90b2NvbCAocHJlLXVwZ3JhZGUKYmVoYXZpb3VyKS4gUGFzcyAwIHRvIGdpdmUgYWxsIGZlZXMgdG8gdGhlIG1hcmtldCBjcmVhdG9ycy4AAAANX19jb25zdHJ1Y3RvcgAAAAAAAAYAAAAAAAAABWFkbWluAAAAAAAAEwAAAAAAAAAKY29sbGF0ZXJhbAAAAAAAEwAAAAAAAAAIdHJlYXN1cnkAAAATAAAAAAAAAAhyZXNvbHZlcgAAABMAAAAAAAAAD2RlZmF1bHRfZmVlX2JwcwAAAAAEAAAAAAAAABZwcm90b2NvbF9mZWVfc2hhcmVfYnBzAAAAAAAEAAAAAA==",
        "AAAAAAAAAS1TdHJ1Y3R1cmVkIHByZXZpZXcgb2Ygd2hldGhlciBhIGBCdXlgL2BTZWxsYCB3b3VsZCBiZSByZWplY3RlZCBieQp0aGUgbWFya2V0J3MgYnJlYWtlcnMgcmlnaHQgbm93LCBmb3IgZWl0aGVyIHNpZGUgKGlzc3VlICMzNzMpLgpSZWFkLW9ubHk6IG5ldmVyIHdyaXRlcyBiYW5kIHN0YXRlIChzYW1lIGRpc2NpcGxpbmUgYXMgdGhlIG9sZApgd291bGRfdHJpcGApLCBzbyBhIGRyeSBydW4gZG9lcyBub3QgaXRzZWxmIHNldCB0aGUgYExlZGdlck9wZW5gCnJlZmVyZW5jZSBhIHN1YnNlcXVlbnQgcmVhbCB0cmFkZSB3b3VsZCB1c2UuAAAAAAAADWJyZWFrZXJfY2hlY2sAAAAAAAADAAAAAAAAAAltYXJrZXRfaWQAAAAAAAAGAAAAAAAAAAdvdXRjb21lAAAAB9AAAAAHT3V0Y29tZQAAAAAAAAAABHNpZGUAAAfQAAAACVRyYWRlU2lkZQAAAAAAAAEAAAPpAAAH0AAAAA5CcmVha2VyVmVyZGljdAAAAAAAAw==",
        "AAAAAAAAALpUaGUgY3VycmVudCBsZWRnZXIncyBiYW5kIHJlZmVyZW5jZSwgaWYgYSBiYW5kIGNoZWNrIGhhcyBydW4gdGhpcwpsZWRnZXIuIGBOb25lYCBtZWFucyB0aGUgbmV4dCB0cmFkZSBzZXRzIHRoZSByZWZlcmVuY2UgKHRvIGl0cyBvd24KcHJlLXRyYWRlIHByaWNlLCB3aGljaCBlcXVhbHMgdGhlIGxlZGdlci1vcGVuIHByaWNlKS4AAAAAAA1icmVha2VyX3N0YXRlAAAAAAAAAQAAAAAAAAAJbWFya2V0X2lkAAAAAAAABgAAAAEAAAPpAAAD6AAAB9AAAAAJQmFuZFN0YXRlAAAAAAAAAw==",
        "AAAAAAAAAIhUaGUgY3JlYXRvciAodGhlIExQKSBjbGFpbXMgdGhlaXIgc2hhcmUgb2YgYWNjcnVlZCB0cmFkZSBmZWVzIGF0IGFueQp0aW1lLCBpbmNsdWRpbmcgYmVmb3JlIGZpbmFsaXR5LiBSZXR1cm5zIHRoZSBhbW91bnQgY2xhaW1lZCAoMCB3aGVuAAAADWNsYWltX2xwX2ZlZXMAAAAAAAABAAAAAAAAAAltYXJrZXRfaWQAAAAAAAAGAAAAAQAAA+kAAAALAAAAAw==",
        "AAAAAAAAAMhDcmVhdGVzIGEgbWFya2V0IGFuZCBzZWVkcyB0aGUgcG9vbC4gYGNyZWF0b3JgIGJlY29tZXMgdGhlIHNvbGUgTFAuCmBpbml0aWFsX3llc19icHNgIGluIFsxMDAsIDk5MDBdIHNldHMgdGhlIG9wZW5pbmcgWUVTIHByb2JhYmlsaXR5Owp0aGUgY3JlYXRvciByZWNlaXZlcyB0aGUgbGVmdG92ZXIgc2hhcmVzIG9mIHRoZSBsaWtlbGllciBvdXRjb21lLgAAAA1jcmVhdGVfbWFya2V0AAAAAAAACAAAAAAAAAAHY3JlYXRvcgAAAAATAAAAAAAAAA1xdWVzdGlvbl9oYXNoAAAAAAAD7gAAACAAAAAAAAAAD3Jlc29sdXRpb25faGFzaAAAAAPuAAAAIAAAAAAAAAAIbWV0YV91cmkAAAAQAAAAAAAAAAhjYXRlZ29yeQAAB9AAAAAIQ2F0ZWdvcnkAAAAAAAAACmNsb3NlX3RpbWUAAAAAAAYAAAAAAAAAC3NlZWRfYW1vdW50AAAAAAsAAAAAAAAAD2luaXRpYWxfeWVzX2JwcwAAAAAEAAAAAQAAA+kAAAAGAAAAAw==",
        "AAAAAAAAAEBUaGUgcGVuZGluZyBhZG1pbiBwcm9wb3NhbCwgaW5jbHVkaW5nIGl0cyBleHBpcnksIGlmIG9uZSBleGlzdHMuAAAADXBlbmRpbmdfYWRtaW4AAAAAAAAAAAAAAQAAA+gAAAfQAAAADFBlbmRpbmdBZG1pbg==",
        "AAAAAAAAAJZTdGFydHMgYSB0d28tc3RlcCBoYW5kb3ZlciBvZiB0aGUgYWRtaW4gcm9sZS4gVGhlIG5ldyBhZG1pbiBtdXN0IGNhbGwKYGFjY2VwdF9hZG1pbmAgaXRzZWxmLCBzbyBhIHR5cG8gY2Fubm90IGhhbmQgY29udHJvbCB0byBhbiBhZGRyZXNzCm5vYm9keSBob2xkcy4AAAAAAA1wcm9wb3NlX2FkbWluAAAAAAAAAQAAAAAAAAAJbmV3X2FkbWluAAAAAAAAEwAAAAEAAAPpAAAAAgAAAAM=",
        "AAAAAAAAAAAAAAANcXVvdGVfYnV5X2NhdAAAAAAAAAMAAAAAAAAACW1hcmtldF9pZAAAAAAAAAYAAAAAAAAADW91dGNvbWVfaW5kZXgAAAAAAAAEAAAAAAAAAA1jb2xsYXRlcmFsX2luAAAAAAAACwAAAAEAAAPpAAAACwAAAAM=",
        "AAAABQAAAAAAAAAAAAAAEEFkbWluVHJhbnNmZXJyZWQAAAABAAAAEWFkbWluX3RyYW5zZmVycmVkAAAAAAAAAgAAAAAAAAADb2xkAAAAABMAAAAAAAAAAAAAAANuZXcAAAAAEwAAAAAAAAAC",
        "AAAABQAAAAAAAAAAAAAAEENhdE1hcmtldENyZWF0ZWQAAAABAAAAEmNhdF9tYXJrZXRfY3JlYXRlZAAAAAAABgAAAAAAAAAJbWFya2V0X2lkAAAAAAAABgAAAAEAAAAAAAAAB2NyZWF0b3IAAAAAEwAAAAAAAAAAAAAACGNhdGVnb3J5AAAH0AAAAAhDYXRlZ29yeQAAAAAAAAAAAAAACmNsb3NlX3RpbWUAAAAAAAYAAAAAAAAAAAAAAAtzZWVkX2Ftb3VudAAAAAALAAAAAAAAAAAAAAAJcHJvYnNfYnBzAAAAAAAD6gAAAAQAAAAAAAAAAg==",
        "AAAABQAAAAAAAAAAAAAAEFJlc29sdmVyUHJvcG9zZWQAAAABAAAAEXJlc29sdmVyX3Byb3Bvc2VkAAAAAAAAAQAAAAAAAAAIcmVzb2x2ZXIAAAATAAAAAAAAAAI=",
        "AAAABQAAAAAAAAAAAAAAEFRyZWFzdXJ5UHJvcG9zZWQAAAABAAAAEXRyZWFzdXJ5X3Byb3Bvc2VkAAAAAAAAAQAAAAAAAAAIdHJlYXN1cnkAAAATAAAAAAAAAAI=",
        "AAAAAAAAAHpUaGUgbWFya2V0J3Mgc25hcHNob3R0ZWQgYnJlYWtlcnMgKGBOb25lYCBmb3IgbGVnYWN5IG1hcmtldHMgY3JlYXRlZApiZWZvcmUgYnJlYWtlcnMgZXhpc3RlZCDigJQgdGhvc2UgYXJlIG5ldmVyIGNoZWNrZWQpLgAAAAAADmJyZWFrZXJfY29uZmlnAAAAAAABAAAAAAAAAAltYXJrZXRfaWQAAAAAAAAGAAAAAQAAA+kAAAPoAAAH0AAAAA1CcmVha2VyQ29uZmlnAAAAAAAAAw==",
        "AAAAAAAAAAAAAAAOZ2V0X2NhdF9tYXJrZXQAAAAAAAEAAAAAAAAACW1hcmtldF9pZAAAAAAAAAYAAAABAAAD6QAAB9AAAAAJQ2F0TWFya2V0AAAAAAAAAw==",
        "AAAAAAAAAAAAAAAOZ2V0X3ByaWNlc19jYXQAAAAAAAEAAAAAAAAACW1hcmtldF9pZAAAAAAAAAYAAAABAAAD6QAAA+oAAAAEAAAAAw==",
        "AAAAAAAAAAAAAAAOcmVzb2x2ZV9zY2FsYXIAAAAAAAIAAAAAAAAACW1hcmtldF9pZAAAAAAAAAYAAAAAAAAAD3BheW91dF9sb25nX2JwcwAAAAAEAAAAAQAAA+kAAAACAAAAAw==",
        "AAAABQAAAAAAAAAAAAAAEUNhdE1hcmtldFJlc29sdmVkAAAAAAAAAQAAABNjYXRfbWFya2V0X3Jlc29sdmVkAAAAAAIAAAAAAAAACW1hcmtldF9pZAAAAAAAAAYAAAABAAAAAAAAAA1vdXRjb21lX2luZGV4AAAAAAAD6AAAAAQAAAAAAAAAAg==",
        "AAAAAAAAAAAAAAAPYWNjZXB0X3Jlc29sdmVyAAAAAAAAAAABAAAD6QAAAAIAAAAD",
        "AAAAAAAAAAAAAAAPYWNjZXB0X3RyZWFzdXJ5AAAAAAAAAAABAAAD6QAAAAIAAAAD",
        "AAAAAAAAAAAAAAAPY3VycmVudF9mZWVfYnBzAAAAAAEAAAAAAAAACW1hcmtldF9pZAAAAAAAAAYAAAABAAAD6QAAAAQAAAAD",
        "AAAAAAAAAAAAAAAPZmluYWxpemVfbWFya2V0AAAAAAEAAAAAAAAACW1hcmtldF9pZAAAAAAAAAYAAAABAAAD6QAAAAsAAAAD",
        "AAAAAAAAAIlSZXR1cm5zIHRoZSBtYXJrZXQgYW5kIGl0cyBsaWZlY3ljbGUuIEludGVncmF0b3JzIG11c3QgdXNlIHRoaXMgdmlldwpyYXRoZXIgdGhhbiBgZ2V0X21hcmtldGAgd2hlbiBkZWNpZGluZyB3aGV0aGVyIHBvc2l0aW9ucyBoYXZlIHZhbHVlLgAAAAAAAA9nZXRfbWFya2V0X3ZpZXcAAAAAAQAAAAAAAAAJbWFya2V0X2lkAAAAAAAABgAAAAEAAAPpAAAH0AAAAApNYXJrZXRWaWV3AAAAAAAD",
        "AAAAAAAAAAAAAAAPZ2V0X3NjYWxhcl9tZXRhAAAAAAEAAAAAAAAACW1hcmtldF9pZAAAAAAAAAYAAAABAAAD6QAAB9AAAAAKU2NhbGFyTWV0YQAAAAAAAw==",
        "AAAAAAAAAAAAAAAPbWFya2V0X3Jlc29sdmVyAAAAAAEAAAAAAAAACW1hcmtldF9pZAAAAAAAAAYAAAABAAAD6QAAABMAAAAD",
        "AAAAAAAAAOBUaW1lc3RhbXAgYWZ0ZXIgd2hpY2ggdW5yZWRlZW1lZCBzaGFyZXMgYXJlIGZvcmZlaXQgKHNlZQpgZmluYWxpemVfbWFya2V0YCkuIGBOb25lYCB3aGlsZSB0aGUgbWFya2V0IGlzIHN0aWxsIE9wZW4g4oCUIGl0cwpkZWFkbGluZSBpcyBub3Qga25vd24geWV0IOKAlCBhbmQgZm9yIGxlZ2FjeSBtYXJrZXRzLCB3aGljaCBoYXZlIG5vCmRlYWRsaW5lIGFuZCBjYW5ub3QgYmUgZmluYWxpemVkLgAAAA9yZWRlZW1fZGVhZGxpbmUAAAAAAQAAAAAAAAAJbWFya2V0X2lkAAAAAAAABgAAAAEAAAPoAAAABg==",
        "AAAAAAAAAOZgd291bGRfdHJpcGAncyBjb3VudGVycGFydCBmb3IgYSBgc2VsbGAgb2YgZXhhY3RseSBgY29sbGF0ZXJhbF9vdXRgLgpTZWxsZXJzIOKAlCBpbmNsdWRpbmcgdGhlIHRyZWFzdXJ5J3MgYGFnZW50X3NlbGxfdjJgIGFuZCB0aGUgYWdlbnRzJwpleGl0IGFuZCBhcmJpdHJhZ2UgcGF0aHMg4oCUIHByZXZpb3VzbHkgaGFkIG5vIHdheSB0byBsZWFybiB0aGlzCmFoZWFkIG9mIHRpbWUgKGlzc3VlICMzNzMpLgAAAAAAD3dvdWxkX3RyaXBfc2VsbAAAAAADAAAAAAAAAAltYXJrZXRfaWQAAAAAAAAGAAAAAAAAAAdvdXRjb21lAAAAB9AAAAAHT3V0Y29tZQAAAAAAAAAADmNvbGxhdGVyYWxfb3V0AAAAAAALAAAAAQAAA+kAAAABAAAAAw==",
        "AAAAAAAAATdDb21wdXRlcyB3aGF0IGBmaW5hbGl6ZV9tYXJrZXRgIHdvdWxkIHBheSBhbmQgdG8gd2hvbSwgd2l0aG91dApleGVjdXRpbmcgaXQgKGlzc3VlICMzNzIpLiBGYWlscyB0aGUgc2FtZSB3YXkgYGZpbmFsaXplX21hcmtldGAKd291bGQgZm9yIGEgbWFya2V0IHRoYXQgaXMgbm90IHlldCBlbGlnaWJsZSAoYE5vdEZpbmFsYCwgbGVnYWN5CmBOb3RTdXBwb3J0ZWRgKSwgYnV0IGRvZXMgbm90IGNoZWNrIHRoZSByZWRlbXB0aW9uIGRlYWRsaW5lIOKAlCBhCmNhbGxlciBjYW4gcHJldmlldyB0aGUgZXZlbnR1YWwgc3BsaXQgYmVmb3JlIGl0IG9wZW5zLgAAAAAQZmluYWxpemVfcHJldmlldwAAAAEAAAAAAAAACW1hcmtldF9pZAAAAAAAAAYAAAABAAAD6QAAB9AAAAAPRmluYWxpemVQcmV2aWV3AAAAAAM=",
        "AAAAAAAAAAAAAAAQZ2V0X2NhdF9wb3NpdGlvbgAAAAIAAAAAAAAACW1hcmtldF9pZAAAAAAAAAYAAAAAAAAABmhvbGRlcgAAAAAAEwAAAAEAAAPpAAAH0AAAAAtDYXRQb3NpdGlvbgAAAAAD",
        "AAAAAAAAAL1DdW11bGF0aXZlIGBwcmljZV9icHMgKiBzZWNvbmRzYCBmb3IgWUVTIHNpbmNlIGNyZWF0aW9uLCBleHRyYXBvbGF0ZWQKdG8gbm93OiBgb2JzZXJ2ZShtYXJrZXRfaWQsIDApYC4gUmVhZHktbWFkZSBmb3IgY29uc3VtZXJzIHRoYXQgc3RvcmUKdGhlaXIgb3duIGNoZWNrcG9pbnRzIGFuZCBjb21wdXRlIFRXQVBzIG9mZi1jaGFpbi4AAAAAAAAQcHJpY2VfY3VtdWxhdGl2ZQAAAAEAAAAAAAAACW1hcmtldF9pZAAAAAAAAAYAAAABAAAD6QAAAAsAAAAD",
        "AAAAAAAAAAAAAAAQcHJvcG9zZV9yZXNvbHZlcgAAAAEAAAAAAAAACHJlc29sdmVyAAAAEwAAAAEAAAPpAAAAAgAAAAM=",
        "AAAAAAAAAJtBZmZlY3RzIG1hcmtldHMgY3JlYXRlZCBhZnRlciB0aGUgY2FsbCBhbmQgdGhlIGxlZ2FjeSBmYWxsYmFjayBpbgpgc3dlZXBfZmVlc2AuIE1hcmtldHMgd2l0aCBhIHNuYXBzaG90dGVkIGBGZWVUZXJtc2Aga2VlcCBwYXlpbmcgdGhlaXIKb3JpZ2luYWwgcmVjaXBpZW50LgAAAAAQcHJvcG9zZV90cmVhc3VyeQAAAAEAAAAAAAAACHRyZWFzdXJ5AAAAEwAAAAEAAAPpAAAAAgAAAAM=",
        "AAAABQAAAIxQb3NpdGlvbnMgbW92ZWQgYmV0d2VlbiBob2xkZXJzLiBJbmRleGVycyB0aGF0IHRyYWNrIGJhbGFuY2VzIGZyb20KYFRyYWRlYC9gUmVkZWVtZWRgIG11c3QgYWxzbyBhcHBseSB0aGlzIGV2ZW50IChzZWUgZG9jcy9hcmNoaXRlY3R1cmUubWQpLgAAAAAAAAATUG9zaXRpb25UcmFuc2ZlcnJlZAAAAAABAAAAFHBvc2l0aW9uX3RyYW5zZmVycmVkAAAABQAAAAAAAAAJbWFya2V0X2lkAAAAAAAABgAAAAEAAAAAAAAABGZyb20AAAATAAAAAQAAAAAAAAACdG8AAAAAABMAAAAAAAAAAAAAAAdvdXRjb21lAAAAB9AAAAAHT3V0Y29tZQAAAAAAAAAAAAAAAAZhbW91bnQAAAAAAAsAAAAAAAAAAg==",
        "AAAAAAAAAK9UaGUgbWFya2V0J3MgZWZmZWN0aXZlIFYyIGJyZWFrZXIgY29uZmlnIChpc3N1ZSAjMzczKTogaXRzIG93bgpgQnJlYWtlclYyYCBpZiBzbmFwc2hvdHRlZCwgZWxzZSB0aGUgbGVnYWN5IGBCcmVha2VyQ29uZmlnYApzeW50aGVzaXNlZCB3aXRoIGBhbmNob3IgPSBMZWRnZXJPcGVuYCwgZWxzZSBgTm9uZWAuAAAAABFicmVha2VyX2NvbmZpZ192MgAAAAAAAAEAAAAAAAAACW1hcmtldF9pZAAAAAAAAAYAAAABAAAD6QAAA+gAAAfQAAAAD0JyZWFrZXJDb25maWdWMgAAAAAD",
        "AAAAAAAAAvFQZXJtaXNzaW9ubGVzcyBtYWludGVuYW5jZSBjYWxsIChpc3N1ZSAjMzcxKTogZXh0ZW5kcyBgbWFya2V0X2lkYCdzCm93biBlbnRyaWVzIChgTWFya2V0YCwgYFNldHRsZVN0YXRlYCkgYW5kIGVhY2ggbGlzdGVkIGhvbGRlcidzCmBQb3NpdGlvbmAgKGlmIG9uZSBleGlzdHMpIHRvd2FyZCB0aGUgbWFya2V0J3MgbGlmZWN5Y2xlIFRUTCB0YXJnZXQK4oCUIHRoZSByZWRlbXB0aW9uIGRlYWRsaW5lIG9uY2UgZmluYWwsIHNlZSBgdHRsOjpUdGxDbGFzc2AuIExvYWRpbmcKZWFjaCBlbnRyeSBhbHJlYWR5IGJ1bXBzIGl0IChldmVyeSBgbG9hZF8qYCBpbiB0aGlzIGNvbnRyYWN0IGRvZXMpLApzbyB0aGlzIGNhbGwncyBvbmx5IGRpc3RpbmN0IGpvYiBpcyB0byBkbyB0aGF0IGZvciBob2xkZXJzIHdobyBhcmUKbm90IG90aGVyd2lzZSB0b3VjaGluZyB0aGUgbWFya2V0IHJpZ2h0IG5vdy4KCk5vIGF1dGggaXMgcmVxdWlyZWQ6IGV4dGVuZGluZyBUVEwgb25seSBjb3N0cyB0aGUgY2FsbGVyIHJlbnQsIGFuZApubyBjb2xsYXRlcmFsIG1vdmVzLiBgaG9sZGVyc2AgbWF5IGJlIGVtcHR5IChpdCBzdGlsbCBleHRlbmRzIHRoZQptYXJrZXQncyBvd24gZW50cmllcykuIFJlamVjdHMgbW9yZSB0aGFuIGBNQVhfVFRMX0JBVENIYCBob2xkZXJzOwphIGhvbGRlciB3aXRoIG5vIGBQb3NpdGlvbmAgZW50cnkgY29zdHMgb25seSB0aGUgZXhpc3RlbmNlIGNoZWNrLgpSZXR1cm5zIGhvdyBtYW55IGVudHJpZXMgd2VyZSBleHRlbmRlZC4AAAAAAAARZXh0ZW5kX21hcmtldF90dGwAAAAAAAACAAAAAAAAAAltYXJrZXRfaWQAAAAAAAAGAAAAAAAAAAdob2xkZXJzAAAAA+oAAAATAAAAAQAAA+kAAAAEAAAAAw==",
        "AAAAAAAAADdNb3ZlcyBgYW1vdW50YCBzaGFyZXMgb2YgYG91dGNvbWVgIGZyb20gYGZyb21gIHRvIGB0b2AuAAAAABF0cmFuc2Zlcl9wb3NpdGlvbgAAAAAAAAUAAAAAAAAABGZyb20AAAATAAAAAAAAAAJ0bwAAAAAAEwAAAAAAAAAJbWFya2V0X2lkAAAAAAAABgAAAAAAAAAHb3V0Y29tZQAAAAfQAAAAB091dGNvbWUAAAAAAAAAAAZhbW91bnQAAAAAAAsAAAABAAAD6QAAAAIAAAAD",
        "AAAABQAAAIxQZXItY29tcG9uZW50IGJyZWFrZG93biBvZiBhIGBmaW5hbGl6ZV9tYXJrZXRgIHN3ZWVwIChpc3N1ZSAjMzcyKToKYHByb3RvY29sX2ZlZXMgKyByZXNpZHVhbCArIGxwX2Ftb3VudCA9PSBNYXJrZXRGaW5hbGl6ZWQ6OnN3ZXB0YCwgYWx3YXlzLgAAAAAAAAAUTWFya2V0RmluYWxpemVkU3BsaXQAAAABAAAAFm1hcmtldF9maW5hbGl6ZWRfc3BsaXQAAAAAAAcAAAAAAAAACW1hcmtldF9pZAAAAAAAAAYAAAABAAAARWBNYXJrZXQ6OmZlZXNfYWNjcnVlZGAgYXQgZmluYWxpemF0aW9uLCBwYWlkIHRvIGBwcm90b2NvbF9yZWNpcGllbnRgLgAAAAAAAA1wcm90b2NvbF9mZWVzAAAAAAAACwAAAAAAAAAAAAAAEnByb3RvY29sX3JlY2lwaWVudAAAAAAAEwAAAAAAAABKRXhwaXJlZCB1c2VyIGNsYWltcyBwbHVzIHZvaWQgcm91bmRpbmcgZHVzdCwgcGFpZCB0bwpgcmVzaWR1YWxfcmVjaXBpZW50YC4AAAAAAAhyZXNpZHVhbAAAAAsAAAAAAAAAAAAAABJyZXNpZHVhbF9yZWNpcGllbnQAAAAAABMAAAAAAAAAw1RoZSB1bmNsYWltZWQgTFAgcG9vbCByZW1haW5kZXIgcGx1cyB1bmNsYWltZWQgTFAgZmVlcywgcGFpZCB0bwpgbHBfcmVjaXBpZW50YCAodGhlIGNyZWF0b3IsIG9yIHRoZSByZXNpZHVhbCByZWNpcGllbnQg4oCUIHNlZQpgU3dlZXBUZXJtc2AvYExwRXhwaXJ5UG9saWN5YCwgaW5jbHVkaW5nIHRoZSBuby10cnVzdGxpbmUgZmFsbGJhY2spLgAAAAAJbHBfYW1vdW50AAAAAAAACwAAAAAAAAAAAAAADGxwX3JlY2lwaWVudAAAABMAAAAAAAAAAg==",
        "AAAABQAAAAAAAAAAAAAAFE1hcmtldFJlc29sdmVkU2NhbGFyAAAAAQAAABZtYXJrZXRfcmVzb2x2ZWRfc2NhbGFyAAAAAAACAAAAAAAAAAltYXJrZXRfaWQAAAAAAAAGAAAAAQAAAAAAAAAPcGF5b3V0X2xvbmdfYnBzAAAAAAQAAAAAAAAAAg==",
        "AAAABQAAAAAAAAAAAAAAFFBvb2xSZW1haW5kZXJDbGFpbWVkAAAAAQAAABZwb29sX3JlbWFpbmRlcl9jbGFpbWVkAAAAAAADAAAAAAAAAAltYXJrZXRfaWQAAAAAAAAGAAAAAQAAAAAAAAAHY3JlYXRvcgAAAAATAAAAAQAAADlQb29sIHJlbWFpbmRlciBwbHVzIGFueSBMUCBmZWVzIGRyYWluZWQgaW4gdGhlIHNhbWUgY2FsbC4AAAAAAAAGcGF5b3V0AAAAAAALAAAAAAAAAAI=",
        "AAAAAQAAAAAAAAAAAAAAFVBlbmRpbmdNYXJrZXRSZXNvbHZlcgAAAAAAAAMAAAAAAAAAA2V0YQAAAAAGAAAAAAAAAApleHBpcmVzX2F0AAAAAAAGAAAAAAAAAAxuZXdfcmVzb2x2ZXIAAAAT",
        "AAAABQAAAAAAAAAAAAAAFUFkbWluVHJhbnNmZXJQcm9wb3NlZAAAAAAAAAEAAAAXYWRtaW5fdHJhbnNmZXJfcHJvcG9zZWQAAAAAAQAAAAAAAAAJbmV3X2FkbWluAAAAAAAAEwAAAAAAAAAC",
        "AAAABQAAAAAAAAAAAAAAFU1hcmtldFJlc29sdmVyQ2hhbmdlZAAAAAAAAAEAAAAXbWFya2V0X3Jlc29sdmVyX2NoYW5nZWQAAAAAAwAAAAAAAAAJbWFya2V0X2lkAAAAAAAABgAAAAEAAAAAAAAAA29sZAAAAAATAAAAAAAAAAAAAAADbmV3AAAAABMAAAAAAAAAAg==",
        "AAAAAAAAAOZTZXRzIHRoZSBicmVha2VyIGRlZmF1bHRzIGNvcGllZCBpbnRvIG1hcmtldHMgY3JlYXRlZCBhZnRlciB0aGUgY2FsbC4KYGJhbmRfYnBzIDwgbWF4X2ltcGFjdF9icHNgIChib3RoIG5vbi16ZXJvKSBpcyByZWplY3RlZDogYSBzaW5nbGUKdHJhZGUgdGhhdCBpcyBhbGxvd2VkIGJ5IHRoZSBpbXBhY3QgY2FwIGNvdWxkIHRoZW4gbmV2ZXIgZml0IGluc2lkZQp0aGUgYmFuZCwgbG9ja2luZyB0cmFkaW5nLgAAAAAAE3NldF9kZWZhdWx0X2JyZWFrZXIAAAAAAQAAAAAAAAAHYnJlYWtlcgAAAAfQAAAADUJyZWFrZXJDb25maWcAAAAAAAABAAAD6QAAAAIAAAAD",
        "AAAAAAAAAEhBZmZlY3RzIG1hcmtldHMgY3JlYXRlZCBhZnRlciB0aGUgY2FsbDsgZXhpc3RpbmcgbWFya2V0cyBrZWVwIHRoZWlyIGZlZS4AAAATc2V0X2RlZmF1bHRfZmVlX2JwcwAAAAABAAAAAAAAAAdmZWVfYnBzAAAAAAQAAAABAAAD6QAAAAIAAAAD",
        "AAAABQAAAAAAAAAAAAAAFkFkbWluVHJhbnNmZXJDYW5jZWxsZWQAAAAAAAEAAAAYYWRtaW5fdHJhbnNmZXJfY2FuY2VsbGVkAAAAAAAAAAI=",
        "AAAABQAAAAAAAAAAAAAAFk1hcmtldFJlc29sdmVyUHJvcG9zZWQAAAAAAAEAAAAYbWFya2V0X3Jlc29sdmVyX3Byb3Bvc2VkAAAABAAAAAAAAAAJbWFya2V0X2lkAAAAAAAABgAAAAEAAAAAAAAAA29sZAAAAAATAAAAAAAAAAAAAAADbmV3AAAAABMAAAAAAAAAAAAAAANldGEAAAAABgAAAAAAAAAC",
        "AAAABQAAAEJWMSBldmVudDogcG9vbCByZW1haW5kZXIgY2xhaW1lZCBieSBjcmVhdG9yIGFmdGVyIG1hcmtldCBmaW5hbGl0eS4AAAAAAAAAAAAWUG9vbFJlbWFpbmRlckNsYWltZWRWMQAAAAAAAQAAABlwb29sX3JlbWFpbmRlcl9jbGFpbWVkX3YxAAAAAAAABAAAAAAAAAAHdmVyc2lvbgAAAAAEAAAAAQAAAAAAAAAJbWFya2V0X2lkAAAAAAAABgAAAAEAAAAAAAAAB2NyZWF0b3IAAAAAEwAAAAEAAAAAAAAABnBheW91dAAAAAAACwAAAAAAAAAC",
        "AAAAAAAAAHxDcmVhdG9yICh0aGUgTFApIHdpdGhkcmF3cyB3aGF0ZXZlciB0aGUgcG9vbCBzdGlsbCBob2xkcyBvbmNlIGZpbmFsLApwbHVzIGFueSB1bmNsYWltZWQgTFAgZmVlcy4gUmV0dXJucyB0aGUgdG90YWwgcGFpZCBvdXQuAAAAFGNsYWltX3Bvb2xfcmVtYWluZGVyAAAAAQAAAAAAAAAJbWFya2V0X2lkAAAAAAAABgAAAAEAAAPpAAAACwAAAAM=",
        "AAAAAAAAAAAAAAAUY3JlYXRlX3NjYWxhcl9tYXJrZXQAAAAKAAAAAAAAAAdjcmVhdG9yAAAAABMAAAAAAAAADXF1ZXN0aW9uX2hhc2gAAAAAAAPuAAAAIAAAAAAAAAAPcmVzb2x1dGlvbl9oYXNoAAAAA+4AAAAgAAAAAAAAAAhtZXRhX3VyaQAAABAAAAAAAAAACGNhdGVnb3J5AAAH0AAAAAhDYXRlZ29yeQAAAAAAAAAKY2xvc2VfdGltZQAAAAAABgAAAAAAAAALc2VlZF9hbW91bnQAAAAACwAAAAAAAAAPaW5pdGlhbF95ZXNfYnBzAAAAAAQAAAAAAAAABWxvd2VyAAAAAAAACwAAAAAAAAAFdXBwZXIAAAAAAAALAAAAAQAAA+kAAAAGAAAAAw==",
        "AAAABQAAAAAAAAAAAAAAF1Byb3RvY29sRmVlU2hhcmVDaGFuZ2VkAAAAAAEAAAAacHJvdG9jb2xfZmVlX3NoYXJlX2NoYW5nZWQAAAAAAAIAAAAAAAAAA29sZAAAAAAEAAAAAAAAAAAAAAADbmV3AAAAAAQAAAAAAAAAAg==",
        "AAAAAAAAAAAAAAAVY2FuY2VsX2FkbWluX3RyYW5zZmVyAAAAAAAAAAAAAAEAAAPpAAAAAgAAAAM=",
        "AAAAAAAAAQdDbGFpbXMgdGhlIExQIHBvb2wgcmVtYWluZGVyIGZvciB1cCB0byBgTUFYX0JBVENIYCBtYXJrZXRzIHRoZQpgY3JlYXRvcmAgb3ducywgd2l0aCBvbmUgY29sbGF0ZXJhbCB0cmFuc2Zlci4gU2FtZSBvcmRlcmluZyBhbmQgc2tpcApzZW1hbnRpY3MgYXMgYHJlZGVlbV9tYW55YC4gQSBtYXJrZXQgY2xvc2VkIGJ5IGBmaW5hbGl6ZV9tYXJrZXRgCnJlcG9ydHMgYEFscmVhZHlDbGFpbWVkYCDigJQgdGhlIHN3ZWVwIGFscmVhZHkgdG9vayB0aGUgcmVtYWluZGVyLgAAAAAVY2xhaW1fcG9vbF9yZW1haW5kZXJzAAAAAAAAAgAAAAAAAAAHY3JlYXRvcgAAAAATAAAAAAAAAAptYXJrZXRfaWRzAAAAAAPqAAAABgAAAAEAAAPpAAAH0AAAAAtCYXRjaFJlc3VsdAAAAAAD",
        "AAAAAAAAAPlTZXRzIHRoZSBMUC1leHBpcnkgcG9saWN5IHNuYXBzaG90dGVkIGludG8gbWFya2V0cyBjcmVhdGVkIGFmdGVyIHRoZQpjYWxsIChpc3N1ZSAjMzcyKS4gRXhpc3RpbmcgbWFya2V0cyBrZWVwIHdoaWNoZXZlciBwb2xpY3kgdGhleSB3ZXJlCmNyZWF0ZWQgd2l0aCAob3IgdGhlIGxlZ2FjeSBmYWxsYmFjayBkb2N1bWVudGVkIG9uIGBTd2VlcFRlcm1zYCwgZm9yCm1hcmtldHMgY3JlYXRlZCBiZWZvcmUgdGhpcyBlbnRyeSBleGlzdGVkKS4AAAAAAAAVc2V0X2RlZmF1bHRfbHBfZXhwaXJ5AAAAAAAAAQAAAAAAAAAGcG9saWN5AAAAAAfQAAAADkxwRXhwaXJ5UG9saWN5AAAAAAABAAAD6QAAAAIAAAAD",
        "AAAAAAAAAAAAAAAWYWNjZXB0X21hcmtldF9yZXNvbHZlcgAAAAAAAQAAAAAAAAAJbWFya2V0X2lkAAAAAAAABgAAAAEAAAPpAAAAAgAAAAM=",
        "AAAAAAAAAAAAAAAWY2FuY2VsX21hcmtldF9yZXNvbHZlcgAAAAAAAQAAAAAAAAAJbWFya2V0X2lkAAAAAAAABgAAAAEAAAPpAAAAAgAAAAM=",
        "AAAAAAAAAIVSZW1vdmVzIHZhbHVlbGVzcyBwb3NpdGlvbiBlbnRyaWVzIGZyb20gYSBjbG9zZWQgbWFya2V0LiBUaGlzIGlzCnBlcm1pc3Npb25sZXNzIGFuZCBkb2VzIG5vdCByZWZ1bmQgcmVudDsgaXQgb25seSByZWR1Y2VzIGxpdmUgc3RhdGUuAAAAAAAAFnB1cmdlX2Nsb3NlZF9wb3NpdGlvbnMAAAAAAAIAAAAAAAAACW1hcmtldF9pZAAAAAAAAAYAAAAAAAAAB2hvbGRlcnMAAAAD6gAAABMAAAABAAAD6QAAAAQAAAAD",
        "AAAAAAAAAV5TZXRzIHRoZSBWMiBicmVha2VyIGRlZmF1bHRzIGNvcGllZCBpbnRvIG1hcmtldHMgY3JlYXRlZCBhZnRlciB0aGUKY2FsbCAoaXNzdWUgIzM3Myk6IHNhbWUgYnBzIHZhbGlkYXRpb24gYXMgYHNldF9kZWZhdWx0X2JyZWFrZXJgLApwbHVzIGJvdW5kcyBvbiB0aGUgYW5jaG9yIGl0c2VsZi4gQSBgVHdhcGAgd2luZG93IG11c3QgYmUgYmV0d2Vlbgo2MCBzZWNvbmRzIGFuZCAyNCBob3VycyAobG9uZyBlbm91Z2ggdG8gYmUgYSByZWFsIGF2ZXJhZ2UsIHNob3J0CmVub3VnaCB0byBzdGF5IHJlc3BvbnNpdmUpLCBhbmQgYG1pbl90d2FwX29ic2AgbXVzdCBub3QgZXhjZWVkIHRoZQpyaW5nJ3Mgb3duIGNhcGFjaXR5LgAAAAAAFnNldF9kZWZhdWx0X2JyZWFrZXJfdjIAAAAAAAEAAAAAAAAAB2JyZWFrZXIAAAAH0AAAAA9CcmVha2VyQ29uZmlnVjIAAAAAAQAAA+kAAAACAAAAAw==",
        "AAAAAAAAAAAAAAAXY3JlYXRlX21hcmtldF93aXRoX2ZlZXMAAAAACQAAAAAAAAAHY3JlYXRvcgAAAAATAAAAAAAAAA1xdWVzdGlvbl9oYXNoAAAAAAAD7gAAACAAAAAAAAAAD3Jlc29sdXRpb25faGFzaAAAAAPuAAAAIAAAAAAAAAAIbWV0YV91cmkAAAAQAAAAAAAAAAhjYXRlZ29yeQAAB9AAAAAIQ2F0ZWdvcnkAAAAAAAAACmNsb3NlX3RpbWUAAAAAAAYAAAAAAAAAC3NlZWRfYW1vdW50AAAAAAsAAAAAAAAAD2luaXRpYWxfeWVzX2JwcwAAAAAEAAAAAAAAAAhzY2hlZHVsZQAAB9AAAAALRmVlU2NoZWR1bGUAAAAAAQAAA+kAAAAGAAAAAw==",
        "AAAAAAAAAAAAAAAXcHJvcG9zZV9tYXJrZXRfcmVzb2x2ZXIAAAAAAgAAAAAAAAAJbWFya2V0X2lkAAAAAAAABgAAAAAAAAAMbmV3X3Jlc29sdmVyAAAAEwAAAAEAAAPpAAAAAgAAAAM=",
        "AAAAAAAAAAAAAAAYY2xhaW1fcG9vbF9yZW1haW5kZXJfY2F0AAAAAQAAAAAAAAAJbWFya2V0X2lkAAAAAAAABgAAAAEAAAPpAAAACwAAAAM=",
        "AAAAAAAAAAAAAAAYc2V0X2RlZmF1bHRfZmVlX3NjaGVkdWxlAAAAAQAAAAAAAAAIc2NoZWR1bGUAAAfQAAAAC0ZlZVNjaGVkdWxlAAAAAAEAAAPpAAAAAgAAAAM=",
        "AAAAAAAAAAAAAAAYc25hcHNob3RfbGVnYWN5X3Jlc29sdmVyAAAAAQAAAAAAAAAJbWFya2V0X2lkAAAAAAAABgAAAAEAAAPpAAAAEwAAAAM=",
        "AAAAAAAAAAAAAAAZY3JlYXRlX2NhdGVnb3JpY2FsX21hcmtldAAAAAAAAAgAAAAAAAAAB2NyZWF0b3IAAAAAEwAAAAAAAAANcXVlc3Rpb25faGFzaAAAAAAAA+4AAAAgAAAAAAAAAA9yZXNvbHV0aW9uX2hhc2gAAAAD7gAAACAAAAAAAAAACG1ldGFfdXJpAAAAEAAAAAAAAAAIY2F0ZWdvcnkAAAfQAAAACENhdGVnb3J5AAAAAAAAAApjbG9zZV90aW1lAAAAAAAGAAAAAAAAAAtzZWVkX2Ftb3VudAAAAAALAAAAAAAAAAlwcm9ic19icHMAAAAAAAPqAAAABAAAAAEAAAPpAAAABgAAAAM=",
        "AAAAAAAAAQVTZXRzIHRoZSBgT3JhY2xlU3RhdGVWMjo6YnVja2V0X3NlY3NgIHNuYXBzaG90dGVkIGludG8gbWFya2V0cwpjcmVhdGVkIGFmdGVyIHRoZSBjYWxsIChpc3N1ZSAjMzc0KS4gTXVzdCBiZSB3aXRoaW4gWzUsIDM2MDBdCnNlY29uZHM6IGxvbmcgZW5vdWdoIHRoYXQgYnVzeSB0cmFkaW5nIGNhbm5vdCBjeWNsZSB0aHJvdWdoIHRoZQp3aG9sZSByaW5nIGluIG1pbnV0ZXMsIHNob3J0IGVub3VnaCB0byBzdGF5IGEgbWVhbmluZ2Z1bCByZWNlbnQKaGlzdG9yeS4AAAAAAAAZc2V0X2RlZmF1bHRfb3JhY2xlX2J1Y2tldAAAAAAAAAEAAAAAAAAABHNlY3MAAAAEAAAAAQAAA+kAAAACAAAAAw==",
        "AAAAAAAAAI5BZmZlY3RzIG1hcmtldHMgY3JlYXRlZCBhZnRlciB0aGUgY2FsbDsgZXhpc3RpbmcgbWFya2V0cyBrZWVwIHRoZQpob3Jpem9uIHNuYXBzaG90dGVkIGF0IHRoZWlyIGNyZWF0aW9uLiBNdXN0IGJlIHdpdGhpbgpbMTgwIGRheXMsIDE4MjUgZGF5c10uAAAAAAAac2V0X2RlZmF1bHRfcmVkZWVtX2hvcml6b24AAAAAAAEAAAAAAAAABHNlY3MAAAAGAAAAAQAAA+kAAAACAAAAAw==",
        "AAAAAAAAAGVBZmZlY3RzIG1hcmtldHMgY3JlYXRlZCBhZnRlciB0aGUgY2FsbDsgZXhpc3RpbmcgbWFya2V0cyBrZWVwIHRoZQpzcGxpdCB0aGV5IHNuYXBzaG90dGVkIGF0IGNyZWF0aW9uLgAAAAAAABpzZXRfcHJvdG9jb2xfZmVlX3NoYXJlX2JwcwAAAAAAAQAAAAAAAAAJc2hhcmVfYnBzAAAAAAAABAAAAAEAAAPpAAAAAgAAAAM=",
        "AAAAAQAAANZPbmUgbGVnIG9mIGFuIGF0b21pYyBtdWx0aS1sZWcgdHJhZGUgYnVuZGxlLgoKRHVwbGljYXRlIGAobWFya2V0X2lkLCBvdXRjb21lLCBraW5kKWAgdHJpcGxlcyBhcmUgcmVqZWN0ZWQgd2l0aApgRXJyb3I6OkR1cGxpY2F0ZUxlZ2AgdG8gcHJldmVudCBjaXJjdW12ZW50aW5nIGBtYXhfbWFya2V0YCBjYXBzIGFuZAp0byBrZWVwIHRoZSBhdXRoIHRyZWUgdW5hbWJpZ3VvdXMuAAAAAAAAAAAAA0xlZwAAAAAGAAAAPENvbGxhdGVyYWwgaW4gKEJ1eUV4YWN0SW4pIG9yIGNvbGxhdGVyYWwgb3V0IChTZWxsRXhhY3RPdXQpLgAAAAZhbW91bnQAAAAAAAsAAAA8TWluIHNoYXJlcyBvdXQgKEJ1eUV4YWN0SW4pIG9yIG1heCBzaGFyZXMgaW4gKFNlbGxFeGFjdE91dCkuAAAABWJvdW5kAAAAAAAACwAAAAAAAAAEa2luZAAAB9AAAAAHTGVnS2luZAAAAAAjU2xpcHBhZ2UgY2VpbGluZzsgMCBtZWFucyBubyBsaW1pdC4AAAAAD2xpbWl0X3ByaWNlX2JwcwAAAAAEAAAAAAAAAAltYXJrZXRfaWQAAAAAAAAGAAAAAAAAAAdvdXRjb21lAAAAB9AAAAAHT3V0Y29tZQA=",
        "AAAAAgAAAD5EaXJlY3Rpb24gb2YgYSBzaW5nbGUgbGVnIGluIGFuIGF0b21pYyBtdWx0aS1sZWcgdHJhZGUgYnVuZGxlLgAAAAAAAAAAAAdMZWdLaW5kAAAAAAIAAAAAAAAAQ1NwZW5kIGV4YWN0bHkgYGFtb3VudGAgY29sbGF0ZXJhbCwgcmVjZWl2ZSBhdCBsZWFzdCBgYm91bmRgIHNoYXJlcy4AAAAACkJ1eUV4YWN0SW4AAAAAAAAAAABCUmVjZWl2ZSBleGFjdGx5IGBhbW91bnRgIGNvbGxhdGVyYWwsIHNwZW5kIGF0IG1vc3QgYGJvdW5kYCBzaGFyZXMuAAAAAAAMU2VsbEV4YWN0T3V0",
        "AAAAAgAAAAAAAAAAAAAAB091dGNvbWUAAAAAAgAAAAAAAAAAAAAAA1llcwAAAAAAAAAAAAAAAAJObwAA",
        "AAAAAgAAAAAAAAAAAAAACENhdGVnb3J5AAAABgAAAAAAAAAAAAAABkNyeXB0bwAAAAAAAAAAAAAAAAAFTWFjcm8AAAAAAAAAAAAAAAAAAAtHZW9wb2xpdGljcwAAAAAAAAAAAAAAAAZTcG9ydHMAAAAAAAAAAAAAAAAAB0N1bHR1cmUAAAAAAAAAAAAAAAAFT3RoZXIAAAA=",
        "AAAAAQAAAEFQZXItbGVnIHJlc3VsdCByZXR1cm5lZCBieSBgZXhlY3V0ZV9sZWdzYCAvIGBhZ2VudF9leGVjdXRlX2xlZ3NgLgAAAAAAAAAAAAAJTGVnUmVzdWx0AAAAAAAAAwAAAElOZXQgY29sbGF0ZXJhbCBmbG93IGZvciB0aGlzIGxlZyAocG9zaXRpdmUgPSByZWNlaXZlZCwgbmVnYXRpdmUgPSBzcGVudCkuAAAAAAAACmNvbGxhdGVyYWwAAAAAAAsAAAAAAAAACW1hcmtldF9pZAAAAAAAAAYAAAAAAAAABnNoYXJlcwAAAAAACw==",
        "AAAAAQAAAAAAAAAAAAAACVByaWNlRGF0YQAAAAAAAAIAAAAAAAAABXByaWNlAAAAAAAACwAAAAAAAAAJdGltZXN0YW1wAAAAAAAABg==",
        "AAAAAgAAABdXaG8gcnVsZXMgb24gYSBkaXNwdXRlLgAAAAAAAAAACkVzY2FsYXRpb24AAAAAAAIAAAAAAAAALVRoZSByZXNvbHZlciBhZG1pbiwgdGhyb3VnaCBgc2V0dGxlX2Rpc3B1dGVgLgAAAAAAAAhHdWFyZGlhbgAAAAEAAABfYGtgIG9mIHRoZXNlIG1lbWJlcnMsIHRocm91Z2ggYGVzY2FsYXRpb25fYXR0ZXN0YC4gTXVzdCBiZSBkaXNqb2ludApmcm9tIHRoZSBwcm9wb3Npbmcgc2lnbmVycy4AAAAACUNvbW1pdHRlZQAAAAAAAAIAAAPqAAAAEwAAAAQ=",
        "AAAAAQAAAAAAAAAAAAAAClNjYWxhck1ldGEAAAAAAAIAAAAAAAAABWxvd2VyAAAAAAAACwAAAAAAAAAFdXBwZXIAAAAAAAAL",
        "AAAAAgAAAAAAAAAAAAAAC09yYWNsZUFzc2V0AAAAAAIAAAABAAAAAAAAAAdTdGVsbGFyAAAAAAEAAAATAAAAAQAAAAAAAAAFT3RoZXIAAAAAAAABAAAAEQ==",
        "AAAAAQAAAAAAAAAAAAAAC1ByaWNlQ29uZmlnAAAAAAUAAAAAAAAABWFzc2V0AAAAAAAH0AAAAAtPcmFjbGVBc3NldAAAAAAAAAAACWRpcmVjdGlvbgAAAAAAB9AAAAAOUHJpY2VEaXJlY3Rpb24AAAAAAAAAAAANbWF4X3N0YWxlbmVzcwAAAAAAAAYAAAAAAAAACXJlZmxlY3RvcgAAAAAAABMAAAAAAAAACXRocmVzaG9sZAAAAAAAAAs=",
        "AAAAAQAAAAAAAAAAAAAAC1dlaWdodGVkS2V5AAAAAAIAAACCUmF3IEVkMjU1MTkgcHVibGljIGtleS4gRm9yIGEgYEcuLi5gIGFjY291bnQgYWRkcmVzcyB0aGlzIGlzCmBTdHJLZXkuZGVjb2RlRWQyNTUxOVB1YmxpY0tleShhZGRyZXNzKWA7IGBDLi4uYCBhZGRyZXNzZXMgaGF2ZSBub25lLgAAAAAABnB1YmtleQAAAAAD7gAAACAAAAAAAAAABndlaWdodAAAAAAABA==",
        "AAAAAQAAAEtCaW5kcyBhIG1hcmtldCB0byBhIHJldXNhYmxlIGNvbW1pdHRlZSByZWdpc3RyeSBzdWJqZWN0IHRvIHJvdGF0aW9uIGJvdW5kcy4AAAAAAAAAAAxDb21taXR0ZWVSZWYAAAAEAAAAAAAAAAxjb21taXR0ZWVfaWQAAAAGAAAAAAAAAA5kaXNwdXRlX3dpbmRvdwAAAAAABgAAAAAAAAASbWF4X3JvdGF0aW9uX2RlbHRhAAAAAAAEAAAAAAAAAAltaW5fZXBvY2gAAAAAAAAE",
        "AAAAAQAAAEVEdWFsLXBhdGggcmVzb2x1dGlvbiBtb2RlOiBwcmljZSBmZWVkIGZpcnN0LCBmYWxsaW5nIGJhY2sgdG8gc2lnbmVycy4AAAAAAAAAAAAADEh5YnJpZENvbmZpZwAAAAMAAAAAAAAACGZhbGxiYWNrAAAH0AAAAAxTaWduZXJDb25maWcAAAAAAAAADmZhbGxiYWNrX2FmdGVyAAAAAAAGAAAAAAAAAAVwcmljZQAAAAAAB9AAAAALUHJpY2VDb25maWcA",
        "AAAAAgAAAAAAAAAAAAAADE1hcmtldFN0YXR1cwAAAAQAAAAAAAAAQlRyYWRpbmcgYWxsb3dlZCB1bnRpbCBgY2xvc2VfdGltZWAsIHRoZW4gd2FpdGluZyBmb3IgdGhlIHJlc29sdmVyLgAAAAAABE9wZW4AAAABAAAAIUZpbmFsLiBXaW5uaW5nIHNoYXJlcyByZWRlZW0gMToxLgAAAAAAAAhSZXNvbHZlZAAAAAEAAAfQAAAAB091dGNvbWUAAAAAAAAAACtJbnZhbGlkIG1hcmtldC4gRXZlcnkgc2hhcmUgcmVkZWVtcyBhdCAwLjUuAAAAAARWb2lkAAAAAQAAAAAAAAAOUmVzb2x2ZWRTY2FsYXIAAAAAAAEAAAAE",
        "AAAAAQAAAAAAAAAAAAAADFNpZ25lckNvbmZpZwAAAAMAAAAAAAAADmRpc3B1dGVfd2luZG93AAAAAAAGAAAAAAAAAAdzaWduZXJzAAAAA+oAAAATAAAAAAAAAAl0aHJlc2hvbGQAAAAAAAAE",
        "AAAAAQAAASNFeHRlbmRlZCBoeWJyaWQgbW9kZTogcHJpY2UgZmVlZCBmaXJzdCwgZmFsbGluZyBiYWNrIHRvIGFueSBhdHRlc3RlZAphdXRob3JpdHkgYWZ0ZXIgYGZhbGxiYWNrX2FmdGVyYCBzZWNvbmRzIHBhc3QgYGNsb3NlX3RpbWVgLgoKQSBzZXBhcmF0ZSBzdHJ1Y3QgKG5vdCBhbiBpbi1wbGFjZSB1cGRhdGUgdG8gYEh5YnJpZENvbmZpZ2ApIGJlY2F1c2UKYEh5YnJpZENvbmZpZ2AgaXMgY29uc2Vuc3VzLWNyaXRpY2FsIOKAlCBleGlzdGluZyBjb21taXRtZW50IGhhc2hlcyBtdXN0CmNvbnRpbnVlIHRvIHZlcmlmeS4AAAAAAAAAAA5IeWJyaWRDb25maWdWMgAAAAAAAwAAAAAAAAAIZmFsbGJhY2sAAAfQAAAAEUZhbGxiYWNrQXV0aG9yaXR5AAAAAAAAAAAAAA5mYWxsYmFja19hZnRlcgAAAAAABgAAAAAAAAAFcHJpY2UAAAAAAAfQAAAAC1ByaWNlQ29uZmlnAA==",
        "AAAAAgAAAAAAAAAAAAAADlByaWNlRGlyZWN0aW9uAAAAAAAEAAAAAAAAAAAAAAAFQWJvdmUAAAAAAAAAAAAAAAAAAAlBdE9yQWJvdmUAAAAAAAAAAAAAAAAAAAVCZWxvdwAAAAAAAAAAAAAAAAAACUF0T3JCZWxvdwAAAA==",
        "AAAAAgAAARNUaGUgZnVsbCByZXNvbHV0aW9uIHJ1bGUgYSBtYXJrZXQncyBgcmVzb2x1dGlvbl9oYXNoYCBjb21taXRzIHRvLiBIYXNoaW5nCnRoaXMgKHJhdGhlciB0aGFuIHRoZSBiYXJlIGBQcmljZUNvbmZpZ2AvYFNpZ25lckNvbmZpZ2ApIGtlZXBzIHRoZSB0d28KbW9kZXMgaW4gZGlzam9pbnQgaGFzaCBzcGFjZXMgZXZlbiBpZiB0aGVpciBmaWVsZCBlbmNvZGluZ3MgY291bGQKb3RoZXJ3aXNlIGNvbGxpZGUuIFNlZSBgZG9jcy9hZHIvMDAwMS1yZXNvbHV0aW9uLWNvbW1pdG1lbnQubWRgLgAAAAAAAAAADlJlc29sdXRpb25TcGVjAAAAAAAJAAAAAQAAAAAAAAAFUHJpY2UAAAAAAAABAAAH0AAAAAtQcmljZUNvbmZpZwAAAAABAAAAAAAAAAdTaWduZXJzAAAAAAEAAAfQAAAADFNpZ25lckNvbmZpZwAAAAEAAAAAAAAADFdlaWdodGVkS2V5cwAAAAEAAAfQAAAAEVdlaWdodGVkS2V5Q29uZmlnAAAAAAAAAQAAAAAAAAARU2lnbmVyc0Rpc3B1dGFibGUAAAAAAAABAAAH0AAAABZEaXNwdXRhYmxlU2lnbmVyQ29uZmlnAAAAAAABAAAAAAAAAAlDb21taXR0ZWUAAAAAAAABAAAH0AAAAAxDb21taXR0ZWVSZWYAAAABAAAAAAAAAAZIeWJyaWQAAAAAAAEAAAfQAAAADEh5YnJpZENvbmZpZwAAAAEAAACDRXh0ZW5kZWQgaHlicmlkIHdpdGggcmljaGVyIGZhbGxiYWNrIGF1dGhvcml0eSAoaXNzdWUgIzMxNCkuCkFwcGVuZGVkIGxhc3QgdG8gcHJlc2VydmUgZGlzY3JpbWluYW50IHBvc2l0aW9ucyBvZiBleGlzdGluZyB2YXJpYW50cy4AAAAACEh5YnJpZFYyAAAAAQAAB9AAAAAOSHlicmlkQ29uZmlnVjIAAAAAAAEAAAAAAAAAEkNhdGVnb3JpY2FsU2lnbmVycwAAAAAAAQAAB9AAAAAPQ2F0U2lnbmVyQ29uZmlnAAAAAAEAAAAAAAAABlNjYWxhcgAAAAAAAQAAB9AAAAARU2NhbGFyUHJpY2VDb25maWcAAAA=",
        "AAAAAQAAAAAAAAAAAAAAD0NhdFNpZ25lckNvbmZpZwAAAAAEAAAAAAAAAA5kaXNwdXRlX3dpbmRvdwAAAAAABgAAAAAAAAANb3V0Y29tZV9jb3VudAAAAAAAAAQAAAAAAAAAB3NpZ25lcnMAAAAD6gAAABMAAAAAAAAACXRocmVzaG9sZAAAAAAAAAQ=",
        "AAAAAQAAAOBWZXJzaW9uZWQgY29tbWl0bWVudCBlbnZlbG9wZS4gVW5saWtlIGEgYmFyZSBbYFJlc29sdXRpb25TcGVjYF0gaXQgYmluZHMgdGhlCm5ldHdvcmsgYW5kIHRoZSBtYXJrZXQtY29yZSBpbnN0YW5jZSwgYW5kIGNhcnJpZXMgYSBjcmVhdG9yLWNob3NlbiBgc2FsdGAKdGhhdCBtYWtlcyBhIHByZS1yZXZlYWwgYnJ1dGUtZm9yY2Ugb2YgdGhlIChsb3ctZW50cm9weSkgcnVsZSBpbmZlYXNpYmxlLgAAAAAAAAAQUmVzb2x1dGlvblNwZWNWMgAAAAUAAAAAAAAAC21hcmtldF9jb3JlAAAAABMAAAA/YHNoYTI1NihuZXR3b3JrIHBhc3NwaHJhc2UpYCwgaS5lLiBgZW52LmxlZGdlcigpLm5ldHdvcmtfaWQoKWAuAAAAAApuZXR3b3JrX2lkAAAAAAPuAAAAIAAAAAAAAAAEcnVsZQAAB9AAAAAOUmVzb2x1dGlvblNwZWMAAAAAAAAAAAAEc2FsdAAAA+4AAAAgAAAAAAAAAAd2ZXJzaW9uAAAAAAQ=",
        "AAAAAQAAAbxWMyBjb21taXRtZW50IGVudmVsb3BlLgoKQ29tbWl0bWVudCBkb21haW46IGBzaGEyNTYoIm9yYWNsZWRlc2s6cmVzb2x1dGlvbi1zcGVjLXYzIiB8fCBYRFIoUmVzb2x1dGlvblNwZWNWMykpYC4KVGhlIGRvbWFpbiBwcmVmaXggZGlmZmVycyBmcm9tIFYyIChgIm9yYWNsZWRlc2s6cmVzb2x1dGlvbi1zcGVjImApIHNvIGEgVjMKcHJlaW1hZ2Ugd2l0aCBgaW52YWxpZF90aHJlc2hvbGQgPSAwYCBjYW5ub3QgY29sbGlkZSB3aXRoIHRoZSBjb3JyZXNwb25kaW5nIFYyIGhhc2guCgpGaWVsZHMgYHZlcnNpb25gLCBgbmV0d29ya19pZGAsIGBtYXJrZXRfY29yZWAsIGBzYWx0YCBhbmQgYHJ1bGVgIGNhcnJ5CmlkZW50aWNhbCBzZW1hbnRpY3MgdG8gW2BSZXNvbHV0aW9uU3BlY1YyYF0uICBUaGUgYWRkaXRpb25zIGFyZSB0aGUgdHdvCkludmFsaWQtcG9saWN5IGZpZWxkcyBiZWxvdy4AAAAAAAAAEFJlc29sdXRpb25TcGVjVjMAAAAHAAAA/09ubHkgbWVhbmluZ2Z1bCB3aGVuIGBpbnZhbGlkX3RocmVzaG9sZCA+IDBgOyBtdXN0IGJlIGBmYWxzZWAgb3RoZXJ3aXNlLgpXaGVuIGBmYWxzZWAsIGFuIEludmFsaWQgcXVvcnVtIGNhbiBuZXZlciBkaXNwbGFjZSBhIHBlbmRpbmcgWWVzL05vCnByb3Bvc2FsLiAgV2hlbiBgdHJ1ZWAsIGF0IG1vc3Qgb25lIGRpc3BsYWNlbWVudCBpcyBwZXJtaXR0ZWQgcGVyIG1hcmtldAoodHJhY2tlZCBieSBgRGF0YUtleTo6SW52YWxpZERpc3BsYWNlZGApLgAAAAAaaW52YWxpZF9hbGxvd19kaXNwbGFjZW1lbnQAAAAAAAEAAAIaTWluaW11bSBJbnZhbGlkLWF0dGVzdGF0aW9uIGNvdW50IChhZGRyZXNzIGNvdW50LCBjb21taXR0ZWUgbWVtYmVycywgb3IKd2VpZ2h0IHRocmVzaG9sZCkgZm9yIGFuIEludmFsaWQgcXVvcnVtLiAgYDBgIG1lYW5zIG5vIEludmFsaWQgcG9saWN5OgpsZWdhY3kgVjIgc2VtYW50aWNzLCB3aGVyZSBJbnZhbGlkIHVzZXMgdGhlIFllcy9ObyB0aHJlc2hvbGQgYW5kCmRpc3BsYWNlbWVudCBpcyB1bnJlc3RyaWN0ZWQuICBBIHJlYWwgcG9saWN5IHRocmVzaG9sZCBpcyBhbHdheXMgYXQgbGVhc3QKMSwgc28gYDBgIGlzIGFuIHVuYW1iaWd1b3VzIHNlbnRpbmVsLgoKV2hlbiBub24temVybyBpdCBtdXN0IGJlIHN0cmljdGx5IGdyZWF0ZXIgdGhhbiB0aGUgWWVzL05vIHRocmVzaG9sZCBvZgpgcnVsZWAgYW5kIGF0IG1vc3QgdGhlIG1lbWJlciBjb3VudCAoZW5mb3JjZWQgYnkgYHZhbGlkYXRlX2ludmFsaWRfcG9saWN5YCkuClByaWNlIC8gV2VpZ2h0ZWRLZXlzIHJ1bGVzIHJlamVjdCBhIG5vbi16ZXJvIHZhbHVlIChgSW52YWxpZENvbmZpZ2ApLgAAAAAAEWludmFsaWRfdGhyZXNob2xkAAAAAAAABAAAAAAAAAALbWFya2V0X2NvcmUAAAAAEwAAAD9gc2hhMjU2KG5ldHdvcmsgcGFzc3BocmFzZSlgLCBpLmUuIGBlbnYubGVkZ2VyKCkubmV0d29ya19pZCgpYC4AAAAACm5ldHdvcmtfaWQAAAAAA+4AAAAgAAAAAAAAAARydWxlAAAH0AAAAA5SZXNvbHV0aW9uU3BlYwAAAAAAAAAAAARzYWx0AAAD7gAAACAAAAA2TXVzdCBiZSAzOyBgcmVnaXN0ZXJfc3BlY192M2AgcmVqZWN0cyBhbnkgb3RoZXIgdmFsdWUuAAAAAAAHdmVyc2lvbgAAAAAE",
        "AAAAAgAAAQ5SaWNoZXIgZmFsbGJhY2sgYXV0aG9yaXR5IGZvciBgSHlicmlkVjJgOiBhbnkgYXR0ZXN0ZWQgcmVzb2x1dGlvbiBtb2RlCnRoYXQgY2FuIHByb2R1Y2UgYSBxdW9ydW0sIG5vdCBqdXN0IGJhcmUgc2lnbmVycy4KClZhcmlhbnRzIGFyZSBpbnRlbnRpb25hbGx5IGFkZGl0aXZlIGFuZCBhcHBlbmRlZCBhZnRlciBgU2lnbmVyc2Agc28gdGhhdApleGlzdGluZyBkaXNjcmltaW5hbnQgcG9zaXRpb25zIGFyZSBzdGFibGUgKFNvcm9iYW4gZW5jb2RlcyBhcyBwb3NpdGlvbmFsKS4AAAAAAAAAAAARRmFsbGJhY2tBdXRob3JpdHkAAAAAAAADAAAAAQAAAClBIHNpbXBsZSB0aHJlc2hvbGQgb2Ygd2VsbC1rbm93biBzaWduZXJzLgAAAAAAAAdTaWduZXJzAAAAAAEAAAfQAAAADFNpZ25lckNvbmZpZwAAAAEAAAAyQSBjb21taXR0ZWUgcmVnaXN0ZXJlZCBpbiB0aGUgcmVzb2x2ZXIncyByZWdpc3RyeS4AAAAAAAlDb21taXR0ZWUAAAAAAAABAAAH0AAAAAxDb21taXR0ZWVSZWYAAAABAAAAMEFuIGV4cGxpY2l0IHNldCBvZiBwdWJrZXlzIHdpdGggcGVyLWtleSB3ZWlnaHRzLgAAAAxXZWlnaHRlZEtleXMAAAABAAAH0AAAABFXZWlnaHRlZEtleUNvbmZpZwAAAA==",
        "AAAAAQAAAAAAAAAAAAAAEVNjYWxhclByaWNlQ29uZmlnAAAAAAAABQAAAAAAAAAFYXNzZXQAAAAAAAfQAAAAC09yYWNsZUFzc2V0AAAAAAAAAAAFbG93ZXIAAAAAAAALAAAAAAAAAA1tYXhfc3RhbGVuZXNzAAAAAAAABgAAAAAAAAAJcmVmbGVjdG9yAAAAAAAAEwAAAAAAAAAFdXBwZXIAAAAAAAAL",
        "AAAAAQAAAAAAAAAAAAAAEVdlaWdodGVkS2V5Q29uZmlnAAAAAAAAAwAAAAAAAAAOZGlzcHV0ZV93aW5kb3cAAAAAAAYAAAAAAAAAB3NpZ25lcnMAAAAD6gAAB9AAAAALV2VpZ2h0ZWRLZXkAAAAAd1RvdGFsIHdlaWdodCB0aGF0IG11c3Qgc2lnbiBvbmUgb3V0Y29tZS4gQ2hvb3NlIGl0IGFib3ZlIGhhbGYgdGhlIHRvdGFsCndlaWdodCBzbyB0d28gb3V0Y29tZXMgY2FuIG5ldmVyIGJvdGggcmVhY2ggaXQuAAAAABB3ZWlnaHRfdGhyZXNob2xkAAAABA==",
        "AAAAAQAAANBBdHRlc3RlZCByZXNvbHV0aW9uIHdob3NlIHByb3Bvc2FsIGNhbiBiZSBjaGFsbGVuZ2VkIHdpdGggYSBib25kIGR1cmluZwp0aGUgZGlzcHV0ZSB3aW5kb3cuIEhhc2hlZCBhcyBgUmVzb2x1dGlvblNwZWM6OlNpZ25lcnNEaXNwdXRhYmxlYCwgYQpzZXBhcmF0ZSB2YXJpYW50LCBzbyBleGlzdGluZyBgU2lnbmVyc2AgY29tbWl0bWVudHMgYXJlIHVuYWZmZWN0ZWQuAAAAAAAAABZEaXNwdXRhYmxlU2lnbmVyQ29uZmlnAAAAAAAGAAAAM0NvbGxhdGVyYWwgZXNjcm93ZWQgYnkgYGRpc3B1dGVgOyBtdXN0IGJlIHBvc2l0aXZlLgAAAAAMZGlzcHV0ZV9ib25kAAAACwAAAAAAAAAOZGlzcHV0ZV93aW5kb3cAAAAAAAYAAAAAAAAACmVzY2FsYXRpb24AAAAAB9AAAAAKRXNjYWxhdGlvbgAAAAAAQ1NlY29uZHMgYWZ0ZXIgYSBkaXNwdXRlIG9wZW5zIGJlZm9yZSBhbnlvbmUgbWF5IHZvaWQgaXQgdW5yZXNvbHZlZC4AAAAAEmVzY2FsYXRpb25fdGltZW91dAAAAAAABgAAAAAAAAAHc2lnbmVycwAAAAPqAAAAEwAAAAAAAAAJdGhyZXNob2xkAAAAAAAABA==" ]),
      options
    )
  }
  public readonly fromJSON = {
    buy: this.txFromJSON<Result<i128>>,
        sell: this.txFromJSON<Result<i128>>,
        twap: this.txFromJSON<Result<u32>>,
        admin: this.txFromJSON<Result<string>>,
        buy_v2: this.txFromJSON<Result<i128>>,
        redeem: this.txFromJSON<Result<i128>>,
        buy_cat: this.txFromJSON<Result<i128>>,
        observe: this.txFromJSON<Result<i128>>,
        resolve: this.txFromJSON<Result<void>>,
        sell_v2: this.txFromJSON<Result<i128>>,
        sell_cat: this.txFromJSON<Result<i128>>,
        get_price: this.txFromJSON<Result<u32>>,
        is_closed: this.txFromJSON<boolean>,
        max_batch: this.txFromJSON<u32>,
        quote_buy: this.txFromJSON<Result<i128>>,
        get_config: this.txFromJSON<Result<Config>>,
        get_market: this.txFromJSON<Result<Market>>,
        quote_sell: this.txFromJSON<Result<i128>>,
        redeem_cat: this.txFromJSON<Result<i128>>,
        set_paused: this.txFromJSON<Result<void>>,
        sweep_fees: this.txFromJSON<Result<i128>>,
        would_trip: this.txFromJSON<Result<boolean>>,
        grow_oracle: this.txFromJSON<Result<u32>>,
        market_kind: this.txFromJSON<Result<MarketKind>>,
        redeem_many: this.txFromJSON<Result<BatchResult>>,
        resolve_cat: this.txFromJSON<Result<void>>,
        sweep_terms: this.txFromJSON<Result<Option<SweepTerms>>>,
        transfer_lp: this.txFromJSON<Result<void>>,
        void_market: this.txFromJSON<Result<void>>,
        accept_admin: this.txFromJSON<Result<void>>,
        fee_schedule: this.txFromJSON<Result<Option<FeeSchedule>>>,
        get_position: this.txFromJSON<Position>,
        market_count: this.txFromJSON<u64>,
        quote_buy_at: this.txFromJSON<Result<i128>>,
        settle_state: this.txFromJSON<Result<SettleState>>,
        twap_between: this.txFromJSON<Result<u32>>,
        breaker_check: this.txFromJSON<Result<BreakerVerdict>>,
        breaker_state: this.txFromJSON<Result<Option<BandState>>>,
        claim_lp_fees: this.txFromJSON<Result<i128>>,
        create_market: this.txFromJSON<Result<u64>>,
        pending_admin: this.txFromJSON<Option<PendingAdmin>>,
        propose_admin: this.txFromJSON<Result<void>>,
        quote_buy_cat: this.txFromJSON<Result<i128>>,
        breaker_config: this.txFromJSON<Result<Option<BreakerConfig>>>,
        get_cat_market: this.txFromJSON<Result<CatMarket>>,
        get_prices_cat: this.txFromJSON<Result<Array<u32>>>,
        resolve_scalar: this.txFromJSON<Result<void>>,
        accept_resolver: this.txFromJSON<Result<void>>,
        accept_treasury: this.txFromJSON<Result<void>>,
        current_fee_bps: this.txFromJSON<Result<u32>>,
        finalize_market: this.txFromJSON<Result<i128>>,
        get_market_view: this.txFromJSON<Result<MarketView>>,
        get_scalar_meta: this.txFromJSON<Result<ScalarMeta>>,
        market_resolver: this.txFromJSON<Result<string>>,
        redeem_deadline: this.txFromJSON<Option<u64>>,
        would_trip_sell: this.txFromJSON<Result<boolean>>,
        finalize_preview: this.txFromJSON<Result<FinalizePreview>>,
        get_cat_position: this.txFromJSON<Result<CatPosition>>,
        price_cumulative: this.txFromJSON<Result<i128>>,
        propose_resolver: this.txFromJSON<Result<void>>,
        propose_treasury: this.txFromJSON<Result<void>>,
        breaker_config_v2: this.txFromJSON<Result<Option<BreakerConfigV2>>>,
        extend_market_ttl: this.txFromJSON<Result<u32>>,
        transfer_position: this.txFromJSON<Result<void>>,
        set_default_breaker: this.txFromJSON<Result<void>>,
        set_default_fee_bps: this.txFromJSON<Result<void>>,
        claim_pool_remainder: this.txFromJSON<Result<i128>>,
        create_scalar_market: this.txFromJSON<Result<u64>>,
        cancel_admin_transfer: this.txFromJSON<Result<void>>,
        claim_pool_remainders: this.txFromJSON<Result<BatchResult>>,
        set_default_lp_expiry: this.txFromJSON<Result<void>>,
        accept_market_resolver: this.txFromJSON<Result<void>>,
        cancel_market_resolver: this.txFromJSON<Result<void>>,
        purge_closed_positions: this.txFromJSON<Result<u32>>,
        set_default_breaker_v2: this.txFromJSON<Result<void>>,
        create_market_with_fees: this.txFromJSON<Result<u64>>,
        propose_market_resolver: this.txFromJSON<Result<void>>,
        claim_pool_remainder_cat: this.txFromJSON<Result<i128>>,
        set_default_fee_schedule: this.txFromJSON<Result<void>>,
        snapshot_legacy_resolver: this.txFromJSON<Result<string>>,
        create_categorical_market: this.txFromJSON<Result<u64>>,
        set_default_oracle_bucket: this.txFromJSON<Result<void>>,
        set_default_redeem_horizon: this.txFromJSON<Result<void>>,
        set_protocol_fee_share_bps: this.txFromJSON<Result<void>>
  }
}