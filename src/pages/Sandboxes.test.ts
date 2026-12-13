import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { render, cleanup, screen, fireEvent, waitFor } from "@testing-library/svelte";

const {
  mockList,
  mockBranches,
  mockCreate,
  mockDiff,
  mockExportPatch,
  mockApplyPatch,
  mockRemove,
  mockMcpConfig,
  mockConfirm,
  mockToast,
} = vi.hoisted(() => ({
  mockList: vi.fn(),
  mockBranches: vi.fn(),
  mockCreate: vi.fn(),
  mockDiff: vi.fn(),
  mockExportPatch: vi.fn(),
  mockApplyPatch: vi.fn(),
  mockRemove: vi.fn(),
  mockMcpConfig: vi.fn(),
  mockConfirm: vi.fn(),
  mockToast: vi.fn(),
}));

vi.mock("../lib/api/sandbox", () => ({
  codingSandboxApi: {
    list: mockList,
    branches: mockBranches,
    create: mockCreate,
    exec: vi.fn(),
    diff: mockDiff,
    exportPatch: mockExportPatch,
    applyPatch: mockApplyPatch,
    remove: mockRemove,
    mcpConfig: mockMcpConfig,
  },
}));

vi.mock("../store/confirm.svelte", () => ({
  confirm: mockConfirm,
}));

vi.mock("../lib/globalToast", () => ({
  globalToast: mockToast,
}));

import Sandboxes from "./Sandboxes.svelte";

const SAMPLE_SANDBOX = {
  id: "sb-0011223344",
  name: "agent-fix",
  repoPath: "/Users/mike/projects/demo-repo",
  reference: "main",
  baseCommit: "abcdef1234567890",
  image: "ubuntu:24.04",
  workspacePath: "/Users/mike/.colima-ui/sandboxes/sb-0011223344/workspace",
  containerId: "cid-123",
  containerName: "colimaui-sb-0011223344",
  allowNetwork: false,
  workspaceOnly: false,
  status: "running",
  createdAt: "2026-12-14T00:00:00Z",
};

describe("Sandboxes", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mockList.mockResolvedValue([SAMPLE_SANDBOX]);
    mockBranches.mockResolvedValue([
      { name: "main", commit: "abcdef1", isHead: true },
    ]);
    mockDiff.mockResolvedValue({
      id: "sb-0011223344",
      baseCommit: "abcdef1234567890",
      filesChanged: 1,
      insertions: 2,
      deletions: 0,
      truncated: false,
      diff: "+console.log('sandbox');",
    });
    mockMcpConfig.mockResolvedValue({
      scope: "sandbox",
      target: "sb-0011223344",
      command: "cui",
      args: ["sandbox", "mcp", "--sandbox", "sb-0011223344"],
      mcpServersJson: {
        mcpServers: {
          "colima-sandbox-sandbox": {
            command: "cui",
            args: ["sandbox", "mcp", "--sandbox", "sb-0011223344"],
          },
        },
      },
    });
    mockExportPatch.mockResolvedValue({
      id: "sb-0011223344",
      baseCommit: "abcdef1234567890",
      filesChanged: 1,
      bytes: 42,
      sha256: "a".repeat(64),
      patch: "+patch",
      writtenPath: null,
    });
    mockApplyPatch.mockResolvedValue({
      id: "sb-0011223344",
      repoPath: "/Users/mike/projects/demo-repo",
      dryRun: true,
      canApply: true,
      applied: false,
      message: "Patch applies cleanly (1 file(s)); dry-run only",
      filesChanged: 1,
      diff: "+patch",
    });
    mockConfirm.mockResolvedValue(true);
  });

  afterEach(() => {
    cleanup();
  });

  it("renders sandboxes, inspects diff/Scoped MCP, and checks patch cleanly", async () => {
    render(Sandboxes);

    expect(await screen.findByText("agent-fix")).toBeInTheDocument();
    expect(screen.getByText("sb-0011223344")).toBeInTheDocument();

    await fireEvent.click(
      screen.getByRole("button", { name: /inspect & diff/i }),
    );

    expect(await screen.findByTestId("sandbox-inspector")).toBeInTheDocument();
    await waitFor(() =>
      expect(mockDiff).toHaveBeenCalledWith("sb-0011223344"),
    );
    expect(screen.getByText(/\+console\.log\('sandbox'\);/)).toBeInTheDocument();
    expect(screen.getByText(/colima-sandbox-sandbox/)).toBeInTheDocument();

    await fireEvent.click(screen.getByRole("button", { name: /export patch/i }));
    await waitFor(() =>
      expect(mockExportPatch).toHaveBeenCalledWith("sb-0011223344"),
    );

    await fireEvent.click(screen.getByRole("button", { name: /check patch/i }));
    await waitFor(() =>
      expect(mockApplyPatch).toHaveBeenCalledWith(
        "sb-0011223344",
        undefined,
        true,
      ),
    );
    expect(await screen.findByText(/Patch applies cleanly/i)).toBeInTheDocument();
  });
});
