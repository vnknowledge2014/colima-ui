import { describe, expect, it, vi, beforeEach } from "vitest";
import { render, screen, fireEvent } from "@testing-library/svelte";

const { mockExtensionsApi } = vi.hoisted(() => ({
  mockExtensionsApi: {
    list: vi.fn(),
    validate: vi.fn(),
    install: vi.fn(),
    setEnabled: vi.fn(),
    remove: vi.fn(),
    runAction: vi.fn(),
  },
}));

vi.mock("../../lib/api/extensions", () => ({
  extensionsApi: mockExtensionsApi,
}));

vi.mock("../../lib/globalToast", () => ({
  globalToast: vi.fn(),
}));

import ExtensionsSettings from "./ExtensionsSettings.svelte";

const SAMPLE_EXTS = [
  {
    id: "gap-audit-pack",
    name: "GraphProtocol Audit Pack",
    version: "1.0.0",
    description: "Inspect GAP v2.0.1 supergraph health and receipts.",
    author: "ColimaUI",
    category: "security",
    actions: [
      {
        id: "gateway-status",
        label: "Gateway Status",
        description: "Check gateway",
        kind: "query" as const,
        gapOp: "gapStatus",
        defaultInput: {},
        requireConfirm: false,
      },
      {
        id: "prune-test",
        label: "Dangerous Action",
        description: "Confirm first",
        kind: "mutation" as const,
        gapOp: "pruneImages",
        defaultInput: {},
        requireConfirm: true,
      },
    ],
    widgets: [],
    builtIn: true,
    enabled: true,
    source: "builtin",
    installedAt: "bundled",
  },
];

describe("ExtensionsSettings", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mockExtensionsApi.list.mockResolvedValue(SAMPLE_EXTS);
    mockExtensionsApi.runAction.mockResolvedValue({
      extensionId: "gap-audit-pack",
      actionId: "gateway-status",
      gapOp: "gapStatus",
      ok: true,
      data: { protocolVersion: "2.0.1" },
      receiptId: "urn:uuid:rcpt-1",
    });
    mockExtensionsApi.validate.mockResolvedValue({
      valid: true,
      errors: [],
      warnings: [],
      manifest: {
        id: "custom-net-pack",
        name: "Custom Network Pack",
        version: "1.0.0",
        description: "",
        author: "Community",
        category: "networking",
        actions: [],
        widgets: [],
      },
    });
    mockExtensionsApi.install.mockResolvedValue({
      id: "custom-net-pack",
      name: "Custom Network Pack",
      version: "1.0.0",
      description: "",
      author: "Community",
      category: "networking",
      actions: [],
      widgets: [],
      builtIn: false,
      enabled: true,
      source: "user",
      installedAt: "2026-12-14",
    });
  });

  it("renders extension packs, requires inline confirm for mutations, and runs safe actions", async () => {
    render(ExtensionsSettings);

    expect(await screen.findByText("GraphProtocol Audit Pack")).toBeTruthy();

    await fireEvent.click(screen.getByRole("button", { name: "Gateway Status" }));
    expect(mockExtensionsApi.runAction).toHaveBeenCalledWith("gap-audit-pack", "gateway-status");
    expect(await screen.findByText("urn:uuid:rcpt-1")).toBeTruthy();

    await fireEvent.click(screen.getByRole("button", { name: "Dangerous Action" }));
    expect(screen.getByRole("region", { name: /Confirm extension action/i })).toBeTruthy();
    await fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(screen.queryByRole("region", { name: /Confirm extension action/i })).toBeNull();
  });

  it("validates and installs a declarative manifest", async () => {
    render(ExtensionsSettings);
    await screen.findByText("GraphProtocol Audit Pack");

    await fireEvent.click(
      screen.getByRole("button", { name: /Install Declarative Manifest/i }),
    );
    await fireEvent.click(screen.getByRole("button", { name: "Validate" }));
    expect(await screen.findByText(/Manifest validated safely/i)).toBeTruthy();

    await fireEvent.click(screen.getByRole("button", { name: "Install" }));
    expect(mockExtensionsApi.install).toHaveBeenCalled();
    expect(await screen.findByText("Custom Network Pack")).toBeTruthy();
  });
});
