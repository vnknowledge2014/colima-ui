import { gapOp } from "./gapClient";

export interface ExtensionAction {
  id: string;
  label: string;
  description: string;
  kind: "query" | "mutation";
  gapOp: string;
  defaultInput: unknown;
  requireConfirm: boolean;
}

export interface ExtensionWidget {
  id: string;
  title: string;
  gapOp: string;
  valuePath: string;
}

export interface ExtensionManifest {
  id: string;
  name: string;
  version: string;
  description: string;
  author: string;
  category: string;
  actions: ExtensionAction[];
  widgets: ExtensionWidget[];
}

export interface ExtensionSummary extends ExtensionManifest {
  builtIn: boolean;
  enabled: boolean;
  source: "builtin" | "user" | string;
  installedAt: string;
}

export interface ExtensionValidationReport {
  valid: boolean;
  errors: string[];
  warnings: string[];
  manifest: ExtensionManifest | null;
}

export interface ExtensionActionResult {
  extensionId: string;
  actionId: string;
  gapOp: string;
  ok: boolean;
  data: unknown;
  receiptId: string | null;
}

export const extensionsApi = {
  list: () => gapOp<ExtensionSummary[]>("query", "extensionsList"),
  validate: (manifest: string) =>
    gapOp<ExtensionValidationReport>("query", "extensionValidate", { manifest }),
  install: (manifest: string) =>
    gapOp<ExtensionSummary>("mutation", "extensionInstall", { manifest }),
  setEnabled: (id: string, enabled: boolean) =>
    gapOp<ExtensionSummary>("mutation", "extensionSetEnabled", { id, enabled }),
  remove: (id: string) =>
    gapOp<{ removed: string }>("mutation", "extensionRemove", { id }),
  runAction: (
    id: string,
    actionId: string,
    actionInput?: unknown,
    dryRun = false,
  ) =>
    gapOp<ExtensionActionResult>("mutation", "extensionRunAction", {
      id,
      actionId,
      ...(actionInput !== undefined ? { actionInput } : {}),
      dryRun,
    }),
};
