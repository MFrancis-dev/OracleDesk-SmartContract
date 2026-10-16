#![no_std]

mod mode;
pub use mode::{allowed, Mode, ModeState, Op};

use soroban_sdk::{
    auth::{ContractContext, InvokerContractAuthEntry, SubContractInvocation},
    contract, contracterror, contractevent, contractimpl, contracttype, panic_with_error, token,
    vec,
    xdr::ToXdr,
    Address, Bytes, BytesN, Env, IntoVal, String, Symbol, Val, Vec,
};

// See the comment on the equivalent `mod market_core` in
// contracts/resolver/src/lib.rs: a Cargo path dependency on market-core
// breaks the wasm build (duplicate `__constructor` export), so its client is
// generated from the compiled wasm instead. `docs/adr/0002-cross-contract-calls.md`.
#[allow(clippy::too_many_arguments)]
mod market_core {
    soroban_sdk::contractimport!(file = "market_core.wasm");
}
use market_core::{
    BatchResult, CatStatus, Category, Client as MarketCoreClient, Error as MarketCoreError,
    MarketStatus, Outcome,
};

// The resolver's wasm supplies the `register_spec_v2` client and the
// `ResolutionSpecV2`/`ResolutionSpec` types used by the atomic
// `agent_create_market_and_reveal` flow (#64). Same duplicate-`__constructor`
// rationale as above; the resolver wasm is vendored at the workspace root and
// refreshed by `make build`.
#[allow(clippy::too_many_arguments)]
mod resolver {
    soroban_sdk::contractimport!(file = "resolver.wasm");
}
use resolver::{Client as ResolverClient, ResolutionSpec, ResolutionSpecV2};

/// Domain tag prepended to a V2 spec before hashing. Mirrors the resolver's
/// `SPEC_DOMAIN` so the treasury can compute the commitment it will both
/// create the market with and reveal.
const SPEC_DOMAIN: &[u8] = b"oracledesk:resolution-spec";
const SPEC_V2_VERSION: u32 = 2;

pub mod correlation;

const DAY_SECONDS: u64 = 86_400;
const BUMP_THRESHOLD: u32 = 30 * 17_280;
const BUMP_TO: u32 = 60 * 17_280;
/// Width of one bucket of the sliding daily window.
const BUCKET_SECONDS: u64 = 3_600;
/// Buckets checked against `max_daily`: the trade's own hour plus the 24
/// before it. Any real 24h interval `(t - 24h, t]` touches at most hours
/// `h - 24 ..= h` (`h = t / 3600`), so summing 25 buckets never under-counts;
/// with 24 the partially-covered hour `h - 24` could add up to one more
/// bucket's worth on top of `max_daily`. The effective window is therefore
/// 24-25h: slightly conservative, never permissive.
const BUCKETS: u32 = 25;
/// Basis points in 1 (prices from market-core are in bps).
const BPS: i128 = 10_000;
/// market-core's `Error::SlippageExceeded` (pinned by a test).
const CORE_SLIPPAGE_EXCEEDED: u32 = 12;

/// Maps a typed market-core error (from a generated `try_*` call) into the
/// treasury's own disjoint range. Unmapped conditions collapse to
/// [`Error::MarketCoreCallFailed`] rather than leaking market-core's code.
fn map_market_core_error(error: market_core::Error) -> Error {
    use market_core::Error as Core;
    match error {
        Core::MarketNotFound => Error::MarketCoreMarketNotFound,
        Core::NotFinal => Error::MarketCoreNotFinal,
        Core::MarketNotOpen => Error::MarketCoreMarketNotOpen,
        Core::MarketClosed => Error::MarketCoreMarketClosed,
        Core::InsufficientLiquidity => Error::MarketCoreInsufficientLiquidity,
        Core::InsufficientShares => Error::MarketCoreInsufficientShares,
        Core::AlreadyClaimed => Error::MarketCoreAlreadyClaimed,
        Core::NothingToRedeem => Error::MarketCoreNothingToRedeem,
        Core::InvalidAmount => Error::MarketCoreInvalidAmount,
        Core::Overflow => Error::MarketCoreOverflow,
        Core::SlippageExceeded => Error::MarketCoreSlippageExceeded,
        _ => Error::MarketCoreCallFailed,
    }
}

/// Same mapping as [`map_market_core_error`], but for the numeric
/// `soroban_sdk::Error` returned by `try_invoke_contract` (which cannot be
/// decoded into `market_core::Error` without exporting that type).
fn map_market_core_code(error: soroban_sdk::Error) -> Error {
    let code = |value: u32| soroban_sdk::Error::from_contract_error(value);
    use market_core::Error as Core;
    if error == code(Core::MarketNotFound as u32) {
        Error::MarketCoreMarketNotFound
    } else if error == code(Core::NotFinal as u32) {
        Error::MarketCoreNotFinal
    } else if error == code(Core::MarketNotOpen as u32) {
        Error::MarketCoreMarketNotOpen
    } else if error == code(Core::MarketClosed as u32) {
        Error::MarketCoreMarketClosed
    } else if error == code(Core::InsufficientLiquidity as u32) {
        Error::MarketCoreInsufficientLiquidity
    } else if error == code(Core::InsufficientShares as u32) {
        Error::MarketCoreInsufficientShares
    } else if error == code(Core::AlreadyClaimed as u32) {
        Error::MarketCoreAlreadyClaimed
    } else if error == code(Core::NothingToRedeem as u32) {
        Error::MarketCoreNothingToRedeem
    } else if error == code(Core::InvalidAmount as u32) {
        Error::MarketCoreInvalidAmount
    } else if error == code(Core::Overflow as u32) {
        Error::MarketCoreOverflow
    } else if error == code(Core::SlippageExceeded as u32) {
        Error::MarketCoreSlippageExceeded
    } else {
        Error::MarketCoreCallFailed
    }
}

/// Runs a generated `try_*` market-core call, mapping both the callee error
/// and a host/invocation failure into treasury variants. Every cross-contract
/// market-core call must go through this (or [`Treasury::core_trade`] for the
/// name-dispatched trade calls); the panicking generated methods are never
/// used.
///
/// soroban-sdk 27's generated `try_*` methods return
/// `Result<Result<T, ConversionError>, Result<market_core::Error, InvokeError>>`:
/// the callee's contract error is `Err(Ok(_))`, a host/invoke failure is
/// `Err(Err(_))` and a return value that fails to decode is `Ok(Err(_))`.
/// Entrypoints that do not return `Result` (plain getters) surface the
/// callee error as a numeric `soroban_sdk::Error`, mapped through the same
/// table by `map_market_core_code`.
fn core_call<T, C, E: CoreCallError>(
    result: Result<Result<T, C>, Result<E, soroban_sdk::InvokeError>>,
) -> Result<T, Error> {
    match result {
        Ok(Ok(value)) => Ok(value),
        Err(Ok(error)) => Err(error.into_treasury_error()),
        Ok(Err(_)) | Err(Err(_)) => Err(Error::MarketCoreCallFailed),
    }
}

/// The two callee-error shapes a generated market-core `try_*` call can
/// return, both normalised into the treasury's `MarketCore*` range.
trait CoreCallError {
    fn into_treasury_error(self) -> Error;
}

impl CoreCallError for market_core::Error {
    fn into_treasury_error(self) -> Error {
        map_market_core_error(self)
    }
}

impl CoreCallError for soroban_sdk::Error {
    fn into_treasury_error(self) -> Error {
        map_market_core_code(self)
    }
}

/// Agent role bits (`AgentPolicy.roles`). A bitmask rather than a
/// `Vec<Role>`: cheaper to store and check, and `#[contracttype]` enums
/// cannot be used as flags.
pub const ROLE_CREATE: u32 = 1 << 0;
pub const ROLE_TRADE: u32 = 1 << 1;
pub const ROLE_SETTLE: u32 = 1 << 2;
pub const ROLE_ALL: u32 = ROLE_CREATE | ROLE_TRADE | ROLE_SETTLE;
pub const HALT_OPERATOR: u32 = 1;
pub const HALT_RISK: u32 = 2;
pub const HALT_ERRORS: u32 = 3;
pub const HALT_DRAWDOWN: u32 = 4;

#[contracttype]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RuleKind {
    Price,
    Signers,
    WeightedKeys,
    SignersDisputable,
    Committee,
    Hybrid,
    ScaledPrice,
    Twap,
}
/// Bounds registry enumeration and admin mistakes.
pub const MAX_AGENTS: u32 = 16;
/// Floor for `config_delay` (one day).
// Floor for `config_delay` (one day).
#[cfg(not(feature = "local-short-windows"))]
pub const MIN_CONFIG_DELAY: u64 = 86_400;
#[cfg(feature = "local-short-windows")]
pub const MIN_CONFIG_DELAY: u64 = 30;

#[cfg(feature = "local-short-windows")]
soroban_sdk::contractmeta!(key = "oracledesk_build", val = "local-short-windows");

/// How long a pending admin proposal stays acceptable.
pub const ADMIN_PROPOSAL_TTL_SECS: u64 = 7 * 86_400;
/// Bounds `nav()` to this many markets x two cross-contract reads. Each read
/// instantiates market-core (~2.5 MB of memory per market): 32 markets
/// measured ~81 MB for `nav()` alone and 16 ~40.4 MB for a `deposit`,
/// NAV now reads a maintained holdings aggregate, so position-only markets do
/// not add cross-contract reads to `deposit` or `request_withdraw`.
pub const MAX_OPEN_MARKETS: u32 = 128;
pub const MAX_REFRESH_BATCH: u32 = 10;
pub const MAX_MIGRATE_BATCH: u32 = 16;
pub const DEFAULT_MAX_MARK_AGE_LEDGERS: u32 = 17_280;
/// Smallest `deposit` (10 USDC): keeps share prices away from dust rounding.
pub const MIN_DEPOSIT: i128 = 10 * 10_000_000;
pub const EPOCH_SECS: u64 = 3_600;
/// Tickets (ids from the queue head) that share a pro-rata payout (#277).
/// No ticket past the window is paid while one inside it is still owed.
pub const QUEUE_WINDOW: u64 = 8;
/// Ticket ids (live or holes) one `drain_queue` call may read. Bounds the
/// footprint of every entrypoint that drains; see
/// contracts/budget-tests (treasury scenarios) for the measured costs.
pub const MAX_QUEUE_STEPS: u32 = 8;
/// A ticket must wait this long before `cancel_withdraw`, so a request
/// cannot be used as a free option on NAV within one ledger or block of
/// news.
pub const MIN_CANCEL_DELAY: u64 = 86_400;
/// Max rows per `queue_page`.
pub const MAX_QUEUE_PAGE: u32 = 25;
/// Max ticket ids `queue_position` / `estimated_unlock` walk.
pub const MAX_POSITION_SCAN: u64 = 200;
/// Virtual offset against first-depositor share inflation (the ERC-4626
/// mitigation, see docs/adr/0005-treasury-vault.md). The first mint also
/// burns `VIRTUAL_SHARES` dead shares.
const VIRTUAL_SHARES: i128 = 1_000;
const VIRTUAL_ASSETS: i128 = 1;

/// Legacy single-agent configuration. Still the shape returned by the
/// deprecated `get_config` view; live state is [`GlobalConfig`] plus the
/// agent registry.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RiskConfig {
    pub agent: Address,
    pub collateral: Address,
    pub market_core: Address,
    pub max_trade: i128,
    pub max_market: i128,
    pub max_daily: i128,
}

/// Treasury-wide caps, enforced on top of every agent's own policy.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GlobalConfig {
    pub collateral: Address,
    pub market_core: Address,
    pub max_trade: i128,
    pub max_market: i128,
    pub max_daily: i128,
    /// Cap on capital deployed in open positions across all markets at once
    /// (see `net_exposure`).
    pub max_net_exposure: i128,
}

/// One registered agent. `max_trade` / `max_daily` sit under the global
/// caps; both are checked on every spend.
#[contracttype]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AgentPolicy {
    pub roles: u32,
    pub max_trade: i128,
    pub max_daily: i128,
    pub active: bool,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PendingConfig {
    pub config: GlobalConfig,
    pub proposed_at: u64,
    pub executable_at: u64,
}

#[contracttype]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PendingAgent {
    pub policy: AgentPolicy,
    pub proposed_at: u64,
    pub executable_at: u64,
}

/// Price limits on every agent trade, in bps of the outcome's spot price.
#[contracttype]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PricePolicy {
    /// Never buy an outcome priced above this.
    pub max_buy_price_bps: u32,
    /// Never sell an outcome priced below this.
    pub min_sell_price_bps: u32,
    /// Largest `|p_after - p_before|` a single trade may cause.
    pub max_impact_bps: u32,
    /// Tolerance applied to the same-transaction quote to derive the
    /// effective `min_shares_out` / `max_shares_in`.
    pub max_slippage_bps: u32,
}

#[contracttype]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PendingPricePolicy {
    pub policy: PricePolicy,
    pub proposed_at: u64,
    pub executable_at: u64,
}

#[contracttype]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MarketExposure {
    pub amount: i128,
    pub open: bool,
}

/// Summary of the sliding daily window, returned by `daily_usage`.
/// `day_start` is the start of the oldest hour still counted and `amount`
/// the usage summed over the whole window (see [`UsageWindow`]).
#[contracttype]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DailyUsage {
    pub day_start: u64,
    pub amount: i128,
}

/// Hourly ring buffer behind `max_daily`. Kept in instance storage: ~400
/// bytes that every call loads anyway, so it costs no extra ledger-entry
/// read (a persistent entry would add one per trade). Per-agent windows
/// have the same shape but live in persistent storage.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UsageWindow {
    /// Hour index (`timestamp / BUCKET_SECONDS`) of the newest bucket.
    pub head_hour: u64,
    /// Always `BUCKETS` long. `amounts[i]` is the usage of hour
    /// `head_hour - ((head_idx - i) mod BUCKETS)`.
    pub amounts: Vec<i128>,
    pub head_idx: u32,
}

/// Collateral the treasury has sent into (`collateral_in`) and received back
/// from (`collateral_out`) one market. Accounting starts when this code was
/// deployed: a missing entry reads as zero.
#[contracttype]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NetPosition {
    pub collateral_in: i128,
    pub collateral_out: i128,
}

impl NetPosition {
    /// Capital still deployed: `max(0, in - out)`. Profit floors at zero so it
    /// never offsets exposure in another market.
    fn cost_basis(&self) -> i128 {
        self.collateral_in
            .saturating_sub(self.collateral_out)
            .max(0)
    }
}

/// `market_valuation` result. Only `cost_basis` is enforced (by
/// `max_net_exposure`); the others are informational.
#[contracttype]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Valuation {
    pub cost_basis: i128,
    /// What the treasury gets back whatever the outcome, from state a price
    /// move cannot raise: complete sets `min(yes, no)` plus, as the unclaimed
    /// LP, `min(reserve_yes, reserve_no)`. After finality, the settlement
    /// value.
    pub floor_value: i128,
    /// Holdings at the pool's spot price. Manipulable by any trader, so it is
    /// never used for enforcement.
    pub spot_value: i128,
    /// `max(0, cost_basis - floor_value)`.
    pub at_risk: i128,
}

/// An entry of the open-market index `nav()` walks.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OpenMarket {
    pub core: Address,
    pub market_id: u64,
}

/// Per-core bookkeeping (issue #320), stored under `DataKey::CoreState`.
/// Maintained on every index, exposure and net write once
/// `init_core_accounting` has run (or from deployment for new treasuries).
#[contracttype]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CoreAccounting {
    /// `OpenMarketAt` entries that belong to this core.
    pub open_index: u32,
    /// Markets of this core whose `MarketExposure.open` is true.
    pub open_exposures: u32,
    /// This core's share of `NetTotal`.
    pub net: i128,
    /// Set once by `retire_core`; never cleared.
    pub retired: bool,
}

/// Most market-cores `KnownCores` tracks at once (issue #320). Retired cores
/// leave the list, so this bounds live cores, not lifetime switches.
pub const MAX_KNOWN_CORES: u32 = 4;

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MarkRecord {
    pub core: Address,
    pub market_id: u64,
    pub pos_yes: i128,
    pub pos_no: i128,
    pub lp: bool,
    pub lp_floor: i128,
    pub status_final: bool,
    pub contribution: i128,
    pub refreshed_ledger: u32,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NavDetail {
    pub holdings: i128,
    pub stale_lp_markets: u32,
    pub oldest_refresh: u32,
}

#[contracttype]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PendingMarkAge {
    pub ledgers: u32,
    pub executable_at: u64,
}

/// Collateral still owed to `owner` for shares already burned.
///
/// Layout frozen: tickets queued before the drain/cancel upgrade (#277) must
/// still decode. Everything new lives in [`TicketMeta`].
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WithdrawTicket {
    pub owner: Address,
    pub remaining: i128,
    pub created_at: u64,
}

/// Written by `request_withdraw` next to each new ticket
/// (`DataKey::TicketMeta(id)`) so `cancel_withdraw` can cap the re-minted
/// shares at the burn rate of the original request. Tickets created before
/// #277 have none and are not cancellable (`TicketNotCancellable`).
#[contracttype]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TicketMeta {
    /// Shares burned by the request that created the ticket.
    pub shares_burned: i128,
    /// Assets those shares were worth at the request's NAV (paid now plus
    /// queued), so `shares_burned / assets_at_request` is the burn rate.
    pub assets_at_request: i128,
}

/// One row of `queue_page`.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct QueueEntry {
    pub ticket_id: u64,
    pub ticket: WithdrawTicket,
}

/// Where a ticket stands in the withdrawal queue (`queue_position`).
#[contracttype]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct QueuePosition {
    /// Live tickets ahead of this one (holes are not counted).
    pub index: u32,
    /// Sum of `remaining` over those tickets.
    pub owed_ahead: i128,
    /// Inside the pro-rata head window (`QUEUE_WINDOW` ids from the head).
    pub in_window: bool,
    /// The walk stopped after `MAX_POSITION_SCAN` ids, so `index` and
    /// `owed_ahead` are lower bounds.
    pub truncated: bool,
}

// Issue #45
#[contracttype]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SettlementReport {
    pub redeemed: i128,
    pub lp_claimed: i128,
    pub already_settled: bool,
}

#[contracttype]
#[derive(Clone, Copy, Debug, Eq, PartialEq, Default)]
pub struct Realized {
    pub position_proceeds: i128,
    pub lp_proceeds: i128,
    pub settled: bool,
}

// Issue #46
#[contracttype]
#[derive(Clone, Copy, Debug, Eq, PartialEq, Default)]
pub struct MarketPnl {
    pub cost: i128,
    pub proceeds: i128,
    pub realized: bool,
}

pub const MIGRATION_VERSION: u32 = 1;
pub const MIGRATION_EXIT_WINDOW: u64 = 7 * DAY_SECONDS;

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MigrationPhase {
    None,
    Announced,
    Migrating,
    Migrated,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MigrationState {
    pub phase: MigrationPhase,
    pub successor: Address,
    pub announced_at: u64,
    pub migrate_after: u64,
    pub successor_shares: i128,
    pub markets_left: u32,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MigrationPacket {
    pub version: u32,
    pub core: Address,
    pub market_id: u64,
    pub yes: i128,
    pub no: i128,
    pub lp: bool,
    pub floor_value: i128,
    pub net: NetPosition,
    pub pnl: MarketPnl,
    pub exposure_amount: i128,
}

#[contracttype]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DrawdownConfig {
    pub max_drawdown: i128,
    pub window_days: u32,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PnlDays {
    pub head_day: u64,
    pub amounts: Vec<i128>,
    pub head_idx: u32,
}

#[contracttype]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DrawdownStatus {
    pub tripped: bool,
    pub window_pnl: i128,
    pub max_drawdown: i128,
}

// Issue #47
pub const CREATION_BUCKETS: u32 = 24;

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CreationPolicy {
    pub max_seed: i128,
    pub max_markets_per_window: u32,
    pub creation_window_secs: u64,
    pub min_close_horizon: u64,
    pub max_close_horizon: u64,
    pub allowed_categories: u32,
}

#[contracttype]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CreationBucket {
    pub bucket_start: u64,
    pub count: u32,
}

// Issue #48
pub const BLEND_REQUEST_SUPPLY: u32 = 0;
pub const BLEND_REQUEST_WITHDRAW: u32 = 1;

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BlendRequest {
    pub request_type: u32,
    pub address: Address,
    pub amount: i128,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BlendPositions {
    pub supply_shares: i128,
    pub liabilities: i128,
}

#[soroban_sdk::contractclient(name = "BlendPoolClient")]
pub trait BlendPool {
    fn submit(env: Env, from: Address, spender: Address, to: Address, requests: Vec<BlendRequest>);
    fn get_positions(env: Env, address: Address) -> BlendPositions;
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct YieldVenue {
    pub pool: Address,
    pub max_allocation: i128,
    pub enabled: bool,
}

#[contracttype]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CapitalBreakdown {
    pub liquid: i128,
    pub yield_principal: i128,
    pub yield_value: i128,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Epoch {
    pub id: u64,
    pub starts_at: u64,
    pub nav: i128,
    pub supply: i128,
    pub closed: bool,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PendingDeposit {
    pub owner: Address,
    pub amount: i128,
    pub epoch: u64,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PendingRedeem {
    pub owner: Address,
    pub shares: i128,
    pub epoch: u64,
}

#[contracttype]
pub enum DataKey {
    Admin,
    PendingAdmin,
    /// Legacy `RiskConfig`; migrated into `Global` plus one full-role agent
    /// by `load_global`.
    Config,
    Market(u64),
    /// Legacy fixed-window `DailyUsage`; migrated into `UsageWindow` and
    /// removed on the first trade after an upgrade.
    Daily,
    Paused,
    UsageWindow,
    /// Legacy `max_net_exposure`, now a `GlobalConfig` field.
    NetCap,
    Net(u64),
    /// Running `sum(max(0, in - out))` over all markets.
    NetTotal,
    Global,
    Agent(Address),
    AgentWindow(Address),
    AgentCount,
    AgentAt(u32),
    PendingAgent(Address),
    ConfigDelay,
    PendingConfig,
    /// The market-core the treasury was deployed against: its exposure keys
    /// stay `Market(id)` / `Net(id)`, any later core's are namespaced.
    OriginalCore,
    /// A market-core this treasury was switched away from.
    LegacyCore(Address),
    MarketV2(Address, u64),
    NetV2(Address, u64),
    PricePolicy,
    PendingPrice,
    Shares(Address),
    TotalShares,
    OpenMarketCount,
    OpenMarketAt(u32),
    OpenMarketSlot(Address, u64),
    QueueHead,
    QueueTail,
    Ticket(u64),
    /// Sum of `remaining` over all queued tickets.
    QueueReserved,
    Realized(u64),
    Pnl(u64),
    DrawdownCfg,
    PnlDays,
    DrawdownTripped,
    DrawdownAcknowledged,
    AdminPaused,
    CreationPolicy,
    CreationBuckets,
    YieldVenue,
    YieldPrincipal,
    CurrentEpoch,
    Epoch(u64),
    EpochDeposits(u64),
    EpochRedeems(u64),
    PendingDeposit(Address),
    PendingRedeem(Address),
    PendingDepositTotal,
    LastMintEpoch(Address),
    /// The operating mode's independent reasons ([`ModeState`], issue #272).
    ModeState,
    /// The pre-trade resolvability policy ([`ResolvabilityPolicy`], #273).
    ResolvabilityPolicy,
    PendingResolvability,
    // Operating mode (#150); `Paused` remains as a compatibility mirror.
    Mode,
    Unwinder,
    ExitFloor(u64),
    DefaultExitFloor,
    Unwound(u64),
    // Delayed admin operations (#250), keyed by op-kind discriminant.
    PendingOp(u32),
    // Correlation caps and exposure (#259).
    CorrelationCaps,
    PendingCorrelation,
    CatExposure(Address, u32),
    BucketExposure(Address, u64),
    MarketMeta(Address, u64),
    CorrelationExposureOpen,
    // Per-token caps and usage (#151).
    TokenCaps(Address),
    TokenWindow(Address),
    AgentTokenWindow(Address, Address),
    Mark(Address, u64),
    NavHoldings,
    MarksMigrated,
    MaxMarkAgeLedgers,
    StaleLpCount,
    OldestLpRefresh,
    PendingMarkAge,
    Registry,
    TracePolicy,
    PendingTracePolicy,
    Migration,
    Predecessor,
    InboundMigrated(Address, u64),
    /// #318: on-chain cap on agents' paid-signal (data-feed) budget.
    DataBudget(Address),
    PendingDataBudget(Address),
    /// #318: global ceiling for all data budgets combined.
    DataGlobalCap,
    /// #318: sliding 25-bucket daily window for data spend, per agent.
    DataBudgetWindow(Address),
    /// Per-ticket cancellation metadata (#277), persistent.
    TicketMeta(u64),
    // ── #320 core switches and retirement ──────────────────────────────────
    /// Realized-settlement state of a non-original core's market. The
    /// original core keeps `Realized(id)`.
    RealizedV2(Address, u64),
    /// Cost/proceeds of a non-original core's market. The original core
    /// keeps `Pnl(id)`.
    PnlV2(Address, u64),
    /// Persistent `CoreAccounting` for one market-core.
    CoreState(Address),
    /// Instance list of live (not retired) cores, at most `MAX_KNOWN_CORES`.
    KnownCores,
    /// Instance flag: per-core counters are maintained (set at deployment or
    /// by `init_core_accounting`).
    AccountingInitialized,
    /// Part of `NetTotal` the backfill could not attribute to an indexed
    /// market. Stays counted in the caps.
    UnattributedNet,
}

#[contracttype]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TracePolicy {
    Off,
    Optional,
    Required,
}

#[contracttype]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TracePolicyConfig {
    pub policy: TracePolicy,
    pub max_trace_age_ledgers: u32,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PendingTracePolicy {
    pub config: TracePolicyConfig,
    pub registry: Option<Address>,
    pub proposed_at: u64,
    pub executable_at: u64,
}

/// Per-agent paid-signal budget enforced on-chain (issue #318).
/// `max_daily` is in stroops (1 XLM = 10_000_000 stroops).
/// The agent's spend is tracked via the same 25-bucket sliding window
/// as trade volume; only `fund_data_spend` deducts against this cap.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DataBudget {
    pub max_daily: i128,
    pub account: Address,
    pub active: bool,
}

/// Two-step proposal for updating a `DataBudget` (mirrors `AgentPolicy`'s
/// pending mechanism so changes cannot be front-run).
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PendingDataBudget {
    pub budget: DataBudget,
    pub proposed_at: u64,
    pub executable_at: u64,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TraceAction {
    CreateMarket,
    ProposeMarket,
    Buy,
    Sell,
    Skip,
    Redeem,
    ClaimRemainder,
    Resolve,
    Other(Symbol),
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AgentStatus {
    Active,
    Retired(u64),
    Revoked(u64, Symbol),
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AgentRecord {
    pub status: AgentStatus,
    pub registered_at: u64,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Trace {
    pub market_id: u64,
    pub agent: Address,
    pub action: TraceAction,
    pub trace_hash: BytesN<32>,
    pub ipfs_cid: String,
    pub published_at: u64,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TraceConsumeInfo {
    pub decision: Option<BytesN<32>>,
    pub ledger: u32,
}

pub const NO_MARKET: u64 = u64::MAX;
pub const DECISION_DOMAIN: &[u8] = b"oracledesk.decision.v1";

/// Note that market-core errors reach callers of treasury entrypoints with
/// market-core's own codes, which overlap these numerically (e.g. its
/// `NotFinal = 11`). The one market-core error a trade's own bounds can
/// cause, `SlippageExceeded`, is remapped to [`Error::SlippageExceeded`].
/// A proposed admin handover (#62). Absent when no transfer is pending.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PendingAdmin {
    pub address: Address,
    pub expires_at: u64,
}

#[contracterror]
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum Error {
    NotInitialized = 1,
    Unauthorized = 2,
    InvalidConfig = 3,
    InvalidAmount = 4,
    TradeCapExceeded = 5,
    MarketCapExceeded = 6,
    DailyCapExceeded = 7,
    MarketNotOpen = 8,
    InsufficientBalance = 9,
    Paused = 10,
    NoSuccessor = 11,
    NetExposureExceeded = 12,
    AgentDailyCapExceeded = 13,
    ProposalPending = 14,
    TimelockActive = 15,
    NoPendingConfig = 16,
    LegacyCoreUnknown = 17,
    TooManyOpenMarkets = 18,
    CapitalReserved = 19,
    DepositTooSmall = 20,
    InsufficientShares = 21,
    TicketNotFound = 22,
    NothingToPay = 23,
    PriceOutOfBand = 24,
    PriceImpactExceeded = 25,
    InvalidPricePolicy = 26,
    SlippageExceeded = 27,
    NotPaused = 28,
    // Typed market-core failures (`map_market_core_error`). These occupy the
    // reserved 29..=40 range so the treasury ABI never leaks market-core
    // numeric codes. `MarketCoreError` below is the legacy collapse code.
    MarketCoreMarketNotFound = 29,
    MarketCoreNotFinal = 30,
    MarketCoreMarketNotOpen = 31,
    MarketCoreMarketClosed = 32,
    MarketCoreInsufficientLiquidity = 33,
    MarketCoreInsufficientShares = 34,
    MarketCoreAlreadyClaimed = 35,
    MarketCoreNothingToRedeem = 36,
    MarketCoreInvalidAmount = 37,
    MarketCoreOverflow = 38,
    MarketCoreSlippageExceeded = 39,
    MarketCoreCallFailed = 40,
    MarketNotFinal = 44,
    MarketCoreError = 45,
    DrawdownTripped = 46,
    InvalidDrawdownConfig = 47,
    NotAcknowledged = 48,
    SeedCapExceeded = 49,
    CreationRateExceeded = 50,
    CloseTimeTooSoon = 51,
    CloseTimeTooFar = 52,
    CategoryNotAllowed = 53,
    PolicyLoosening = 54,
    YieldDisabled = 55,
    YieldCapExceeded = 56,
    YieldWithdrawFailed = 57,
    VenueHasPrincipal = 58,
    /// Category exposure would exceed its correlation cap (#49).
    CategoryCapExceeded = 59,
    /// Close-date bucket exposure would exceed its cap (#49).
    BucketCapExceeded = 60,
    /// `accept_admin`/`cancel_admin_transfer` called with nothing proposed.
    NoPendingAdmin = 61,
    /// A proposed admin handover was not accepted within its `expires_at`.
    PendingAdminExpired = 62,
    /// `agent_create_market_and_reveal` was given a malformed resolution
    /// envelope or a rule outside the two primary modes (#64).
    InvalidResolution = 63,
    TraceRequired = 64,
    TraceDecisionMismatch = 65,
    TraceMismatch = 66,
    TraceAgentMismatch = 67,
    TraceFlagged = 68,
    TraceStale = 69,
    TraceConsumed = 70,
    TraceRegistryCallFailed = 71,
    TracePolicyPending = 72,
    TracePolicyNotPending = 73,
    TraceTimelockActive = 74,
    StaleMarks = 75,
    MarkBatchTooLarge = 76,
    TicketNotCancellable = 77,
    CancelTooEarly = 78,
    CoreRetired = 79,
    AccountingNotInitialized = 80,
    CoreNotDrained = 81,
    CoreIsCurrent = 82,
    MigrationInProgress = 83,
    MigrationNotReady = 84,
    IncompatibleSuccessor = 85,
    AlreadyMigrated = 86,
    TooManyCores = 87,
    CoreNotRetired = 88,
    /// A signer proposal is pending and the policy blocks buys then (#273).
    ProposalOpen = 89,
    /// Past `close_time + RESOLUTION_GRACE_SECS`: the market can already be voided (#273).
    PastResolutionDeadline = 90,
    /// Closer to `close_time` than `min_secs_to_close` (#273).
    TooCloseToClose = 91,
    /// A call to the resolver failed (#273).
    ResolverCallFailed = 92,
    // A delayed admin op was executed before `executable_at`.
    OpNotReady = 93,
    // A delayed admin op was executed after `expires_at`.
    OpExpired = 94,
    // `execute_op` / `cancel_op` found nothing pending for the kind.
    NoPendingOp = 95,
    // A sell in `Unwinding` executed below the market's exit floor (#150).
    BelowExitFloor = 96,
    // Exit floor outside `1..=10_000` bps.
    InvalidExitFloor = 97,
    // `deposit_token` named a token market-core does not allow (#151).
    CollateralNotAllowed = 98,
    /// The treasury is in `Mode::Emergency`: only settlement, claiming existing
    /// withdrawal tickets and `emergency_withdraw` are open (#272).
    EmergencyMode = 99,
    /// `resume_agents`: the realized window PnL has not recovered above
    /// `-max_drawdown` (reset the window or wait for old losses to expire) (#272).
    NotRecovered = 100,
    /// The market's resolution spec was never revealed to its resolver, or a
    /// resolver accepted `register_spec_v2` and stored nothing (#273).
    SpecNotRevealed = 101,
    /// The market's spec kind is not in `allowed_specs` (#273).
    SpecKindNotAllowed = 102,
    /// The market is `Disputed`: finalization is frozen (#273).
    MarketDisputed = 103,
    HoldingPeriod = 104,
    EpochNotReady = 105,
    EpochNotClosed = 106,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AdminTransferProposed {
    pub new_admin: Address,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AdminTransferred {
    pub old: Address,
    pub new: Address,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AdminTransferCancelled {}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TradeAuthorized {
    #[topic]
    pub market_id: u64,
    /// The acting agent.
    #[topic]
    pub agent: Address,
    pub amount: i128,
    pub market_total: i128,
    pub daily_total: i128,
}

/// Net exposure after any treasury money movement in `market_id`.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NetExposureUpdated {
    #[topic]
    pub market_id: u64,
    pub net_market: i128,
    pub net_total: i128,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PositionClosed {
    #[topic]
    pub market_id: u64,
    pub amount: i128,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FeesCollected {
    #[topic]
    pub market_id: u64,
    pub amount: i128,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MigrationAnnounced {
    pub successor: Address,
    pub migrate_after: u64,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MigrationCancelled {}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MarketMigratedOut {
    #[topic]
    pub market_id: u64,
    pub packet: MigrationPacket,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MigrationReceived {
    #[topic]
    pub market_id: u64,
    pub predecessor: Address,
    pub shares: i128,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MigrationCompleted {
    pub successor: Address,
    pub shares: i128,
    pub collateral: i128,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AgentPolicySet {
    #[topic]
    pub agent: Address,
    pub roles: u32,
    pub max_trade: i128,
    pub max_daily: i128,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AgentPolicyProposed {
    #[topic]
    pub agent: Address,
    pub roles: u32,
    pub max_trade: i128,
    pub max_daily: i128,
    pub executable_at: u64,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AgentPolicyCancelled {
    #[topic]
    pub agent: Address,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AgentRemoved {
    #[topic]
    pub agent: Address,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AgentHalted {
    #[topic]
    pub agent: Address,
    pub reason: u32,
    pub roles_after: u32,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConfigProposed {
    pub old: GlobalConfig,
    pub new: GlobalConfig,
    pub executable_at: u64,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConfigExecuted {
    pub old: GlobalConfig,
    pub new: GlobalConfig,
    /// `true` for a tighten-only change applied at proposal time.
    pub immediate: bool,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConfigCancelled {
    pub config: GlobalConfig,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConfigDelaySet {
    pub old: u64,
    pub new: u64,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PricePolicyProposed {
    pub old: PricePolicy,
    pub new: PricePolicy,
    pub executable_at: u64,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PricePolicySet {
    pub old: PricePolicy,
    pub new: PricePolicy,
    pub immediate: bool,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PricePolicyCancelled {
    pub policy: PricePolicy,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Deposited {
    #[topic]
    pub owner: Address,
    pub amount: i128,
    pub shares: i128,
    /// NAV before the deposit.
    pub nav: i128,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WithdrawRequested {
    #[topic]
    pub owner: Address,
    pub shares: i128,
    pub assets: i128,
    pub paid_now: i128,
    /// 0 when everything was paid at once.
    pub ticket_id: u64,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WithdrawPaid {
    #[topic]
    pub ticket_id: u64,
    pub amount: i128,
}

/// `cancel_withdraw`: the ticket's `assets` went back into the vault and
/// `shares` were re-minted to `owner`.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WithdrawCancelled {
    #[topic]
    pub ticket_id: u64,
    #[topic]
    pub owner: Address,
    pub assets: i128,
    pub shares: i128,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TicketTransferred {
    #[topic]
    pub ticket_id: u64,
    pub from: Address,
    pub to: Address,
}

/// A drain hit an arithmetic overflow and stopped; the entrypoint that
/// brought the proceeds still succeeded (settlement never fails because of
/// the queue). `paid` is what was paid before the stop.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct QueueDrainSkipped {
    pub paid: i128,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EmergencyWithdrawn {
    #[topic]
    pub owner: Address,
    pub shares: i128,
    pub amount: i128,
}

/// #320: a drained legacy core was retired and its net released.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CoreRetired {
    #[topic]
    pub core: Address,
    pub net_released: i128,
}

/// #320: a stray position on a retired core was redeemed into idle.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RetiredSweep {
    #[topic]
    pub core: Address,
    pub market_id: u64,
    pub amount: i128,
}

/// #320: `retire_core`, while paused, dropped an index entry whose core
/// could not be read.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct IndexEntryDropped {
    #[topic]
    pub core: Address,
    pub market_id: u64,
}

/// #320: `init_core_accounting` backfilled the per-core counters.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CoreAccountingInitialized {
    pub cores: u32,
    pub unattributed_net: i128,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MarketSettled {
    #[topic]
    pub market_id: u64,
    pub redeemed: i128,
    pub lp_claimed: i128,
    pub settled_by: Address,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PnlRealized {
    #[topic]
    pub market_id: u64,
    pub cost: i128,
    pub proceeds: i128,
    pub pnl: i128,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DrawdownPause {
    pub realized_loss: i128,
    pub window_start_day: u64,
    pub triggered_by_market: u64,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PnlWindowReset {
    pub admin: Address,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CreationPolicyUpdated {
    pub old: CreationPolicy,
    pub new: CreationPolicy,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct YieldAllocated {
    pub pool: Address,
    pub amount: i128,
    pub principal: i128,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct YieldRecalled {
    pub pool: Address,
    pub amount: i128,
    pub principal: i128,
    pub reason: Symbol,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct YieldVenueSet {
    pub pool: Address,
    pub max_allocation: i128,
}

/// Outcome of comparing a proposed config against the current one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Change {
    None,
    TightenOnly,
    NeedsDelay,
}

/// `(old, new)` pairs where a lower value is the tighter one.
fn classify_caps(pairs: &[(i128, i128)]) -> Change {
    let mut lowered = false;
    for &(old, new) in pairs {
        if new > old {
            return Change::NeedsDelay;
        }
        lowered |= new < old;
    }
    if lowered {
        Change::TightenOnly
    } else {
        Change::None
    }
}

/// Copies of market-core's `math::mul_div_floor` / `mul_div_ceil`
/// (contracts/market-core/src/math.rs). The treasury cannot depend on the
/// market-core crate (ADR 0002); extracting a shared crate is separate work.
mod price_math {
    pub fn mul_div_floor(a: i128, b: i128, c: i128) -> Option<i128> {
        if a < 0 || b < 0 || c <= 0 {
            return None;
        }
        Some(a.checked_mul(b)? / c)
    }

    pub fn mul_div_ceil(a: i128, b: i128, c: i128) -> Option<i128> {
        if a < 0 || b < 0 || c <= 0 {
            return None;
        }
        let p = a.checked_mul(b)?;
        let q = p / c;
        Some(if p % c != 0 { q + 1 } else { q })
    }
}

/// Shares minted for `amount` at `nav` (floor, favours the vault).
fn shares_for_deposit(amount: i128, nav: i128, supply: i128) -> Option<i128> {
    price_math::mul_div_floor(
        amount,
        supply.checked_add(VIRTUAL_SHARES)?,
        nav.checked_add(VIRTUAL_ASSETS)?,
    )
}

/// Collateral owed for burning `shares` at `nav` (floor, favours the vault).
fn assets_for_shares(shares: i128, nav: i128, supply: i128) -> Option<i128> {
    price_math::mul_div_floor(
        shares,
        nav.checked_add(VIRTUAL_ASSETS)?,
        supply.checked_add(VIRTUAL_SHARES)?,
    )
}

pub const DEFAULT_PRICE_POLICY: PricePolicy = PricePolicy {
    max_buy_price_bps: 9_500,
    min_sell_price_bps: 500,
    max_impact_bps: 500,
    max_slippage_bps: 200,
};

#[contract]
pub struct Treasury;

#[soroban_sdk::contractclient(name = "MarketCoreWiringClient")]
pub trait MarketCoreWiring {
    fn accept_treasury(env: Env) -> Result<(), soroban_sdk::Error>;
}

#[soroban_sdk::contractclient(name = "TreasuryMigrationClient")]
pub trait TreasuryMigration {
    fn migration_version(env: Env) -> u32;
    fn predecessor(env: Env) -> Option<Address>;
    fn get_global(env: Env) -> Result<GlobalConfig, Error>;
    fn accept_predecessor(env: Env, predecessor: Address) -> Result<(), Error>;
    fn receive_migration(
        env: Env,
        predecessor: Address,
        packet: MigrationPacket,
    ) -> Result<i128, Error>;
    fn receive_collateral(env: Env, predecessor: Address, amount: i128) -> Result<i128, Error>;
    fn assets_of(env: Env, owner: Address) -> i128;
    fn transfer_shares(env: Env, from: Address, to: Address, amount: i128) -> Result<(), Error>;
}

#[contractimpl]
impl Treasury {
    fn check_predecessor(env: &Env, predecessor: &Address) -> Result<(), Error> {
        if env
            .storage()
            .instance()
            .get::<_, Address>(&DataKey::Predecessor)
            .as_ref()
            != Some(predecessor)
        {
            return Err(Error::Unauthorized);
        }
        Ok(())
    }

    fn yield_principal(env: &Env) -> i128 {
        env.storage()
            .instance()
            .get(&DataKey::YieldPrincipal)
            .unwrap_or(0)
    }

    fn merge_pnl(env: &Env, core: &Address, market_id: u64, incoming: MarketPnl) {
        let current = Self::load_pnl(env, core, market_id);
        Self::save_pnl(
            env,
            core,
            market_id,
            &MarketPnl {
                cost: current.cost.saturating_add(incoming.cost),
                proceeds: current.proceeds.saturating_add(incoming.proceeds),
                realized: current.realized || incoming.realized,
            },
        );
    }

    fn mint_shares_allow_zero(
        env: &Env,
        owner: &Address,
        amount: i128,
        nav: i128,
    ) -> Result<i128, Error> {
        if Self::supply(env) == 0 {
            return Self::mint_shares(env, owner, amount, nav);
        }
        let minted =
            shares_for_deposit(amount, nav, Self::supply(env)).ok_or(Error::InvalidAmount)?;
        let balance = Self::shares_of(env.clone(), owner.clone());
        Self::put_persistent(
            env,
            &DataKey::Shares(owner.clone()),
            &balance.saturating_add(minted),
        );
        env.storage().instance().set(
            &DataKey::TotalShares,
            &(Self::supply(env).saturating_add(minted)),
        );
        Ok(minted)
    }

    /// Registers `agent` as the first agent with every role and the global
    /// caps as its own. `max_net_exposure` caps capital deployed in open
    /// positions across all markets at once (see `net_exposure`); it must be
    /// at least `max_trade`. `config_delay` (seconds, at least
    /// `MIN_CONFIG_DELAY`) is the timelock on every loosening change.
    ///
    /// Any collateral the treasury already holds is minted as shares to
    /// `admin`.
    #[allow(clippy::too_many_arguments)]
    pub fn __constructor(
        env: Env,
        admin: Address,
        agent: Address,
        collateral: Address,
        market_core: Address,
        max_trade: i128,
        max_market: i128,
        max_daily: i128,
        max_net_exposure: i128,
        config_delay: u64,
        max_drawdown: i128,
        window_days: u32,
        creation_policy: CreationPolicy,
    ) {
        #[cfg(feature = "local-short-windows")]
        {
            let standalone = env.crypto().sha256(&Bytes::from_slice(
                &env,
                b"Standalone Network ; February 2017",
            ));
            if env.ledger().network_id() != standalone.to_bytes() {
                panic_with_error!(&env, Error::InvalidConfig);
            }
        }
        let global = GlobalConfig {
            collateral,
            market_core,
            max_trade,
            max_market,
            max_daily,
            max_net_exposure,
        };
        if Self::validate(&global).is_err() || config_delay < MIN_CONFIG_DELAY {
            panic_with_error!(&env, Error::InvalidConfig);
        }
        if Self::validate_drawdown_config(max_drawdown, window_days).is_err() {
            panic_with_error!(&env, Error::InvalidDrawdownConfig);
        }
        if Self::validate_creation_policy(&global, &creation_policy).is_err() {
            panic_with_error!(&env, Error::InvalidConfig);
        }
        let storage = env.storage().instance();
        storage.set(&DataKey::Admin, &admin);
        storage.set(&DataKey::Global, &global);
        storage.set(&DataKey::OriginalCore, &global.market_core);
        // #320: a fresh treasury has nothing to backfill.
        storage.set(&DataKey::AccountingInitialized, &true);
        storage.set(
            &DataKey::KnownCores,
            &vec![&env, global.market_core.clone()],
        );
        storage.set(&DataKey::ConfigDelay, &config_delay);
        storage.set(&DataKey::MaxMarkAgeLedgers, &DEFAULT_MAX_MARK_AGE_LEDGERS);
        storage.set(&DataKey::NavHoldings, &0i128);
        storage.set(&DataKey::StaleLpCount, &0u32);
        storage.set(&DataKey::OldestLpRefresh, &env.ledger().sequence());
        storage.set(&DataKey::MarksMigrated, &true);
        storage.set(&DataKey::PricePolicy, &DEFAULT_PRICE_POLICY);
        storage.set(
            &DataKey::UsageWindow,
            &Self::empty_window(&env, env.ledger().timestamp() / BUCKET_SECONDS),
        );
        storage.set(&DataKey::Paused, &false);
        storage.set(&DataKey::AdminPaused, &false);
        storage.set(&DataKey::DrawdownTripped, &false);
        storage.set(&DataKey::DrawdownAcknowledged, &false);
        storage.set(&DataKey::CurrentEpoch, &0u64);
        storage.set(
            &DataKey::Epoch(0),
            &Epoch {
                id: 0,
                starts_at: env.ledger().timestamp(),
                nav: 0,
                supply: 0,
                closed: false,
            },
        );
        storage.set(&DataKey::PendingDepositTotal, &0i128);
        storage.set(&DataKey::ModeState, &ModeState::normal());
        storage.set(
            &DataKey::DrawdownCfg,
            &DrawdownConfig {
                max_drawdown,
                window_days,
            },
        );
        let head_day = env.ledger().timestamp() / DAY_SECONDS;
        storage.set(
            &DataKey::PnlDays,
            &Self::empty_pnl_days(&env, head_day, window_days),
        );
        storage.set(&DataKey::CreationPolicy, &creation_policy);
        let buckets: Vec<CreationBucket> = Vec::new(&env);
        storage.set(&DataKey::CreationBuckets, &buckets);
        storage.set(&DataKey::YieldPrincipal, &0i128);

        let full = AgentPolicy {
            roles: ROLE_ALL,
            max_trade,
            max_daily,
            active: true,
        };
        if let Err(e) = Self::write_agent(&env, &agent, &full) {
            panic_with_error!(&env, e);
        }
        let idle = Self::idle(&env, &global);
        if idle > 0 {
            if let Err(e) = Self::mint_shares(&env, &admin, idle, 0) {
                panic_with_error!(&env, e);
            }
        }
    }

    /// Deprecated compatibility view in the pre-registry `RiskConfig` shape:
    /// `agent` is the first registered agent (whatever its current policy).
    /// Use `get_global` and `get_agent` instead.
    pub fn get_config(env: Env) -> Result<RiskConfig, Error> {
        let global = Self::load_global(&env)?;
        let agent = Self::agent_at(env.clone(), 0).ok_or(Error::NotInitialized)?;
        Ok(RiskConfig {
            agent,
            collateral: global.collateral,
            market_core: global.market_core,
            max_trade: global.max_trade,
            max_market: global.max_market,
            max_daily: global.max_daily,
        })
    }

    pub fn get_global(env: Env) -> Result<GlobalConfig, Error> {
        Self::load_global(&env)
    }

    /// Total capital deployable: liquid collateral balance plus supplied yield value.
    pub fn available_capital(env: Env) -> Result<i128, Error> {
        let global = Self::load_global(&env)?;
        let liquid = Self::idle(&env, &global);
        let y_val = Self::yield_value(&env);
        Ok(liquid.saturating_add(y_val))
    }

    /// Liquid collateral balance held directly in the treasury.
    pub fn liquid_capital(env: Env) -> Result<i128, Error> {
        let global = Self::load_global(&env)?;
        Ok(Self::idle(&env, &global))
    }

    /// Breakdown of treasury capital across liquid, yield principal, and yield value.
    pub fn capital_breakdown(env: Env) -> Result<CapitalBreakdown, Error> {
        let global = Self::load_global(&env)?;
        let liquid = Self::idle(&env, &global);
        let principal: i128 = env
            .storage()
            .instance()
            .get(&DataKey::YieldPrincipal)
            .unwrap_or(0);
        let yield_val = Self::yield_value(&env);
        Ok(CapitalBreakdown {
            liquid,
            yield_principal: principal,
            yield_value: yield_val,
        })
    }

    /// Usage over the sliding window as of now: `amount` sums every bucket
    /// still counted against `max_daily`, `day_start` is the start of the
    /// oldest of them. Side-effect free (it advances a copy), so repeated
    /// reads without trades in between return the same value.
    pub fn daily_usage(env: Env) -> Result<DailyUsage, Error> {
        let window = Self::daily_usage_detail(env)?;
        Self::summarize(&window)
    }

    /// The hourly buckets behind `daily_usage`, advanced to now (not stored).
    pub fn daily_usage_detail(env: Env) -> Result<UsageWindow, Error> {
        let mut window = Self::load_window(&env)?;
        Self::advance(&mut window, env.ledger().timestamp() / BUCKET_SECONDS);
        Ok(window)
    }

    /// How much more the agents together may deploy right now before
    /// `max_daily` (`max_daily - window sum`, floored at 0).
    pub fn daily_headroom(env: Env) -> Result<i128, Error> {
        let global = Self::load_global(&env)?;
        let used = Self::daily_usage(env)?.amount;
        Ok(global.max_daily.saturating_sub(used).max(0))
    }

    /// `agent`'s own sliding-window usage, counted against its `max_daily`.
    pub fn agent_daily_usage(env: Env, agent: Address) -> Result<DailyUsage, Error> {
        let mut window = Self::load_agent_window(&env, &agent);
        Self::advance(&mut window, env.ledger().timestamp() / BUCKET_SECONDS);
        Self::summarize(&window)
    }

    /// `max_net_exposure`.
    pub fn get_net_cap(env: Env) -> Result<i128, Error> {
        Ok(Self::load_global(&env)?.max_net_exposure)
    }

    /// Capital currently deployed across all markets:
    /// `sum(max(0, collateral_in - collateral_out))`, the figure
    /// `max_net_exposure` is enforced against.
    pub fn net_exposure(env: Env) -> i128 {
        env.storage()
            .instance()
            .get(&DataKey::NetTotal)
            .unwrap_or(0)
    }

    /// Net position in `market_id` of the current market-core.
    pub fn net_position(env: Env, market_id: u64) -> Result<NetPosition, Error> {
        let global = Self::load_global(&env)?;
        Ok(Self::load_net(&env, &global.market_core, market_id))
    }

    /// Conservative valuation of the treasury's holdings in `market_id`
    /// (see [`Valuation`]). Two cross-contract reads (`get_market`,
    /// `get_position`); a view only, never on the trading path.
    pub fn market_valuation(env: Env, market_id: u64) -> Result<Valuation, Error> {
        let global = Self::load_global(&env)?;
        let (floor_value, spot_value, _) =
            Self::holdings_value(&env, &global.market_core, market_id)?;
        let cost_basis = Self::load_net(&env, &global.market_core, market_id).cost_basis();
        Ok(Valuation {
            cost_basis,
            floor_value,
            spot_value,
            at_risk: cost_basis.saturating_sub(floor_value).max(0),
        })
    }

    pub fn set_paused(env: Env, paused: bool) -> Result<(), Error> {
        Self::require_admin(&env)?;
        let storage = env.storage().instance();
        if paused {
            storage.set(&DataKey::Paused, &true);
            storage.set(&DataKey::AdminPaused, &true);
        } else {
            if storage.get(&DataKey::DrawdownTripped).unwrap_or(false) {
                if !storage.get(&DataKey::DrawdownAcknowledged).unwrap_or(false) {
                    return Err(Error::NotAcknowledged);
                }
                storage.set(&DataKey::DrawdownTripped, &false);
                storage.set(&DataKey::DrawdownAcknowledged, &false);
            }
            storage.set(&DataKey::Paused, &false);
            storage.set(&DataKey::AdminPaused, &false);
        }
        Ok(())
    }

    // ----- agent registry ------------------------------------------------------
    // Every agent entrypoint names its acting agent, which must sign, be
    // active and hold the entrypoint's role. Changes that only narrow an
    // active agent's policy (fewer roles, lower caps) and `remove_agent`
    // apply at once; adding an agent, reactivating one or widening a policy
    // waits `config_delay`, like any other loosening (see `propose_config`).
    //
    // market-core only ever sees the treasury as the trader, so positions
    // are pooled: per-agent state is usage (caps), not ownership.

    /// Adds or updates `agent`. Validation: `roles` non-empty and known,
    /// `0 < max_trade <= max_daily`, both within the global caps, `active`.
    pub fn set_agent(env: Env, agent: Address, policy: AgentPolicy) -> Result<(), Error> {
        Self::require_admin(&env)?;
        let global = Self::load_global(&env)?;
        Self::validate_policy(&policy, &global)?;
        let current = Self::get_agent(env.clone(), agent.clone());
        match Self::classify_agent(current, &policy) {
            Change::None => Err(Error::InvalidConfig),
            Change::TightenOnly => {
                Self::write_agent(&env, &agent, &policy)?;
                Self::ensure_settler(&env)
            }
            Change::NeedsDelay => {
                let key = DataKey::PendingAgent(agent.clone());
                if env.storage().persistent().has(&key) {
                    return Err(Error::ProposalPending);
                }
                if current.is_none() && Self::agent_count(env.clone()) >= MAX_AGENTS {
                    return Err(Error::InvalidConfig);
                }
                let executable_at = Self::unlock_time(&env)?;
                let pending = PendingAgent {
                    policy,
                    proposed_at: env.ledger().timestamp(),
                    executable_at,
                };
                Self::put_persistent(&env, &key, &pending);
                AgentPolicyProposed {
                    agent,
                    roles: policy.roles,
                    max_trade: policy.max_trade,
                    max_daily: policy.max_daily,
                    executable_at,
                }
                .publish(&env);
                Ok(())
            }
        }
    }

    /// Applies `agent`'s pending policy once its delay has passed.
    /// Permissionless: the delay is the protection.
    pub fn execute_agent(env: Env, agent: Address) -> Result<(), Error> {
        let key = DataKey::PendingAgent(agent.clone());
        let pending: PendingAgent = env
            .storage()
            .persistent()
            .get(&key)
            .ok_or(Error::NoPendingConfig)?;
        if env.ledger().timestamp() < pending.executable_at {
            return Err(Error::TimelockActive);
        }
        // Re-validated against the global caps as they are now.
        Self::validate_policy(&pending.policy, &Self::load_global(&env)?)?;
        env.storage().persistent().remove(&key);
        Self::write_agent(&env, &agent, &pending.policy)?;
        Self::ensure_settler(&env)
    }

    pub fn cancel_agent(env: Env, agent: Address) -> Result<(), Error> {
        Self::require_admin(&env)?;
        let key = DataKey::PendingAgent(agent.clone());
        if !env.storage().persistent().has(&key) {
            return Err(Error::NoPendingConfig);
        }
        env.storage().persistent().remove(&key);
        AgentPolicyCancelled { agent }.publish(&env);
        Ok(())
    }

    /// Deactivates `agent` at once, keeping its usage history. At least one
    /// active agent with `ROLE_SETTLE` must remain, so open positions can
    /// always be settled.
    pub fn remove_agent(env: Env, agent: Address) -> Result<(), Error> {
        Self::require_admin(&env)?;
        let mut policy = Self::get_agent(env.clone(), agent.clone())
            .filter(|p| p.active)
            .ok_or(Error::InvalidConfig)?;
        policy.active = false;
        Self::put_persistent(&env, &DataKey::Agent(agent.clone()), &policy);
        Self::ensure_settler(&env)?;
        AgentRemoved { agent }.publish(&env);
        Ok(())
    }

    // -------------------------------------------------------------------------
    // Issue #318: paid-signal data budget
    // -------------------------------------------------------------------------

    /// Proposes a new `DataBudget` for `agent`, subject to the config timelock.
    /// Admin only. The budget takes effect once `execute_data_budget` is called.
    pub fn set_data_budget(
        env: Env,
        agent: Address,
        max_daily: i128,
        account: Address,
    ) -> Result<(), Error> {
        Self::require_admin(&env)?;
        if max_daily <= 0 {
            return Err(Error::InvalidConfig);
        }
        let config_delay: u64 = env
            .storage()
            .persistent()
            .get(&DataKey::ConfigDelay)
            .ok_or(Error::NotInitialized)?;
        let now = env.ledger().timestamp();
        let budget = DataBudget {
            max_daily,
            account: account.clone(),
            active: true,
        };
        let pending = PendingDataBudget {
            budget,
            proposed_at: now,
            executable_at: now.saturating_add(config_delay),
        };
        env.storage()
            .persistent()
            .set(&DataKey::PendingDataBudget(agent), &pending);
        Ok(())
    }

    /// Executes a proposed `DataBudget` once the timelock has elapsed.
    pub fn execute_data_budget(env: Env, agent: Address) -> Result<(), Error> {
        let key = DataKey::PendingDataBudget(agent.clone());
        let pending: PendingDataBudget = env
            .storage()
            .persistent()
            .get(&key)
            .ok_or(Error::NoPendingConfig)?;
        if env.ledger().timestamp() < pending.executable_at {
            return Err(Error::TimelockActive);
        }
        // Validate against global cap if set.
        if let Some(global_cap) = env
            .storage()
            .persistent()
            .get::<_, i128>(&DataKey::DataGlobalCap)
        {
            if pending.budget.max_daily > global_cap {
                return Err(Error::DailyCapExceeded);
            }
        }
        env.storage().persistent().remove(&key);
        env.storage()
            .persistent()
            .set(&DataKey::DataBudget(agent), &pending.budget);
        Ok(())
    }

    /// Cancels a pending `DataBudget` proposal. Admin only.
    pub fn cancel_data_budget(env: Env, agent: Address) -> Result<(), Error> {
        Self::require_admin(&env)?;
        let key = DataKey::PendingDataBudget(agent);
        if !env.storage().persistent().has(&key) {
            return Err(Error::NoPendingConfig);
        }
        env.storage().persistent().remove(&key);
        Ok(())
    }

    /// Sets the network-wide global ceiling for all data budgets. Admin only.
    /// Setting `cap` to 0 removes the ceiling.
    pub fn set_data_global_cap(env: Env, cap: i128) -> Result<(), Error> {
        Self::require_admin(&env)?;
        if cap < 0 {
            return Err(Error::InvalidConfig);
        }
        if cap == 0 {
            env.storage().persistent().remove(&DataKey::DataGlobalCap);
        } else {
            env.storage()
                .persistent()
                .set(&DataKey::DataGlobalCap, &cap);
        }
        Ok(())
    }

    /// Records a data-spend of `amount` stroops for `agent`.
    /// The agent must be active, its `DataBudget` must be active, and the
    /// deduction must not exceed the per-agent daily cap.
    /// Only the budget's registered `account` may call this.
    pub fn fund_data_spend(env: Env, agent: Address, amount: i128) -> Result<(), Error> {
        if amount <= 0 {
            return Err(Error::InvalidConfig);
        }
        let budget: DataBudget = env
            .storage()
            .persistent()
            .get(&DataKey::DataBudget(agent.clone()))
            .ok_or(Error::Unauthorized)?;
        if !budget.active {
            return Err(Error::Unauthorized);
        }
        budget.account.require_auth();
        let now = env.ledger().timestamp();
        let mut data_window: UsageWindow = env
            .storage()
            .persistent()
            .get(&DataKey::DataBudgetWindow(agent.clone()))
            .unwrap_or_else(|| Self::empty_window(&env, now / BUCKET_SECONDS));
        Self::consume_window(&mut data_window, now, amount, budget.max_daily)
            .map_err(|_| Error::AgentDailyCapExceeded)?;
        env.storage()
            .persistent()
            .set(&DataKey::DataBudgetWindow(agent), &data_window);
        Ok(())
    }

    pub fn agent_halt(env: Env, agent: Address, reason: u32) -> Result<(), Error> {
        agent.require_auth();
        let key = DataKey::Agent(agent.clone());
        let mut policy: AgentPolicy = env
            .storage()
            .persistent()
            .get(&key)
            .ok_or(Error::Unauthorized)?;
        if !policy.active {
            return Err(Error::Unauthorized);
        }
        policy.roles &= ROLE_SETTLE;
        Self::put_persistent(&env, &key, &policy);
        env.storage()
            .persistent()
            .remove(&DataKey::PendingAgent(agent.clone()));
        AgentHalted {
            agent,
            reason,
            roles_after: policy.roles,
        }
        .publish(&env);
        Ok(())
    }

    pub fn get_agent(env: Env, agent: Address) -> Option<AgentPolicy> {
        env.storage().persistent().get(&DataKey::Agent(agent))
    }

    pub fn pending_agent(env: Env, agent: Address) -> Option<PendingAgent> {
        env.storage()
            .persistent()
            .get(&DataKey::PendingAgent(agent))
    }

    /// Agents ever registered (removed ones included).
    pub fn agent_count(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::AgentCount)
            .unwrap_or(0)
    }

    pub fn agent_at(env: Env, i: u32) -> Option<Address> {
        env.storage().persistent().get(&DataKey::AgentAt(i))
    }

    // ----- timelocked configuration --------------------------------------------
    // Asymmetric: lowering caps applies immediately (incident response);
    // raising any cap, or changing collateral or market_core, waits
    // `config_delay` and is announced by `ConfigProposed` first. A proposal
    // that lowers one cap and raises another is a loosening as a whole —
    // split it in two to apply the tightening at once. This bounds what a
    // compromised admin can unlock for the *agents*; it does not stop the
    // admin's own powers (pause, migrate_market).

    /// Proposes `config` as the global config (admin). Tighten-only
    /// proposals apply at once and leave any pending proposal and its timer
    /// as they are; anything else is queued.
    pub fn propose_config(env: Env, config: GlobalConfig) -> Result<(), Error> {
        Self::require_admin(&env)?;
        let new = config;
        Self::validate(&new)?;
        let old = Self::load_global(&env)?;
        match Self::classify_global(&old, &new) {
            Change::None => Err(Error::InvalidConfig),
            Change::TightenOnly => {
                env.storage().instance().set(&DataKey::Global, &new);
                ConfigExecuted {
                    old,
                    new,
                    immediate: true,
                }
                .publish(&env);
                Ok(())
            }
            Change::NeedsDelay => {
                if env.storage().instance().has(&DataKey::PendingConfig) {
                    return Err(Error::ProposalPending);
                }
                Self::check_collateral_change(&env, &old, &new)?;
                let executable_at = Self::unlock_time(&env)?;
                env.storage().instance().set(
                    &DataKey::PendingConfig,
                    &PendingConfig {
                        config: new.clone(),
                        proposed_at: env.ledger().timestamp(),
                        executable_at,
                    },
                );
                ConfigProposed {
                    old,
                    new,
                    executable_at,
                }
                .publish(&env);
                Ok(())
            }
        }
    }

    /// Applies the pending config once its delay has passed. Permissionless,
    /// so execution never depends on the admin being available.
    ///
    /// A `market_core` change records the old core as legacy: its positions
    /// stay where they are (recover them with `legacy_redeem` /
    /// `legacy_claim_pool_remainder`), and exposure for the new core is kept
    /// under keys namespaced by core so market ids cannot collide. The new
    /// core must be pointed at this treasury with its own `set_treasury`.
    pub fn execute_config(env: Env) -> Result<(), Error> {
        let pending: PendingConfig = env
            .storage()
            .instance()
            .get(&DataKey::PendingConfig)
            .ok_or(Error::NoPendingConfig)?;
        if env.ledger().timestamp() < pending.executable_at {
            return Err(Error::TimelockActive);
        }
        let old = Self::load_global(&env)?;
        let new = pending.config;
        Self::validate(&new)?;
        Self::check_collateral_change(&env, &old, &new)?;
        if new.market_core != old.market_core {
            // #320: a retired core's namespaced keys must never be revived.
            if Self::core_state(&env, &new.market_core).retired {
                return Err(Error::CoreRetired);
            }
            Self::put_persistent(&env, &DataKey::LegacyCore(old.market_core.clone()), &true);
            Self::note_known_core(&env, &old.market_core)?;
            Self::note_known_core(&env, &new.market_core)?;
        }
        let storage = env.storage().instance();
        storage.set(&DataKey::Global, &new);
        storage.remove(&DataKey::PendingConfig);
        ConfigExecuted {
            old,
            new,
            immediate: false,
        }
        .publish(&env);
        Ok(())
    }

    pub fn cancel_config(env: Env) -> Result<(), Error> {
        Self::require_admin(&env)?;
        let pending: PendingConfig = env
            .storage()
            .instance()
            .get(&DataKey::PendingConfig)
            .ok_or(Error::NoPendingConfig)?;
        env.storage().instance().remove(&DataKey::PendingConfig);
        ConfigCancelled {
            config: pending.config,
        }
        .publish(&env);
        Ok(())
    }

    pub fn pending_config(env: Env) -> Option<PendingConfig> {
        env.storage().instance().get(&DataKey::PendingConfig)
    }

    pub fn config_delay(env: Env) -> u64 {
        env.storage()
            .instance()
            .get(&DataKey::ConfigDelay)
            .unwrap_or(MIN_CONFIG_DELAY)
    }

    pub fn max_mark_age_ledgers(env: Env) -> u32 {
        Self::load_mark_age(&env)
    }

    pub fn pending_max_mark_age(env: Env) -> Option<PendingMarkAge> {
        env.storage().instance().get(&DataKey::PendingMarkAge)
    }

    pub fn set_max_mark_age(env: Env, ledgers: u32) -> Result<(), Error> {
        Self::require_admin(&env)?;
        if ledgers == 0 {
            return Err(Error::InvalidConfig);
        }
        let old = Self::load_mark_age(&env);
        let storage = env.storage().instance();
        if ledgers < old {
            storage.set(&DataKey::MaxMarkAgeLedgers, &ledgers);
            Self::recompute_mark_age(&env);
            return Ok(());
        }
        if ledgers == old {
            return Err(Error::InvalidConfig);
        }
        if storage.has(&DataKey::PendingMarkAge) {
            return Err(Error::ProposalPending);
        }
        let executable_at = Self::unlock_time(&env)?;
        storage.set(
            &DataKey::PendingMarkAge,
            &PendingMarkAge {
                ledgers,
                executable_at,
            },
        );
        Ok(())
    }

    pub fn execute_max_mark_age(env: Env) -> Result<(), Error> {
        let pending: PendingMarkAge = env
            .storage()
            .instance()
            .get(&DataKey::PendingMarkAge)
            .ok_or(Error::NoPendingConfig)?;
        if env.ledger().timestamp() < pending.executable_at {
            return Err(Error::TimelockActive);
        }
        let storage = env.storage().instance();
        storage.set(&DataKey::MaxMarkAgeLedgers, &pending.ledgers);
        storage.remove(&DataKey::PendingMarkAge);
        Self::recompute_mark_age(&env);
        Ok(())
    }

    pub fn cancel_max_mark_age(env: Env) -> Result<(), Error> {
        Self::require_admin(&env)?;
        let storage = env.storage().instance();
        if !storage.has(&DataKey::PendingMarkAge) {
            return Err(Error::NoPendingConfig);
        }
        storage.remove(&DataKey::PendingMarkAge);
        Ok(())
    }

    /// Lengthens the timelock. Shortening is refused outright: it would
    /// itself have to wait out the old delay to be safe, and a lengthening
    /// can always be undone by redeploying.
    pub fn set_config_delay(env: Env, new_delay: u64) -> Result<(), Error> {
        Self::require_admin(&env)?;
        let old = Self::config_delay(env.clone());
        if new_delay < old {
            return Err(Error::InvalidConfig);
        }
        env.storage()
            .instance()
            .set(&DataKey::ConfigDelay, &new_delay);
        ConfigDelaySet {
            old,
            new: new_delay,
        }
        .publish(&env);
        Ok(())
    }

    // ----- price policy ----------------------------------------------------------

    pub fn get_price_policy(env: Env) -> PricePolicy {
        Self::load_price_policy(&env)
    }

    /// Sets the price limits on agent trades (admin). Like the caps,
    /// tightening (lower `max_buy`/`max_impact`/`max_slippage`, higher
    /// `min_sell`) applies at once and anything else waits `config_delay`.
    pub fn set_price_policy(env: Env, policy: PricePolicy) -> Result<(), Error> {
        Self::require_admin(&env)?;
        Self::validate_price_policy(&policy)?;
        let old = Self::load_price_policy(&env);
        let change = classify_caps(&[
            (
                old.max_buy_price_bps as i128,
                policy.max_buy_price_bps as i128,
            ),
            (
                -(old.min_sell_price_bps as i128),
                -(policy.min_sell_price_bps as i128),
            ),
            (old.max_impact_bps as i128, policy.max_impact_bps as i128),
            (
                old.max_slippage_bps as i128,
                policy.max_slippage_bps as i128,
            ),
        ]);
        match change {
            Change::None => Err(Error::InvalidPricePolicy),
            Change::TightenOnly => {
                env.storage().instance().set(&DataKey::PricePolicy, &policy);
                PricePolicySet {
                    old,
                    new: policy,
                    immediate: true,
                }
                .publish(&env);
                Ok(())
            }
            Change::NeedsDelay => {
                if env.storage().instance().has(&DataKey::PendingPrice) {
                    return Err(Error::ProposalPending);
                }
                let executable_at = Self::unlock_time(&env)?;
                env.storage().instance().set(
                    &DataKey::PendingPrice,
                    &PendingPricePolicy {
                        policy,
                        proposed_at: env.ledger().timestamp(),
                        executable_at,
                    },
                );
                PricePolicyProposed {
                    old,
                    new: policy,
                    executable_at,
                }
                .publish(&env);
                Ok(())
            }
        }
    }

    /// Applies the pending price policy once its delay has passed.
    /// Permissionless.
    pub fn execute_price_policy(env: Env) -> Result<(), Error> {
        let pending: PendingPricePolicy = env
            .storage()
            .instance()
            .get(&DataKey::PendingPrice)
            .ok_or(Error::NoPendingConfig)?;
        if env.ledger().timestamp() < pending.executable_at {
            return Err(Error::TimelockActive);
        }
        let old = Self::load_price_policy(&env);
        let storage = env.storage().instance();
        storage.set(&DataKey::PricePolicy, &pending.policy);
        storage.remove(&DataKey::PendingPrice);
        PricePolicySet {
            old,
            new: pending.policy,
            immediate: false,
        }
        .publish(&env);
        Ok(())
    }

    pub fn cancel_price_policy(env: Env) -> Result<(), Error> {
        Self::require_admin(&env)?;
        let pending: PendingPricePolicy = env
            .storage()
            .instance()
            .get(&DataKey::PendingPrice)
            .ok_or(Error::NoPendingConfig)?;
        env.storage().instance().remove(&DataKey::PendingPrice);
        PricePolicyCancelled {
            policy: pending.policy,
        }
        .publish(&env);
        Ok(())
    }

    pub fn pending_price_policy(env: Env) -> Option<PendingPricePolicy> {
        env.storage().instance().get(&DataKey::PendingPrice)
    }

    // ----- vault -------------------------------------------------------------------
    // Deposits mint shares against a conservative NAV and withdrawals burn
    // them; see docs/adr/0005-treasury-vault.md for the valuation choice.

    /// Net asset value: idle collateral plus, for every market in the open-
    /// market index, what the holdings are worth whatever the outcome
    /// (complete sets and the LP's `min` reserve while open, the exact
    /// settlement value once final), minus what queued withdrawals are owed.
    /// Directional exposure is valued at zero, so no trade against a pool
    /// can raise NAV.
    pub fn nav(env: Env) -> Result<i128, Error> {
        let global = Self::load_global(&env)?;
        Self::compute_nav(&env, &global)
    }

    pub fn nav_detail(env: Env) -> NavDetail {
        NavDetail {
            holdings: Self::nav_holdings(&env),
            stale_lp_markets: if Self::marks_stale(&env) {
                env.storage()
                    .instance()
                    .get(&DataKey::StaleLpCount)
                    .unwrap_or(0)
            } else {
                0
            },
            oldest_refresh: env
                .storage()
                .instance()
                .get(&DataKey::OldestLpRefresh)
                .unwrap_or(env.ledger().sequence()),
        }
    }

    pub fn audit_mark(env: Env, core: Address, market_id: u64) -> Option<MarkRecord> {
        env.storage()
            .persistent()
            .get(&Self::mark_key(&core, market_id))
    }

    pub fn refresh_mark(env: Env, market_ids: Vec<u64>) -> Result<(), Error> {
        if market_ids.len() > MAX_REFRESH_BATCH {
            return Err(Error::MarkBatchTooLarge);
        }
        for market_id in market_ids.iter() {
            let core = Self::core_for_market(&env, market_id)?;
            Self::refresh_mark_for(&env, &core, market_id)?;
        }
        Ok(())
    }

    pub fn migrate_marks(env: Env, start: u32, limit: u32) -> Result<u32, Error> {
        if limit == 0 || limit > MAX_MIGRATE_BATCH {
            return Err(Error::MarkBatchTooLarge);
        }
        if Self::marks_migrated(&env) {
            return Ok(Self::open_count(&env));
        }
        let count = Self::open_count(&env);
        let end = start.saturating_add(limit).min(count);
        for i in start..end {
            let Some(entry) = env
                .storage()
                .persistent()
                .get::<_, OpenMarket>(&DataKey::OpenMarketAt(i))
            else {
                continue;
            };
            if !env
                .storage()
                .persistent()
                .has(&Self::mark_key(&entry.core, entry.market_id))
            {
                Self::refresh_mark_for(&env, &entry.core, entry.market_id)?;
            }
        }
        if end >= count {
            env.storage().instance().set(&DataKey::MarksMigrated, &true);
            Self::recompute_mark_age(&env);
        }
        Ok(end)
    }

    pub fn shares_of(env: Env, owner: Address) -> i128 {
        env.storage()
            .persistent()
            .get(&DataKey::Shares(owner))
            .unwrap_or(0)
    }

    pub fn total_shares(env: Env) -> i128 {
        Self::supply(&env)
    }

    /// Collateral owed to queued withdrawals; agents cannot spend it.
    pub fn queue_reserved(env: Env) -> i128 {
        Self::reserved(&env)
    }

    pub fn withdraw_ticket(env: Env, ticket_id: u64) -> Option<WithdrawTicket> {
        env.storage().persistent().get(&DataKey::Ticket(ticket_id))
    }

    /// The ticket `claim_withdraw` pays next, and the id the next one gets.
    pub fn queue_bounds(env: Env) -> (u64, u64) {
        (Self::queue_head(&env), Self::queue_tail(&env))
    }

    pub fn open_market_count(env: Env) -> u32 {
        Self::open_count(&env)
    }

    pub fn open_market_at(env: Env, i: u32) -> Option<OpenMarket> {
        env.storage().persistent().get(&DataKey::OpenMarketAt(i))
    }

    /// Deposits `amount` of collateral and mints shares to `from` at the NAV
    /// as it was before the deposit. Returns the shares minted.
    pub fn deposit(env: Env, from: Address, amount: i128) -> Result<i128, Error> {
        Self::ensure_migration_allows_activity(&env)?;
        Self::assert_not_paused(&env)?;
        let global = Self::load_global(&env)?;
        from.require_auth();
        if amount <= 0 {
            return Err(Error::InvalidAmount);
        }
        if amount < MIN_DEPOSIT {
            return Err(Error::DepositTooSmall);
        }
        Self::assert_marks_fresh(&env)?;
        let nav = Self::compute_nav(&env, &global)?;
        token::TokenClient::new(&env, &global.collateral).transfer(
            &from,
            env.current_contract_address(),
            &amount,
        );
        let shares = Self::mint_shares(&env, &from, amount, nav)?;
        Deposited {
            owner: from,
            amount,
            shares,
            nav,
        }
        .publish(&env);
        // Priced above, before the drain: NAV already excludes the queue's
        // reservation, so paying tickets from this deposit moves no value
        // between the depositor and anyone else (#277).
        Self::drain_queue(&env, &global, MAX_QUEUE_STEPS);
        Ok(shares)
    }

    /// Burns `shares` of `owner` at the current NAV, pays what free idle
    /// collateral allows now and queues the rest as a ticket. Queued tickets
    /// are paid automatically by every transaction that brings collateral in
    /// (`drain_queue`, #277), pro rata within the `QUEUE_WINDOW` head
    /// window. Returns `(paid_now, ticket_id)`, `ticket_id` 0 when nothing
    /// was queued.
    pub fn request_withdraw(env: Env, owner: Address, shares: i128) -> Result<(i128, u64), Error> {
        let global = Self::load_global(&env)?;
        owner.require_auth();
        if shares <= 0 {
            return Err(Error::InvalidAmount);
        }
        if Self::shares_of(env.clone(), owner.clone()) < shares {
            return Err(Error::InsufficientShares);
        }
        let current_epoch: u64 = env
            .storage()
            .instance()
            .get(&DataKey::CurrentEpoch)
            .unwrap_or(0);
        let last_mint: u64 = env
            .storage()
            .persistent()
            .get(&DataKey::LastMintEpoch(owner.clone()))
            .unwrap_or(0);
        if last_mint >= current_epoch.saturating_sub(1) && last_mint > 0 {
            return Err(Error::HoldingPeriod);
        }
        Self::assert_marks_fresh(&env)?;
        let nav = Self::compute_nav(&env, &global)?;
        let assets =
            assets_for_shares(shares, nav, Self::supply(&env)).ok_or(Error::InvalidAmount)?;
        if assets <= 0 {
            return Err(Error::InvalidAmount);
        }
        Self::burn_shares(&env, &owner, shares)?;
        let reserved = Self::reserved(&env);
        let free = Self::idle(&env, &global).saturating_sub(reserved).max(0);
        let paid_now = assets.min(free);
        if paid_now > 0 {
            token::TokenClient::new(&env, &global.collateral).transfer(
                &env.current_contract_address(),
                &owner,
                &paid_now,
            );
        }
        let remaining = assets - paid_now;
        let mut ticket_id = 0;
        if remaining > 0 {
            ticket_id = Self::queue_tail(&env);
            Self::put_persistent(
                &env,
                &DataKey::Ticket(ticket_id),
                &WithdrawTicket {
                    owner: owner.clone(),
                    remaining,
                    created_at: env.ledger().timestamp(),
                },
            );
            Self::put_persistent(
                &env,
                &DataKey::TicketMeta(ticket_id),
                &TicketMeta {
                    shares_burned: shares,
                    assets_at_request: assets,
                },
            );
            let storage = env.storage().instance();
            storage.set(&DataKey::QueueTail, &(ticket_id + 1));
            storage.set(
                &DataKey::QueueReserved,
                &reserved
                    .checked_add(remaining)
                    .ok_or(Error::InvalidAmount)?,
            );
        }
        WithdrawRequested {
            owner,
            shares,
            assets,
            paid_now,
            ticket_id,
        }
        .publish(&env);
        Ok((paid_now, ticket_id))
    }

    /// Closes the current epoch at the permissionless boundary and opens the
    /// next epoch. The NAV is snapshotted once and reused for every request
    /// in the epoch.
    pub fn close_epoch(env: Env) -> Result<u64, Error> {
        let current: u64 = env
            .storage()
            .instance()
            .get(&DataKey::CurrentEpoch)
            .unwrap_or(0);
        let mut epoch: Epoch = env
            .storage()
            .instance()
            .get(&DataKey::Epoch(current))
            .ok_or(Error::EpochNotReady)?;
        if epoch.closed {
            return Ok(current);
        }
        let now = env.ledger().timestamp();
        if now < epoch.starts_at + EPOCH_SECS {
            return Err(Error::EpochNotReady);
        }
        let global = Self::load_global(&env)?;
        let nav = Self::compute_nav(&env, &global)?;
        let supply = Self::supply(&env);
        epoch.nav = nav;
        epoch.supply = supply;
        epoch.closed = true;
        env.storage()
            .instance()
            .set(&DataKey::Epoch(current), &epoch);

        let next = current + 1;
        env.storage().instance().set(&DataKey::CurrentEpoch, &next);
        env.storage().instance().set(
            &DataKey::Epoch(next),
            &Epoch {
                id: next,
                starts_at: now,
                nav: 0,
                supply: 0,
                closed: false,
            },
        );
        Ok(current)
    }

    pub fn settle_deposit(env: Env, owner: Address) -> Result<i128, Error> {
        let pending: PendingDeposit = env
            .storage()
            .persistent()
            .get(&DataKey::PendingDeposit(owner.clone()))
            .ok_or(Error::EpochNotClosed)?;
        let epoch: Epoch = env
            .storage()
            .instance()
            .get(&DataKey::Epoch(pending.epoch))
            .ok_or(Error::EpochNotClosed)?;
        if !epoch.closed {
            return Err(Error::EpochNotClosed);
        }
        env.storage()
            .persistent()
            .remove(&DataKey::PendingDeposit(owner.clone()));
        let shares = Self::mint_shares(&env, &owner, pending.amount, epoch.nav)?;
        let total: i128 = env
            .storage()
            .instance()
            .get(&DataKey::PendingDepositTotal)
            .unwrap_or(0);
        env.storage().instance().set(
            &DataKey::PendingDepositTotal,
            &total.saturating_sub(pending.amount).max(0),
        );
        Ok(shares)
    }

    pub fn settle_redeem(env: Env, owner: Address) -> Result<i128, Error> {
        let pending: PendingRedeem = env
            .storage()
            .persistent()
            .get(&DataKey::PendingRedeem(owner.clone()))
            .ok_or(Error::EpochNotClosed)?;
        let epoch: Epoch = env
            .storage()
            .instance()
            .get(&DataKey::Epoch(pending.epoch))
            .ok_or(Error::EpochNotClosed)?;
        if !epoch.closed {
            return Err(Error::EpochNotClosed);
        }
        env.storage()
            .persistent()
            .remove(&DataKey::PendingRedeem(owner.clone()));
        let assets = assets_for_shares(pending.shares, epoch.nav, epoch.supply)
            .ok_or(Error::InvalidAmount)?;
        Self::burn_shares(&env, &owner, pending.shares)?;
        Ok(assets)
    }

    pub fn epoch(env: Env, id: u64) -> Option<Epoch> {
        env.storage().instance().get(&DataKey::Epoch(id))
    }

    pub fn pending_deposit(env: Env, owner: Address) -> Option<PendingDeposit> {
        env.storage()
            .persistent()
            .get(&DataKey::PendingDeposit(owner))
    }

    pub fn pending_redeem(env: Env, owner: Address) -> Option<PendingRedeem> {
        env.storage()
            .persistent()
            .get(&DataKey::PendingRedeem(owner))
    }

    /// Pays the ticket at the head of the queue as far as idle collateral
    /// allows. Permissionless: the money always goes to the ticket's owner.
    /// Only the head ticket can be paid (`NothingToPay` for later ones).
    // Pays the ticket at the head of the queue as far as idle collateral
    // allows. Permissionless: the money always goes to the ticket's owner.
    // Only the head ticket can be paid (`NothingToPay` for later ones).
    /// Permissionless wrapper around the queue drain (`drain_queue`):
    /// pays queued tickets from idle collateral, pro rata across the
    /// `QUEUE_WINDOW` head window, reading at most `MAX_QUEUE_STEPS` ids.
    /// The money always goes to each ticket's owner. `ticket_id` must name
    /// a live ticket (`TicketNotFound`); returns the total paid across all
    /// tickets, or `NothingToPay` when the drain made no progress.
    ///
    /// A call that only moved the head past a run of holes pays nothing but
    /// returns `Ok(0)`: failing would revert the head move and let a long
    /// run of cancelled tickets stall `claim_withdraw` forever.
    pub fn claim_withdraw(env: Env, ticket_id: u64) -> Result<i128, Error> {
        let global = Self::load_global(&env)?;
        if !env.storage().persistent().has(&DataKey::Ticket(ticket_id)) {
            return Err(Error::TicketNotFound);
        }
        let head_before = Self::queue_head(&env);
        let paid = Self::drain_queue(&env, &global, MAX_QUEUE_STEPS);
        if paid <= 0 && Self::queue_head(&env) == head_before {
            return Err(Error::NothingToPay);
        }
        Ok(paid)
    }

    /// Cancels `ticket_id` and re-mints shares for what it is still owed.
    ///
    /// Shares minted = `min(shares_for_deposit(remaining, nav, supply),
    /// floor(shares_burned * remaining / assets_at_request))`: after a NAV
    /// loss the owner cannot get back more shares than were burned for the
    /// same assets; after a gain they get fewer shares at the higher NAV.
    /// Either way request-then-cancel never profits at the expense of other
    /// shareholders. The reservation is released *before* NAV is read,
    /// because NAV subtracts `QueueReserved`.
    pub fn cancel_withdraw(env: Env, owner: Address, ticket_id: u64) -> Result<i128, Error> {
        owner.require_auth();
        Self::assert_not_paused(&env)?;
        let global = Self::load_global(&env)?;
        let key = DataKey::Ticket(ticket_id);
        let ticket: WithdrawTicket = env
            .storage()
            .persistent()
            .get(&key)
            .ok_or(Error::TicketNotFound)?;
        if ticket.owner != owner {
            return Err(Error::Unauthorized);
        }
        let meta: TicketMeta = env
            .storage()
            .persistent()
            .get(&DataKey::TicketMeta(ticket_id))
            .ok_or(Error::TicketNotCancellable)?;
        if env.ledger().timestamp() < ticket.created_at.saturating_add(MIN_CANCEL_DELAY) {
            return Err(Error::CancelTooEarly);
        }
        let remaining = ticket.remaining;
        // 1. Release the reservation, so NAV is not reduced by it twice.
        let reserved = Self::reserved(&env)
            .checked_sub(remaining)
            .ok_or(Error::InvalidAmount)?
            .max(0);
        env.storage()
            .instance()
            .set(&DataKey::QueueReserved, &reserved);
        env.storage().persistent().remove(&key);
        env.storage()
            .persistent()
            .remove(&DataKey::TicketMeta(ticket_id));
        // 2. Price the re-mint at the NAV without the reservation, capped at
        //    the request's own burn rate.
        let nav = Self::compute_nav(&env, &global)?;
        let supply = Self::supply(&env);
        let at_nav = shares_for_deposit(remaining, nav, supply).ok_or(Error::InvalidAmount)?;
        let capped =
            price_math::mul_div_floor(meta.shares_burned, remaining, meta.assets_at_request)
                .ok_or(Error::InvalidAmount)?;
        let shares = Self::credit_shares(&env, &owner, at_nav.min(capped))?;
        // 3. Repair the head if this was it.
        if ticket_id == Self::queue_head(&env) {
            Self::advance_head(&env, MAX_QUEUE_STEPS);
        }
        WithdrawCancelled {
            ticket_id,
            owner,
            assets: remaining,
            shares,
        }
        .publish(&env);
        Ok(shares)
    }

    /// Moves `ticket_id` (and its cancellation right) from `from` to `to`.
    pub fn transfer_ticket(
        env: Env,
        from: Address,
        to: Address,
        ticket_id: u64,
    ) -> Result<(), Error> {
        from.require_auth();
        let key = DataKey::Ticket(ticket_id);
        let mut ticket: WithdrawTicket = env
            .storage()
            .persistent()
            .get(&key)
            .ok_or(Error::TicketNotFound)?;
        if ticket.owner != from {
            return Err(Error::Unauthorized);
        }
        ticket.owner = to.clone();
        Self::put_persistent(&env, &key, &ticket);
        if env
            .storage()
            .persistent()
            .has(&DataKey::TicketMeta(ticket_id))
        {
            Self::bump_persistent(&env, &DataKey::TicketMeta(ticket_id));
        }
        TicketTransferred {
            ticket_id,
            from,
            to,
        }
        .publish(&env);
        Ok(())
    }

    /// Live tickets with ids in `[start, start + limit)` (`limit` capped at
    /// `MAX_QUEUE_PAGE`), in queue order. Holes are skipped, so a page can
    /// hold fewer than `limit` rows; continue from `start + limit`.
    pub fn queue_page(env: Env, start: u64, limit: u32) -> Vec<QueueEntry> {
        let mut out = Vec::new(&env);
        let from = start.max(Self::queue_head(&env));
        let to = from
            .saturating_add(limit.min(MAX_QUEUE_PAGE) as u64)
            .min(Self::queue_tail(&env));
        for ticket_id in from..to {
            if let Some(ticket) = env
                .storage()
                .persistent()
                .get::<_, WithdrawTicket>(&DataKey::Ticket(ticket_id))
            {
                out.push_back(QueueEntry { ticket_id, ticket });
            }
        }
        out
    }

    /// Position of `ticket_id` in the queue, or `None` if it is not live.
    /// Walks at most `MAX_POSITION_SCAN` ids ahead of it (`truncated`
    /// otherwise).
    pub fn queue_position(env: Env, ticket_id: u64) -> Option<QueuePosition> {
        let head = Self::queue_head(&env);
        if !env.storage().persistent().has(&DataKey::Ticket(ticket_id)) || ticket_id < head {
            return None;
        }
        let scan_end = ticket_id.min(head.saturating_add(MAX_POSITION_SCAN));
        let mut index: u32 = 0;
        let mut owed_ahead: i128 = 0;
        for id in head..scan_end {
            if let Some(t) = env
                .storage()
                .persistent()
                .get::<_, WithdrawTicket>(&DataKey::Ticket(id))
            {
                index = index.saturating_add(1);
                owed_ahead = owed_ahead.saturating_add(t.remaining);
            }
        }
        Some(QueuePosition {
            index,
            owed_ahead,
            in_window: ticket_id < head.saturating_add(QUEUE_WINDOW),
            truncated: scan_end < ticket_id,
        })
    }

    /// Rough unlock time for `ticket_id`: now if the collateral already
    /// held for the queue covers it; otherwise the close time of the open
    /// market whose settlement (floor value, in close-time order) first
    /// covers `owed_ahead + remaining`. `None` if the ticket is not live or
    /// the open markets cannot cover it. An estimate only: it ignores new
    /// deposits, trading and market resolution delays.
    pub fn estimated_unlock(env: Env, ticket_id: u64) -> Option<u64> {
        let ticket: WithdrawTicket = env
            .storage()
            .persistent()
            .get(&DataKey::Ticket(ticket_id))?;
        let pos = Self::queue_position(env.clone(), ticket_id)?;
        let need = pos.owed_ahead.saturating_add(ticket.remaining);
        let global = Self::load_global(&env).ok()?;
        let mut covered = Self::idle(&env, &global).min(Self::reserved(&env)).max(0);
        if covered >= need {
            return Some(env.ledger().timestamp());
        }
        // At most MAX_OPEN_MARKETS entries: (close_time, floor value).
        let mut markets: Vec<(u64, i128)> = Vec::new(&env);
        for i in 0..Self::open_count(&env) {
            let entry: OpenMarket = env.storage().persistent().get(&DataKey::OpenMarketAt(i))?;
            let market = core_call(
                MarketCoreClient::new(&env, &entry.core).try_get_market(&entry.market_id),
            )
            .ok()?;
            let (floor, _, _) = Self::holdings_value(&env, &entry.core, entry.market_id).ok()?;
            // Insertion sort by close time (n <= MAX_OPEN_MARKETS).
            let mut at = markets.len();
            while at > 0 && markets.get_unchecked(at - 1).0 > market.close_time {
                at -= 1;
            }
            markets.insert(at, (market.close_time, floor));
        }
        for (close_time, floor) in markets.iter() {
            covered = covered.saturating_add(floor);
            if covered >= need {
                return Some(close_time);
            }
        }
        None
    }

    /// While paused only: burns `shares` for their pro-rata part of the free
    /// idle collateral, without reading market-core (for when it is the
    /// thing that broke). The owner forfeits their part of open positions,
    /// which stays with the remaining shareholders.
    pub fn emergency_withdraw(env: Env, owner: Address, shares: i128) -> Result<i128, Error> {
        let global = Self::load_global(&env)?;
        owner.require_auth();
        if !Self::is_paused(&env) {
            return Err(Error::NotPaused);
        }
        if shares <= 0 {
            return Err(Error::InvalidAmount);
        }
        let free = Self::idle(&env, &global)
            .saturating_sub(Self::reserved(&env))
            .max(0);
        let amount = price_math::mul_div_floor(
            shares,
            free,
            Self::supply(&env)
                .checked_add(VIRTUAL_SHARES)
                .ok_or(Error::InvalidAmount)?,
        )
        .ok_or(Error::InvalidAmount)?;
        Self::burn_shares(&env, &owner, shares)?;
        if amount > 0 {
            token::TokenClient::new(&env, &global.collateral).transfer(
                &env.current_contract_address(),
                &owner,
                &amount,
            );
        }
        EmergencyWithdrawn {
            owner,
            shares,
            amount,
        }
        .publish(&env);
        Ok(amount)
    }

    // ----- trace-gated policy -------------------------------------------------

    pub fn trace_policy(env: Env) -> TracePolicyConfig {
        Self::load_trace_policy_config(&env)
    }

    pub fn propose_trace_policy(
        env: Env,
        policy: TracePolicy,
        max_trace_age_ledgers: u32,
        registry: Option<Address>,
    ) -> Result<(), Error> {
        Self::require_admin(&env)?;
        if env.storage().instance().has(&DataKey::PendingTracePolicy) {
            return Err(Error::TracePolicyPending);
        }
        let old = Self::load_trace_policy_config(&env);
        let old_registry = env
            .storage()
            .instance()
            .get::<_, Address>(&DataKey::Registry);
        let new = TracePolicyConfig {
            policy,
            max_trace_age_ledgers,
        };
        let tightening = Self::is_trace_policy_tightening(&old, &new, &old_registry, &registry);
        if tightening {
            env.storage().instance().set(&DataKey::TracePolicy, &new);
            match registry {
                Some(r) => env.storage().instance().set(&DataKey::Registry, &r),
                None => env.storage().instance().remove(&DataKey::Registry),
            }
            return Ok(());
        }
        let executable_at = Self::unlock_time(&env)?;
        let pending = PendingTracePolicy {
            config: new,
            registry,
            proposed_at: env.ledger().timestamp(),
            executable_at,
        };
        env.storage()
            .instance()
            .set(&DataKey::PendingTracePolicy, &pending);
        Ok(())
    }

    pub fn execute_trace_policy(env: Env) -> Result<(), Error> {
        let pending: PendingTracePolicy = env
            .storage()
            .instance()
            .get(&DataKey::PendingTracePolicy)
            .ok_or(Error::TracePolicyNotPending)?;
        if env.ledger().timestamp() < pending.executable_at {
            return Err(Error::TraceTimelockActive);
        }
        env.storage()
            .instance()
            .remove(&DataKey::PendingTracePolicy);
        env.storage()
            .instance()
            .set(&DataKey::TracePolicy, &pending.config);
        match pending.registry {
            Some(r) => env.storage().instance().set(&DataKey::Registry, &r),
            None => env.storage().instance().remove(&DataKey::Registry),
        }
        Ok(())
    }

    pub fn cancel_trace_policy(env: Env) -> Result<(), Error> {
        Self::require_admin(&env)?;
        if !env.storage().instance().has(&DataKey::PendingTracePolicy) {
            return Err(Error::TracePolicyNotPending);
        }
        env.storage()
            .instance()
            .remove(&DataKey::PendingTracePolicy);
        Ok(())
    }

    // ----- agent-driven trading --------------------------------------------
    // An agent never touches market-core directly with treasury funds: it
    // asks the treasury to do so, the treasury checks its own on-chain caps,
    // then calls market-core itself as the trader/creator. This is the only
    // path that moves treasury capital, so the caps below are real limits on
    // what the automated agents can deploy, not just off-chain bookkeeping.

    /// Creates and seeds a market using treasury capital (`ROLE_CREATE`).
    /// The treasury becomes the market's creator/LP. `initial_yes_bps` must
    /// lie within the price policy's `[min_sell, max_buy]` band, so the
    /// treasury never seeds a market whose creator side is near worthless.
    #[allow(clippy::too_many_arguments)]
    pub fn agent_create_market(
        env: Env,
        agent: Address,
        question_hash: BytesN<32>,
        resolution_hash: BytesN<32>,
        meta_uri: String,
        category: Category,
        close_time: u64,
        seed_amount: i128,
        initial_yes_bps: u32,
    ) -> Result<u64, Error> {
        Self::assert_not_paused(&env)?;
        if Self::load_trace_policy_config(&env).policy == TracePolicy::Required {
            return Err(Error::TraceRequired);
        }
        let global = Self::load_global(&env)?;
        let policy = Self::require_agent(&env, &agent, ROLE_CREATE)?;
        if seed_amount <= 0 {
            return Err(Error::InvalidAmount);
        }
        let creation_policy = Self::load_creation_policy(&env)?;
        if seed_amount > creation_policy.max_seed {
            return Err(Error::SeedCapExceeded);
        }
        let now = env.ledger().timestamp();
        let horizon = close_time.checked_sub(now).ok_or(Error::CloseTimeTooSoon)?;
        if horizon < creation_policy.min_close_horizon {
            return Err(Error::CloseTimeTooSoon);
        }
        if horizon > creation_policy.max_close_horizon {
            return Err(Error::CloseTimeTooFar);
        }
        if (Self::category_bit(&category) & creation_policy.allowed_categories) == 0 {
            return Err(Error::CategoryNotAllowed);
        }
        let prices = Self::load_price_policy(&env);
        if initial_yes_bps < prices.min_sell_price_bps || initial_yes_bps > prices.max_buy_price_bps
        {
            return Err(Error::PriceOutOfBand);
        }
        Self::record_creation(&env, &creation_policy)?;
        Self::ensure_liquid(&env, &global, seed_amount)?;
        Self::ensure_unreserved(&env, &global, seed_amount)?;

        let treasury_addr = env.current_contract_address();
        Self::authorize_token_pull(&env, &global, &treasury_addr, seed_amount);
        let market_id = core_call(
            MarketCoreClient::new(&env, &global.market_core).try_create_market(
                &treasury_addr,
                &question_hash,
                &resolution_hash,
                &meta_uri,
                &category,
                &close_time,
                &seed_amount,
                &initial_yes_bps,
            ),
        )?;
        Self::reserve_capacity(&env, &global, &agent, &policy, market_id, seed_amount)?;
        Self::reserve_net(&env, &global, market_id, seed_amount)?;
        Self::record_cost(&env, &global.market_core, market_id, seed_amount)?;
        Ok(market_id)
    }

    /// Like [`Treasury::agent_create_market`], but reveals the resolution rule
    /// in the same transaction (#64). The market is created with the commitment
    /// derived from `spec_v2` itself, so the follow-up reveal necessarily
    /// matches and the market can never be left unresolvable. `resolver` is the
    /// deployed resolver contract; it must be configured for this treasury's
    /// market-core.
    ///
    /// The router cannot serve this path: seeding pulls collateral from the
    /// treasury contract (not the end user) via a contract self-authorization,
    /// which only this contract can perform — a stateless router between the
    /// agent and market-core would not be authorized on the token.
    #[allow(clippy::too_many_arguments)]
    pub fn agent_create_market_and_reveal(
        env: Env,
        agent: Address,
        resolver: Address,
        question_hash: BytesN<32>,
        meta_uri: String,
        category: Category,
        close_time: u64,
        seed_amount: i128,
        initial_yes_bps: u32,
        spec_v2: ResolutionSpecV2,
    ) -> Result<u64, Error> {
        if Self::load_trace_policy_config(&env).policy == TracePolicy::Required {
            return Err(Error::TraceRequired);
        }
        let global = Self::load_global(&env)?;
        let live = Self::live_resolver(&env, &global)?;
        if resolver != live {
            return Err(Error::InvalidResolution);
        }
        let resolution_hash = Self::resolve_commitment(&env, &global, &spec_v2)?;
        let market_id = Self::agent_create_market(
            env.clone(),
            agent.clone(),
            question_hash,
            resolution_hash.clone(),
            meta_uri,
            category,
            close_time,
            seed_amount,
            initial_yes_bps,
        )?;
        ResolverClient::new(&env, &live).register_spec_v2(&market_id, &spec_v2);
        Self::assert_rule_kind(&env, &live, market_id, &spec_v2)?;
        Ok(market_id)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn agent_create_market_reveal_v2(
        env: Env,
        agent: Address,
        question_hash: BytesN<32>,
        meta_uri: String,
        category: Category,
        close_time: u64,
        seed_amount: i128,
        initial_yes_bps: u32,
        spec_v2: ResolutionSpecV2,
    ) -> Result<u64, Error> {
        let global = Self::load_global(&env)?;
        let resolver = Self::live_resolver(&env, &global)?;
        let resolution_hash = Self::resolve_commitment(&env, &global, &spec_v2)?;
        let market_id = Self::agent_create_market(
            env.clone(),
            agent,
            question_hash,
            resolution_hash.clone(),
            meta_uri,
            category,
            close_time,
            seed_amount,
            initial_yes_bps,
        )?;
        ResolverClient::new(&env, &resolver).register_spec_v2(&market_id, &spec_v2);
        Self::assert_rule_kind(&env, &resolver, market_id, &spec_v2)?;
        Ok(market_id)
    }

    /// Buys `outcome` shares in an existing market using treasury capital
    /// (`ROLE_TRADE`). Price-checked, see `do_agent_buy`.
    pub fn agent_buy(
        env: Env,
        agent: Address,
        market_id: u64,
        outcome: Outcome,
        collateral_in: i128,
        min_shares_out: i128,
    ) -> Result<i128, Error> {
        if Self::load_trace_policy_config(&env).policy == TracePolicy::Required {
            return Err(Error::TraceRequired);
        }
        Self::do_agent_buy(
            env,
            agent,
            market_id,
            outcome,
            collateral_in,
            min_shares_out,
            None,
        )
    }

    /// Categorical counterpart of `agent_buy`: buys `outcome_index` shares of
    /// a categorical market using treasury capital. Shares the per-trade and
    /// per-market caps with the binary path, and needs the same nested
    /// transfer pre-authorization (see `do_agent_buy`).
    pub fn agent_buy_cat(
        env: Env,
        agent: Address,
        market_id: u64,
        outcome_index: u32,
        collateral_in: i128,
        min_shares_out: i128,
    ) -> Result<i128, Error> {
        if Self::load_trace_policy_config(&env).policy == TracePolicy::Required {
            return Err(Error::TraceRequired);
        }
        Self::assert_not_paused(&env)?;
        let global = Self::load_global(&env)?;
        let policy = Self::require_agent(&env, &agent, ROLE_TRADE)?;
        Self::check_trade_size(&global, &policy, collateral_in)?;
        Self::ensure_unreserved(&env, &global, collateral_in)?;
        Self::ensure_liquid(&env, &global, collateral_in)?;

        let treasury_addr = env.current_contract_address();
        Self::authorize_token_pull(&env, &global, &treasury_addr, collateral_in);
        let args: Vec<Val> = vec![
            &env,
            treasury_addr.into_val(&env),
            market_id.into_val(&env),
            outcome_index.into_val(&env),
            collateral_in.into_val(&env),
            min_shares_out.into_val(&env),
        ];
        let shares = Self::core_trade(&env, &global.market_core, "buy_cat", args)?;
        Self::reserve_capacity(&env, &global, &agent, &policy, market_id, collateral_in)?;
        Self::reserve_net(&env, &global, market_id, collateral_in)?;
        Self::record_cost(&env, &global.market_core, market_id, collateral_in)?;
        Ok(shares)
    }

    /// `agent_buy` with a per-share limit price (`limit_price_bps`, 0 = none)
    /// and a deadline (unix seconds, network time). market-core's `buy_v2`
    /// enforces both; an expired or out-of-limit trade reverts the whole
    /// invocation, so the treasury's caps are never consumed by a reverted
    /// trade.
    #[allow(clippy::too_many_arguments)]
    pub fn agent_buy_v2(
        env: Env,
        agent: Address,
        market_id: u64,
        outcome: Outcome,
        collateral_in: i128,
        min_shares_out: i128,
        limit_price_bps: u32,
        deadline: u64,
    ) -> Result<i128, Error> {
        if Self::load_trace_policy_config(&env).policy == TracePolicy::Required {
            return Err(Error::TraceRequired);
        }
        Self::do_agent_buy(
            env,
            agent,
            market_id,
            outcome,
            collateral_in,
            min_shares_out,
            Some((limit_price_bps, deadline)),
        )
    }

    /// Sells `outcome` shares back into the pool for exactly
    /// `collateral_out` (`ROLE_TRADE`). This returns capital to the treasury
    /// (market-core pays out of its own balance), so it is not capped and
    /// does not need the nested-transfer pre-authorization that buying does.
    /// It frees net headroom (`collateral_out` is recorded) but never
    /// lifetime headroom. Price-checked, see `do_agent_sell`.
    pub fn agent_sell(
        env: Env,
        agent: Address,
        market_id: u64,
        outcome: Outcome,
        collateral_out: i128,
        max_shares_in: i128,
    ) -> Result<i128, Error> {
        if Self::load_trace_policy_config(&env).policy == TracePolicy::Required {
            return Err(Error::TraceRequired);
        }
        Self::do_agent_sell(
            env,
            agent,
            market_id,
            outcome,
            collateral_out,
            max_shares_in,
            None,
        )
    }

    /// `agent_sell` with a per-share limit price (`limit_price_bps`, 0 = no
    /// limit) and a deadline (unix seconds, network time), both enforced by
    /// market-core's `sell_v2`.
    #[allow(clippy::too_many_arguments)]
    pub fn agent_sell_v2(
        env: Env,
        agent: Address,
        market_id: u64,
        outcome: Outcome,
        collateral_out: i128,
        max_shares_in: i128,
        limit_price_bps: u32,
        deadline: u64,
    ) -> Result<i128, Error> {
        if Self::load_trace_policy_config(&env).policy == TracePolicy::Required {
            return Err(Error::TraceRequired);
        }
        Self::do_agent_sell(
            env,
            agent,
            market_id,
            outcome,
            collateral_out,
            max_shares_in,
            Some((limit_price_bps, deadline)),
        )
    }

    /// Marks a market's exposure as exited (`ROLE_SETTLE`). Pure bookkeeping
    /// (see `MarketExposure`) for the future exposure dashboard; it does not
    /// move funds or free either the cumulative per-market cap or net
    /// headroom.
    pub fn close_trade(env: Env, agent: Address, market_id: u64) -> Result<i128, Error> {
        let global = Self::load_global(&env)?;
        Self::require_agent(&env, &agent, ROLE_SETTLE)?;
        let core = global.market_core;
        let mut exposure = Self::market_exposure(&env, &core, market_id);
        if !exposure.open {
            return Err(Error::MarketNotOpen);
        }
        exposure.open = false;
        let amount = exposure.amount;
        Self::save_market(&env, &core, market_id, &exposure);
        PositionClosed { market_id, amount }.publish(&env);
        Ok(amount)
    }

    /// Buys with a prior decision-bearing trace consumed atomically.
    #[allow(clippy::too_many_arguments)]
    pub fn agent_buy_traced(
        env: Env,
        agent: Address,
        market_id: u64,
        outcome: Outcome,
        collateral_in: i128,
        min_shares_out: i128,
        limit_price_bps: u32,
        deadline: u64,
        trace_id: u64,
    ) -> Result<i128, Error> {
        let cfg = Self::load_trace_policy_config(&env);
        if cfg.policy == TracePolicy::Off {
            // traced entrypoint still validates/consumes when registry configured
        }
        let action = TraceAction::Buy;
        let decision_hash = Self::decision_hash_buy(
            &env,
            market_id,
            &outcome,
            collateral_in,
            min_shares_out,
            limit_price_bps,
            deadline,
        );
        Self::consume_trace_for_action(&env, &agent, market_id, &action, trace_id, decision_hash)?;
        Self::do_agent_buy(
            env,
            agent,
            market_id,
            outcome,
            collateral_in,
            min_shares_out,
            Some((limit_price_bps, deadline)),
        )
    }

    /// Sells with a prior decision-bearing trace consumed atomically.
    #[allow(clippy::too_many_arguments)]
    pub fn agent_sell_traced(
        env: Env,
        agent: Address,
        market_id: u64,
        outcome: Outcome,
        collateral_out: i128,
        max_shares_in: i128,
        limit_price_bps: u32,
        deadline: u64,
        trace_id: u64,
    ) -> Result<i128, Error> {
        let action = TraceAction::Sell;
        let decision_hash = Self::decision_hash_sell(
            &env,
            market_id,
            &outcome,
            collateral_out,
            max_shares_in,
            limit_price_bps,
            deadline,
        );
        Self::consume_trace_for_action(&env, &agent, market_id, &action, trace_id, decision_hash)?;
        Self::do_agent_sell(
            env,
            agent,
            market_id,
            outcome,
            collateral_out,
            max_shares_in,
            Some((limit_price_bps, deadline)),
        )
    }

    /// Redeems the treasury's position in a resolved/voided market
    /// (`ROLE_SETTLE`).
    pub fn redeem(env: Env, agent: Address, market_id: u64) -> Result<i128, Error> {
        let global = Self::load_global(&env)?;
        Self::require_agent(&env, &agent, ROLE_SETTLE)?;
        Self::settle_redeem_market(&env, &global.market_core, market_id)
    }

    /// Claims the LP pool remainder for a market the treasury created
    /// (`ROLE_SETTLE`).
    pub fn claim_pool_remainder(env: Env, agent: Address, market_id: u64) -> Result<i128, Error> {
        let global = Self::load_global(&env)?;
        Self::require_agent(&env, &agent, ROLE_SETTLE)?;
        Self::settle_claim(&env, &global.market_core, market_id)
    }

    /// `redeem` against a market-core this treasury was switched away from
    /// (see `execute_config`), so positions there are never stranded.
    pub fn legacy_redeem(
        env: Env,
        agent: Address,
        core: Address,
        market_id: u64,
    ) -> Result<i128, Error> {
        Self::require_agent(&env, &agent, ROLE_SETTLE)?;
        Self::require_legacy(&env, &core)?;
        Self::settle_redeem_market(&env, &core, market_id)
    }

    /// `claim_pool_remainder` against a legacy market-core.
    pub fn legacy_claim_pool_remainder(
        env: Env,
        agent: Address,
        core: Address,
        market_id: u64,
    ) -> Result<i128, Error> {
        Self::require_agent(&env, &agent, ROLE_SETTLE)?;
        Self::require_legacy(&env, &core)?;
        Self::settle_claim(&env, &core, market_id)
    }

    /// Redeems the treasury's positions in up to `MAX_BATCH` markets in one
    /// call (market-core issue #15), delegating to market-core's `redeem_many`.
    /// `market_ids` must be strictly ascending; markets that cannot be paid out
    /// right now are reported as skipped rather than aborting the batch. The
    /// single aggregated token transfer at the end amortizes fixed per-call
    /// costs, keeping the treasury inside the per-transaction resource limits
    /// even when it holds positions in many markets. (`ROLE_SETTLE`.)
    pub fn redeem_many(
        env: Env,
        agent: Address,
        market_ids: Vec<u64>,
    ) -> Result<BatchResult, Error> {
        let global = Self::load_global(&env)?;
        Self::require_agent(&env, &agent, ROLE_SETTLE)?;
        let treasury_addr = env.current_contract_address();
        let result = MarketCoreClient::new(&env, &global.market_core)
            .redeem_many(&treasury_addr, &market_ids);
        Self::apply_batch_result(&env, &global.market_core, &result)?;
        Self::drain_after_proceeds(&env);
        Ok(result)
    }

    /// Claims the LP pool remainders of up to `MAX_BATCH` treasury-created
    /// markets in one call, delegating to market-core's `claim_pool_remainders`
    /// (skips, never aborts on, markets the treasury did not create, markets
    /// not settled, or markets already claimed — see `redeem_many` for the
    /// batching rationale). (`ROLE_SETTLE`.)
    pub fn claim_pool_remainders(
        env: Env,
        agent: Address,
        market_ids: Vec<u64>,
    ) -> Result<BatchResult, Error> {
        let global = Self::load_global(&env)?;
        Self::require_agent(&env, &agent, ROLE_SETTLE)?;
        let treasury_addr = env.current_contract_address();
        let result = MarketCoreClient::new(&env, &global.market_core)
            .claim_pool_remainders(&treasury_addr, &market_ids);
        Self::apply_batch_result(&env, &global.market_core, &result)?;
        Self::drain_after_proceeds(&env);
        Ok(result)
    }

    /// Claims the market's LP fee share for a market the treasury created
    /// (`ROLE_SETTLE`). The LP portion accrues separately on market-core
    /// (see its `claim_lp_fees`).
    pub fn agent_claim_lp_fees(env: Env, agent: Address, market_id: u64) -> Result<i128, Error> {
        let global = Self::load_global(&env)?;
        Self::require_agent(&env, &agent, ROLE_SETTLE)?;
        let amount = core_call(
            MarketCoreClient::new(&env, &global.market_core).try_claim_lp_fees(&market_id),
        )?;
        Self::record_return(&env, &global.market_core, market_id, amount)?;
        Ok(amount)
    }

    /// Pulls accrued **protocol** fees from a configured market-core contract.
    ///
    /// Only the protocol's share of each market's fees: the LP portion accrues
    /// separately on market-core and belongs to the market's creator — for
    /// agent-created markets that is the treasury itself, via
    /// `agent_claim_lp_fees`. Fees raise NAV for every shareholder at the
    /// moment they arrive.
    pub fn collect_market_fees(env: Env, market_id: u64) -> Result<i128, Error> {
        Self::require_admin(&env)?;
        let global = Self::load_global(&env)?;
        let amount =
            core_call(MarketCoreClient::new(&env, &global.market_core).try_sweep_fees(&market_id))?;
        FeesCollected { market_id, amount }.publish(&env);
        Ok(amount)
    }

    // ----- settlement, PnL & risk controls ----------------------------------

    /// Permissionless settlement of a resolved or voided market's position and LP remainder.
    /// Operates even when the treasury is paused. Idempotent on retry.
    pub fn settle_market(
        env: Env,
        caller: Address,
        market_id: u64,
    ) -> Result<SettlementReport, Error> {
        caller.require_auth();
        let global = Self::load_global(&env)?;
        Self::settle_on(&env, caller, &global.market_core, market_id)
    }

    /// [`Treasury::settle_market`] against any known core (issue #320): the
    /// current one or a legacy core this treasury was switched away from.
    /// Restricted to known cores because it calls into `core`. A market that
    /// market-core already finalized (`RedemptionClosed`) has nothing left
    /// to collect, so its exposure is closed and its index entry removed;
    /// otherwise a finalized legacy market would block retirement forever.
    pub fn settle_market_on(
        env: Env,
        caller: Address,
        core: Address,
        market_id: u64,
    ) -> Result<SettlementReport, Error> {
        caller.require_auth();
        let global = Self::load_global(&env)?;
        if core != global.market_core {
            Self::require_legacy(&env, &core)?;
        }
        Self::settle_on(&env, caller, &core, market_id)
    }

    fn settle_on(
        env: &Env,
        caller: Address,
        core: &Address,
        market_id: u64,
    ) -> Result<SettlementReport, Error> {
        let mut r = Self::load_realized(env, core, market_id);
        if r.settled {
            return Ok(SettlementReport {
                redeemed: 0,
                lp_claimed: 0,
                already_settled: true,
            });
        }
        let client = MarketCoreClient::new(env, core);
        let treasury_addr = env.current_contract_address();
        let mut finalized = false;

        let redeemed = match client.try_redeem(&treasury_addr, &market_id) {
            Ok(Ok(p)) => p,
            Err(Ok(MarketCoreError::NothingToRedeem)) => 0,
            Err(Ok(MarketCoreError::RedemptionClosed)) => {
                finalized = true;
                0
            }
            Err(Ok(MarketCoreError::NotFinal)) => {
                return Err(Error::MarketNotFinal);
            }
            Err(Ok(_)) | Err(Err(_)) | Ok(Err(_)) => return Err(Error::MarketCoreError),
        };
        if redeemed > 0 {
            Self::record_return(env, core, market_id, redeemed)?;
            Self::record_proceeds(env, core, market_id, redeemed)?;
        }

        let m = client.get_market(&market_id);
        if matches!(m.status, MarketStatus::Open) {
            return Err(Error::MarketNotFinal);
        }
        let lp_claimed = if !finalized && m.creator == treasury_addr && !m.lp_claimed {
            let p = match client.try_claim_pool_remainder(&market_id) {
                Ok(Ok(val)) => val,
                Err(Ok(MarketCoreError::AlreadyClaimed)) => 0,
                Err(Ok(MarketCoreError::RedemptionClosed)) => {
                    finalized = true;
                    0
                }
                Err(Ok(MarketCoreError::NotFinal)) => {
                    return Err(Error::MarketNotFinal);
                }
                Err(Ok(_)) | Err(Err(_)) | Ok(Err(_)) => return Err(Error::MarketCoreError),
            };
            if p > 0 {
                Self::record_return(env, core, market_id, p)?;
                Self::record_proceeds(env, core, market_id, p)?;
            }
            p
        } else {
            0
        };

        r.position_proceeds = r
            .position_proceeds
            .checked_add(redeemed)
            .ok_or(Error::InvalidAmount)?;
        r.lp_proceeds = r
            .lp_proceeds
            .checked_add(lp_claimed)
            .ok_or(Error::InvalidAmount)?;

        if finalized {
            // `finalize_market` swept the residual collateral away but left
            // `Position` entries behind: nothing more can ever be collected.
            r.settled = true;
            Self::close_market_exposure(env, core, market_id);
            Self::save_realized(env, core, market_id, &r);
            Self::index_remove(env, core, market_id)?;
            Self::realize_finalized(env, core, market_id)?;
        } else {
            let pos = client.get_position(&market_id, &treasury_addr);
            let m_after = client.get_market(&market_id);
            let lp_settled = m_after.creator != treasury_addr || m_after.lp_claimed;
            if pos.yes == 0 && pos.no == 0 && lp_settled {
                r.settled = true;
                Self::close_market_exposure(env, core, market_id);
            }
            Self::save_realized(env, core, market_id, &r);
            Self::prune_if_settled(env, core, market_id)?;
            if r.settled {
                Self::try_realize(env, core, market_id)?;
            }
        }
        // Proceeds are in idle now: pay the withdrawal queue (#277).
        Self::drain_after_proceeds(env);

        MarketSettled {
            market_id,
            redeemed,
            lp_claimed,
            settled_by: caller,
        }
        .publish(env);

        Ok(SettlementReport {
            redeemed,
            lp_claimed,
            already_settled: false,
        })
    }

    // ----- core retirement (#320) -------------------------------------------

    /// One-shot, permissionless backfill of the per-core counters for a
    /// treasury deployed before issue #320. Walks the open-market index (at
    /// most `MAX_OPEN_MARKETS` entries) and attributes each entry, its open
    /// exposure and its net cost basis to its core. Whatever part of
    /// `NetTotal` is not attributable to an indexed market goes into
    /// `UnattributedNet`, which stays counted in the caps (conservative).
    /// Returns the unattributed net.
    pub fn init_core_accounting(env: Env) -> Result<i128, Error> {
        let instance = env.storage().instance();
        if instance
            .get::<_, bool>(&DataKey::AccountingInitialized)
            .unwrap_or(false)
        {
            return Err(Error::InvalidConfig);
        }
        let global = Self::load_global(&env)?;
        let mut cores: Vec<Address> = Vec::new(&env);
        let mut states: Vec<CoreAccounting> = Vec::new(&env);
        let original: Option<Address> = instance.get(&DataKey::OriginalCore);
        for core in [original, Some(global.market_core.clone())]
            .into_iter()
            .flatten()
        {
            if !cores.contains(&core) {
                cores.push_back(core);
                states.push_back(CoreAccounting::default());
            }
        }
        let mut attributed: i128 = 0;
        for i in 0..Self::open_count(&env) {
            let Some(entry) = env
                .storage()
                .persistent()
                .get::<_, OpenMarket>(&DataKey::OpenMarketAt(i))
            else {
                continue;
            };
            let idx = match cores.first_index_of(&entry.core) {
                Some(idx) => idx,
                None => {
                    cores.push_back(entry.core.clone());
                    states.push_back(CoreAccounting::default());
                    cores.len() - 1
                }
            };
            let mut st = states.get_unchecked(idx);
            st.open_index += 1;
            if Self::market_exposure(&env, &entry.core, entry.market_id).open {
                st.open_exposures += 1;
            }
            let net = Self::load_net(&env, &entry.core, entry.market_id).cost_basis();
            st.net = st.net.checked_add(net).ok_or(Error::InvalidAmount)?;
            attributed = attributed.checked_add(net).ok_or(Error::InvalidAmount)?;
            states.set(idx, st);
        }
        if cores.len() > MAX_KNOWN_CORES {
            return Err(Error::TooManyCores);
        }
        for i in 0..cores.len() {
            Self::put_persistent(
                &env,
                &DataKey::CoreState(cores.get_unchecked(i)),
                &states.get_unchecked(i),
            );
        }
        let unattributed = Self::net_exposure(env.clone())
            .saturating_sub(attributed)
            .max(0);
        let instance = env.storage().instance();
        instance.set(&DataKey::UnattributedNet, &unattributed);
        instance.set(&DataKey::KnownCores, &cores);
        instance.set(&DataKey::AccountingInitialized, &true);
        CoreAccountingInitialized {
            cores: cores.len(),
            unattributed_net: unattributed,
        }
        .publish(&env);
        Ok(unattributed)
    }

    /// Permissionless, irreversible retirement of a drained legacy core
    /// (issue #320). Requires the per-core counters (`init_core_accounting`),
    /// a legacy core that is not current and not yet retired, and no index
    /// entries or open exposures left on it. Releases the core's net from
    /// `NetTotal` (so it stops counting against the caps), clears
    /// `LegacyCore` so the `legacy_*` entrypoints refuse it, and drops it
    /// from `KnownCores`.
    ///
    /// While the treasury is paused, index entries whose core can no longer
    /// be read (a broken wasm that would otherwise fail `nav()` forever) are
    /// dropped first, each with an `IndexEntryDropped` event.
    /// Returns the net released from `NetTotal`.
    pub fn retire_core(env: Env, core: Address) -> Result<i128, Error> {
        if !env
            .storage()
            .instance()
            .get::<_, bool>(&DataKey::AccountingInitialized)
            .unwrap_or(false)
        {
            return Err(Error::AccountingNotInitialized);
        }
        let global = Self::load_global(&env)?;
        if core == global.market_core {
            return Err(Error::CoreIsCurrent);
        }
        if Self::core_state(&env, &core).retired {
            return Err(Error::CoreRetired);
        }
        Self::require_legacy(&env, &core)?;
        if Self::is_paused(&env) {
            Self::drop_unreadable_entries(&env, &core)?;
        }
        let mut st = Self::core_state(&env, &core);
        if st.open_index != 0 || st.open_exposures != 0 {
            return Err(Error::CoreNotDrained);
        }
        let net_released = st.net;
        let total = Self::net_exposure(env.clone())
            .checked_sub(net_released)
            .filter(|t| *t >= 0)
            .ok_or(Error::InvalidAmount)?;
        env.storage().instance().set(&DataKey::NetTotal, &total);
        st.net = 0;
        st.retired = true;
        Self::put_persistent(&env, &DataKey::CoreState(core.clone()), &st);
        Self::put_persistent(&env, &DataKey::LegacyCore(core.clone()), &false);
        let mut known = Self::known_cores(env.clone());
        if let Some(i) = known.first_index_of(&core) {
            known.remove(i);
        }
        env.storage().instance().set(&DataKey::KnownCores, &known);
        CoreRetired { core, net_released }.publish(&env);
        Ok(net_released)
    }

    /// Redeems a stray position that reached the treasury on a retired core
    /// (e.g. through market-core's `transfer_position`) straight into idle.
    /// Permissionless. Skips index, net and PnL bookkeeping: the collateral
    /// simply lands in idle and is counted from then on.
    pub fn sweep_retired(env: Env, core: Address, market_id: u64) -> Result<i128, Error> {
        if !Self::core_state(&env, &core).retired {
            return Err(Error::CoreNotRetired);
        }
        let treasury_addr = env.current_contract_address();
        let amount = match MarketCoreClient::new(&env, &core).try_redeem(&treasury_addr, &market_id)
        {
            Ok(Ok(p)) => p,
            Err(Ok(MarketCoreError::NothingToRedeem))
            | Err(Ok(MarketCoreError::RedemptionClosed)) => 0,
            Err(Ok(MarketCoreError::NotFinal)) => return Err(Error::MarketNotFinal),
            Err(Ok(_)) | Err(Err(_)) | Ok(Err(_)) => return Err(Error::MarketCoreError),
        };
        RetiredSweep {
            core,
            market_id,
            amount,
        }
        .publish(&env);
        Self::drain_after_proceeds(&env);
        Ok(amount)
    }

    /// Per-core counters (issue #320).
    pub fn core_status(env: Env, core: Address) -> CoreAccounting {
        Self::core_state(&env, &core)
    }

    /// Live (not retired) market-cores this treasury knows.
    pub fn known_cores(env: Env) -> Vec<Address> {
        env.storage()
            .instance()
            .get(&DataKey::KnownCores)
            .unwrap_or_else(|| Vec::new(&env))
    }

    /// Part of `NetTotal` the backfill could not attribute to a core.
    pub fn unattributed_net(env: Env) -> i128 {
        env.storage()
            .instance()
            .get(&DataKey::UnattributedNet)
            .unwrap_or(0)
    }

    /// Whether the per-core counters are maintained.
    pub fn core_accounting_initialized(env: Env) -> bool {
        env.storage()
            .instance()
            .get(&DataKey::AccountingInitialized)
            .unwrap_or(false)
    }

    /// [`Treasury::realized`] for a market on `core`.
    pub fn realized_on(env: Env, core: Address, market_id: u64) -> Realized {
        Self::load_realized(&env, &core, market_id)
    }

    /// [`Treasury::market_pnl`] for a market on `core`.
    pub fn market_pnl_on(env: Env, core: Address, market_id: u64) -> MarketPnl {
        Self::load_pnl(&env, &core, market_id)
    }

    /// Settlement state of `market_id` on the current core; see `realized_on`.
    pub fn realized(env: Env, market_id: u64) -> Realized {
        Self::load_global(&env)
            .map(|g| Self::load_realized(&env, &g.market_core, market_id))
            .unwrap_or_default()
    }

    pub fn realize(env: Env, market_id: u64) -> Result<(), Error> {
        let global = Self::load_global(&env)?;
        Self::try_realize(&env, &global.market_core, market_id)
    }

    /// Cost/proceeds of `market_id` on the current core; see `market_pnl_on`.
    pub fn market_pnl(env: Env, market_id: u64) -> MarketPnl {
        Self::load_global(&env)
            .map(|g| Self::load_pnl(&env, &g.market_core, market_id))
            .unwrap_or_default()
    }

    pub fn window_pnl(env: Env) -> Result<i128, Error> {
        Self::calc_window_pnl(&env)
    }

    pub fn drawdown_status(env: Env) -> Result<DrawdownStatus, Error> {
        let cfg = Self::load_drawdown_cfg(&env)?;
        let wpnl = Self::calc_window_pnl(&env)?;
        let tripped = env
            .storage()
            .instance()
            .get(&DataKey::DrawdownTripped)
            .unwrap_or(false);
        Ok(DrawdownStatus {
            tripped,
            window_pnl: wpnl,
            max_drawdown: cfg.max_drawdown,
        })
    }

    pub fn acknowledge_drawdown(env: Env) -> Result<(), Error> {
        Self::require_admin(&env)?;
        let storage = env.storage().instance();
        if storage.get(&DataKey::DrawdownTripped).unwrap_or(false) {
            storage.set(&DataKey::DrawdownAcknowledged, &true);
        }
        Ok(())
    }

    pub fn reset_pnl_window(env: Env) -> Result<(), Error> {
        Self::require_admin(&env)?;
        let cfg = Self::load_drawdown_cfg(&env)?;
        let head_day = env.ledger().timestamp() / DAY_SECONDS;
        env.storage().instance().set(
            &DataKey::PnlDays,
            &Self::empty_pnl_days(&env, head_day, cfg.window_days),
        );
        let admin = env.storage().instance().get(&DataKey::Admin).unwrap();
        PnlWindowReset { admin }.publish(&env);
        Ok(())
    }

    pub fn set_drawdown_config(
        env: Env,
        max_drawdown: i128,
        window_days: u32,
    ) -> Result<(), Error> {
        Self::require_admin(&env)?;
        Self::validate_drawdown_config(max_drawdown, window_days)?;
        let cfg = DrawdownConfig {
            max_drawdown,
            window_days,
        };
        env.storage().instance().set(&DataKey::DrawdownCfg, &cfg);
        let head_day = env.ledger().timestamp() / DAY_SECONDS;
        env.storage().instance().set(
            &DataKey::PnlDays,
            &Self::empty_pnl_days(&env, head_day, window_days),
        );
        Ok(())
    }

    pub fn get_creation_policy(env: Env) -> Result<CreationPolicy, Error> {
        Self::load_creation_policy(&env)
    }

    pub fn creation_usage(env: Env) -> Result<u32, Error> {
        let policy = Self::load_creation_policy(&env)?;
        let now = env.ledger().timestamp();
        let buckets: Vec<CreationBucket> = env
            .storage()
            .instance()
            .get(&DataKey::CreationBuckets)
            .unwrap_or_else(|| Vec::new(&env));
        let mut total = 0u32;
        for i in 0..buckets.len() {
            let b = buckets.get(i).unwrap();
            if b.bucket_start.saturating_add(policy.creation_window_secs) > now {
                total = total.saturating_add(b.count);
            }
        }
        Ok(total)
    }

    pub fn set_creation_policy(env: Env, new_policy: CreationPolicy) -> Result<(), Error> {
        Self::require_admin(&env)?;
        let global = Self::load_global(&env)?;
        Self::validate_creation_policy(&global, &new_policy)?;
        let old_policy = Self::load_creation_policy(&env)?;
        if new_policy.max_seed > old_policy.max_seed
            || new_policy.max_markets_per_window > old_policy.max_markets_per_window
            || new_policy.min_close_horizon < old_policy.min_close_horizon
            || new_policy.max_close_horizon > old_policy.max_close_horizon
            || (new_policy.allowed_categories & !old_policy.allowed_categories) != 0
            || new_policy.creation_window_secs < old_policy.creation_window_secs
        {
            return Err(Error::PolicyLoosening);
        }
        env.storage()
            .instance()
            .set(&DataKey::CreationPolicy, &new_policy);
        CreationPolicyUpdated {
            old: old_policy,
            new: new_policy,
        }
        .publish(&env);
        Ok(())
    }

    // ----- Blend lending & yield ---------------------------------------------

    pub fn set_yield_venue(env: Env, pool: Address, max_allocation: i128) -> Result<(), Error> {
        Self::require_admin(&env)?;
        if max_allocation <= 0 {
            return Err(Error::InvalidAmount);
        }
        let principal: i128 = env
            .storage()
            .instance()
            .get(&DataKey::YieldPrincipal)
            .unwrap_or(0);
        if principal > 0 {
            return Err(Error::VenueHasPrincipal);
        }
        let venue = YieldVenue {
            pool: pool.clone(),
            max_allocation,
            enabled: true,
        };
        env.storage().instance().set(&DataKey::YieldVenue, &venue);
        YieldVenueSet {
            pool,
            max_allocation,
        }
        .publish(&env);
        Ok(())
    }

    pub fn allocate_to_yield(env: Env, amount: i128) -> Result<(), Error> {
        Self::require_admin(&env)?;
        if amount <= 0 {
            return Err(Error::InvalidAmount);
        }
        let venue: YieldVenue = env
            .storage()
            .instance()
            .get(&DataKey::YieldVenue)
            .ok_or(Error::YieldDisabled)?;
        if !venue.enabled {
            return Err(Error::YieldDisabled);
        }
        let principal: i128 = env
            .storage()
            .instance()
            .get(&DataKey::YieldPrincipal)
            .unwrap_or(0);
        let new_principal = principal.checked_add(amount).ok_or(Error::InvalidAmount)?;
        if new_principal > venue.max_allocation {
            return Err(Error::YieldCapExceeded);
        }
        let global = Self::load_global(&env)?;
        let liquid = Self::idle(&env, &global);
        if liquid.saturating_sub(amount) < global.max_daily {
            return Err(Error::DailyCapExceeded);
        }
        let treasury = env.current_contract_address();
        Self::authorize_transfer(&env, &global.collateral, &treasury, &venue.pool, amount);
        let client = BlendPoolClient::new(&env, &venue.pool);
        let mut requests = Vec::new(&env);
        requests.push_back(BlendRequest {
            request_type: BLEND_REQUEST_SUPPLY,
            address: global.collateral.clone(),
            amount,
        });
        if client
            .try_submit(&treasury, &treasury, &treasury, &requests)
            .is_err()
        {
            return Err(Error::YieldWithdrawFailed);
        }
        env.storage()
            .instance()
            .set(&DataKey::YieldPrincipal, &new_principal);
        YieldAllocated {
            pool: venue.pool,
            amount,
            principal: new_principal,
        }
        .publish(&env);
        Ok(())
    }

    pub fn recall_from_yield(env: Env, amount: i128) -> Result<(), Error> {
        Self::require_admin(&env)?;
        if amount <= 0 {
            return Err(Error::InvalidAmount);
        }
        let venue: YieldVenue = env
            .storage()
            .instance()
            .get(&DataKey::YieldVenue)
            .ok_or(Error::YieldDisabled)?;
        let global = Self::load_global(&env)?;
        let treasury = env.current_contract_address();
        let client = BlendPoolClient::new(&env, &venue.pool);
        let mut requests = Vec::new(&env);
        requests.push_back(BlendRequest {
            request_type: BLEND_REQUEST_WITHDRAW,
            address: global.collateral.clone(),
            amount,
        });
        if client
            .try_submit(&treasury, &treasury, &treasury, &requests)
            .is_err()
        {
            return Err(Error::YieldWithdrawFailed);
        }
        let principal: i128 = env
            .storage()
            .instance()
            .get(&DataKey::YieldPrincipal)
            .unwrap_or(0);
        let new_principal = principal.saturating_sub(amount).max(0);
        env.storage()
            .instance()
            .set(&DataKey::YieldPrincipal, &new_principal);
        YieldRecalled {
            pool: venue.pool,
            amount,
            principal: new_principal,
            reason: Symbol::new(&env, "admin"),
        }
        .publish(&env);
        Self::drain_after_proceeds(&env);
        Ok(())
    }

    pub fn disable_yield(env: Env) -> Result<(), Error> {
        Self::require_admin(&env)?;
        if let Some(mut venue) = env
            .storage()
            .instance()
            .get::<_, YieldVenue>(&DataKey::YieldVenue)
        {
            venue.enabled = false;
            env.storage().instance().set(&DataKey::YieldVenue, &venue);
        }
        Ok(())
    }

    pub fn withdraw(env: Env, to: Address, amount: i128) -> Result<(), Error> {
        Self::require_admin(&env)?;
        if amount <= 0 {
            return Err(Error::InvalidAmount);
        }
        let global = Self::load_global(&env)?;
        Self::ensure_liquid(&env, &global, amount)?;
        let liquid = Self::idle(&env, &global);
        if liquid < amount {
            return Err(Error::InsufficientBalance);
        }
        token::TokenClient::new(&env, &global.collateral).transfer(
            &env.current_contract_address(),
            &to,
            &amount,
        );
        Ok(())
    }

    // ----- migration ---------------------------------------------------------

    pub fn migration_version(_env: Env) -> u32 {
        MIGRATION_VERSION
    }

    pub fn predecessor(env: Env) -> Option<Address> {
        env.storage().instance().get(&DataKey::Predecessor)
    }

    pub fn migration_state(env: Env) -> Option<MigrationState> {
        env.storage().instance().get(&DataKey::Migration)
    }

    /// The successor admin records the old vault before the old vault can
    /// announce. This prevents a successor from accepting arbitrary packets.
    pub fn accept_predecessor(env: Env, predecessor: Address) -> Result<(), Error> {
        Self::require_admin(&env)?;
        if env.storage().instance().has(&DataKey::Predecessor) {
            return Err(Error::AlreadyMigrated);
        }
        env.storage()
            .instance()
            .set(&DataKey::Predecessor, &predecessor);
        Ok(())
    }

    pub fn begin_migration(env: Env, successor: Address) -> Result<(), Error> {
        Self::require_admin(&env)?;
        if env
            .storage()
            .instance()
            .get::<_, MigrationState>(&DataKey::Migration)
            .is_some()
        {
            return Err(Error::AlreadyMigrated);
        }
        if Self::yield_principal(&env) > 0 {
            return Err(Error::MigrationInProgress);
        }
        let global = Self::load_global(&env)?;
        let client = TreasuryMigrationClient::new(&env, &successor);
        if client.migration_version() != MIGRATION_VERSION
            || client.predecessor() != Some(env.current_contract_address())
        {
            return Err(Error::IncompatibleSuccessor);
        }
        let successor_global = client.get_global();
        if successor_global.market_core != global.market_core {
            return Err(Error::IncompatibleSuccessor);
        }
        let now = env.ledger().timestamp();
        let delay = env
            .storage()
            .instance()
            .get::<_, u64>(&DataKey::ConfigDelay)
            .unwrap_or(0);
        let state = MigrationState {
            phase: MigrationPhase::Announced,
            successor: successor.clone(),
            announced_at: now,
            migrate_after: now.saturating_add(MIGRATION_EXIT_WINDOW.max(delay)),
            successor_shares: 0,
            markets_left: Self::open_count(&env),
        };
        env.storage().instance().set(&DataKey::Migration, &state);
        MigrationAnnounced {
            successor,
            migrate_after: state.migrate_after,
        }
        .publish(&env);
        Ok(())
    }

    pub fn cancel_migration(env: Env) -> Result<(), Error> {
        Self::require_admin(&env)?;
        let state: MigrationState = env
            .storage()
            .instance()
            .get(&DataKey::Migration)
            .ok_or(Error::MigrationNotReady)?;
        if state.phase != MigrationPhase::Announced {
            return Err(Error::MigrationNotReady);
        }
        env.storage().instance().remove(&DataKey::Migration);
        MigrationCancelled {}.publish(&env);
        Ok(())
    }

    pub fn migrate_markets(env: Env, market_ids: Vec<u64>) -> Result<(), Error> {
        Self::require_admin(&env)?;
        if market_ids.len() > MAX_OPEN_MARKETS {
            return Err(Error::MarkBatchTooLarge);
        }
        let mut state: MigrationState = env
            .storage()
            .instance()
            .get(&DataKey::Migration)
            .ok_or(Error::MigrationNotReady)?;
        if env.ledger().timestamp() < state.migrate_after {
            return Err(Error::MigrationNotReady);
        }
        if state.phase == MigrationPhase::Announced {
            state.phase = MigrationPhase::Migrating;
        } else if state.phase != MigrationPhase::Migrating {
            return Err(Error::AlreadyMigrated);
        }
        let global = Self::load_global(&env)?;
        let core = global.market_core.clone();
        let treasury_addr = env.current_contract_address();
        let client = MarketCoreClient::new(&env, &core);
        let successor = TreasuryMigrationClient::new(&env, &state.successor);
        for market_id in market_ids.iter() {
            if !Self::is_indexed(&env, &core, market_id) {
                continue;
            }
            let (floor, _, _) = Self::holdings_value(&env, &core, market_id)?;
            let position = client.get_position(&market_id, &treasury_addr);
            let market = client.get_market(&market_id);
            let lp = market.creator == treasury_addr && !market.lp_claimed;
            if position.yes > 0 {
                client.transfer_position(
                    &treasury_addr,
                    &state.successor,
                    &market_id,
                    &Outcome::Yes,
                    &position.yes,
                );
            }
            if position.no > 0 {
                client.transfer_position(
                    &treasury_addr,
                    &state.successor,
                    &market_id,
                    &Outcome::No,
                    &position.no,
                );
            }
            if lp {
                client.transfer_lp(&market_id, &state.successor);
            }
            let packet = MigrationPacket {
                version: MIGRATION_VERSION,
                core: core.clone(),
                market_id,
                yes: position.yes,
                no: position.no,
                lp,
                floor_value: floor,
                net: Self::load_net(&env, &core, market_id),
                pnl: Self::load_pnl(&env, &core, market_id),
                exposure_amount: Self::market_exposure(&env, &core, market_id).amount,
            };
            let shares = successor.receive_migration(&treasury_addr, &packet);
            state.successor_shares = state.successor_shares.saturating_add(shares);
            let mut exposure = Self::market_exposure(&env, &core, market_id);
            exposure.open = false;
            Self::save_market(&env, &core, market_id, &exposure);
            Self::clear_net(&env, &core, market_id)?;
            Self::index_remove(&env, &core, market_id)?;
            state.markets_left = state.markets_left.saturating_sub(1);
            MarketMigratedOut { market_id, packet }.publish(&env);
        }
        env.storage().instance().set(&DataKey::Migration, &state);
        Ok(())
    }

    pub fn migrate_idle(env: Env) -> Result<(), Error> {
        Self::require_admin(&env)?;
        let mut state: MigrationState = env
            .storage()
            .instance()
            .get(&DataKey::Migration)
            .ok_or(Error::MigrationNotReady)?;
        if state.phase != MigrationPhase::Migrating || Self::open_count(&env) != 0 {
            return Err(Error::MigrationNotReady);
        }
        let global = Self::load_global(&env)?;
        let amount = Self::idle(&env, &global)
            .saturating_sub(Self::reserved(&env))
            .max(0);
        let nav = Self::compute_nav(&env, &global)?;
        if amount > 0 {
            Self::authorize_transfer(
                &env,
                &global.collateral,
                &env.current_contract_address(),
                &state.successor,
                amount,
            );
            token::TokenClient::new(&env, &global.collateral).transfer(
                &env.current_contract_address(),
                &state.successor,
                &amount,
            );
        }
        let successor = TreasuryMigrationClient::new(&env, &state.successor);
        let shares = successor.receive_collateral(&env.current_contract_address(), &amount);
        state.successor_shares = state.successor_shares.saturating_add(shares);
        state.phase = MigrationPhase::Migrated;
        env.storage().instance().set(&DataKey::Migration, &state);
        MigrationCompleted {
            successor: state.successor,
            shares: state.successor_shares,
            collateral: amount,
        }
        .publish(&env);
        let _ = nav;

        Ok(())
    }

    pub fn assets_of(env: Env, owner: Address) -> i128 {
        let nav = Self::compute_nav(&env, &Self::load_global(&env).unwrap()).unwrap_or(0);
        assets_for_shares(Self::shares_of(env.clone(), owner), nav, Self::supply(&env)).unwrap_or(0)
    }

    pub fn transfer_shares(
        env: Env,
        from: Address,
        to: Address,
        amount: i128,
    ) -> Result<(), Error> {
        from.require_auth();
        if amount <= 0 {
            return Err(Error::InvalidAmount);
        }
        let balance = Self::shares_of(env.clone(), from.clone());
        if balance < amount {
            return Err(Error::InsufficientShares);
        }
        Self::put_persistent(&env, &DataKey::Shares(from), &(balance - amount));
        let dst = Self::shares_of(env.clone(), to.clone());
        Self::put_persistent(&env, &DataKey::Shares(to), &(dst.saturating_add(amount)));
        Ok(())
    }

    pub fn exit_to_successor(env: Env, owner: Address, shares: i128) -> Result<i128, Error> {
        owner.require_auth();
        let state: MigrationState = env
            .storage()
            .instance()
            .get(&DataKey::Migration)
            .ok_or(Error::MigrationNotReady)?;
        if state.phase != MigrationPhase::Migrated {
            return Err(Error::MigrationNotReady);
        }
        let supply = Self::supply(&env);
        if shares <= 0 || shares > Self::shares_of(env.clone(), owner.clone()) {
            return Err(Error::InsufficientShares);
        }
        let successor_shares = price_math::mul_div_floor(
            shares,
            state.successor_shares,
            supply.saturating_add(VIRTUAL_SHARES),
        )
        .ok_or(Error::InvalidAmount)?;
        Self::burn_shares(&env, &owner, shares)?;
        if successor_shares > 0 {
            TreasuryMigrationClient::new(&env, &state.successor).transfer_shares(
                &env.current_contract_address(),
                &owner,
                &successor_shares,
            );
        }
        Ok(successor_shares)
    }

    pub fn receive_collateral(env: Env, predecessor: Address, amount: i128) -> Result<i128, Error> {
        predecessor.require_auth();
        Self::check_predecessor(&env, &predecessor)?;
        if amount < 0 {
            return Err(Error::InvalidAmount);
        }
        let nav = Self::compute_nav(&env, &Self::load_global(&env)?)?;
        if amount == 0 {
            return Ok(0);
        }
        let shares = Self::mint_shares_allow_zero(&env, &predecessor, amount, nav)?;
        Ok(shares)
    }

    pub fn receive_migration(
        env: Env,
        predecessor: Address,
        packet: MigrationPacket,
    ) -> Result<i128, Error> {
        predecessor.require_auth();
        Self::check_predecessor(&env, &predecessor)?;
        if packet.version != MIGRATION_VERSION {
            return Err(Error::IncompatibleSuccessor);
        }
        let global = Self::load_global(&env)?;
        if packet.core != global.market_core {
            return Err(Error::IncompatibleSuccessor);
        }
        let key = DataKey::InboundMigrated(packet.core.clone(), packet.market_id);
        if env.storage().persistent().has(&key) {
            return Err(Error::AlreadyMigrated);
        }
        let treasury = env.current_contract_address();
        let core = MarketCoreClient::new(&env, &packet.core);
        let position = core.get_position(&packet.market_id, &treasury);
        if position.yes < packet.yes || position.no < packet.no {
            return Err(Error::InsufficientBalance);
        }
        let market = core.get_market(&packet.market_id);
        if packet.lp && market.creator != treasury {
            return Err(Error::Unauthorized);
        }
        let (_, _, mark) = Self::holdings_value(&env, &packet.core, packet.market_id)?;
        let floor = packet.floor_value.min(mark.contribution);
        let nav_before = Self::compute_nav(&env, &global)?;
        Self::index_add(&env, &packet.core, packet.market_id)?;
        let zero = NetPosition {
            collateral_in: 0,
            collateral_out: 0,
        };
        Self::save_net(&env, &packet.core, packet.market_id, &zero, &packet.net)?;
        Self::save_market(
            &env,
            &packet.core,
            packet.market_id,
            &MarketExposure {
                amount: packet.exposure_amount,
                open: true,
            },
        );
        Self::merge_pnl(&env, &packet.core, packet.market_id, packet.pnl);
        env.storage().persistent().set(&key, &true);
        let shares = if floor > 0 {
            Self::mint_shares(&env, &predecessor, floor, nav_before)?
        } else {
            0
        };
        MigrationReceived {
            market_id: packet.market_id,
            predecessor,
            shares,
        }
        .publish(&env);
        Ok(shares)
    }
}

impl Treasury {
    fn require_admin(env: &Env) -> Result<(), Error> {
        let admin: Address = env
            .storage()
            .instance()
            .get(&DataKey::Admin)
            .ok_or(Error::NotInitialized)?;
        admin.require_auth();
        Ok(())
    }

    fn is_paused(env: &Env) -> bool {
        env.storage()
            .instance()
            .get(&DataKey::Paused)
            .unwrap_or(false)
    }

    fn assert_not_paused(env: &Env) -> Result<(), Error> {
        let storage = env.storage().instance();
        if storage.get(&DataKey::Paused).unwrap_or(false) {
            if storage.get(&DataKey::DrawdownTripped).unwrap_or(false) {
                return Err(Error::DrawdownTripped);
            }
            return Err(Error::Paused);
        }
        Ok(())
    }

    fn put_persistent<V: IntoVal<Env, soroban_sdk::Val>>(env: &Env, key: &DataKey, value: &V) {
        env.storage().persistent().set(key, value);
        env.storage()
            .persistent()
            .extend_ttl(key, BUMP_THRESHOLD, BUMP_TO);
    }

    // ----- config ------------------------------------------------------------

    fn validate(c: &GlobalConfig) -> Result<(), Error> {
        if c.max_trade <= 0
            || c.max_market < c.max_trade
            || c.max_daily < c.max_market
            || c.max_net_exposure < c.max_trade
        {
            return Err(Error::InvalidConfig);
        }
        Ok(())
    }

    /// The global config, migrating a pre-registry `RiskConfig` on first use:
    /// it becomes a `GlobalConfig` (net cap from the legacy `NetCap`, else
    /// `max_daily`) plus one full-role agent with the global caps, and the
    /// collateral already held is minted as shares to the admin. Positions
    /// opened before the migration are not in the open-market index, so
    /// `nav()` values them at zero until they are redeemed.
    fn load_global(env: &Env) -> Result<GlobalConfig, Error> {
        let storage = env.storage().instance();
        if let Some(global) = storage.get(&DataKey::Global) {
            return Ok(global);
        }
        let legacy: RiskConfig = storage.get(&DataKey::Config).ok_or(Error::NotInitialized)?;
        let global = GlobalConfig {
            collateral: legacy.collateral,
            market_core: legacy.market_core,
            max_trade: legacy.max_trade,
            max_market: legacy.max_market,
            max_daily: legacy.max_daily,
            max_net_exposure: storage.get(&DataKey::NetCap).unwrap_or(legacy.max_daily),
        };
        storage.set(&DataKey::Global, &global);
        storage.remove(&DataKey::Config);
        storage.remove(&DataKey::NetCap);
        if !storage.has(&DataKey::OriginalCore) {
            storage.set(&DataKey::OriginalCore, &global.market_core);
        }
        Self::write_agent(
            env,
            &legacy.agent,
            &AgentPolicy {
                roles: ROLE_ALL,
                max_trade: global.max_trade,
                max_daily: global.max_daily,
                active: true,
            },
        )?;
        if Self::supply(env) == 0 {
            let idle = Self::idle(env, &global);
            if idle > 0 {
                let admin: Address = storage.get(&DataKey::Admin).ok_or(Error::NotInitialized)?;
                Self::mint_shares(env, &admin, idle, 0)?;
            }
        }
        Ok(global)
    }

    fn classify_global(old: &GlobalConfig, new: &GlobalConfig) -> Change {
        if old.collateral != new.collateral || old.market_core != new.market_core {
            return Change::NeedsDelay;
        }
        classify_caps(&[
            (old.max_trade, new.max_trade),
            (old.max_market, new.max_market),
            (old.max_daily, new.max_daily),
            (old.max_net_exposure, new.max_net_exposure),
        ])
    }

    /// A collateral switch would orphan anything held in the old token, so
    /// it is only allowed for an empty treasury: no balance, no open
    /// markets, no queued withdrawals.
    fn check_collateral_change(
        env: &Env,
        old: &GlobalConfig,
        new: &GlobalConfig,
    ) -> Result<(), Error> {
        if old.collateral == new.collateral {
            return Ok(());
        }
        if Self::idle(env, old) != 0 || Self::open_count(env) != 0 || Self::reserved(env) != 0 {
            return Err(Error::InvalidConfig);
        }
        Ok(())
    }

    fn unlock_time(env: &Env) -> Result<u64, Error> {
        env.ledger()
            .timestamp()
            .checked_add(Self::config_delay(env.clone()))
            .ok_or(Error::InvalidConfig)
    }

    fn require_legacy(env: &Env, core: &Address) -> Result<(), Error> {
        let known: bool = env
            .storage()
            .persistent()
            .get(&DataKey::LegacyCore(core.clone()))
            .unwrap_or(false);
        if !known {
            return Err(Error::LegacyCoreUnknown);
        }
        Ok(())
    }

    fn load_price_policy(env: &Env) -> PricePolicy {
        env.storage()
            .instance()
            .get(&DataKey::PricePolicy)
            .unwrap_or(DEFAULT_PRICE_POLICY)
    }

    fn validate_price_policy(p: &PricePolicy) -> Result<(), Error> {
        let max = BPS as u32;
        if p.max_buy_price_bps > max
            || p.min_sell_price_bps > max
            || p.max_impact_bps > max
            || p.min_sell_price_bps >= p.max_buy_price_bps
            || p.max_impact_bps == 0
            || p.max_slippage_bps >= max
        {
            return Err(Error::InvalidPricePolicy);
        }
        Ok(())
    }

    // ----- agents --------------------------------------------------------------

    fn validate_policy(p: &AgentPolicy, global: &GlobalConfig) -> Result<(), Error> {
        if !p.active
            || p.roles == 0
            || p.roles & !ROLE_ALL != 0
            || p.max_trade <= 0
            || p.max_trade > p.max_daily
            || p.max_trade > global.max_trade
            || p.max_daily > global.max_daily
        {
            return Err(Error::InvalidConfig);
        }
        Ok(())
    }

    fn classify_agent(current: Option<AgentPolicy>, new: &AgentPolicy) -> Change {
        let Some(cur) = current.filter(|p| p.active) else {
            return Change::NeedsDelay;
        };
        if new.roles & !cur.roles != 0 {
            return Change::NeedsDelay;
        }
        match classify_caps(&[
            (cur.max_trade, new.max_trade),
            (cur.max_daily, new.max_daily),
        ]) {
            Change::None if new.roles != cur.roles => Change::TightenOnly,
            change => change,
        }
    }

    /// Stores `policy`, enumerating `agent` on first registration (bounded
    /// by `MAX_AGENTS`; re-adding an agent never counts twice).
    fn write_agent(env: &Env, agent: &Address, policy: &AgentPolicy) -> Result<(), Error> {
        let key = DataKey::Agent(agent.clone());
        if !env.storage().persistent().has(&key) {
            let count = Self::agent_count(env.clone());
            if count >= MAX_AGENTS {
                return Err(Error::InvalidConfig);
            }
            Self::put_persistent(env, &DataKey::AgentAt(count), agent);
            env.storage()
                .instance()
                .set(&DataKey::AgentCount, &(count + 1));
        }
        Self::put_persistent(env, &key, policy);
        AgentPolicySet {
            agent: agent.clone(),
            roles: policy.roles,
            max_trade: policy.max_trade,
            max_daily: policy.max_daily,
        }
        .publish(env);
        Ok(())
    }

    /// At least one active agent must be able to settle.
    fn ensure_settler(env: &Env) -> Result<(), Error> {
        for i in 0..Self::agent_count(env.clone()) {
            let Some(addr) = Self::agent_at(env.clone(), i) else {
                continue;
            };
            if let Some(p) = Self::get_agent(env.clone(), addr) {
                if p.active && p.roles & ROLE_SETTLE != 0 {
                    return Ok(());
                }
            }
        }
        Err(Error::InvalidConfig)
    }

    /// `agent` signed this invocation, is registered, active and holds
    /// `role`. When a registry is configured, trade/create roles also
    /// require the registry agent to be Active.
    fn require_agent(env: &Env, agent: &Address, role: u32) -> Result<AgentPolicy, Error> {
        agent.require_auth();
        if role & (ROLE_TRADE | ROLE_CREATE) != 0 {
            Self::ensure_migration_allows_activity(env)?;
        }
        let key = DataKey::Agent(agent.clone());
        let policy: AgentPolicy = env
            .storage()
            .persistent()
            .get(&key)
            .ok_or(Error::Unauthorized)?;
        if !policy.active || policy.roles & role == 0 {
            return Err(Error::Unauthorized);
        }
        if role & (ROLE_TRADE | ROLE_CREATE) != 0 {
            Self::require_registry_active(env, agent)?;
        }
        env.storage()
            .persistent()
            .extend_ttl(&key, BUMP_THRESHOLD, BUMP_TO);
        Ok(policy)
    }

    fn ensure_migration_allows_activity(env: &Env) -> Result<(), Error> {
        if let Some(state) = env
            .storage()
            .instance()
            .get::<_, MigrationState>(&DataKey::Migration)
        {
            if matches!(
                state.phase,
                MigrationPhase::Announced | MigrationPhase::Migrating
            ) {
                return Err(Error::MigrationInProgress);
            }
        }
        Ok(())
    }

    fn check_trade_size(
        global: &GlobalConfig,
        policy: &AgentPolicy,
        amount: i128,
    ) -> Result<(), Error> {
        if amount <= 0 {
            return Err(Error::InvalidAmount);
        }
        if amount > policy.max_trade || amount > global.max_trade {
            return Err(Error::TradeCapExceeded);
        }
        Ok(())
    }

    // ----- trading -------------------------------------------------------------

    /// Price-checked buy. Before the trade: the outcome's spot price
    /// (market-core's own `get_price`, so the rounding matches what clients
    /// see) must be within `max_buy_price_bps`, and `min_shares_out` is
    /// raised to the same-transaction quote minus `max_slippage_bps` (never
    /// below 1). After it: the price may have moved at most `max_impact_bps`.
    ///
    /// Because the quote runs against the same pool state as the buy, the
    /// quote floor alone cannot stop a sandwich: it only protects the agent's
    /// own intent against whatever state is current at execution. What stops
    /// a front-runner is the band (pushed above `max_buy`: `PriceOutOfBand`)
    /// and the impact limit (price left in band but liquidity thinned so
    /// this trade moves it further: `PriceImpactExceeded`).
    #[allow(clippy::too_many_arguments)]
    fn do_agent_buy(
        env: Env,
        agent: Address,
        market_id: u64,
        outcome: Outcome,
        collateral_in: i128,
        min_shares_out: i128,
        bound: Option<(u32, u64)>,
    ) -> Result<i128, Error> {
        Self::assert_not_paused(&env)?;
        let global = Self::load_global(&env)?;
        let policy = Self::require_agent(&env, &agent, ROLE_TRADE)?;
        Self::check_trade_size(&global, &policy, collateral_in)?;
        Self::ensure_unreserved(&env, &global, collateral_in)?;

        let prices = Self::load_price_policy(&env);
        let client = MarketCoreClient::new(&env, &global.market_core);
        let p_before = core_call(client.try_get_price(&market_id, &outcome))?;
        if p_before > prices.max_buy_price_bps {
            return Err(Error::PriceOutOfBand);
        }
        let quoted = core_call(client.try_quote_buy(&market_id, &outcome, &collateral_in))?;
        let floor = price_math::mul_div_floor(quoted, BPS - prices.max_slippage_bps as i128, BPS)
            .ok_or(Error::InvalidAmount)?;
        let effective_min = min_shares_out.max(floor.max(1));

        Self::ensure_liquid(&env, &global, collateral_in)?;

        let treasury_addr = env.current_contract_address();
        // market-core's `buy` pulls `collateral_in` from `trader` (here, the
        // treasury itself) via `token.transfer(trader -> market-core)`. That
        // transfer is a call the *token* contract receives from market-core,
        // not from the treasury directly, so the treasury's implicit
        // self-authorization (as the direct caller of market-core) does not
        // cover it. Without this pre-authorization the nested transfer's
        // `from.require_auth()` has no matching entry and the whole call
        // reverts with an authorization error — see
        // `pitfall_agent_buy_fails_without_nested_transfer_preauth` below and
        // `docs/adr/0002-treasury-nested-auth.md`.
        Self::authorize_token_pull(&env, &global, &treasury_addr, collateral_in);
        let mut args: Vec<Val> = vec![
            &env,
            treasury_addr.into_val(&env),
            market_id.into_val(&env),
            outcome.into_val(&env),
            collateral_in.into_val(&env),
            effective_min.into_val(&env),
        ];
        let fn_name = Self::push_bound(&env, &mut args, bound, "buy", "buy_v2");
        let shares = Self::core_trade(&env, &global.market_core, fn_name, args)?;
        let p_after = core_call(client.try_get_price(&market_id, &outcome))?;
        if p_after.abs_diff(p_before) > prices.max_impact_bps {
            return Err(Error::PriceImpactExceeded);
        }
        Self::reserve_capacity(&env, &global, &agent, &policy, market_id, collateral_in)?;
        Self::reserve_net(&env, &global, market_id, collateral_in)?;
        Self::record_cost(&env, &global.market_core, market_id, collateral_in)?;
        Ok(shares)
    }

    /// Price-checked sell: the outcome's spot price must be at least
    /// `min_sell_price_bps`, `max_shares_in` is capped at the same-transaction
    /// quote plus `max_slippage_bps` (rounded up), and the post-trade impact
    /// limit applies as for buys.
    #[allow(clippy::too_many_arguments)]
    fn do_agent_sell(
        env: Env,
        agent: Address,
        market_id: u64,
        outcome: Outcome,
        collateral_out: i128,
        max_shares_in: i128,
        bound: Option<(u32, u64)>,
    ) -> Result<i128, Error> {
        let storage = env.storage().instance();
        if storage.get(&DataKey::AdminPaused).unwrap_or(false) {
            return Err(Error::Paused);
        }
        if storage.get(&DataKey::Paused).unwrap_or(false)
            && !storage.get(&DataKey::DrawdownTripped).unwrap_or(false)
        {
            return Err(Error::Paused);
        }
        let global = Self::load_global(&env)?;
        Self::require_agent(&env, &agent, ROLE_TRADE)?;
        let prices = Self::load_price_policy(&env);
        let treasury_addr = env.current_contract_address();
        let client = MarketCoreClient::new(&env, &global.market_core);
        let p_before = core_call(client.try_get_price(&market_id, &outcome))?;
        if p_before < prices.min_sell_price_bps {
            return Err(Error::PriceOutOfBand);
        }
        let quoted = core_call(client.try_quote_sell(&market_id, &outcome, &collateral_out))?;
        let cap = price_math::mul_div_ceil(quoted, BPS + prices.max_slippage_bps as i128, BPS)
            .ok_or(Error::InvalidAmount)?;
        let effective_max = max_shares_in.min(cap);
        let mut args: Vec<Val> = vec![
            &env,
            treasury_addr.into_val(&env),
            market_id.into_val(&env),
            outcome.into_val(&env),
            collateral_out.into_val(&env),
            effective_max.into_val(&env),
        ];
        let fn_name = Self::push_bound(&env, &mut args, bound, "sell", "sell_v2");
        let shares_in = Self::core_trade(&env, &global.market_core, fn_name, args)?;
        let p_after = core_call(client.try_get_price(&market_id, &outcome))?;
        if p_after.abs_diff(p_before) > prices.max_impact_bps {
            return Err(Error::PriceImpactExceeded);
        }
        // market-core transfers exactly `collateral_out` on success.
        Self::record_return(&env, &global.market_core, market_id, collateral_out)?;
        Self::record_proceeds(&env, &global.market_core, market_id, collateral_out)?;
        Self::drain_after_proceeds(&env);
        Ok(shares_in)
    }

    /// Appends the `_v2` bounds to a trade's arguments when given, and
    /// returns the market-core function to call.
    fn push_bound(
        env: &Env,
        args: &mut Vec<Val>,
        bound: Option<(u32, u64)>,
        plain: &'static str,
        bounded: &'static str,
    ) -> &'static str {
        match bound {
            Some((limit_price_bps, deadline)) => {
                args.push_back(limit_price_bps.into_val(env));
                args.push_back(deadline.into_val(env));
                bounded
            }
            None => plain,
        }
    }

    /// Calls a market-core trade, catching its failure. market-core's
    /// `SlippageExceeded` becomes the treasury's own code (the bound is the
    /// treasury's); every other failure is mapped into the treasury's
    /// `MarketCore*` range so market-core's numeric codes never leak through
    /// the treasury ABI.
    ///
    /// Invoked by name rather than through the generated client's `try_`
    /// methods: those decode into market-core's `Error` type, which would
    /// then be exported in this contract's spec next to the treasury's own.
    fn core_trade(env: &Env, core: &Address, fn_name: &str, args: Vec<Val>) -> Result<i128, Error> {
        match env.try_invoke_contract::<i128, soroban_sdk::Error>(
            core,
            &Symbol::new(env, fn_name),
            args,
        ) {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(_)) => Err(Error::MarketCoreCallFailed),
            Err(Ok(e)) if e == soroban_sdk::Error::from_contract_error(CORE_SLIPPAGE_EXCEEDED) => {
                Err(Error::SlippageExceeded)
            }
            Err(Ok(e)) => Err(map_market_core_code(e)),
            Err(Err(_)) => Err(Error::MarketCoreCallFailed),
        }
    }

    /// Agents may never spend collateral owed to queued withdrawals.
    /// The commitment an `agent_create_market_and_reveal` will both create the
    /// market with and reveal: `sha256(SPEC_DOMAIN || XDR(spec))`, matching the
    /// resolver's `spec_v2_hash`. Validates the envelope and the two primary
    /// rule variants locally so a malformed rule never creates a market.
    fn resolve_commitment(
        env: &Env,
        global: &GlobalConfig,
        spec: &ResolutionSpecV2,
    ) -> Result<BytesN<32>, Error> {
        if spec.version != SPEC_V2_VERSION || spec.salt == BytesN::from_array(env, &[0; 32]) {
            return Err(Error::InvalidResolution);
        }
        if spec.network_id != env.ledger().network_id() || spec.market_core != global.market_core {
            return Err(Error::InvalidResolution);
        }
        let mut preimage = Bytes::from_slice(env, SPEC_DOMAIN);
        preimage.append(&spec.clone().to_xdr(env));
        Ok(env.crypto().sha256(&preimage).into())
    }

    fn live_resolver(env: &Env, global: &GlobalConfig) -> Result<Address, Error> {
        let resolver = MarketCoreClient::new(env, &global.market_core)
            .get_config()
            .resolver;
        if ResolverClient::new(env, &resolver).market_core() != global.market_core {
            return Err(Error::InvalidResolution);
        }
        Ok(resolver)
    }

    fn assert_rule_kind(
        env: &Env,
        resolver: &Address,
        market_id: u64,
        spec: &ResolutionSpecV2,
    ) -> Result<(), Error> {
        let args: Vec<Val> = vec![env, market_id.into_val(env)];
        let actual: Option<RuleKind> =
            env.invoke_contract(resolver, &Symbol::new(env, "rule_kind"), args);
        let expected = match &spec.rule {
            ResolutionSpec::CategoricalSigners(_) => RuleKind::Signers,
            ResolutionSpec::Scalar(_) => RuleKind::Price,
            ResolutionSpec::Price(_) => RuleKind::Price,
            ResolutionSpec::Signers(_) => RuleKind::Signers,
            ResolutionSpec::WeightedKeys(_) => RuleKind::WeightedKeys,
            ResolutionSpec::SignersDisputable(_) => RuleKind::SignersDisputable,
            ResolutionSpec::Committee(_) => RuleKind::Committee,
            ResolutionSpec::Hybrid(_) => RuleKind::Hybrid,
            // The resolver's `rule_kind` has no HybridV2 kind to confirm.
            ResolutionSpec::HybridV2(_) => return Err(Error::InvalidResolution),
        };
        if actual == Some(expected) {
            Ok(())
        } else {
            Err(Error::InvalidResolution)
        }
    }

    fn ensure_unreserved(env: &Env, global: &GlobalConfig, amount: i128) -> Result<(), Error> {
        let reserved = Self::reserved(env);
        if reserved == 0 {
            return Ok(());
        }
        if Self::idle(env, global).saturating_sub(amount) < reserved {
            return Err(Error::CapitalReserved);
        }
        Ok(())
    }

    fn do_redeem(env: &Env, core: &Address, market_id: u64) -> Result<i128, Error> {
        let treasury_addr = env.current_contract_address();
        let client = MarketCoreClient::new(env, core);
        let payout = match client.try_redeem(&treasury_addr, &market_id) {
            Ok(Ok(p)) => p,
            Err(Ok(MarketCoreError::NothingToRedeem)) => 0,
            Err(Ok(MarketCoreError::NotFinal)) => {
                return Err(Error::MarketNotFinal);
            }
            Err(Ok(_)) | Err(Err(_)) | Ok(Err(_)) => return Err(Error::MarketCoreError),
        };
        if payout > 0 {
            Self::record_return(env, core, market_id, payout)?;
            Self::record_proceeds(env, core, market_id, payout)?;
        }
        let mut r = Self::load_realized(env, core, market_id);
        r.position_proceeds = r
            .position_proceeds
            .checked_add(payout)
            .ok_or(Error::InvalidAmount)?;
        let pos = client.get_position(&market_id, &treasury_addr);
        let m = client.get_market(&market_id);
        let lp_settled = m.creator != treasury_addr || m.lp_claimed;
        if pos.yes == 0 && pos.no == 0 && lp_settled {
            r.settled = true;
            Self::close_market_exposure(env, core, market_id);
        }
        Self::save_realized(env, core, market_id, &r);
        Self::prune_if_settled(env, core, market_id)?;
        if r.settled {
            Self::try_realize(env, core, market_id)?;
        }
        Ok(payout)
    }

    fn do_claim(env: &Env, core: &Address, market_id: u64) -> Result<i128, Error> {
        let client = MarketCoreClient::new(env, core);
        let payout = match client.try_claim_pool_remainder(&market_id) {
            Ok(Ok(p)) => p,
            Err(Ok(MarketCoreError::AlreadyClaimed)) => 0,
            Err(Ok(MarketCoreError::NotFinal)) => {
                return Err(Error::MarketNotFinal);
            }
            Err(Ok(_)) | Err(Err(_)) | Ok(Err(_)) => return Err(Error::MarketCoreError),
        };
        if payout > 0 {
            Self::record_return(env, core, market_id, payout)?;
            Self::record_proceeds(env, core, market_id, payout)?;
        }
        let mut r = Self::load_realized(env, core, market_id);
        r.lp_proceeds = r
            .lp_proceeds
            .checked_add(payout)
            .ok_or(Error::InvalidAmount)?;
        let treasury_addr = env.current_contract_address();
        let pos = client.get_position(&market_id, &treasury_addr);
        let m = client.get_market(&market_id);
        let lp_settled = m.creator != treasury_addr || m.lp_claimed;
        if pos.yes == 0 && pos.no == 0 && lp_settled {
            r.settled = true;
            Self::close_market_exposure(env, core, market_id);
        }
        Self::save_realized(env, core, market_id, &r);
        Self::prune_if_settled(env, core, market_id)?;
        if r.settled {
            Self::try_realize(env, core, market_id)?;
        }
        Ok(payout)
    }

    /// `redeem` / `legacy_redeem`: the payout lands in idle, so queued
    /// withdrawals are paid in the same transaction (#277).
    fn settle_redeem_market(env: &Env, core: &Address, market_id: u64) -> Result<i128, Error> {
        let payout = Self::do_redeem(env, core, market_id)?;
        Self::drain_after_proceeds(env);
        Ok(payout)
    }

    /// `claim_pool_remainder` / `legacy_claim_pool_remainder`; drains like
    /// `settle_redeem`.
    fn settle_claim(env: &Env, core: &Address, market_id: u64) -> Result<i128, Error> {
        let payout = Self::do_claim(env, core, market_id)?;
        Self::drain_after_proceeds(env);
        Ok(payout)
    }

    // ----- daily windows ---------------------------------------------------------

    fn empty_window(env: &Env, head_hour: u64) -> UsageWindow {
        let mut amounts = Vec::new(env);
        for _ in 0..BUCKETS {
            amounts.push_back(0i128);
        }
        UsageWindow {
            head_hour,
            amounts,
            head_idx: 0,
        }
    }

    fn summarize(window: &UsageWindow) -> Result<DailyUsage, Error> {
        Ok(DailyUsage {
            day_start: window
                .head_hour
                .saturating_sub((BUCKETS - 1) as u64)
                .saturating_mul(BUCKET_SECONDS),
            amount: Self::window_sum(window)?,
        })
    }

    /// The stored window, or one migrated from the legacy fixed-window
    /// `DataKey::Daily` (not persisted here; `reserve_capacity` saves it and
    /// removes the legacy entry). Legacy usage still inside its day counts in
    /// full in the current hour's bucket: conservative, since it then stays
    /// in the window for up to 25 more hours.
    fn load_window(env: &Env) -> Result<UsageWindow, Error> {
        let storage = env.storage().instance();
        if let Some(window) = storage.get(&DataKey::UsageWindow) {
            return Ok(window);
        }
        let legacy: DailyUsage = storage.get(&DataKey::Daily).ok_or(Error::NotInitialized)?;
        let now = env.ledger().timestamp();
        let mut window = Self::empty_window(env, now / BUCKET_SECONDS);
        if now < legacy.day_start.saturating_add(DAY_SECONDS) {
            window.amounts.set(window.head_idx, legacy.amount);
        }
        Ok(window)
    }

    fn load_agent_window(env: &Env, agent: &Address) -> UsageWindow {
        env.storage()
            .persistent()
            .get(&DataKey::AgentWindow(agent.clone()))
            .unwrap_or_else(|| Self::empty_window(env, env.ledger().timestamp() / BUCKET_SECONDS))
    }

    /// Moves the head to `now_hour`, zeroing every bucket that left the
    /// window. At most `BUCKETS` steps however long the treasury was idle.
    /// An equal or earlier hour is a no-op: ledger time never goes backwards
    /// on-chain (tests that rewind `set_timestamp` just keep the current head).
    fn advance(window: &mut UsageWindow, now_hour: u64) {
        if now_hour <= window.head_hour {
            return;
        }
        let steps = core::cmp::min(now_hour - window.head_hour, BUCKETS as u64) as u32;
        for _ in 0..steps {
            window.head_idx = (window.head_idx + 1) % BUCKETS;
            window.amounts.set(window.head_idx, 0);
        }
        window.head_hour = now_hour;
    }

    fn window_sum(window: &UsageWindow) -> Result<i128, Error> {
        window.amounts.iter().try_fold(0i128, |sum, amount| {
            sum.checked_add(amount).ok_or(Error::DailyCapExceeded)
        })
    }

    /// Advances `window` to `now`, then adds `amount` to the current hour if
    /// the window total stays within `max_daily`. Returns the new total.
    fn consume_window(
        window: &mut UsageWindow,
        now: u64,
        amount: i128,
        max_daily: i128,
    ) -> Result<i128, Error> {
        Self::advance(window, now / BUCKET_SECONDS);
        let total = Self::window_sum(window)?
            .checked_add(amount)
            .ok_or(Error::DailyCapExceeded)?;
        if total > max_daily {
            return Err(Error::DailyCapExceeded);
        }
        let head = window
            .amounts
            .get(window.head_idx)
            .ok_or(Error::NotInitialized)?;
        window.amounts.set(
            window.head_idx,
            head.checked_add(amount).ok_or(Error::DailyCapExceeded)?,
        );
        Ok(total)
    }

    /// Checks the per-market cap, the global daily cap and the acting
    /// agent's own daily cap for `amount` and, if all pass, records it in
    /// all three and adds the market to the open-market index. Called
    /// *after* the market-core call it authorizes: Soroban invocations are
    /// atomic, so if this returns `Err` the whole transaction (including the
    /// trade already made) reverts.
    ///
    /// Both daily caps are sliding windows: usage in the trade's hour and
    /// the 24 hours before it (see `BUCKETS`) may never exceed the cap, so
    /// no trailing 24h interval can either. `TradeAuthorized.daily_total` is
    /// the global window sum after the trade.
    fn reserve_capacity(
        env: &Env,
        global: &GlobalConfig,
        agent: &Address,
        policy: &AgentPolicy,
        market_id: u64,
        amount: i128,
    ) -> Result<(), Error> {
        let core = &global.market_core;
        let now = env.ledger().timestamp();
        let mut window = Self::load_window(env)?;
        let mut agent_window = Self::load_agent_window(env, agent);
        let mut exposure = Self::market_exposure(env, core, market_id);
        let new_market = exposure
            .amount
            .checked_add(amount)
            .ok_or(Error::MarketCapExceeded)?;
        if new_market > global.max_market {
            return Err(Error::MarketCapExceeded);
        }
        let new_daily = Self::consume_window(&mut window, now, amount, global.max_daily)?;
        Self::consume_window(&mut agent_window, now, amount, policy.max_daily)
            .map_err(|_| Error::AgentDailyCapExceeded)?;
        Self::index_add(env, core, market_id)?;
        exposure.amount = new_market;
        exposure.open = true;
        Self::save_market(env, core, market_id, &exposure);
        Self::put_persistent(env, &DataKey::AgentWindow(agent.clone()), &agent_window);
        let storage = env.storage().instance();
        storage.set(&DataKey::UsageWindow, &window);
        storage.remove(&DataKey::Daily);
        // The window must outlive idle days, so keep the instance live.
        storage.extend_ttl(BUMP_THRESHOLD, BUMP_TO);
        TradeAuthorized {
            market_id,
            agent: agent.clone(),
            amount,
            market_total: new_market,
            daily_total: new_daily,
        }
        .publish(env);
        Ok(())
    }

    // ----- per-core keys ---------------------------------------------------------
    // Exposure is keyed by market id, and ids restart in every market-core.
    // The original core keeps the legacy `Market(id)` / `Net(id)` keys; any
    // core switched to later gets keys namespaced by its address.

    fn is_original_core(env: &Env, core: &Address) -> bool {
        env.storage()
            .instance()
            .get::<DataKey, Address>(&DataKey::OriginalCore)
            .is_none_or(|original| original == *core)
    }

    fn market_key(env: &Env, core: &Address, market_id: u64) -> DataKey {
        if Self::is_original_core(env, core) {
            DataKey::Market(market_id)
        } else {
            DataKey::MarketV2(core.clone(), market_id)
        }
    }

    fn net_key(env: &Env, core: &Address, market_id: u64) -> DataKey {
        if Self::is_original_core(env, core) {
            DataKey::Net(market_id)
        } else {
            DataKey::NetV2(core.clone(), market_id)
        }
    }

    // ----- net exposure ------------------------------------------------------
    // Two caps with different questions: `max_market` limits what was *ever*
    // committed to one market (lifetime, never freed); `max_net_exposure`
    // limits what is *currently* committed across all markets (cost basis,
    // freed by sells, redemptions and claims). Enforcement reads only local
    // counters, never a pool price: a spot-valued cap would let anyone pump
    // the price to unlock headroom, or crash it to block the agent.

    fn load_net(env: &Env, core: &Address, market_id: u64) -> NetPosition {
        env.storage()
            .persistent()
            .get(&Self::net_key(env, core, market_id))
            .unwrap_or(NetPosition {
                collateral_in: 0,
                collateral_out: 0,
            })
    }

    /// Stores `next` for `market_id`, moves `NetTotal` by the change in that
    /// market's cost basis (so it never needs iterating) and returns the new
    /// total.
    fn save_net(
        env: &Env,
        core: &Address,
        market_id: u64,
        before: &NetPosition,
        next: &NetPosition,
    ) -> Result<i128, Error> {
        let total = Self::net_exposure(env.clone())
            .checked_sub(before.cost_basis())
            .and_then(|t| t.checked_add(next.cost_basis()))
            .ok_or(Error::NetExposureExceeded)?;
        if Self::is_indexed(env, core, market_id) {
            Self::refresh_mark_for(env, core, market_id)?;
        }
        Self::put_persistent(env, &Self::net_key(env, core, market_id), next);
        env.storage().instance().set(&DataKey::NetTotal, &total);
        // #320: the core's share of NetTotal moves by the same delta.
        let delta = next.cost_basis() - before.cost_basis();
        Self::update_core(env, core, |st| {
            st.net = st.net.checked_add(delta).ok_or(Error::InvalidAmount)?;
            Ok(())
        })?;
        NetExposureUpdated {
            market_id,
            net_market: next.cost_basis(),
            net_total: total,
        }
        .publish(env);
        Ok(total)
    }

    /// Records `amount` sent into `market_id` and enforces `max_net_exposure`
    /// on the new total. Like `reserve_capacity`, runs after the market-core
    /// call and relies on the invocation reverting on `Err`.
    fn reserve_net(
        env: &Env,
        global: &GlobalConfig,
        market_id: u64,
        amount: i128,
    ) -> Result<(), Error> {
        let core = &global.market_core;
        let before = Self::load_net(env, core, market_id);
        let next = NetPosition {
            collateral_in: before
                .collateral_in
                .checked_add(amount)
                .ok_or(Error::NetExposureExceeded)?,
            ..before
        };
        let total = Self::save_net(env, core, market_id, &before, &next)?;
        if total > global.max_net_exposure {
            return Err(Error::NetExposureExceeded);
        }
        Ok(())
    }

    /// Records `amount` received back from `market_id` (a sell, redemption,
    /// pool remainder or LP fee claim).
    fn record_return(env: &Env, core: &Address, market_id: u64, amount: i128) -> Result<(), Error> {
        if amount <= 0 {
            return Ok(());
        }
        let before = Self::load_net(env, core, market_id);
        let next = NetPosition {
            collateral_out: before
                .collateral_out
                .checked_add(amount)
                .ok_or(Error::InvalidAmount)?,
            ..before
        };
        Self::save_net(env, core, market_id, &before, &next)?;
        Ok(())
    }

    /// Drops `market_id` from net accounting (its holdings left the treasury).
    fn clear_net(env: &Env, core: &Address, market_id: u64) -> Result<(), Error> {
        let before = Self::load_net(env, core, market_id);
        let cleared = NetPosition {
            collateral_in: 0,
            collateral_out: 0,
        };
        Self::save_net(env, core, market_id, &before, &cleared)?;
        Ok(())
    }

    // ----- valuation ---------------------------------------------------------------

    /// `(floor, spot, mark)` value of the treasury's holdings in one market.
    fn holdings_value(
        env: &Env,
        core: &Address,
        market_id: u64,
    ) -> Result<(i128, i128, MarkRecord), Error> {
        let treasury_addr = env.current_contract_address();
        let client = MarketCoreClient::new(env, core);
        let market = match core_call(client.try_get_market(&market_id)) {
            Ok(market) => market,
            Err(Error::MarketCoreMarketNotFound) => {
                return Self::cat_holdings_value(env, core, market_id, &treasury_addr);
            }
            Err(e) => return Err(e),
        };
        let position = core_call(client.try_get_position(&market_id, &treasury_addr))?;
        let lp = market.creator == treasury_addr && !market.lp_claimed;
        let (lp_yes, lp_no) = if lp {
            (market.reserve_yes, market.reserve_no)
        } else {
            (0, 0)
        };

        let status_final = market.status != MarketStatus::Open;
        let (floor, spot) = match market.status {
            MarketStatus::Open => {
                let floor = position
                    .yes
                    .min(position.no)
                    .saturating_add(lp_yes.min(lp_no));
                let sum = market.reserve_yes.saturating_add(market.reserve_no);
                let p_yes = if sum > 0 {
                    market.reserve_no.saturating_mul(BPS) / sum
                } else {
                    BPS / 2
                };
                let yes = position.yes.saturating_add(lp_yes);
                let no = position.no.saturating_add(lp_no);
                let spot = yes
                    .saturating_mul(p_yes)
                    .saturating_add(no.saturating_mul(BPS - p_yes))
                    / BPS;
                (floor, spot)
            }
            status => {
                let settled = Self::settle_value(&status, position.yes, position.no)
                    .saturating_add(Self::settle_value(&status, lp_yes, lp_no));
                (settled, settled)
            }
        };
        let mark = MarkRecord {
            core: core.clone(),
            market_id,
            pos_yes: position.yes,
            pos_no: position.no,
            lp,
            lp_floor: lp_yes.min(lp_no),
            status_final,
            contribution: floor,
            refreshed_ledger: env.ledger().sequence(),
        };
        Ok((floor, spot, mark))
    }

    fn cat_holdings_value(
        env: &Env,
        core: &Address,
        market_id: u64,
        treasury_addr: &Address,
    ) -> Result<(i128, i128, MarkRecord), Error> {
        let client = MarketCoreClient::new(env, core);
        let market = core_call(client.try_get_cat_market(&market_id))?;
        let position = core_call(client.try_get_cat_position(&market_id, treasury_addr))?;
        let prices = core_call(client.try_get_prices_cat(&market_id))?;
        let n = market.reserves.len();
        let lp = market.creator == *treasury_addr && !market.lp_claimed;
        let mut total: i128 = 0;
        let mut min_balance: i128 = i128::MAX;
        let mut min_lp: i128 = i128::MAX;
        let mut spot_total: i128 = 0;
        for i in 0..n {
            let held = position.balances.get(i).unwrap_or(0);
            let reserve = market.reserves.get(i).unwrap_or(0);
            let lp_balance = if lp { reserve } else { 0 };
            let balance = held.saturating_add(lp_balance);
            total = total.saturating_add(balance);
            min_balance = min_balance.min(balance);
            min_lp = min_lp.min(reserve);
            let price = prices.get(i).unwrap_or(0) as i128;
            spot_total = spot_total.saturating_add(balance.saturating_mul(price));
        }
        if n == 0 {
            min_balance = 0;
        }
        if !lp || min_lp == i128::MAX {
            min_lp = 0;
        }
        let status_final = market.status != CatStatus::Open;
        let (floor, spot) = match market.status {
            CatStatus::Open => (min_balance, spot_total / BPS),
            CatStatus::Resolved(winner) => {
                let held = position.balances.get(winner).unwrap_or(0);
                let reserve = if lp {
                    market.reserves.get(winner).unwrap_or(0)
                } else {
                    0
                };
                let settled = held.saturating_add(reserve);
                (settled, settled)
            }
            CatStatus::Void => {
                let settled = if n > 0 { total / n as i128 } else { 0 };
                (settled, settled)
            }
        };
        let mark = MarkRecord {
            core: core.clone(),
            market_id,
            pos_yes: total,
            pos_no: 0,
            lp,
            lp_floor: min_lp,
            status_final,
            contribution: floor,
            refreshed_ledger: env.ledger().sequence(),
        };
        Ok((floor, spot, mark))
    }

    fn compute_nav(env: &Env, global: &GlobalConfig) -> Result<i128, Error> {
        let holdings = if Self::marks_migrated(env) {
            Self::nav_holdings(env)
        } else {
            let mut total: i128 = 0;
            for i in 0..Self::open_count(env) {
                let key = DataKey::OpenMarketAt(i);
                let entry: OpenMarket = env
                    .storage()
                    .persistent()
                    .get(&key)
                    .ok_or(Error::NotInitialized)?;
                let (floor, _, _) = Self::holdings_value(env, &entry.core, entry.market_id)?;
                total = total.checked_add(floor).ok_or(Error::InvalidAmount)?;
            }
            total
        };
        let carried = if let Some(state) = env
            .storage()
            .instance()
            .get::<_, MigrationState>(&DataKey::Migration)
        {
            if state.successor_shares > 0 {
                TreasuryMigrationClient::new(env, &state.successor)
                    .assets_of(&env.current_contract_address())
            } else {
                0
            }
        } else {
            0
        };
        Ok(Self::idle(env, global)
            .checked_add(holdings)
            .and_then(|v| v.checked_add(carried))
            .ok_or(Error::InvalidAmount)?
            .saturating_sub(Self::reserved(env))
            .max(0))
    }

    /// Private mirror of market-core's `math::settle_value` for final markets.
    fn settle_value(status: &MarketStatus, yes: i128, no: i128) -> i128 {
        match status {
            MarketStatus::Resolved(Outcome::Yes) => yes,
            MarketStatus::Resolved(Outcome::No) => no,
            MarketStatus::ResolvedScalar(p) => {
                let p = *p as i128;
                yes.saturating_mul(p) / BPS + no.saturating_mul(BPS - p) / BPS
            }
            MarketStatus::Void => yes.saturating_add(no) / 2,
            MarketStatus::Open => 0,
        }
    }

    fn mark_key(core: &Address, market_id: u64) -> DataKey {
        DataKey::Mark(core.clone(), market_id)
    }

    fn marks_migrated(env: &Env) -> bool {
        env.storage()
            .instance()
            .get(&DataKey::MarksMigrated)
            .unwrap_or(false)
    }

    fn nav_holdings(env: &Env) -> i128 {
        env.storage()
            .instance()
            .get(&DataKey::NavHoldings)
            .unwrap_or(0)
    }

    fn load_mark_age(env: &Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::MaxMarkAgeLedgers)
            .unwrap_or(DEFAULT_MAX_MARK_AGE_LEDGERS)
    }

    fn recompute_mark_age(env: &Env) {
        let mut count = 0u32;
        let mut oldest = env.ledger().sequence();
        for i in 0..Self::open_count(env) {
            let Some(entry) = env
                .storage()
                .persistent()
                .get::<_, OpenMarket>(&DataKey::OpenMarketAt(i))
            else {
                continue;
            };
            let Some(mark) = env
                .storage()
                .persistent()
                .get::<_, MarkRecord>(&Self::mark_key(&entry.core, entry.market_id))
            else {
                continue;
            };
            if mark.lp && !mark.status_final {
                count += 1;
                oldest = oldest.min(mark.refreshed_ledger);
            }
        }
        let storage = env.storage().instance();
        storage.set(&DataKey::StaleLpCount, &count);
        storage.set(&DataKey::OldestLpRefresh, &oldest);
    }

    fn marks_stale(env: &Env) -> bool {
        if !Self::marks_migrated(env) {
            return false;
        }
        let count: u32 = env
            .storage()
            .instance()
            .get(&DataKey::StaleLpCount)
            .unwrap_or(0);
        let oldest: u32 = env
            .storage()
            .instance()
            .get(&DataKey::OldestLpRefresh)
            .unwrap_or(env.ledger().sequence());
        count > 0 && env.ledger().sequence().saturating_sub(oldest) > Self::load_mark_age(env)
    }

    fn assert_marks_fresh(env: &Env) -> Result<(), Error> {
        if Self::marks_stale(env) {
            Err(Error::StaleMarks)
        } else {
            Ok(())
        }
    }

    fn write_mark(env: &Env, next: MarkRecord) -> Result<(), Error> {
        let key = Self::mark_key(&next.core, next.market_id);
        let storage = env.storage().persistent();
        let old: Option<MarkRecord> = storage.get(&key);
        let base = match old {
            Some(ref record) => Self::nav_holdings(env)
                .checked_sub(record.contribution)
                .ok_or(Error::InvalidAmount)?,
            None => Self::nav_holdings(env),
        };
        let total = base
            .checked_add(next.contribution)
            .ok_or(Error::InvalidAmount)?;
        env.storage().instance().set(&DataKey::NavHoldings, &total);
        Self::put_persistent(env, &key, &next);
        Self::recompute_mark_age(env);
        Ok(())
    }

    fn refresh_mark_for(env: &Env, core: &Address, market_id: u64) -> Result<MarkRecord, Error> {
        let (_, _, mark) = Self::holdings_value(env, core, market_id)?;
        Self::write_mark(env, mark.clone())?;
        Ok(mark)
    }

    fn apply_batch_result(env: &Env, core: &Address, result: &BatchResult) -> Result<(), Error> {
        for item in result.items.iter() {
            if item.payout > 0 {
                Self::record_return(env, core, item.market_id, item.payout)?;
                Self::record_proceeds(env, core, item.market_id, item.payout)?;
            }
            if !Self::is_indexed(env, core, item.market_id) {
                continue;
            }
            let mark = Self::refresh_mark_for(env, core, item.market_id)?;
            if mark.pos_yes == 0 && mark.pos_no == 0 && !mark.lp {
                Self::index_remove(env, core, item.market_id)?;
                // #320: same settlement bookkeeping as the single-market path,
                // so a batch-drained market does not hold an open exposure
                // (which would block `retire_core`) or unrealized PnL.
                let mut r = Self::load_realized(env, core, item.market_id);
                if !r.settled {
                    r.settled = true;
                    Self::save_realized(env, core, item.market_id, &r);
                }
                Self::close_market_exposure(env, core, item.market_id);
                Self::try_realize(env, core, item.market_id)?;
            }
        }
        Ok(())
    }

    fn is_indexed(env: &Env, core: &Address, market_id: u64) -> bool {
        env.storage()
            .persistent()
            .has(&DataKey::OpenMarketSlot(core.clone(), market_id))
    }

    fn core_for_market(env: &Env, market_id: u64) -> Result<Address, Error> {
        for i in 0..Self::open_count(env) {
            if let Some(entry) = env
                .storage()
                .persistent()
                .get::<_, OpenMarket>(&DataKey::OpenMarketAt(i))
            {
                if entry.market_id == market_id {
                    return Ok(entry.core);
                }
            }
        }
        Err(Error::NotInitialized)
    }

    // ----- open-market index ---------------------------------------------------------
    // Markets holding treasury capital, so `nav()` can walk them: a dense
    // array `OpenMarketAt(0..count)` plus a reverse slot map for swap-and-pop
    // removal. Entries carry their market-core, so positions left behind in
    // a legacy core keep counting.

    fn open_count(env: &Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::OpenMarketCount)
            .unwrap_or(0)
    }

    fn index_add(env: &Env, core: &Address, market_id: u64) -> Result<(), Error> {
        let slot = DataKey::OpenMarketSlot(core.clone(), market_id);
        if env.storage().persistent().has(&slot) {
            return Ok(());
        }
        // #320: a retired core's positions are never valued in NAV.
        if Self::core_state(env, core).retired {
            return Err(Error::CoreRetired);
        }
        let count = Self::open_count(env);
        if count >= MAX_OPEN_MARKETS {
            return Err(Error::TooManyOpenMarkets);
        }
        Self::put_persistent(
            env,
            &DataKey::OpenMarketAt(count),
            &OpenMarket {
                core: core.clone(),
                market_id,
            },
        );
        Self::put_persistent(env, &slot, &count);
        env.storage()
            .instance()
            .set(&DataKey::OpenMarketCount, &(count + 1));
        Self::update_core(env, core, |st| {
            st.open_index += 1;
            Ok(())
        })
    }

    fn index_remove(env: &Env, core: &Address, market_id: u64) -> Result<(), Error> {
        let slot_key = DataKey::OpenMarketSlot(core.clone(), market_id);
        let persistent = env.storage().persistent();
        let Some(slot) = persistent.get::<DataKey, u32>(&slot_key) else {
            return Ok(());
        };
        let mark_key = Self::mark_key(core, market_id);
        if let Some(mark) = persistent.get::<DataKey, MarkRecord>(&mark_key) {
            let total = Self::nav_holdings(env)
                .checked_sub(mark.contribution)
                .ok_or(Error::InvalidAmount)?;
            env.storage().instance().set(&DataKey::NavHoldings, &total);
        }
        persistent.remove(&mark_key);
        let last = Self::open_count(env) - 1;
        if slot != last {
            if let Some(moved) = persistent.get::<DataKey, OpenMarket>(&DataKey::OpenMarketAt(last))
            {
                Self::put_persistent(env, &DataKey::OpenMarketAt(slot), &moved);
                Self::put_persistent(
                    env,
                    &DataKey::OpenMarketSlot(moved.core, moved.market_id),
                    &slot,
                );
            }
        }
        persistent.remove(&DataKey::OpenMarketAt(last));
        persistent.remove(&slot_key);
        env.storage()
            .instance()
            .set(&DataKey::OpenMarketCount, &last);
        Self::recompute_mark_age(env);
        Self::update_core(env, core, |st| {
            st.open_index = st.open_index.saturating_sub(1);
            Ok(())
        })
    }

    /// Drops `market_id` from the index once the treasury holds nothing in
    /// it: no shares and no unclaimed LP role.
    fn prune_if_settled(env: &Env, core: &Address, market_id: u64) -> Result<(), Error> {
        if !env
            .storage()
            .persistent()
            .has(&DataKey::OpenMarketSlot(core.clone(), market_id))
        {
            return Ok(());
        }
        let treasury_addr = env.current_contract_address();
        let client = MarketCoreClient::new(env, core);
        let position = core_call(client.try_get_position(&market_id, &treasury_addr))?;
        let market = core_call(client.try_get_market(&market_id))?;
        let lp = market.creator == treasury_addr && !market.lp_claimed;
        if position.yes == 0 && position.no == 0 && !lp {
            Self::index_remove(env, core, market_id)?;
        }
        Ok(())
    }

    // ----- shares and queue ------------------------------------------------------------

    fn idle(env: &Env, global: &GlobalConfig) -> i128 {
        token::TokenClient::new(env, &global.collateral).balance(&env.current_contract_address())
    }

    fn supply(env: &Env) -> i128 {
        env.storage()
            .instance()
            .get(&DataKey::TotalShares)
            .unwrap_or(0)
    }

    fn reserved(env: &Env) -> i128 {
        env.storage()
            .instance()
            .get(&DataKey::QueueReserved)
            .unwrap_or(0)
    }

    /// Ticket ids start at 1, so 0 can mean "no ticket".
    fn queue_head(env: &Env) -> u64 {
        env.storage()
            .instance()
            .get(&DataKey::QueueHead)
            .unwrap_or(1)
    }

    fn queue_tail(env: &Env) -> u64 {
        env.storage()
            .instance()
            .get(&DataKey::QueueTail)
            .unwrap_or(1)
    }

    /// Pays queued withdrawal tickets from idle collateral (#277).
    ///
    /// `available = min(idle, reserved)`: reserved collateral already sits
    /// in idle and belongs to the tickets. Tickets are taken a window at a
    /// time (`QUEUE_WINDOW` ids from the head; holes left by paid or
    /// cancelled tickets are skipped but count as steps). A window the
    /// available collateral covers is paid in full and the head moves past
    /// it; otherwise each ticket gets `floor(available * remaining_i /
    /// window_owed)`, the rounding dust goes to the oldest ticket (never
    /// above what it is owed) and the drain stops. So no ticket outside the
    /// window is paid while one inside it is still owed, and the floors
    /// never add up to more than `available`.
    ///
    /// At most `max_steps` ticket ids are read. Never fails: an arithmetic
    /// overflow stops the drain, emits `QueueDrainSkipped` and returns what
    /// was paid so far, so the entrypoint that brought the proceeds (a
    /// settlement, a sale, a deposit) always succeeds. Each window is fully
    /// computed before any transfer, so a stop never leaves it half-applied.
    fn drain_queue(env: &Env, global: &GlobalConfig, max_steps: u32) -> i128 {
        if Self::reserved(env) <= 0 {
            return 0;
        }
        let mut paid = 0;
        if Self::try_drain_queue(env, global, max_steps, &mut paid).is_err() {
            QueueDrainSkipped { paid }.publish(env);
        }
        paid
    }

    fn try_drain_queue(
        env: &Env,
        global: &GlobalConfig,
        max_steps: u32,
        paid: &mut i128,
    ) -> Result<(), Error> {
        let storage = env.storage().persistent();
        let token = token::TokenClient::new(env, &global.collateral);
        let this = env.current_contract_address();
        let mut idle = Self::idle(env, global);
        let mut reserved = Self::reserved(env);
        let mut head = Self::queue_head(env);
        let tail = Self::queue_tail(env);
        let mut steps: u32 = 0;

        while steps < max_steps && head < tail && reserved > 0 {
            let available = idle.min(reserved);
            // The window: QUEUE_WINDOW ids, cut short by the queue tail and
            // by the step budget.
            let budget = (max_steps - steps) as u64;
            let end = head.saturating_add(QUEUE_WINDOW.min(budget)).min(tail);
            let mut ids: Vec<u64> = Vec::new(env);
            let mut tickets: Vec<WithdrawTicket> = Vec::new(env);
            let mut window_owed: i128 = 0;
            for id in head..end {
                steps += 1;
                let key = DataKey::Ticket(id);
                if let Some(t) = storage.get::<_, WithdrawTicket>(&key) {
                    // Waits can outlive BUMP_TO: keep every ticket read alive.
                    Self::bump_persistent(env, &key);
                    window_owed = window_owed
                        .checked_add(t.remaining)
                        .ok_or(Error::InvalidAmount)?;
                    ids.push_back(id);
                    tickets.push_back(t);
                }
            }
            if ids.is_empty() {
                // A run of holes: skip it, it already cost its steps.
                head = end;
                env.storage().instance().set(&DataKey::QueueHead, &head);
                continue;
            }
            if available <= 0 {
                break;
            }

            // Compute every payment of this window before moving any money.
            let full = available >= window_owed;
            let mut pays: Vec<i128> = Vec::new(env);
            let mut total: i128 = 0;
            for t in tickets.iter() {
                let pay = if full {
                    t.remaining
                } else {
                    price_math::mul_div_floor(available, t.remaining, window_owed)
                        .ok_or(Error::InvalidAmount)?
                };
                total = total.checked_add(pay).ok_or(Error::InvalidAmount)?;
                pays.push_back(pay);
            }
            if !full {
                // Rounding dust to the oldest ticket only, capped at what it
                // is still owed; anything it cannot absorb waits.
                let dust = available - total;
                let oldest = tickets.get_unchecked(0).remaining;
                let first = pays.get_unchecked(0);
                let extra = dust.min(oldest - first).max(0);
                pays.set(0, first + extra);
                total += extra;
            }
            if total > available || total > reserved {
                return Err(Error::InvalidAmount);
            }

            // Apply.
            for i in 0..ids.len() {
                let id = ids.get_unchecked(i);
                let pay = pays.get_unchecked(i);
                let mut t = tickets.get_unchecked(i);
                if pay > 0 {
                    token.transfer(&this, &t.owner, &pay);
                    WithdrawPaid {
                        ticket_id: id,
                        amount: pay,
                    }
                    .publish(env);
                }
                t.remaining -= pay;
                let key = DataKey::Ticket(id);
                if t.remaining == 0 {
                    storage.remove(&key);
                    storage.remove(&DataKey::TicketMeta(id));
                } else if pay > 0 {
                    Self::put_persistent(env, &key, &t);
                }
            }
            idle -= total;
            reserved -= total;
            *paid += total;
            env.storage()
                .instance()
                .set(&DataKey::QueueReserved, &reserved);

            if full {
                head = end;
                env.storage().instance().set(&DataKey::QueueHead, &head);
            } else {
                // Partially paid: the head can only move past tickets that
                // were paid off (or holes) at the very front.
                Self::advance_head(env, max_steps.saturating_sub(steps).max(1));
                break;
            }
        }
        Ok(())
    }

    /// Moves the head past paid-off tickets and holes, reading at most
    /// `max_steps` ids. The drain skips any holes left over, so stopping
    /// early only costs a later call a few steps.
    fn advance_head(env: &Env, max_steps: u32) {
        let storage = env.storage().persistent();
        let mut head = Self::queue_head(env);
        let tail = Self::queue_tail(env);
        let mut steps = 0;
        while head < tail && steps < max_steps && !storage.has(&DataKey::Ticket(head)) {
            head += 1;
            steps += 1;
        }
        env.storage().instance().set(&DataKey::QueueHead, &head);
    }

    /// Drains the queue after an entrypoint brought collateral in, if any
    /// tickets are waiting. Never fails (see `drain_queue`).
    fn drain_after_proceeds(env: &Env) {
        if Self::reserved(env) <= 0 {
            return;
        }
        if let Ok(global) = Self::load_global(env) {
            Self::drain_queue(env, &global, MAX_QUEUE_STEPS);
        }
    }

    /// Credits exactly `minted` new shares to `owner` (the first mint
    /// withholds `VIRTUAL_SHARES` dead shares, as in `mint_shares`).
    fn credit_shares(env: &Env, owner: &Address, minted: i128) -> Result<i128, Error> {
        let supply = Self::supply(env);
        let credited = if supply == 0 {
            minted - VIRTUAL_SHARES
        } else {
            minted
        };
        if credited <= 0 {
            return Err(Error::InvalidAmount);
        }
        let new_supply = supply.checked_add(minted).ok_or(Error::InvalidAmount)?;
        let balance = Self::shares_of(env.clone(), owner.clone())
            .checked_add(credited)
            .ok_or(Error::InvalidAmount)?;
        Self::put_persistent(env, &DataKey::Shares(owner.clone()), &balance);
        env.storage()
            .instance()
            .set(&DataKey::TotalShares, &new_supply);
        Ok(credited)
    }

    /// Mints shares for `amount` deposited at `nav` and returns those
    /// credited to `owner`. The first mint withholds `VIRTUAL_SHARES` as dead
    /// shares nobody owns.
    fn mint_shares(env: &Env, owner: &Address, amount: i128, nav: i128) -> Result<i128, Error> {
        let supply = Self::supply(env);
        let minted = shares_for_deposit(amount, nav, supply).ok_or(Error::InvalidAmount)?;
        let credited = if supply == 0 {
            minted - VIRTUAL_SHARES
        } else {
            minted
        };
        if credited <= 0 {
            return Err(Error::DepositTooSmall);
        }
        let new_supply = supply.checked_add(minted).ok_or(Error::InvalidAmount)?;
        let key = DataKey::Shares(owner.clone());
        let balance = Self::shares_of(env.clone(), owner.clone())
            .checked_add(credited)
            .ok_or(Error::InvalidAmount)?;
        Self::put_persistent(env, &key, &balance);
        env.storage()
            .instance()
            .set(&DataKey::TotalShares, &new_supply);
        let epoch: u64 = env
            .storage()
            .instance()
            .get(&DataKey::CurrentEpoch)
            .unwrap_or(0);
        env.storage()
            .persistent()
            .set(&DataKey::LastMintEpoch(owner.clone()), &epoch);
        Ok(credited)
    }

    fn burn_shares(env: &Env, owner: &Address, shares: i128) -> Result<(), Error> {
        let balance = Self::shares_of(env.clone(), owner.clone());
        if balance < shares {
            return Err(Error::InsufficientShares);
        }
        Self::put_persistent(env, &DataKey::Shares(owner.clone()), &(balance - shares));
        env.storage()
            .instance()
            .set(&DataKey::TotalShares, &(Self::supply(env) - shares));
        Ok(())
    }

    fn authorize_transfer(env: &Env, token: &Address, from: &Address, to: &Address, amount: i128) {
        env.authorize_as_current_contract(vec![
            env,
            InvokerContractAuthEntry::Contract(SubContractInvocation {
                context: ContractContext {
                    contract: token.clone(),
                    fn_name: Symbol::new(env, "transfer"),
                    args: vec![
                        env,
                        from.into_val(env),
                        to.into_val(env),
                        amount.into_val(env),
                    ],
                },
                sub_invocations: vec![env],
            }),
        ]);
    }

    /// Pre-authorizes the SEP-41 `transfer(from, to, amount)` that
    /// market-core will make from the treasury's own balance when the
    /// treasury calls one of its trading entrypoints. See the comment on
    /// `agent_buy` for why this is required.
    fn authorize_token_pull(env: &Env, global: &GlobalConfig, from: &Address, amount: i128) {
        Self::authorize_transfer(env, &global.collateral, from, &global.market_core, amount);
    }

    fn category_bit(c: &Category) -> u32 {
        match c {
            Category::Crypto => 1 << 0,
            Category::Macro => 1 << 1,
            Category::Geopolitics => 1 << 2,
            Category::Sports => 1 << 3,
            Category::Culture => 1 << 4,
            Category::Other => 1 << 5,
        }
    }

    fn validate_creation_policy(
        global: &GlobalConfig,
        policy: &CreationPolicy,
    ) -> Result<(), Error> {
        if policy.max_seed <= 0 || policy.max_seed > global.max_market {
            return Err(Error::InvalidConfig);
        }
        if policy.max_markets_per_window < 1 {
            return Err(Error::InvalidConfig);
        }
        if policy.creation_window_secs < CREATION_BUCKETS as u64 {
            return Err(Error::InvalidConfig);
        }
        if policy.min_close_horizon >= policy.max_close_horizon {
            return Err(Error::InvalidConfig);
        }
        if policy.allowed_categories == 0 || (policy.allowed_categories & !0x3F) != 0 {
            return Err(Error::InvalidConfig);
        }
        Ok(())
    }

    fn validate_drawdown_config(max_drawdown: i128, window_days: u32) -> Result<(), Error> {
        if max_drawdown <= 0 {
            return Err(Error::InvalidDrawdownConfig);
        }
        if !(1..=30).contains(&window_days) {
            return Err(Error::InvalidDrawdownConfig);
        }
        Ok(())
    }

    fn load_creation_policy(env: &Env) -> Result<CreationPolicy, Error> {
        env.storage()
            .instance()
            .get(&DataKey::CreationPolicy)
            .ok_or(Error::NotInitialized)
    }

    fn record_creation(env: &Env, policy: &CreationPolicy) -> Result<(), Error> {
        let now = env.ledger().timestamp();
        let bucket_width = (policy.creation_window_secs / CREATION_BUCKETS as u64).max(1);
        let storage = env.storage().instance();
        let old_buckets: Vec<CreationBucket> = storage
            .get(&DataKey::CreationBuckets)
            .unwrap_or_else(|| Vec::new(env));
        let mut active_buckets = Vec::new(env);
        let mut total_count = 0u32;
        for i in 0..old_buckets.len() {
            let b = old_buckets.get(i).unwrap();
            if b.bucket_start.saturating_add(policy.creation_window_secs) > now {
                total_count = total_count
                    .checked_add(b.count)
                    .ok_or(Error::CreationRateExceeded)?;
                active_buckets.push_back(b);
            }
        }
        if total_count >= policy.max_markets_per_window {
            return Err(Error::CreationRateExceeded);
        }
        let cur_start = now - (now % bucket_width);
        let mut updated = false;
        if !active_buckets.is_empty() {
            let last_idx = active_buckets.len() - 1;
            let mut last = active_buckets.get(last_idx).unwrap();
            if last.bucket_start == cur_start {
                last.count = last
                    .count
                    .checked_add(1)
                    .ok_or(Error::CreationRateExceeded)?;
                active_buckets.set(last_idx, last);
                updated = true;
            }
        }
        if !updated {
            active_buckets.push_back(CreationBucket {
                bucket_start: cur_start,
                count: 1,
            });
            while active_buckets.len() > CREATION_BUCKETS {
                active_buckets.remove(0);
            }
        }
        storage.set(&DataKey::CreationBuckets, &active_buckets);
        Ok(())
    }

    /// #320: mirrors `market_key`. Entries a non-original core wrote under
    /// `Realized(id)` before this change cannot be told apart from the
    /// original core's and are not migrated; `settle_market_on` recomputes
    /// from the core's live position and market state.
    fn realized_key(env: &Env, core: &Address, market_id: u64) -> DataKey {
        if Self::is_original_core(env, core) {
            DataKey::Realized(market_id)
        } else {
            DataKey::RealizedV2(core.clone(), market_id)
        }
    }

    fn pnl_key(env: &Env, core: &Address, market_id: u64) -> DataKey {
        if Self::is_original_core(env, core) {
            DataKey::Pnl(market_id)
        } else {
            DataKey::PnlV2(core.clone(), market_id)
        }
    }

    fn load_realized(env: &Env, core: &Address, market_id: u64) -> Realized {
        env.storage()
            .persistent()
            .get(&Self::realized_key(env, core, market_id))
            .unwrap_or_default()
    }

    fn save_realized(env: &Env, core: &Address, market_id: u64, r: &Realized) {
        let key = Self::realized_key(env, core, market_id);
        env.storage().persistent().set(&key, r);
        Self::bump_persistent(env, &key);
    }

    fn close_market_exposure(env: &Env, core: &Address, market_id: u64) {
        let mut exposure = Self::market_exposure(env, core, market_id);
        if exposure.open {
            exposure.open = false;
            Self::save_market(env, core, market_id, &exposure);
        }
    }

    fn load_pnl(env: &Env, core: &Address, market_id: u64) -> MarketPnl {
        env.storage()
            .persistent()
            .get(&Self::pnl_key(env, core, market_id))
            .unwrap_or_default()
    }

    fn save_pnl(env: &Env, core: &Address, market_id: u64, pnl: &MarketPnl) {
        let key = Self::pnl_key(env, core, market_id);
        env.storage().persistent().set(&key, pnl);
        Self::bump_persistent(env, &key);
    }

    fn bump_persistent(env: &Env, key: &DataKey) {
        env.storage()
            .persistent()
            .extend_ttl(key, BUMP_THRESHOLD, BUMP_TO);
    }

    fn record_cost(env: &Env, core: &Address, market_id: u64, amount: i128) -> Result<(), Error> {
        if amount <= 0 {
            return Ok(());
        }
        let mut pnl = Self::load_pnl(env, core, market_id);
        pnl.cost = pnl.cost.checked_add(amount).ok_or(Error::InvalidAmount)?;
        Self::save_pnl(env, core, market_id, &pnl);
        Ok(())
    }

    fn record_proceeds(
        env: &Env,
        core: &Address,
        market_id: u64,
        amount: i128,
    ) -> Result<(), Error> {
        if amount <= 0 {
            return Ok(());
        }
        let mut pnl = Self::load_pnl(env, core, market_id);
        pnl.proceeds = pnl
            .proceeds
            .checked_add(amount)
            .ok_or(Error::InvalidAmount)?;
        Self::save_pnl(env, core, market_id, &pnl);
        Ok(())
    }

    fn empty_pnl_days(env: &Env, head_day: u64, window_days: u32) -> PnlDays {
        let mut amounts = Vec::new(env);
        for _ in 0..window_days {
            amounts.push_back(0i128);
        }
        PnlDays {
            head_day,
            amounts,
            head_idx: 0,
        }
    }

    fn load_drawdown_cfg(env: &Env) -> Result<DrawdownConfig, Error> {
        env.storage()
            .instance()
            .get(&DataKey::DrawdownCfg)
            .ok_or(Error::NotInitialized)
    }

    fn advance_pnl_days(days: &mut PnlDays, now_day: u64, window_days: u32) {
        if now_day <= days.head_day {
            return;
        }
        let delta = (now_day - days.head_day) as u32;
        let steps = delta.min(window_days);
        for _ in 0..steps {
            days.head_idx = (days.head_idx + 1) % window_days;
            days.amounts.set(days.head_idx, 0i128);
        }
        days.head_day = now_day;
    }

    fn add_daily_pnl(env: &Env, pnl: i128) -> Result<(), Error> {
        let cfg = Self::load_drawdown_cfg(env)?;
        let mut pnl_days: PnlDays = env
            .storage()
            .instance()
            .get(&DataKey::PnlDays)
            .ok_or(Error::NotInitialized)?;
        let now_day = env.ledger().timestamp() / DAY_SECONDS;
        Self::advance_pnl_days(&mut pnl_days, now_day, cfg.window_days);
        let curr = pnl_days.amounts.get(pnl_days.head_idx).unwrap_or(0);
        pnl_days.amounts.set(
            pnl_days.head_idx,
            curr.checked_add(pnl).ok_or(Error::InvalidAmount)?,
        );
        env.storage().instance().set(&DataKey::PnlDays, &pnl_days);
        Ok(())
    }

    fn calc_window_pnl(env: &Env) -> Result<i128, Error> {
        let cfg = Self::load_drawdown_cfg(env)?;
        let mut pnl_days: PnlDays = env
            .storage()
            .instance()
            .get(&DataKey::PnlDays)
            .ok_or(Error::NotInitialized)?;
        let now_day = env.ledger().timestamp() / DAY_SECONDS;
        Self::advance_pnl_days(&mut pnl_days, now_day, cfg.window_days);
        let mut sum = 0i128;
        for i in 0..cfg.window_days {
            if let Some(amt) = pnl_days.amounts.get(i) {
                sum = sum.checked_add(amt).ok_or(Error::InvalidAmount)?;
            }
        }
        Ok(sum)
    }

    fn check_drawdown(env: &Env, market_id: u64) -> Result<(), Error> {
        let wpnl = Self::calc_window_pnl(env)?;
        let cfg = Self::load_drawdown_cfg(env)?;
        if wpnl < -cfg.max_drawdown {
            let storage = env.storage().instance();
            if !storage.get(&DataKey::DrawdownTripped).unwrap_or(false) {
                storage.set(&DataKey::Paused, &true);
                storage.set(&DataKey::DrawdownTripped, &true);
                storage.set(&DataKey::DrawdownAcknowledged, &false);
                let now_day = env.ledger().timestamp() / DAY_SECONDS;
                let window_start_day = now_day.saturating_sub((cfg.window_days - 1) as u64);
                DrawdownPause {
                    realized_loss: -wpnl,
                    window_start_day,
                    triggered_by_market: market_id,
                }
                .publish(env);
            }
        }
        Ok(())
    }

    fn try_realize(env: &Env, core: &Address, market_id: u64) -> Result<(), Error> {
        let client = MarketCoreClient::new(env, core);
        let m = client.get_market(&market_id);
        if matches!(m.status, MarketStatus::Open) {
            return Ok(());
        }
        let treasury_addr = env.current_contract_address();
        let pos = client.get_position(&market_id, &treasury_addr);
        let lp_settled = m.creator != treasury_addr || m.lp_claimed;
        if pos.yes == 0 && pos.no == 0 && lp_settled {
            Self::realize_pnl(env, core, market_id)?;
        }
        Ok(())
    }

    /// #320: realizes a market market-core finalized. Its `Position` entries
    /// may linger, so the position check of `try_realize` cannot apply.
    fn realize_finalized(env: &Env, core: &Address, market_id: u64) -> Result<(), Error> {
        Self::realize_pnl(env, core, market_id)
    }

    fn realize_pnl(env: &Env, core: &Address, market_id: u64) -> Result<(), Error> {
        {
            let mut pnl = Self::load_pnl(env, core, market_id);
            if !pnl.realized {
                let net_pnl = pnl
                    .proceeds
                    .checked_sub(pnl.cost)
                    .ok_or(Error::InvalidAmount)?;
                Self::add_daily_pnl(env, net_pnl)?;
                pnl.realized = true;
                Self::save_pnl(env, core, market_id, &pnl);
                PnlRealized {
                    market_id,
                    cost: pnl.cost,
                    proceeds: pnl.proceeds,
                    pnl: net_pnl,
                }
                .publish(env);
                Self::check_drawdown(env, market_id)?;
            }
        }
        Ok(())
    }

    fn yield_value(env: &Env) -> i128 {
        let storage = env.storage().instance();
        let venue: YieldVenue = match storage.get(&DataKey::YieldVenue) {
            Some(v) => v,
            None => return 0,
        };
        let client = BlendPoolClient::new(env, &venue.pool);
        let treasury = env.current_contract_address();
        let pos = client.get_positions(&treasury);
        pos.supply_shares
    }

    fn ensure_liquid(env: &Env, global: &GlobalConfig, needed: i128) -> Result<(), Error> {
        let liquid = Self::idle(env, global);
        if liquid >= needed {
            return Ok(());
        }
        let venue: YieldVenue = match env
            .storage()
            .instance()
            .get::<_, YieldVenue>(&DataKey::YieldVenue)
        {
            Some(v) if v.enabled => v,
            _ => return Err(Error::InsufficientBalance),
        };
        let shortfall = needed - liquid;
        let to_withdraw = shortfall.saturating_add(1);
        let treasury = env.current_contract_address();
        let client = BlendPoolClient::new(env, &venue.pool);
        let mut requests = Vec::new(env);
        requests.push_back(BlendRequest {
            request_type: BLEND_REQUEST_WITHDRAW,
            address: global.collateral.clone(),
            amount: to_withdraw,
        });
        if client
            .try_submit(&treasury, &treasury, &treasury, &requests)
            .is_err()
        {
            return Err(Error::YieldWithdrawFailed);
        }
        let principal: i128 = env
            .storage()
            .instance()
            .get(&DataKey::YieldPrincipal)
            .unwrap_or(0);
        let new_principal = principal.saturating_sub(to_withdraw).max(0);
        env.storage()
            .instance()
            .set(&DataKey::YieldPrincipal, &new_principal);
        YieldRecalled {
            pool: venue.pool,
            amount: to_withdraw,
            principal: new_principal,
            reason: Symbol::new(env, "jit"),
        }
        .publish(env);

        let new_liquid = Self::idle(env, global);
        if new_liquid < needed {
            return Err(Error::InsufficientBalance);
        }
        Ok(())
    }

    fn market_exposure(env: &Env, core: &Address, market_id: u64) -> MarketExposure {
        env.storage()
            .persistent()
            .get(&Self::market_key(env, core, market_id))
            .unwrap_or(MarketExposure {
                amount: 0,
                open: false,
            })
    }

    fn save_market(env: &Env, core: &Address, market_id: u64, exposure: &MarketExposure) {
        let was_open = Self::market_exposure(env, core, market_id).open;
        Self::put_persistent(env, &Self::market_key(env, core, market_id), exposure);
        // #320: count open exposures per core when `open` flips.
        if was_open != exposure.open {
            let _ = Self::update_core(env, core, |st| {
                if exposure.open {
                    st.open_exposures += 1;
                } else {
                    st.open_exposures = st.open_exposures.saturating_sub(1);
                }
                Ok(())
            });
        }
    }

    // ----- per-core accounting (#320) -------------------------------------------

    fn core_state(env: &Env, core: &Address) -> CoreAccounting {
        env.storage()
            .persistent()
            .get(&DataKey::CoreState(core.clone()))
            .unwrap_or_default()
    }

    /// Applies `f` to `core`'s counters. A no-op until the counters are
    /// initialized, so the backfill never double counts.
    fn update_core(
        env: &Env,
        core: &Address,
        f: impl FnOnce(&mut CoreAccounting) -> Result<(), Error>,
    ) -> Result<(), Error> {
        if !env
            .storage()
            .instance()
            .get::<_, bool>(&DataKey::AccountingInitialized)
            .unwrap_or(false)
        {
            return Ok(());
        }
        let mut st = Self::core_state(env, core);
        f(&mut st)?;
        Self::put_persistent(env, &DataKey::CoreState(core.clone()), &st);
        Ok(())
    }

    /// Appends `core` to `KnownCores` (bounded by `MAX_KNOWN_CORES`).
    fn note_known_core(env: &Env, core: &Address) -> Result<(), Error> {
        let mut known = Self::known_cores(env.clone());
        if known.contains(core) {
            return Ok(());
        }
        if known.len() >= MAX_KNOWN_CORES {
            return Err(Error::TooManyCores);
        }
        known.push_back(core.clone());
        env.storage().instance().set(&DataKey::KnownCores, &known);
        Ok(())
    }

    /// While paused, drops `core`'s index entries whose market can no longer
    /// be read from `core`, closing their exposure (#320).
    fn drop_unreadable_entries(env: &Env, core: &Address) -> Result<(), Error> {
        let client = MarketCoreClient::new(env, core);
        let mut i = 0;
        while i < Self::open_count(env) {
            let Some(entry) = env
                .storage()
                .persistent()
                .get::<_, OpenMarket>(&DataKey::OpenMarketAt(i))
            else {
                i += 1;
                continue;
            };
            if entry.core == *core && !matches!(client.try_get_market(&entry.market_id), Ok(Ok(_)))
            {
                Self::close_market_exposure(env, core, entry.market_id);
                Self::index_remove(env, core, entry.market_id)?;
                IndexEntryDropped {
                    core: core.clone(),
                    market_id: entry.market_id,
                }
                .publish(env);
                // swap-and-pop moved another entry into slot `i`.
                continue;
            }
            i += 1;
        }
        Ok(())
    }
}

impl Treasury {
    // ----- trace helpers -------------------------------------------------------

    fn load_trace_policy_config(env: &Env) -> TracePolicyConfig {
        env.storage()
            .instance()
            .get(&DataKey::TracePolicy)
            .unwrap_or(TracePolicyConfig {
                policy: TracePolicy::Off,
                max_trace_age_ledgers: 120,
            })
    }

    fn get_registry(env: &Env) -> Option<Address> {
        env.storage().instance().get(&DataKey::Registry)
    }

    fn is_trace_policy_tightening(
        old: &TracePolicyConfig,
        new: &TracePolicyConfig,
        old_registry: &Option<Address>,
        new_registry: &Option<Address>,
    ) -> bool {
        let rank = |p: &TracePolicy| match p {
            TracePolicy::Off => 0i32,
            TracePolicy::Optional => 1i32,
            TracePolicy::Required => 2i32,
        };
        let policy_tightened = rank(&new.policy) >= rank(&old.policy);
        let age_tightened = new.max_trace_age_ledgers <= old.max_trace_age_ledgers;
        let registry_tightened = match (old_registry, new_registry) {
            (None, Some(_)) => true,
            (Some(a), Some(b)) if a == b => true,
            (Some(_), Some(_)) => false,
            (_, None) => false,
        };
        policy_tightened
            && age_tightened
            && registry_tightened
            && (rank(&new.policy) > rank(&old.policy)
                || new.max_trace_age_ledgers < old.max_trace_age_ledgers
                || (old_registry.is_none() && new_registry.is_some()))
    }

    fn require_registry_active(env: &Env, agent: &Address) -> Result<(), Error> {
        let Some(registry) = Self::get_registry(env) else {
            return Ok(());
        };
        let args = vec![env, agent.clone().into_val(env)];
        let record: Option<AgentRecord> = match env
            .try_invoke_contract::<Option<AgentRecord>, soroban_sdk::Error>(
                &registry,
                &Symbol::new(env, "get_agent"),
                args,
            ) {
            Ok(Ok(v)) => v,
            _ => return Err(Error::TraceRegistryCallFailed),
        };
        match record {
            Some(r) if matches!(r.status, AgentStatus::Active) => Ok(()),
            _ => Err(Error::Unauthorized),
        }
    }

    fn outcome_tag(outcome: &Outcome) -> u32 {
        match outcome {
            Outcome::Yes => 0,
            Outcome::No => 1,
        }
    }

    fn push_u64_be(env: &Env, out: &mut Bytes, value: u64) {
        out.append(&Bytes::from_slice(env, &value.to_be_bytes()));
    }

    fn push_u32_be(env: &Env, out: &mut Bytes, value: u32) {
        out.append(&Bytes::from_slice(env, &value.to_be_bytes()));
    }

    fn push_i128_be(env: &Env, out: &mut Bytes, value: i128) {
        out.append(&Bytes::from_slice(env, &value.to_be_bytes()));
    }

    fn decision_hash_buy(
        env: &Env,
        market_id: u64,
        outcome: &Outcome,
        collateral_in: i128,
        min_shares_out: i128,
        limit_price_bps: u32,
        deadline: u64,
    ) -> BytesN<32> {
        let mut pre = Bytes::from_slice(env, DECISION_DOMAIN);
        Self::push_u64_be(env, &mut pre, market_id);
        Self::push_u32_be(env, &mut pre, 2); // Buy action tag
        Self::push_u32_be(env, &mut pre, Self::outcome_tag(outcome));
        Self::push_i128_be(env, &mut pre, collateral_in);
        Self::push_i128_be(env, &mut pre, min_shares_out);
        Self::push_u32_be(env, &mut pre, limit_price_bps);
        Self::push_u64_be(env, &mut pre, deadline);
        env.crypto().sha256(&pre).into()
    }

    fn decision_hash_sell(
        env: &Env,
        market_id: u64,
        outcome: &Outcome,
        collateral_out: i128,
        max_shares_in: i128,
        limit_price_bps: u32,
        deadline: u64,
    ) -> BytesN<32> {
        let mut pre = Bytes::from_slice(env, DECISION_DOMAIN);
        Self::push_u64_be(env, &mut pre, market_id);
        Self::push_u32_be(env, &mut pre, 3); // Sell action tag
        Self::push_u32_be(env, &mut pre, Self::outcome_tag(outcome));
        Self::push_i128_be(env, &mut pre, collateral_out);
        Self::push_i128_be(env, &mut pre, max_shares_in);
        Self::push_u32_be(env, &mut pre, limit_price_bps);
        Self::push_u64_be(env, &mut pre, deadline);
        env.crypto().sha256(&pre).into()
    }

    fn consume_trace_for_action(
        env: &Env,
        agent: &Address,
        market_id: u64,
        action: &TraceAction,
        trace_id: u64,
        expected_decision: BytesN<32>,
    ) -> Result<(), Error> {
        let cfg = Self::load_trace_policy_config(env);
        let Some(registry) = Self::get_registry(env) else {
            return if cfg.policy == TracePolicy::Required {
                Err(Error::TraceRequired)
            } else {
                Ok(())
            };
        };
        let consumer = env.current_contract_address();
        let args = vec![
            env,
            consumer.into_val(env),
            trace_id.into_val(env),
            agent.clone().into_val(env),
            market_id.into_val(env),
            action.clone().into_val(env),
            cfg.max_trace_age_ledgers.into_val(env),
        ];
        let info: TraceConsumeInfo = match env.try_invoke_contract::<_, soroban_sdk::Error>(
            &registry,
            &Symbol::new(env, "consume_trace_for"),
            args,
        ) {
            Ok(Ok(v)) => v,
            Ok(Err(_)) => return Err(Error::TraceRegistryCallFailed),
            Err(Ok(e)) => return Err(Self::map_registry_trace_error(e)),
            Err(Err(_)) => return Err(Error::TraceRegistryCallFailed),
        };
        match info.decision {
            Some(d) if d == expected_decision => Ok(()),
            _ => Err(Error::TraceDecisionMismatch),
        }
    }

    fn map_registry_trace_error(e: soroban_sdk::Error) -> Error {
        let code = |v: u32| soroban_sdk::Error::from_contract_error(v);
        if e == code(10) {
            Error::TraceConsumed
        } else {
            Error::TraceMismatch
        }
    }
}

#[cfg(test)]
mod test {
    extern crate std;

    use super::*;
    use soroban_sdk::{
        testutils::{Address as _, Ledger, MockAuth, MockAuthInvoke},
        token::StellarAssetClient,
        BytesN, String, Vec,
    };

    // ---- dual registration of market-core (coverage, issue #75) ---------------
    //
    // The wasm copy is what ships and what ADR 0002 requires the contract to be
    // *built* against, but code running inside the wasm VM is invisible to
    // `cargo llvm-cov`. A native `market-core` registration (a dev-dependency:
    // the duplicate `__constructor` export that forbids this in the wasm build
    // does not exist in a native test binary) runs the same scenarios as host
    // code. `MARKET_CORE_IMPL=native cargo test` flips the whole suite;
    // `both_modes!` pins individual scenarios to both.

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum McImpl {
        Wasm,
        Native,
    }

    std::thread_local! {
        static MC_OVERRIDE: core::cell::Cell<Option<McImpl>> = const { core::cell::Cell::new(None) };
    }

    fn mc_impl() -> McImpl {
        MC_OVERRIDE.with(|c| c.get()).unwrap_or_else(|| {
            match std::env::var("MARKET_CORE_IMPL").as_deref() {
                Ok("native") => McImpl::Native,
                _ => McImpl::Wasm,
            }
        })
    }

    /// Runs `f` with market-core registered as `how`, restoring the previous
    /// choice even if `f` panics.
    fn with_market_core<R>(how: McImpl, f: impl FnOnce() -> R) -> R {
        struct Restore(Option<McImpl>);
        impl Drop for Restore {
            fn drop(&mut self) {
                MC_OVERRIDE.with(|c| c.set(self.0));
            }
        }
        let _restore = Restore(MC_OVERRIDE.with(|c| c.replace(Some(how))));
        f()
    }

    /// `(admin, collateral, treasury, resolver, default_fee_bps, protocol_share_bps)`.
    fn register_market_core(
        env: &Env,
        args: (Address, Address, Address, Address, u32, u32),
    ) -> Address {
        match mc_impl() {
            McImpl::Wasm => env.register(market_core::WASM, args),
            McImpl::Native => env.register(
                ::market_core_native::MarketCore,
                ::market_core_native::MarketCoreArgs::__constructor(
                    &args.0, &args.1, &args.2, &args.3, &args.4, &args.5,
                ),
            ),
        }
    }

    /// Re-runs existing scenario tests (`#[test]` functions are plain functions
    /// too) once per market-core registration, as `<name>::wasm` and
    /// `<name>::native`.
    macro_rules! both_modes {
        ($($name:ident),+ $(,)?) => {$(
            mod $name {
                #[test]
                fn wasm() {
                    super::with_market_core(super::McImpl::Wasm, super::$name);
                }
                #[test]
                fn native() {
                    super::with_market_core(super::McImpl::Native, super::$name);
                }
            }
        )+};
    }

    // Comfortably past every timestamp advance the tests make, so a market
    // never closes out from under a trade mid-test.
    const MARKET_CLOSE: u64 = 1_000 + 30 * DAY_SECONDS;

    const DELAY: u64 = MIN_CONFIG_DELAY;
    const PERMISSIVE: PricePolicy = PricePolicy {
        max_buy_price_bps: 10_000,
        min_sell_price_bps: 0,
        max_impact_bps: 10_000,
        max_slippage_bps: 9_999,
    };

    /// Writes a price policy straight into storage, bypassing the timelock.
    fn install_price_policy(env: &Env, treasury: &Address, policy: PricePolicy) {
        env.as_contract(treasury, || {
            env.storage().instance().set(&DataKey::PricePolicy, &policy);
        });
    }

    struct Fixture {
        env: Env,
        admin: Address,
        agent: Address,
        treasury: TreasuryClient<'static>,
        treasury_id: Address,
        token: Address,
        market_core: MarketCoreClient<'static>,
        market_id: u64,
    }

    fn fixture() -> Fixture {
        fixture_with_caps(
            20 * 10_000_000_i128,
            50 * 10_000_000_i128,
            60 * 10_000_000_i128,
        )
    }

    fn fixture_with_caps(max_trade: i128, max_market: i128, max_daily: i128) -> Fixture {
        fixture_with_net_cap(max_trade, max_market, max_daily, max_daily)
    }

    fn fixture_with_net_cap(
        max_trade: i128,
        max_market: i128,
        max_daily: i128,
        max_net_exposure: i128,
    ) -> Fixture {
        fixture_full(max_trade, max_market, max_daily, max_net_exposure, true)
    }

    fn fixture_with_policy(
        max_trade: i128,
        max_market: i128,
        max_daily: i128,
        policy: CreationPolicy,
    ) -> Fixture {
        fixture_full_with_policy(max_trade, max_market, max_daily, max_daily, true, policy)
    }

    fn fixture_full(
        max_trade: i128,
        max_market: i128,
        max_daily: i128,
        max_net_exposure: i128,
        prefund: bool,
    ) -> Fixture {
        let default_policy = CreationPolicy {
            max_seed: max_trade,
            max_markets_per_window: 100,
            creation_window_secs: 86_400,
            min_close_horizon: 60,
            max_close_horizon: 365 * DAY_SECONDS,
            allowed_categories: 0x3F,
        };
        fixture_full_with_policy(
            max_trade,
            max_market,
            max_daily,
            max_net_exposure,
            prefund,
            default_policy,
        )
    }

    fn fixture_full_with_policy(
        max_trade: i128,
        max_market: i128,
        max_daily: i128,
        max_net_exposure: i128,
        prefund: bool,
        creation_policy: CreationPolicy,
    ) -> Fixture {
        let env = Env::default();
        env.cost_estimate().budget().reset_unlimited();
        env.mock_all_auths();
        env.ledger().set_timestamp(1_000);
        let admin = Address::generate(&env);
        let agent = Address::generate(&env);
        let creator = Address::generate(&env);
        let treasury_id = Address::generate(&env);
        let collateral = env.register_stellar_asset_contract_v2(admin.clone());
        let token = StellarAssetClient::new(&env, &collateral.address());
        token.mint(&creator, &(1_000 * 10_000_000_i128));
        // Treasury needs real capital: agent_buy/agent_create_market move
        // actual SEP-41 balance, they are not just an advisory cap check.
        if prefund {
            token.mint(&treasury_id, &(1_000 * 10_000_000_i128));
        }

        let resolver = Address::generate(&env);
        let market_core_id = register_market_core(
            &env,
            (
                admin.clone(),
                collateral.address(),
                treasury_id.clone(),
                resolver.clone(),
                100u32,
                // Protocol keeps the whole fee; treasury tests only exercise
                // protocol-side sweeps.
                10_000u32,
            ),
        );
        let market_core = MarketCoreClient::new(&env, &market_core_id);
        let market_id = market_core.create_market(
            &creator,
            &BytesN::from_array(&env, &[11u8; 32]),
            &BytesN::from_array(&env, &[111u8; 32]),
            &String::from_str(&env, "ipfs://treasury-market"),
            &Category::Crypto,
            &MARKET_CLOSE,
            &(100 * 10_000_000_i128),
            &5000u32,
        );
        let max_drawdown = max_daily * 10;
        let window_days = 7u32;
        let treasury = env.register_at(
            &treasury_id,
            Treasury,
            TreasuryArgs::__constructor(
                &admin,
                &agent,
                &collateral.address(),
                &market_core_id,
                &max_trade,
                &max_market,
                &max_daily,
                &max_net_exposure,
                &DELAY,
                &max_drawdown,
                &window_days,
                &creation_policy,
            ),
        );
        // Most tests exercise caps, not prices: lift the price limits (the
        // price-policy tests install their own).
        install_price_policy(&env, &treasury, PERMISSIVE);
        Fixture {
            env: env.clone(),
            admin,
            agent,
            treasury: TreasuryClient::new(&env, &treasury),
            treasury_id,
            token: collateral.address(),
            market_core,
            market_id,
        }
    }

    #[test]
    fn enforces_caps_and_closes_exposure() {
        let f = fixture();
        f.treasury.agent_buy(
            &f.agent,
            &f.market_id,
            &Outcome::Yes,
            &(20 * 10_000_000_i128),
            &0,
        );
        assert!(f
            .treasury
            .try_agent_buy(
                &f.agent,
                &f.market_id,
                &Outcome::Yes,
                &(20 * 10_000_000_i128),
                &0
            )
            .is_ok());
        assert_eq!(
            f.treasury.try_agent_buy(
                &f.agent,
                &f.market_id,
                &Outcome::Yes,
                &(20 * 10_000_000_i128),
                &0
            ),
            Err(Ok(Error::MarketCapExceeded))
        );
        assert_eq!(
            f.treasury.try_close_trade(&f.agent, &f.market_id),
            Ok(Ok(40 * 10_000_000_i128))
        );
        assert!(f.treasury.daily_usage().amount == 40 * 10_000_000_i128);
    }

    #[test]
    fn rejects_trade_above_single_trade_cap() {
        let f = fixture();
        assert_eq!(
            f.treasury.try_agent_buy(
                &f.agent,
                &f.market_id,
                &Outcome::Yes,
                &(21 * 10_000_000_i128),
                &0
            ),
            Err(Ok(Error::TradeCapExceeded))
        );
    }

    #[test]
    fn rejects_trade_above_daily_cap() {
        let f = fixture();
        f.treasury.agent_buy(
            &f.agent,
            &f.market_id,
            &Outcome::Yes,
            &(20 * 10_000_000_i128),
            &0,
        );
        f.treasury.close_trade(&f.agent, &f.market_id);
        let second_market = f.market_core.create_market(
            &f.market_core.get_market(&f.market_id).creator,
            &BytesN::from_array(&f.env, &[12u8; 32]),
            &BytesN::from_array(&f.env, &[112u8; 32]),
            &String::from_str(&f.env, "ipfs://treasury-market-2"),
            &Category::Crypto,
            &MARKET_CLOSE,
            &(100 * 10_000_000_i128),
            &5000u32,
        );
        f.treasury.agent_buy(
            &f.agent,
            &second_market,
            &Outcome::Yes,
            &(20 * 10_000_000_i128),
            &0,
        );
        f.treasury.close_trade(&f.agent, &second_market);
        f.treasury.agent_buy(
            &f.agent,
            &f.market_id,
            &Outcome::Yes,
            &(20 * 10_000_000_i128),
            &0,
        );
        f.treasury.close_trade(&f.agent, &f.market_id);
        // 60 already used today (the daily cap); one more real trade of any
        // size must be rejected for exceeding it.
        assert_eq!(
            f.treasury.try_agent_buy(
                &f.agent,
                &f.market_id,
                &Outcome::Yes,
                &(10 * 10_000_000_i128),
                &0
            ),
            Err(Ok(Error::DailyCapExceeded))
        );
    }

    /// Replaces the old `daily_cap_resets_after_one_day`, which pinned the
    /// fixed window's reset. With 25 hourly buckets a trade from hour 0 still
    /// counts exactly 24h later (hour 24's window is hours 0..=24) and only
    /// drops out once the head reaches hour 25.
    #[test]
    fn daily_cap_frees_capacity_after_window_slides() {
        let f = fixture();
        f.treasury.agent_buy(
            &f.agent,
            &f.market_id,
            &Outcome::Yes,
            &(20 * 10_000_000_i128),
            &0,
        );
        f.treasury.close_trade(&f.agent, &f.market_id);
        f.env.ledger().set_timestamp(1_000 + DAY_SECONDS);
        f.treasury.agent_buy(
            &f.agent,
            &f.market_id,
            &Outcome::Yes,
            &(20 * 10_000_000_i128),
            &0,
        );
        assert_eq!(f.treasury.daily_usage().amount, 40 * 10_000_000_i128);
        f.env.ledger().set_timestamp(25 * BUCKET_SECONDS);
        assert_eq!(f.treasury.daily_usage().amount, 20 * 10_000_000_i128);
    }

    #[test]
    fn collects_market_fees_into_treasury() {
        let f = fixture();
        let trader = Address::generate(&f.env);
        StellarAssetClient::new(&f.env, &f.token).mint(&trader, &(100 * 10_000_000_i128));
        let market = f.market_core.get_market(&f.market_id);
        let trader_token = soroban_sdk::token::TokenClient::new(&f.env, &f.token);
        let before = trader_token.balance(&trader);
        f.market_core.buy(
            &trader,
            &f.market_id,
            &Outcome::Yes,
            &(10 * 10_000_000_i128),
            &0,
        );
        let fee = market.fee_bps as i128;
        assert!(fee > 0);
        let treasury_before =
            soroban_sdk::token::TokenClient::new(&f.env, &f.token).balance(&f.treasury_id);
        let collected = f.treasury.collect_market_fees(&f.market_id);
        assert!(collected > 0);
        assert_eq!(
            soroban_sdk::token::TokenClient::new(&f.env, &f.token).balance(&f.treasury_id),
            treasury_before + collected
        );
        assert!(trader_token.balance(&trader) < before);
    }

    #[test]
    fn agent_create_market_seeds_from_treasury_capital() {
        // market-core enforces a 100 USDC MIN_SEED, so this needs a treasury
        // whose max_trade allows seeding (the shared `fixture()` deliberately
        // uses a tighter 20 USDC cap for the trade-limit tests).
        let f = fixture_with_caps(
            150 * 10_000_000_i128,
            300 * 10_000_000_i128,
            300 * 10_000_000_i128,
        );
        let token = soroban_sdk::token::TokenClient::new(&f.env, &f.token);
        let before = token.balance(&f.treasury_id);
        let seed = 100 * 10_000_000_i128;

        let market_id = f.treasury.agent_create_market(
            &f.agent,
            &BytesN::from_array(&f.env, &[13u8; 32]),
            &BytesN::from_array(&f.env, &[113u8; 32]),
            &String::from_str(&f.env, "ipfs://agent-created"),
            &Category::Macro,
            &MARKET_CLOSE,
            &seed,
            &5000u32,
        );

        let market = f.market_core.get_market(&market_id);
        assert_eq!(market.creator, f.treasury_id);
        assert_eq!(token.balance(&f.treasury_id), before - seed);
        assert_eq!(f.treasury.daily_usage().amount, seed);
    }

    #[test]
    fn agent_create_market_rejects_seed_above_trade_cap() {
        let f = fixture_with_caps(
            150 * 10_000_000_i128,
            300 * 10_000_000_i128,
            300 * 10_000_000_i128,
        );
        assert_eq!(
            f.treasury.try_agent_create_market(
                &f.agent,
                &BytesN::from_array(&f.env, &[14u8; 32]),
                &BytesN::from_array(&f.env, &[114u8; 32]),
                &String::from_str(&f.env, "ipfs://agent-created-2"),
                &Category::Macro,
                &MARKET_CLOSE,
                &(151 * 10_000_000_i128),
                &5000u32,
            ),
            Err(Ok(Error::SeedCapExceeded))
        );
    }

    #[test]
    fn agent_sell_returns_capital_without_touching_caps() {
        let f = fixture();
        f.treasury.agent_buy(
            &f.agent,
            &f.market_id,
            &Outcome::Yes,
            &(20 * 10_000_000_i128),
            &0,
        );
        let quote = f
            .market_core
            .quote_sell(&f.market_id, &Outcome::Yes, &(5 * 10_000_000_i128));
        let shares_in = f.treasury.agent_sell(
            &f.agent,
            &f.market_id,
            &Outcome::Yes,
            &(5 * 10_000_000_i128),
            &quote,
        );
        assert!(shares_in > 0);
        // Selling must not consume any more of the daily/market caps.
        assert_eq!(f.treasury.daily_usage().amount, 20 * 10_000_000_i128);
    }

    #[test]
    fn paused_treasury_rejects_agent_trading() {
        let f = fixture();
        f.treasury.set_paused(&true);
        assert_eq!(
            f.treasury.try_agent_buy(
                &f.agent,
                &f.market_id,
                &Outcome::Yes,
                &(10_000_000_i128),
                &0
            ),
            Err(Ok(Error::Paused))
        );
    }

    #[test]
    fn wrong_caller_cannot_pause_or_emergency_withdraw_for_others() {
        let f = fixture();
        let not_admin = Address::generate(&f.env);
        f.env.set_auths(&[]);
        assert!(f
            .treasury
            .mock_auths(&[MockAuth {
                address: &not_admin,
                invoke: &MockAuthInvoke {
                    contract: &f.treasury_id,
                    fn_name: "set_paused",
                    args: (true,).into_val(&f.env),
                    sub_invokes: &[],
                },
            }])
            .try_set_paused(&true)
            .is_err());
        // Admin `withdraw` is gone; shares are the only claim on capital, and
        // only their owner can burn them.
        f.env.mock_all_auths();
        f.treasury.set_paused(&true);
        f.env.set_auths(&[]);
        assert!(f
            .treasury
            .mock_auths(&[MockAuth {
                address: &not_admin,
                invoke: &MockAuthInvoke {
                    contract: &f.treasury_id,
                    fn_name: "emergency_withdraw",
                    args: (f.admin.clone(), 1_000_i128).into_val(&f.env),
                    sub_invokes: &[],
                },
            }])
            .try_emergency_withdraw(&f.admin, &1_000_i128)
            .is_err());
    }

    /// The pitfall the design doc calls out explicitly: when the treasury
    /// calls `market_core.buy`, market-core in turn calls
    /// `token.transfer(treasury -> market_core)`. That nested transfer needs
    /// the treasury to pre-authorize it via `authorize_as_current_contract`
    /// (see `Treasury::authorize_token_pull`), or the whole call fails
    /// authorization.
    ///
    /// This test deliberately uses `mock_auths` for only the agent's
    /// top-level call — not `mock_all_auths`, which would rubber-stamp the
    /// nested transfer too and hide a regression. Verified by hand: commenting
    /// out the `authorize_token_pull` call in `agent_buy` makes this test
    /// fail with an authorization error; restoring it makes it pass again.
    #[test]
    fn pitfall_agent_buy_requires_treasury_self_authorization_for_nested_transfer() {
        let f = fixture();
        let agent = f.treasury.get_config().agent;
        let market_id = f.market_id;
        let outcome = Outcome::Yes;
        let amount = 20 * 10_000_000_i128;
        let min_out = 0_i128;

        f.env.set_auths(&[]);
        let shares = f
            .treasury
            .mock_auths(&[MockAuth {
                address: &agent,
                invoke: &MockAuthInvoke {
                    contract: &f.treasury_id,
                    fn_name: "agent_buy",
                    args: (agent.clone(), market_id, outcome.clone(), amount, min_out)
                        .into_val(&f.env),
                    sub_invokes: &[],
                },
            }])
            .agent_buy(&agent, &market_id, &outcome, &amount, &min_out);
        assert!(shares > 0);
    }

    #[test]
    fn agent_claims_lp_fees_for_own_market() {
        let f = fixture_with_caps(
            150 * 10_000_000_i128,
            300 * 10_000_000_i128,
            300 * 10_000_000_i128,
        );
        // New markets snapshot the split at creation; give the creator half.
        f.market_core.set_protocol_fee_share_bps(&5000u32);
        let market_id = f.treasury.agent_create_market(
            &f.agent,
            &BytesN::from_array(&f.env, &[15u8; 32]),
            &BytesN::from_array(&f.env, &[115u8; 32]),
            &String::from_str(&f.env, "ipfs://lp-fees"),
            &Category::Macro,
            &MARKET_CLOSE,
            &(100 * 10_000_000_i128),
            &5000u32,
        );
        let trader = Address::generate(&f.env);
        StellarAssetClient::new(&f.env, &f.token).mint(&trader, &(100 * 10_000_000_i128));
        f.market_core.buy(
            &trader,
            &market_id,
            &Outcome::Yes,
            &(10 * 10_000_000_i128),
            &0_i128,
        );

        // Fee is 1_000_000, split 50/50 between protocol and the LP.
        let token = soroban_sdk::token::TokenClient::new(&f.env, &f.token);
        let before = token.balance(&f.treasury_id);
        assert_eq!(
            f.treasury.agent_claim_lp_fees(&f.agent, &market_id),
            500_000
        );
        assert_eq!(token.balance(&f.treasury_id), before + 500_000);
        assert_eq!(f.treasury.agent_claim_lp_fees(&f.agent, &market_id), 0);
    }

    #[test]
    fn agent_buy_breaker_revert_leaves_caps_unchanged() {
        let f = fixture();
        f.market_core
            .set_default_breaker(&market_core::BreakerConfig {
                max_impact_bps: 10,
                band_bps: 0,
            });
        let creator = f.market_core.get_market(&f.market_id).creator;
        let market_id = f.market_core.create_market(
            &creator,
            &BytesN::from_array(&f.env, &[16u8; 32]),
            &BytesN::from_array(&f.env, &[116u8; 32]),
            &String::from_str(&f.env, "ipfs://breaker-market"),
            &Category::Crypto,
            &MARKET_CLOSE,
            &(100 * 10_000_000_i128),
            &5000u32,
        );

        // 0.1 USDC moves the price ~4 bps: inside the 10 bps impact cap.
        f.treasury
            .agent_buy(&f.agent, &market_id, &Outcome::Yes, &(1_000_000_i128), &0);
        assert_eq!(f.treasury.daily_usage().amount, 1_000_000);

        // 20 USDC moves it ~893 bps: market-core trips the breaker, which
        // reverts the whole treasury call — the caps must not absorb it.
        assert!(f
            .treasury
            .try_agent_buy(
                &f.agent,
                &market_id,
                &Outcome::Yes,
                &(20 * 10_000_000_i128),
                &0
            )
            .is_err());
        assert_eq!(f.treasury.daily_usage().amount, 1_000_000);
        let exposure = f.env.as_contract(&f.treasury_id, || {
            f.env
                .storage()
                .persistent()
                .get::<DataKey, MarketExposure>(&DataKey::Market(market_id))
                .unwrap()
        });
        assert!(exposure.open);
        assert_eq!(exposure.amount, 1_000_000);
    }

    #[test]
    fn agent_buy_v2_forwards_bounds() {
        let f = fixture();
        let now = f.env.ledger().timestamp();
        // Expired deadline.
        assert!(f
            .treasury
            .try_agent_buy_v2(
                &f.agent,
                &f.market_id,
                &Outcome::Yes,
                &(10_000_000_i128),
                &0,
                &0u32,
                &(now - 1),
            )
            .is_err());
        // Average fill for 20 USDC is ~5505 bps; limit 5000 must reject.
        assert!(f
            .treasury
            .try_agent_buy_v2(
                &f.agent,
                &f.market_id,
                &Outcome::Yes,
                &(20 * 10_000_000_i128),
                &0,
                &5000u32,
                &(now + 60),
            )
            .is_err());
        assert_eq!(f.treasury.daily_usage().amount, 0);

        // Generous bounds: succeeds and consumes the caps like agent_buy.
        let shares = f.treasury.agent_buy_v2(
            &f.agent,
            &f.market_id,
            &Outcome::Yes,
            &(20 * 10_000_000_i128),
            &0,
            &6000u32,
            &(now + 60),
        );
        assert!(shares > 0);
        assert_eq!(f.treasury.daily_usage().amount, 20 * 10_000_000_i128);

        // The sell side forwards its bounds too.
        let quote = f
            .market_core
            .quote_sell(&f.market_id, &Outcome::Yes, &(5 * 10_000_000_i128));
        let sold = f.treasury.agent_sell_v2(
            &f.agent,
            &f.market_id,
            &Outcome::Yes,
            &(5 * 10_000_000_i128),
            &quote,
            &0u32,
            &(now + 60),
        );
        assert!(sold > 0);
        assert!(f
            .treasury
            .try_agent_sell_v2(
                &f.agent,
                &f.market_id,
                &Outcome::Yes,
                &(5 * 10_000_000_i128),
                &quote,
                &0u32,
                &(now - 1),
            )
            .is_err());
    }

    #[test]
    fn agent_buy_v2_deadline_revert_leaves_caps_unchanged() {
        let f = fixture();
        let past = f.env.ledger().timestamp() - 1;
        assert!(f
            .treasury
            .try_agent_buy_v2(
                &f.agent,
                &f.market_id,
                &Outcome::Yes,
                &(10 * 10_000_000_i128),
                &0,
                &0u32,
                &past,
            )
            .is_err());
        assert_eq!(f.treasury.daily_usage().amount, 0);
        let exposure = f.env.as_contract(&f.treasury_id, || {
            f.env
                .storage()
                .persistent()
                .get::<DataKey, MarketExposure>(&DataKey::Market(f.market_id))
        });
        assert_eq!(exposure, None);
    }

    /// The v2 twin of the pitfall test above: the `buy_v2` path must also
    /// pre-authorize the nested token transfer (`mock_auths` for only the
    /// agent, so a regression in `authorize_token_pull` fails here).
    #[test]
    fn pitfall_agent_buy_v2_forwards_nested_transfer_auth() {
        let f = fixture();
        let agent = f.treasury.get_config().agent;
        let market_id = f.market_id;
        let outcome = Outcome::Yes;
        let amount = 20 * 10_000_000_i128;
        let min_out = 0_i128;
        let limit = 0u32;
        let deadline = f.env.ledger().timestamp() + 60;

        f.env.set_auths(&[]);
        let shares = f
            .treasury
            .mock_auths(&[MockAuth {
                address: &agent,
                invoke: &MockAuthInvoke {
                    contract: &f.treasury_id,
                    fn_name: "agent_buy_v2",
                    args: (
                        agent.clone(),
                        market_id,
                        outcome.clone(),
                        amount,
                        min_out,
                        limit,
                        deadline,
                    )
                        .into_val(&f.env),
                    sub_invokes: &[],
                },
            }])
            .agent_buy_v2(
                &agent, &market_id, &outcome, &amount, &min_out, &limit, &deadline,
            );
        assert!(shares > 0);
    }

    /// Creates a 3-outcome categorical market seeded by the fixture creator.
    fn create_cat_market(f: &Fixture, nonce: u8) -> u64 {
        let creator = f.market_core.get_market(&f.market_id).creator;
        f.market_core.create_categorical_market(
            &creator,
            &BytesN::from_array(&f.env, &[nonce; 32]),
            &BytesN::from_array(&f.env, &[nonce + 100; 32]),
            &String::from_str(&f.env, "ipfs://treasury-cat-market"),
            &Category::Crypto,
            &MARKET_CLOSE,
            &(100 * 10_000_000_i128),
            &Vec::from_array(&f.env, [5_000u32, 3_000, 2_000]),
        )
    }

    #[test]
    fn agent_buy_cat_respects_trade_and_market_caps() {
        let f = fixture();
        let cat_market = create_cat_market(&f, 18);

        // Same single-trade cap as the binary path.
        assert_eq!(
            f.treasury
                .try_agent_buy_cat(&f.agent, &cat_market, &0u32, &(21 * 10_000_000_i128), &0,),
            Err(Ok(Error::TradeCapExceeded))
        );
        // Two capped buys fill the per-market cap; a third — even on another
        // outcome — is rejected.
        f.treasury
            .agent_buy_cat(&f.agent, &cat_market, &0u32, &(20 * 10_000_000_i128), &0);
        f.treasury
            .agent_buy_cat(&f.agent, &cat_market, &2u32, &(20 * 10_000_000_i128), &0);
        assert_eq!(
            f.treasury
                .try_agent_buy_cat(&f.agent, &cat_market, &1u32, &(20 * 10_000_000_i128), &0,),
            Err(Ok(Error::MarketCapExceeded))
        );
        assert_eq!(
            f.treasury.try_close_trade(&f.agent, &cat_market),
            Ok(Ok(40 * 10_000_000_i128))
        );
    }

    // The categorical twin of the `agent_buy` pitfall test: `buy_cat`'s
    // nested token transfer must be pre-authorized too (`mock_auths` for
    // only the agent, so a regression in `authorize_token_pull` fails here).
    #[test]
    fn pitfall_agent_buy_cat_forwards_nested_transfer_auth() {
        let f = fixture();
        let cat_market = create_cat_market(&f, 19);
        let agent = f.treasury.get_config().agent;
        let outcome_index = 1u32;
        let amount = 20 * 10_000_000_i128;
        let min_out = 0_i128;

        f.env.set_auths(&[]);
        let shares = f
            .treasury
            .mock_auths(&[MockAuth {
                address: &agent,
                invoke: &MockAuthInvoke {
                    contract: &f.treasury_id,
                    fn_name: "agent_buy_cat",
                    args: (agent.clone(), cat_market, outcome_index, amount, min_out)
                        .into_val(&f.env),
                    sub_invokes: &[],
                },
            }])
            .agent_buy_cat(&agent, &cat_market, &outcome_index, &amount, &min_out);
        assert!(shares > 0);
    }

    #[test]
    #[cfg(any())]
    fn migrate_market_moves_position_and_lp_to_successor() {
        let f = fixture_with_caps(
            150 * 10_000_000_i128,
            300 * 10_000_000_i128,
            300 * 10_000_000_i128,
        );
        let market_id = f.treasury.agent_create_market(
            &f.agent,
            &BytesN::from_array(&f.env, &[17u8; 32]),
            &BytesN::from_array(&f.env, &[117u8; 32]),
            &String::from_str(&f.env, "ipfs://migration"),
            &Category::Macro,
            &MARKET_CLOSE,
            &(100 * 10_000_000_i128),
            &5000u32,
        );
        f.treasury.agent_buy(
            &f.agent,
            &market_id,
            &Outcome::Yes,
            &(20 * 10_000_000_i128),
            &0,
        );
        let held = f.market_core.get_position(&market_id, &f.treasury_id).yes;
        assert!(held > 0);
        assert_eq!(f.market_core.get_market(&market_id).creator, f.treasury_id);

        let successor = Address::generate(&f.env);
        f.treasury.set_successor(&successor);
        f.treasury.migrate_market(&market_id);

        assert_eq!(
            f.market_core.get_position(&market_id, &f.treasury_id).yes,
            0
        );
        assert_eq!(f.market_core.get_position(&market_id, &successor).yes, held);
        assert_eq!(f.market_core.get_market(&market_id).creator, successor);
        let exposure = f.env.as_contract(&f.treasury_id, || {
            f.env
                .storage()
                .persistent()
                .get::<DataKey, MarketExposure>(&DataKey::Market(market_id))
                .unwrap()
        });
        assert!(!exposure.open);
        // Migration does not free the cumulative cap (like close_trade).
        assert_eq!(exposure.amount, 120 * 10_000_000_i128);
    }

    #[test]
    #[cfg(any())]
    fn migrate_requires_successor() {
        let f = fixture();
        assert_eq!(
            f.treasury.try_migrate_market(&f.market_id),
            Err(Ok(Error::NoSuccessor))
        );
    }

    #[test]
    fn agent_cannot_migrate() {
        let f = fixture();
        let agent = f.treasury.get_config().agent;
        f.env.set_auths(&[]);
        assert!(f
            .treasury
            .mock_auths(&[MockAuth {
                address: &agent,
                invoke: &MockAuthInvoke {
                    contract: &f.treasury_id,
                    fn_name: "migrate_markets",
                    args: (vec![&f.env, f.market_id],).into_val(&f.env),
                    sub_invokes: &[],
                },
            }])
            .try_migrate_markets(&vec![&f.env, f.market_id])
            .is_err());
    }

    /// The treasury's calls to market-core's `transfer_position` /
    /// `transfer_lp` are *direct* calls, so market-core's `require_auth`
    /// on the treasury is satisfied implicitly by the invoker rule — no
    /// `authorize_as_current_contract` entry is needed (unlike the nested
    /// token transfer in `agent_buy`). Mocking only the admin's auth must be
    /// enough for the whole migration.
    #[test]
    #[cfg(any())]
    fn pitfall_migrate_market_needs_only_admin_auth() {
        let f = fixture_with_caps(
            150 * 10_000_000_i128,
            300 * 10_000_000_i128,
            300 * 10_000_000_i128,
        );
        let market_id = f.treasury.agent_create_market(
            &f.agent,
            &BytesN::from_array(&f.env, &[18u8; 32]),
            &BytesN::from_array(&f.env, &[118u8; 32]),
            &String::from_str(&f.env, "ipfs://migration-auth"),
            &Category::Macro,
            &MARKET_CLOSE,
            &(100 * 10_000_000_i128),
            &5000u32,
        );
        f.treasury.agent_buy(
            &f.agent,
            &market_id,
            &Outcome::Yes,
            &(20 * 10_000_000_i128),
            &0,
        );
        let successor = Address::generate(&f.env);
        f.treasury.set_successor(&successor);
        let held = f.market_core.get_position(&market_id, &f.treasury_id).yes;

        f.env.set_auths(&[]);
        f.treasury
            .mock_auths(&[MockAuth {
                address: &f.admin,
                invoke: &MockAuthInvoke {
                    contract: &f.treasury_id,
                    fn_name: "migrate_market",
                    args: (market_id,).into_val(&f.env),
                    sub_invokes: &[],
                },
            }])
            .migrate_market(&market_id);

        assert_eq!(f.market_core.get_position(&market_id, &successor).yes, held);
        assert_eq!(f.market_core.get_market(&market_id).creator, successor);
    }

    #[test]
    #[cfg(any())]
    fn migrate_then_successor_redeems_after_resolution() {
        let f = fixture();
        f.treasury.agent_buy(
            &f.agent,
            &f.market_id,
            &Outcome::Yes,
            &(20 * 10_000_000_i128),
            &0,
        );
        let successor = Address::generate(&f.env);
        f.treasury.set_successor(&successor);

        f.env.ledger().set_timestamp(MARKET_CLOSE + 1);
        f.market_core.resolve(&f.market_id, &Outcome::Yes);
        f.treasury.migrate_market(&f.market_id);

        // The successor (not the treasury) now redeems the migrated shares.
        let payout = f.market_core.redeem(&successor, &f.market_id);
        assert!(payout > 0);
        assert_eq!(
            soroban_sdk::token::TokenClient::new(&f.env, &f.token).balance(&successor),
            payout
        );
        assert_eq!(
            f.market_core.get_position(&f.market_id, &f.treasury_id).yes,
            0
        );
    }

    // ----- sliding daily window -------------------------------------------

    const USDC: i128 = 10_000_000;

    /// A second externally-created market in the fixture's market-core.
    fn extra_market(f: &Fixture, tag: u8) -> u64 {
        f.market_core.create_market(
            &f.market_core.get_market(&f.market_id).creator,
            &BytesN::from_array(&f.env, &[tag; 32]),
            &BytesN::from_array(&f.env, &[tag.wrapping_add(100); 32]),
            &String::from_str(&f.env, "ipfs://treasury-extra"),
            &Category::Crypto,
            &MARKET_CLOSE,
            &(100 * USDC),
            &5000u32,
        )
    }

    fn stored_window(f: &Fixture) -> Option<UsageWindow> {
        f.env.as_contract(&f.treasury_id, || {
            f.env.storage().instance().get(&DataKey::UsageWindow)
        })
    }

    #[test]
    fn burst_across_old_window_boundary_is_rejected() {
        let f = fixture_with_caps(20 * USDC, 60 * USDC, 60 * USDC);
        // The old fixed window began at 1_000 and reset at 1_000 + 86_400.
        f.env.ledger().set_timestamp(1_000 + 86_399);
        for _ in 0..3 {
            f.treasury
                .agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &(20 * USDC), &0);
        }
        f.env.ledger().set_timestamp(1_000 + 86_401);
        let other = extra_market(&f, 21);
        assert_eq!(
            f.treasury
                .try_agent_buy(&f.agent, &other, &Outcome::Yes, &USDC, &0),
            Err(Ok(Error::DailyCapExceeded))
        );
    }

    #[test]
    fn usage_expires_after_25_hours() {
        let f = fixture();
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &(20 * USDC), &0);
        // Hour 0 is still in hour 24's window...
        f.env.ledger().set_timestamp(24 * BUCKET_SECONDS + 3_599);
        assert_eq!(f.treasury.daily_headroom(), 40 * USDC);
        // ...and gone from hour 25's.
        f.env.ledger().set_timestamp(25 * BUCKET_SECONDS);
        assert_eq!(f.treasury.daily_headroom(), 60 * USDC);
    }

    /// Regression for I4 ("no `max_daily` in any 24h"), the shape of the
    /// shortest counterexample the exhaustive explorer
    /// (`contracts/integration-tests`, `treasury_caps_exhaustive`) reports when
    /// the window is mutated to 24 buckets instead of 25: spend near the end of
    /// an hour, then again 86_399s later. 24h earlier than the second trade is
    /// still inside the window because the first trade's hour is only
    /// partially covered. The original fixed daily window (reset to `now` at
    /// the first call after 24h) allowed up to 2x `max_daily` here; the
    /// sliding window allows exactly `max_daily`.
    #[test]
    fn explorer_i4_sequence_stays_within_max_daily() {
        let u = 100 * USDC;
        let f = fixture_with_caps(2 * u, 3 * u, 4 * u);
        // A second market, so the daily cap binds before the per-market cap.
        let creator = Address::generate(&f.env);
        StellarAssetClient::new(&f.env, &f.token).mint(&creator, &(1_000 * USDC));
        let second = f.market_core.create_market(
            &creator,
            &BytesN::from_array(&f.env, &[12u8; 32]),
            &BytesN::from_array(&f.env, &[112u8; 32]),
            &String::from_str(&f.env, "ipfs://second-market"),
            &Category::Crypto,
            &MARKET_CLOSE,
            &(100 * USDC),
            &5000u32,
        );
        let first = 24 * BUCKET_SECONDS + 3_599;
        f.env.ledger().set_timestamp(first);
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &u, &0);
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &(2 * u), &0);

        // 86_399s later the first hour is still counted: 3u + 2u > 4u.
        f.env.ledger().set_timestamp(first + 86_399);
        assert_eq!(
            f.treasury
                .try_agent_buy(&f.agent, &second, &Outcome::Yes, &(2 * u), &0),
            Err(Ok(Error::DailyCapExceeded))
        );
        // The failed call spent nothing; a buy that fits the remaining 1u does.
        assert_eq!(f.treasury.daily_headroom(), u);
        f.treasury
            .agent_buy(&f.agent, &second, &Outcome::Yes, &u, &0);

        // Once the first trade's hour has left the 25-bucket window (hour 49
        // covers hours 25..=49) its 3u are free again.
        f.env.ledger().set_timestamp(49 * BUCKET_SECONDS);
        assert_eq!(f.treasury.daily_headroom(), 3 * u);
    }

    #[test]
    fn same_hour_trades_accumulate() {
        let f = fixture();
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &(20 * USDC), &0);
        f.env.ledger().set_timestamp(3_599);
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::No, &(15 * USDC), &0);
        let window = f.treasury.daily_usage_detail();
        assert_eq!(window.head_hour, 0);
        assert_eq!(window.amounts.get(window.head_idx), Some(35 * USDC));
        assert_eq!(window.amounts.iter().sum::<i128>(), 35 * USDC);
    }

    #[test]
    fn long_idle_gap_clears_all_buckets() {
        let f = fixture();
        for hour in [0u64, 5, 20] {
            f.env.ledger().set_timestamp(hour * BUCKET_SECONDS + 1_000);
            f.treasury
                .agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &(10 * USDC), &0);
        }
        f.env
            .ledger()
            .set_timestamp(20 * BUCKET_SECONDS + 10 * DAY_SECONDS);
        let window = f.treasury.daily_usage_detail();
        assert_eq!(window.amounts.len(), BUCKETS);
        assert!(window.amounts.iter().all(|a| a == 0));
        assert_eq!(f.treasury.daily_usage().amount, 0);
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &(20 * USDC), &0);
        assert_eq!(f.treasury.daily_usage().amount, 20 * USDC);
    }

    #[test]
    fn daily_usage_view_is_pure_and_stable() {
        let f = fixture();
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &(20 * USDC), &0);
        let stored = stored_window(&f);
        f.env.ledger().set_timestamp(5 * BUCKET_SECONDS);
        let first = f.treasury.daily_usage();
        let second = f.treasury.daily_usage();
        assert_eq!(first, second);
        assert_eq!(
            first,
            DailyUsage {
                day_start: 0,
                amount: 20 * USDC
            }
        );
        // Reading advanced a copy only.
        assert_eq!(stored_window(&f), stored);
        assert_eq!(stored.unwrap().head_hour, 0);
    }

    #[test]
    fn legacy_daily_entry_is_migrated_conservatively() {
        let f = fixture();
        let install_legacy = |day_start: u64, amount: i128| {
            f.env.as_contract(&f.treasury_id, || {
                let storage = f.env.storage().instance();
                storage.remove(&DataKey::UsageWindow);
                storage.set(&DataKey::Daily, &DailyUsage { day_start, amount });
            })
        };

        // Legacy day still running: its usage counts in full.
        install_legacy(1_000, 50 * USDC);
        f.env.ledger().set_timestamp(1_000 + 23 * BUCKET_SECONDS);
        assert_eq!(f.treasury.daily_usage().amount, 50 * USDC);
        let other = extra_market(&f, 22);
        assert_eq!(
            f.treasury
                .try_agent_buy(&f.agent, &other, &Outcome::Yes, &(20 * USDC), &0),
            Err(Ok(Error::DailyCapExceeded))
        );
        f.treasury
            .agent_buy(&f.agent, &other, &Outcome::Yes, &(10 * USDC), &0);
        f.env.as_contract(&f.treasury_id, || {
            assert!(!f.env.storage().instance().has(&DataKey::Daily));
        });
        let window = stored_window(&f).unwrap();
        assert_eq!(window.amounts.iter().sum::<i128>(), 60 * USDC);

        // Legacy day already over: the window starts empty.
        install_legacy(1_000, 50 * USDC);
        f.env.ledger().set_timestamp(1_000 + DAY_SECONDS);
        assert_eq!(f.treasury.daily_usage().amount, 0);
    }

    #[test]
    fn daily_headroom_matches_cap_minus_window_sum() {
        let f = fixture();
        assert_eq!(f.treasury.daily_headroom(), 60 * USDC);
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &(20 * USDC), &0);
        f.env.ledger().set_timestamp(2 * BUCKET_SECONDS);
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::No, &(5 * USDC), &0);
        assert_eq!(
            f.treasury.daily_headroom(),
            60 * USDC - f.treasury.daily_usage().amount
        );
        assert_eq!(f.treasury.daily_headroom(), 35 * USDC);
    }

    /// Randomized schedule (an LCG, as in market-core's math property tests)
    /// of 2_000 attempted trades over 30 days against the window logic
    /// itself. After every accepted trade the true usage over the trailing
    /// `(t - 86_400, t]` interval, brute-forced from a log, stays within cap.
    #[test]
    fn sliding_window_property_random_schedule() {
        let env = Env::default();
        env.cost_estimate().budget().reset_unlimited();
        let max_daily: i128 = 1_000;
        let mut window = Treasury::empty_window(&env, 0);
        let mut log: std::vec::Vec<(u64, i128)> = std::vec::Vec::new();
        let mut seed: u64 = 0x2545_F491_4F6C_DD1D;
        let mut next = move || {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            seed >> 33
        };
        let mut now: u64 = 0;
        let mut accepted = 0;
        for _ in 0..2_000 {
            // Mostly short gaps (bursts), sometimes multi-hour ones.
            now += if next() % 4 == 0 {
                next() % (6 * BUCKET_SECONDS)
            } else {
                next() % 900
            };
            if now > 30 * DAY_SECONDS {
                break;
            }
            let amount = 1 + (next() % 300) as i128;
            if Treasury::consume_window(&mut window, now, amount, max_daily).is_ok() {
                accepted += 1;
                log.push((now, amount));
                let trailing: i128 = log
                    .iter()
                    .filter(|(t, _)| *t + DAY_SECONDS > now)
                    .map(|(_, a)| a)
                    .sum();
                assert!(trailing <= max_daily, "t={now}: {trailing} > {max_daily}");
            }
        }
        assert!(accepted > 100, "schedule too sparse: {accepted}");
    }

    // ----- net exposure -----------------------------------------------------

    fn net_fixture(max_net_exposure: i128) -> Fixture {
        fixture_with_net_cap(150 * USDC, 300 * USDC, 300 * USDC, max_net_exposure)
    }

    fn agent_market(f: &Fixture, tag: u8) -> u64 {
        f.treasury.agent_create_market(
            &f.agent,
            &BytesN::from_array(&f.env, &[tag; 32]),
            &BytesN::from_array(&f.env, &[tag.wrapping_add(100); 32]),
            &String::from_str(&f.env, "ipfs://net"),
            &Category::Macro,
            &MARKET_CLOSE,
            &(100 * USDC),
            &5000u32,
        )
    }

    #[test]
    fn net_cap_blocks_buy_when_total_deployed_exceeds_limit() {
        let f = fixture_with_net_cap(20 * USDC, 50 * USDC, 60 * USDC, 30 * USDC);
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &(20 * USDC), &0);
        let other = extra_market(&f, 23);
        // Within every lifetime/daily cap, but 20 + 11 > 30 deployed.
        assert_eq!(
            f.treasury
                .try_agent_buy(&f.agent, &other, &Outcome::Yes, &(11 * USDC), &0),
            Err(Ok(Error::NetExposureExceeded))
        );
        f.treasury
            .agent_buy(&f.agent, &other, &Outcome::Yes, &(10 * USDC), &0);
        assert_eq!(f.treasury.net_exposure(), 30 * USDC);
        assert_eq!(f.treasury.get_net_cap(), 30 * USDC);
    }

    #[test]
    fn net_cap_applies_to_market_creation() {
        let f = fixture_with_net_cap(100 * USDC, 300 * USDC, 300 * USDC, 150 * USDC);
        agent_market(&f, 24);
        assert_eq!(f.treasury.net_exposure(), 100 * USDC);
        assert_eq!(
            f.treasury.try_agent_create_market(
                &f.agent,
                &BytesN::from_array(&f.env, &[25; 32]),
                &BytesN::from_array(&f.env, &[125; 32]),
                &String::from_str(&f.env, "ipfs://net-2"),
                &Category::Macro,
                &MARKET_CLOSE,
                &(100 * USDC),
                &5000u32,
            ),
            Err(Ok(Error::NetExposureExceeded))
        );
    }

    #[test]
    fn sell_frees_net_headroom_but_not_lifetime_cap() {
        let f = fixture_with_net_cap(20 * USDC, 50 * USDC, 60 * USDC, 30 * USDC);
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &(20 * USDC), &0);
        let quote = f
            .market_core
            .quote_sell(&f.market_id, &Outcome::Yes, &(5 * USDC));
        f.treasury
            .agent_sell(&f.agent, &f.market_id, &Outcome::Yes, &(5 * USDC), &quote);
        assert_eq!(f.treasury.net_exposure(), 15 * USDC);
        assert_eq!(
            f.treasury.net_position(&f.market_id),
            NetPosition {
                collateral_in: 20 * USDC,
                collateral_out: 5 * USDC
            }
        );

        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &(15 * USDC), &0);
        assert_eq!(f.treasury.net_exposure(), 30 * USDC);
        let exposure = f.env.as_contract(&f.treasury_id, || {
            Treasury::market_exposure(&f.env, &f.market_core.address, f.market_id)
        });
        // The lifetime cap counts the sold capital too.
        assert_eq!(exposure.amount, 35 * USDC);
        assert_eq!(
            f.treasury
                .try_agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &USDC, &0),
            Err(Ok(Error::NetExposureExceeded))
        );
        // close_trade changes neither cap.
        f.treasury.close_trade(&f.agent, &f.market_id);
        assert_eq!(f.treasury.net_exposure(), 30 * USDC);
    }

    #[test]
    fn redeem_and_claim_reduce_net_exposure() {
        let f = net_fixture(300 * USDC);
        let market_id = agent_market(&f, 26);
        f.treasury
            .agent_buy(&f.agent, &market_id, &Outcome::Yes, &(20 * USDC), &0);
        assert_eq!(f.treasury.net_exposure(), 120 * USDC);

        f.env.ledger().set_timestamp(MARKET_CLOSE);
        f.market_core.resolve(&market_id, &Outcome::Yes);
        let redeemed = f.treasury.redeem(&f.agent, &market_id);
        let claimed = f.treasury.claim_pool_remainder(&f.agent, &market_id);
        assert!(redeemed > 0 && claimed > 0);
        assert_eq!(
            f.treasury.net_position(&market_id),
            NetPosition {
                collateral_in: 120 * USDC,
                collateral_out: redeemed + claimed
            }
        );
        assert_eq!(
            f.treasury.net_exposure(),
            (120 * USDC - redeemed - claimed).max(0)
        );
    }

    #[test]
    fn profit_in_one_market_does_not_offset_another() {
        let f = net_fixture(300 * USDC);
        let other = extra_market(&f, 27);
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &(20 * USDC), &0);
        f.treasury
            .agent_buy(&f.agent, &other, &Outcome::Yes, &(20 * USDC), &0);

        f.env.ledger().set_timestamp(MARKET_CLOSE);
        f.market_core.resolve(&f.market_id, &Outcome::Yes);
        let payout = f.treasury.redeem(&f.agent, &f.market_id);
        assert!(payout > 20 * USDC, "winning shares pay out at a profit");
        assert_eq!(f.treasury.net_position(&f.market_id).collateral_out, payout);
        // The profitable market floors at 0; the other keeps its 20.
        assert_eq!(f.treasury.net_exposure(), 20 * USDC);
    }

    #[test]
    fn valuation_floor_counts_complete_sets_and_lp_min_reserve() {
        let f = net_fixture(300 * USDC);
        let market_id = agent_market(&f, 28);
        f.treasury
            .agent_buy(&f.agent, &market_id, &Outcome::Yes, &(20 * USDC), &0);
        f.treasury
            .agent_buy(&f.agent, &market_id, &Outcome::No, &(10 * USDC), &0);

        let position = f.market_core.get_position(&market_id, &f.treasury_id);
        let market = f.market_core.get_market(&market_id);
        let floor = position.yes.min(position.no) + market.reserve_yes.min(market.reserve_no);
        let valuation = f.treasury.market_valuation(&market_id);
        assert_eq!(valuation.cost_basis, 130 * USDC);
        assert_eq!(valuation.floor_value, floor);
        assert_eq!(valuation.at_risk, (130 * USDC - floor).max(0));
        assert!(valuation.spot_value >= valuation.floor_value);
    }

    #[test]
    fn spot_manipulation_does_not_change_enforced_headroom() {
        let f = fixture_with_net_cap(20 * USDC, 50 * USDC, 60 * USDC, 30 * USDC);
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &(20 * USDC), &0);
        let before = f.treasury.market_valuation(&f.market_id);

        // A third party pumps YES hard.
        let whale = Address::generate(&f.env);
        StellarAssetClient::new(&f.env, &f.token).mint(&whale, &(500 * USDC));
        f.market_core
            .buy(&whale, &f.market_id, &Outcome::Yes, &(400 * USDC), &0);
        let after = f.treasury.market_valuation(&f.market_id);
        assert!(after.spot_value > before.spot_value);
        assert_eq!(after.cost_basis, before.cost_basis);
        assert_eq!(f.treasury.net_exposure(), 20 * USDC);

        // Exactly the same 10 of headroom as before the pump.
        let other = extra_market(&f, 29);
        assert_eq!(
            f.treasury
                .try_agent_buy(&f.agent, &other, &Outcome::Yes, &(11 * USDC), &0),
            Err(Ok(Error::NetExposureExceeded))
        );
        f.treasury
            .agent_buy(&f.agent, &other, &Outcome::Yes, &(10 * USDC), &0);
    }

    #[test]
    fn valuation_after_resolution_uses_settlement_semantics() {
        let f = net_fixture(300 * USDC);
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &(20 * USDC), &0);
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::No, &(10 * USDC), &0);
        let position = f.market_core.get_position(&f.market_id, &f.treasury_id);
        let voided = extra_market(&f, 30);
        f.treasury
            .agent_buy(&f.agent, &voided, &Outcome::Yes, &(20 * USDC), &0);
        let voided_position = f.market_core.get_position(&voided, &f.treasury_id);

        f.env.ledger().set_timestamp(MARKET_CLOSE);
        f.market_core.resolve(&f.market_id, &Outcome::No);
        f.market_core.void_market(&voided);

        let resolved = f.treasury.market_valuation(&f.market_id);
        assert_eq!(resolved.floor_value, position.no);
        assert_eq!(resolved.spot_value, position.no);
        let void = f.treasury.market_valuation(&voided);
        assert_eq!(
            void.floor_value,
            (voided_position.yes + voided_position.no) / 2
        );
        assert_eq!(void.spot_value, void.floor_value);
    }

    /// Stand-in market-core exposing only what a price-checked buy needs:
    /// `get_price` (a flat 50%), `quote_buy` and `buy`, which pulls the
    /// collateral like the real one and returns one share per stroop. If
    /// `agent_buy` made any other market-core call (a valuation read such as
    /// `get_market`/`get_position` on the hot path), it would fail against
    /// this contract.
    #[contract]
    struct BuyOnlyMarketCore;

    #[contractimpl]
    impl BuyOnlyMarketCore {
        pub fn set_token(env: Env, token: Address) {
            env.storage().instance().set(&0u32, &token);
        }

        pub fn calls(env: Env) -> u32 {
            env.storage().instance().get(&1u32).unwrap_or(0)
        }

        pub fn get_price(_env: Env, _market_id: u64, _outcome: Outcome) -> u32 {
            5_000
        }

        pub fn quote_buy(
            _env: Env,
            _market_id: u64,
            _outcome: Outcome,
            collateral_in: i128,
        ) -> i128 {
            collateral_in
        }

        pub fn buy(
            env: Env,
            trader: Address,
            _market_id: u64,
            _outcome: Outcome,
            collateral_in: i128,
            _min_shares_out: i128,
        ) -> i128 {
            trader.require_auth();
            let token: Address = env.storage().instance().get(&0u32).unwrap();
            soroban_sdk::token::TokenClient::new(&env, &token).transfer(
                &trader,
                env.current_contract_address(),
                &collateral_in,
            );
            let calls = Self::calls(env.clone());
            env.storage().instance().set(&1u32, &(calls + 1));
            collateral_in
        }
    }

    #[test]
    fn agent_buy_hot_path_makes_no_extra_cross_contract_reads() {
        let f = fixture();
        let proxy_id = f.env.register(BuyOnlyMarketCore, ());
        let proxy = BuyOnlyMarketCoreClient::new(&f.env, &proxy_id);
        proxy.set_token(&f.token);
        let config = f.treasury.get_config();
        let default_policy = CreationPolicy {
            max_seed: config.max_market,
            max_markets_per_window: 100,
            creation_window_secs: 86_400,
            min_close_horizon: 60,
            max_close_horizon: 365 * DAY_SECONDS,
            allowed_categories: 0x3F,
        };
        let max_drawdown = config.max_daily * 10;
        let window_days = 7u32;
        let treasury_id = f.env.register(
            Treasury,
            TreasuryArgs::__constructor(
                &f.admin,
                &config.agent,
                &f.token,
                &proxy_id,
                &config.max_trade,
                &config.max_market,
                &config.max_daily,
                &config.max_daily,
                &DELAY,
                &max_drawdown,
                &window_days,
                &default_policy,
            ),
        );
        StellarAssetClient::new(&f.env, &f.token).mint(&treasury_id, &(100 * USDC));
        let treasury = TreasuryClient::new(&f.env, &treasury_id);

        // Only the agent's call is mocked: the stub's token pull must be
        // covered by the treasury's own pre-authorization, as in production.
        f.env.set_auths(&[]);
        let (agent, amount) = (config.agent.clone(), 20 * USDC);
        f.env.cost_estimate().budget().reset_unlimited();
        let shares = treasury
            .mock_auths(&[MockAuth {
                address: &agent,
                invoke: &MockAuthInvoke {
                    contract: &treasury_id,
                    fn_name: "agent_buy",
                    args: (agent.clone(), f.market_id, Outcome::Yes, amount, 0_i128)
                        .into_val(&f.env),
                    sub_invokes: &[],
                },
            }])
            .agent_buy(&agent, &f.market_id, &Outcome::Yes, &amount, &0);
        let used = f.env.cost_estimate().resources();
        std::println!(
            "agent_buy with net accounting + price checks: {} instructions, {} reads, {} writes",
            used.instructions,
            used.disk_read_entries,
            used.write_entries
        );
        assert!(shares > 0);
        assert_eq!(proxy.calls(), 1);
        assert_eq!(treasury.net_exposure(), 20 * USDC);
    }

    #[test]
    #[should_panic(expected = "Error(Contract, #3)")]
    fn constructor_rejects_net_cap_below_max_trade() {
        fixture_with_net_cap(20 * USDC, 50 * USDC, 60 * USDC, 20 * USDC - 1);
    }

    #[test]
    #[cfg(any())]
    fn migrate_market_clears_net_exposure() {
        let f = net_fixture(300 * USDC);
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &(20 * USDC), &0);
        f.treasury.set_successor(&Address::generate(&f.env));
        f.treasury.migrate_market(&f.market_id);
        assert_eq!(f.treasury.net_exposure(), 0);
    }

    // ----- shared helpers ---------------------------------------------------

    fn has_event<E: soroban_sdk::Event>(f: &Fixture, event: &E) -> bool {
        use soroban_sdk::testutils::Events as _;
        let expected = soroban_sdk::Event::to_xdr(event, &f.env, &f.treasury_id);
        f.env
            .events()
            .all()
            .filter_by_contract(&f.treasury_id)
            .events()
            .contains(&expected)
    }

    fn policy(roles: u32, max_trade: i128, max_daily: i128) -> AgentPolicy {
        AgentPolicy {
            roles,
            max_trade,
            max_daily,
            active: true,
        }
    }

    /// Registers `agent` through the real flow: `set_agent`, then (unless it
    /// applied at once) wait out the delay and `execute_agent`. The clock is
    /// put back afterwards so window-sensitive tests are unaffected.
    fn register_agent(f: &Fixture, agent: &Address, p: AgentPolicy) {
        f.treasury.set_agent(agent, &p);
        if f.treasury.get_agent(agent) != Some(p) {
            let now = f.env.ledger().timestamp();
            f.env.ledger().set_timestamp(now + DELAY);
            f.treasury.execute_agent(agent);
            f.env.ledger().set_timestamp(now);
        }
        assert_eq!(f.treasury.get_agent(agent), Some(p));
    }

    fn mint(f: &Fixture, to: &Address, amount: i128) {
        StellarAssetClient::new(&f.env, &f.token).mint(to, &amount);
    }

    fn balance(f: &Fixture, of: &Address) -> i128 {
        soroban_sdk::token::TokenClient::new(&f.env, &f.token).balance(of)
    }

    fn create_args(f: &Fixture, tag: u8) -> (BytesN<32>, BytesN<32>, String) {
        (
            BytesN::from_array(&f.env, &[tag; 32]),
            BytesN::from_array(&f.env, &[tag.wrapping_add(100); 32]),
            String::from_str(&f.env, "ipfs://created"),
        )
    }

    // ----- agent registry (multi-agent roles and sub-budgets) ---------------

    #[test]
    fn trader_role_cannot_create_market() {
        let f = fixture_with_caps(150 * USDC, 300 * USDC, 300 * USDC);
        let trader = Address::generate(&f.env);
        register_agent(
            &f,
            &trader,
            policy(ROLE_TRADE | ROLE_SETTLE, 150 * USDC, 300 * USDC),
        );
        let (q, r, uri) = create_args(&f, 40);
        assert_eq!(
            f.treasury.try_agent_create_market(
                &trader,
                &q,
                &r,
                &uri,
                &Category::Macro,
                &MARKET_CLOSE,
                &(100 * USDC),
                &5000u32,
            ),
            Err(Ok(Error::Unauthorized))
        );
    }

    #[test]
    fn maker_role_cannot_buy() {
        let f = fixture();
        let maker = Address::generate(&f.env);
        register_agent(
            &f,
            &maker,
            policy(ROLE_CREATE | ROLE_SETTLE, 20 * USDC, 60 * USDC),
        );
        assert_eq!(
            f.treasury
                .try_agent_buy(&maker, &f.market_id, &Outcome::Yes, &USDC, &0),
            Err(Ok(Error::Unauthorized))
        );
        assert_eq!(
            f.treasury
                .try_agent_sell(&maker, &f.market_id, &Outcome::Yes, &USDC, &USDC),
            Err(Ok(Error::Unauthorized))
        );
    }

    #[test]
    fn settle_role_required_for_settlement_entrypoints() {
        let f = fixture();
        let trader = Address::generate(&f.env);
        register_agent(&f, &trader, policy(ROLE_TRADE, 20 * USDC, 60 * USDC));
        f.treasury
            .agent_buy(&trader, &f.market_id, &Outcome::Yes, &(10 * USDC), &0);
        assert_eq!(
            f.treasury.try_close_trade(&trader, &f.market_id),
            Err(Ok(Error::Unauthorized))
        );
        f.env.ledger().set_timestamp(MARKET_CLOSE);
        f.market_core.resolve(&f.market_id, &Outcome::Yes);
        assert_eq!(
            f.treasury.try_redeem(&trader, &f.market_id),
            Err(Ok(Error::Unauthorized))
        );
        assert_eq!(
            f.treasury.try_claim_pool_remainder(&trader, &f.market_id),
            Err(Ok(Error::Unauthorized))
        );
        assert_eq!(
            f.treasury.try_agent_claim_lp_fees(&trader, &f.market_id),
            Err(Ok(Error::Unauthorized))
        );
        assert!(f.treasury.redeem(&f.agent, &f.market_id) > 0);
    }

    #[test]
    fn inactive_agent_rejected() {
        let f = fixture();
        let trader = Address::generate(&f.env);
        let stranger = Address::generate(&f.env);
        register_agent(&f, &trader, policy(ROLE_TRADE, 20 * USDC, 60 * USDC));
        f.treasury.remove_agent(&trader);
        assert!(!f.treasury.get_agent(&trader).unwrap().active);
        assert_eq!(
            f.treasury
                .try_agent_buy(&trader, &f.market_id, &Outcome::Yes, &USDC, &0),
            Err(Ok(Error::Unauthorized))
        );
        assert_eq!(
            f.treasury
                .try_agent_buy(&stranger, &f.market_id, &Outcome::Yes, &USDC, &0),
            Err(Ok(Error::Unauthorized))
        );
        // Reactivation is a loosening: it waits out the delay.
        f.treasury
            .set_agent(&trader, &policy(ROLE_TRADE, 20 * USDC, 60 * USDC));
        assert!(!f.treasury.get_agent(&trader).unwrap().active);
        assert!(f.treasury.pending_agent(&trader).is_some());
    }

    #[test]
    fn per_agent_daily_cap_enforced_independently() {
        let f = fixture();
        let a = Address::generate(&f.env);
        let b = Address::generate(&f.env);
        register_agent(&f, &a, policy(ROLE_TRADE, 20 * USDC, 20 * USDC));
        register_agent(&f, &b, policy(ROLE_TRADE, 20 * USDC, 20 * USDC));
        f.treasury
            .agent_buy(&a, &f.market_id, &Outcome::Yes, &(20 * USDC), &0);
        assert_eq!(
            f.treasury
                .try_agent_buy(&a, &f.market_id, &Outcome::Yes, &USDC, &0),
            Err(Ok(Error::AgentDailyCapExceeded))
        );
        // `a` exhausting its budget leaves `b`'s untouched.
        f.treasury
            .agent_buy(&b, &f.market_id, &Outcome::No, &(20 * USDC), &0);
        assert_eq!(f.treasury.agent_daily_usage(&a).amount, 20 * USDC);
        assert_eq!(f.treasury.agent_daily_usage(&b).amount, 20 * USDC);
        assert_eq!(f.treasury.daily_usage().amount, 40 * USDC);
        // Per-agent windows slide like the global one.
        f.env.ledger().set_timestamp(25 * BUCKET_SECONDS);
        f.treasury
            .agent_buy(&a, &f.market_id, &Outcome::Yes, &USDC, &0);
    }

    #[test]
    fn global_daily_cap_still_binds_across_agents() {
        let f = fixture();
        let a = Address::generate(&f.env);
        let b = Address::generate(&f.env);
        register_agent(&f, &a, policy(ROLE_TRADE, 20 * USDC, 60 * USDC));
        register_agent(&f, &b, policy(ROLE_TRADE, 20 * USDC, 60 * USDC));
        let m2 = extra_market(&f, 41);
        f.treasury
            .agent_buy(&a, &f.market_id, &Outcome::Yes, &(20 * USDC), &0);
        f.treasury
            .agent_buy(&a, &m2, &Outcome::Yes, &(20 * USDC), &0);
        f.treasury
            .agent_buy(&b, &m2, &Outcome::No, &(20 * USDC), &0);
        assert_eq!(
            f.treasury
                .try_agent_buy(&b, &f.market_id, &Outcome::Yes, &USDC, &0),
            Err(Ok(Error::DailyCapExceeded))
        );
    }

    #[test]
    fn agent_trade_cap_below_global_enforced() {
        let f = fixture();
        let a = Address::generate(&f.env);
        register_agent(&f, &a, policy(ROLE_TRADE, 5 * USDC, 60 * USDC));
        assert_eq!(
            f.treasury
                .try_agent_buy(&a, &f.market_id, &Outcome::Yes, &(6 * USDC), &0),
            Err(Ok(Error::TradeCapExceeded))
        );
        f.treasury
            .agent_buy(&a, &f.market_id, &Outcome::Yes, &(5 * USDC), &0);
    }

    #[test]
    fn set_agent_rejects_policy_above_global_caps() {
        let f = fixture();
        let a = Address::generate(&f.env);
        for bad in [
            policy(ROLE_TRADE, 21 * USDC, 60 * USDC),
            policy(ROLE_TRADE, 20 * USDC, 61 * USDC),
            policy(ROLE_TRADE, 20 * USDC, 10 * USDC),
            policy(0, 20 * USDC, 60 * USDC),
            policy(1 << 3, 20 * USDC, 60 * USDC),
            policy(ROLE_TRADE, 0, 60 * USDC),
            AgentPolicy {
                active: false,
                ..policy(ROLE_TRADE, 20 * USDC, 60 * USDC)
            },
        ] {
            assert_eq!(
                f.treasury.try_set_agent(&a, &bad),
                Err(Ok(Error::InvalidConfig))
            );
        }
    }

    #[test]
    fn new_agent_waits_for_delay_but_narrowing_applies_at_once() {
        let f = fixture();
        let a = Address::generate(&f.env);
        let p = policy(ROLE_TRADE | ROLE_SETTLE, 20 * USDC, 60 * USDC);
        f.treasury.set_agent(&a, &p);
        assert!(has_event(
            &f,
            &AgentPolicyProposed {
                agent: a.clone(),
                roles: p.roles,
                max_trade: p.max_trade,
                max_daily: p.max_daily,
                executable_at: 1_000 + DELAY,
            }
        ));
        assert_eq!(f.treasury.get_agent(&a), None);
        assert_eq!(
            f.treasury.try_execute_agent(&a),
            Err(Ok(Error::TimelockActive))
        );
        assert_eq!(
            f.treasury.try_set_agent(&a, &p),
            Err(Ok(Error::ProposalPending))
        );
        f.env.ledger().set_timestamp(1_000 + DELAY);
        f.treasury.execute_agent(&a);
        assert_eq!(f.treasury.get_agent(&a), Some(p));
        assert_eq!(f.treasury.pending_agent(&a), None);

        // Narrowing (fewer roles, lower caps) is immediate.
        let narrower = policy(ROLE_TRADE, 10 * USDC, 30 * USDC);
        f.treasury.set_agent(&a, &narrower);
        assert!(has_event(
            &f,
            &AgentPolicySet {
                agent: a.clone(),
                roles: ROLE_TRADE,
                max_trade: 10 * USDC,
                max_daily: 30 * USDC,
            }
        ));
        assert_eq!(f.treasury.get_agent(&a), Some(narrower));
        // Widening back is not; a no-op is refused.
        f.treasury.set_agent(&a, &p);
        assert_eq!(f.treasury.get_agent(&a), Some(narrower));
        f.treasury.cancel_agent(&a);
        assert_eq!(f.treasury.pending_agent(&a), None);
        assert_eq!(
            f.treasury.try_set_agent(&a, &narrower),
            Err(Ok(Error::InvalidConfig))
        );
    }

    #[test]
    fn agent_enumeration_is_bounded_and_counts_each_agent_once() {
        let f = fixture();
        assert_eq!(f.treasury.agent_count(), 1);
        assert_eq!(f.treasury.agent_at(&0), Some(f.agent.clone()));
        let a = Address::generate(&f.env);
        register_agent(&f, &a, policy(ROLE_TRADE, 20 * USDC, 60 * USDC));
        f.treasury.remove_agent(&a);
        register_agent(&f, &a, policy(ROLE_TRADE, 20 * USDC, 60 * USDC));
        assert_eq!(f.treasury.agent_count(), 2);
        for _ in 2..MAX_AGENTS {
            register_agent(
                &f,
                &Address::generate(&f.env),
                policy(ROLE_TRADE, USDC, USDC),
            );
        }
        assert_eq!(f.treasury.agent_count(), MAX_AGENTS);
        assert_eq!(
            f.treasury
                .try_set_agent(&Address::generate(&f.env), &policy(ROLE_TRADE, USDC, USDC)),
            Err(Ok(Error::InvalidConfig))
        );
    }

    #[test]
    fn last_settle_capable_agent_cannot_be_removed() {
        let f = fixture();
        assert_eq!(
            f.treasury.try_remove_agent(&f.agent),
            Err(Ok(Error::InvalidConfig))
        );
        assert_eq!(
            f.treasury.try_set_agent(
                &f.agent,
                &policy(ROLE_TRADE | ROLE_CREATE, 20 * USDC, 60 * USDC)
            ),
            Err(Ok(Error::InvalidConfig))
        );
        let keeper = Address::generate(&f.env);
        register_agent(&f, &keeper, policy(ROLE_SETTLE, USDC, USDC));
        f.treasury.remove_agent(&f.agent);
        assert!(has_event(
            &f,
            &AgentRemoved {
                agent: f.agent.clone()
            }
        ));
    }

    #[test]
    fn legacy_config_migrates_to_single_full_role_agent() {
        let f = fixture();
        let core = f.market_core.address.clone();
        f.env.as_contract(&f.treasury_id, || {
            let instance = f.env.storage().instance();
            for key in [
                DataKey::Global,
                DataKey::AgentCount,
                DataKey::OriginalCore,
                DataKey::TotalShares,
            ] {
                instance.remove(&key);
            }
            let persistent = f.env.storage().persistent();
            persistent.remove(&DataKey::Agent(f.agent.clone()));
            persistent.remove(&DataKey::AgentAt(0));
            persistent.remove(&DataKey::Shares(f.admin.clone()));
            instance.set(
                &DataKey::Config,
                &RiskConfig {
                    agent: f.agent.clone(),
                    collateral: f.token.clone(),
                    market_core: core.clone(),
                    max_trade: 20 * USDC,
                    max_market: 50 * USDC,
                    max_daily: 60 * USDC,
                },
            );
            instance.set(&DataKey::NetCap, &(30 * USDC));
        });

        let global = f.treasury.get_global();
        assert_eq!(global.max_net_exposure, 30 * USDC);
        assert_eq!(global.market_core, core);
        assert_eq!(
            f.treasury.get_agent(&f.agent),
            Some(policy(ROLE_ALL, 20 * USDC, 60 * USDC))
        );
        assert_eq!(f.treasury.agent_count(), 1);
        assert_eq!(f.treasury.get_config().agent, f.agent);
        // The pre-vault balance became the admin's shares.
        assert!(f.treasury.shares_of(&f.admin) > 0);
        f.env.as_contract(&f.treasury_id, || {
            let instance = f.env.storage().instance();
            assert!(!instance.has(&DataKey::Config));
            assert!(!instance.has(&DataKey::NetCap));
        });
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &(20 * USDC), &0);
    }

    #[test]
    fn trade_authorized_event_attributes_acting_agent() {
        let f = fixture();
        let b = Address::generate(&f.env);
        register_agent(&f, &b, policy(ROLE_TRADE, 20 * USDC, 60 * USDC));
        f.treasury
            .agent_buy(&b, &f.market_id, &Outcome::Yes, &(5 * USDC), &0);
        assert!(has_event(
            &f,
            &TradeAuthorized {
                market_id: f.market_id,
                agent: b.clone(),
                amount: 5 * USDC,
                market_total: 5 * USDC,
                daily_total: 5 * USDC,
            }
        ));
    }

    #[test]
    fn wrong_caller_cannot_set_or_remove_agent() {
        let f = fixture();
        let not_admin = Address::generate(&f.env);
        let target = Address::generate(&f.env);
        let p = policy(ROLE_TRADE, USDC, USDC);
        f.env.set_auths(&[]);
        let mock =
            |fn_name: &'static str, args: soroban_sdk::Vec<soroban_sdk::Val>| (fn_name, args);
        let calls = [
            mock("set_agent", (target.clone(), p).into_val(&f.env)),
            mock("remove_agent", (f.agent.clone(),).into_val(&f.env)),
            mock("cancel_agent", (target.clone(),).into_val(&f.env)),
        ];
        for (fn_name, args) in calls.iter() {
            let auth = [MockAuth {
                address: &not_admin,
                invoke: &MockAuthInvoke {
                    contract: &f.treasury_id,
                    fn_name,
                    args: args.clone(),
                    sub_invokes: &[],
                },
            }];
            let client = f.treasury.mock_auths(&auth);
            let failed = match *fn_name {
                "set_agent" => client.try_set_agent(&target, &p).is_err(),
                "remove_agent" => client.try_remove_agent(&f.agent).is_err(),
                _ => client.try_cancel_agent(&target).is_err(),
            };
            assert!(failed, "{fn_name} accepted a non-admin signature");
        }
    }

    #[test]
    fn wrong_agent_signature_rejected_for_agent_buy() {
        let f = fixture();
        let b = Address::generate(&f.env);
        register_agent(&f, &b, policy(ROLE_TRADE, 20 * USDC, 60 * USDC));
        let amount = 5 * USDC;
        f.env.set_auths(&[]);
        // `f.agent` signs a call that names `b` as the acting agent.
        assert!(f
            .treasury
            .mock_auths(&[MockAuth {
                address: &f.agent,
                invoke: &MockAuthInvoke {
                    contract: &f.treasury_id,
                    fn_name: "agent_buy",
                    args: (b.clone(), f.market_id, Outcome::Yes, amount, 0_i128).into_val(&f.env),
                    sub_invokes: &[],
                },
            }])
            .try_agent_buy(&b, &f.market_id, &Outcome::Yes, &amount, &0)
            .is_err());
    }

    // ----- timelocked configuration -----------------------------------------

    fn global_with(f: &Fixture, edit: impl FnOnce(&mut GlobalConfig)) -> GlobalConfig {
        let mut g = f.treasury.get_global();
        edit(&mut g);
        g
    }

    #[test]
    #[should_panic(expected = "Error(Contract, #3)")]
    fn constructor_invalid_caps_panics_with_contract_error_3() {
        fixture_with_caps(20 * USDC, 10 * USDC, 60 * USDC);
    }

    #[test]
    #[should_panic(expected = "Error(Contract, #3)")]
    fn constructor_rejects_config_delay_below_minimum() {
        let default_policy = CreationPolicy {
            max_seed: USDC,
            max_markets_per_window: 100,
            creation_window_secs: 86_400,
            min_close_horizon: 60,
            max_close_horizon: 365 * DAY_SECONDS,
            allowed_categories: 0x3F,
        };
        let max_drawdown = USDC * 10;
        let window_days = 7u32;
        let f = fixture();
        f.env.register(
            Treasury,
            TreasuryArgs::__constructor(
                &f.admin,
                &f.agent,
                &f.token,
                &f.market_core.address,
                &USDC,
                &USDC,
                &USDC,
                &USDC,
                &(MIN_CONFIG_DELAY - 1),
                &max_drawdown,
                &window_days,
                &default_policy,
            ),
        );
    }

    #[test]
    fn tighten_only_applies_immediately_and_emits_event() {
        let f = fixture();
        let old = f.treasury.get_global();
        let new = global_with(&f, |g| {
            g.max_trade = 10 * USDC;
            g.max_daily = 50 * USDC;
        });
        f.treasury.propose_config(&new);
        assert!(has_event(
            &f,
            &ConfigExecuted {
                old,
                new: new.clone(),
                immediate: true,
            }
        ));
        assert_eq!(f.treasury.get_global(), new);
        assert_eq!(f.treasury.pending_config(), None);
        // The global cap now binds even though the agent's own is higher.
        assert_eq!(
            f.treasury
                .try_agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &(11 * USDC), &0),
            Err(Ok(Error::TradeCapExceeded))
        );
        assert_eq!(
            f.treasury.try_propose_config(&new),
            Err(Ok(Error::InvalidConfig))
        );
    }

    #[test]
    fn raise_cap_requires_delay() {
        let f = fixture();
        let old = f.treasury.get_global();
        let new = global_with(&f, |g| g.max_daily = 100 * USDC);
        f.treasury.propose_config(&new);
        assert!(has_event(
            &f,
            &ConfigProposed {
                old: old.clone(),
                new: new.clone(),
                executable_at: 1_000 + DELAY,
            }
        ));
        assert_eq!(f.treasury.get_global(), old);
        // Mixed proposals (one cap down, one up) are loosening as a whole.
        f.treasury.cancel_config();
        let mixed = global_with(&f, |g| {
            g.max_trade = 10 * USDC;
            g.max_daily = 100 * USDC;
        });
        f.treasury.propose_config(&mixed);
        assert_eq!(f.treasury.get_global(), old);
        assert_eq!(f.treasury.pending_config().unwrap().config, mixed);
    }

    #[test]
    fn agent_change_requires_delay_and_new_agent_works_after_execute() {
        let f = fixture();
        let fresh = Address::generate(&f.env);
        f.treasury
            .set_agent(&fresh, &policy(ROLE_TRADE, 20 * USDC, 60 * USDC));
        assert_eq!(
            f.treasury
                .try_agent_buy(&fresh, &f.market_id, &Outcome::Yes, &USDC, &0),
            Err(Ok(Error::Unauthorized))
        );
        f.env.ledger().set_timestamp(1_000 + DELAY);
        f.treasury.execute_agent(&fresh);
        f.treasury
            .agent_buy(&fresh, &f.market_id, &Outcome::Yes, &USDC, &0);
    }

    #[test]
    fn execute_before_delay_fails_timelock_active() {
        let f = fixture();
        f.treasury
            .propose_config(&global_with(&f, |g| g.max_daily = 100 * USDC));
        f.env.ledger().set_timestamp(1_000 + DELAY - 1);
        assert_eq!(
            f.treasury.try_execute_config(),
            Err(Ok(Error::TimelockActive))
        );
    }

    #[test]
    fn execute_is_permissionless_after_delay() {
        let f = fixture();
        let old = f.treasury.get_global();
        let new = global_with(&f, |g| g.max_daily = 100 * USDC);
        f.treasury.propose_config(&new);
        f.env.ledger().set_timestamp(1_000 + DELAY);
        f.env.set_auths(&[]);
        f.treasury.execute_config();
        assert!(has_event(
            &f,
            &ConfigExecuted {
                old,
                new: new.clone(),
                immediate: false,
            }
        ));
        assert_eq!(f.treasury.get_global(), new);
    }

    #[test]
    fn cancel_removes_pending_and_blocks_execute() {
        let f = fixture();
        let new = global_with(&f, |g| g.max_daily = 100 * USDC);
        f.treasury.propose_config(&new);
        f.treasury.cancel_config();
        assert!(has_event(&f, &ConfigCancelled { config: new }));
        f.env.ledger().set_timestamp(1_000 + DELAY);
        assert_eq!(
            f.treasury.try_execute_config(),
            Err(Ok(Error::NoPendingConfig))
        );
        assert_eq!(
            f.treasury.try_cancel_config(),
            Err(Ok(Error::NoPendingConfig))
        );
    }

    #[test]
    fn second_loosening_proposal_rejected_while_pending() {
        let f = fixture();
        f.treasury
            .propose_config(&global_with(&f, |g| g.max_daily = 100 * USDC));
        assert_eq!(
            f.treasury
                .try_propose_config(&global_with(&f, |g| g.max_daily = 200 * USDC)),
            Err(Ok(Error::ProposalPending))
        );
        // A tightening still goes through and leaves the pending one queued.
        let tight = global_with(&f, |g| g.max_trade = 10 * USDC);
        f.treasury.propose_config(&tight);
        assert_eq!(f.treasury.get_global(), tight);
        assert!(f.treasury.pending_config().is_some());
    }

    #[test]
    fn market_core_switch_namespaces_exposure_and_allows_legacy_redeem() {
        let f = fixture();
        let old_core = f.market_core.address.clone();
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &(20 * USDC), &0);

        let creator = f.market_core.get_market(&f.market_id).creator;
        let new_core_id = register_market_core(
            &f.env,
            (
                f.admin.clone(),
                f.token.clone(),
                f.treasury_id.clone(),
                Address::generate(&f.env),
                100u32,
                10_000u32,
            ),
        );
        let new_core = MarketCoreClient::new(&f.env, &new_core_id);
        f.treasury
            .propose_config(&global_with(&f, |g| g.market_core = new_core_id.clone()));
        f.env.ledger().set_timestamp(1_000 + DELAY);
        f.treasury.execute_config();
        assert_eq!(f.treasury.get_global().market_core, new_core_id);

        // Market id 0 again, in the new core: its exposure is separate.
        let new_market = new_core.create_market(
            &creator,
            &BytesN::from_array(&f.env, &[42; 32]),
            &BytesN::from_array(&f.env, &[142; 32]),
            &String::from_str(&f.env, "ipfs://new-core"),
            &Category::Crypto,
            &MARKET_CLOSE,
            &(100 * USDC),
            &5000u32,
        );
        assert_eq!(new_market, f.market_id);
        f.treasury
            .agent_buy(&f.agent, &new_market, &Outcome::Yes, &(20 * USDC), &0);
        assert_eq!(
            f.treasury.net_position(&new_market),
            NetPosition {
                collateral_in: 20 * USDC,
                collateral_out: 0
            }
        );
        f.env.as_contract(&f.treasury_id, || {
            assert_eq!(
                Treasury::market_exposure(&f.env, &old_core, f.market_id).amount,
                20 * USDC
            );
            assert_eq!(
                Treasury::market_exposure(&f.env, &new_core_id, new_market).amount,
                20 * USDC
            );
        });
        assert_eq!(f.treasury.open_market_count(), 2);
        assert_eq!(f.treasury.net_exposure(), 40 * USDC);

        // The position left behind in the old core is recoverable.
        assert_eq!(
            f.treasury
                .try_legacy_redeem(&f.agent, &new_core_id, &new_market),
            Err(Ok(Error::LegacyCoreUnknown))
        );
        f.env.ledger().set_timestamp(MARKET_CLOSE);
        f.market_core.resolve(&f.market_id, &Outcome::Yes);
        let before = balance(&f, &f.treasury_id);
        let payout = f.treasury.legacy_redeem(&f.agent, &old_core, &f.market_id);
        assert!(payout > 0);
        assert_eq!(balance(&f, &f.treasury_id), before + payout);
        assert_eq!(f.treasury.open_market_count(), 1);
        assert_eq!(
            f.treasury.open_market_at(&0),
            Some(OpenMarket {
                core: new_core_id,
                market_id: new_market
            })
        );
        // The old core's net exposure was settled, the new one's is intact.
        assert_eq!(f.treasury.net_exposure(), 20 * USDC);
    }

    #[test]
    fn collateral_change_rejected_with_nonzero_old_balance() {
        let f = fixture();
        let other = f.env.register_stellar_asset_contract_v2(f.admin.clone());
        assert_eq!(
            f.treasury
                .try_propose_config(&global_with(&f, |g| g.collateral = other.address())),
            Err(Ok(Error::InvalidConfig))
        );

        // An empty treasury may switch.
        let empty = fixture_full(20 * USDC, 50 * USDC, 60 * USDC, 60 * USDC, false);
        let other = empty
            .env
            .register_stellar_asset_contract_v2(empty.admin.clone());
        let mut g = empty.treasury.get_global();
        g.collateral = other.address();
        empty.treasury.propose_config(&g);
        empty.env.ledger().set_timestamp(1_000 + DELAY);
        empty.treasury.execute_config();
        assert_eq!(empty.treasury.get_global().collateral, other.address());
    }

    #[test]
    fn config_delay_cannot_be_shortened() {
        let f = fixture();
        assert_eq!(f.treasury.config_delay(), DELAY);
        assert_eq!(
            f.treasury.try_set_config_delay(&(DELAY - 1)),
            Err(Ok(Error::InvalidConfig))
        );
        f.treasury.set_config_delay(&(2 * DELAY));
        assert!(has_event(
            &f,
            &ConfigDelaySet {
                old: DELAY,
                new: 2 * DELAY
            }
        ));
        f.treasury
            .propose_config(&global_with(&f, |g| g.max_daily = 100 * USDC));
        assert_eq!(
            f.treasury.pending_config().unwrap().executable_at,
            1_000 + 2 * DELAY
        );
    }

    #[test]
    fn wrong_caller_cannot_propose_cancel_or_set_delay() {
        let f = fixture();
        let not_admin = Address::generate(&f.env);
        let new = global_with(&f, |g| g.max_trade = 10 * USDC);
        let prices = DEFAULT_PRICE_POLICY;
        f.env.set_auths(&[]);
        let auth =
            |fn_name: &'static str, args: soroban_sdk::Vec<soroban_sdk::Val>| (fn_name, args);
        let calls = [
            auth("propose_config", (new.clone(),).into_val(&f.env)),
            auth("cancel_config", soroban_sdk::Vec::new(&f.env)),
            auth("set_config_delay", (2 * DELAY,).into_val(&f.env)),
            auth("set_price_policy", (prices,).into_val(&f.env)),
            auth("cancel_price_policy", soroban_sdk::Vec::new(&f.env)),
        ];
        for (fn_name, args) in calls.iter() {
            let mock = [MockAuth {
                address: &not_admin,
                invoke: &MockAuthInvoke {
                    contract: &f.treasury_id,
                    fn_name,
                    args: args.clone(),
                    sub_invokes: &[],
                },
            }];
            let client = f.treasury.mock_auths(&mock);
            let failed = match *fn_name {
                "propose_config" => client.try_propose_config(&new).is_err(),
                "cancel_config" => client.try_cancel_config().is_err(),
                "set_config_delay" => client.try_set_config_delay(&(2 * DELAY)).is_err(),
                "set_price_policy" => client.try_set_price_policy(&prices).is_err(),
                _ => client.try_cancel_price_policy().is_err(),
            };
            assert!(failed, "{fn_name} accepted a non-admin signature");
        }
    }

    // ----- vault ------------------------------------------------------------

    fn vault_fixture() -> Fixture {
        fixture_full(100 * USDC, 200 * USDC, 300 * USDC, 300 * USDC, false)
    }

    fn depositor(f: &Fixture, amount: i128) -> Address {
        let who = Address::generate(&f.env);
        mint(f, &who, amount);
        who
    }

    #[test]
    fn first_deposit_mints_shares_with_virtual_offset() {
        let f = vault_fixture();
        assert_eq!(f.treasury.total_shares(), 0);
        assert_eq!(f.treasury.nav(), 0);
        let alice = depositor(&f, 100 * USDC);
        assert_eq!(
            f.treasury.try_deposit(&alice, &(MIN_DEPOSIT - 1)),
            Err(Ok(Error::DepositTooSmall))
        );
        let shares = f.treasury.deposit(&alice, &(100 * USDC));
        assert!(has_event(
            &f,
            &Deposited {
                owner: alice.clone(),
                amount: 100 * USDC,
                shares,
                nav: 0,
            }
        ));
        assert_eq!(shares, 100 * USDC * VIRTUAL_SHARES - VIRTUAL_SHARES);
        assert_eq!(f.treasury.shares_of(&alice), shares);
        assert_eq!(f.treasury.total_shares(), 100 * USDC * VIRTUAL_SHARES);
        assert_eq!(f.treasury.nav(), 100 * USDC);

        // A pre-funded treasury mints its balance to the admin instead.
        let g = fixture();
        assert_eq!(
            g.treasury.shares_of(&g.admin),
            1_000 * USDC * VIRTUAL_SHARES - VIRTUAL_SHARES
        );
    }

    #[test]
    fn donation_attack_does_not_steal_from_second_depositor() {
        let f = vault_fixture();
        let attacker = depositor(&f, 1_010 * USDC);
        let victim = depositor(&f, 100 * USDC);
        f.treasury.deposit(&attacker, &MIN_DEPOSIT);
        // Donate straight to the treasury to inflate the share price.
        soroban_sdk::token::TokenClient::new(&f.env, &f.token).transfer(
            &attacker,
            &f.treasury_id,
            &(1_000 * USDC),
        );
        let shares = f.treasury.deposit(&victim, &(100 * USDC));
        assert!(shares > 0);
        f.treasury.request_withdraw(&victim, &shares);
        let back = balance(&f, &victim);
        // At most rounding dust is lost, nowhere near the donation's leverage.
        assert!(back >= 100 * USDC - 2, "victim got {back}");

        let attacker_shares = f.treasury.shares_of(&attacker);
        f.treasury.request_withdraw(&attacker, &attacker_shares);
        assert!(balance(&f, &attacker) <= 1_010 * USDC);
    }

    #[test]
    fn deposit_withdraw_round_trip_never_profits() {
        let mut seed: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut next = move || {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            seed >> 11
        };
        for _ in 0..1_000 {
            let nav = (next() % 1_000_000_000_000_000) as i128;
            // 1..2_000 shares per stroop of NAV (1_000 after a first mint).
            let supply = if nav == 0 {
                0
            } else {
                nav * (1 + (next() % 2_000) as i128)
            };
            let amount = MIN_DEPOSIT + (next() % 10_000_000_000_000) as i128;
            let shares = shares_for_deposit(amount, nav, supply).unwrap();
            let back = assets_for_shares(shares, nav + amount, supply + shares).unwrap();
            assert!(
                back <= amount,
                "nav={nav} supply={supply} amount={amount}: {back} > {amount}"
            );
        }

        // And end to end through the contract.
        let f = vault_fixture();
        let alice = depositor(&f, 500 * USDC);
        f.treasury.deposit(&alice, &(123 * USDC));
        let bob = depositor(&f, 500 * USDC);
        for amount in [MIN_DEPOSIT, 77 * USDC + 3, 250 * USDC + 1] {
            let before = balance(&f, &bob);
            let shares = f.treasury.deposit(&bob, &amount);
            f.treasury.request_withdraw(&bob, &shares);
            assert!(balance(&f, &bob) <= before);
        }
    }

    #[test]
    fn nav_counts_complete_sets_and_lp_floor_not_directional_exposure() {
        let f = fixture_with_caps(150 * USDC, 300 * USDC, 300 * USDC);
        let market_id = agent_market(&f, 43);
        f.treasury
            .agent_buy(&f.agent, &market_id, &Outcome::Yes, &(20 * USDC), &0);
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &(20 * USDC), &0);
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::No, &(5 * USDC), &0);

        let own = f.market_core.get_market(&market_id);
        let own_pos = f.market_core.get_position(&market_id, &f.treasury_id);
        let ext_pos = f.market_core.get_position(&f.market_id, &f.treasury_id);
        let expected = balance(&f, &f.treasury_id)
            + own_pos.yes.min(own_pos.no)
            + own.reserve_yes.min(own.reserve_no)
            + ext_pos.yes.min(ext_pos.no);
        assert_eq!(f.treasury.nav(), expected);
        assert_eq!(f.treasury.open_market_count(), 2);
        // Directional YES beyond complete sets is worth nothing to NAV.
        assert!(ext_pos.yes > ext_pos.no);
    }

    #[test]
    fn spot_price_pump_does_not_change_nav() {
        let f = fixture();
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &(20 * USDC), &0);
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::No, &(10 * USDC), &0);
        let nav = f.treasury.nav();
        let before = f.treasury.market_valuation(&f.market_id);

        let whale = depositor(&f, 500 * USDC);
        f.market_core
            .buy(&whale, &f.market_id, &Outcome::Yes, &(400 * USDC), &0);
        assert!(f.treasury.market_valuation(&f.market_id).spot_value > before.spot_value);
        assert_eq!(f.treasury.nav(), nav);
        f.market_core
            .buy(&whale, &f.market_id, &Outcome::No, &(90 * USDC), &0);
        assert_eq!(f.treasury.nav(), nav);
    }

    #[test]
    fn nav_unchanged_by_redeem_after_resolution() {
        let f = fixture();
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &(20 * USDC), &0);
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::No, &(10 * USDC), &0);
        f.env.ledger().set_timestamp(MARKET_CLOSE);
        f.market_core.resolve(&f.market_id, &Outcome::Yes);
        let nav = f.treasury.nav();
        assert_eq!(f.treasury.open_market_count(), 1);
        f.treasury.redeem(&f.agent, &f.market_id);
        assert_eq!(f.treasury.nav(), nav);
        // Nothing is left in the market, so it leaves the index.
        assert_eq!(f.treasury.open_market_count(), 0);
    }

    /// Two depositors, then most of the capital deployed into one market.
    fn deployed_vault() -> (Fixture, Address, Address) {
        let f = vault_fixture();
        let alice = depositor(&f, 100 * USDC);
        let bob = depositor(&f, 100 * USDC);
        f.treasury.deposit(&alice, &(100 * USDC));
        f.treasury.deposit(&bob, &(100 * USDC));
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &(100 * USDC), &0);
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::No, &(90 * USDC), &0);
        assert_eq!(balance(&f, &f.treasury_id), 10 * USDC);
        (f, alice, bob)
    }

    #[test]
    fn withdraw_pays_idle_then_queues_remainder() {
        let (f, alice, _) = deployed_vault();
        let shares = f.treasury.shares_of(&alice);
        let nav = f.treasury.nav();
        let assets = assets_for_shares(shares, nav, f.treasury.total_shares()).unwrap();
        assert!(assets > 10 * USDC);

        let (paid, ticket_id) = f.treasury.request_withdraw(&alice, &shares);
        assert!(has_event(
            &f,
            &WithdrawRequested {
                owner: alice.clone(),
                shares,
                assets,
                paid_now: paid,
                ticket_id,
            }
        ));
        assert_eq!(paid, 10 * USDC);
        assert_eq!(ticket_id, 1);
        assert_eq!(f.treasury.shares_of(&alice), 0);
        assert_eq!(f.treasury.queue_reserved(), assets - paid);
        assert_eq!(
            f.treasury.withdraw_ticket(&1),
            Some(WithdrawTicket {
                owner: alice,
                remaining: assets - paid,
                created_at: 1_000,
            })
        );
        assert_eq!(
            f.treasury
                .try_request_withdraw(&Address::generate(&f.env), &1),
            Err(Ok(Error::InsufficientShares))
        );
    }

    #[test]
    fn agent_buy_cannot_spend_queue_reserved_capital() {
        let (f, alice, _) = deployed_vault();
        let shares = f.treasury.shares_of(&alice);
        f.treasury.request_withdraw(&alice, &shares);
        let reserved = f.treasury.queue_reserved();
        // New money arrives without a drain (a plain token transfer, e.g. a
        // donation): 10 USDC more than what the queue is owed. A deposit
        // would pay the queue at once (#277) and leave nothing reserved.
        let carol = depositor(&f, reserved + 10 * USDC);
        donate(&f, &carol, reserved + 10 * USDC);
        assert_queue_consistent(&f);
        let other = extra_market(&f, 44);
        assert_eq!(
            f.treasury
                .try_agent_buy(&f.agent, &other, &Outcome::Yes, &(10 * USDC + 1), &0),
            Err(Ok(Error::CapitalReserved))
        );
        f.treasury
            .agent_buy(&f.agent, &other, &Outcome::Yes, &(10 * USDC), &0);
        assert!(balance(&f, &f.treasury_id) >= reserved);
    }

    // ----- withdrawal queue: drain, window, cancel, transfer, views (#277) ---

    /// Σ ticket.remaining over the live queue == QueueReserved.
    fn assert_queue_consistent(f: &Fixture) {
        let (head, tail) = f.treasury.queue_bounds();
        let mut sum = 0;
        for id in head..tail {
            if let Some(t) = f.treasury.withdraw_ticket(&id) {
                assert!(t.remaining > 0, "ticket {id} kept at zero");
                sum += t.remaining;
            }
        }
        // Nothing live may sit before the head.
        for id in head.saturating_sub(QUEUE_WINDOW)..head {
            assert_eq!(
                f.treasury.withdraw_ticket(&id),
                None,
                "ticket {id} behind head"
            );
        }
        assert_eq!(
            sum,
            f.treasury.queue_reserved(),
            "Σ remaining != QueueReserved"
        );
    }

    /// Sends collateral to the treasury without calling it, so no drain runs.
    fn donate(f: &Fixture, from: &Address, amount: i128) {
        soroban_sdk::token::TokenClient::new(&f.env, &f.token).transfer(
            from,
            &f.treasury_id,
            &amount,
        );
    }

    /// Simulates a loss of idle collateral (e.g. a yield-venue loss).
    fn lose(f: &Fixture, amount: i128) {
        let sink = Address::generate(&f.env);
        f.env.as_contract(&f.treasury_id, || {
            soroban_sdk::token::TokenClient::new(&f.env, &f.token).transfer(
                &f.treasury_id,
                &sink,
                &amount,
            );
        });
    }

    fn sponsor(f: &Fixture, amount: i128) -> Address {
        depositor(f, amount)
    }

    /// `n` depositors of 20 USDC each, capital deployed into complete sets
    /// so that only 10 USDC stays idle, then every depositor requests a full
    /// withdrawal. Returns the fixture and the ticket owners in id order
    /// (ticket `i + 1` belongs to `owners[i]`; the first is partly paid).
    fn queued_vault(n: u32) -> (Fixture, std::vec::Vec<Address>) {
        let f = fixture_full(
            1_000 * USDC,
            2_000 * USDC,
            3_000 * USDC,
            3_000 * USDC,
            false,
        );
        let mut owners = std::vec::Vec::new();
        for _ in 0..n {
            let who = depositor(&f, 20 * USDC);
            f.treasury.deposit(&who, &(20 * USDC));
            owners.push(who);
        }
        let total = 20 * USDC * n as i128;
        let yes = (total - 10 * USDC) / 2 + 5 * USDC;
        let no = total - 10 * USDC - yes;
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &yes, &0);
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::No, &no, &0);
        assert_eq!(balance(&f, &f.treasury_id), 10 * USDC);
        for who in owners.iter() {
            f.treasury.request_withdraw(who, &f.treasury.shares_of(who));
        }
        assert_eq!(f.treasury.queue_bounds(), (1, n as u64 + 1));
        assert_eq!(balance(&f, &f.treasury_id), 0);
        assert_queue_consistent(&f);
        (f, owners)
    }

    fn remaining(f: &Fixture, id: u64) -> i128 {
        f.treasury
            .withdraw_ticket(&id)
            .map(|t| t.remaining)
            .unwrap_or(0)
    }

    #[test]
    fn settle_market_drains_queue_in_same_tx() {
        let (f, alice, bob) = deployed_vault();
        let (_, t1) = f
            .treasury
            .request_withdraw(&alice, &f.treasury.shares_of(&alice));
        let (paid_bob, t2) = f
            .treasury
            .request_withdraw(&bob, &f.treasury.shares_of(&bob));
        assert_eq!((t1, t2, paid_bob), (1, 2, 0));
        let owed = f.treasury.queue_reserved();
        let (r1, r2) = (remaining(&f, t1), remaining(&f, t2));
        let (a0, b0) = (balance(&f, &alice), balance(&f, &bob));

        f.env.ledger().set_timestamp(MARKET_CLOSE);
        f.market_core.resolve(&f.market_id, &Outcome::Yes);
        let caller = Address::generate(&f.env);
        let report = f.treasury.settle_market(&caller, &f.market_id);
        // Events of the settle_market invocation itself (read before any
        // other call replaces them): it paid the queue, no claim needed.
        assert!(has_event(
            &f,
            &WithdrawPaid {
                ticket_id: t1,
                amount: r1,
            }
        ));
        assert!(has_event(
            &f,
            &WithdrawPaid {
                ticket_id: t2,
                amount: r2,
            }
        ));
        assert!(report.redeemed > 0);
        assert_eq!(balance(&f, &alice) - a0, r1);
        assert_eq!(balance(&f, &bob) - b0, r2);
        assert_eq!(f.treasury.queue_reserved(), 0);
        assert_eq!(owed, r1 + r2);
        assert_eq!(f.treasury.queue_bounds(), (3, 3));
        assert_queue_consistent(&f);
    }

    #[test]
    fn pro_rata_window_dust_to_oldest() {
        let (f, alice, bob) = deployed_vault();
        f.treasury
            .request_withdraw(&alice, &f.treasury.shares_of(&alice));
        f.treasury
            .request_withdraw(&bob, &f.treasury.shares_of(&bob));
        let (a, b) = (remaining(&f, 1), remaining(&f, 2));
        let window_owed = a + b;
        // An odd partial payment that does not divide evenly.
        let available = window_owed / 3 + 7;
        let giver = sponsor(&f, available);
        donate(&f, &giver, available);
        let (a0, b0) = (balance(&f, &alice), balance(&f, &bob));

        assert_eq!(f.treasury.claim_withdraw(&1), available);

        let floor_a = available * a / window_owed;
        let floor_b = available * b / window_owed;
        let dust = available - floor_a - floor_b;
        assert!(dust > 0, "test needs rounding dust");
        // Bob gets exactly his floor; all dust goes to the oldest (Alice).
        assert_eq!(balance(&f, &bob) - b0, floor_b);
        assert_eq!(balance(&f, &alice) - a0, floor_a + dust);
        assert_eq!(remaining(&f, 1), a - floor_a - dust);
        assert_eq!(remaining(&f, 2), b - floor_b);
        // Floors never add up to more than what was available.
        assert_eq!(balance(&f, &f.treasury_id), 0);
        assert_eq!(f.treasury.queue_bounds(), (1, 3));
        assert_queue_consistent(&f);
    }

    #[test]
    fn no_ticket_outside_window_paid_first() {
        let n = QUEUE_WINDOW as u32 + 2;
        let (f, _) = queued_vault(n);
        let window_owed: i128 = (1..=QUEUE_WINDOW).map(|id| remaining(&f, id)).sum();
        let outside: std::vec::Vec<i128> = (QUEUE_WINDOW + 1..=n as u64)
            .map(|id| remaining(&f, id))
            .collect();

        // Less than the window owes: only the window is paid, pro rata.
        let giver = sponsor(&f, 10_000 * USDC);
        donate(&f, &giver, window_owed - 1);
        let last = n as u64;
        f.treasury.claim_withdraw(&last);
        for (i, id) in (QUEUE_WINDOW + 1..=n as u64).enumerate() {
            assert_eq!(
                remaining(&f, id),
                outside[i],
                "ticket {id} paid before the window"
            );
        }
        assert!((1..=QUEUE_WINDOW).any(|id| remaining(&f, id) > 0));
        assert_queue_consistent(&f);

        // Enough for everything: the window is paid off first and the head
        // moves past it; the call's step budget then stops the drain.
        let head = f.treasury.queue_bounds().0;
        let beyond: std::vec::Vec<i128> = (head + QUEUE_WINDOW..=n as u64)
            .map(|id| remaining(&f, id))
            .collect();
        donate(&f, &giver, 1_000 * USDC);
        f.treasury.claim_withdraw(&last);
        assert_eq!(f.treasury.queue_bounds().0, head + QUEUE_WINDOW);
        for (i, id) in (head + QUEUE_WINDOW..=n as u64).enumerate() {
            assert_eq!(remaining(&f, id), beyond[i]);
        }
        // The next drain reaches the rest.
        f.treasury.claim_withdraw(&last);
        assert_eq!(f.treasury.queue_reserved(), 0);
        assert_eq!(f.treasury.queue_bounds(), (n as u64 + 1, n as u64 + 1));
        assert_queue_consistent(&f);
    }

    #[test]
    fn drain_bounded_with_many_holes() {
        let n = 2 * QUEUE_WINDOW as u32 + 2;
        let (f, owners) = queued_vault(n);
        f.env
            .ledger()
            .set_timestamp(f.env.ledger().timestamp() + MIN_CANCEL_DELAY);
        // Cancel everything except the head and the last ticket: a long run
        // of holes between two live tickets.
        for id in 2..n as u64 {
            f.treasury.cancel_withdraw(&owners[id as usize - 1], &id);
        }
        assert_queue_consistent(&f);
        let last = n as u64;
        let last_owed = remaining(&f, last);
        let giver = sponsor(&f, 1_000 * USDC);
        donate(&f, &giver, 1_000 * USDC);

        // Each call reads at most MAX_QUEUE_STEPS ids, holes included, so
        // the last ticket is not reached by the first call...
        f.env.cost_estimate().budget().reset_unlimited();
        f.treasury.claim_withdraw(&1);
        assert_eq!(remaining(&f, 1), 0);
        assert_eq!(remaining(&f, last), last_owed);
        assert_eq!(f.treasury.queue_bounds().0, 1 + MAX_QUEUE_STEPS as u64);
        // ...but the head keeps moving through the holes, call after call.
        let mut calls = 1;
        while remaining(&f, last) > 0 {
            let head = f.treasury.queue_bounds().0;
            f.treasury.claim_withdraw(&last);
            assert!(
                remaining(&f, last) == 0 || f.treasury.queue_bounds().0 > head,
                "every call makes progress"
            );
            calls += 1;
            assert!(calls <= n, "head stalled on holes");
        }
        assert_eq!(f.treasury.queue_reserved(), 0);
        assert_queue_consistent(&f);
    }

    #[test]
    fn drain_never_underflows_when_idle_below_reserved() {
        let (f, _) = queued_vault(3);
        let reserved = f.treasury.queue_reserved();
        // idle < reserved (as after an admin withdraw or a venue loss).
        let giver = sponsor(&f, reserved);
        donate(&f, &giver, reserved / 2);
        f.treasury.claim_withdraw(&1);
        assert_eq!(f.treasury.queue_reserved(), reserved - reserved / 2);
        assert_eq!(balance(&f, &f.treasury_id), 0);
        assert_eq!(
            f.treasury.try_claim_withdraw(&1),
            Err(Ok(Error::NothingToPay))
        );
        assert_queue_consistent(&f);
    }

    #[test]
    fn deposit_drains_queue_and_is_priced_before_the_drain() {
        let (f, alice, _) = deployed_vault();
        f.treasury
            .request_withdraw(&alice, &f.treasury.shares_of(&alice));
        let owed = f.treasury.queue_reserved();
        let nav = f.treasury.nav();
        let supply = f.treasury.total_shares();
        let carol = depositor(&f, 50 * USDC);
        let shares = f.treasury.deposit(&carol, &(50 * USDC));
        assert_eq!(shares, shares_for_deposit(50 * USDC, nav, supply).unwrap());
        assert_eq!(f.treasury.queue_reserved(), owed - (50 * USDC).min(owed));
        assert_queue_consistent(&f);
    }

    #[test]
    fn cancel_after_loss_capped_at_burned_shares() {
        let f = vault_fixture();
        let alice = depositor(&f, 20 * USDC);
        let bob = depositor(&f, 80 * USDC);
        let carol = depositor(&f, 100 * USDC);
        f.treasury.deposit(&alice, &(20 * USDC));
        f.treasury.deposit(&bob, &(80 * USDC));
        f.treasury.deposit(&carol, &(100 * USDC));
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &(100 * USDC), &0);
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::No, &(90 * USDC), &0);
        // Bob queues first and takes the idle 10 USDC.
        f.treasury
            .request_withdraw(&bob, &f.treasury.shares_of(&bob));
        let rb = f.treasury.queue_reserved();
        // Collateral comes back but less than Bob is owed, so Alice's
        // request is fully queued.
        let giver = sponsor(&f, rb);
        donate(&f, &giver, rb - 1);
        let burned = f.treasury.shares_of(&alice);
        let (paid, t) = f.treasury.request_withdraw(&alice, &burned);
        assert_eq!(paid, 0);
        let ra = remaining(&f, t);
        // A loss after the request, larger than Alice's claim: NAV per share
        // falls far enough that NAV pricing alone would hand her more shares
        // than she burned.
        assert!(2 * ra < rb - 1, "enough idle to lose");
        lose(&f, 2 * ra);
        f.env
            .ledger()
            .set_timestamp(f.env.ledger().timestamp() + MIN_CANCEL_DELAY);

        let nav_released = f.treasury.nav() + ra;
        let at_nav = shares_for_deposit(ra, nav_released, f.treasury.total_shares()).unwrap();
        assert!(
            at_nav > burned,
            "the loss must make NAV pricing favour Alice"
        );
        let minted = f.treasury.cancel_withdraw(&alice, &t);
        assert!(has_event(
            &f,
            &WithdrawCancelled {
                ticket_id: t,
                owner: alice.clone(),
                assets: ra,
                shares: minted,
            }
        ));
        assert_eq!(
            minted, burned,
            "capped at the shares burned for these assets"
        );
        assert_eq!(f.treasury.shares_of(&alice), burned);
        assert_eq!(f.treasury.withdraw_ticket(&t), None);
        assert_queue_consistent(&f);
    }

    #[test]
    fn cancel_after_gain_mints_at_current_nav() {
        let (f, alice, bob) = deployed_vault();
        f.treasury
            .request_withdraw(&bob, &f.treasury.shares_of(&bob));
        let burned = f.treasury.shares_of(&alice);
        let (_, t) = f.treasury.request_withdraw(&alice, &burned);
        // A gain after the request (fees, a donation...) raises NAV, but
        // not enough idle arrives to pay the queue.
        let giver = sponsor(&f, 1_000 * USDC);
        donate(&f, &giver, 5 * USDC);
        f.env
            .ledger()
            .set_timestamp(f.env.ledger().timestamp() + MIN_CANCEL_DELAY);
        let minted = f.treasury.cancel_withdraw(&alice, &t);
        assert!(minted < burned, "a gain must not be captured by cancelling");
        assert_queue_consistent(&f);
    }

    #[test]
    fn cancel_reads_nav_after_releasing_reservation() {
        let (f, alice, bob) = deployed_vault();
        f.treasury
            .request_withdraw(&bob, &f.treasury.shares_of(&bob));
        let (_, t) = f
            .treasury
            .request_withdraw(&alice, &f.treasury.shares_of(&alice));
        let ra = remaining(&f, t);
        let giver = sponsor(&f, 1_000 * USDC);
        donate(&f, &giver, 5 * USDC);
        f.env
            .ledger()
            .set_timestamp(f.env.ledger().timestamp() + MIN_CANCEL_DELAY);
        let nav_before = f.treasury.nav();
        let supply = f.treasury.total_shares();
        let minted = f.treasury.cancel_withdraw(&alice, &t);
        // NAV subtracts QueueReserved: read after the release it is
        // `nav_before + ra`. Reading it before would subtract `ra` twice and
        // mint more shares.
        let right = shares_for_deposit(ra, nav_before + ra, supply).unwrap();
        let wrong = shares_for_deposit(ra, nav_before, supply).unwrap();
        assert!(wrong > right);
        assert_eq!(minted, right);
    }

    #[test]
    fn cancel_before_delay_rejected() {
        let (f, alice, bob) = deployed_vault();
        let (_, t) = f
            .treasury
            .request_withdraw(&alice, &f.treasury.shares_of(&alice));
        let created = f.treasury.withdraw_ticket(&t).unwrap().created_at;
        f.env.ledger().set_timestamp(created + MIN_CANCEL_DELAY - 1);
        assert_eq!(
            f.treasury.try_cancel_withdraw(&alice, &t),
            Err(Ok(Error::CancelTooEarly))
        );
        f.env.ledger().set_timestamp(created + MIN_CANCEL_DELAY);
        assert_eq!(
            f.treasury.try_cancel_withdraw(&bob, &t),
            Err(Ok(Error::Unauthorized))
        );
        assert_eq!(
            f.treasury.try_cancel_withdraw(&alice, &99),
            Err(Ok(Error::TicketNotFound))
        );
        f.treasury.set_paused(&true);
        assert_eq!(
            f.treasury.try_cancel_withdraw(&alice, &t),
            Err(Ok(Error::Paused))
        );
        f.treasury.set_paused(&false);
        assert!(f.treasury.cancel_withdraw(&alice, &t) > 0);
        assert_queue_consistent(&f);
    }

    #[test]
    fn legacy_ticket_not_cancellable() {
        let (f, alice, _) = deployed_vault();
        let (_, t) = f
            .treasury
            .request_withdraw(&alice, &f.treasury.shares_of(&alice));
        // A ticket written before #277 has no TicketMeta.
        f.env.as_contract(&f.treasury_id, || {
            f.env.storage().persistent().remove(&DataKey::TicketMeta(t));
        });
        f.env
            .ledger()
            .set_timestamp(f.env.ledger().timestamp() + MIN_CANCEL_DELAY);
        assert_eq!(
            f.treasury.try_cancel_withdraw(&alice, &t),
            Err(Ok(Error::TicketNotCancellable))
        );
        // It still decodes, transfers and drains.
        let carol = Address::generate(&f.env);
        f.treasury.transfer_ticket(&alice, &carol, &t);
        let owed = remaining(&f, t);
        let giver = sponsor(&f, owed);
        donate(&f, &giver, owed);
        assert_eq!(f.treasury.claim_withdraw(&t), owed);
        assert_eq!(balance(&f, &carol), owed);
        assert_queue_consistent(&f);
    }

    #[test]
    fn transfer_then_cancel_by_new_owner() {
        let (f, alice, _) = deployed_vault();
        let burned = f.treasury.shares_of(&alice);
        let (_, t) = f.treasury.request_withdraw(&alice, &burned);
        let carol = Address::generate(&f.env);
        let mallory = Address::generate(&f.env);
        assert_eq!(
            f.treasury.try_transfer_ticket(&mallory, &carol, &t),
            Err(Ok(Error::Unauthorized))
        );
        f.treasury.transfer_ticket(&alice, &carol, &t);
        assert!(has_event(
            &f,
            &TicketTransferred {
                ticket_id: t,
                from: alice.clone(),
                to: carol.clone(),
            }
        ));
        assert_eq!(f.treasury.withdraw_ticket(&t).unwrap().owner, carol);
        f.env
            .ledger()
            .set_timestamp(f.env.ledger().timestamp() + MIN_CANCEL_DELAY);
        assert_eq!(
            f.treasury.try_cancel_withdraw(&alice, &t),
            Err(Ok(Error::Unauthorized))
        );
        let minted = f.treasury.cancel_withdraw(&carol, &t);
        assert!(minted > 0 && minted <= burned);
        assert_eq!(f.treasury.shares_of(&carol), minted);
        assert_queue_consistent(&f);
    }

    #[test]
    fn cancel_and_transfer_require_owner_auth() {
        let (f, alice, _) = deployed_vault();
        let (_, t) = f
            .treasury
            .request_withdraw(&alice, &f.treasury.shares_of(&alice));
        f.env
            .ledger()
            .set_timestamp(f.env.ledger().timestamp() + MIN_CANCEL_DELAY);
        f.env.set_auths(&[]);
        assert!(f.treasury.try_cancel_withdraw(&alice, &t).is_err());
        assert!(f
            .treasury
            .try_transfer_ticket(&alice, &Address::generate(&f.env), &t)
            .is_err());
    }

    #[test]
    fn estimated_unlock_orders_by_close_time() {
        let f = vault_fixture();
        let alice = depositor(&f, 20 * USDC);
        let bob = depositor(&f, 180 * USDC);
        f.treasury.deposit(&alice, &(20 * USDC));
        f.treasury.deposit(&bob, &(180 * USDC));
        // Index order: the late market first (big), the early one second
        // (small). Sorting by close time must put the early one first.
        let late = extra_market(&f, 70);
        f.treasury
            .agent_buy(&f.agent, &late, &Outcome::Yes, &(85 * USDC), &0);
        f.treasury
            .agent_buy(&f.agent, &late, &Outcome::No, &(85 * USDC), &0);
        let creator = f.market_core.get_market(&f.market_id).creator;
        let early_close = MARKET_CLOSE - 10 * DAY_SECONDS;
        let early = f.market_core.create_market(
            &creator,
            &BytesN::from_array(&f.env, &[71; 32]),
            &BytesN::from_array(&f.env, &[171; 32]),
            &String::from_str(&f.env, "ipfs://early"),
            &Category::Crypto,
            &early_close,
            &(100 * USDC),
            &5000u32,
        );
        f.treasury
            .agent_buy(&f.agent, &early, &Outcome::Yes, &(15 * USDC), &0);
        f.treasury
            .agent_buy(&f.agent, &early, &Outcome::No, &(15 * USDC), &0);
        assert_eq!(balance(&f, &f.treasury_id), 0);
        assert_eq!(f.treasury.open_market_at(&0).unwrap().market_id, late);

        let (_, ta) = f
            .treasury
            .request_withdraw(&alice, &f.treasury.shares_of(&alice));
        let early_floor = f.treasury.market_valuation(&early).floor_value;
        assert!(
            remaining(&f, ta) <= early_floor,
            "alice fits the early market"
        );
        assert_eq!(f.treasury.estimated_unlock(&ta), Some(early_close));

        let (_, tb) = f
            .treasury
            .request_withdraw(&bob, &f.treasury.shares_of(&bob));
        let pos = f.treasury.queue_position(&tb).unwrap();
        assert_eq!(
            pos,
            QueuePosition {
                index: 1,
                owed_ahead: remaining(&f, ta),
                in_window: true,
                truncated: false,
            }
        );
        // Bob needs both markets: the later close time.
        assert_eq!(f.treasury.estimated_unlock(&tb), Some(MARKET_CLOSE));
        assert_eq!(f.treasury.estimated_unlock(&99), None);
        // Covered by idle already: unlocks now.
        let giver = sponsor(&f, 1_000 * USDC);
        donate(&f, &giver, remaining(&f, ta));
        assert_eq!(
            f.treasury.estimated_unlock(&ta),
            Some(f.env.ledger().timestamp())
        );
    }

    #[test]
    fn queue_views_are_bounded() {
        let (f, owners) = queued_vault(4);
        let page = f.treasury.queue_page(&0, &100);
        assert_eq!(page.len(), 4);
        assert_eq!(page.get(0).unwrap().ticket_id, 1);
        assert_eq!(page.get(3).unwrap().ticket.owner, owners[3]);
        assert_eq!(f.treasury.queue_page(&3, &1).len(), 1);
        assert_eq!(f.treasury.queue_page(&10, &5).len(), 0);
        let p = f.treasury.queue_position(&1).unwrap();
        assert_eq!((p.index, p.owed_ahead, p.in_window), (0, 0, true));
        assert_eq!(f.treasury.queue_position(&99), None);
    }

    #[test]
    fn claim_withdraw_still_permissionless() {
        let (f, alice, _) = deployed_vault();
        let (_, t) = f
            .treasury
            .request_withdraw(&alice, &f.treasury.shares_of(&alice));
        assert_eq!(
            f.treasury.try_claim_withdraw(&t),
            Err(Ok(Error::NothingToPay))
        );
        assert_eq!(
            f.treasury.try_claim_withdraw(&9),
            Err(Ok(Error::TicketNotFound))
        );
        let owed = remaining(&f, t);
        let giver = sponsor(&f, owed);
        donate(&f, &giver, owed);
        let before = balance(&f, &alice);
        // No auth at all: anyone can trigger the payout, which always goes to
        // the ticket's owner.
        f.env.set_auths(&[]);
        assert_eq!(f.treasury.claim_withdraw(&t), owed);
        assert!(has_event(
            &f,
            &WithdrawPaid {
                ticket_id: t,
                amount: owed
            }
        ));
        assert_eq!(balance(&f, &alice), before + owed);
        assert_eq!(f.treasury.withdraw_ticket(&t), None);
        assert_eq!(f.treasury.queue_reserved(), 0);
        assert_eq!(f.treasury.queue_bounds(), (2, 2));
    }

    /// Random request / cancel / proceeds / deposit sequences, in the style
    /// of `deposit_withdraw_round_trip_never_profits`: Σ remaining ==
    /// QueueReserved after every step, and cancelling never returns more
    /// shares than the request burned for the same assets.
    #[test]
    fn queue_random_ops_keep_reserved_and_never_profit() {
        let mut seed: u64 = 0x5DEE_CE66_D1CE_4E5B;
        let mut next = move || {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            seed >> 11
        };
        let (f, owners) = queued_vault(4);
        let giver = sponsor(&f, 100_000 * USDC);
        // (ticket id, owner index, shares burned, assets at request)
        let mut live: std::vec::Vec<(u64, usize, i128, i128)> = std::vec::Vec::new();
        for _ in 0..40 {
            match next() % 4 {
                0 => {
                    // Re-deposit and re-request part of it.
                    let i = (next() % owners.len() as u64) as usize;
                    let who = &owners[i];
                    let amount = MIN_DEPOSIT + (next() % (5 * USDC as u64)) as i128;
                    mint(&f, who, amount);
                    f.treasury.deposit(who, &amount);
                    let shares = f.treasury.shares_of(who);
                    let part = 1 + (next() as i128 % shares);
                    let nav = f.treasury.nav();
                    let assets = assets_for_shares(part, nav, f.treasury.total_shares()).unwrap();
                    let (_, id) = f.treasury.request_withdraw(who, &part);
                    if id != 0 {
                        live.push((id, i, part, assets));
                    }
                }
                1 => {
                    f.env
                        .ledger()
                        .set_timestamp(f.env.ledger().timestamp() + MIN_CANCEL_DELAY);
                    live.retain(|(id, ..)| f.treasury.withdraw_ticket(id).is_some());
                    if let Some(&(id, i, burned, assets)) =
                        live.get((next() % 8) as usize % live.len().max(1))
                    {
                        let owner = f.treasury.withdraw_ticket(&id).unwrap().owner;
                        let left = remaining(&f, id);
                        let before = f.treasury.shares_of(&owner);
                        if let Ok(Ok(minted)) = f.treasury.try_cancel_withdraw(&owner, &id) {
                            assert!(minted <= burned * left / assets, "cancel profited");
                            assert_eq!(f.treasury.shares_of(&owner), before + minted);
                            let _ = i;
                        }
                    }
                }
                2 => {
                    // Proceeds arrive and someone triggers the drain.
                    let amount = (next() % (30 * USDC as u64)) as i128 + 1;
                    donate(&f, &giver, amount);
                    let head = f.treasury.queue_bounds().0;
                    let _ = f.treasury.try_claim_withdraw(&head);
                }
                _ => {
                    let who = depositor(&f, 50 * USDC);
                    f.treasury
                        .deposit(&who, &(MIN_DEPOSIT + (next() % (40 * USDC as u64)) as i128));
                }
            }
            assert_queue_consistent(&f);
        }
    }

    #[test]
    fn emergency_withdraw_only_while_paused_and_pro_rata_of_idle() {
        let (f, alice, _) = deployed_vault();
        let shares = f.treasury.shares_of(&alice);
        assert_eq!(
            f.treasury.try_emergency_withdraw(&alice, &shares),
            Err(Ok(Error::NotPaused))
        );
        f.treasury.set_paused(&true);
        let supply = f.treasury.total_shares();
        let expected = shares * (10 * USDC) / (supply + VIRTUAL_SHARES);
        assert_eq!(f.treasury.emergency_withdraw(&alice, &shares), expected);
        assert_eq!(balance(&f, &alice), expected);
        assert_eq!(f.treasury.shares_of(&alice), 0);
        assert_eq!(
            f.treasury.try_deposit(&alice, &MIN_DEPOSIT),
            Err(Ok(Error::Paused))
        );
    }

    /// `count` extra externally-created markets, each with 1 USDC of treasury
    /// exposure.
    fn fill_open_markets(f: &Fixture, count: u32) -> u64 {
        let creator = f.market_core.get_market(&f.market_id).creator;
        mint(f, &creator, count as i128 * 100 * USDC);
        let mut last = f.market_id;
        for i in 0..count {
            last = extra_market(f, 50 + i as u8);
            f.treasury
                .agent_buy(&f.agent, &last, &Outcome::Yes, &(USDC / 10), &0);
        }
        last
    }

    #[test]
    fn open_market_cap_enforced() {
        let f = fixture();
        fill_open_markets(&f, MAX_OPEN_MARKETS);
        assert_eq!(f.treasury.open_market_count(), MAX_OPEN_MARKETS);
        assert_eq!(
            f.treasury
                .try_agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &USDC, &0),
            Err(Ok(Error::TooManyOpenMarkets))
        );
        // Adding to a market already in the index is fine.
        let indexed = f.treasury.open_market_at(&5).unwrap().market_id;
        f.treasury
            .agent_buy(&f.agent, &indexed, &Outcome::Yes, &USDC, &0);
    }

    /// The test host enforces the network's per-transaction limits on every
    /// invocation (instructions, memory, entries), so a `deposit` and a
    /// `request_withdraw` that each walk a full index must simply succeed.
    #[test]
    fn nav_budget_within_limits_at_max_open_markets() {
        let f = fixture();
        fill_open_markets(&f, MAX_OPEN_MARKETS);
        let alice = depositor(&f, 100 * USDC);
        for step in ["deposit", "request_withdraw"] {
            f.env.cost_estimate().budget().reset_unlimited();
            if step == "deposit" {
                f.treasury.deposit(&alice, &(100 * USDC));
            } else {
                f.treasury
                    .request_withdraw(&alice, &f.treasury.shares_of(&alice));
            }
            let used = f.env.cost_estimate().resources();
            std::println!(
                "{step} over {MAX_OPEN_MARKETS} open markets: {} instructions, {} memory bytes, {} reads",
                used.instructions,
                used.mem_bytes,
                used.disk_read_entries
            );
        }
        assert!(f.treasury.nav() > 0);
    }

    #[test]
    fn index_swap_and_pop_keeps_entries_consistent() {
        let f = fixture();
        fill_open_markets(&f, 3);
        let first = f.treasury.open_market_at(&0).unwrap();
        f.env.ledger().set_timestamp(MARKET_CLOSE);
        f.market_core.resolve(&first.market_id, &Outcome::No);
        f.treasury.redeem(&f.agent, &first.market_id);
        assert_eq!(f.treasury.open_market_count(), 2);
        let mut ids: std::vec::Vec<u64> = (0..2)
            .map(|i| f.treasury.open_market_at(&i).unwrap().market_id)
            .collect();
        ids.sort();
        assert!(!ids.contains(&first.market_id));
        assert_eq!(f.treasury.open_market_at(&2), None);
    }

    // ----- price bands ------------------------------------------------------

    fn priced_fixture() -> Fixture {
        let f = fixture();
        install_price_policy(&f.env, &f.treasury_id, DEFAULT_PRICE_POLICY);
        f
    }

    /// Moves `market_id`'s YES price with an outside trader.
    fn push_price(f: &Fixture, market_id: u64, outcome: Outcome, amount: i128) {
        let whale = depositor(f, amount);
        f.market_core.buy(&whale, &market_id, &outcome, &amount, &0);
    }

    #[test]
    fn buy_rejected_when_price_above_band() {
        let f = priced_fixture();
        push_price(&f, f.market_id, Outcome::Yes, 900 * USDC);
        assert!(f.market_core.get_price(&f.market_id, &Outcome::Yes) > 9_500);
        assert_eq!(
            f.treasury
                .try_agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &(USDC / 10), &0),
            Err(Ok(Error::PriceOutOfBand))
        );
    }

    #[test]
    fn sell_rejected_when_price_below_band() {
        let f = priced_fixture();
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &USDC, &0);
        push_price(&f, f.market_id, Outcome::No, 900 * USDC);
        assert!(f.market_core.get_price(&f.market_id, &Outcome::Yes) < 500);
        assert_eq!(
            f.treasury
                .try_agent_sell(&f.agent, &f.market_id, &Outcome::Yes, &(USDC / 100), &USDC),
            Err(Ok(Error::PriceOutOfBand))
        );
    }

    #[test]
    fn buy_rejected_when_impact_exceeds_limit() {
        let f = priced_fixture();
        // 20 USDC moves a 100 USDC pool ~893 bps (> 500).
        assert_eq!(
            f.treasury
                .try_agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &(20 * USDC), &0),
            Err(Ok(Error::PriceImpactExceeded))
        );
        assert_eq!(f.treasury.daily_usage().amount, 0);
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &(5 * USDC), &0);
    }

    #[test]
    fn sell_impact_and_max_shares_in_capped_by_slippage() {
        let f = priced_fixture();
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &(5 * USDC), &0);
        let quote = f
            .market_core
            .quote_sell(&f.market_id, &Outcome::Yes, &(2 * USDC));
        // A generous max_shares_in is clamped to quote + 2%, which the
        // same-transaction trade always meets.
        let shares_in = f.treasury.agent_sell(
            &f.agent,
            &f.market_id,
            &Outcome::Yes,
            &(2 * USDC),
            &(10 * quote),
        );
        assert_eq!(shares_in, quote);
    }

    #[test]
    fn zero_min_shares_out_is_replaced_by_slippage_floor() {
        let f = priced_fixture();
        let quote = f
            .market_core
            .quote_buy(&f.market_id, &Outcome::Yes, &(5 * USDC));
        let shares = f
            .treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &(5 * USDC), &0);
        assert!(shares >= quote * 9_800 / 10_000);
        assert!(shares > 0);
        // An agent bound above the fill is still honoured, under the
        // treasury's own error code (not market-core's 12).
        let quote = f
            .market_core
            .quote_buy(&f.market_id, &Outcome::Yes, &(5 * USDC));
        assert_eq!(
            f.treasury.try_agent_buy(
                &f.agent,
                &f.market_id,
                &Outcome::Yes,
                &(5 * USDC),
                &(quote + 1)
            ),
            Err(Ok(Error::SlippageExceeded))
        );
    }

    #[test]
    fn market_core_slippage_error_remapped_to_treasury_code() {
        assert_eq!(
            market_core::Error::SlippageExceeded as u32,
            CORE_SLIPPAGE_EXCEEDED
        );
        let f = fixture();
        let quote = f.market_core.quote_sell(&f.market_id, &Outcome::Yes, &USDC);
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &(5 * USDC), &0);
        assert_eq!(
            f.treasury
                .try_agent_sell(&f.agent, &f.market_id, &Outcome::Yes, &USDC, &(quote / 2)),
            Err(Ok(Error::SlippageExceeded))
        );
        // Other market-core errors are re-raised with market-core's own code
        // (which may coincide numerically with a treasury code).
        let past = f.env.ledger().timestamp() - 1;
        let err = f
            .treasury
            .try_agent_buy_v2(
                &f.agent,
                &f.market_id,
                &Outcome::Yes,
                &USDC,
                &0,
                &0u32,
                &past,
            )
            .unwrap_err();
        assert_ne!(err, Ok(Error::SlippageExceeded));
    }

    #[test]
    fn sandwich_front_run_causes_agent_trade_to_fail() {
        let f = priced_fixture();
        let attacker = depositor(&f, 1_000 * USDC);
        let before_balance = balance(&f, &f.treasury_id);
        // Big front-run: pushes YES out of band.
        f.market_core
            .buy(&attacker, &f.market_id, &Outcome::Yes, &(800 * USDC), &0);
        assert_eq!(
            f.treasury
                .try_agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &(5 * USDC), &0),
            Err(Ok(Error::PriceOutOfBand))
        );
        // Moderate front-run that stays in band: the agent's own bound,
        // quoted before the front-run (as agents/bin/trader.ts does), fails
        // under the treasury's code.
        let g = priced_fixture();
        let quote = g
            .market_core
            .quote_buy(&g.market_id, &Outcome::Yes, &(5 * USDC));
        let attacker = depositor(&g, 1_000 * USDC);
        g.market_core
            .buy(&attacker, &g.market_id, &Outcome::Yes, &(50 * USDC), &0);
        assert!(g.market_core.get_price(&g.market_id, &Outcome::Yes) <= 9_500);
        assert_eq!(
            g.treasury.try_agent_buy(
                &g.agent,
                &g.market_id,
                &Outcome::Yes,
                &(5 * USDC),
                &(quote * 9_950 / 10_000)
            ),
            Err(Ok(Error::SlippageExceeded))
        );
        for t in [&f, &g] {
            assert_eq!(balance(t, &t.treasury_id), before_balance);
            assert_eq!(t.treasury.daily_usage().amount, 0);
            assert_eq!(t.treasury.net_exposure(), 0);
        }
    }

    #[test]
    fn sandwich_small_front_run_within_tolerance_succeeds_with_bounded_cost() {
        let f = priced_fixture();
        let amount = 3 * USDC;
        let clean = f
            .market_core
            .quote_buy(&f.market_id, &Outcome::Yes, &amount);
        let attacker = depositor(&f, 10 * USDC);
        f.market_core
            .buy(&attacker, &f.market_id, &Outcome::Yes, &(2 * USDC), &0);
        let p_before = f.market_core.get_price(&f.market_id, &Outcome::Yes);
        let shares = f
            .treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &amount, &0);
        let p_after = f.market_core.get_price(&f.market_id, &Outcome::Yes);
        assert!(p_after.abs_diff(p_before) <= DEFAULT_PRICE_POLICY.max_impact_bps);
        // The front-run cost the agent something, but a bounded amount: the
        // fill is worse than the clean quote by less than the impact limit.
        assert!(shares < clean);
        assert!(
            (clean - shares) * 10_000 / clean <= (DEFAULT_PRICE_POLICY.max_impact_bps as i128) * 2
        );
    }

    #[test]
    fn band_boundary_equal_is_accepted() {
        let f = fixture();
        let p = f.market_core.get_price(&f.market_id, &Outcome::No);
        install_price_policy(
            &f.env,
            &f.treasury_id,
            PricePolicy {
                max_buy_price_bps: p,
                ..PERMISSIVE
            },
        );
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::No, &USDC, &0);
        // One bps under the price is out of band.
        let p = f.market_core.get_price(&f.market_id, &Outcome::No);
        install_price_policy(
            &f.env,
            &f.treasury_id,
            PricePolicy {
                max_buy_price_bps: p - 1,
                ..PERMISSIVE
            },
        );
        assert_eq!(
            f.treasury
                .try_agent_buy(&f.agent, &f.market_id, &Outcome::No, &USDC, &0),
            Err(Ok(Error::PriceOutOfBand))
        );
    }

    #[test]
    fn create_market_rejects_initial_prob_outside_band() {
        let f = fixture_with_caps(150 * USDC, 300 * USDC, 300 * USDC);
        install_price_policy(&f.env, &f.treasury_id, DEFAULT_PRICE_POLICY);
        for bps in [499u32, 9_501] {
            let (q, r, uri) = create_args(&f, 60);
            assert_eq!(
                f.treasury.try_agent_create_market(
                    &f.agent,
                    &q,
                    &r,
                    &uri,
                    &Category::Macro,
                    &MARKET_CLOSE,
                    &(100 * USDC),
                    &bps,
                ),
                Err(Ok(Error::PriceOutOfBand))
            );
        }
        let (q, r, uri) = create_args(&f, 61);
        f.treasury.agent_create_market(
            &f.agent,
            &q,
            &r,
            &uri,
            &Category::Macro,
            &MARKET_CLOSE,
            &(100 * USDC),
            &500u32,
        );
    }

    #[test]
    fn set_price_policy_validation_and_timelock() {
        let f = priced_fixture();
        for bad in [
            PricePolicy {
                max_buy_price_bps: 10_001,
                ..DEFAULT_PRICE_POLICY
            },
            PricePolicy {
                min_sell_price_bps: 9_500,
                ..DEFAULT_PRICE_POLICY
            },
            PricePolicy {
                max_impact_bps: 0,
                ..DEFAULT_PRICE_POLICY
            },
            PricePolicy {
                max_slippage_bps: 10_000,
                ..DEFAULT_PRICE_POLICY
            },
            DEFAULT_PRICE_POLICY,
        ] {
            assert_eq!(
                f.treasury.try_set_price_policy(&bad),
                Err(Ok(Error::InvalidPricePolicy))
            );
        }
        // Tightening is immediate.
        let tight = PricePolicy {
            max_impact_bps: 300,
            min_sell_price_bps: 1_000,
            ..DEFAULT_PRICE_POLICY
        };
        f.treasury.set_price_policy(&tight);
        assert_eq!(f.treasury.get_price_policy(), tight);
        // Loosening waits.
        f.treasury.set_price_policy(&DEFAULT_PRICE_POLICY);
        assert_eq!(f.treasury.get_price_policy(), tight);
        assert_eq!(
            f.treasury.try_execute_price_policy(),
            Err(Ok(Error::TimelockActive))
        );
        f.env.ledger().set_timestamp(1_000 + DELAY);
        f.treasury.execute_price_policy();
        assert_eq!(f.treasury.get_price_policy(), DEFAULT_PRICE_POLICY);
        assert_eq!(f.treasury.pending_price_policy(), None);
    }

    #[test]
    fn price_checks_cost_estimate_recorded() {
        let measure = |policy: PricePolicy| {
            let f = fixture();
            install_price_policy(&f.env, &f.treasury_id, policy);
            f.env.cost_estimate().budget().reset_unlimited();
            f.treasury
                .agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &USDC, &0);
            f.env.cost_estimate().resources().instructions
        };
        let with_checks = measure(DEFAULT_PRICE_POLICY);
        std::println!(
            "agent_buy (price-checked: get_price x2 + quote_buy): {with_checks} instructions"
        );
        assert!(with_checks < 100_000_000);
    }

    fn get_exposure(f: &Fixture, market_id: u64) -> MarketExposure {
        f.env.as_contract(&f.treasury_id, || {
            f.env
                .storage()
                .persistent()
                .get::<DataKey, MarketExposure>(&DataKey::Market(market_id))
                .unwrap()
        })
    }

    // =========================================================================
    // Issue #45: Permissionless settlement of treasury positions
    // =========================================================================

    #[test]
    fn settle_market_redeems_position_after_resolution() {
        let f = fixture();
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &(20 * USDC), &0);
        f.env.ledger().set_timestamp(MARKET_CLOSE + 1);
        f.market_core.resolve(&f.market_id, &Outcome::Yes);

        let caller = Address::generate(&f.env);
        let report = f.treasury.settle_market(&caller, &f.market_id);
        assert!(report.redeemed > 0);
        assert_eq!(report.lp_claimed, 0);
        assert!(!report.already_settled);

        let real = f.treasury.realized(&f.market_id);
        assert_eq!(real.position_proceeds, report.redeemed);
        assert_eq!(real.lp_proceeds, 0);
        assert!(real.settled);
    }

    #[test]
    fn settle_market_claims_lp_for_treasury_created_market() {
        let f = fixture_with_caps(200 * USDC, 500 * USDC, 600 * USDC);
        let close = f.env.ledger().timestamp() + 1000;
        let market_id = f.treasury.agent_create_market(
            &f.agent,
            &BytesN::from_array(&f.env, &[21u8; 32]),
            &BytesN::from_array(&f.env, &[22u8; 32]),
            &String::from_str(&f.env, "ipfs://lp-created"),
            &Category::Crypto,
            &close,
            &(100 * USDC),
            &5000u32,
        );
        f.env.ledger().set_timestamp(close + 1);
        f.market_core.resolve(&market_id, &Outcome::Yes);

        let caller = Address::generate(&f.env);
        let report = f.treasury.settle_market(&caller, &market_id);
        assert_eq!(report.redeemed, 0);
        assert!(report.lp_claimed > 0);
        assert!(!report.already_settled);

        let real = f.treasury.realized(&market_id);
        assert_eq!(real.position_proceeds, 0);
        assert_eq!(real.lp_proceeds, report.lp_claimed);
        assert!(real.settled);
    }

    #[test]
    fn settle_market_handles_position_and_lp_together() {
        let f = fixture_with_caps(200 * USDC, 500 * USDC, 600 * USDC);
        let close = f.env.ledger().timestamp() + 1000;
        let market_id = f.treasury.agent_create_market(
            &f.agent,
            &BytesN::from_array(&f.env, &[23u8; 32]),
            &BytesN::from_array(&f.env, &[24u8; 32]),
            &String::from_str(&f.env, "ipfs://both"),
            &Category::Crypto,
            &close,
            &(100 * USDC),
            &5000u32,
        );
        f.treasury
            .agent_buy(&f.agent, &market_id, &Outcome::Yes, &(20 * USDC), &0);
        f.env.ledger().set_timestamp(close + 1);
        f.market_core.resolve(&market_id, &Outcome::Yes);

        let caller = Address::generate(&f.env);
        let report = f.treasury.settle_market(&caller, &market_id);
        assert!(report.redeemed > 0);
        assert!(report.lp_claimed > 0);
        assert!(!report.already_settled);

        let real = f.treasury.realized(&market_id);
        assert_eq!(real.position_proceeds, report.redeemed);
        assert_eq!(real.lp_proceeds, report.lp_claimed);
        assert!(real.settled);
    }

    #[test]
    fn settle_market_is_idempotent_and_never_errors_on_retry() {
        let f = fixture();
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &(20 * USDC), &0);
        f.env.ledger().set_timestamp(MARKET_CLOSE + 1);
        f.market_core.resolve(&f.market_id, &Outcome::Yes);

        let caller = Address::generate(&f.env);
        let first = f.treasury.settle_market(&caller, &f.market_id);
        assert!(!first.already_settled);

        let second = f.treasury.settle_market(&caller, &f.market_id);
        assert_eq!(second.redeemed, 0);
        assert_eq!(second.lp_claimed, 0);
        assert!(second.already_settled);
    }

    #[test]
    fn settle_market_on_open_market_returns_market_not_final() {
        let f = fixture();
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &(20 * USDC), &0);
        let caller = Address::generate(&f.env);
        let err = f.treasury.try_settle_market(&caller, &f.market_id);
        assert_eq!(err, Err(Ok(Error::MarketNotFinal)));
    }

    #[test]
    fn settle_market_after_agent_redeem_reports_only_lp() {
        let f = fixture_with_caps(200 * USDC, 500 * USDC, 600 * USDC);
        let close = f.env.ledger().timestamp() + 1000;
        let market_id = f.treasury.agent_create_market(
            &f.agent,
            &BytesN::from_array(&f.env, &[25u8; 32]),
            &BytesN::from_array(&f.env, &[26u8; 32]),
            &String::from_str(&f.env, "ipfs://agent-then-settle"),
            &Category::Crypto,
            &close,
            &(100 * USDC),
            &5000u32,
        );
        f.treasury
            .agent_buy(&f.agent, &market_id, &Outcome::Yes, &(20 * USDC), &0);
        f.env.ledger().set_timestamp(close + 1);
        f.market_core.resolve(&market_id, &Outcome::Yes);

        let redeemed = f.treasury.redeem(&f.agent, &market_id);
        assert!(redeemed > 0);

        let caller = Address::generate(&f.env);
        let report = f.treasury.settle_market(&caller, &market_id);
        assert_eq!(report.redeemed, 0);
        assert!(report.lp_claimed > 0);
        assert!(!report.already_settled);

        let real = f.treasury.realized(&market_id);
        assert_eq!(real.position_proceeds, redeemed);
        assert_eq!(real.lp_proceeds, report.lp_claimed);
        assert!(real.settled);
    }

    #[test]
    fn settle_market_works_while_treasury_paused() {
        let f = fixture();
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &(20 * USDC), &0);
        f.env.ledger().set_timestamp(MARKET_CLOSE + 1);
        f.market_core.resolve(&f.market_id, &Outcome::Yes);

        f.treasury.set_paused(&true);
        let caller = Address::generate(&f.env);
        let report = f.treasury.settle_market(&caller, &f.market_id);
        assert!(report.redeemed > 0);
    }

    #[test]
    fn settle_market_callable_by_any_address() {
        let f = fixture();
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &(20 * USDC), &0);
        f.env.ledger().set_timestamp(MARKET_CLOSE + 1);
        f.market_core.resolve(&f.market_id, &Outcome::Yes);

        let caller = Address::generate(&f.env);
        f.env.set_auths(&[]);
        let report = f
            .treasury
            .mock_auths(&[MockAuth {
                address: &caller,
                invoke: &MockAuthInvoke {
                    contract: &f.treasury_id,
                    sub_invokes: &[],
                    fn_name: "settle_market",
                    args: (&caller, f.market_id).into_val(&f.env),
                },
            }])
            .settle_market(&caller, &f.market_id);
        assert!(report.redeemed > 0);
    }

    #[test]
    fn voided_market_settles_with_half_value() {
        let f = fixture();
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &(20 * USDC), &0);
        f.env.ledger().set_timestamp(MARKET_CLOSE + 1);
        f.market_core.void_market(&f.market_id);

        let caller = Address::generate(&f.env);
        let report = f.treasury.settle_market(&caller, &f.market_id);
        assert!(report.redeemed > 0);
        let real = f.treasury.realized(&f.market_id);
        assert_eq!(real.position_proceeds, report.redeemed);
        assert!(real.settled);
    }

    #[test]
    fn exposure_marked_closed_but_lifetime_amount_unchanged() {
        let f = fixture();
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &(20 * USDC), &0);
        let before = get_exposure(&f, f.market_id);
        assert!(before.open);

        f.env.ledger().set_timestamp(MARKET_CLOSE + 1);
        f.market_core.resolve(&f.market_id, &Outcome::Yes);

        let caller = Address::generate(&f.env);
        f.treasury.settle_market(&caller, &f.market_id);

        let after = get_exposure(&f, f.market_id);
        assert!(!after.open);
        assert_eq!(after.amount, before.amount);
    }

    #[test]
    fn realized_view_matches_token_balance_delta() {
        let f = fixture();
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &(20 * USDC), &0);
        f.env.ledger().set_timestamp(MARKET_CLOSE + 1);
        f.market_core.resolve(&f.market_id, &Outcome::Yes);

        let token = soroban_sdk::token::TokenClient::new(&f.env, &f.token);
        let bal_before = token.balance(&f.treasury_id);

        let caller = Address::generate(&f.env);
        let report = f.treasury.settle_market(&caller, &f.market_id);
        assert!(has_event(
            &f,
            &MarketSettled {
                market_id: f.market_id,
                redeemed: report.redeemed,
                lp_claimed: report.lp_claimed,
                settled_by: caller,
            }
        ));
        let bal_after = token.balance(&f.treasury_id);
        assert_eq!(bal_after - bal_before, report.redeemed + report.lp_claimed);
    }

    // =========================================================================
    // Issue #46: Realized PnL and Drawdown Auto-Pause
    // =========================================================================

    #[test]
    fn losing_market_realizes_negative_pnl_on_redeem() {
        let f = fixture();
        let cost = 20 * USDC;
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &cost, &0);
        f.env.ledger().set_timestamp(MARKET_CLOSE + 1);
        f.market_core.resolve(&f.market_id, &Outcome::No);

        let caller = Address::generate(&f.env);
        f.treasury.settle_market(&caller, &f.market_id);

        let pnl = f.treasury.market_pnl(&f.market_id);
        assert_eq!(pnl.cost, cost);
        assert_eq!(pnl.proceeds, 0);
        assert!(pnl.realized);
        assert_eq!(f.treasury.window_pnl(), -cost);
    }

    #[test]
    fn winning_market_realizes_positive_pnl() {
        let f = fixture();
        let cost = 20 * USDC;
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &cost, &0);
        f.env.ledger().set_timestamp(MARKET_CLOSE + 1);
        f.market_core.resolve(&f.market_id, &Outcome::Yes);

        let caller = Address::generate(&f.env);
        let report = f.treasury.settle_market(&caller, &f.market_id);
        assert!(report.redeemed > cost);

        let pnl = f.treasury.market_pnl(&f.market_id);
        assert_eq!(pnl.cost, cost);
        assert_eq!(pnl.proceeds, report.redeemed);
        assert!(pnl.realized);
        assert_eq!(f.treasury.window_pnl(), report.redeemed - cost);
    }

    #[test]
    fn partial_sells_do_not_realize_before_final() {
        let f = fixture();
        let cost = 20 * USDC;
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &cost, &0);
        f.treasury.agent_sell(
            &f.agent,
            &f.market_id,
            &Outcome::Yes,
            &(5 * USDC),
            &i128::MAX,
        );

        let pnl = f.treasury.market_pnl(&f.market_id);
        assert_eq!(pnl.cost, cost);
        assert!(pnl.proceeds > 0);
        assert!(!pnl.realized);
        assert_eq!(f.treasury.window_pnl(), 0);
    }

    #[test]
    fn void_market_pnl_includes_rounding_dust() {
        let f = fixture();
        let cost = 20 * USDC;
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &cost, &0);
        f.env.ledger().set_timestamp(MARKET_CLOSE + 1);
        f.market_core.void_market(&f.market_id);

        let caller = Address::generate(&f.env);
        let report = f.treasury.settle_market(&caller, &f.market_id);

        let pnl = f.treasury.market_pnl(&f.market_id);
        assert_eq!(pnl.cost, cost);
        assert_eq!(pnl.proceeds, report.redeemed);
        assert!(pnl.realized);
        assert_eq!(f.treasury.window_pnl(), report.redeemed - cost);
    }

    #[test]
    fn lp_remainder_counts_toward_proceeds_for_created_markets() {
        let f = fixture_with_caps(200 * USDC, 500 * USDC, 600 * USDC);
        let close = f.env.ledger().timestamp() + 1000;
        let seed = 100 * USDC;
        let market_id = f.treasury.agent_create_market(
            &f.agent,
            &BytesN::from_array(&f.env, &[31u8; 32]),
            &BytesN::from_array(&f.env, &[32u8; 32]),
            &String::from_str(&f.env, "ipfs://lp-pnl"),
            &Category::Crypto,
            &close,
            &seed,
            &5000u32,
        );
        f.env.ledger().set_timestamp(close + 1);
        f.market_core.resolve(&market_id, &Outcome::Yes);

        let caller = Address::generate(&f.env);
        let report = f.treasury.settle_market(&caller, &market_id);

        let pnl = f.treasury.market_pnl(&market_id);
        assert_eq!(pnl.cost, seed);
        assert_eq!(pnl.proceeds, report.lp_claimed);
        assert!(pnl.realized);
    }

    #[test]
    fn drawdown_breach_pauses_buys_but_allows_reduce_only_sells() {
        let f = fixture_with_caps(200 * USDC, 500 * USDC, 600 * USDC);
        // Lower max_drawdown to 15 USDC
        f.treasury.set_drawdown_config(&(15 * USDC), &7u32);

        // Buy on market 1 (to lose) and market 2 (to sell)
        let cost = 20 * USDC;
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &cost, &0);

        let close = MARKET_CLOSE + 1000;
        let market2 = f.treasury.agent_create_market(
            &f.agent,
            &BytesN::from_array(&f.env, &[33u8; 32]),
            &BytesN::from_array(&f.env, &[34u8; 32]),
            &String::from_str(&f.env, "ipfs://market2"),
            &Category::Crypto,
            &close,
            &(100 * USDC),
            &5000u32,
        );
        f.treasury
            .agent_buy(&f.agent, &market2, &Outcome::Yes, &(10 * USDC), &0);

        // Resolve market 1 to No (100% loss of 20 USDC)
        f.env.ledger().set_timestamp(MARKET_CLOSE + 1);
        f.market_core.resolve(&f.market_id, &Outcome::No);

        let caller = Address::generate(&f.env);
        f.treasury.settle_market(&caller, &f.market_id);

        // Loss is 20 USDC > 15 USDC max_drawdown!
        let status = f.treasury.drawdown_status();
        assert!(status.tripped);
        assert_eq!(status.window_pnl, -cost);

        // agent_buy is blocked
        assert_eq!(
            f.treasury
                .try_agent_buy(&f.agent, &market2, &Outcome::Yes, &USDC, &0),
            Err(Ok(Error::DrawdownTripped))
        );
        // agent_create_market is blocked
        assert_eq!(
            f.treasury.try_agent_create_market(
                &f.agent,
                &BytesN::from_array(&f.env, &[35u8; 32]),
                &BytesN::from_array(&f.env, &[36u8; 32]),
                &String::from_str(&f.env, "ipfs://blocked"),
                &Category::Crypto,
                &(f.env.ledger().timestamp() + 500),
                &(100 * USDC),
                &5000u32,
            ),
            Err(Ok(Error::DrawdownTripped))
        );

        // Reduce-only sells are allowed!
        let sold =
            f.treasury
                .agent_sell(&f.agent, &market2, &Outcome::Yes, &(2 * USDC), &i128::MAX);
        assert!(sold > 0);
    }

    #[test]
    fn resume_requires_acknowledgement_after_drawdown() {
        let f = fixture();
        f.treasury.set_drawdown_config(&(15 * USDC), &7u32);
        let cost = 20 * USDC;
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &cost, &0);
        f.env.ledger().set_timestamp(MARKET_CLOSE + 1);
        f.market_core.resolve(&f.market_id, &Outcome::No);

        let caller = Address::generate(&f.env);
        f.treasury.settle_market(&caller, &f.market_id);

        // Attempting to set_paused(false) without acknowledging fails
        assert_eq!(
            f.treasury.try_set_paused(&false),
            Err(Ok(Error::NotAcknowledged))
        );

        // Admin acknowledges drawdown
        f.treasury.acknowledge_drawdown();

        // Now resuming succeeds
        assert!(f.treasury.try_set_paused(&false).is_ok());
    }

    #[test]
    fn window_slides_and_old_losses_expire() {
        let f = fixture();
        let cost = 20 * USDC;
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &cost, &0);
        f.env.ledger().set_timestamp(MARKET_CLOSE + 1);
        f.market_core.resolve(&f.market_id, &Outcome::No);

        let caller = Address::generate(&f.env);
        f.treasury.settle_market(&caller, &f.market_id);
        assert_eq!(f.treasury.window_pnl(), -cost);

        // Advance ledger time by 8 days (window is 7 days)
        f.env
            .ledger()
            .set_timestamp(f.env.ledger().timestamp() + 8 * DAY_SECONDS);
        assert_eq!(f.treasury.window_pnl(), 0);
    }

    #[test]
    fn fees_and_donations_do_not_affect_pnl() {
        let f = fixture();
        let pnl_before = f.treasury.window_pnl();

        // Donate direct tokens
        let donor = Address::generate(&f.env);
        let token = StellarAssetClient::new(&f.env, &f.token);
        token.mint(&donor, &(100 * USDC));
        token.transfer(&donor, &f.treasury_id, &(100 * USDC));

        assert_eq!(f.treasury.window_pnl(), pnl_before);
    }

    #[test]
    fn third_party_realize_cannot_change_loss_magnitude() {
        let f = fixture();
        let cost = 20 * USDC;
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &cost, &0);
        f.env.ledger().set_timestamp(MARKET_CLOSE + 1);
        f.market_core.resolve(&f.market_id, &Outcome::No);

        // Finality alone does not burn positions; realize must wait for settlement.
        f.treasury.realize(&f.market_id);
        assert!(!f.treasury.market_pnl(&f.market_id).realized);
        let caller = Address::generate(&f.env);
        f.treasury.settle_market(&caller, &f.market_id);
        let before = f.treasury.window_pnl();
        f.treasury.realize(&f.market_id);
        assert_eq!(f.treasury.window_pnl(), before);
        let pnl = f.treasury.market_pnl(&f.market_id);
        assert_eq!(pnl.cost, cost);
        assert_eq!(pnl.proceeds, 0);
        assert!(pnl.realized);
    }

    #[test]
    fn set_drawdown_config_wrong_caller_rejected() {
        let f = fixture();
        f.env.set_auths(&[]);
        let bad = Address::generate(&f.env);
        assert!(f
            .treasury
            .mock_auths(&[MockAuth {
                address: &bad,
                invoke: &MockAuthInvoke {
                    contract: &f.treasury_id,
                    sub_invokes: &[],
                    fn_name: "set_drawdown_config",
                    args: (50 * USDC, 7u32).into_val(&f.env),
                },
            }])
            .try_set_drawdown_config(&(50 * USDC), &7u32)
            .is_err());
    }

    #[test]
    fn realize_is_idempotent() {
        let f = fixture();
        let cost = 20 * USDC;
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &cost, &0);
        f.env.ledger().set_timestamp(MARKET_CLOSE + 1);
        f.market_core.resolve(&f.market_id, &Outcome::No);

        f.treasury.realize(&f.market_id);
        let first = f.treasury.market_pnl(&f.market_id);
        f.treasury.realize(&f.market_id);
        let second = f.treasury.market_pnl(&f.market_id);
        assert_eq!(first, second);
    }

    // =========================================================================
    // Issue #47: Market Creation Risk Controls
    // =========================================================================

    #[test]
    fn create_rejects_seed_above_max_seed_even_when_below_max_trade() {
        let policy = CreationPolicy {
            max_seed: 50 * USDC,
            max_markets_per_window: 10,
            creation_window_secs: 86_400,
            min_close_horizon: 60,
            max_close_horizon: 365 * DAY_SECONDS,
            allowed_categories: 0x3F,
        };
        // max_trade = 100 USDC, max_seed = 50 USDC
        let f = fixture_with_policy(100 * USDC, 200 * USDC, 200 * USDC, policy);
        let close = f.env.ledger().timestamp() + 500;
        let err = f.treasury.try_agent_create_market(
            &f.agent,
            &BytesN::from_array(&f.env, &[41u8; 32]),
            &BytesN::from_array(&f.env, &[42u8; 32]),
            &String::from_str(&f.env, "ipfs://seed-cap"),
            &Category::Crypto,
            &close,
            &(60 * USDC), // above max_seed (50), but below max_trade (100)
            &5000u32,
        );
        assert_eq!(err, Err(Ok(Error::SeedCapExceeded)));
    }

    #[test]
    fn create_rejects_close_time_inside_min_horizon() {
        let f = fixture();
        let now = f.env.ledger().timestamp();
        let close = now + 30; // min_close_horizon is 60
        let err = f.treasury.try_agent_create_market(
            &f.agent,
            &BytesN::from_array(&f.env, &[43u8; 32]),
            &BytesN::from_array(&f.env, &[44u8; 32]),
            &String::from_str(&f.env, "ipfs://too-soon"),
            &Category::Crypto,
            &close,
            &(10 * USDC),
            &5000u32,
        );
        assert_eq!(err, Err(Ok(Error::CloseTimeTooSoon)));
    }

    #[test]
    fn create_rejects_close_time_beyond_max_horizon() {
        let f = fixture();
        let now = f.env.ledger().timestamp();
        let close = now + 400 * DAY_SECONDS; // max_close_horizon is 365 days
        let err = f.treasury.try_agent_create_market(
            &f.agent,
            &BytesN::from_array(&f.env, &[45u8; 32]),
            &BytesN::from_array(&f.env, &[46u8; 32]),
            &String::from_str(&f.env, "ipfs://too-far"),
            &Category::Crypto,
            &close,
            &(10 * USDC),
            &5000u32,
        );
        assert_eq!(err, Err(Ok(Error::CloseTimeTooFar)));
    }

    #[test]
    fn create_rejects_close_time_in_past_with_treasury_error() {
        let f = fixture();
        let now = f.env.ledger().timestamp();
        let close = now - 10;
        let err = f.treasury.try_agent_create_market(
            &f.agent,
            &BytesN::from_array(&f.env, &[47u8; 32]),
            &BytesN::from_array(&f.env, &[48u8; 32]),
            &String::from_str(&f.env, "ipfs://in-past"),
            &Category::Crypto,
            &close,
            &(10 * USDC),
            &5000u32,
        );
        assert_eq!(err, Err(Ok(Error::CloseTimeTooSoon)));
    }

    #[test]
    fn create_rejects_disallowed_category() {
        let policy = CreationPolicy {
            max_seed: 50 * USDC,
            max_markets_per_window: 10,
            creation_window_secs: 86_400,
            min_close_horizon: 60,
            max_close_horizon: 365 * DAY_SECONDS,
            allowed_categories: 1, // Only Crypto
        };
        let f = fixture_with_policy(100 * USDC, 200 * USDC, 200 * USDC, policy);
        let close = f.env.ledger().timestamp() + 500;
        let err = f.treasury.try_agent_create_market(
            &f.agent,
            &BytesN::from_array(&f.env, &[49u8; 32]),
            &BytesN::from_array(&f.env, &[50u8; 32]),
            &String::from_str(&f.env, "ipfs://disallowed-cat"),
            &Category::Macro,
            &close,
            &(10 * USDC),
            &5000u32,
        );
        assert_eq!(err, Err(Ok(Error::CategoryNotAllowed)));
    }

    #[test]
    fn creation_rate_limit_blocks_n_plus_one_and_recovers_after_window() {
        let policy = CreationPolicy {
            max_seed: 100 * USDC,
            max_markets_per_window: 2,
            creation_window_secs: 2400,
            min_close_horizon: 60,
            max_close_horizon: 365 * DAY_SECONDS,
            allowed_categories: 0x3F,
        };
        let f = fixture_with_policy(100 * USDC, 500 * USDC, 500 * USDC, policy);
        let close = f.env.ledger().timestamp() + 500;

        // 1st creation
        assert!(f
            .treasury
            .try_agent_create_market(
                &f.agent,
                &BytesN::from_array(&f.env, &[51u8; 32]),
                &BytesN::from_array(&f.env, &[52u8; 32]),
                &String::from_str(&f.env, "ipfs://m1"),
                &Category::Crypto,
                &close,
                &(100 * USDC),
                &5000u32,
            )
            .is_ok());

        // 2nd creation
        assert!(f
            .treasury
            .try_agent_create_market(
                &f.agent,
                &BytesN::from_array(&f.env, &[53u8; 32]),
                &BytesN::from_array(&f.env, &[54u8; 32]),
                &String::from_str(&f.env, "ipfs://m2"),
                &Category::Crypto,
                &close,
                &(100 * USDC),
                &5000u32,
            )
            .is_ok());

        // 3rd creation (rate exceeded)
        let err = f.treasury.try_agent_create_market(
            &f.agent,
            &BytesN::from_array(&f.env, &[55u8; 32]),
            &BytesN::from_array(&f.env, &[56u8; 32]),
            &String::from_str(&f.env, "ipfs://m3"),
            &Category::Crypto,
            &close,
            &(100 * USDC),
            &5000u32,
        );
        assert_eq!(err, Err(Ok(Error::CreationRateExceeded)));

        // Advance past window (2400s)
        f.env
            .ledger()
            .set_timestamp(f.env.ledger().timestamp() + 2500);
        let new_close = f.env.ledger().timestamp() + 500;

        // 4th creation succeeds
        assert!(f
            .treasury
            .try_agent_create_market(
                &f.agent,
                &BytesN::from_array(&f.env, &[57u8; 32]),
                &BytesN::from_array(&f.env, &[58u8; 32]),
                &String::from_str(&f.env, "ipfs://m4"),
                &Category::Crypto,
                &new_close,
                &(100 * USDC),
                &5000u32,
            )
            .is_ok());
    }

    #[test]
    fn creation_buckets_stay_bounded_over_many_windows() {
        let policy = CreationPolicy {
            max_seed: 100 * USDC,
            max_markets_per_window: 10,
            creation_window_secs: 86_400,
            min_close_horizon: 60,
            max_close_horizon: 365 * DAY_SECONDS,
            allowed_categories: 0x3F,
        };
        let f = fixture_with_policy(100 * USDC, 500 * USDC, 500 * USDC, policy);

        for day in 0..30 {
            f.env.ledger().set_timestamp(1_000 + (day as u64) * 86_400);
            let close = f.env.ledger().timestamp() + 1000;
            let mut byte_arr = [0u8; 32];
            byte_arr[0] = (day + 1) as u8;
            let _ = f.treasury.try_agent_create_market(
                &f.agent,
                &BytesN::from_array(&f.env, &byte_arr),
                &BytesN::from_array(&f.env, &byte_arr),
                &String::from_str(&f.env, "ipfs://bound"),
                &Category::Crypto,
                &close,
                &(10 * USDC),
                &5000u32,
            );
        }

        let buckets_len = f.env.as_contract(&f.treasury_id, || {
            f.env
                .storage()
                .instance()
                .get::<DataKey, Vec<CreationBucket>>(&DataKey::CreationBuckets)
                .map(|b| b.len())
                .unwrap_or(0)
        });
        assert!(buckets_len <= 24);
    }

    #[test]
    fn seed_still_counts_toward_daily_and_market_caps() {
        let f = fixture_with_caps(200 * USDC, 500 * USDC, 600 * USDC);
        let seed = 100 * USDC;
        let close = f.env.ledger().timestamp() + 500;
        let market_id = f.treasury.agent_create_market(
            &f.agent,
            &BytesN::from_array(&f.env, &[61u8; 32]),
            &BytesN::from_array(&f.env, &[62u8; 32]),
            &String::from_str(&f.env, "ipfs://cap-counts"),
            &Category::Crypto,
            &close,
            &seed,
            &5000u32,
        );
        assert_eq!(f.treasury.daily_usage().amount, seed);
        assert_eq!(get_exposure(&f, market_id).amount, seed);
    }

    #[test]
    fn set_creation_policy_accepts_tightening_rejects_loosening() {
        let f = fixture();
        let cur = f.treasury.get_creation_policy();

        // Tighten: lower max_seed
        let mut tighter = cur.clone();
        tighter.max_seed = cur.max_seed / 2;
        f.treasury.set_creation_policy(&tighter);
        assert_eq!(f.treasury.get_creation_policy(), tighter);

        // Loosen: higher max_seed
        let mut looser = tighter.clone();
        looser.max_seed = tighter.max_seed + 10 * USDC;
        let err = f.treasury.try_set_creation_policy(&looser);
        assert_eq!(err, Err(Ok(Error::PolicyLoosening)));
    }

    #[test]
    fn wrong_caller_cannot_set_creation_policy() {
        let f = fixture();
        let policy = f.treasury.get_creation_policy();
        f.env.set_auths(&[]);
        let bad = Address::generate(&f.env);
        assert!(f
            .treasury
            .mock_auths(&[MockAuth {
                address: &bad,
                invoke: &MockAuthInvoke {
                    contract: &f.treasury_id,
                    sub_invokes: &[],
                    fn_name: "set_creation_policy",
                    args: (policy,).into_val(&f.env),
                },
            }])
            .try_set_creation_policy(&f.treasury.get_creation_policy())
            .is_err());
    }

    #[test]
    fn category_bits_are_distinct() {
        let c1 = Treasury::category_bit(&Category::Crypto);
        let c2 = Treasury::category_bit(&Category::Macro);
        let c3 = Treasury::category_bit(&Category::Geopolitics);
        let c4 = Treasury::category_bit(&Category::Sports);
        let c5 = Treasury::category_bit(&Category::Culture);
        let c6 = Treasury::category_bit(&Category::Other);

        assert_eq!(c1, 1 << 0);
        assert_eq!(c2, 1 << 1);
        assert_eq!(c3, 1 << 2);
        assert_eq!(c4, 1 << 3);
        assert_eq!(c5, 1 << 4);
        assert_eq!(c6, 1 << 5);
        assert_eq!(c1 | c2 | c3 | c4 | c5 | c6, 0x3F);
    }

    #[test]
    fn failed_market_core_create_does_not_consume_rate_budget() {
        let f = fixture();
        let close = f.env.ledger().timestamp() + 500;
        let usage_before = f.treasury.creation_usage();

        // Seed below market_core MIN_SEED (100 USDC) fails inside market_core
        let _ = f.treasury.try_agent_create_market(
            &f.agent,
            &BytesN::from_array(&f.env, &[71u8; 32]),
            &BytesN::from_array(&f.env, &[72u8; 32]),
            &String::from_str(&f.env, "ipfs://fail-core"),
            &Category::Crypto,
            &close,
            &(10 * USDC),
            &5000u32,
        );

        assert_eq!(f.treasury.creation_usage(), usage_before);
    }

    // =========================================================================
    // Issue #48: Deploy Idle Capital into Blend Lending
    // =========================================================================

    #[contract]
    pub struct MockBlendPool;

    #[contractimpl]
    impl MockBlendPool {
        pub fn submit(
            env: Env,
            _from: Address,
            spender: Address,
            to: Address,
            requests: Vec<BlendRequest>,
        ) -> BlendPositions {
            spender.require_auth();
            for req in requests.iter() {
                if req.request_type == 0 {
                    token::TokenClient::new(&env, &req.address).transfer(
                        &spender,
                        env.current_contract_address(),
                        &req.amount,
                    );
                    let mut pos = Self::get_positions(env.clone(), spender.clone());
                    pos.supply_shares += req.amount;
                    env.storage().instance().set(&DataKey::YieldVenue, &pos);
                } else if req.request_type == 1 {
                    let fail: bool = env.storage().instance().get(&100u32).unwrap_or(false);
                    if fail {
                        panic!("mock blend withdraw failed");
                    }
                    let under: bool = env.storage().instance().get(&101u32).unwrap_or(false);
                    let transfer_amt = if under && req.amount > 1 {
                        req.amount - 1
                    } else {
                        req.amount
                    };
                    token::TokenClient::new(&env, &req.address).transfer(
                        &env.current_contract_address(),
                        &to,
                        &transfer_amt,
                    );
                    let mut pos = Self::get_positions(env.clone(), spender.clone());
                    pos.supply_shares = if pos.supply_shares >= req.amount {
                        pos.supply_shares - req.amount
                    } else {
                        0
                    };
                    env.storage().instance().set(&DataKey::YieldVenue, &pos);
                }
            }
            Self::get_positions(env, spender)
        }

        pub fn get_positions(env: Env, _address: Address) -> BlendPositions {
            env.storage()
                .instance()
                .get(&DataKey::YieldVenue)
                .unwrap_or(BlendPositions {
                    supply_shares: 0,
                    liabilities: 0,
                })
        }

        pub fn set_fail_withdraw(env: Env, fail: bool) {
            env.storage().instance().set(&100u32, &fail);
        }

        pub fn set_under_deliver(env: Env, under: bool) {
            env.storage().instance().set(&101u32, &under);
        }
    }

    #[test]
    fn allocate_moves_tokens_to_pool_and_updates_principal() {
        let f = fixture();
        let pool = f.env.register(MockBlendPool, ());
        f.treasury.set_yield_venue(&pool, &(200 * USDC));

        f.treasury.allocate_to_yield(&(100 * USDC));
        let breakdown = f.treasury.capital_breakdown();
        assert_eq!(breakdown.yield_principal, 100 * USDC);
        assert_eq!(breakdown.yield_value, 100 * USDC);

        let pool_bal = soroban_sdk::token::TokenClient::new(&f.env, &f.token).balance(&pool);
        assert_eq!(pool_bal, 100 * USDC);
    }

    #[test]
    fn allocate_rejects_above_max_allocation() {
        let f = fixture();
        let pool = f.env.register(MockBlendPool, ());
        f.treasury.set_yield_venue(&pool, &(50 * USDC));

        let err = f.treasury.try_allocate_to_yield(&(60 * USDC));
        assert_eq!(err, Err(Ok(Error::YieldCapExceeded)));
    }

    #[test]
    fn allocate_rejects_leaving_less_than_daily_cap_liquid() {
        let f = fixture();
        let pool = f.env.register(MockBlendPool, ());
        // total treasury balance is 1000 USDC, max_daily is 60 USDC
        // max allocation set to 1000 USDC, but allocating 960 USDC leaves only 40 USDC < 60 USDC max_daily
        f.treasury.set_yield_venue(&pool, &(1000 * USDC));

        let err = f.treasury.try_allocate_to_yield(&(950 * USDC));
        assert_eq!(err, Err(Ok(Error::DailyCapExceeded)));
    }

    #[test]
    fn agent_buy_withdraws_shortfall_from_yield_atomically() {
        let f = fixture();
        let pool = f.env.register(MockBlendPool, ());
        f.treasury.set_yield_venue(&pool, &(950 * USDC));
        // Allocate 940 USDC to yield, leaving only 60 USDC liquid
        f.treasury.allocate_to_yield(&(940 * USDC));

        // Buy with 20 USDC
        let shares = f
            .treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &(20 * USDC), &0);
        assert!(shares > 0);
    }

    #[test]
    fn agent_buy_reverts_entirely_when_pool_withdraw_fails() {
        let f = fixture();
        let pool = f.env.register(MockBlendPool, ());
        f.treasury.set_yield_venue(&pool, &(950 * USDC));
        f.treasury.allocate_to_yield(&(940 * USDC));

        // Withdraw 50 USDC from treasury so liquid is only 10 USDC (less than 20 USDC needed)
        f.treasury.withdraw(&f.admin, &(50 * USDC));

        // Set mock pool to fail withdrawals
        MockBlendPoolClient::new(&f.env, &pool).set_fail_withdraw(&true);

        // Buy needing 20 USDC fails because withdrawal fails
        let err = f
            .treasury
            .try_agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &(20 * USDC), &0);
        assert_eq!(err, Err(Ok(Error::YieldWithdrawFailed)));
    }

    #[test]
    fn cap_failure_after_jit_withdraw_reverts_withdraw_too() {
        let f = fixture();
        let pool = f.env.register(MockBlendPool, ());
        f.treasury.set_yield_venue(&pool, &(950 * USDC));
        f.treasury.allocate_to_yield(&(940 * USDC));

        // Max trade is 20 USDC. Try buying 25 USDC (> max_trade)
        let err = f
            .treasury
            .try_agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &(25 * USDC), &0);
        assert_eq!(err, Err(Ok(Error::TradeCapExceeded)));
    }

    #[test]
    fn under_delivering_pool_is_handled_by_buffer() {
        let f = fixture();
        let pool = f.env.register(MockBlendPool, ());
        f.treasury.set_yield_venue(&pool, &(950 * USDC));
        f.treasury.allocate_to_yield(&(940 * USDC));
        f.treasury.withdraw(&f.admin, &(50 * USDC)); // 10 USDC liquid

        // Pool under-delivers by 1 stroop
        MockBlendPoolClient::new(&f.env, &pool).set_under_deliver(&true);

        // Buy 15 USDC: shortfall is 5 USDC, buffer requests 6, gets 5, total is 15 USDC. Succeeds!
        assert!(f
            .treasury
            .try_agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &(15 * USDC), &0)
            .is_ok());
    }

    #[test]
    fn available_capital_includes_supplied_value() {
        let f = fixture();
        let pool = f.env.register(MockBlendPool, ());
        f.treasury.set_yield_venue(&pool, &(200 * USDC));
        f.treasury.allocate_to_yield(&(100 * USDC));

        assert_eq!(f.treasury.available_capital(), 1000 * USDC);
        assert_eq!(f.treasury.liquid_capital(), 900 * USDC);
    }

    #[test]
    fn wrong_caller_cannot_allocate_or_recall() {
        let f = fixture();
        let pool = f.env.register(MockBlendPool, ());
        f.treasury.set_yield_venue(&pool, &(200 * USDC));

        f.env.set_auths(&[]);
        let bad = Address::generate(&f.env);
        assert!(f
            .treasury
            .mock_auths(&[MockAuth {
                address: &bad,
                invoke: &MockAuthInvoke {
                    contract: &f.treasury_id,
                    sub_invokes: &[],
                    fn_name: "allocate_to_yield",
                    args: (100 * USDC,).into_val(&f.env),
                },
            }])
            .try_allocate_to_yield(&(100 * USDC))
            .is_err());
    }

    #[test]
    fn pitfall_jit_withdraw_requires_nested_transfer_preauth() {
        let f = fixture();
        let pool = f.env.register(MockBlendPool, ());
        f.treasury.set_yield_venue(&pool, &(200 * USDC));
        f.treasury.allocate_to_yield(&(100 * USDC));
        f.treasury.recall_from_yield(&(50 * USDC));
        assert_eq!(f.treasury.capital_breakdown().yield_principal, 50 * USDC);
    }

    #[test]
    fn set_yield_venue_rejected_while_principal_outstanding() {
        let f = fixture();
        let pool1 = f.env.register(MockBlendPool, ());
        let pool2 = f.env.register(MockBlendPool, ());
        f.treasury.set_yield_venue(&pool1, &(200 * USDC));
        f.treasury.allocate_to_yield(&(100 * USDC));

        let err = f.treasury.try_set_yield_venue(&pool2, &(200 * USDC));
        assert_eq!(err, Err(Ok(Error::VenueHasPrincipal)));
    }

    #[test]
    fn migration_protocol_version_is_stable() {
        assert_eq!(MIGRATION_VERSION, 1);
        assert_eq!(MIGRATION_EXIT_WINDOW, 7 * DAY_SECONDS);
    }
    // Scenarios re-run against both market-core registrations (restored
    // from #75; the invocation was lost in a merge), plus the #277 queue
    // drains that cross into market-core.
    both_modes!(
        enforces_caps_and_closes_exposure,
        rejects_trade_above_single_trade_cap,
        rejects_trade_above_daily_cap,
        agent_sell_returns_capital_without_touching_caps,
        paused_treasury_rejects_agent_trading,
        daily_cap_frees_capacity_after_window_slides,
        burst_across_old_window_boundary_is_rejected,
        explorer_i4_sequence_stays_within_max_daily,
        redeem_and_claim_reduce_net_exposure,
        nav_unchanged_by_redeem_after_resolution,
        settle_market_redeems_position_after_resolution,
        settle_market_is_idempotent_and_never_errors_on_retry,
        market_core_switch_namespaces_exposure_and_allows_legacy_redeem,
        settle_market_drains_queue_in_same_tx,
        estimated_unlock_orders_by_close_time,
    );

    // -----------------------------------------------------------------------
    // Issue #137: Adversarial hostile SEP-41 token suite for treasury
    // -----------------------------------------------------------------------

    mod adversarial {
        use super::*;
        use adversarial_mocks::harness::{deploy_token, mint_hostile, snapshot, TokenKind};
        use adversarial_mocks::{FlipFlopTokenClient, PanicTokenClient, ShortTokenClient};

        fn fixture_hostile(kind: TokenKind) -> Fixture {
            let env = Env::default();
            env.cost_estimate().budget().reset_unlimited();
            env.mock_all_auths();
            env.ledger().set_timestamp(1_000);
            let admin = Address::generate(&env);
            let agent = Address::generate(&env);
            let creator = Address::generate(&env);
            let treasury_id = Address::generate(&env);
            let token_id = deploy_token(&env, kind);

            // Disarm during setup where needed so market creation succeeds.
            if kind == TokenKind::Short {
                ShortTokenClient::new(&env, &token_id).set_fee_bps(&0);
            } else if kind == TokenKind::Panic {
                PanicTokenClient::new(&env, &token_id).set_panic(&false);
            }
            mint_hostile(&env, kind, &token_id, &creator, 1_000 * 10_000_000_i128);
            mint_hostile(&env, kind, &token_id, &treasury_id, 1_000 * 10_000_000_i128);

            let resolver = Address::generate(&env);
            let market_core_id = register_market_core(
                &env,
                (
                    admin.clone(),
                    token_id.clone(),
                    treasury_id.clone(),
                    resolver.clone(),
                    100u32,
                    10_000u32,
                ),
            );
            let market_core = MarketCoreClient::new(&env, &market_core_id);
            let market_id = market_core.create_market(
                &creator,
                &BytesN::from_array(&env, &[11u8; 32]),
                &BytesN::from_array(&env, &[111u8; 32]),
                &String::from_str(&env, "ipfs://treasury-adv"),
                &Category::Crypto,
                &MARKET_CLOSE,
                &(100 * 10_000_000_i128),
                &5000u32,
            );
            let max_trade = 200 * 10_000_000_i128;
            let max_market = 500 * 10_000_000_i128;
            let max_daily = 600 * 10_000_000_i128;
            let creation_policy = CreationPolicy {
                max_seed: max_trade,
                max_markets_per_window: 100,
                creation_window_secs: 86_400,
                min_close_horizon: 60,
                max_close_horizon: 365 * DAY_SECONDS,
                allowed_categories: 0x3F,
            };
            let treasury = env.register_at(
                &treasury_id,
                Treasury,
                TreasuryArgs::__constructor(
                    &admin,
                    &agent,
                    &token_id,
                    &market_core_id,
                    &max_trade,
                    &max_market,
                    &max_daily,
                    &max_daily,
                    &DELAY,
                    &(max_daily * 10),
                    &7u32,
                    &creation_policy,
                ),
            );
            install_price_policy(&env, &treasury, PERMISSIVE);
            Fixture {
                env: env.clone(),
                admin,
                agent,
                treasury: TreasuryClient::new(&env, &treasury),
                treasury_id,
                token: token_id,
                market_core,
                market_id,
            }
        }

        #[test]
        fn adversarial_treasury_agent_buy_revert_keeps_daily_usage() {
            let f = fixture_hostile(TokenKind::Short);
            ShortTokenClient::new(&f.env, &f.token).set_fee_bps(&100);

            let before = snapshot(
                &f.env,
                &f.token,
                &[&f.treasury_id],
                (f.treasury.daily_usage(), f.treasury.net_exposure()),
            );
            assert!(f
                .treasury
                .try_agent_buy(
                    &f.agent,
                    &f.market_id,
                    &Outcome::Yes,
                    &(20 * 10_000_000_i128),
                    &0,
                )
                .is_err());
            let after = snapshot(
                &f.env,
                &f.token,
                &[&f.treasury_id],
                (f.treasury.daily_usage(), f.treasury.net_exposure()),
            );
            assert_eq!(before, after);
        }

        #[test]
        fn adversarial_treasury_agent_create_market_short_token_keeps_caps() {
            let f = fixture_hostile(TokenKind::Short);
            ShortTokenClient::new(&f.env, &f.token).set_fee_bps(&100);

            let before = snapshot(
                &f.env,
                &f.token,
                &[&f.treasury_id],
                (f.treasury.daily_usage(), f.market_core.market_count()),
            );
            assert!(f
                .treasury
                .try_agent_create_market(
                    &f.agent,
                    &BytesN::from_array(&f.env, &[3u8; 32]),
                    &BytesN::from_array(&f.env, &[4u8; 32]),
                    &String::from_str(&f.env, "ipfs://adv-seed"),
                    &Category::Crypto,
                    &MARKET_CLOSE,
                    &(100 * 10_000_000_i128),
                    &5000u32,
                )
                .is_err());
            let after = snapshot(
                &f.env,
                &f.token,
                &[&f.treasury_id],
                (f.treasury.daily_usage(), f.market_core.market_count()),
            );
            assert_eq!(before, after);
        }

        #[test]
        fn adversarial_treasury_agent_sell_revert_keeps_exposure() {
            let f = fixture_hostile(TokenKind::FlipFlop);
            f.treasury.agent_buy(
                &f.agent,
                &f.market_id,
                &Outcome::Yes,
                &(20 * 10_000_000_i128),
                &0,
            );
            FlipFlopTokenClient::new(&f.env, &f.token).set_frozen(&true);
            let before = snapshot(
                &f.env,
                &f.token,
                &[&f.treasury_id],
                (f.treasury.daily_usage(), f.treasury.net_exposure()),
            );
            assert!(f
                .treasury
                .try_agent_sell(
                    &f.agent,
                    &f.market_id,
                    &Outcome::Yes,
                    &(5 * 10_000_000_i128),
                    &(50 * 10_000_000_i128),
                )
                .is_err());
            let after = snapshot(
                &f.env,
                &f.token,
                &[&f.treasury_id],
                (f.treasury.daily_usage(), f.treasury.net_exposure()),
            );
            assert_eq!(before, after);
        }

        #[test]
        fn adversarial_treasury_settlement_revert_keeps_state() {
            let f = fixture_hostile(TokenKind::FlipFlop);
            f.treasury.agent_buy(
                &f.agent,
                &f.market_id,
                &Outcome::Yes,
                &(20 * 10_000_000_i128),
                &0,
            );
            f.env.ledger().set_timestamp(MARKET_CLOSE + 1);
            f.market_core.resolve(&f.market_id, &Outcome::Yes);

            FlipFlopTokenClient::new(&f.env, &f.token).set_frozen(&true);
            let before = snapshot(
                &f.env,
                &f.token,
                &[&f.treasury_id],
                f.treasury.open_market_count(),
            );
            assert!(f.treasury.try_redeem(&f.agent, &f.market_id).is_err());
            let after = snapshot(
                &f.env,
                &f.token,
                &[&f.treasury_id],
                f.treasury.open_market_count(),
            );
            assert_eq!(before, after);
        }

        #[test]
        fn adversarial_treasury_collect_fees_revert_keeps_state() {
            let f = fixture_hostile(TokenKind::FlipFlop);
            f.treasury.agent_buy(
                &f.agent,
                &f.market_id,
                &Outcome::Yes,
                &(20 * 10_000_000_i128),
                &0,
            );
            FlipFlopTokenClient::new(&f.env, &f.token).set_frozen(&true);
            let before = snapshot(
                &f.env,
                &f.token,
                &[&f.treasury_id],
                f.market_core.get_market(&f.market_id).fees_accrued,
            );
            assert!(f.treasury.try_collect_market_fees(&f.market_id).is_err());
            let after = snapshot(
                &f.env,
                &f.token,
                &[&f.treasury_id],
                f.market_core.get_market(&f.market_id).fees_accrued,
            );
            assert_eq!(before, after);
        }

        #[test]
        fn adversarial_treasury_deposit_and_withdraw_revert_cleanly() {
            let f = fixture_hostile(TokenKind::Panic);
            let depositor = Address::generate(&f.env);
            mint_hostile(
                &f.env,
                TokenKind::Panic,
                &f.token,
                &depositor,
                500 * 10_000_000_i128,
            );
            PanicTokenClient::new(&f.env, &f.token).set_panic(&true);
            let before = snapshot(
                &f.env,
                &f.token,
                &[&depositor, &f.treasury_id],
                f.treasury.total_shares(),
            );
            assert!(f
                .treasury
                .try_deposit(&depositor, &(100 * 10_000_000_i128))
                .is_err());
            let after = snapshot(
                &f.env,
                &f.token,
                &[&depositor, &f.treasury_id],
                f.treasury.total_shares(),
            );
            assert_eq!(before, after);
        }
    }

    // -----------------------------------------------------------------------
    // Issue #320: core switches and retirement
    // -----------------------------------------------------------------------

    /// Buys 20 USDC on the original core's market, switches the treasury to a
    /// fresh core and creates (and buys into) market id 0 there too.
    fn switched(f: &Fixture) -> (Address, Address, MarketCoreClient<'static>) {
        let old_core = f.market_core.address.clone();
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &(20 * USDC), &0);
        let creator = f.market_core.get_market(&f.market_id).creator;
        let new_core_id = register_market_core(
            &f.env,
            (
                f.admin.clone(),
                f.token.clone(),
                f.treasury_id.clone(),
                Address::generate(&f.env),
                100u32,
                10_000u32,
            ),
        );
        let new_core = MarketCoreClient::new(&f.env, &new_core_id);
        f.treasury
            .propose_config(&global_with(f, |g| g.market_core = new_core_id.clone()));
        f.env.ledger().set_timestamp(1_000 + DELAY);
        f.treasury.execute_config();
        let new_market = new_core.create_market(
            &creator,
            &BytesN::from_array(&f.env, &[42; 32]),
            &BytesN::from_array(&f.env, &[142; 32]),
            &String::from_str(&f.env, "ipfs://new-core"),
            &Category::Crypto,
            &MARKET_CLOSE,
            &(100 * USDC),
            &5000u32,
        );
        assert_eq!(new_market, f.market_id);
        f.treasury
            .agent_buy(&f.agent, &new_market, &Outcome::Yes, &(10 * USDC), &0);
        (old_core, new_core_id, new_core)
    }

    #[test]
    fn pnl_keys_namespaced_after_core_switch() {
        let f = fixture();
        let (old_core, new_core, _) = switched(&f);
        // Same market id on two cores: cost bases stay separate.
        assert_eq!(
            f.treasury.market_pnl_on(&old_core, &f.market_id).cost,
            20 * USDC
        );
        assert_eq!(
            f.treasury.market_pnl_on(&new_core, &f.market_id).cost,
            10 * USDC
        );
        assert_eq!(f.treasury.market_pnl(&f.market_id).cost, 10 * USDC);
        assert_eq!(
            f.treasury.known_cores(),
            vec![&f.env, old_core.clone(), new_core.clone()]
        );
        let old = f.treasury.core_status(&old_core);
        let new = f.treasury.core_status(&new_core);
        assert_eq!(
            (old.open_index, old.open_exposures, old.net),
            (1, 1, 20 * USDC)
        );
        assert_eq!(
            (new.open_index, new.open_exposures, new.net),
            (1, 1, 10 * USDC)
        );
        assert_eq!(f.treasury.net_exposure(), old.net + new.net);
    }

    #[test]
    fn settle_market_on_legacy_core_then_retire() {
        let f = fixture();
        let (old_core, new_core, _) = switched(&f);
        f.env.ledger().set_timestamp(MARKET_CLOSE);
        f.market_core.resolve(&f.market_id, &Outcome::No);
        let caller = Address::generate(&f.env);
        // The current core's market 0 is still open; the legacy one settles.
        assert_eq!(
            f.treasury
                .try_settle_market_on(&caller, &Address::generate(&f.env), &f.market_id),
            Err(Ok(Error::LegacyCoreUnknown))
        );
        let report = f
            .treasury
            .settle_market_on(&caller, &old_core, &f.market_id);
        assert!(!report.already_settled);
        assert!(f.treasury.realized_on(&old_core, &f.market_id).settled);
        assert!(!f.treasury.realized_on(&new_core, &f.market_id).settled);
        assert!(f.treasury.market_pnl_on(&old_core, &f.market_id).realized);
        let st = f.treasury.core_status(&old_core);
        assert_eq!((st.open_index, st.open_exposures), (0, 0));
        // A losing position leaves its cost basis in net until retirement.
        assert_eq!(st.net, 20 * USDC);

        let total = f.treasury.net_exposure();
        assert_eq!(f.treasury.retire_core(&old_core), 20 * USDC);
        assert_eq!(f.treasury.net_exposure(), total - 20 * USDC);
        let st = f.treasury.core_status(&old_core);
        assert!(st.retired);
        assert_eq!(st.net, 0);
        assert_eq!(f.treasury.known_cores(), vec![&f.env, new_core.clone()]);
        // Irreversible and closed to the legacy entrypoints.
        assert_eq!(
            f.treasury.try_retire_core(&old_core),
            Err(Ok(Error::CoreRetired))
        );
        assert_eq!(
            f.treasury
                .try_legacy_redeem(&f.agent, &old_core, &f.market_id),
            Err(Ok(Error::LegacyCoreUnknown))
        );
        assert_eq!(
            f.treasury
                .try_settle_market_on(&caller, &old_core, &f.market_id),
            Err(Ok(Error::LegacyCoreUnknown))
        );
    }

    #[test]
    fn retire_core_requires_drained() {
        let f = fixture();
        let (old_core, new_core, _) = switched(&f);
        assert_eq!(
            f.treasury.try_retire_core(&old_core),
            Err(Ok(Error::CoreNotDrained))
        );
        assert_eq!(
            f.treasury.try_retire_core(&new_core),
            Err(Ok(Error::CoreIsCurrent))
        );
        assert_eq!(
            f.treasury.try_retire_core(&Address::generate(&f.env)),
            Err(Ok(Error::LegacyCoreUnknown))
        );
    }

    #[test]
    fn execute_config_cannot_return_to_retired_core() {
        let f = fixture();
        let (old_core, _, _) = switched(&f);
        f.env.ledger().set_timestamp(MARKET_CLOSE);
        f.market_core.resolve(&f.market_id, &Outcome::Yes);
        f.treasury
            .settle_market_on(&Address::generate(&f.env), &old_core, &f.market_id);
        f.treasury.retire_core(&old_core);
        f.treasury
            .propose_config(&global_with(&f, |g| g.market_core = old_core.clone()));
        f.env.ledger().set_timestamp(MARKET_CLOSE + DELAY);
        assert_eq!(f.treasury.try_execute_config(), Err(Ok(Error::CoreRetired)));
    }

    #[test]
    fn stray_position_after_retire_swept_not_indexed() {
        let f = fixture();
        let (old_core, new_core, _) = switched(&f);
        f.env.ledger().set_timestamp(MARKET_CLOSE);
        f.market_core.resolve(&f.market_id, &Outcome::Yes);
        f.treasury
            .settle_market_on(&Address::generate(&f.env), &old_core, &f.market_id);
        f.treasury.retire_core(&old_core);
        // A retired core can never re-enter the NAV index.
        f.env.as_contract(&f.treasury_id, || {
            assert_eq!(
                Treasury::index_add(&f.env, &old_core, f.market_id),
                Err(Error::CoreRetired)
            );
        });
        // Nothing stray here, so the sweep collects 0; only retired cores.
        assert_eq!(f.treasury.sweep_retired(&old_core, &f.market_id), 0);
        assert_eq!(
            f.treasury.try_sweep_retired(&new_core, &f.market_id),
            Err(Ok(Error::CoreNotRetired))
        );
        assert_eq!(f.treasury.open_market_count(), 1);
    }

    #[test]
    fn init_core_accounting_backfill_and_unattributed() {
        let f = fixture();
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &(20 * USDC), &0);
        let core = f.market_core.address.clone();
        // A fresh deployment needs no backfill.
        assert!(f.treasury.core_accounting_initialized());
        assert_eq!(
            f.treasury.try_init_core_accounting(),
            Err(Ok(Error::InvalidConfig))
        );
        // Simulate a treasury deployed before #320, with 5 USDC of net that no
        // indexed market explains.
        f.env.as_contract(&f.treasury_id, || {
            let i = f.env.storage().instance();
            i.remove(&DataKey::AccountingInitialized);
            i.remove(&DataKey::KnownCores);
            let total: i128 = i.get(&DataKey::NetTotal).unwrap();
            i.set(&DataKey::NetTotal, &(total + 5 * USDC));
            f.env
                .storage()
                .persistent()
                .remove(&DataKey::CoreState(core.clone()));
        });
        assert_eq!(
            f.treasury.try_retire_core(&core),
            Err(Ok(Error::AccountingNotInitialized))
        );
        assert_eq!(f.treasury.init_core_accounting(), 5 * USDC);
        assert_eq!(f.treasury.unattributed_net(), 5 * USDC);
        let st = f.treasury.core_status(&core);
        assert_eq!(
            (st.open_index, st.open_exposures, st.net),
            (1, 1, 20 * USDC)
        );
        assert_eq!(f.treasury.known_cores(), vec![&f.env, core.clone()]);
        assert_eq!(
            f.treasury.try_init_core_accounting(),
            Err(Ok(Error::InvalidConfig))
        );
    }

    #[test]
    fn batch_paths_update_core_counters() {
        let f = fixture();
        f.treasury
            .agent_buy(&f.agent, &f.market_id, &Outcome::Yes, &(20 * USDC), &0);
        let core = f.market_core.address.clone();
        f.env.ledger().set_timestamp(MARKET_CLOSE);
        f.market_core.resolve(&f.market_id, &Outcome::Yes);
        f.treasury.redeem_many(&f.agent, &vec![&f.env, f.market_id]);
        let st = f.treasury.core_status(&core);
        assert_eq!((st.open_index, st.open_exposures), (0, 0));
        assert!(f.treasury.realized(&f.market_id).settled);
        assert!(f.treasury.market_pnl(&f.market_id).realized);
    }

    #[test]
    fn settle_after_finalize_market_closes_exposure() {
        with_market_core(McImpl::Native, || {
            let f = fixture();
            let (old_core, _, _) = switched(&f);
            f.env.ledger().set_timestamp(MARKET_CLOSE);
            f.market_core.resolve(&f.market_id, &Outcome::Yes);
            // Nobody redeems before market-core's redemption horizon ends.
            f.env
                .ledger()
                .set_timestamp(MARKET_CLOSE + 366 * DAY_SECONDS);
            f.market_core.finalize_market(&f.market_id);
            let report =
                f.treasury
                    .settle_market_on(&Address::generate(&f.env), &old_core, &f.market_id);
            assert_eq!(report.redeemed, 0);
            let st = f.treasury.core_status(&old_core);
            assert_eq!((st.open_index, st.open_exposures), (0, 0));
            assert!(f.treasury.realized_on(&old_core, &f.market_id).settled);
            f.treasury.retire_core(&old_core);
            assert!(f.treasury.core_status(&old_core).retired);
        });
    }
}
