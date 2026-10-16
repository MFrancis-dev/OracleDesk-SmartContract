import assert from "node:assert/strict";
import test from "node:test";
import type { AgentConfig, Tunables } from "../core/config.js";
import { parseTunables } from "../core/config.js";
import { IpfsTraceStore } from "../core/ipfs-store.js";
import type { Deployments, StellarAdapter } from "../stellar/adapter.js";
import { chainCandidates, makerDeps, sharedTraceStore, traderDeps, watcherDeps } from "./wiring.js";

const DEPLOYMENTS: Deployments = {
  deployer: "GDEPLOYER",
  agent: "GAGENT",
  agents: { maker: "GMAKER", trader: "GTRADER" },
  contracts: {
    usdc: "GUSDC",
    market_core: "GMARKET",
    resolver: "GRESOLVER",
    treasury: "GTREASURY",
    reasoning_registry: "GREGISTRY",
  },
};

/** Live mode plus an IPFS pinning endpoint: the production trace-store path. */
function liveEnv(): NodeJS.ProcessEnv {
  return {
    AGENT_MODE: "live",
    TRACE_STORE: "ipfs",
    IPFS_KUBO_API_URL: "http://127.0.0.1:5001",
    IPFS_GATEWAY_URL: "https://gw.example/ipfs",
  };
}

function tunables(env: NodeJS.ProcessEnv = liveEnv()): Tunables {
  return parseTunables(env);
}

function config(env: NodeJS.ProcessEnv = liveEnv()): AgentConfig {
  return {
    ...tunables(env),
    role: "trader",
    mode: "live",
    network: "testnet",
    networkPassphrase: "Test SDF Network ; September 2015",
    agentAddress: "GAGENT",
    deployments: DEPLOYMENTS,
    deploymentsFile: "",
    contractOverrides: [],
    probeTimeoutMs: 0,
    offline: true,
    printConfig: false,
  };
}

test("sharedTraceStore uses the live IPFS store instead of a local:// store", () => {
  const store = sharedTraceStore(tunables());
  assert.ok(store instanceof IpfsTraceStore);
});

test("wiring hands the same live store to every trace-writing task", () => {
  const t = tunables();
  const cfg = config();
  const store = sharedTraceStore(t);
  const adapter = {} as StellarAdapter;

  const maker = makerDeps(t, adapter, DEPLOYMENTS, store);
  const trader = traderDeps(t, adapter, DEPLOYMENTS, () => 0, undefined, undefined, store);
  const watcher = watcherDeps(cfg, adapter, store);

  assert.strictEqual(maker.traceStore, store);
  assert.strictEqual(trader.traceStore, store);
  assert.strictEqual(watcher.traceStore, store);
});

test("chainCandidates replaces the flat fee snapshot with current_fee_bps", async () => {
  const t = tunables({ ...liveEnv(), FAIR_VALUE_BPS: "6000" });
  const reads: bigint[] = [];
  const adapter = {
    currentFeeBps: async (marketId: bigint) => {
      reads.push(marketId);
      return 321;
    },
  } as unknown as StellarAdapter;
  const closeTime = BigInt(Math.floor(Date.now() / 1000) + 7_200);
  const snapshot = {
    ledgers: { min: 10, max: 10 },
    consistent: true,
    ledgerCloseTime: closeTime,
    markets: new Map([[7n, {
      marketId: 7n,
      creator: "GCREATOR",
      questionHash: "qq",
      resolutionHash: "rr",
      metaUri: "ipfs://q",
      category: "Crypto",
      closeTime,
      feeBps: 100,
      status: "open" as const,
      reserveYes: 1_000_000_000_000_000n,
      reserveNo: 1_000_000_000_000_000n,
      setsMinted: 1_000n,
      feesAccrued: 0n,
      lpClaimed: false,
      closed: false,
    }]]),
    portfolio: {
      treasury: "GTREASURY",
      config: { agent: "GAGENT", maxTrade: 0n, maxMarket: 0n, maxDaily: 0n },
      availableCapital: 0n,
      daily: { dayStart: 0n, amount: 0n },
      positions: new Map(),
    },
    errors: [],
  };
  const candidates = await chainCandidates(
    t,
    DEPLOYMENTS,
    adapter,
    [],
    () => 1_000_000,
    undefined,
    { readSnapshot: async () => snapshot },
  )();
  assert.deepEqual(reads, [7n]);
  assert.equal(candidates.length, 1);
  assert.equal(candidates[0]!.market.feeBps, 321);
  assert.equal(candidates[0]!.market.yesBps, 5000);
  assert.equal(candidates[0]!.market.reserveYesStroops, 1_000_000_000_000_000n);
});
