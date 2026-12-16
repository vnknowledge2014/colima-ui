<script lang="ts">
  import { untrack } from "svelte";
  import {
    gapApi,
    type GapApprovalDecisionResponse,
    type GapExecuteResponse,
    type GapExplainReport,
    type GapLanIdentity,
    type GapLanPeerRecord,
    type GapLanQrToken,
    type GapMetaBranch,
    type GapMetaGraph,
    type GapSearchHit,
    type GapSearchResult,
    type GapStatusSummary,
    type GapTransportModesStatus,
    type PendingApprovalItem,
    type ReceiptVerifyReport,
    type StoredReceiptSummary,
  } from "../../lib/api/gap";
  import { globalToast } from "../../lib/globalToast";
  import { t } from "../../lib/i18n.svelte";
  import Icon from "../Icon.svelte";

  export type GapExplorerTab =
    | "playground"
    | "approvals"
    | "receipts"
    | "mesh"
    | "clients";

  interface Props {
    open?: boolean;
    initialTab?: GapExplorerTab;
    onClose: () => void;
  }

  let { open = false, initialTab = "playground", onClose }: Props = $props();

  const PRESETS = {
    metagraph: `query MetaGraphSummary {
  __metaGraph {
    generation
    groupCount
    tokensEstimate
    branches {
      id
      protocol
      trust
      status
      operationCount
    }
  }
}`,
    traverse: `query LiveContainersSnapshot {
  containers(input: { all: true }) {
    ok
    data
  }
}`,
    resolve: `query ResolveContainerIntent {
  gap {
    resolve(
      intent: "list running containers and inspect images"
      constraints: { maxSideEffect: NONE, maxCandidates: 5 }
    ) {
      outcome
      abstentionReason
      router
      tokensEstimate
      candidates {
        operation {
          id
          branch
          kind
        }
        score
        sideEffect
        skeleton
      }
    }
  }
}`,
    decide: `query System1SafetyDecide {
  gap {
    decide(
      input: {
        state: { cpuPct: 92, restartCount: 6, healthy: false }
        questions: [
          {
            key: "restart_ok"
            kind: NOUL
            instructions: "Should the container be restarted safely?"
          }
        ]
      }
    ) {
      status
      model
      router
      inputTokens
      outputTokens
      answers {
        key
        kind
        noul
        yes
        confidence
      }
    }
  }
}`,
  } as const;

  let activeTab = $state<GapExplorerTab>("playground");
  let status = $state<GapStatusSummary | null>(null);
  let metaGraph = $state<GapMetaGraph | null>(null);
  let loadingOverview = $state(false);
  let modalError = $state("");

  // Tab 1: Playground
  let searchQuery = $state("");
  let searching = $state(false);
  let searchResult = $state<GapSearchResult | null>(null);
  let queryText = $state<string>(PRESETS.metagraph);
  let includeReceipt = $state(false);
  let explaining = $state(false);
  let executing = $state(false);
  let explainReport = $state<GapExplainReport | null>(null);
  let executeResult = $state<GapExecuteResponse | null>(null);
  let playgroundError = $state("");

  // Tab 2: Approvals
  let approvals = $state<PendingApprovalItem[]>([]);
  let loadingApprovals = $state(false);
  let approvalNotes = $state<Record<string, string>>({});
  let decidingId = $state<string | null>(null);
  let lastApprovalSignature = $state<Record<string, string>>({});
  let approvalsError = $state("");

  // Tab 3: Receipts & Verifier
  let receipts = $state<StoredReceiptSummary[]>([]);
  let loadingReceipts = $state(false);
  let selectedReceiptId = $state<string | null>(null);
  let verifierInput = $state("");
  let expectedPolicy = $state("");
  let requirePqc = $state(false);
  let verifying = $state(false);
  let verifyReport = $state<ReceiptVerifyReport | null>(null);
  let receiptsError = $state("");
  let exporting = $state(false);
  let exportPreviewTitle = $state("");
  let exportPreviewJson = $state("");

  // Tab 4: Mesh & LAN
  let transportModes = $state<GapTransportModesStatus | null>(null);
  let lanIdentity = $state<GapLanIdentity | null>(null);
  let lanPeers = $state<GapLanPeerRecord[]>([]);
  let loadingMesh = $state(false);
  let meshBusy = $state(false);
  let meshError = $state("");
  let lanListenInput = $state("127.0.0.1:4443");
  let acceptQrInput = $state("");
  let acceptPinnedIp = $state("");
  let issueEndpointInput = $state("lan+pqc://127.0.0.1:4443");
  let issueTargetPkInput = $state("");
  let issuedQr = $state<GapLanQrToken | null>(null);

  const pendingCount = $derived(
    approvals.filter((a) => (a.status || "").toUpperCase() === "PENDING").length ||
      status?.pendingApprovals ||
      0,
  );

  const policyCostGapExt = $derived(executeResult?.extensions?.gap ?? null);
  const gapCostSummary = $derived.by(() => {
    const ext = policyCostGapExt as
      | {
          cost?: { actual?: number; planned?: number };
          estimatedCost?: number;
          decision?: string;
          policyVersionHex?: string;
          generation?: number;
        }
      | null;
    if (!ext) return null;
    const actualCost =
      typeof ext.cost?.actual === "number"
        ? ext.cost.actual
        : typeof ext.estimatedCost === "number"
          ? ext.estimatedCost
          : null;
    const plannedCost =
      typeof ext.cost?.planned === "number" ? ext.cost.planned : null;
    const decision =
      ext.decision ??
      (executeResult?.errors && executeResult.errors.length > 0
        ? "DENY"
        : "ALLOW");
    const policyVersionHex =
      ext.policyVersionHex ?? status?.policyVersionHex ?? null;
    const generation =
      typeof ext.generation === "number"
        ? ext.generation
        : metaGraph?.generation ?? status?.snapshotGeneration ?? null;
    return {
      actualCost,
      plannedCost,
      decision,
      policyVersionHex,
      generation,
    };
  });
  const totalMetaOps = $derived(
    metaGraph?.branches?.reduce(
      (sum, b) =>
        sum + (typeof b.operationCount === "number" ? b.operationCount : 0),
      0,
    ) ||
      status?.operationCount ||
      metaGraph?.groupCount ||
      0,
  );
  const executedReceipt = $derived(
    (executeResult?.extensions?.executionReceipt as
      | Record<string, unknown>
      | undefined) ??
      (executeResult?.extensions?.receipt as
        | Record<string, unknown>
        | undefined) ??
      policyCostGapExt?.receipt ??
      null,
  );
  const pendingApprovalExt = $derived(policyCostGapExt?.pendingApproval ?? null);

  const resolvedEndpoints = $derived({
    graphql: status?.endpoints?.graphql ?? "http://127.0.0.1:11420/graphql",
    graphqlStream:
      status?.endpoints?.graphqlStream ?? "http://127.0.0.1:11420/graphql/stream",
    mcp: status?.endpoints?.mcp ?? "http://127.0.0.1:11420/mcp",
    a2a: status?.endpoints?.a2a ?? "http://127.0.0.1:11420/a2a",
    agUi: status?.endpoints?.agUi ?? "http://127.0.0.1:11420/ag-ui",
    agUiCapabilities:
      status?.endpoints?.agUiCapabilities ??
      "http://127.0.0.1:11420/ag-ui/capabilities",
    agentCard:
      status?.endpoints?.agentCard ??
      "http://127.0.0.1:11420/.well-known/agent-card.json",
    jwks:
      status?.endpoints?.jwks ??
      "http://127.0.0.1:11420/.well-known/gap-jwks.json",
  });

  const clientConfigs = $derived([
    {
      id: "stdio-mcp",
      title: t("gap.clients.stdio_mcp_title", {
        default: "Stdio MCP (`cui mcp`)",
      }),
      desc: t("gap.clients.stdio_mcp_desc", {
        default:
          "5 static meta-tools (<= 1,200 tokens) for Claude Desktop, Cursor, and MCP hosts.",
      }),
      snippet: JSON.stringify(
        {
          mcpServers: {
            "colima-ui": {
              command: "cui",
              args: ["mcp"],
            },
          },
        },
        null,
        2,
      ),
    },
    {
      id: "http-mcp",
      title: t("gap.clients.http_mcp_title", {
        default: "HTTP MCP 2026-07-28 (/mcp)",
      }),
      desc: t("gap.clients.http_mcp_desc", {
        default:
          "Stateless streamable HTTP MCP endpoint with TTL & cache-scope metadata.",
      }),
      snippet: [
        `curl -sS -X POST "${resolvedEndpoints.mcp}" \\`,
        `  -H "Content-Type: application/json" \\`,
        `  -H "Accept: application/json, text/event-stream" \\`,
        `  -H "Authorization: Bearer $COLIMA_API_TOKEN" \\`,
        `  -H "MCP-Protocol-Version: 2026-07-28" \\`,
        `  -H "MCP-Method: tools/list" \\`,
        `  -d '{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}}}}'`,
      ].join("\n"),
    },
    {
      id: "graphql",
      title: t("gap.clients.graphql_title", {
        default: "GraphQL / GAP-QL (/graphql · /graphql/stream)",
      }),
      desc: t("gap.clients.graphql_desc", {
        default:
          "Direct GraphQL queries, mutations, and live SSE subscriptions with opt-in W3C VC v2.0 receipts.",
      }),
      snippet: [
        `curl -sS -X POST "${resolvedEndpoints.graphql}" \\`,
        `  -H "Content-Type: application/json" \\`,
        `  -H "Authorization: Bearer $COLIMA_API_TOKEN" \\`,
        `  -d '${JSON.stringify({
          query: "query { __metaGraph { generation groupCount tokensEstimate } }",
          extensions: { gap: { features: ["executionReceipt"] } },
        })}'`,
      ].join("\n"),
    },
    {
      id: "ag-ui",
      title: t("gap.clients.agui_title", {
        default: "AG-UI v1.0 SSE (/ag-ui)",
      }),
      desc: t("gap.clients.agui_desc", {
        default:
          "Server-Sent Events agent stream with interrupt/resume for four-eyes approvals.",
      }),
      snippet: [
        `# Capabilities: GET ${resolvedEndpoints.agUiCapabilities}`,
        `curl -N -X POST "${resolvedEndpoints.agUi}" \\`,
        `  -H "Content-Type: application/json" \\`,
        `  -H "Authorization: Bearer $COLIMA_API_TOKEN" \\`,
        `  -d '${JSON.stringify({
          threadId: "gap-thread-1",
          runId: "run-1",
          messages: [
            {
              id: "m1",
              role: "user",
              content: "query { instances { ok data } }",
            },
          ],
        })}'`,
      ].join("\n"),
    },
    {
      id: "a2a",
      title: t("gap.clients.a2a_title", {
        default: "Dual-Mode A2A v1.0 (/a2a · /.well-known/agent-card.json)",
      }),
      desc: t("gap.clients.a2a_desc", {
        default:
          "Accepts deterministic GAP-QL ({ gapql }) and natural-language AI agent goals ({ text }), plus signed AgentCard & JWKS.",
      }),
      snippet: [
        `curl -sS "${resolvedEndpoints.agentCard}"`,
        `curl -sS "${resolvedEndpoints.jwks}"`,
      ].join("\n"),
    },
    {
      id: "cli",
      title: t("gap.clients.cli_title", {
        default: "CLI Receipt Query (cui gap query --receipt)",
      }),
      desc: t("gap.clients.cli_desc", {
        default:
          "Run a single GAP query from the terminal and output its signed hybrid receipt.",
      }),
      snippet: `cui gap query 'query { instances { ok data } }' --receipt --json`,
    },
    {
      id: "uds-ipc",
      title: t("gap.clients.uds_ipc_title", {
        default: "Local UDS IPC (hub.sock · GAP v1.4.0)",
      }),
      desc: t("gap.clients.uds_ipc_desc", {
        default:
          "Zero-copy GAPB v1 binary & NDJSON over Unix domain socket via cui CLI and local processes.",
      }),
      snippet: [
        `# Socket: ${status?.ipcSocketPath ?? "~/.colima-ui/gap/hub.sock"}`,
        `cui gap status`,
        `cui gap modes --ipc on`,
        `cui gap peers`,
      ].join("\n"),
    },
  ]);

  let wasOpen = false;
  $effect(() => {
    if (open && !wasOpen) {
      wasOpen = true;
      untrack(() => {
        activeTab = initialTab;
        modalError = "";
        void loadAll();
      });
    } else if (!open && wasOpen) {
      wasOpen = false;
    }
  });

  function handleWindowKeydown(e: KeyboardEvent) {
    if (open && e.key === "Escape") {
      e.preventDefault();
      onClose();
    }
  }

  async function loadAll() {
    loadingOverview = true;
    modalError = "";
    const [statusRes, metaRes, approvalsRes, receiptsRes] =
      await Promise.allSettled([
        gapApi.getStatus(),
        gapApi.getMetaGraph(),
        gapApi.listApprovals(),
        gapApi.listReceipts(20),
      ]);

    if (statusRes.status === "fulfilled") {
      status = statusRes.value;
      if (statusRes.value.transportModes) {
        transportModes = statusRes.value.transportModes;
      }
    } else {
      modalError = String(statusRes.reason);
    }

    if (metaRes.status === "fulfilled") {
      metaGraph = metaRes.value;
    }

    if (approvalsRes.status === "fulfilled") {
      approvals = approvalsRes.value;
    }

    if (receiptsRes.status === "fulfilled") {
      receipts = receiptsRes.value;
    }

    if (activeTab === "mesh") {
      await refreshMesh();
    }

    loadingOverview = false;
  }

  function openMeshTab() {
    activeTab = "mesh";
    void refreshMesh();
  }

  async function refreshMesh() {
    loadingMesh = true;
    meshError = "";
    try {
      const tasks: [
        Promise<GapTransportModesStatus> | null,
        Promise<GapLanIdentity> | null,
        Promise<GapLanPeerRecord[]> | null,
      ] = [
        typeof gapApi.getTransportStatus === "function"
          ? gapApi.getTransportStatus()
          : null,
        typeof gapApi.getLanIdentity === "function" ? gapApi.getLanIdentity() : null,
        typeof gapApi.listLanPeers === "function" ? gapApi.listLanPeers() : null,
      ];
      const [modesRes, idRes, peersRes] = await Promise.allSettled(
        tasks.map((p) => (p ?? Promise.resolve(null))),
      );
      if (modesRes.status === "fulfilled" && modesRes.value) {
        transportModes = modesRes.value as GapTransportModesStatus;
      }
      if (idRes.status === "fulfilled" && idRes.value) {
        const identity = idRes.value as GapLanIdentity;
        lanIdentity = identity;
        if (identity.offlineLanEndpoint) {
          issueEndpointInput = identity.offlineLanEndpoint;
        }
      } else if (idRes.status === "rejected") {
        meshError = String(idRes.reason);
      }
      if (peersRes.status === "fulfilled" && Array.isArray(peersRes.value)) {
        lanPeers = peersRes.value as GapLanPeerRecord[];
      }
    } catch (e) {
      meshError = String(e);
    } finally {
      loadingMesh = false;
    }
  }

  async function handleToggleTransport(
    mode: "local_ipc" | "offline_lan",
    enabled: boolean,
  ) {
    meshBusy = true;
    meshError = "";
    try {
      const payload =
        mode === "local_ipc"
          ? { localIpcEnabled: enabled }
          : {
              offlineLanEnabled: enabled,
              ...(enabled && lanListenInput.trim()
                ? { offlineLanListen: lanListenInput.trim() }
                : {}),
            };
      transportModes = await gapApi.setTransportModes(payload);
      if (status) {
        status = { ...status, transportModes };
      }
      globalToast(
        "success",
        t("gap.mesh.lan_toggled_toast", {
          default: "Updated GAP transport modes",
        }),
      );
      await refreshMesh();
    } catch (e) {
      meshError = String(e);
      globalToast("error", String(e));
    } finally {
      meshBusy = false;
    }
  }

  async function handleAcceptQr() {
    const uri = acceptQrInput.trim();
    if (!uri) return;
    meshBusy = true;
    meshError = "";
    try {
      const peer = await gapApi.acceptLanQr(
        uri,
        acceptPinnedIp.trim() || undefined,
      );
      acceptQrInput = "";
      acceptPinnedIp = "";
      globalToast(
        "success",
        t("gap.mesh.qr_accepted_toast", {
          default: "Paired LAN peer {id} (T2 quarantine)",
          id: peer.peerId,
        }),
      );
      await refreshMesh();
    } catch (e) {
      meshError = String(e);
      globalToast("error", String(e));
    } finally {
      meshBusy = false;
    }
  }

  async function handleIssueQr() {
    const endpoint = issueEndpointInput.trim();
    const targetPk = issueTargetPkInput.trim();
    if (!endpoint || !targetPk) return;
    meshBusy = true;
    meshError = "";
    try {
      issuedQr = await gapApi.issueLanQr(endpoint, targetPk);
    } catch (e) {
      meshError = String(e);
      globalToast("error", String(e));
    } finally {
      meshBusy = false;
    }
  }

  async function handlePromotePeer(peerId: string) {
    meshBusy = true;
    meshError = "";
    try {
      await gapApi.promoteLanPeer(peerId);
      globalToast(
        "success",
        t("gap.mesh.peer_promoted_toast", {
          default: "Promoted peer {id} to T1",
          id: peerId,
        }),
      );
      await refreshMesh();
    } catch (e) {
      meshError = String(e);
      globalToast("error", String(e));
    } finally {
      meshBusy = false;
    }
  }

  async function handleRevokePeer(peerId: string) {
    meshBusy = true;
    meshError = "";
    try {
      await gapApi.revokeLanPeer(peerId);
      globalToast(
        "success",
        t("gap.mesh.peer_revoked_toast", {
          default: "Revoked peer {id} and purged pinned key",
          id: peerId,
        }),
      );
      await refreshMesh();
    } catch (e) {
      meshError = String(e);
      globalToast("error", String(e));
    } finally {
      meshBusy = false;
    }
  }

  async function runSearch(overrideQuery?: string) {
    const q = (overrideQuery ?? searchQuery).trim();
    if (!q) return;
    if (overrideQuery !== undefined) {
      searchQuery = overrideQuery;
    }
    searching = true;
    playgroundError = "";
    try {
      searchResult = await gapApi.search(q, 8);
    } catch (e) {
      playgroundError = String(e);
    } finally {
      searching = false;
    }
  }

  function buildQueryFromHit(hit: GapSearchHit): string {
    const sk = (hit.skeleton || "").trim();
    if (!sk) return `query { ${hit.id} }`;
    if (sk.startsWith("query") || sk.startsWith("mutation")) return sk;
    if ((hit.kind || "").toUpperCase() === "MUTATION") {
      return `mutation {\n  ${sk}\n}`;
    }
    return `query {\n  ${sk}\n}`;
  }

  function applyPreset(key: keyof typeof PRESETS) {
    queryText = PRESETS[key];
    playgroundError = "";
    explainReport = null;
  }

  function selectBranch(branch: GapMetaBranch) {
    void runSearch(branch.id);
  }

  async function handleExplain() {
    if (!queryText.trim()) return;
    explaining = true;
    playgroundError = "";
    try {
      explainReport = await gapApi.explain(queryText);
    } catch (e) {
      playgroundError = String(e);
      explainReport = null;
    } finally {
      explaining = false;
    }
  }

  async function handleExecute() {
    if (!queryText.trim()) return;
    executing = true;
    playgroundError = "";
    try {
      const res = await gapApi.execute({
        query: queryText,
        includeReceipt,
      });
      executeResult = res;
      if (
        includeReceipt ||
        res?.extensions?.executionReceipt ||
        res?.extensions?.receipt ||
        res?.extensions?.gap?.receipt
      ) {
        await refreshReceipts();
      }
      if (res?.extensions?.gap?.pendingApproval) {
        await refreshApprovals();
      }
      void gapApi
        .getStatus()
        .then((s) => {
          status = s;
        })
        .catch(() => {
          // Status refresh is best-effort after query execution.
        });
    } catch (e) {
      playgroundError = String(e);
    } finally {
      executing = false;
    }
  }

  function inspectExecutedReceipt() {
    if (!executedReceipt) return;
    verifierInput = JSON.stringify(executedReceipt, null, 2);
    verifyReport = null;
    receiptsError = "";
    activeTab = "receipts";
  }

  async function refreshApprovals() {
    loadingApprovals = true;
    approvalsError = "";
    try {
      approvals = await gapApi.listApprovals();
    } catch (e) {
      approvalsError = String(e);
    } finally {
      loadingApprovals = false;
    }
  }

  function extractSignatureHash(
    res: GapApprovalDecisionResponse,
    approvalId: string,
  ): string | null {
    const hash =
      res.approval?.approvalSignatureHash ?? res.approvalSignatureHash ?? null;
    if (hash) return hash;
    const found = approvals.find((a) => a.id === approvalId);
    return found?.approvalSignatureHash ?? null;
  }

  async function handleDecideApproval(
    item: PendingApprovalItem,
    decision: "APPROVE" | "DENY",
  ) {
    decidingId = item.id;
    approvalsError = "";
    try {
      const note = approvalNotes[item.id];
      const res = await gapApi.decideApproval(item.id, decision, note, item.taskId);
      const sigHash = extractSignatureHash(res, item.id);
      if (sigHash) {
        lastApprovalSignature = {
          ...lastApprovalSignature,
          [item.id]: sigHash,
        };
      }
      const updated = res.approval;
      if (updated && updated.id) {
        approvals = approvals.map((a) => (a.id === updated.id ? updated : a));
      } else {
        approvals = approvals.map((a) =>
          a.id === item.id
            ? {
                ...a,
                status: decision === "APPROVE" ? "APPROVED" : "DENIED",
                note: note ?? a.note ?? null,
                approvalSignatureHash: sigHash ?? a.approvalSignatureHash,
              }
            : a,
        );
      }
      globalToast(
        "success",
        decision === "APPROVE"
          ? t("gap.approvals.approved_toast", {
              default: "Approval recorded ({id})",
              id: item.id,
            })
          : t("gap.approvals.denied_toast", {
              default: "Request denied ({id})",
              id: item.id,
            }),
      );
      await Promise.allSettled([refreshApprovals(), refreshReceipts(), refreshStatus()]);
    } catch (e) {
      approvalsError = String(e);
      globalToast("error", String(e));
    } finally {
      decidingId = null;
    }
  }

  async function refreshStatus() {
    try {
      status = await gapApi.getStatus();
    } catch {
      // Keep previous status snapshot if refresh fails.
    }
  }

  async function refreshReceipts() {
    loadingReceipts = true;
    receiptsError = "";
    try {
      receipts = await gapApi.listReceipts(20);
    } catch (e) {
      receiptsError = String(e);
    } finally {
      loadingReceipts = false;
    }
  }

  function loadReceiptIntoVerifier(item: StoredReceiptSummary) {
    selectedReceiptId = item.id;
    verifierInput = JSON.stringify(item.receiptJson, null, 2);
    verifyReport = null;
    receiptsError = "";
  }

  async function handleVerifyReceipt() {
    const raw = verifierInput.trim();
    if (!raw) return;
    verifying = true;
    receiptsError = "";
    try {
      verifyReport = await gapApi.verifyReceipt(
        raw,
        requirePqc,
        expectedPolicy.trim() || undefined,
      );
    } catch (e) {
      receiptsError = String(e);
      verifyReport = null;
    } finally {
      verifying = false;
    }
  }

  function triggerJsonDownload(filename: string, content: string) {
    if (
      typeof document === "undefined" ||
      typeof URL === "undefined" ||
      typeof URL.createObjectURL !== "function"
    ) {
      return;
    }
    try {
      const blob = new Blob([content], { type: "application/json" });
      const url = URL.createObjectURL(blob);
      const anchor = document.createElement("a");
      anchor.href = url;
      anchor.download = filename;
      document.body.appendChild(anchor);
      anchor.click();
      document.body.removeChild(anchor);
      URL.revokeObjectURL(url);
    } catch {
      // Fallback preview remains visible on screen even if browser blocks download.
    }
  }

  async function handleExportJwks() {
    exporting = true;
    receiptsError = "";
    try {
      const data = await gapApi.exportPubkeys();
      const formatted = JSON.stringify(data, null, 2);
      exportPreviewTitle = "JWKs (Ed25519 + ML-DSA-65)";
      exportPreviewJson = formatted;
      triggerJsonDownload("colimaui-gap-jwks.json", formatted);
      globalToast(
        "success",
        t("gap.receipts.exported_jwks_toast", { default: "Gateway JWKs exported" }),
      );
    } catch (e) {
      receiptsError = String(e);
      globalToast("error", String(e));
    } finally {
      exporting = false;
    }
  }

  async function handleExportProvO() {
    exporting = true;
    receiptsError = "";
    try {
      const data = await gapApi.exportProvO(20);
      const formatted = JSON.stringify(data, null, 2);
      exportPreviewTitle = "W3C PROV-O JSON-LD";
      exportPreviewJson = formatted;
      triggerJsonDownload("colimaui-gap-provo.jsonld", formatted);
      globalToast(
        "success",
        t("gap.receipts.exported_provo_toast", {
          default: "W3C PROV-O provenance exported",
        }),
      );
    } catch (e) {
      receiptsError = String(e);
      globalToast("error", String(e));
    } finally {
      exporting = false;
    }
  }

  async function copyText(text: string, label: string) {
    try {
      if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(text);
      }
      globalToast(
        "success",
        t("gap.copied_toast", {
          default: "Copied {label} to clipboard",
          label,
        }),
      );
    } catch (e) {
      globalToast("error", String(e));
    }
  }

  function shortHash(value: string | null | undefined, len = 12): string {
    if (!value) return "—";
    return value.length > len ? `${value.slice(0, len)}...` : value;
  }

  function formatFlag(val: boolean | null | undefined): string {
    if (val === true) return t("gap.receipts.pass", { default: "PASS" });
    if (val === false) return t("gap.receipts.fail", { default: "FAIL" });
    return t("gap.receipts.not_present", { default: "N/A" });
  }
</script>

<svelte:window onkeydown={handleWindowKeydown} />

{#if open}
  <div
    class="modal-overlay gap-overlay"
    role="presentation"
    onclick={(e) => {
      if (e.target === e.currentTarget) onClose();
    }}
  >
    <div
      class="modal gap-explorer-modal"
      role="dialog"
      aria-modal="true"
      aria-labelledby="gap-explorer-title"
      tabindex="-1"
      onclick={(e) => e.stopPropagation()}
    >
      <div class="modal-header gap-modal-header">
        <div class="gap-title-group">
          <div class="gap-title-row">
            <Icon name="Network" size={18} color="var(--accent-blue)" />
            <h2 id="gap-explorer-title" class="modal-title">
              {t("gap.modal.title", { default: "GraphProtocol Explorer" })}
            </h2>
            <span class="badge gap-badge-blue">
              GAP v{status?.protocolVersion ?? "1.4.0"}
            </span>
            {#if status}
              <span class="badge gap-badge-purple">
                {t("gap.pqc_badge", { default: "ML-DSA-65" })}
              </span>
            {/if}
          </div>
          <p class="gap-modal-subtitle">
            {t("gap.modal.subtitle", {
              default:
                "GAP v1.4.0 Supergraph Playground, Four-Eyes Approvals, PQC Receipt Verifier & Agent Configs",
            })}
          </p>
        </div>
        <div class="gap-header-actions">
          <button
            type="button"
            class="btn btn-ghost gap-btn-sm"
            disabled={loadingOverview}
            onclick={loadAll}
          >
            <Icon name="Refresh" size={14} />
            {t("gap.refresh", { default: "Refresh" })}
          </button>
          <button
            type="button"
            class="btn btn-ghost btn-icon"
            aria-label={t("gap.modal.close", { default: "Close" })}
            onclick={onClose}
          >
            <Icon name="Close" size={16} />
          </button>
        </div>
      </div>

      <!-- 4 Tabs -->
      <div
        class="gap-tabs"
        role="tablist"
        aria-label={t("gap.modal.tabs_label", {
          default: "GraphProtocol Explorer sections",
        })}
      >
        <button
          type="button"
          role="tab"
          aria-selected={activeTab === "playground"}
          class="gap-tab"
          class:active={activeTab === "playground"}
          onclick={() => (activeTab = "playground")}
        >
          <Icon name="Terminal" size={14} />
          <span>{t("gap.modal.tab_playground", { default: "Playground" })}</span>
        </button>

        <button
          type="button"
          role="tab"
          aria-selected={activeTab === "approvals"}
          class="gap-tab"
          class:active={activeTab === "approvals"}
          onclick={() => (activeTab = "approvals")}
        >
          <Icon name="Warning" size={14} />
          <span>{t("gap.modal.tab_approvals", { default: "Approvals" })}</span>
          {#if pendingCount > 0}
            <span class="gap-tab-count">{pendingCount}</span>
          {/if}
        </button>

        <button
          type="button"
          role="tab"
          aria-selected={activeTab === "receipts"}
          class="gap-tab"
          class:active={activeTab === "receipts"}
          onclick={() => (activeTab = "receipts")}
        >
          <Icon name="Shield" size={14} />
          <span>
            {t("gap.modal.tab_receipts", { default: "Receipts & Verifier" })}
          </span>
        </button>

        <button
          type="button"
          role="tab"
          aria-selected={activeTab === "mesh"}
          class="gap-tab"
          class:active={activeTab === "mesh"}
          onclick={openMeshTab}
        >
          <Icon name="Network" size={14} />
          <span>
            {t("gap.modal.tab_mesh", { default: "Mesh & LAN" })}
          </span>
        </button>

        <button
          type="button"
          role="tab"
          aria-selected={activeTab === "clients"}
          class="gap-tab"
          class:active={activeTab === "clients"}
          onclick={() => (activeTab = "clients")}
        >
          <Icon name="Robot" size={14} />
          <span>
            {t("gap.modal.tab_clients", { default: "Agents & Clients" })}
          </span>
        </button>
      </div>

      {#if modalError}
        <div class="gap-alert gap-alert-error" role="alert">
          <Icon name="Warning" size={14} />
          <span>{modalError}</span>
        </div>
      {/if}

      <div class="gap-modal-body">
        {#if activeTab === "playground"}
          <div class="gap-playground">
            <!-- Search Operations -->
            <div class="gap-search-row">
              <input
                type="text"
                class="input"
                aria-label={t("gap.playground.search_label", {
                  default: "Search operations",
                })}
                placeholder={t("gap.playground.search_placeholder", {
                  default:
                    "Search operations (e.g. containers, k8s, trivy, domain)…",
                })}
                bind:value={searchQuery}
                onkeydown={(e) => {
                  if (e.key === "Enter") {
                    e.preventDefault();
                    void runSearch();
                  }
                }}
              />
              <button
                type="button"
                class="btn btn-ghost"
                disabled={searching || !searchQuery.trim()}
                onclick={() => void runSearch()}
              >
                <Icon name="Search" size={14} />
                {searching
                  ? t("gap.playground.searching", { default: "Searching…" })
                  : t("gap.playground.search_btn", { default: "Search" })}
              </button>
            </div>

            {#if searchResult}
              <div class="gap-panel">
                <div class="gap-panel-header">
                  <span class="gap-panel-title">
                    {t("gap.playground.search_results", {
                      default: "{count} hit(s) (~{tokens} tokens)",
                      count: searchResult.totalHits,
                      tokens: searchResult.tokensEstimate,
                    })}
                  </span>
                </div>
                <div class="gap-hits-list">
                  {#each searchResult.hits as hit (hit.id)}
                    <div class="gap-hit-row">
                      <div class="gap-hit-meta">
                        <div class="gap-hit-top">
                          <code class="gap-mono">{hit.id}</code>
                          <span class="badge gap-badge-blue">{hit.branch}</span>
                          <span class="badge gap-badge-muted">{hit.kind}</span>
                          <span class="badge gap-badge-yellow">
                            {hit.sideEffect}
                          </span>
                          <span class="badge gap-badge-purple">{hit.trust}</span>
                        </div>
                        <div class="gap-hit-desc">{hit.description}</div>
                      </div>
                      <button
                        type="button"
                        class="btn btn-ghost gap-btn-sm"
                        onclick={() => {
                          queryText = buildQueryFromHit(hit);
                          explainReport = null;
                        }}
                      >
                        {t("gap.playground.use_skeleton", {
                          default: "Load Query",
                        })}
                      </button>
                    </div>
                  {/each}
                </div>
              </div>
            {/if}

            <!-- MetaGraph branch badges -->
            {#if metaGraph && metaGraph.branches.length > 0}
              <div class="gap-panel">
                <div class="gap-panel-header">
                  <span class="gap-panel-title">
                    {t("gap.playground.metagraph_label", {
                      default: "MetaGraph Branches",
                    })}
                  </span>
                  <span class="gap-muted-text">
                    {t("gap.playground.metagraph_summary", {
                      default: "Gen #{gen} · {branches} branches · {ops} ops · ~{tokens} tokens",
                      gen: metaGraph.generation,
                      branches: metaGraph.branches.length,
                      ops: totalMetaOps,
                      tokens: metaGraph.tokensEstimate,
                    })}
                  </span>
                </div>
                <div class="gap-branch-pills">
                  {#each metaGraph.branches as branch (branch.id)}
                    <button
                      type="button"
                      class="gap-branch-pill"
                      title={branch.synopsis}
                      onclick={() => selectBranch(branch)}
                    >
                      <span class="gap-mono">{branch.id}</span>
                      <span class="gap-branch-meta">
                        {branch.trust} · {branch.operationCount}
                      </span>
                    </button>
                  {/each}
                </div>
              </div>
            {/if}

            <!-- Preset query buttons -->
            <div class="gap-presets-row">
              <span class="gap-muted-text">
                {t("gap.playground.presets_label", { default: "Presets" })}:
              </span>
              <button
                type="button"
                class="btn btn-ghost gap-btn-sm"
                onclick={() => applyPreset("metagraph")}
              >
                {t("gap.playground.preset_metagraph", { default: "MetaGraph" })}
              </button>
              <button
                type="button"
                class="btn btn-ghost gap-btn-sm"
                onclick={() => applyPreset("traverse")}
              >
                {t("gap.playground.preset_traverse", {
                  default: "Live Containers",
                })}
              </button>
              <button
                type="button"
                class="btn btn-ghost gap-btn-sm"
                onclick={() => applyPreset("resolve")}
              >
                {t("gap.playground.preset_resolve", {
                  default: "Resolve Container Intent",
                })}
              </button>
              <button
                type="button"
                class="btn btn-ghost gap-btn-sm"
                onclick={() => applyPreset("decide")}
              >
                {t("gap.playground.preset_decide", {
                  default: "System-1 Decide",
                })}
              </button>
            </div>

            <!-- GraphQL textarea -->
            <div class="form-group gap-editor-group">
              <label class="form-label" for="gap-ql-editor">
                {t("gap.playground.query_label", {
                  default: "GAP-QL Query / Mutation",
                })}
              </label>
              <textarea
                id="gap-ql-editor"
                class="input gap-textarea"
                rows={6}
                bind:value={queryText}
              ></textarea>
            </div>

            <div class="gap-exec-controls">
              <label class="gap-checkbox-row">
                <input
                  type="checkbox"
                  class="checkbox"
                  bind:checked={includeReceipt}
                />
                <span>
                  {t("gap.playground.attach_receipt", {
                    default: "Attach W3C VC v2.0 + ML-DSA-65 Receipt",
                  })}
                </span>
              </label>

              <div class="gap-exec-buttons">
                <button
                  type="button"
                  class="btn btn-ghost"
                  disabled={explaining || executing || !queryText.trim()}
                  onclick={handleExplain}
                >
                  {explaining
                    ? t("gap.playground.explaining", { default: "Explaining…" })
                    : t("gap.playground.explain_btn", { default: "Explain" })}
                </button>
                <button
                  type="button"
                  class="btn btn-primary"
                  disabled={executing || explaining || !queryText.trim()}
                  onclick={handleExecute}
                >
                  <Icon name="Play" size={13} />
                  {executing
                    ? t("gap.playground.executing", { default: "Executing…" })
                    : t("gap.playground.execute_btn", { default: "Execute" })}
                </button>
              </div>
            </div>

            {#if playgroundError}
              <div class="gap-alert gap-alert-error" role="alert">
                <Icon name="Warning" size={14} />
                <span>{playgroundError}</span>
              </div>
            {/if}

            {#if explainReport}
              <div class="gap-panel" data-testid="gap-explain-report">
                <div class="gap-panel-header">
                  <span class="gap-panel-title">
                    {t("gap.playground.explain_heading", {
                      default: "Cost & Policy Explain",
                    })}
                  </span>
                  <span
                    class="badge {explainReport.valid
                      ? 'badge-running'
                      : 'badge-stopped'}"
                  >
                    {explainReport.valid
                      ? t("gap.playground.explain_valid", { default: "Valid" })
                      : t("gap.playground.explain_invalid", {
                          default: "Invalid",
                        })}
                  </span>
                </div>
                <div class="gap-policy-bar">
                  <span>
                    {t("gap.playground.decision_label", {
                      default: "Decision",
                    })}: <strong>{explainReport.decision}</strong>
                  </span>
                  <span>
                    {t("gap.playground.cost_label", { default: "Cost" })}:
                    <strong>{explainReport.estimatedCost}</strong>
                  </span>
                  <span>
                    {t("gap.playground.depth_label", { default: "Depth" })}:
                    <strong>{explainReport.maxDepth}</strong>
                  </span>
                  <span>
                    {t("gap.playground.aliases_label", { default: "Aliases" })}:
                    <strong>{explainReport.aliasCount}</strong>
                  </span>
                  <span>{explainReport.operationKind}</span>
                  {#if explainReport.requiresApproval}
                    <span class="badge gap-badge-yellow">
                      {t("gap.playground.approval_required", {
                        default: "Approval Required",
                      })}
                    </span>
                  {/if}
                </div>
                {#if explainReport.warnings.length > 0}
                  <div class="gap-warnings-list">
                    {#each explainReport.warnings as warning (warning)}
                      <div class="gap-warning-item">{warning}</div>
                    {/each}
                  </div>
                {/if}
              </div>
            {/if}

            {#if executeResult}
              <div class="gap-panel" data-testid="gap-execute-result">
                <div class="gap-panel-header">
                  <span class="gap-panel-title">
                    {t("gap.playground.result_label", { default: "Response" })}
                  </span>
                  <div class="gap-header-actions">
                    {#if executedReceipt}
                      <button
                        type="button"
                        class="btn btn-primary gap-btn-sm"
                        onclick={inspectExecutedReceipt}
                      >
                        <Icon name="Shield" size={13} />
                        {t("gap.playground.inspect_receipt", {
                          default: "Inspect Receipt",
                        })}
                      </button>
                    {/if}
                  </div>
                </div>

                {#if gapCostSummary}
                  <div class="gap-policy-bar" data-testid="gap-policy-cost-bar">
                    <span>
                      {t("gap.playground.policy_cost_bar", {
                        default: "Policy & Cost",
                      })}
                    </span>
                    {#if gapCostSummary.decision}
                      <span>
                        {t("gap.playground.decision_label", {
                          default: "Decision",
                        })}: <strong>{gapCostSummary.decision}</strong>
                      </span>
                    {/if}
                    {#if gapCostSummary.actualCost !== null}
                      <span>
                        {t("gap.playground.cost_label", { default: "Cost" })}:
                        <strong>
                          {gapCostSummary.actualCost}{gapCostSummary.plannedCost !== null &&
                          gapCostSummary.plannedCost !== gapCostSummary.actualCost
                            ? ` / ${gapCostSummary.plannedCost}`
                            : ""}
                        </strong>
                      </span>
                    {/if}
                    {#if gapCostSummary.generation !== null}
                      <span>
                        Gen: <strong>#{gapCostSummary.generation}</strong>
                      </span>
                    {/if}
                    {#if gapCostSummary.policyVersionHex}
                      <span title={gapCostSummary.policyVersionHex}>
                        {t("gap.playground.policy_label", {
                          default: "Policy",
                        })}:
                        <code class="gap-mono">
                          {shortHash(gapCostSummary.policyVersionHex)}
                        </code>
                      </span>
                    {/if}
                  </div>
                {/if}

                {#if pendingApprovalExt}
                  <div class="gap-alert gap-alert-warn">
                    <span>
                      {t("gap.playground.pending_approval_notice", {
                        default:
                          "Mutation queued for four-eyes approval ({id}).",
                        id: pendingApprovalExt.id,
                      })}
                    </span>
                    <button
                      type="button"
                      class="btn btn-ghost gap-btn-sm"
                      onclick={() => (activeTab = "approvals")}
                    >
                      {t("gap.playground.open_approvals_tab", {
                        default: "Review in Approvals",
                      })}
                    </button>
                  </div>
                {/if}

                <pre class="gap-pre">{JSON.stringify(executeResult, null, 2)}</pre>
              </div>
            {/if}
          </div>
        {:else if activeTab === "approvals"}
          <div class="gap-section-stack">
            <div class="gap-panel-header">
              <div>
                <h3 class="gap-subheading">
                  {t("gap.approvals.title", {
                    default: "Four-Eyes Approval Queue",
                  })}
                </h3>
                <p class="gap-muted-text">
                  {t("gap.approvals.subtitle", {
                    default:
                      "Irreversible mutations pause here until a human operator approves or denies them.",
                  })}
                </p>
              </div>
              <button
                type="button"
                class="btn btn-ghost gap-btn-sm"
                disabled={loadingApprovals}
                onclick={refreshApprovals}
              >
                <Icon name="Refresh" size={14} />
                {t("gap.refresh", { default: "Refresh" })}
              </button>
            </div>

            {#if approvalsError}
              <div class="gap-alert gap-alert-error" role="alert">
                <Icon name="Warning" size={14} />
                <span>{approvalsError}</span>
              </div>
            {/if}

            {#if approvals.length === 0}
              <div class="gap-empty">
                {t("gap.approvals.empty", {
                  default: "No approval requests queued yet.",
                })}
              </div>
            {:else}
              <div class="gap-cards-list">
                {#each approvals as item (item.id)}
                  {@const isPending =
                    (item.status || "").toUpperCase() === "PENDING"}
                  {@const sigHash =
                    item.approvalSignatureHash ||
                    lastApprovalSignature[item.id]}
                  <div class="gap-panel gap-approval-card">
                    <div class="gap-panel-header">
                      <div class="gap-hit-top">
                        <code class="gap-mono">{item.operation}</code>
                        <span class="badge gap-badge-blue">{item.branch}</span>
                        <span class="badge gap-badge-yellow">
                          {item.sideEffect}
                        </span>
                        <span
                          class="badge {isPending
                            ? 'badge-starting'
                            : item.status.toUpperCase() === 'APPROVED'
                              ? 'badge-running'
                              : 'badge-stopped'}"
                        >
                          {item.status}
                        </span>
                      </div>
                      <span class="gap-muted-text gap-mono">{item.id}</span>
                    </div>

                    <div class="gap-approval-summary">{item.summary}</div>

                    <div class="gap-meta-grid">
                      <span>
                        {t("gap.approvals.args_hash", { default: "Args Hash" })}:
                        <code class="gap-mono">{shortHash(item.argsHash)}</code>
                      </span>
                      <span>
                        {t("gap.approvals.expires_at", { default: "Expires" })}:
                        <code class="gap-mono">{item.expiresAt}</code>
                      </span>
                      {#if item.decidedBy}
                        <span>
                          {t("gap.approvals.decided_by", {
                            default: "Decided by",
                          })}: {item.decidedBy}
                        </span>
                      {/if}
                      {#if sigHash}
                        <span data-testid={`approval-sig-${item.id}`}>
                          {t("gap.approvals.sig_hash", {
                            default: "Approval Signature",
                          })}:
                          <code class="gap-mono">{sigHash}</code>
                        </span>
                      {/if}
                    </div>

                    {#if item.note && !isPending}
                      <div class="gap-muted-text">{item.note}</div>
                    {/if}

                    {#if isPending}
                      <div class="gap-approval-actions">
                        <input
                          type="text"
                          class="input gap-note-input"
                          placeholder={t("gap.approvals.note_placeholder", {
                            default: "Optional decision note…",
                          })}
                          value={approvalNotes[item.id] ?? ""}
                          oninput={(e) => {
                            approvalNotes = {
                              ...approvalNotes,
                              [item.id]: (e.currentTarget as HTMLInputElement)
                                .value,
                            };
                          }}
                        />
                        <button
                          type="button"
                          class="btn btn-primary gap-btn-sm"
                          disabled={decidingId === item.id}
                          onclick={() =>
                            void handleDecideApproval(item, "APPROVE")}
                        >
                          <Icon name="Check" size={13} />
                          {decidingId === item.id
                            ? t("gap.approvals.deciding", {
                                default: "Submitting…",
                              })
                            : t("gap.approvals.approve_btn", {
                                default: "Approve",
                              })}
                        </button>
                        <button
                          type="button"
                          class="btn btn-danger gap-btn-sm"
                          disabled={decidingId === item.id}
                          onclick={() => void handleDecideApproval(item, "DENY")}
                        >
                          <Icon name="Close" size={13} />
                          {t("gap.approvals.deny_btn", { default: "Deny" })}
                        </button>
                      </div>
                    {/if}
                  </div>
                {/each}
              </div>
            {/if}
          </div>
        {:else if activeTab === "receipts"}
          <div class="gap-section-stack">
            <div class="gap-panel-header">
              <h3 class="gap-subheading">
                {t("gap.receipts.list_title", {
                  default: "Recent Execution Receipts",
                })}
              </h3>
              <div class="gap-header-actions">
                <button
                  type="button"
                  class="btn btn-ghost gap-btn-sm"
                  disabled={loadingReceipts}
                  onclick={refreshReceipts}
                >
                  <Icon name="Refresh" size={14} />
                  {t("gap.refresh", { default: "Refresh" })}
                </button>
                <button
                  type="button"
                  class="btn btn-ghost gap-btn-sm"
                  disabled={exporting}
                  onclick={handleExportJwks}
                >
                  <Icon name="CopyOut" size={14} />
                  {t("gap.receipts.export_jwks", { default: "Export JWKs" })}
                </button>
                <button
                  type="button"
                  class="btn btn-ghost gap-btn-sm"
                  disabled={exporting}
                  onclick={handleExportProvO}
                >
                  <Icon name="CopyOut" size={14} />
                  {t("gap.receipts.export_provo", {
                    default: "Export W3C PROV-O",
                  })}
                </button>
              </div>
            </div>

            {#if receiptsError}
              <div class="gap-alert gap-alert-error" role="alert">
                <Icon name="Warning" size={14} />
                <span>{receiptsError}</span>
              </div>
            {/if}

            <div class="gap-receipts-split">
              <!-- Recent receipts list -->
              <div class="gap-panel">
                {#if receipts.length === 0}
                  <div class="gap-empty">
                    {t("gap.receipts.empty", {
                      default:
                        "No execution receipts issued yet. Run a query with receipt attachment enabled.",
                    })}
                  </div>
                {:else}
                  <div class="gap-cards-list">
                    {#each receipts as item (item.id)}
                      <button
                        type="button"
                        class="gap-receipt-row"
                        class:selected={selectedReceiptId === item.id}
                        onclick={() => loadReceiptIntoVerifier(item)}
                      >
                        <div class="gap-panel-header">
                          <code class="gap-mono">{item.operation}</code>
                          <span class="badge gap-badge-blue">
                            {item.decision}
                          </span>
                        </div>
                        <div class="gap-meta-grid">
                          <span class="gap-mono">
                            {t("gap.receipts.audit_seq", {
                              default: "Audit #{seq}",
                              seq: item.auditSeq,
                            })}
                          </span>
                          <span>{item.createdAt}</span>
                        </div>
                        <div class="gap-suite-badges">
                          {#each item.cryptosuites as suite (suite)}
                            <span
                              class="badge {suite.includes('mldsa')
                                ? 'gap-badge-purple'
                                : 'gap-badge-blue'}"
                            >
                              {suite}
                            </span>
                          {/each}
                          {#if item.hasAnchor}
                            <span class="badge gap-badge-green">
                              {t("gap.receipts.anchor_badge", {
                                default: "AuditAnchorV2",
                              })}
                            </span>
                          {/if}
                        </div>
                      </button>
                    {/each}
                  </div>
                {/if}
              </div>

              <!-- Offline Verifier -->
              <div class="gap-panel">
                <div class="gap-panel-header">
                  <span class="gap-panel-title">
                    {t("gap.receipts.verifier_title", {
                      default: "Offline PQC Receipt Verifier",
                    })}
                  </span>
                </div>

                <textarea
                  class="input gap-textarea"
                  rows={8}
                  aria-label={t("gap.receipts.verifier_title", {
                    default: "Offline PQC Receipt Verifier",
                  })}
                  placeholder={t("gap.receipts.verifier_placeholder", {
                    default:
                      "Select a receipt on the left or paste a W3C VC v2.0 receipt JSON payload…",
                  })}
                  bind:value={verifierInput}
                ></textarea>

                <input
                  type="text"
                  class="input gap-policy-input"
                  placeholder={t("gap.receipts.expected_policy_placeholder", {
                    default: "Optional expected Cedar policy hex…",
                  })}
                  bind:value={expectedPolicy}
                />

                <div class="gap-exec-controls">
                  <label class="gap-checkbox-row">
                    <input
                      type="checkbox"
                      class="checkbox"
                      bind:checked={requirePqc}
                    />
                    <span>
                      {t("gap.receipts.require_pqc", {
                        default: "Require Post-Quantum ML-DSA-65",
                      })}
                    </span>
                  </label>

                  <button
                    type="button"
                    class="btn btn-primary"
                    disabled={verifying || !verifierInput.trim()}
                    onclick={handleVerifyReceipt}
                  >
                    <Icon name="Shield" size={14} />
                    {verifying
                      ? t("gap.receipts.verifying", { default: "Verifying…" })
                      : t("gap.receipts.verify_btn", {
                          default: "Verify Receipt",
                        })}
                  </button>
                </div>

                {#if verifyReport}
                  <div
                    class="gap-verify-report"
                    class:is-valid={verifyReport.valid}
                    data-testid="gap-verify-report"
                  >
                    <div class="gap-panel-header">
                      <strong>
                        {verifyReport.valid
                          ? t("gap.receipts.verify_valid", {
                              default: "Receipt Verified",
                            })
                          : t("gap.receipts.verify_invalid", {
                              default: "Verification Failed",
                            })}
                      </strong>
                      <span
                        class="badge {verifyReport.valid
                          ? 'badge-running'
                          : 'badge-stopped'}"
                      >
                        {verifyReport.valid
                          ? t("gap.receipts.pass", { default: "PASS" })
                          : t("gap.receipts.fail", { default: "FAIL" })}
                      </span>
                    </div>

                    <div class="gap-verify-grid">
                      <div class="gap-verify-cell">
                        <span class="gap-muted-text">
                          {t("gap.receipts.classical_label", {
                            default: "Ed25519 (classicalValid)",
                          })}
                        </span>
                        <span class="gap-mono">
                          {formatFlag(verifyReport.classicalValid)}
                        </span>
                      </div>
                      <div class="gap-verify-cell">
                        <span class="gap-muted-text">
                          {t("gap.receipts.pqc_label", {
                            default: "ML-DSA-65 (pqcValid)",
                          })}
                        </span>
                        <span class="gap-mono">
                          {formatFlag(verifyReport.pqcValid)}
                        </span>
                      </div>
                      <div class="gap-verify-cell">
                        <span class="gap-muted-text">
                          {t("gap.receipts.anchor_label", {
                            default: "AuditAnchorV2 (anchorValid)",
                          })}
                        </span>
                        <span class="gap-mono">
                          {formatFlag(verifyReport.anchorValid)}
                        </span>
                      </div>
                      <div class="gap-verify-cell">
                        <span class="gap-muted-text">
                          {t("gap.receipts.seq_label", {
                            default: "Audit Seq",
                          })}
                        </span>
                        <span class="gap-mono">
                          {verifyReport.auditSeq !== null &&
                          verifyReport.auditSeq !== undefined
                            ? `#${verifyReport.auditSeq}`
                            : "—"}
                        </span>
                      </div>
                    </div>

                    {#if verifyReport.error}
                      <div class="gap-alert gap-alert-error">
                        {verifyReport.error}
                      </div>
                    {/if}
                  </div>
                {/if}
              </div>
            </div>

            {#if exportPreviewJson}
              <div class="gap-panel">
                <div class="gap-panel-header">
                  <span class="gap-panel-title">
                    {exportPreviewTitle ||
                      t("gap.receipts.export_preview", {
                        default: "Export Preview",
                      })}
                  </span>
                  <button
                    type="button"
                    class="btn btn-ghost gap-btn-sm"
                    onclick={() =>
                      void copyText(exportPreviewJson, exportPreviewTitle)}
                  >
                    {t("gap.receipts.copy_export", { default: "Copy JSON" })}
                  </button>
                </div>
                <pre class="gap-pre">{exportPreviewJson}</pre>
              </div>
            {/if}
          </div>
        {:else if activeTab === "mesh"}
          <div class="gap-section-stack">
            <div class="gap-panel-header">
              <div>
                <h3 class="gap-subheading">
                  {t("gap.mesh.title", {
                    default: "Transport Modes & PQC Mesh",
                  })}
                </h3>
                <p class="gap-muted-text">
                  {t("gap.mesh.subtitle", {
                    default:
                      "Manage local UDS IPC, offline post-quantum LAN transport (lan+pqc://), and TOFU QR peer pairing.",
                  })}
                </p>
              </div>
              <button
                type="button"
                class="btn btn-ghost gap-btn-sm"
                disabled={loadingMesh || meshBusy}
                onclick={() => void refreshMesh()}
              >
                <Icon name="Refresh" size={14} />
                {t("gap.refresh", { default: "Refresh" })}
              </button>
            </div>

            {#if meshError}
              <div class="gap-alert gap-alert-error" role="alert">
                <Icon name="Warning" size={14} />
                <span>{meshError}</span>
              </div>
            {/if}

            <!-- Transport Doors -->
            <div class="gap-panel">
              <div class="gap-panel-header">
                <span class="gap-panel-title">
                  {t("gap.mesh.transports_heading", {
                    default: "Active Transport Doors",
                  })}
                </span>
              </div>
              <div class="gap-mesh-doors">
                <div class="gap-mesh-door">
                  <div class="gap-hit-meta">
                    <div class="gap-hit-top">
                      <span class="gap-panel-title">
                        {t("gap.mesh.mode_local_ipc", {
                          default: "Local IPC (Unix Socket)",
                        })}
                      </span>
                      <span
                        class="badge {transportModes?.local_ipc?.enabled
                          ? 'gap-badge-green'
                          : 'gap-badge-muted'}"
                      >
                        {transportModes?.local_ipc?.enabled
                          ? t("gap.mesh.mode_enabled", { default: "Active" })
                          : t("gap.mesh.mode_disabled", { default: "Inactive" })}
                      </span>
                    </div>
                    <span class="gap-muted-text gap-mono">
                      {transportModes?.local_ipc?.bound_endpoint ??
                        status?.ipcSocketPath ??
                        "~/.colima-ui/gap/hub.sock"}
                    </span>
                  </div>
                  <button
                    type="button"
                    class="btn gap-btn-sm {transportModes?.local_ipc?.enabled
                      ? 'btn-ghost'
                      : 'btn-primary'}"
                    disabled={meshBusy}
                    onclick={() =>
                      void handleToggleTransport(
                        "local_ipc",
                        !(transportModes?.local_ipc?.enabled ?? false),
                      )}
                  >
                    {transportModes?.local_ipc?.enabled
                      ? t("gap.mesh.disable_btn", { default: "Disable" })
                      : t("gap.mesh.enable_btn", { default: "Enable" })}
                  </button>
                </div>

                <div class="gap-mesh-door">
                  <div class="gap-hit-meta">
                    <div class="gap-hit-top">
                      <span class="gap-panel-title">
                        {t("gap.mesh.mode_offline_lan", {
                          default: "Offline LAN (PQC)",
                        })}
                      </span>
                      <span
                        class="badge {transportModes?.offline_lan?.enabled
                          ? 'gap-badge-green'
                          : 'gap-badge-muted'}"
                      >
                        {transportModes?.offline_lan?.enabled
                          ? t("gap.mesh.mode_enabled", { default: "Active" })
                          : t("gap.mesh.mode_disabled", { default: "Inactive" })}
                      </span>
                    </div>
                    <div class="gap-mesh-inline-row">
                      <input
                        type="text"
                        class="input gap-mesh-input"
                        placeholder={t("gap.mesh.lan_listen_placeholder", {
                          default: "127.0.0.1:4443",
                        })}
                        bind:value={lanListenInput}
                      />
                      {#if transportModes?.offline_lan?.bound_endpoint}
                        <span class="gap-muted-text gap-mono">
                          {transportModes.offline_lan.bound_endpoint}
                        </span>
                      {/if}
                    </div>
                  </div>
                  <button
                    type="button"
                    class="btn gap-btn-sm {transportModes?.offline_lan?.enabled
                      ? 'btn-ghost'
                      : 'btn-primary'}"
                    disabled={meshBusy}
                    onclick={() =>
                      void handleToggleTransport(
                        "offline_lan",
                        !(transportModes?.offline_lan?.enabled ?? false),
                      )}
                  >
                    {transportModes?.offline_lan?.enabled
                      ? t("gap.mesh.disable_btn", { default: "Disable" })
                      : t("gap.mesh.enable_btn", { default: "Enable" })}
                  </button>
                </div>

                <div class="gap-mesh-door">
                  <div class="gap-hit-meta">
                    <div class="gap-hit-top">
                      <span class="gap-panel-title">
                        {t("gap.mesh.mode_http_server", {
                          default: "HTTP Loopback",
                        })}
                      </span>
                      <span class="badge gap-badge-green">
                        {t("gap.mesh.mode_enabled", { default: "Active" })}
                      </span>
                    </div>
                    <span class="gap-muted-text gap-mono">
                      {resolvedEndpoints.graphql}
                    </span>
                  </div>
                </div>
              </div>
            </div>

            <!-- Node Hybrid PQC LAN Identity -->
            {#if lanIdentity}
              <div class="gap-panel">
                <div class="gap-panel-header">
                  <span class="gap-panel-title">
                    {t("gap.mesh.identity_heading", {
                      default: "Local Hybrid PQC Identity",
                    })}
                  </span>
                  <button
                    type="button"
                    class="btn btn-ghost gap-btn-sm"
                    onclick={() =>
                      void copyText(
                        lanIdentity?.publicKey ?? "",
                        t("gap.mesh.public_key_label", {
                          default: "Hybrid Public Key",
                        }),
                      )}
                  >
                    {t("gap.clients.copy_btn", { default: "Copy" })}
                  </button>
                </div>
                <div class="gap-meta-grid">
                  <span>
                    {t("gap.mesh.node_id_label", { default: "Node ID" })}:
                    <code class="gap-mono">{lanIdentity.nodeId}</code>
                  </span>
                  <span>
                    {t("gap.mesh.fingerprint_label", {
                      default: "Fingerprint",
                    })}:
                    <code class="gap-mono">{shortHash(lanIdentity.fingerprint, 22)}</code>
                  </span>
                  <span>
                    {t("gap.mesh.lan_endpoint_label", {
                      default: "LAN Endpoint",
                    })}:
                    <code class="gap-mono">{lanIdentity.offlineLanEndpoint ?? "—"}</code>
                  </span>
                </div>
              </div>
            {/if}

            <!-- QR Code Pairing -->
            <div class="gap-receipts-split">
              <div class="gap-panel">
                <span class="gap-panel-title">
                  {t("gap.mesh.accept_title", { default: "Accept Peer QR URI" })}
                </span>
                <input
                  type="text"
                  class="input"
                  placeholder={t("gap.mesh.accept_qr_placeholder", {
                    default: "Paste gap-pair://v1/... URI from peer node",
                  })}
                  bind:value={acceptQrInput}
                />
                <input
                  type="text"
                  class="input"
                  placeholder={t("gap.mesh.pinned_ip_placeholder", {
                    default: "Optional pinned IP (e.g. 192.168.1.42)",
                  })}
                  bind:value={acceptPinnedIp}
                />
                <button
                  type="button"
                  class="btn btn-primary gap-btn-sm"
                  disabled={meshBusy || !acceptQrInput.trim()}
                  onclick={() => void handleAcceptQr()}
                >
                  {t("gap.mesh.accept_btn", { default: "Pair Peer" })}
                </button>
              </div>

              <div class="gap-panel">
                <span class="gap-panel-title">
                  {t("gap.mesh.issue_title", {
                    default: "Issue QR Pairing URI",
                  })}
                </span>
                <input
                  type="text"
                  class="input"
                  placeholder={t("gap.mesh.issue_endpoint_placeholder", {
                    default: "lan+pqc://127.0.0.1:4443",
                  })}
                  bind:value={issueEndpointInput}
                />
                <input
                  type="text"
                  class="input"
                  placeholder={t("gap.mesh.issue_pubkey_placeholder", {
                    default: "Target node Hybrid Public Key (base64url)",
                  })}
                  bind:value={issueTargetPkInput}
                />
                <button
                  type="button"
                  class="btn btn-primary gap-btn-sm"
                  disabled={meshBusy || !issueEndpointInput.trim() || !issueTargetPkInput.trim()}
                  onclick={() => void handleIssueQr()}
                >
                  {t("gap.mesh.issue_btn", { default: "Issue QR URI" })}
                </button>
                {#if issuedQr}
                  <div class="gap-panel-header">
                    <code class="gap-mono">{shortHash(issuedQr.qrUri, 36)}</code>
                    <button
                      type="button"
                      class="btn btn-ghost gap-btn-sm"
                      onclick={() => void copyText(issuedQr?.qrUri ?? "", "QR URI")}
                    >
                      {t("gap.clients.copy_btn", { default: "Copy" })}
                    </button>
                  </div>
                {/if}
              </div>
            </div>

            <!-- Paired LAN Peers -->
            <div class="gap-panel">
              <div class="gap-panel-header">
                <span class="gap-panel-title">
                  {t("gap.mesh.peers_heading", { default: "Paired LAN Peers" })}
                </span>
                <span class="gap-muted-text gap-mono">{lanPeers.length}</span>
              </div>
              {#if lanPeers.length === 0}
                <div class="gap-empty">
                  {t("gap.mesh.peers_empty", {
                    default: "No LAN peers paired yet. Pair via QR URI above.",
                  })}
                </div>
              {:else}
                <div class="gap-cards-list">
                  {#each lanPeers as peer (peer.peerId)}
                    <div class="gap-hit-row" data-testid={`lan-peer-${peer.peerId}`}>
                      <div class="gap-hit-meta">
                        <div class="gap-hit-top">
                          <code class="gap-mono">{peer.peerId}</code>
                          <span
                            class="badge {peer.trustTier === 'T2'
                              ? 'gap-badge-yellow'
                              : 'gap-badge-green'}"
                          >
                            {peer.trustTier}
                          </span>
                          <span class="badge gap-badge-blue">{peer.endpoint}</span>
                        </div>
                        <span class="gap-muted-text gap-mono">
                          {shortHash(peer.fingerprint, 28)}
                        </span>
                      </div>
                      <div class="gap-header-actions">
                        {#if peer.trustTier === "T2"}
                          <button
                            type="button"
                            class="btn btn-primary gap-btn-sm"
                            disabled={meshBusy}
                            onclick={() => void handlePromotePeer(peer.peerId)}
                          >
                            {t("gap.mesh.promote_btn", { default: "Promote to T1" })}
                          </button>
                        {/if}
                        <button
                          type="button"
                          class="btn btn-danger gap-btn-sm"
                          disabled={meshBusy}
                          onclick={() => void handleRevokePeer(peer.peerId)}
                        >
                          {t("gap.mesh.revoke_btn", { default: "Revoke" })}
                        </button>
                      </div>
                    </div>
                  {/each}
                </div>
              {/if}
            </div>
          </div>
        {:else}
          <div class="gap-section-stack">
            <div>
              <h3 class="gap-subheading">
                {t("gap.clients.title", {
                  default: "Agent & Protocol Client Configurations",
                })}
              </h3>
              <p class="gap-muted-text">
                {t("gap.clients.subtitle", {
                  default:
                    "Connect MCP, GraphQL, AG-UI v1.0, A2A v1.0, or CLI workflows to ColimaUI's local GAP gateway.",
                })}
              </p>
            </div>

            <div class="gap-cards-list">
              {#each clientConfigs as cfg (cfg.id)}
                <div class="gap-panel">
                  <div class="gap-panel-header">
                    <div>
                      <div class="gap-panel-title">{cfg.title}</div>
                      <div class="gap-muted-text">{cfg.desc}</div>
                    </div>
                    <button
                      type="button"
                      class="btn btn-ghost gap-btn-sm"
                      onclick={() => void copyText(cfg.snippet, cfg.title)}
                    >
                      {t("gap.clients.copy_btn", { default: "Copy" })}
                    </button>
                  </div>
                  <pre class="gap-pre">{cfg.snippet}</pre>
                </div>
              {/each}
            </div>
          </div>
        {/if}
      </div>
    </div>
  </div>
{/if}

<style>
  .gap-overlay {
    z-index: 200;
  }

  .gap-explorer-modal {
    width: min(980px, 95vw);
    max-height: 90vh;
    display: flex;
    flex-direction: column;
    gap: 12px;
    overflow: hidden;
  }

  .gap-modal-header {
    margin-bottom: 0;
    align-items: flex-start;
    gap: 12px;
  }

  .gap-title-group {
    display: flex;
    flex-direction: column;
    gap: 4px;
    min-width: 0;
  }

  .gap-title-row {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }

  .gap-modal-subtitle {
    margin: 0;
    font-size: var(--text-xs);
    color: var(--text-secondary);
  }

  .gap-header-actions {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-shrink: 0;
  }

  .gap-tabs {
    display: flex;
    gap: 6px;
    padding: 4px;
    background: var(--bg-secondary);
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-md);
    flex-wrap: wrap;
  }

  .gap-tab {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 6px 12px;
    border-radius: var(--radius-sm);
    border: 1px solid transparent;
    background: transparent;
    color: var(--text-secondary);
    font-size: var(--text-xs);
    font-weight: 600;
    font-family: var(--font-sans);
    cursor: pointer;
  }

  .gap-tab:hover {
    color: var(--text-primary);
    background: var(--bg-card-hover);
  }

  .gap-tab.active {
    color: var(--text-primary);
    background: var(--bg-card);
    border-color: var(--border-accent);
  }

  .gap-tab-count {
    padding: 1px 6px;
    border-radius: var(--radius-full);
    background: var(--accent-yellow);
    color: var(--bg-app);
    font-size: var(--text-xs);
    font-weight: 700;
  }

  .gap-modal-body {
    overflow-y: auto;
    padding-right: 2px;
    flex: 1;
    min-height: 0;
  }

  .gap-playground,
  .gap-section-stack,
  .gap-cards-list {
    display: flex;
    flex-direction: column;
    gap: 12px;
  }

  .gap-search-row {
    display: flex;
    gap: 8px;
    align-items: center;
  }

  .gap-panel {
    background: var(--bg-primary);
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-md);
    padding: 12px;
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  .gap-panel-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    flex-wrap: wrap;
  }

  .gap-panel-title {
    font-size: var(--text-sm);
    font-weight: 600;
    color: var(--text-primary);
  }

  .gap-subheading {
    margin: 0;
    font-size: var(--text-base);
    font-weight: 600;
    color: var(--text-primary);
  }

  .gap-muted-text {
    margin: 0;
    font-size: var(--text-xs);
    color: var(--text-muted);
  }

  .gap-mono {
    font-family: var(--font-mono);
    font-size: var(--text-xs);
  }

  .gap-btn-sm {
    padding: 4px 10px;
    font-size: var(--text-xs);
  }

  .gap-hits-list {
    display: flex;
    flex-direction: column;
    gap: 8px;
    max-height: 200px;
    overflow-y: auto;
  }

  .gap-hit-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    padding: 8px;
    border-radius: var(--radius-sm);
    background: var(--bg-secondary);
    border: 1px solid var(--border-subtle);
  }

  .gap-hit-meta {
    min-width: 0;
    flex: 1;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .gap-hit-top {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-wrap: wrap;
  }

  .gap-hit-desc {
    font-size: var(--text-xs);
    color: var(--text-secondary);
  }

  .gap-branch-pills {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }

  .gap-branch-pill {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 4px 10px;
    border-radius: var(--radius-full);
    border: 1px solid var(--border-primary);
    background: var(--bg-secondary);
    color: var(--text-primary);
    font-size: var(--text-xs);
    cursor: pointer;
  }

  .gap-branch-pill:hover {
    border-color: var(--border-accent);
    background: var(--bg-card-hover);
  }

  .gap-branch-meta {
    color: var(--text-muted);
    font-size: var(--text-xs);
  }

  .gap-presets-row {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }

  .gap-editor-group {
    margin-bottom: 0;
  }

  .gap-textarea {
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    resize: vertical;
    min-height: 120px;
  }

  .gap-policy-input {
    font-family: var(--font-mono);
    font-size: var(--text-xs);
  }

  .gap-exec-controls {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    flex-wrap: wrap;
  }

  .gap-checkbox-row {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    font-size: var(--text-xs);
    color: var(--text-primary);
    cursor: pointer;
  }

  .gap-exec-buttons {
    display: flex;
    align-items: center;
    gap: 8px;
  }

  .gap-policy-bar {
    display: flex;
    align-items: center;
    gap: 14px;
    flex-wrap: wrap;
    padding: 8px 10px;
    background: var(--bg-secondary);
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-sm);
    font-size: var(--text-xs);
    color: var(--text-secondary);
  }

  .gap-pre {
    margin: 0;
    padding: 10px;
    border-radius: var(--radius-sm);
    background: var(--bg-app);
    border: 1px solid var(--border-subtle);
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    color: var(--text-primary);
    min-height: 120px;
    max-height: 300px;
    overflow: auto;
    white-space: pre-wrap;
    word-break: break-word;
  }

  .gap-alert {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    padding: 8px 12px;
    border-radius: var(--radius-md);
    font-size: var(--text-xs);
  }

  .gap-alert-error {
    background: var(--bg-secondary);
    border: 1px solid var(--accent-red);
    color: var(--accent-red);
    justify-content: flex-start;
  }

  .gap-alert-warn {
    background: var(--bg-secondary);
    border: 1px solid var(--accent-yellow);
    color: var(--accent-yellow);
  }

  .gap-warnings-list {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .gap-warning-item {
    font-size: var(--text-xs);
    color: var(--accent-yellow);
  }

  .gap-empty {
    padding: 20px;
    text-align: center;
    font-size: var(--text-xs);
    color: var(--text-muted);
    background: var(--bg-secondary);
    border-radius: var(--radius-md);
    border: 1px dashed var(--border-primary);
  }

  .gap-approval-summary {
    font-size: var(--text-sm);
    color: var(--text-primary);
  }

  .gap-meta-grid {
    display: flex;
    flex-wrap: wrap;
    gap: 12px;
    font-size: var(--text-xs);
    color: var(--text-secondary);
  }

  .gap-approval-actions {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }

  .gap-note-input {
    flex: 1;
    min-width: 180px;
  }

  .gap-receipts-split {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(min(100%, 280px), 1fr));
    gap: 12px;
  }

  .gap-receipt-row {
    width: 100%;
    text-align: left;
    padding: 10px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--border-subtle);
    background: var(--bg-secondary);
    color: var(--text-primary);
    display: flex;
    flex-direction: column;
    gap: 6px;
    cursor: pointer;
    font-family: var(--font-sans);
  }

  .gap-receipt-row:hover,
  .gap-receipt-row.selected {
    border-color: var(--accent-blue);
    background: var(--bg-card-hover);
  }

  .gap-suite-badges {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }

  .gap-verify-report {
    padding: 10px;
    border-radius: var(--radius-md);
    border: 1px solid var(--accent-red);
    background: var(--bg-secondary);
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .gap-verify-report.is-valid {
    border-color: var(--accent-green);
  }

  .gap-verify-grid {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 8px;
  }

  .gap-verify-cell {
    display: flex;
    justify-content: space-between;
    align-items: center;
    padding: 6px 8px;
    border-radius: var(--radius-sm);
    background: var(--bg-primary);
    border: 1px solid var(--border-subtle);
    font-size: var(--text-xs);
  }

  .gap-badge-blue {
    background: var(--bg-secondary);
    color: var(--accent-blue);
    border: 1px solid var(--border-accent);
  }

  .gap-badge-purple {
    background: var(--bg-secondary);
    color: var(--accent-purple);
    border: 1px solid var(--accent-purple);
  }

  .gap-badge-green {
    background: var(--bg-secondary);
    color: var(--accent-green);
    border: 1px solid var(--accent-green);
  }

  .gap-badge-yellow {
    background: var(--bg-secondary);
    color: var(--accent-yellow);
    border: 1px solid var(--accent-yellow);
  }

  .gap-badge-muted {
    background: var(--bg-secondary);
    color: var(--text-secondary);
    border: 1px solid var(--border-primary);
  }

  .gap-mesh-doors {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .gap-mesh-door {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    padding: 8px 10px;
    border-radius: var(--radius-sm);
    background: var(--bg-secondary);
    border: 1px solid var(--border-subtle);
  }

  .gap-mesh-inline-row {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }

  .gap-mesh-input {
    max-width: 220px;
  }

  @media (max-width: 720px) {
    .gap-verify-grid {
      grid-template-columns: 1fr;
    }
  }
</style>
