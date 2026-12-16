import {
  gapDecide,
  gapExecute,
  gapOp,
  type DecisionBatchView,
  type DecisionQuestionInput,
  type GapExecuteRequest,
  type GapExecuteResponse,
} from "./gapClient";

export type {
  DecideBatchRequest,
  DecisionAnswerView,
  DecisionBatchView,
  DecisionCriterionInput,
  DecisionProbabilityView,
  DecisionQuestionInput,
  DecisionQuestionKind,
  DecisionStatus,
  GapErrorView,
  GapExecuteRequest,
  GapExecuteResponse,
} from "./gapClient";

/** Discovery endpoints exposed by the native `GraphProtocol v1.4.0` gateway. */
export interface GapEndpoints {
  graphql: string;
  graphqlStream: string;
  mcp: string;
  a2a: string;
  agUi: string;
  agUiCapabilities: string;
  agentCard: string;
  jwks: string;
}

/** Single GAP v1.4.0 transport door status (`local_ipc`, `offline_lan`, `http_server`). */
export interface GapTransportModeStatus {
  mode: string;
  enabled: boolean;
  bound_endpoint: string | null;
  auxiliary_endpoint: string | null;
  active_connections: number;
}

/** Combined transport mode snapshot emitted by `system.gapTransportStatus`. */
export interface GapTransportModesStatus {
  local_ipc: GapTransportModeStatus;
  offline_lan: GapTransportModeStatus;
  http_server: GapTransportModeStatus;
  active_mode_count: number;
  paired_peers: number;
}

/** RFC 10073 hybrid PQC node identity returned by `system.gapLanIdentity`. */
export interface GapLanIdentity {
  nodeId: string;
  publicKey: string;
  fingerprint: string;
  pairedPeers: number;
  offlineLanEndpoint: string | null;
}

/** Persisted TOFU LAN peer record returned by `system.gapLanPeers`. */
export interface GapLanPeerRecord {
  peerId: string;
  endpoint: string;
  pinnedIp: string | null;
  publicKey: string;
  fingerprint: string;
  trustTier: "T0" | "T1" | "T2" | string;
  status: string;
  pairedAt: string;
  promotedAt: string | null;
  lastVerifiedAt: string | null;
  driftDetectedAt: string | null;
}

/** Signed short-lived `gap-pair://v1/...` QR pairing URI response. */
export interface GapLanQrToken {
  qrUri: string;
  peerId: string;
  endpoint: string;
  expiresAtUnixMs: number;
}

/** Input payload for `gapApi.setTransportModes`. */
export interface GapSetTransportModesInput {
  localIpcEnabled?: boolean;
  localIpcSocket?: string;
  offlineLanEnabled?: boolean;
  offlineLanListen?: string;
  offlineLanCidrs?: string[];
}

/** Gateway status summary returned by `system.gapStatus`. */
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
  peerInbound: boolean;
  snapshotCacheHit?: boolean;
  responseCacheEnabled?: boolean;
  operationCacheEnabled?: boolean;
  preParseResponseCache?: boolean;
  ipcFraming?: string;
  ipcSocketPath?: string | null;
  transportModes?: GapTransportModesStatus;
  warnings: string[];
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
  specHash?: string;
  pinnedDescHash?: string;
}

/** L0 MetaGraph catalog summary returned by `Query.__metaGraph`. */
export interface GapMetaGraph {
  generation: number;
  branchSetHash: string;
  groupCount: number;
  tokensEstimate: number;
  branches: GapMetaBranch[];
}

/** Ranked operation match returned by `Query.__search`. */
export interface GapSearchHit {
  id: string;
  branch: string;
  kind: string;
  sideEffect: string;
  trust: string;
  description: string;
  skeleton: string;
  score: number;
  path?: string;
  group?: string | null;
}

/** Search payload returned by `Query.__search`. */
export interface GapSearchResult {
  query: string;
  abstained?: boolean;
  totalHits: number;
  tokensEstimate: number;
  hits: GapSearchHit[];
}

/** Pre-flight GraphQL/Cedar cost & policy explain report from `Query.gap.explain`. */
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
  pushdowns?: string[];
  plan?: unknown;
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
export type GapExecutePayload = GapExecuteRequest;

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

/** Response returned after approving or denying a pending GAP mutation. */
export interface GapApprovalDecisionResponse {
  approval?: PendingApprovalItem;
  executionResult?: GapExecuteResponse | unknown | null;
  execution?: GapExecuteResponse | null;
  id?: string;
  state?: string;
  status?: string;
  approvalSignatureHash?: string | null;
  error?: { code?: string; message?: string } | null;
  [key: string]: unknown;
}

const META_GRAPH_QUERY = `query GapMetaGraph {
  __metaGraph {
    generation
    groupCount
    tokensEstimate
    branches {
      id
      protocol
      trust
      status
      synopsis
      nodeCategories
      edgePredicates
      operationCount
      readOnlyCount
      mutatingCount
    }
  }
}`;

const SEARCH_QUERY = `query GapSearch($q: String!, $first: Int) {
  __search(query: $q, first: $first) {
    tokensEstimate
    abstained
    hits {
      score
      kind
      name
      path
      branch
      group
      description
      sdl
      sideEffect
      trust
    }
  }
}`;

const EXPLAIN_QUERY = `query GapExplain($doc: String!, $vars: JSON) {
  gap {
    explain(document: $doc, variables: $vars) {
      plan
      branchesTouched
      estimatedCost
      pushdowns
      warnings
    }
  }
}`;

const DECIDE_APPROVAL_MUTATION = `mutation GapDecideApproval($taskId: ID!, $approvalId: ID!, $decision: ApprovalDecision!, $note: String) {
  gap {
    decideApproval(taskId: $taskId, approvalId: $approvalId, decision: $decision, note: $note) {
      id
      state
      pendingApproval {
        id
        action
        summary
        sideEffect
        expiresAt
      }
      error {
        code
        message
      }
    }
  }
}`;

function inferOperationKind(doc: string): string {
  const trimmed = doc.trimStart().toLowerCase();
  if (trimmed.startsWith("mutation")) return "mutation";
  if (trimmed.startsWith("subscription")) return "subscription";
  return "query";
}

function mapApprovalTaskNode(raw: unknown): PendingApprovalItem | null {
  if (!raw || typeof raw !== "object") return null;
  const node = raw as Record<string, unknown>;
  if (typeof node.operation === "string" && typeof node.id === "string") {
    return raw as PendingApprovalItem;
  }
  const pa =
    node.pendingApproval && typeof node.pendingApproval === "object"
      ? (node.pendingApproval as Record<string, unknown>)
      : null;
  if (!pa && node.state !== "INPUT_REQUIRED") return null;

  const action = String(pa?.action ?? "");
  const [branchPart] = action.includes(".") ? action.split(".", 1) : ["colima"];
  return {
    id: String(pa?.id ?? node.id ?? ""),
    taskId: String(node.id ?? ""),
    operation: action,
    branch: branchPart || "system",
    sideEffect: String(pa?.sideEffect ?? "IRREVERSIBLE"),
    summary: String(pa?.summary ?? action ?? "Pending four-eyes approval"),
    argsHash: "",
    idempotencyKey: String(node.contextId ?? ""),
    policyVersionHex: "",
    status: pa ? "PENDING" : String(node.state ?? "PENDING"),
    createdAt: String(node.createdAt ?? ""),
    expiresAt: String(pa?.expiresAt ?? ""),
    decidedBy: null,
    decidedAt: null,
    note: null,
    approvalSignatureHash: null,
  };
}

function defaultTransportMode(mode: string): GapTransportModeStatus {
  return {
    mode,
    enabled: false,
    bound_endpoint: null,
    auxiliary_endpoint: null,
    active_connections: 0,
  };
}

function normalizeTransportModes(
  raw?: Partial<GapTransportModesStatus> | null,
): GapTransportModesStatus {
  return {
    local_ipc: raw?.local_ipc ?? defaultTransportMode("local_ipc"),
    offline_lan: raw?.offline_lan ?? defaultTransportMode("offline_lan"),
    http_server: raw?.http_server ?? defaultTransportMode("http_server"),
    active_mode_count: raw?.active_mode_count ?? 0,
    paired_peers: raw?.paired_peers ?? 0,
  };
}

/** Native GraphProtocol (`GAP v1.4.0`) client spanning Tauri IPC (`gap_execute`/`gap_decide`) and `/graphql`. */
export const gapApi = {
  getStatus: async (): Promise<GapStatusSummary> => {
    const raw = await gapOp<Partial<GapStatusSummary>>("query", "gapStatus");
    return {
      protocolVersion: raw?.protocolVersion ?? "1.4.0",
      issuer: raw?.issuer ?? "",
      snapshotGeneration: raw?.snapshotGeneration ?? 0,
      branchSetHash: raw?.branchSetHash ?? "",
      branchCount: raw?.branchCount ?? 0,
      operationCount: raw?.operationCount ?? 0,
      readOnlyCount: raw?.readOnlyCount ?? 0,
      mutatingCount: raw?.mutatingCount ?? 0,
      policyVersionHex: raw?.policyVersionHex ?? "",
      policyVersionU64: raw?.policyVersionU64 ?? 0,
      ed25519KeyId: raw?.ed25519KeyId ?? "",
      mldsa65KeyId: raw?.mldsa65KeyId ?? "",
      pendingApprovals: raw?.pendingApprovals ?? 0,
      receiptCount: raw?.receiptCount ?? 0,
      peerInbound: raw?.peerInbound ?? false,
      snapshotCacheHit: Boolean(raw?.snapshotCacheHit),
      responseCacheEnabled: Boolean(raw?.responseCacheEnabled),
      operationCacheEnabled: Boolean(raw?.operationCacheEnabled),
      preParseResponseCache: Boolean(raw?.preParseResponseCache),
      ipcFraming: raw?.ipcFraming ?? "gapb-v1+ndjson",
      ipcSocketPath: raw?.ipcSocketPath ?? null,
      transportModes: normalizeTransportModes(raw?.transportModes),
      warnings: Array.isArray(raw?.warnings) ? raw.warnings : [],
      endpoints: {
        graphql: raw?.endpoints?.graphql ?? "/graphql",
        graphqlStream: raw?.endpoints?.graphqlStream ?? "/graphql/stream",
        mcp: raw?.endpoints?.mcp ?? "/mcp",
        a2a: raw?.endpoints?.a2a ?? "/a2a",
        agUi: raw?.endpoints?.agUi ?? "/ag-ui",
        agUiCapabilities: raw?.endpoints?.agUiCapabilities ?? "/ag-ui/capabilities",
        agentCard: raw?.endpoints?.agentCard ?? "/.well-known/agent-card.json",
        jwks: raw?.endpoints?.jwks ?? "/.well-known/gap-jwks.json",
      },
    };
  },

  getMetaGraph: async (): Promise<GapMetaGraph> => {
    const resp = await gapExecute({
      query: META_GRAPH_QUERY,
      operationName: "GapMetaGraph",
    });
    if (resp.errors && resp.errors.length > 0) {
      throw new Error(resp.errors[0]?.message ?? "Failed to query __metaGraph");
    }
    const mg = (resp.data as { __metaGraph?: Partial<GapMetaGraph> } | undefined)
      ?.__metaGraph;
    return {
      generation: mg?.generation ?? 0,
      branchSetHash: mg?.branchSetHash ?? "",
      groupCount: mg?.groupCount ?? 0,
      tokensEstimate: mg?.tokensEstimate ?? 0,
      branches: Array.isArray(mg?.branches) ? mg.branches : [],
    };
  },

  search: async (query: string, limit = 8): Promise<GapSearchResult> => {
    const resp = await gapExecute({
      query: SEARCH_QUERY,
      operationName: "GapSearch",
      variables: { q: query, first: limit },
    });
    if (resp.errors && resp.errors.length > 0) {
      throw new Error(resp.errors[0]?.message ?? "Failed to query __search");
    }
    const raw = (
      resp.data as
        | {
            __search?: {
              tokensEstimate?: number;
              abstained?: boolean;
              hits?: Array<{
                score?: number;
                kind?: string;
                name?: string;
                path?: string;
                branch?: string;
                group?: string | null;
                description?: string;
                sdl?: string;
                sideEffect?: string | null;
                trust?: string;
              }>;
            };
          }
        | undefined
    )?.__search;

    const hits: GapSearchHit[] = (raw?.hits ?? []).map((h) => ({
      id: h.name ?? h.path ?? "",
      branch: h.branch ?? "",
      kind: h.kind ?? "OPERATION",
      sideEffect: h.sideEffect ?? "NONE",
      trust: h.trust ?? "T0",
      description: h.description ?? "",
      skeleton: h.sdl ?? h.name ?? "",
      score: typeof h.score === "number" ? h.score : 0,
      path: h.path,
      group: h.group ?? null,
    }));

    return {
      query,
      abstained: raw?.abstained ?? false,
      totalHits: hits.length,
      tokensEstimate: raw?.tokensEstimate ?? 0,
      hits,
    };
  },

  execute: (payload: GapExecutePayload): Promise<GapExecuteResponse> =>
    gapExecute(payload),

  explain: async (
    query: string,
    variables?: Record<string, unknown>,
  ): Promise<GapExplainReport> => {
    const resp = await gapExecute({
      query: EXPLAIN_QUERY,
      operationName: "GapExplain",
      variables: { doc: query, vars: variables ?? {} },
    });
    if (resp.errors && resp.errors.length > 0) {
      const firstMsg = resp.errors[0]?.message ?? "Failed to explain GraphQL document";
      const builtinMatch = firstMsg.match(
        /built-in discovery\/introspection root field `([^`]+)` is not planned as a branch Fetch/i,
      );
      if (builtinMatch) {
        const rootField = builtinMatch[1] || "__metaGraph";
        return {
          valid: true,
          operationKind: inferOperationKind(query),
          branchesTouched: ["__gateway (built-in)"],
          operations: [rootField],
          estimatedCost: 1,
          maxDepth: 2,
          aliasCount: 0,
          decision: "ALLOW",
          requiresApproval: false,
          warnings: [
            `Built-in gateway discovery/control field \`${rootField}\` executes directly in-process without a branch Fetch plan.`,
          ],
          pushdowns: [rootField],
        };
      }
      throw new Error(firstMsg);
    }
    const raw = (
      resp.data as
        | {
            gap?: {
              explain?: {
                plan?: unknown;
                branchesTouched?: string[];
                estimatedCost?: number;
                pushdowns?: string[];
                warnings?: string[];
              };
            };
          }
        | undefined
    )?.gap?.explain;

    const warnings = Array.isArray(raw?.warnings) ? raw.warnings : [];
    const branchesTouched = Array.isArray(raw?.branchesTouched)
      ? raw.branchesTouched
      : [];
    const pushdowns = Array.isArray(raw?.pushdowns) ? raw.pushdowns : [];
    const planObj =
      raw?.plan && typeof raw.plan === "object"
        ? (raw.plan as Record<string, unknown>)
        : null;

    return {
      valid: warnings.length === 0,
      operationKind: String(planObj?.operationKind ?? inferOperationKind(query)),
      branchesTouched,
      operations: Array.isArray(planObj?.operations)
        ? (planObj.operations as string[])
        : pushdowns,
      estimatedCost: raw?.estimatedCost ?? 0,
      maxDepth: typeof planObj?.maxDepth === "number" ? planObj.maxDepth : 0,
      aliasCount: typeof planObj?.aliasCount === "number" ? planObj.aliasCount : 0,
      decision: String(planObj?.decision ?? "ALLOW"),
      requiresApproval: Boolean(planObj?.requiresApproval ?? false),
      warnings,
      pushdowns,
      plan: raw?.plan,
    };
  },

  decide: (
    state: unknown,
    questions: DecisionQuestionInput[],
  ): Promise<DecisionBatchView> => gapDecide({ state, questions }),

  listReceipts: (limit = 20) =>
    gapOp<StoredReceiptSummary[]>("query", "gapReceipts", { limit }),

  verifyReceipt: (
    receiptJson: string | Record<string, unknown>,
    requirePqc = false,
    expectedPolicyVersion?: string,
  ) => {
    const rawReceipt =
      typeof receiptJson === "string" ? receiptJson : JSON.stringify(receiptJson);
    const expectedPolicy = expectedPolicyVersion?.trim()
      ? expectedPolicyVersion.trim()
      : null;
    return gapOp<ReceiptVerifyReport>("query", "gapVerifyReceipt", {
      receiptJson: rawReceipt,
      requirePqc,
      ...(expectedPolicy ? { expectedPolicyVersion: expectedPolicy } : {}),
    });
  },

  listApprovals: async (): Promise<PendingApprovalItem[]> => {
    const res = await gapOp<
      PendingApprovalItem[] | { pending?: unknown[]; tasks?: unknown[] }
    >("query", "gapApprovals");
    const rawList = Array.isArray(res)
      ? res
      : Array.isArray(res?.pending)
        ? res.pending
        : Array.isArray(res?.tasks)
          ? res.tasks
          : [];
    return rawList
      .map(mapApprovalTaskNode)
      .filter((item): item is PendingApprovalItem => item !== null);
  },

  decideApproval: async (
    approvalId: string,
    decision: "APPROVE" | "DENY" | string,
    note?: string,
    taskId?: string,
  ): Promise<GapApprovalDecisionResponse> => {
    const cleanNote = note?.trim() ? note.trim() : null;
    const normalizedDecision =
      String(decision).trim().toUpperCase() === "DENY" ? "DENY" : "APPROVE";
    const resolvedTaskId = taskId?.trim() || approvalId;
    const resp = await gapExecute({
      query: DECIDE_APPROVAL_MUTATION,
      operationName: "GapDecideApproval",
      variables: {
        taskId: resolvedTaskId,
        approvalId,
        decision: normalizedDecision,
        note: cleanNote,
      },
    });
    if (resp.errors && resp.errors.length > 0) {
      throw new Error(resp.errors[0]?.message ?? "Failed to decide GAP approval");
    }
    const task = (
      resp.data as { gap?: { decideApproval?: Record<string, unknown> } } | undefined
    )?.gap?.decideApproval;
    if (!task) {
      return {
        id: resolvedTaskId,
        status: normalizedDecision === "APPROVE" ? "APPROVED" : "DENIED",
      };
    }
    return {
      ...task,
      status: String(task.state ?? (normalizedDecision === "APPROVE" ? "COMPLETED" : "REJECTED")),
    };
  },

  exportPubkeys: () =>
    gapOp<GatewayPubkeyExport>("query", "gapPubkey"),

  exportProvO: (limit = 20) =>
    gapOp<Record<string, unknown>>("query", "gapProvo", { limit }),

  reloadBranch: (branch = "k8s") =>
    gapOp<Record<string, unknown>>("mutation", "gapReloadBranch", { branch }),

  getTransportStatus: () =>
    gapOp<GapTransportModesStatus>("query", "gapTransportStatus"),

  setTransportModes: (input: GapSetTransportModesInput) =>
    gapOp<GapTransportModesStatus>("mutation", "gapSetTransportModes", { ...input }),

  setPeerInbound: (enabled: boolean) =>
    gapOp<{ peerInbound: boolean; restartRequired: boolean }>(
      "mutation",
      "gapSetPeerInbound",
      { enabled },
    ),

  setResponseCache: (enabled: boolean) =>
    gapOp<{ responseCacheEnabled: boolean; restartRequired: boolean }>(
      "mutation",
      "gapSetResponseCache",
      { enabled },
    ),

  getLanIdentity: () => gapOp<GapLanIdentity>("query", "gapLanIdentity"),

  listLanPeers: async (): Promise<GapLanPeerRecord[]> => {
    const raw = await gapOp<GapLanPeerRecord[]>("query", "gapLanPeers");
    return Array.isArray(raw) ? raw : [];
  },

  issueLanQr: (endpoint: string, targetPublicKey: string, ttlMs?: number) =>
    gapOp<GapLanQrToken>("mutation", "gapLanIssueQr", {
      endpoint,
      targetPublicKey,
      ...(ttlMs !== undefined ? { ttlMs } : {}),
    }),

  acceptLanQr: (qrUri: string, pinnedIp?: string) =>
    gapOp<GapLanPeerRecord>("mutation", "gapLanAcceptQr", {
      qrUri,
      ...(pinnedIp ? { pinnedIp } : {}),
    }),

  promoteLanPeer: (peerId: string) =>
    gapOp<GapLanPeerRecord>("mutation", "gapLanPromotePeer", { peerId }),

  revokeLanPeer: (peerId: string) =>
    gapOp<{
      revoked: boolean;
      peerId: string;
      endpoint: string;
      purgedFingerprint: string;
    }>("mutation", "gapLanRevokePeer", { peerId }),
};
