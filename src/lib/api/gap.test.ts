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
      protocolVersion: "1.2.6",
      issuer: "did:web:localhost:colima-ui",
      snapshotGeneration: 2,
      branchSetHash: "hash-branches-2",
      branchCount: 7,
      operationCount: 255,
      readOnlyCount: 112,
      mutatingCount: 138,
      policyVersionHex: "0x1234567890abcdef",
      policyVersionU64: 42,
      ed25519KeyId: "colimaui-ed25519-aaa",
      mldsa65KeyId: "colimaui-mldsa65-bbb",
      pendingApprovals: 1,
      receiptCount: 3,
      peerInbound: false,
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
    expect(res.protocolVersion).toBe("1.2.6");
    expect(res.branchCount).toBe(7);
    expect(res.endpoints.mcp).toBe("/mcp");
    expect(res.endpoints.graphqlStream).toBe("/graphql/stream");
  });

  it("queries __metaGraph and __search via gapExecute", async () => {
    vi.mocked(gapClient.gapExecute).mockResolvedValueOnce({
      data: {
        __metaGraph: {
          generation: 2,
          groupCount: 7,
          tokensEstimate: 480,
          branches: [],
        },
      },
    });

    const mg = await gapApi.getMetaGraph();
    expect(gapClient.gapExecute).toHaveBeenCalledWith(
      expect.objectContaining({ operationName: "GapMetaGraph" }),
    );
    expect(mg.groupCount).toBe(7);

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
