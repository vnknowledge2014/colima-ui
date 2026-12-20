import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { render, cleanup, screen, waitFor } from "@testing-library/svelte";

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
      if (op === "gapStatus") {
        return {
          protocolVersion: "1.5.1",
          issuer: "did:web:localhost:colima-ui",
          snapshotGeneration: 1,
          branchSetHash: "abc",
          branchCount: 8,
          operationCount: 311,
          readOnlyCount: 161,
          mutatingCount: 150,
          policyVersionHex: "0x1",
          policyVersionU64: 1,
          ed25519KeyId: "k1",
          mldsa65KeyId: "k2",
          pendingApprovals: 0,
          receiptCount: 0,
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

  it("renders Settings sections, TLS trust metrics, and About badge", async () => {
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
    expect(screen.getByRole("searchbox", { name: /search settings/i })).toBeInTheDocument();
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
    });
  });
});
