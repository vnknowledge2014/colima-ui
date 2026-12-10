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
      data: { __metaGraph: { generation: 1, groupCount: 7, tokensEstimate: 100, branches: [] } },
    });
    mockGapOp.mockImplementation(async (_kind: string, op: string) => {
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
          protocolVersion: "1.2.6",
          issuer: "did:web:localhost:colima-ui",
          snapshotGeneration: 1,
          branchSetHash: "abc",
          branchCount: 7,
          operationCount: 255,
          readOnlyCount: 112,
          mutatingCount: 143,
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

    expect(screen.getByText("About ColimaUI")).toBeInTheDocument();
    expect(await screen.findByText("291")).toBeInTheDocument();
    await waitFor(() => {
      expect(mockGapOp).toHaveBeenCalledWith("query", "tlsTrustStatus");
      expect(mockGapOp).toHaveBeenCalledWith("query", "gapStatus");
    });
  });
});
