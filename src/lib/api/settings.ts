import { gapOp } from "./gapClient";

// ===== Settings API =====

export const settingsApi = {
  getAll: () =>
    gapOp<Record<string, string>>("query", "allSettings"),
  get: (key: string) =>
    gapOp<string | null>("query", "setting", { key }),
  set: (key: string, value: string) =>
    gapOp<string>("mutation", "setSetting", { key, value }),
};
