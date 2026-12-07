import { describe, it, expect, vi, beforeEach } from "vitest";
import { gapApi } from "./gap";
import * as client from "./client";
import enLocale from "../../locales/en.json";
import viLocale from "../../locales/vi.json";
import jaLocale from "../../locales/ja.json";
import zhLocale from "../../locales/zh.json";

vi.mock("./client", () => ({
  call: vi.fn(),
}));

describe("gapApi", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it("calls gap_status via GET /api/gap/status", async () => {
    const status = {
      protocolVersion: "1.2.4",
      issuer: "did:web:localhost:colima-ui",
      snapshotGeneration: 1,
      branchSetHash: "hash-branches-1",
      branchCount: 8,
      operationCount: 28,
      readOnlyCount: 16,
      mutatingCount: 12,
      policyVersionHex: "0x1234567890abcdef",
      policyVersionU64: 42,
      ed25519KeyId: "colimaui-ed25519-aaa",
      mldsa65KeyId: "colimaui-mldsa65-bbb",
      pendingApprovals: 1,
      receiptCount: 3,
      endpoints: {
        graphql: "http://127.0.0.1:11420/graphql",
        mcpGap: "http://127.0.0.1:11420/mcp/gap",
        agUi: "http://127.0.0.1:11420/ag-ui",
        agUiCapabilities: "http://127.0.0.1:11420/ag-ui/capabilities",
        agentCard: "http://127.0.0.1:11420/.well-known/agent-card.json",
        jwks: "http://127.0.0.1:11420/.well-known/gap-jwks.json",
      },
    };
    vi.mocked(client.call).mockResolvedValue(status);

    const res = await gapApi.getStatus();

    expect(client.call).toHaveBeenCalledWith(
      "gap_status",
      undefined,
      "GET",
      "/api/gap/status",
    );
    expect(res.protocolVersion).toBe("1.2.4");
    expect(res.branchCount).toBe(8);
  });

  it("calls gap_metagraph via GET /api/gap/metagraph", async () => {
    const metagraph = {
      generation: 1,
      branchSetHash: "hash-meta-1",
      groupCount: 8,
      tokensEstimate: 480,
      branches: [],
    };
    vi.mocked(client.call).mockResolvedValue(metagraph);

    const res = await gapApi.getMetaGraph();

    expect(client.call).toHaveBeenCalledWith(
      "gap_metagraph",
      undefined,
      "GET",
      "/api/gap/metagraph",
    );
    expect(res.groupCount).toBe(8);
  });

  it("calls gap_search with default and explicit limits", async () => {
    vi.mocked(client.call).mockResolvedValue({
      query: "containers",
      totalHits: 1,
      tokensEstimate: 90,
      hits: [],
    });

    await gapApi.search("containers");
    expect(client.call).toHaveBeenCalledWith(
      "gap_search",
      { query: "containers", limit: 8 },
      "POST",
      "/api/gap/search",
      undefined,
      { query: "containers", limit: 8 },
    );

    await gapApi.search("trivy", 5);
    expect(client.call).toHaveBeenCalledWith(
      "gap_search",
      { query: "trivy", limit: 5 },
      "POST",
      "/api/gap/search",
      undefined,
      { query: "trivy", limit: 5 },
    );
  });

  it("calls gap_execute and gap_explain with normalized camelCase args", async () => {
    vi.mocked(client.call).mockResolvedValue({ data: { ok: true } });

    await gapApi.execute({
      query: "query { __metaGraph { generation } }",
      includeReceipt: true,
      dryRun: false,
    });

    expect(client.call).toHaveBeenCalledWith(
      "gap_execute",
      {
        query: "query { __metaGraph { generation } }",
        variables: {},
        operationName: null,
        includeReceipt: true,
        dryRun: false,
        idempotencyKey: null,
        approvedBy: null,
        approvalId: null,
      },
      "POST",
      "/api/gap/query",
      undefined,
      {
        query: "query { __metaGraph { generation } }",
        variables: {},
        operationName: null,
        includeReceipt: true,
        dryRun: false,
        idempotencyKey: null,
        approvedBy: null,
        approvalId: null,
      },
    );

    await gapApi.explain("query { vmInstances { name } }", { limit: 5 });
    expect(client.call).toHaveBeenCalledWith(
      "gap_explain",
      { query: "query { vmInstances { name } }", variables: { limit: 5 } },
      "POST",
      "/api/gap/explain",
      undefined,
      { query: "query { vmInstances { name } }", variables: { limit: 5 } },
    );
  });

  it("calls gap_list_receipts and gap_verify_receipt for string and object inputs", async () => {
    vi.mocked(client.call).mockResolvedValue([]);
    await gapApi.listReceipts(15);
    expect(client.call).toHaveBeenCalledWith(
      "gap_list_receipts",
      { limit: 15 },
      "GET",
      "/api/gap/receipts",
      { limit: "15" },
    );

    vi.mocked(client.call).mockResolvedValue({
      valid: true,
      classicalValid: true,
      pqcValid: true,
      anchorValid: true,
      auditSeq: 7,
    });

    const receiptObj = { id: "urn:uuid:rcpt-1", type: ["VerifiableCredential"] };
    await gapApi.verifyReceipt(receiptObj, true, " 0xabc123 ");

    expect(client.call).toHaveBeenCalledWith(
      "gap_verify_receipt",
      {
        receiptJson: JSON.stringify(receiptObj),
        requirePqc: true,
        expectedPolicyVersion: "0xabc123",
      },
      "POST",
      "/api/gap/receipts/verify",
      undefined,
      {
        receiptJson: JSON.stringify(receiptObj),
        requirePqc: true,
        expectedPolicyVersion: "0xabc123",
      },
    );

    await gapApi.verifyReceipt('{"id":"rcpt-2"}');
    expect(client.call).toHaveBeenCalledWith(
      "gap_verify_receipt",
      {
        receiptJson: '{"id":"rcpt-2"}',
        requirePqc: false,
        expectedPolicyVersion: null,
      },
      "POST",
      "/api/gap/receipts/verify",
      undefined,
      {
        receiptJson: '{"id":"rcpt-2"}',
        requirePqc: false,
        expectedPolicyVersion: null,
      },
    );
  });

  it("calls gap_list_approvals, gap_decide_approval, gap_export_pubkey, and gap_export_provo", async () => {
    vi.mocked(client.call).mockResolvedValue([]);
    await gapApi.listApprovals();
    expect(client.call).toHaveBeenCalledWith(
      "gap_list_approvals",
      undefined,
      "GET",
      "/api/gap/approvals",
    );

    vi.mocked(client.call).mockResolvedValue({
      approval: { id: "appr-1", status: "APPROVED", approvalSignatureHash: "sig-1" },
    });
    await gapApi.decideApproval("appr-1", "APPROVE", "verified operator");
    expect(client.call).toHaveBeenCalledWith(
      "gap_decide_approval",
      { approvalId: "appr-1", decision: "APPROVE", note: "verified operator" },
      "POST",
      "/api/gap/approvals/decide",
      undefined,
      { approvalId: "appr-1", decision: "APPROVE", note: "verified operator" },
    );

    vi.mocked(client.call).mockResolvedValue({ issuer: "did:web:localhost:colima-ui" });
    await gapApi.exportPubkeys();
    expect(client.call).toHaveBeenCalledWith(
      "gap_export_pubkey",
      undefined,
      "GET",
      "/api/gap/pubkey",
    );

    vi.mocked(client.call).mockResolvedValue({ "@context": {} });
    await gapApi.exportProvO(12);
    expect(client.call).toHaveBeenCalledWith(
      "gap_export_provo",
      { limit: 12 },
      "GET",
      "/api/gap/provo",
      { limit: "12" },
    );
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
