import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import {
  render,
  cleanup,
  screen,
  fireEvent,
  waitFor,
} from "@testing-library/svelte";

const {
  mockGetStatus,
  mockGetMetaGraph,
  mockSearch,
  mockExecute,
  mockExplain,
  mockListReceipts,
  mockVerifyReceipt,
  mockListApprovals,
  mockDecideApproval,
  mockExportPubkeys,
  mockExportProvO,
  mockGetTransportStatus,
  mockSetTransportModes,
  mockSetPeerInbound,
  mockSetResponseCache,
  mockGetLanIdentity,
  mockListLanPeers,
  mockIssueLanQr,
  mockAcceptLanQr,
  mockPromoteLanPeer,
  mockRevokeLanPeer,
  mockGetCuaStatus,
  mockConfigureBrowserCua,
  mockConfigureComputerCua,
  mockTriggerCuaKillSwitch,
  mockGetRouterConfig,
  mockSetRouterConfig,
  mockSubscribeGraphqlStream,
  mockGlobalToast,
  mockClipboardWrite,
} = vi.hoisted(() => ({
  mockGetStatus: vi.fn(),
  mockGetMetaGraph: vi.fn(),
  mockSearch: vi.fn(),
  mockExecute: vi.fn(),
  mockExplain: vi.fn(),
  mockListReceipts: vi.fn(),
  mockVerifyReceipt: vi.fn(),
  mockListApprovals: vi.fn(),
  mockDecideApproval: vi.fn(),
  mockExportPubkeys: vi.fn(),
  mockExportProvO: vi.fn(),
  mockGetTransportStatus: vi.fn(),
  mockSetTransportModes: vi.fn(),
  mockSetPeerInbound: vi.fn(),
  mockSetResponseCache: vi.fn(),
  mockGetLanIdentity: vi.fn(),
  mockListLanPeers: vi.fn(),
  mockIssueLanQr: vi.fn(),
  mockAcceptLanQr: vi.fn(),
  mockPromoteLanPeer: vi.fn(),
  mockRevokeLanPeer: vi.fn(),
  mockGetCuaStatus: vi.fn(),
  mockConfigureBrowserCua: vi.fn(),
  mockConfigureComputerCua: vi.fn(),
  mockTriggerCuaKillSwitch: vi.fn(),
  mockGetRouterConfig: vi.fn(),
  mockSetRouterConfig: vi.fn(),
  mockSubscribeGraphqlStream: vi.fn(),
  mockGlobalToast: vi.fn(),
  mockClipboardWrite: vi.fn(),
}));

vi.mock("../../lib/api/gap", () => ({
  gapApi: {
    getStatus: mockGetStatus,
    getMetaGraph: mockGetMetaGraph,
    search: mockSearch,
    execute: mockExecute,
    explain: mockExplain,
    listReceipts: mockListReceipts,
    verifyReceipt: mockVerifyReceipt,
    listApprovals: mockListApprovals,
    decideApproval: mockDecideApproval,
    exportPubkeys: mockExportPubkeys,
    exportProvO: mockExportProvO,
    getTransportStatus: mockGetTransportStatus,
    setTransportModes: mockSetTransportModes,
    setPeerInbound: mockSetPeerInbound,
    setResponseCache: mockSetResponseCache,
    getLanIdentity: mockGetLanIdentity,
    listLanPeers: mockListLanPeers,
    issueLanQr: mockIssueLanQr,
    acceptLanQr: mockAcceptLanQr,
    promoteLanPeer: mockPromoteLanPeer,
    revokeLanPeer: mockRevokeLanPeer,
    getCuaStatus: mockGetCuaStatus,
    configureBrowserCua: mockConfigureBrowserCua,
    configureComputerCua: mockConfigureComputerCua,
    triggerCuaKillSwitch: mockTriggerCuaKillSwitch,
    getRouterConfig: mockGetRouterConfig,
    setRouterConfig: mockSetRouterConfig,
    subscribeGraphqlStream: mockSubscribeGraphqlStream,
  },
}));

vi.mock("../../lib/globalToast", () => ({
  globalToast: mockGlobalToast,
}));

import GapExplorerModal from "./GapExplorerModal.svelte";
import GraphProtocolSection from "../settings/GraphProtocolSection.svelte";
import type {
  GapMetaGraph,
  GapStatusSummary,
  PendingApprovalItem,
  StoredReceiptSummary,
} from "../../lib/api/gap";

const SAMPLE_STATUS: GapStatusSummary = {
  protocolVersion: "1.5.1",
  issuer: "did:web:localhost:colima-ui",
  snapshotGeneration: 3,
  branchSetHash: "bhash-0123456789abcd",
  branchCount: 8,
  operationCount: 28,
  readOnlyCount: 16,
  mutatingCount: 12,
  policyVersionHex: "0xabcdef1234567890",
  policyVersionU64: 99,
  ed25519KeyId: "colimaui-ed25519-k1",
  mldsa65KeyId: "colimaui-mldsa65-k2",
  pendingApprovals: 1,
  receiptCount: 4,
  peerInbound: false,
  snapshotCacheHit: true,
  responseCacheEnabled: false,
  operationCacheEnabled: true,
  preParseResponseCache: false,
  ipcFraming: "gapb-v1+ndjson",
  ipcSocketPath: "/tmp/colima-hub.sock",
  transportModes: {
    local_ipc: {
      mode: "local_ipc",
      enabled: true,
      bound_endpoint: "unix:///tmp/colima-hub.sock",
      auxiliary_endpoint: null,
      active_connections: 0,
    },
    offline_lan: {
      mode: "offline_lan",
      enabled: false,
      bound_endpoint: null,
      auxiliary_endpoint: null,
      active_connections: 0,
    },
    http_server: {
      mode: "http_server",
      enabled: true,
      bound_endpoint: "http://127.0.0.1:11420",
      auxiliary_endpoint: null,
      active_connections: 0,
    },
    active_mode_count: 2,
    paired_peers: 1,
  },
  warnings: [],
  endpoints: {
    graphql: "http://127.0.0.1:11420/graphql",
    graphqlStream: "http://127.0.0.1:11420/graphql/stream",
    mcp: "http://127.0.0.1:11420/mcp",
    a2a: "http://127.0.0.1:11420/a2a",
    agUi: "http://127.0.0.1:11420/ag-ui",
    agUiCapabilities: "http://127.0.0.1:11420/ag-ui/capabilities",
    agentCard: "http://127.0.0.1:11420/.well-known/agent-card.json",
    jwks: "http://127.0.0.1:11420/.well-known/gap-jwks.json",
  },
};

const SAMPLE_METAGRAPH: GapMetaGraph = {
  generation: 3,
  branchSetHash: "bhash-0123456789abcd",
  groupCount: 2,
  tokensEstimate: 420,
  branches: [
    {
      id: "vm",
      protocol: "graphql",
      trust: "T0",
      status: "ACTIVE",
      synopsis: "Colima & Lima VM lifecycle",
      nodeCategories: ["VM"],
      edgePredicates: ["HOSTS"],
      operationCount: 4,
      readOnlyCount: 1,
      mutatingCount: 3,
      specHash: "spec-vm-1",
      pinnedDescHash: "desc-vm-1",
    },
    {
      id: "docker",
      protocol: "graphql",
      trust: "T0",
      status: "ACTIVE",
      synopsis: "Containers, Images, Volumes & Networks",
      nodeCategories: ["Container", "Image"],
      edgePredicates: ["RUNS_IMAGE"],
      operationCount: 8,
      readOnlyCount: 4,
      mutatingCount: 4,
      specHash: "spec-docker-1",
      pinnedDescHash: "desc-docker-1",
    },
  ],
};

const SAMPLE_APPROVALS: PendingApprovalItem[] = [
  {
    id: "appr-pending-1",
    taskId: "task-1",
    operation: "containerRemove",
    branch: "docker",
    sideEffect: "IRREVERSIBLE",
    summary: "Remove container web-1 permanently",
    argsHash: "args-hash-111",
    idempotencyKey: "idem-1",
    policyVersionHex: "0xabcdef1234567890",
    status: "PENDING",
    createdAt: "2026-12-06T20:00:00Z",
    expiresAt: "2026-12-06T20:15:00Z",
    decidedBy: null,
    decidedAt: null,
    note: null,
    approvalSignatureHash: null,
  },
  {
    id: "appr-done-2",
    taskId: "task-2",
    operation: "vmDelete",
    branch: "vm",
    sideEffect: "IRREVERSIBLE",
    summary: "Delete VM staging",
    argsHash: "args-hash-222",
    idempotencyKey: "idem-2",
    policyVersionHex: "0xabcdef1234567890",
    status: "DENIED",
    createdAt: "2026-12-06T19:00:00Z",
    expiresAt: "2026-12-06T19:15:00Z",
    decidedBy: "operator",
    decidedAt: "2026-12-06T19:01:00Z",
    note: "Keep staging",
    approvalSignatureHash: "sig-done-222",
  },
];

const SAMPLE_RECEIPTS: StoredReceiptSummary[] = [
  {
    id: "rcpt-1",
    requestId: "req-1",
    operation: "dockerContainers",
    decision: "PERMIT",
    auditSeq: 7,
    auditRecordHash: "audit-hash-7",
    createdAt: "2026-12-06T20:05:00Z",
    cryptosuites: ["eddsa-jcs-2022", "mldsa65-jcs-2026"],
    hasAnchor: true,
    receiptJson: {
      id: "urn:uuid:rcpt-1",
      issuer: "did:web:localhost:colima-ui",
      credentialSubject: { operation: "dockerContainers", auditSeq: 7 },
    },
  },
];

beforeEach(() => {
  vi.clearAllMocks();
  mockGetStatus.mockResolvedValue(SAMPLE_STATUS);
  mockGetMetaGraph.mockResolvedValue(SAMPLE_METAGRAPH);
  mockListApprovals.mockResolvedValue(SAMPLE_APPROVALS);
  mockListReceipts.mockResolvedValue(SAMPLE_RECEIPTS);
  mockGetTransportStatus.mockResolvedValue(SAMPLE_STATUS.transportModes);
  mockGetLanIdentity.mockResolvedValue({
    nodeId: "node-colima-test",
    publicKey: "test-pub-b64",
    fingerprint: "gapfp:v1:deadbeef",
    pairedPeers: 1,
    offlineLanEndpoint: null,
  });
  mockListLanPeers.mockResolvedValue([]);
  mockClipboardWrite.mockResolvedValue(undefined);
  Object.defineProperty(navigator, "clipboard", {
    configurable: true,
    value: { writeText: mockClipboardWrite },
  });
});

afterEach(() => {
  cleanup();
});

describe("GraphProtocolSection", () => {
  it("renders KPI grid, PQC badges, endpoint copy buttons, and opens GapExplorerModal", async () => {
    render(GraphProtocolSection);

    expect(await screen.findByText("#3")).toBeInTheDocument();
    expect(screen.getByText("8 / 28")).toBeInTheDocument();
    expect(screen.getByText("0xabcdef1234...")).toBeInTheDocument();
    expect(screen.getByText("ML-DSA-65")).toBeInTheDocument();
    expect(screen.getByText("Ed25519")).toBeInTheDocument();

    const mcpCopyBtn = screen.getByRole("button", { name: /copy \/mcp$/i });
    await fireEvent.click(mcpCopyBtn);
    await waitFor(() =>
      expect(mockClipboardWrite).toHaveBeenCalledWith(
        "http://127.0.0.1:11420/mcp",
      ),
    );
    expect(mockGlobalToast).toHaveBeenCalledWith(
      "success",
      expect.stringContaining("/mcp"),
    );

    expect(screen.queryByRole("dialog")).toBeNull();
    await fireEvent.click(
      screen.getByRole("button", { name: /open gap explorer/i }),
    );
    expect(await screen.findByRole("dialog")).toBeInTheDocument();
  });
});

describe("GapExplorerModal", () => {
  it("handles closed state, Escape key, and backdrop close", async () => {
    const onClose = vi.fn();
    const { rerender } = render(GapExplorerModal, {
      props: { open: false, onClose },
    });
    expect(screen.queryByRole("dialog")).toBeNull();

    await rerender({ open: true, onClose });
    const dialog = await screen.findByRole("dialog");
    expect(dialog).toHaveAttribute("aria-modal", "true");

    await fireEvent.keyDown(window, { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(1);

    const overlay = dialog.parentElement as HTMLElement;
    await fireEvent.click(overlay);
    expect(onClose).toHaveBeenCalledTimes(2);
  });

  it("supports Playground search, presets, Explain, Execute with receipt, and Inspect Receipt shortcut", async () => {
    mockSearch.mockResolvedValue({
      query: "docker",
      totalHits: 1,
      tokensEstimate: 45,
      hits: [
        {
          id: "docker.dockerContainers",
          branch: "docker",
          kind: "QUERY",
          sideEffect: "NONE",
          trust: "T0",
          description: "List running containers",
          skeleton: "dockerContainers { id name state }",
          score: 0.95,
        },
      ],
    });
    mockExplain.mockResolvedValue({
      valid: true,
      operationKind: "QUERY",
      branchesTouched: ["docker"],
      operations: ["dockerContainers"],
      estimatedCost: 14,
      maxDepth: 2,
      aliasCount: 0,
      decision: "PERMIT",
      requiresApproval: false,
      warnings: [],
    });
    mockExecute.mockResolvedValue({
      data: { dockerContainers: [{ id: "c1", name: "web" }] },
      extensions: {
        gap: {
          snapshotGeneration: 3,
          policyVersionHex: "0xabcdef1234567890",
          estimatedCost: 14,
          decision: "PERMIT",
          receipt: {
            id: "urn:uuid:rcpt-exec-9",
            proof: [{ cryptosuite: "mldsa65-jcs-2026" }],
          },
        },
      },
    });

    render(GapExplorerModal, { props: { open: true, onClose: () => {} } });

    expect(await screen.findByText("docker")).toBeInTheDocument();

    // Search
    const searchInput = screen.getByRole("textbox", {
      name: /search operations/i,
    });
    await fireEvent.input(searchInput, { target: { value: "docker" } });
    await fireEvent.click(screen.getByRole("button", { name: /^search$/i }));
    await waitFor(() => expect(mockSearch).toHaveBeenCalledWith("docker", 8));
    expect(screen.getByText("docker.dockerContainers")).toBeInTheDocument();

    // Presets
    await fireEvent.click(
      screen.getByRole("button", { name: /live containers/i }),
    );
    const editor = document.getElementById("gap-ql-editor") as HTMLTextAreaElement;
    expect(editor.value).toContain("LiveContainersSnapshot");
    expect(editor.value).toContain("containers(input:");

    await fireEvent.click(
      screen.getByRole("button", { name: /resolve container intent/i }),
    );
    expect(editor.value).toContain("resolve");

    // Load search hit skeleton
    await fireEvent.click(screen.getByRole("button", { name: /load query/i }));
    expect(editor.value).toContain("dockerContainers");

    // Explain
    await fireEvent.click(screen.getByRole("button", { name: /^explain$/i }));
    await waitFor(() => expect(mockExplain).toHaveBeenCalled());
    expect(screen.getByTestId("gap-explain-report")).toBeInTheDocument();

    // Check receipt opt-in and Execute
    const receiptCheckbox = screen.getByLabelText(/attach w3c vc/i);
    await fireEvent.click(receiptCheckbox);
    await fireEvent.click(screen.getByRole("button", { name: /^execute$/i }));

    await waitFor(() =>
      expect(mockExecute).toHaveBeenCalledWith({
        query: editor.value,
        includeReceipt: true,
      }),
    );

    expect(screen.getByTestId("gap-policy-cost-bar")).toBeInTheDocument();
    const inspectBtn = screen.getByRole("button", { name: /inspect receipt/i });
    await fireEvent.click(inspectBtn);

    // Switched to Tab 3 with receipt preloaded
    const verifierBox = screen.getByRole("textbox", {
      name: /offline pqc receipt verifier/i,
    }) as HTMLTextAreaElement;
    expect(verifierBox.value).toContain("urn:uuid:rcpt-exec-9");
  });

  it("supports Approval Queue approve/deny decisions and displays approvalSignatureHash", async () => {
    mockDecideApproval.mockResolvedValue({
      approval: {
        ...SAMPLE_APPROVALS[0],
        status: "APPROVED",
        decidedBy: "local-operator",
        note: "verified safe",
        approvalSignatureHash: "sig-approved-999",
      },
    });

    render(GapExplorerModal, {
      props: { open: true, initialTab: "approvals", onClose: () => {} },
    });

    expect(await screen.findByText("containerRemove")).toBeInTheDocument();
    expect(screen.getByText("vmDelete")).toBeInTheDocument();

    const noteInput = screen.getByPlaceholderText(/optional decision note/i);
    await fireEvent.input(noteInput, { target: { value: "verified safe" } });

    await fireEvent.click(screen.getByRole("button", { name: /^approve$/i }));

    await waitFor(() =>
      expect(mockDecideApproval).toHaveBeenCalledWith(
        "appr-pending-1",
        "APPROVE",
        "verified safe",
        "task-1",
      ),
    );
    expect(screen.getByTestId("approval-sig-appr-pending-1")).toHaveTextContent(
      "sig-approved-999",
    );
  });

  it("supports Offline PQC Receipt Verifier and JWK / PROV-O exports", async () => {
    const createObjectUrlSpy = vi
      .spyOn(URL, "createObjectURL")
      .mockReturnValue("blob:mock-gap-export");
    const revokeObjectUrlSpy = vi
      .spyOn(URL, "revokeObjectURL")
      .mockImplementation(() => {});
    const anchorClickSpy = vi
      .spyOn(HTMLAnchorElement.prototype, "click")
      .mockImplementation(() => {});

    mockVerifyReceipt.mockResolvedValue({
      valid: true,
      classicalValid: true,
      pqcValid: true,
      anchorValid: true,
      receiptId: "urn:uuid:rcpt-1",
      policyVersionHex: "0xabcdef1234567890",
      auditSeq: 7,
      error: null,
    });
    mockExportPubkeys.mockResolvedValue({
      issuer: "did:web:localhost:colima-ui",
      ed25519KeyId: "ed-k1",
      mldsa65KeyId: "pqc-k2",
      ed25519Jwk: { kty: "OKP", crv: "Ed25519" },
      mldsa65Jwk: { kty: "AKP", alg: "ML-DSA-65" },
      jwks: { keys: [] },
    });
    mockExportProvO.mockResolvedValue({
      "@context": { prov: "http://www.w3.org/ns/prov#" },
      "@graph": [],
    });

    try {
      render(GapExplorerModal, {
        props: { open: true, initialTab: "receipts", onClose: () => {} },
      });

      const receiptBtn = await screen.findByRole("button", {
        name: /dockerContainers/i,
      });
      expect(screen.getByText("eddsa-jcs-2022")).toBeInTheDocument();
      expect(screen.getByText("mldsa65-jcs-2026")).toBeInTheDocument();
      expect(screen.getByText("AuditAnchorV2")).toBeInTheDocument();

      await fireEvent.click(receiptBtn);

      const requirePqcBox = screen.getByLabelText(/require post-quantum/i);
      await fireEvent.click(requirePqcBox);
      await fireEvent.click(
        screen.getByRole("button", { name: /verify receipt/i }),
      );

      await waitFor(() =>
        expect(mockVerifyReceipt).toHaveBeenCalledWith(
          expect.stringContaining("urn:uuid:rcpt-1"),
          true,
          undefined,
        ),
      );
      const report = await screen.findByTestId("gap-verify-report");
      expect(report).toHaveTextContent("Receipt Verified");
      expect(report).toHaveTextContent("#7");

      await fireEvent.click(screen.getByRole("button", { name: /export jwks/i }));
      await waitFor(() => expect(mockExportPubkeys).toHaveBeenCalledTimes(1));

      await fireEvent.click(
        screen.getByRole("button", { name: /export w3c prov-o/i }),
      );
      await waitFor(() => expect(mockExportProvO).toHaveBeenCalledWith(20));
      expect(anchorClickSpy).toHaveBeenCalledTimes(2);
    } finally {
      createObjectUrlSpy.mockRestore();
      revokeObjectUrlSpy.mockRestore();
      anchorClickSpy.mockRestore();
    }
  });

  it("renders Agents & Clients tab snippets and copies client configs", async () => {
    render(GapExplorerModal, {
      props: { open: true, initialTab: "clients", onClose: () => {} },
    });

    expect(
      await screen.findByText(/Stdio MCP \(`cui mcp`\)/i),
    ).toBeInTheDocument();
    expect(screen.getAllByText(/cui gap query/i).length).toBeGreaterThanOrEqual(
      1,
    );
    expect(
      screen.getAllByText(/\/.well-known\/agent-card\.json/i).length,
    ).toBeGreaterThanOrEqual(1);
    expect(screen.getAllByText(/\/mcp\b/i).length).toBeGreaterThanOrEqual(1);
    expect(screen.getAllByText(/\/graphql/i).length).toBeGreaterThanOrEqual(1);
    expect(screen.getAllByText(/\/ag-ui/i).length).toBeGreaterThanOrEqual(1);

    const copyButtons = screen.getAllByRole("button", { name: /^copy$/i });
    expect(copyButtons.length).toBeGreaterThanOrEqual(6);
    await fireEvent.click(copyButtons[0]);
    await waitFor(() =>
      expect(mockClipboardWrite).toHaveBeenCalledWith(
        expect.stringContaining('"cui"'),
      ),
    );
  });

  it("displays real branch count (not groupCount) and supports GAP v1.5.1 cost & executionReceipt", async () => {
    mockGetMetaGraph.mockResolvedValue({
      ...SAMPLE_METAGRAPH,
      groupCount: 255, // Legacy server field; must not be shown as branch count
    });
    mockExecute.mockResolvedValue({
      data: {
        __metaGraph: { generation: 3, groupCount: 255 },
      },
      extensions: {
        gap: {
          cost: { actual: 2, planned: 5 },
          generation: 3,
          partial: false,
        },
        executionReceipt: {
          id: "urn:uuid:rcpt-v126-1",
          proof: [{ cryptosuite: "mldsa65-jcs-2026" }],
        },
      },
    });

    render(GapExplorerModal, { props: { open: true, onClose: () => {} } });

    expect(
      await screen.findByText(/Gen #3 · 2 branches · 12 ops · ~420 tokens/i),
    ).toBeInTheDocument();
    expect(screen.queryByText(/255 branches/i)).not.toBeInTheDocument();

    const receiptCheckbox = screen.getByLabelText(/attach w3c vc/i);
    await fireEvent.click(receiptCheckbox);
    await fireEvent.click(screen.getByRole("button", { name: /^execute$/i }));

    const costBar = await screen.findByTestId("gap-policy-cost-bar");
    expect(costBar).toHaveTextContent("ALLOW");
    expect(costBar).toHaveTextContent("2 / 5");
    expect(costBar).toHaveTextContent("0xabcdef1234...");

    const inspectBtn = screen.getByRole("button", { name: /inspect receipt/i });
    await fireEvent.click(inspectBtn);

    const verifierBox = screen.getByRole("textbox", {
      name: /offline pqc receipt verifier/i,
    }) as HTMLTextAreaElement;
    expect(verifierBox.value).toContain("urn:uuid:rcpt-v126-1");
  });

  it("supports Mesh & LAN transport toggles and peer promote/revoke lifecycle", async () => {
    mockListLanPeers.mockResolvedValue([
      {
        peerId: "peer-qr-1",
        endpoint: "lan+pqc://127.0.0.1:4443",
        pinnedIp: "127.0.0.1",
        publicKey: "pk-1",
        fingerprint: "gapfp:v1:123456",
        trustTier: "T2",
        status: "ACTIVE",
        pairedAt: "2026-12-13T00:00:00Z",
        promotedAt: null,
        lastVerifiedAt: null,
        driftDetectedAt: null,
      },
    ]);
    mockPromoteLanPeer.mockResolvedValue({ peerId: "peer-qr-1", trustTier: "T1" });
    mockRevokeLanPeer.mockResolvedValue({
      revoked: true,
      peerId: "peer-qr-1",
      endpoint: "lan+pqc://127.0.0.1:4443",
      purgedFingerprint: "gapfp:v1:123456",
    });

    render(GapExplorerModal, {
      props: { open: true, initialTab: "mesh", onClose: () => {} },
    });

    expect(await screen.findByText("node-colima-test")).toBeInTheDocument();
    expect(await screen.findByTestId("lan-peer-peer-qr-1")).toBeInTheDocument();

    await fireEvent.click(screen.getByRole("button", { name: /promote to t1/i }));
    await waitFor(() =>
      expect(mockPromoteLanPeer).toHaveBeenCalledWith("peer-qr-1"),
    );

    await fireEvent.click(screen.getByRole("button", { name: /^revoke$/i }));
    await waitFor(() =>
      expect(mockRevokeLanPeer).toHaveBeenCalledWith("peer-qr-1"),
    );
  });

  it("opens the Computer-Use (CUA) tab and triggers the Emergency Kill Switch", async () => {
    const cuaIdle = {
      browser: {
        enabled: true,
        trustTier: "T2",
        killSwitchTripped: false,
        cdpEndpoint: "ws://127.0.0.1:9222/devtools/browser",
        allowedHosts: ["example.com"],
        webmcpEnabled: true,
        allowScreenshots: false,
        allowSetOfMark: false,
        maxActionsPerSession: 100,
        sessionTimeoutMs: 30000,
      },
      computer: {
        enabled: false,
        trustTier: "T2",
        isolation: "sandboxed",
        driver: "sandboxed",
        killSwitchTripped: false,
        allowedApps: ["Notes"],
        deniedAppsCount: 23,
        allowScreenshots: false,
        allowSetOfMark: false,
        maxActionsPerSession: 100,
        sessionTimeoutMs: 30000,
      },
      responseCacheExcludesCua: true,
      executionTierPriority: true,
    };
    mockGetCuaStatus.mockResolvedValue(cuaIdle);
    mockGetRouterConfig.mockResolvedValue({
      provider: "local",
      endpoint: null,
      model: null,
      apiKeyEnv: null,
      pqcTlsMode: "hybrid_preferred",
      timeoutMs: 400,
      minConfidence: null,
      maxLen: null,
      activeBackend: "local",
    });
    mockTriggerCuaKillSwitch.mockResolvedValue({
      ...cuaIdle,
      browser: { ...cuaIdle.browser, enabled: false, killSwitchTripped: true },
    });

    render(GapExplorerModal, {
      props: { open: true, onClose: () => {} },
    });

    await fireEvent.click(screen.getByRole("tab", { name: /Computer-Use \(CUA\)/i }));
    expect(await screen.findByTestId("gap-cua-panel")).toBeInTheDocument();

    await fireEvent.click(screen.getByRole("button", { name: /Emergency Kill Switch/i }));
    await waitFor(() =>
      expect(mockTriggerCuaKillSwitch).toHaveBeenCalledWith("all", true),
    );
  });
});
