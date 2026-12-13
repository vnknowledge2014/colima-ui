import { gapOp } from "./gapClient";

// ===== Shell Sandbox API =====

export const sandboxApi = {
  execute: (command: string) =>
    gapOp<{ stdout: string; stderr: string; exit_code: number }>(
      "mutation",
      "sandboxExecute",
      { command },
    ),
  executeApproved: (command: string) =>
    gapOp<{ stdout: string; stderr: string; exit_code: number }>(
      "mutation",
      "sandboxExecuteApproved",
      { command },
    ),
};

// ===== Git-Backed AI Coding Sandboxes API (`sandbox` branch) =====

export interface GitBranchInfo {
  name: string;
  commit: string;
  isHead: boolean;
}

export interface SandboxMeta {
  id: string;
  name: string;
  repoPath: string;
  reference: string;
  baseCommit: string;
  image: string;
  workspacePath: string;
  containerId?: string | null;
  containerName: string;
  allowNetwork: boolean;
  workspaceOnly: boolean;
  status: string;
  createdAt: string;
}

export interface SandboxDiffReport {
  id: string;
  baseCommit: string;
  filesChanged: number;
  insertions: number;
  deletions: number;
  truncated: boolean;
  diff: string;
}

export interface SandboxPatchReport {
  id: string;
  baseCommit: string;
  filesChanged: number;
  bytes: number;
  sha256: string;
  patch: string;
  writtenPath?: string | null;
}

export interface SandboxApplyReport {
  id: string;
  repoPath: string;
  dryRun: boolean;
  canApply: boolean;
  applied: boolean;
  message: string;
  filesChanged: number;
  diff: string;
}

export interface SandboxExecReport {
  id: string;
  exitCode: number;
  stdout: string;
  stderr: string;
}

export interface SandboxMcpConfigReport {
  scope: string;
  target: string;
  command: string;
  args: string[];
  mcpServersJson: Record<string, unknown>;
}

export const codingSandboxApi = {
  list: async (): Promise<SandboxMeta[]> => {
    const raw = await gapOp<SandboxMeta[]>("query", "sandboxList");
    return Array.isArray(raw) ? raw : [];
  },

  branches: async (repo: string): Promise<GitBranchInfo[]> => {
    const raw = await gapOp<GitBranchInfo[]>("query", "sandboxBranches", {
      repo,
    });
    return Array.isArray(raw) ? raw : [];
  },

  create: (input: {
    name: string;
    repo: string;
    reference?: string;
    image?: string;
    allowNetwork?: boolean;
    workspaceOnly?: boolean;
  }) => gapOp<SandboxMeta>("mutation", "sandboxCreate", { ...input }),

  exec: (id: string, argv: string[]) =>
    gapOp<SandboxExecReport>("mutation", "sandboxExec", { id, argv }),

  diff: (id: string) => gapOp<SandboxDiffReport>("query", "sandboxDiff", { id }),

  exportPatch: (id: string, outputPath?: string) =>
    gapOp<SandboxPatchReport>("mutation", "sandboxExportPatch", {
      id,
      ...(outputPath ? { outputPath } : {}),
    }),

  applyPatch: (id: string, repo?: string, dryRun = true) =>
    gapOp<SandboxApplyReport>("mutation", "sandboxApplyPatch", {
      id,
      ...(repo ? { repo } : {}),
      dryRun,
    }),

  remove: (id: string) =>
    gapOp<{ removed: boolean; id: string }>("mutation", "sandboxRemove", { id }),

  mcpConfig: (scope: "sandbox" | "repo", target: string) =>
    gapOp<SandboxMcpConfigReport>("query", "sandboxMcpConfig", { scope, target }),
};
