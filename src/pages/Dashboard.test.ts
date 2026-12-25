import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { render, cleanup, screen, fireEvent } from "@testing-library/svelte";

const { mockGapOp } = vi.hoisted(() => ({
  mockGapOp: vi.fn(),
}));

vi.mock("../lib/api/gapClient", () => ({
  gapOp: mockGapOp,
  gapExecute: vi.fn().mockResolvedValue({ data: {} }),
  gapDecide: vi.fn(),
  gapSubscribe: vi.fn(() => () => {}),
}));

import Dashboard from "./Dashboard.svelte";
import { dashboardState, dockerState, resourceState } from "../store.svelte";

describe("Dashboard.svelte", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    dashboardState.lastFetch = 0;
    dashboardState.colimaInstances = [
      {
        name: "default",
        status: "Running",
        arch: "aarch64",
        cpus: 8,
        memory: 24 * 1024 * 1024 * 1024,
        disk: 80 * 1024 * 1024 * 1024,
        runtime: "docker",
        address: "192.168.5.2",
        kubernetes: false,
      },
    ];
    dockerState.containers = [
      {
        Id: "c1",
        Names: "/web",
        Image: "nginx:latest",
        State: "running",
        Status: "Up 2 minutes",
        Ports: "0.0.0.0:8080->80/tcp",
        CreatedAt: "2026-11-10T00:00:00Z",
        Size: "24MB",
        Command: "nginx -g 'daemon off;'",
      },
    ];
    dockerState.images = [];
    resourceState.volumes = [];
    resourceState.networks = [];

    mockGapOp.mockImplementation(async (_kind: string, op: string) => {
      switch (op) {
        case "composeList":
          return [];
        case "k8sCheck":
          return false;
        case "kindList":
          return "No kind clusters found.";
        case "limaList":
          return [];
        case "containerModes":
          return {
            profile: "default",
            activeMode: "normal",
            autoSave: true,
            confirmBeforeSwitch: false,
            linkVmResources: false,
            autoRestartVm: false,
            pinnedContainers: [],
            lastSwitchedAt: 1700000000,
            inSync: true,
            liveRunningCount: 1,
            unsavedAdded: [],
            unsavedRemoved: [],
            modes: [
              { mode: "minimum", initialized: false, savedCount: 0, containers: [], updatedAt: 0, source: "none", vmProfile: { cpu: 2, memoryGib: 4 } },
              { mode: "normal", initialized: true, savedCount: 1, containers: [], updatedAt: 1700000000, source: "auto", vmProfile: { cpu: 4, memoryGib: 8 } },
              { mode: "maximum", initialized: false, savedCount: 0, containers: [], updatedAt: 0, source: "none", vmProfile: { cpu: 8, memoryGib: 16 } },
            ],
          };
        case "engineResources":
          return null;
        default:
          return [];
      }
    });
  });

  afterEach(() => {
    cleanup();
  });

  it("renders skeleton cards while loading=true", () => {
    const { container } = render(Dashboard, {
      props: { systemInfo: null, loading: true, onNavigate: vi.fn() },
    });
    expect(container.querySelectorAll(".skeleton-tile").length).toBeGreaterThan(0);
  });

  it("renders VM & Container counts and navigates on metric card clicks", async () => {
    const onNavigate = vi.fn();
    render(Dashboard, {
      props: { systemInfo: null, loading: false, onNavigate },
    });

    expect(screen.getByText("VM Instances")).toBeInTheDocument();
    expect(screen.getByRole("toolbar", { name: /container modes/i })).toBeInTheDocument();
    const runningCard = screen.getByRole("button", { name: /Running VMs/i });
    expect(runningCard).toHaveTextContent("1");

    await fireEvent.click(runningCard);
    expect(onNavigate).toHaveBeenCalledWith("instances");
  });
});
