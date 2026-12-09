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
