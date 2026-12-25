import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { render, cleanup, screen, waitFor, fireEvent } from "@testing-library/svelte";

const { mockGapOp, mockGapExecute, mockInvokeThinShell } = vi.hoisted(() => ({
  mockGapOp: vi.fn(),
  mockGapExecute: vi.fn(),
  mockInvokeThinShell: vi.fn(),
}));

vi.mock("../lib/api/gapClient", () => ({
  gapOp: mockGapOp,
  gapExecute: mockGapExecute,
  gapDecide: vi.fn(),
  gapSubscribe: vi.fn(() => () => {}),
}));

vi.mock("../lib/api/client", () => ({
  invokeThinShell: mockInvokeThinShell,
  isTauri: () => false,
  resolveApiBase: vi.fn().mockResolvedValue("http://127.0.0.1:11420"),
  getApiToken: vi.fn().mockResolvedValue("tok"),
  apiHealth: vi.fn().mockResolvedValue({ ok: true }),
  THIN_SHELL_COMMANDS: [],
}));

vi.mock("../lib/globalToast", () => ({
  globalToast: vi.fn(),
}));

import Settings from "./Settings.svelte";

describe("Settings.svelte", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mockInvokeThinShell.mockResolvedValue({
      backend: "macos-keychain",
      storedProviders: [],
      migratedCount: 0,
      plaintextRemaining: 0,
    });
    mockGapExecute.mockResolvedValue({
      data: { __metaGraph: { generation: 1, groupCount: 8, tokensEstimate: 100, branches: [] } },
    });
    mockGapOp.mockImplementation(async (_kind: string, op: string) => {
      if (op === "cliInstallStatus") {
        return {
          status: "missing",
          installedPath: null,
          bundledPath: "/Applications/ColimaUI.app/Contents/Resources/resources/bin/cui",
          targetPath: "/usr/local/bin/cui",
          translocated: false,
          canInstall: true,
          version: "0.4.0",
          manualCommand:
            "sudo mkdir -p '/usr/local/bin' && sudo ln -sf '/Applications/ColimaUI.app/Contents/Resources/resources/bin/cui' '/usr/local/bin/cui'",
          hint: null,
        };
      }
      if (op === "registryPresets") {
        return [
          {
            id: "dockerhub",
            name: "Docker Hub",
            server: "docker.io",
            category: "public",
            hint: "Default public & Docker Hub Pro registry",
          },
          {
            id: "ghcr",
            name: "GitHub Container Registry",
            server: "ghcr.io",
            category: "public",
            hint: "Use a GitHub PAT with write:packages",
          },
        ];
      }
      if (op === "registryList" || op === "extensionsList") {
        return [];
      }
      if (op === "gapRouterConfig") {
        return {
          provider: "local",
          endpoint: null,
          model: null,
          apiKeyEnv: null,
          pqcTlsMode: "hybrid_preferred",
          timeoutMs: 400,
          minConfidence: null,
          maxLen: null,
          activeBackend: "local:colima-s1-calibrated",
          usingNativeS1: false,
          degradedWarning: null,
        };
      }
      if (op === "registryProxyGet") {
        return {
          mode: "inherited",
          httpProxy: "",
          httpsProxy: "",
          noProxy: "localhost,127.0.0.1",
        };
      }
      if (op === "tlsTrustStatus") {
        return {
          osRootsLoaded: 150,
          mozillaRootsLoaded: 140,
          customEnvRootsLoaded: 1,
          totalRoots: 291,
          osErrors: [],
          customCaEnvVar: null,
        };
      }
      if (op === "containerModes") {
        return {
          profile: "default",
          activeMode: "normal",
          autoSave: true,
          confirmBeforeSwitch: false,
          linkVmResources: false,
          autoRestartVm: false,
          pinnedContainers: ["traefik"],
          lastSwitchedAt: 1700000000,
          inSync: true,
          liveRunningCount: 1,
          unsavedAdded: [],
          unsavedRemoved: [],
          modes: [
            { mode: "minimum", initialized: false, savedCount: 0, containers: [], updatedAt: 0, source: "none", vmProfile: { cpu: 2, memoryGib: 4 } },
            { mode: "normal", initialized: true, savedCount: 1, containers: [{ name: "web", lastId: "1", image: "nginx", desiredState: "running" }], updatedAt: 1700000000, source: "auto", vmProfile: { cpu: 4, memoryGib: 8 } },
            { mode: "maximum", initialized: false, savedCount: 0, containers: [], updatedAt: 0, source: "none", vmProfile: { cpu: 8, memoryGib: 16 } },
          ],
        };
      }
      if (op === "gapStatus") {
        return {
          protocolVersion: "2.0.1",
          issuer: "did:web:localhost:colima-ui",
          snapshotGeneration: 1,
          branchSetHash: "abc",
          branchCount: 8,
          operationCount: 321,
          readOnlyCount: 164,
          mutatingCount: 157,
          policyVersionHex: "0x1",
          policyVersionU64: 1,
          ed25519KeyId: "k1",
          mldsa65KeyId: "k2",
          pendingApprovals: 0,
          receiptCount: 0,
          peerInbound: false,
          subgraph: {
            ngcUdsEnabled: true,
            ngcUdsBound: true,
            ngcUdsSocket: "/Users/test/.gap/run/colima-ui.sock",
            ngcUdsError: null,
            httpServerEnabled: true,
            httpServerRunning: true,
            pureChildMode: false,
            peerCallableOps: 300,
            cuiBinaryPath: "/Users/test/.cargo/bin/cui",
            cuiSha256: "abcdef",
            unixGapToml: "[[branches]]\nid = \"colima_ui\"\n[branches.peer]\ntransport = \"unix\"",
            stdioGapToml: "[[branches]]\nid = \"colima_ui\"\n[branches.peer]\ntransport = \"stdio\"",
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
      }
      if (op === "gapRouterConfig") {
        return {
          provider: "local",
          endpoint: null,
          model: null,
          apiKeyEnv: null,
          pqcTlsMode: "hybrid_preferred",
          timeoutMs: 400,
          minConfidence: null,
          maxLen: null,
          activeBackend: "local:colima-s1-calibrated",
          usingNativeS1: false,
          degradedWarning: null,
        };
      }
      return [];
    });
  });

  afterEach(() => {
    cleanup();
  });

  it("renders 5-category Settings tabs, switches categories, jumps via search, and loads API sections", async () => {
    render(Settings, {
      props: {
        systemInfo: {
          colima_installed: true,
          docker_installed: true,
          lima_installed: true,
          colima_version: "colima version 0.10.3",
          docker_version: "29.2.1",
          lima_version: "2.0.3",
        },
      },
    });

    expect(screen.getAllByText("About ColimaUI").length).toBeGreaterThanOrEqual(1);
    expect(screen.getByRole("navigation", { name: /settings sections/i })).toBeInTheDocument();
    const tabs = screen.getAllByRole("tab");
    expect(tabs.map((t) => t.textContent?.trim())).toEqual([
      "General",
      "Runtime & Containers",
      "Registries & Security",
      "AI & Decision Engine",
      "Protocol & Extensions",
    ]);
    const searchBox = screen.getByRole("searchbox", { name: /search settings/i });
    expect(searchBox).toBeInTheDocument();

    // Switch to Runtime & Containers and verify Container Modes settings card
    await fireEvent.click(screen.getByRole("tab", { name: /runtime & containers/i }));
    expect(screen.getByRole("tab", { name: /runtime & containers/i })).toHaveAttribute("aria-selected", "true");
    expect(await screen.findByText(/Auto-save last used containers/i)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /AI Suggest by Hardware/i })).toBeInTheDocument();

    // Search cross-category for registries and jump directly into Registries & Security tab
    await fireEvent.input(searchBox, { target: { value: "keychain" } });
    const hit = await screen.findByRole("option", { name: /Container Registries & Proxy/i });
    await fireEvent.click(hit);
    expect(screen.getByRole("tab", { name: /registries & security/i })).toHaveAttribute("aria-selected", "true");
    expect(searchBox).toHaveValue("");

    expect(await screen.findByText("291")).toBeInTheDocument();
    expect(await screen.findByText("Docker Hub (docker.io)")).toBeInTheDocument();
    await waitFor(() => {
      expect(mockGapOp).toHaveBeenCalledWith("query", "tlsTrustStatus");
      expect(mockGapOp).toHaveBeenCalledWith("query", "gapStatus");
      expect(mockGapOp).toHaveBeenCalledWith("query", "gapRouterConfig");
      expect(mockGapOp).toHaveBeenCalledWith("query", "cliInstallStatus");
      expect(mockGapOp).toHaveBeenCalledWith("query", "registryPresets");
      expect(mockGapOp).toHaveBeenCalledWith("query", "registryList");
      expect(mockGapOp).toHaveBeenCalledWith("query", "registryProxyGet");
      expect(mockGapOp).toHaveBeenCalledWith("query", "containerModes", { profile: "default" });
    });
    await fireEvent.click(screen.getByRole("tab", { name: /protocol & extensions/i }));
    expect(await screen.findByText(/NGC Subgraph Socket/i)).toBeInTheDocument();
    expect(await screen.findByText(/Connect to a Master Supergraph/i)).toBeInTheDocument();
  });
});
