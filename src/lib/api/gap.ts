import { call } from "./client";

/** Discovery endpoints exposed by the GraphProtocol (GAP v1.2.4) gateway. */
export interface GapEndpoints {
  graphql: string;
  mcpGap: string;
  agUi: string;
  agUiCapabilities: string;
  agentCard: string;
  jwks: string;
}

/** Gateway status summary returned by `gap_status` / `GET /api/gap/status`. */
export interface GapStatusSummary {
  protocolVersion: string;
  issuer: string;
  snapshotGeneration: number;
  branchSetHash: string;
  branchCount: number;
  operationCount: number;
  readOnlyCount: number;
  mutatingCount: number;
  policyVersionHex: string;
  policyVersionU64: number;
  ed25519KeyId: string;
  mldsa65KeyId: string;
  pendingApprovals: number;
  receiptCount: number;
  endpoints: GapEndpoints;
}

/** Single branch metadata entry inside the L0 MetaGraph. */
export interface GapMetaBranch {
  id: string;
  protocol: string;
  trust: string;
  status: string;
  synopsis: string;
  nodeCategories: string[];
  edgePredicates: string[];
  operationCount: number;
  readOnlyCount: number;
  mutatingCount: number;
  specHash: string;
  pinnedDescHash: string;
}

/** L0 MetaGraph catalog summary returned by `gap_metagraph` / `GET /api/gap/metagraph`. */
export interface GapMetaGraph {
  generation: number;
  branchSetHash: string;
  groupCount: number;
  tokensEstimate: number;
  branches: GapMetaBranch[];
}

/** Ranked operation match returned by `gap_search` / `POST /api/gap/search`. */
export interface GapSearchHit {
  id: string;
  branch: string;
  kind: string;
  sideEffect: string;
  trust: string;
  description: string;
  skeleton: string;
  score: number;
}

/** Search payload returned by `gap_search` / `POST /api/gap/search`. */
export interface GapSearchResult {
  query: string;
  totalHits: number;
  tokensEstimate: number;
  hits: GapSearchHit[];
}

/** Pre-flight GraphQL/Cedar cost & policy explain report. */
export interface GapExplainReport {
  valid: boolean;
  operationKind: string;
  branchesTouched: string[];
  operations: string[];
  estimatedCost: number;
  maxDepth: number;
  aliasCount: number;
  decision: string;
  requiresApproval: boolean;
  warnings: string[];
}

/** Stored W3C VC v2.0 hybrid execution receipt summary. */
export interface StoredReceiptSummary {
  id: string;
  requestId: string;
  operation: string;
  decision: string;
  auditSeq: number;
  auditRecordHash: string;
  createdAt: string;
  cryptosuites: string[];
  hasAnchor: boolean;
  receiptJson: Record<string, unknown>;
}

/** Offline cryptographic verification breakdown for a GAP execution receipt. */
export interface ReceiptVerifyReport {
  valid: boolean;
  classicalValid: boolean;
  pqcValid?: boolean | null;
  anchorValid?: boolean | null;
  receiptId?: string | null;
  policyVersionHex?: string | null;
  auditSeq?: number | null;
  error?: string | null;
}

/** Queued irreversible mutation awaiting or resolved by human four-eyes approval. */
export interface PendingApprovalItem {
  id: string;
  taskId: string;
  operation: string;
  branch: string;
  sideEffect: string;
  summary: string;
  argsHash: string;
  idempotencyKey: string;
  policyVersionHex: string;
  status: string;
  createdAt: string;
  expiresAt: string;
  decidedBy?: string | null;
  decidedAt?: string | null;
  note?: string | null;
  approvalSignatureHash?: string | null;
}

/** Gateway public signing keys (Ed25519 + ML-DSA-65 JWKs). */
export interface GatewayPubkeyExport {
  issuer: string;
  ed25519KeyId: string;
  mldsa65KeyId: string;
  ed25519Jwk: Record<string, unknown>;
  mldsa65Jwk: Record<string, unknown>;
  jwks: Record<string, unknown>;
}

/** Request payload for `gapApi.execute`. */
export interface GapExecutePayload {
  query: string;
  variables?: Record<string, unknown>;
  operationName?: string | null;
  includeReceipt?: boolean;
  dryRun?: boolean;
  idempotencyKey?: string | null;
  approvedBy?: string | null;
  approvalId?: string | null;
}

/** GAP metadata extension attached to GraphQL execution responses. */
export interface GapResponseExtension {
  snapshotGeneration?: number;
  policyVersionHex?: string;
  estimatedCost?: number;
  decision?: string;
  receipt?: Record<string, unknown> | null;
  pendingApproval?: PendingApprovalItem | null;
  [key: string]: unknown;
}

/** GraphQL response envelope returned by `gap_execute` / `POST /api/gap/query`. */
export interface GapExecuteResponse {
  data?: unknown;
  errors?: Array<{
    message: string;
    extensions?: Record<string, unknown>;
    [key: string]: unknown;
  }>;
  extensions?: {
    gap?: GapResponseExtension;
    [key: string]: unknown;
  };
}

/** Response returned after approving or denying a pending GAP mutation. */
export interface GapApprovalDecisionResponse {
  approval?: PendingApprovalItem;
  executionResult?: GapExecuteResponse | unknown | null;
  execution?: GapExecuteResponse | null;
  id?: string;
  status?: string;
  approvalSignatureHash?: string | null;
  [key: string]: unknown;
}

/** Typed GraphProtocol (GAP v1.2.4) client spanning Tauri IPC and HTTP routes. */
export const gapApi = {
  getStatus: () =>
    call<GapStatusSummary>(
      "gap_status",
      undefined,
      "GET",
      "/api/gap/status",
    ),

  getMetaGraph: () =>
    call<GapMetaGraph>(
      "gap_metagraph",
      undefined,
      "GET",
      "/api/gap/metagraph",
    ),

  search: (query: string, limit = 8) =>
    call<GapSearchResult>(
      "gap_search",
      { query, limit },
      "POST",
      "/api/gap/search",
      undefined,
      { query, limit },
    ),

  execute: (payload: GapExecutePayload) => {
    const normalized = {
      query: payload.query,
      variables: payload.variables ?? {},
      operationName: payload.operationName ?? null,
      includeReceipt: payload.includeReceipt ?? false,
      dryRun: payload.dryRun ?? false,
      idempotencyKey: payload.idempotencyKey ?? null,
      approvedBy: payload.approvedBy ?? null,
      approvalId: payload.approvalId ?? null,
    };
    return call<GapExecuteResponse>(
      "gap_execute",
      {
        query: normalized.query,
        variables: normalized.variables,
        operationName: normalized.operationName,
        includeReceipt: normalized.includeReceipt,
        dryRun: normalized.dryRun,
        idempotencyKey: normalized.idempotencyKey,
        approvedBy: normalized.approvedBy,
        approvalId: normalized.approvalId,
      },
      "POST",
      "/api/gap/query",
      undefined,
      normalized,
    );
  },

  explain: (query: string, variables?: Record<string, unknown>) =>
    call<GapExplainReport>(
      "gap_explain",
      { query, variables: variables ?? {} },
      "POST",
      "/api/gap/explain",
      undefined,
      { query, variables: variables ?? {} },
    ),

  listReceipts: (limit = 20) =>
    call<StoredReceiptSummary[]>(
      "gap_list_receipts",
      { limit },
      "GET",
      "/api/gap/receipts",
      { limit: String(limit) },
    ),

  verifyReceipt: (
    receiptJson: string | Record<string, unknown>,
    requirePqc = false,
    expectedPolicyVersion?: string,
  ) => {
    const rawReceipt =
      typeof receiptJson === "string"
        ? receiptJson
        : JSON.stringify(receiptJson);
    const expectedPolicy = expectedPolicyVersion?.trim()
      ? expectedPolicyVersion.trim()
      : null;
    return call<ReceiptVerifyReport>(
      "gap_verify_receipt",
      {
        receiptJson: rawReceipt,
        requirePqc,
        expectedPolicyVersion: expectedPolicy,
      },
      "POST",
      "/api/gap/receipts/verify",
      undefined,
      {
        receiptJson: rawReceipt,
        requirePqc,
        expectedPolicyVersion: expectedPolicy,
      },
    );
  },

  listApprovals: () =>
    call<PendingApprovalItem[]>(
      "gap_list_approvals",
      undefined,
      "GET",
      "/api/gap/approvals",
    ),

  decideApproval: (
    approvalId: string,
    decision: "APPROVE" | "DENY" | string,
    note?: string,
  ) => {
    const cleanNote = note?.trim() ? note.trim() : null;
    return call<GapApprovalDecisionResponse>(
      "gap_decide_approval",
      {
        approvalId,
        decision,
        note: cleanNote,
      },
      "POST",
      "/api/gap/approvals/decide",
      undefined,
      {
        approvalId,
        decision,
        note: cleanNote,
      },
    );
  },

  exportPubkeys: () =>
    call<GatewayPubkeyExport>(
      "gap_export_pubkey",
      undefined,
      "GET",
      "/api/gap/pubkey",
    ),

  exportProvO: (limit = 20) =>
    call<Record<string, unknown>>(
      "gap_export_provo",
      { limit },
      "GET",
      "/api/gap/provo",
      { limit: String(limit) },
    ),
};
