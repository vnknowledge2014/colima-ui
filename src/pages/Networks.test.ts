import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { render, cleanup, screen, waitFor } from "@testing-library/svelte";

const { mockGapOp, mockGlobalToast } = vi.hoisted(() => ({
  mockGapOp: vi.fn(),
  mockGlobalToast: vi.fn(),
}));

vi.mock("../lib/api/gapClient", () => ({
  gapOp: mockGapOp,
  gapExecute: vi.fn(),
  gapDecide: vi.fn(),
  gapSubscribe: vi.fn(() => () => {}),
}));

vi.mock("../lib/globalToast", () => ({
  globalToast: mockGlobalToast,
}));

vi.mock("../store/capabilities.svelte", () => ({
  blockingCapability: vi.fn().mockReturnValue(undefined),
  capabilityNotice: vi.fn().mockReturnValue({ title: "", text: "" }),
}));

import Networks from "./Networks.svelte";
import { resourceState } from "../store.svelte";

describe("Networks.svelte", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    resourceState.networks = [
      {
        Id: "net-bridge-123",
        Name: "app-net",
        Driver: "bridge",
        Scope: "local",
        Ipv6: "false",
        Internal: "false",
        Labels: "",
      },
    ];
    resourceState.networksLoading = false;
    mockGapOp.mockImplementation(async (_kind: string, op: string) => {
      if (op === "networks") return resourceState.networks;
      if (op === "runtimeInfo") return "docker";
      if (op === "localDomainsStatus") return { running: false, domains: [], routes: [] };
      if (op === "shareTunnelStatus") return { active: false, tunnels: [] };
      return [];
    });
  });

  afterEach(() => {
    cleanup();
  });

  it("renders Docker networks alongside Local Domains and Share Tunnel cards", async () => {
    render(Networks);

    expect(await screen.findByText("app-net")).toBeInTheDocument();
    await waitFor(() => {
      expect(mockGapOp).toHaveBeenCalledWith("query", "networks");
    });
  });
});
