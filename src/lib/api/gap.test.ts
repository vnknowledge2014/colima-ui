import { describe, it, expect, vi, beforeEach } from "vitest";
import { gapApi } from "./gap";
import * as gapClient from "./gapClient";
import enLocale from "../../locales/en.json";
import viLocale from "../../locales/vi.json";
import jaLocale from "../../locales/ja.json";
import zhLocale from "../../locales/zh.json";

vi.mock("./gapClient", () => ({
  gapOp: vi.fn(),
  gapExecute: vi.fn(),
  gapDecide: vi.fn(),
  gapSubscribe: vi.fn(),
}));

describe("gapApi", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it("calls system.gapStatus via gapOp and normalizes endpoints", async () => {
    const status = {
      protocolVersion: "2.0.1",
      issuer: "did:web:localhost:colima-ui",
      snapshotGeneration: 2,
      branchSetHash: "hash-branches-2",
      branchCount: 8,
      operationCount: 310,
      readOnlyCount: 160,
      mutatingCount: 150,
      policyVersionHex: "0x1234567890abcdef",
      policyVersionU64: 42,
      ed25519KeyId: "colimaui-ed25519-aaa",
      mldsa65KeyId: "colimaui-mldsa65-bbb",
      pendingApprovals: 1,
      receiptCount: 3,
      peerInbound: false,
      snapshotCacheHit: true,
      responseCacheEnabled: true,
      operationCacheEnabled: true,
      preParseResponseCache: true,
      ipcFraming: "gapb-v1+ndjson",
      ipcSocketPath: "/Users/test/.colima-ui/gap/hub.sock",
      adaptiveEngine: {
        simdTier: "avx2",
        logicalCores: 16,
        cacheLineBytes: 64,
        recommendedHotShards: 12,
        recommendedBgThreads: 4,
        bloomSemiJoin: true,
        idempotencyShield: true,
        quantizedVectorMode: "auto",
        redactorAutomaton: true,
        cedarBitsetEval: true,
        slotPoolRing: true,
      },
      warnings: [],
      endpoints: {
        graphql: "/graphql",
        graphqlStream: "/graphql/stream",
        mcp: "/mcp",
        a2a: "/a2a",
        agUi: "/ag-ui",
        agUiCapabilities: "/ag-ui/capabilities",
        agentCard: "/.well-known/agent-card.json",
        jwks: "/.well-known/gap-jwks.json",
      },
    };
    vi.mocked(gapClient.gapOp).mockResolvedValue(status);

    const res = await gapApi.getStatus();

    expect(gapClient.gapOp).toHaveBeenCalledWith("query", "gapStatus");
    expect(res.protocolVersion).toBe("2.0.1");
    expect(res.adaptiveEngine?.simdTier).toBe("avx2");
    expect(res.adaptiveEngine?.cedarBitsetEval).toBe(true);
    expect(res.snapshotCacheHit).toBe(true);
    expect(res.responseCacheEnabled).toBe(true);
    expect(res.operationCacheEnabled).toBe(true);
    expect(res.preParseResponseCache).toBe(true);
    expect(res.ipcFraming).toBe("gapb-v1+ndjson");
    expect(res.ipcSocketPath).toBe("/Users/test/.colima-ui/gap/hub.sock");
    expect(res.transportModes?.local_ipc.mode).toBe("local_ipc");
    expect(res.branchCount).toBe(8);
    expect(res.endpoints.mcp).toBe("/mcp");
    expect(res.endpoints.graphqlStream).toBe("/graphql/stream");
  });

  it("queries __metaGraph and __search via gapExecute", async () => {
    vi.mocked(gapClient.gapExecute).mockResolvedValueOnce({
      data: {
        __metaGraph: {
          generation: 2,
          groupCount: 8,
          tokensEstimate: 480,
          branches: [],
        },
      },
    });

    const mg = await gapApi.getMetaGraph();
    expect(gapClient.gapExecute).toHaveBeenCalledWith(
      expect.objectContaining({ operationName: "GapMetaGraph" }),
    );
    expect(mg.groupCount).toBe(8);

    vi.mocked(gapClient.gapExecute).mockResolvedValueOnce({
      data: {
        __search: {
          tokensEstimate: 90,
          abstained: false,
          hits: [
            {
              name: "containers",
              branch: "docker",
              kind: "OPERATION",
              sideEffect: "NONE",
              trust: "T0",
              description: "List containers",
              sdl: "containers(input: { all: true }) { ok data }",
              score: 0.98,
            },
          ],
        },
      },
    });

    const sr = await gapApi.search("containers", 5);
    expect(gapClient.gapExecute).toHaveBeenCalledWith(
      expect.objectContaining({
        operationName: "GapSearch",
        variables: { q: "containers", first: 5 },
      }),
    );
    expect(sr.totalHits).toBe(1);
    expect(sr.hits[0]?.id).toBe("containers");
  });

  it("executes queries, explains plans, and invokes System-1 decide", async () => {
    vi.mocked(gapClient.gapExecute).mockResolvedValueOnce({ data: { ok: true } });

    await gapApi.execute({
      query: "query { __metaGraph { generation } }",
      includeReceipt: true,
      dryRun: false,
    });
    expect(gapClient.gapExecute).toHaveBeenCalledWith({
      query: "query { __metaGraph { generation } }",
      includeReceipt: true,
      dryRun: false,
    });

    vi.mocked(gapClient.gapExecute).mockResolvedValueOnce({
      data: {
        gap: {
          explain: {
            plan: { operationKind: "query", maxDepth: 2, aliasCount: 0, decision: "ALLOW" },
            branchesTouched: ["docker"],
            estimatedCost: 1,
            pushdowns: ["containers"],
            warnings: [],
          },
        },
      },
    });

    const report = await gapApi.explain("query { containers { ok data } }", { all: true });
    expect(report.valid).toBe(true);
    expect(report.branchesTouched).toEqual(["docker"]);

    vi.mocked(gapClient.gapDecide).mockResolvedValueOnce({
      status: "COMPLETED",
      model: "colima-s1",
      router: "s1:colima-s1",
      inputTokens: 10,
      outputTokens: 0,
      answers: [],
    });
    const decided = await gapApi.decide({ ok: true }, [
      { key: "k1", kind: "NOUL", instructions: "Safe?" },
    ]);
    expect(decided.outputTokens).toBe(0);
    expect(gapClient.gapDecide).toHaveBeenCalledWith({
      state: { ok: true },
      questions: [{ key: "k1", kind: "NOUL", instructions: "Safe?" }],
    });
  });

  it("handles receipts, approvals, pubkeys, PROV-O, and branch reload via GAP", async () => {
    vi.mocked(gapClient.gapOp).mockResolvedValueOnce([]);
    await gapApi.listReceipts(15);
    expect(gapClient.gapOp).toHaveBeenCalledWith("query", "gapReceipts", { limit: 15 });

    vi.mocked(gapClient.gapOp).mockResolvedValueOnce({
      valid: true,
      classicalValid: true,
      pqcValid: true,
      anchorValid: true,
      auditSeq: 7,
    });
    const receiptObj = { id: "urn:uuid:rcpt-1" };
    await gapApi.verifyReceipt(receiptObj, true, " 0xabc123 ");
    expect(gapClient.gapOp).toHaveBeenCalledWith("query", "gapVerifyReceipt", {
      receiptJson: JSON.stringify(receiptObj),
      requirePqc: true,
      expectedPolicyVersion: "0xabc123",
    });

    vi.mocked(gapClient.gapOp).mockResolvedValueOnce({
      pending: [
        {
          id: "task-1",
          contextId: "ctx-1",
          state: "INPUT_REQUIRED",
          pendingApproval: {
            id: "appr-1",
            action: "colima.deleteInstance",
            summary: "Delete VM",
            sideEffect: "IRREVERSIBLE",
            expiresAt: "2026-12-10T00:00:00Z",
          },
          createdAt: "2026-12-09T00:00:00Z",
        },
      ],
    });
    const approvals = await gapApi.listApprovals();
    expect(approvals).toHaveLength(1);
    expect(approvals[0]?.id).toBe("appr-1");
    expect(approvals[0]?.taskId).toBe("task-1");

    vi.mocked(gapClient.gapOp).mockResolvedValueOnce({
      pending: [
        {
          id: "task-multi",
          contextId: "ctx-multi",
          state: "INPUT_REQUIRED",
          pendingApprovals: [
            {
              id: "appr-m1",
              action: "docker.removeContainer",
              summary: "Remove c1",
              sideEffect: "IRREVERSIBLE",
              expiresAt: "2026-12-10T00:00:00Z",
            },
            {
              id: "appr-m2",
              action: "docker.removeContainer",
              summary: "Remove c2",
              sideEffect: "IRREVERSIBLE",
              expiresAt: "2026-12-10T00:00:00Z",
            },
          ],
          createdAt: "2026-12-09T00:00:00Z",
        },
      ],
      pendingCount: 1,
    });
    const multiApprovals = await gapApi.listApprovals();
    expect(multiApprovals).toHaveLength(2);
    expect(multiApprovals.map((a) => a.id)).toEqual(["appr-m1", "appr-m2"]);

    vi.mocked(gapClient.gapExecute).mockResolvedValueOnce({
      data: {
        gap: {
          decideApproval: { id: "task-1", state: "COMPLETED" },
        },
      },
    });
    await gapApi.decideApproval("appr-1", "APPROVE", "verified operator", "task-1");
    expect(gapClient.gapExecute).toHaveBeenCalledWith(
      expect.objectContaining({
        operationName: "GapDecideApproval",
        variables: {
          taskId: "task-1",
          approvalId: "appr-1",
          decision: "APPROVE",
          note: "verified operator",
        },
      }),
    );

    vi.mocked(gapClient.gapOp).mockResolvedValueOnce({ issuer: "did:web:localhost:colima-ui" });
    await gapApi.exportPubkeys();
    expect(gapClient.gapOp).toHaveBeenCalledWith("query", "gapPubkey");

    vi.mocked(gapClient.gapOp).mockResolvedValueOnce({ "@context": {} });
    await gapApi.exportProvO(12);
    expect(gapClient.gapOp).toHaveBeenCalledWith("query", "gapProvo", { limit: 12 });

    vi.mocked(gapClient.gapOp).mockResolvedValueOnce({ reloaded: "k8s", snapshotGeneration: 4 });
    await gapApi.reloadBranch("k8s");
    expect(gapClient.gapOp).toHaveBeenCalledWith("mutation", "gapReloadBranch", {
      branch: "k8s",
    });

    vi.mocked(gapClient.gapExecute).mockResolvedValueOnce({
      errors: [
        {
          message:
            "built-in discovery/introspection root field `__metaGraph` is not planned as a branch Fetch",
          code: "GAP_UNSUPPORTED_FEATURE",
        },
      ],
    });
    const builtinExplain = await gapApi.explain("query { __metaGraph { generation } }");
    expect(builtinExplain.valid).toBe(true);
    expect(builtinExplain.decision).toBe("ALLOW");
    expect(builtinExplain.branchesTouched).toEqual(["__gateway (built-in)"]);
    expect(builtinExplain.operations).toEqual(["__metaGraph"]);
  });

  it("supports v2.0.1 transport mode toggles, caching settings, and LAN QR pairing ops", async () => {
    vi.mocked(gapClient.gapOp).mockResolvedValueOnce({
      local_ipc: { mode: "local_ipc", enabled: true, bound_endpoint: "unix:///tmp/hub.sock", auxiliary_endpoint: null, active_connections: 0 },
      offline_lan: { mode: "offline_lan", enabled: false, bound_endpoint: null, auxiliary_endpoint: null, active_connections: 0 },
      http_server: { mode: "http_server", enabled: false, bound_endpoint: null, auxiliary_endpoint: null, active_connections: 0 },
      active_mode_count: 1,
      paired_peers: 0,
    });
    const modes = await gapApi.setTransportModes({ localIpcEnabled: true });
    expect(gapClient.gapOp).toHaveBeenCalledWith("mutation", "gapSetTransportModes", {
      localIpcEnabled: true,
    });
    expect(modes.active_mode_count).toBe(1);

    vi.mocked(gapClient.gapOp).mockResolvedValueOnce({ peerInbound: true, restartRequired: true });
    const pi = await gapApi.setPeerInbound(true);
    expect(gapClient.gapOp).toHaveBeenCalledWith("mutation", "gapSetPeerInbound", { enabled: true });
    expect(pi.peerInbound).toBe(true);

    vi.mocked(gapClient.gapOp).mockResolvedValueOnce({ responseCacheEnabled: true, restartRequired: true });
    const rc = await gapApi.setResponseCache(true);
    expect(gapClient.gapOp).toHaveBeenCalledWith("mutation", "gapSetResponseCache", { enabled: true });
    expect(rc.responseCacheEnabled).toBe(true);

    vi.mocked(gapClient.gapOp).mockResolvedValueOnce({
      nodeId: "colima-node-1",
      publicKey: "pub-b64",
      fingerprint: "gapfp:v1:abc",
      pairedPeers: 1,
      offlineLanEndpoint: "lan+pqc://127.0.0.1:4443",
    });
    const id = await gapApi.getLanIdentity();
    expect(gapClient.gapOp).toHaveBeenCalledWith("query", "gapLanIdentity");
    expect(id.nodeId).toBe("colima-node-1");

    vi.mocked(gapClient.gapOp).mockResolvedValueOnce([{ peerId: "peer-1", trustTier: "T2" }]);
    const peers = await gapApi.listLanPeers();
    expect(gapClient.gapOp).toHaveBeenCalledWith("query", "gapLanPeers");
    expect(peers).toHaveLength(1);

    vi.mocked(gapClient.gapOp).mockResolvedValueOnce({ qrUri: "gap-pair://v1/abc", peerId: "peer-1", endpoint: "lan+pqc://127.0.0.1:4443", expiresAtUnixMs: 123 });
    await gapApi.issueLanQr("lan+pqc://127.0.0.1:4443", "target-pk", 120000);
    expect(gapClient.gapOp).toHaveBeenCalledWith("mutation", "gapLanIssueQr", {
      endpoint: "lan+pqc://127.0.0.1:4443",
      targetPublicKey: "target-pk",
      ttlMs: 120000,
    });

    vi.mocked(gapClient.gapOp).mockResolvedValueOnce({ peerId: "peer-1", trustTier: "T2" });
    await gapApi.acceptLanQr("gap-pair://v1/abc", "127.0.0.1");
    expect(gapClient.gapOp).toHaveBeenCalledWith("mutation", "gapLanAcceptQr", {
      qrUri: "gap-pair://v1/abc",
      pinnedIp: "127.0.0.1",
    });

    vi.mocked(gapClient.gapOp).mockResolvedValueOnce({ peerId: "peer-1", trustTier: "T1" });
    await gapApi.promoteLanPeer("peer-1");
    expect(gapClient.gapOp).toHaveBeenCalledWith("mutation", "gapLanPromotePeer", {
      peerId: "peer-1",
    });

    vi.mocked(gapClient.gapOp).mockResolvedValueOnce({ revoked: true, peerId: "peer-1", endpoint: "lan+pqc://127.0.0.1:4443", purgedFingerprint: "gapfp:v1:abc" });
    await gapApi.revokeLanPeer("peer-1");
    expect(gapClient.gapOp).toHaveBeenCalledWith("mutation", "gapLanRevokePeer", {
      peerId: "peer-1",
    });
  });

  it("supports v2.0.1 CUA and System-1 Router v2 ops", async () => {
    vi.mocked(gapClient.gapOp).mockResolvedValueOnce({
      browser: { enabled: false, trustTier: "T2", killSwitchTripped: false },
      computer: { enabled: false, trustTier: "T2", killSwitchTripped: false },
      responseCacheExcludesCua: true,
      executionTierPriority: true,
    });
    const cua = await gapApi.getCuaStatus();
    expect(gapClient.gapOp).toHaveBeenCalledWith("query", "gapCuaStatus");
    expect(cua.responseCacheExcludesCua).toBe(true);

    vi.mocked(gapClient.gapOp).mockResolvedValueOnce({
      browser: { enabled: true, trustTier: "T2", killSwitchTripped: false },
      computer: { enabled: false, trustTier: "T2", killSwitchTripped: false },
      responseCacheExcludesCua: true,
      executionTierPriority: true,
    });
    await gapApi.configureBrowserCua({
      enabled: true,
      cdpEndpoint: "ws://127.0.0.1:9222/devtools/browser",
      allowedHosts: ["example.com"],
    });
    expect(gapClient.gapOp).toHaveBeenCalledWith("mutation", "gapConfigureBrowserCua", {
      enabled: true,
      cdpEndpoint: "ws://127.0.0.1:9222/devtools/browser",
      allowedHosts: ["example.com"],
    });

    vi.mocked(gapClient.gapOp).mockResolvedValueOnce({
      browser: { enabled: false, trustTier: "T2", killSwitchTripped: true },
      computer: { enabled: false, trustTier: "T2", killSwitchTripped: true },
      responseCacheExcludesCua: true,
      executionTierPriority: true,
    });
    const killed = await gapApi.triggerCuaKillSwitch("all", true);
    expect(gapClient.gapOp).toHaveBeenCalledWith("mutation", "gapTriggerCuaKillSwitch", {
      target: "all",
      unregister: true,
    });
    expect(killed.browser.killSwitchTripped).toBe(true);

    vi.mocked(gapClient.gapOp).mockResolvedValueOnce({
      router: { provider: "gemini_decisions", pqcTlsMode: "hybrid_strict" },
      restartRequired: true,
    });
    const routerRes = await gapApi.setRouterConfig({
      provider: "gemini_decisions",
      apiKeyEnv: "GEMINI_API_KEY",
      pqcTlsMode: "hybrid_strict",
    });
    expect(gapClient.gapOp).toHaveBeenCalledWith("mutation", "gapSetRouterConfig", {
      provider: "gemini_decisions",
      apiKeyEnv: "GEMINI_API_KEY",
      pqcTlsMode: "hybrid_strict",
    });
    expect(routerRes.router.provider).toBe("gemini_decisions");
  });
});

function flattenKeys(obj: Record<string, unknown>, prefix = ""): string[] {
  const keys: string[] = [];
  for (const [k, v] of Object.entries(obj)) {
    const path = prefix ? `${prefix}.${k}` : k;
    if (v && typeof v === "object" && !Array.isArray(v)) {
      keys.push(...flattenKeys(v as Record<string, unknown>, path));
    } else {
      keys.push(path);
    }
  }
  return keys.sort();
}

describe("gap locale parity", () => {
  it("keeps identical keys and clean text across en, vi, ja, and zh", () => {
    const locales = {
      en: enLocale as { gap: Record<string, unknown> },
      vi: viLocale as { gap: Record<string, unknown> },
      ja: jaLocale as { gap: Record<string, unknown> },
      zh: zhLocale as { gap: Record<string, unknown> },
    };

    const enKeys = flattenKeys(locales.en.gap);
    expect(enKeys.length).toBeGreaterThan(40);

    for (const lang of ["vi", "ja", "zh"] as const) {
      const langKeys = flattenKeys(locales[lang].gap);
      expect(langKeys).toEqual(enKeys);
    }
  });
});
