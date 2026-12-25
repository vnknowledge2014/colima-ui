import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";

const { mockGapOp } = vi.hoisted(() => ({
  mockGapOp: vi.fn(),
}));

vi.mock("../../lib/api/gapClient", () => ({
  gapOp: mockGapOp,
  gapExecute: vi.fn().mockResolvedValue({ data: {} }),
  gapDecide: vi.fn(),
  gapSubscribe: vi.fn(() => () => {}),
}));

vi.mock("../../lib/dataPoller", () => ({
  refreshManual: vi.fn().mockResolvedValue(undefined),
  refreshInstancesFast: vi.fn().mockResolvedValue(undefined),
  refreshContainersFast: vi.fn().mockResolvedValue(undefined),
}));

vi.mock("../../lib/globalToast", () => ({
  globalToast: vi.fn(),
}));

import ContainerModeBar from "./ContainerModeBar.svelte";
import { containerModeState } from "../../store/containerModes.svelte";

function makeOverview(overrides: Record<string, unknown> = {}) {
  return {
    profile: "default",
    activeMode: "normal" as const,
    autoSave: true,
    confirmBeforeSwitch: false,
    linkVmResources: false,
    autoRestartVm: false,
    hostCpu: 16,
    hostMemoryGib: 64,
    hostDiskFreeGib: 200,
    hostArch: "x86_64",
    hostModel: "TestMac",
    currentVmCpu: 8,
    currentVmMemoryGib: 32,
    pinnedContainers: ["traefik"],
    lastSwitchedAt: 1700000000,
    inSync: true,
    liveRunningCount: 2,
    unsavedAdded: [],
    unsavedRemoved: [],
    modes: [
      {
        mode: "minimum" as const,
        initialized: false,
        savedCount: 0,
        containers: [],
        updatedAt: 0,
        source: "none",
        vmProfile: { cpu: 2, memoryGib: 4 },
      },
      {
        mode: "normal" as const,
        initialized: true,
        savedCount: 2,
        containers: [
          { name: "api", lastId: "1", image: "node:22", desiredState: "running" },
          { name: "db", lastId: "2", image: "postgres:16", desiredState: "running" },
        ],
        updatedAt: 1700000000,
        source: "auto",
        vmProfile: { cpu: 4, memoryGib: 8 },
      },
      {
        mode: "maximum" as const,
        initialized: true,
        savedCount: 3,
        containers: [
          { name: "api", lastId: "1", image: "node:22", desiredState: "running" },
          { name: "db", lastId: "2", image: "postgres:16", desiredState: "running" },
          { name: "worker", lastId: "3", image: "node:22", desiredState: "running" },
        ],
        updatedAt: 1700000000,
        source: "switch",
        vmProfile: { cpu: 8, memoryGib: 16 },
      },
    ],
    ...overrides,
  };
}

describe("ContainerModeBar.svelte", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    containerModeState.overview = null;
    containerModeState.overviewsByProfile = {};
    containerModeState.lastFetchedAtByProfile = {};
    containerModeState.lastPreviousMode = null;
    containerModeState.lastSwitchResult = null;
    containerModeState.switching = false;
    containerModeState.switchingTarget = null;
    containerModeState.switchingProfile = null;
    containerModeState.switchingPhase = null;
    containerModeState.suggesting = false;
    containerModeState.lastSuggestion = null;
    containerModeState.pendingVmRestartByProfile = {};
    containerModeState.error = null;
  });

  afterEach(() => {
    cleanup();
  });

  it("renders 3-way segmented toolbar with aria-pressed and opens Option 1.A init modal for uninitialized mode", async () => {
    const ov = makeOverview();
    mockGapOp.mockImplementation(async (_kind: string, op: string, input?: Record<string, unknown>) => {
      if (op === "containerModes") return ov;
      if (op === "previewContainerModeSwitch") {
        return {
          currentMode: "normal",
          targetMode: input?.targetMode ?? "minimum",
          needsInit: true,
          toStart: [],
          toStop: [],
          unchanged: [],
          missing: [],
          currentRunning: ["api", "db"],
          allExisting: ["api", "db", "worker"],
          vmResourceChange: null,
        };
      }
      if (op === "switchContainerMode") {
        return {
          previousMode: "normal",
          activeMode: "minimum",
          needsInit: false,
          dryRun: false,
          started: [],
          stopped: ["db"],
          unchanged: ["api"],
          missing: [],
          failed: [],
          vmConfigUpdated: false,
          vmRestarted: false,
          vmRestartRequired: false,
          plan: {
            currentMode: "normal",
            targetMode: "minimum",
            needsInit: false,
            toStart: [],
            toStop: ["db"],
            unchanged: ["api"],
            missing: [],
            currentRunning: ["api", "db"],
            allExisting: ["api", "db", "worker"],
          },
        };
      }
      return ov;
    });

    render(ContainerModeBar);

    const minBtn = await screen.findByRole("button", { name: /minimum/i });
    const normBtn = screen.getByRole("button", { name: /normal/i });
    const maxBtn = screen.getByRole("button", { name: /maximum/i });

    expect(normBtn).toHaveAttribute("aria-pressed", "true");
    expect(minBtn).toHaveAttribute("aria-pressed", "false");
    expect(maxBtn).toHaveAttribute("aria-pressed", "false");

    await fireEvent.click(minBtn);

    const dialog = await screen.findByRole("dialog");
    expect(dialog).toHaveTextContent(/Set up Minimum mode/i);
    await fireEvent.click(screen.getByRole("button", { name: /Copy running \(2\)/i }));

    await waitFor(() => {
      expect(mockGapOp).toHaveBeenCalledWith(
        "mutation",
        "switchContainerMode",
        expect.objectContaining({
          targetMode: "minimum",
          initStrategy: "copy_current",
        }),
      );
    });
  });

  it("switches initialized mode in 1 click (Option 2.A) and supports Undo with saveOutgoing: false", async () => {
    const ov = makeOverview();
    mockGapOp.mockImplementation(async (_kind: string, op: string, input?: Record<string, unknown>) => {
      if (op === "containerModes") return ov;
      if (op === "previewContainerModeSwitch") {
        return {
          currentMode: "normal",
          targetMode: "maximum",
          needsInit: false,
          toStart: ["worker"],
          toStop: [],
          unchanged: ["api", "db"],
          missing: [],
          currentRunning: ["api", "db"],
          allExisting: ["api", "db", "worker"],
          vmResourceChange: null,
        };
      }
      if (op === "switchContainerMode") {
        const target = (input?.targetMode as string) ?? "maximum";
        return {
          previousMode: target === "maximum" ? "normal" : "maximum",
          activeMode: target,
          needsInit: false,
          dryRun: false,
          started: target === "maximum" ? ["worker"] : [],
          stopped: target === "maximum" ? [] : ["worker"],
          unchanged: ["api", "db"],
          missing: [],
          failed: [],
          vmConfigUpdated: false,
          vmRestarted: false,
          vmRestartRequired: false,
          plan: {
            currentMode: "normal",
            targetMode: target,
            needsInit: false,
            toStart: [],
            toStop: [],
            unchanged: ["api", "db"],
            missing: [],
            currentRunning: ["api", "db"],
            allExisting: ["api", "db", "worker"],
          },
        };
      }
      return ov;
    });

    render(ContainerModeBar);

    const maxBtn = await screen.findByRole("button", { name: /maximum/i });
    await fireEvent.click(maxBtn);

    const undoBtn = await screen.findByRole("button", { name: /Undo → Normal/i });
    expect(undoBtn).toBeInTheDocument();

    await fireEvent.click(undoBtn);
    await waitFor(() => {
      expect(mockGapOp).toHaveBeenCalledWith(
        "mutation",
        "switchContainerMode",
        expect.objectContaining({
          targetMode: "normal",
          saveOutgoing: false,
        }),
      );
    });
  });

  it("shows VM resource change choices (Option 3.B) when linked CPU/RAM requires restart", async () => {
    const ov = makeOverview({ linkVmResources: true });
    mockGapOp.mockImplementation(async (_kind: string, op: string) => {
      if (op === "containerModes") return ov;
      if (op === "previewContainerModeSwitch") {
        return {
          currentMode: "normal",
          targetMode: "maximum",
          needsInit: false,
          toStart: ["worker"],
          toStop: [],
          unchanged: ["api", "db"],
          missing: [],
          currentRunning: ["api", "db"],
          allExisting: ["api", "db", "worker"],
          vmResourceChange: {
            willChange: true,
            currentCpu: 4,
            targetCpu: 8,
            currentMemoryGib: 8,
            targetMemoryGib: 16,
            requiresVmRestart: true,
          },
        };
      }
      if (op === "switchContainerMode") {
        return {
          previousMode: "normal",
          activeMode: "maximum",
          needsInit: false,
          dryRun: false,
          started: ["worker"],
          stopped: [],
          unchanged: ["api", "db"],
          missing: [],
          failed: [],
          vmConfigUpdated: true,
          vmRestarted: true,
          vmRestartRequired: false,
          plan: {
            currentMode: "normal",
            targetMode: "maximum",
            needsInit: false,
            toStart: ["worker"],
            toStop: [],
            unchanged: ["api", "db"],
            missing: [],
            currentRunning: ["api", "db"],
            allExisting: ["api", "db", "worker"],
          },
        };
      }
      return ov;
    });

    render(ContainerModeBar);

    await fireEvent.click(await screen.findByRole("button", { name: /maximum/i }));
    const dialog = await screen.findByRole("dialog");
    expect(dialog).toHaveTextContent(/4C\/8G to 8C\/16G/i);
    expect(screen.getByRole("button", { name: /Containers only/i })).toBeInTheDocument();

    await fireEvent.click(screen.getByRole("button", { name: /Switch & restart VM/i }));
    await waitFor(() => {
      expect(mockGapOp).toHaveBeenCalledWith(
        "mutation",
        "switchContainerMode",
        expect.objectContaining({
          targetMode: "maximum",
          applyVmResources: true,
          applyVmRestart: true,
        }),
      );
    });
  });

  it("shows VM specs & toggles VM link chip in 1 click, and passes applyVmResources: false on Containers only", async () => {
    let ov = makeOverview({ linkVmResources: true });
    mockGapOp.mockImplementation(async (_kind: string, op: string, input?: Record<string, unknown>) => {
      if (op === "containerModes") return ov;
      if (op === "setContainerModeConfig") {
        ov = { ...ov, linkVmResources: Boolean(input?.linkVmResources) };
        return ov;
      }
      if (op === "previewContainerModeSwitch") {
        return {
          currentMode: "normal",
          targetMode: "maximum",
          needsInit: false,
          toStart: ["worker"],
          toStop: [],
          unchanged: ["api", "db"],
          missing: [],
          currentRunning: ["api", "db"],
          allExisting: ["api", "db", "worker"],
          vmResourceChange: {
            willChange: true,
            currentCpu: 8,
            targetCpu: 12,
            currentMemoryGib: 32,
            targetMemoryGib: 48,
            requiresVmRestart: true,
          },
        };
      }
      if (op === "switchContainerMode") {
        return {
          previousMode: "normal",
          activeMode: "maximum",
          needsInit: false,
          dryRun: false,
          started: ["worker"],
          stopped: [],
          unchanged: ["api", "db"],
          missing: [],
          failed: [],
          vmConfigUpdated: false,
          vmRestarted: false,
          vmRestartRequired: false,
          plan: {
            currentMode: "normal",
            targetMode: "maximum",
            needsInit: false,
            toStart: ["worker"],
            toStop: [],
            unchanged: ["api", "db"],
            missing: [],
            currentRunning: ["api", "db"],
            allExisting: ["api", "db", "worker"],
          },
        };
      }
      return ov;
    });

    render(ContainerModeBar);

    const vmPill = await screen.findByRole("button", { name: /VM: 8C\/32G/i });
    expect(vmPill).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByRole("button", { name: /maximum/i })).toHaveTextContent("8C/16G");

    // Clicking "Containers only" must leave colima.yaml untouched (applyVmResources: false)
    await fireEvent.click(screen.getByRole("button", { name: /maximum/i }));
    await screen.findByRole("dialog");
    await fireEvent.click(screen.getByRole("button", { name: /Containers only/i }));
    await waitFor(() => {
      expect(mockGapOp).toHaveBeenCalledWith(
        "mutation",
        "switchContainerMode",
        expect.objectContaining({
          targetMode: "maximum",
          applyVmResources: false,
          applyVmRestart: false,
        }),
      );
    });

    // Toggling VM link chip turns it off cleanly
    await fireEvent.click(vmPill);
    await waitFor(() => {
      expect(mockGapOp).toHaveBeenCalledWith(
        "mutation",
        "setContainerModeConfig",
        expect.objectContaining({ linkVmResources: false }),
      );
    });
    expect(await screen.findByRole("button", { name: /VM link: Off/i })).toHaveAttribute(
      "aria-pressed",
      "false",
    );
  });

  it("bypasses confirm modal when autoRestartVm is enabled and confirmBeforeSwitch is off", async () => {
    const ov = makeOverview({ linkVmResources: true, autoRestartVm: true, confirmBeforeSwitch: false });
    mockGapOp.mockImplementation(async (_kind: string, op: string) => {
      if (op === "containerModes") return ov;
      if (op === "previewContainerModeSwitch") {
        return {
          currentMode: "normal",
          targetMode: "maximum",
          needsInit: false,
          toStart: ["worker"],
          toStop: [],
          unchanged: ["api", "db"],
          missing: [],
          currentRunning: ["api", "db"],
          allExisting: ["api", "db", "worker"],
          vmResourceChange: {
            willChange: true,
            currentCpu: 4,
            targetCpu: 8,
            currentMemoryGib: 8,
            targetMemoryGib: 16,
            requiresVmRestart: true,
          },
        };
      }
      if (op === "switchContainerMode") {
        return {
          previousMode: "normal",
          activeMode: "maximum",
          needsInit: false,
          dryRun: false,
          started: ["worker"],
          stopped: [],
          unchanged: ["api", "db"],
          missing: [],
          failed: [],
          vmConfigUpdated: true,
          vmRestarted: true,
          vmRestartRequired: false,
          plan: {
            currentMode: "normal",
            targetMode: "maximum",
            needsInit: false,
            toStart: ["worker"],
            toStop: [],
            unchanged: ["api", "db"],
            missing: [],
            currentRunning: ["api", "db"],
            allExisting: ["api", "db", "worker"],
            vmResourceChange: {
              willChange: true,
              currentCpu: 4,
              targetCpu: 8,
              currentMemoryGib: 8,
              targetMemoryGib: 16,
              requiresVmRestart: true,
            },
          },
        };
      }
      return ov;
    });

    render(ContainerModeBar);
    await fireEvent.click(await screen.findByRole("button", { name: /maximum/i }));
    await waitFor(() => {
      expect(mockGapOp).toHaveBeenCalledWith(
        "mutation",
        "switchContainerMode",
        expect.objectContaining({
          targetMode: "maximum",
          applyVmResources: true,
          applyVmRestart: true,
        }),
      );
    });
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });

  it("offers VM resize checkbox inside init modal and supports AI Suggest preview + Apply", async () => {
    const ov = makeOverview({ linkVmResources: true });
    mockGapOp.mockImplementation(async (_kind: string, op: string) => {
      if (op === "containerModes") return ov;
      if (op === "previewContainerModeSwitch") {
        return {
          currentMode: "normal",
          targetMode: "minimum",
          needsInit: true,
          toStart: [],
          toStop: [],
          unchanged: [],
          missing: [],
          currentRunning: ["api", "db"],
          allExisting: ["api", "db", "worker"],
          vmResourceChange: {
            willChange: true,
            currentCpu: 8,
            targetCpu: 4,
            currentMemoryGib: 32,
            targetMemoryGib: 12,
            requiresVmRestart: true,
          },
        };
      }
      if (op === "switchContainerMode") {
        return {
          previousMode: "normal",
          activeMode: "minimum",
          needsInit: false,
          dryRun: false,
          started: [],
          stopped: [],
          unchanged: ["api", "db"],
          missing: [],
          failed: [],
          vmConfigUpdated: true,
          vmRestarted: true,
          vmRestartRequired: false,
          plan: {
            currentMode: "normal",
            targetMode: "minimum",
            needsInit: false,
            toStart: [],
            toStop: [],
            unchanged: ["api", "db"],
            missing: [],
            currentRunning: ["api", "db"],
            allExisting: ["api", "db", "worker"],
          },
        };
      }
      if (op === "suggestContainerModeProfiles") {
        return {
          profile: "default",
          source: "hardware-calibrated",
          model: null,
          summary: "Calibrated for 16C / 64G host",
          hostCpu: 16,
          hostMemoryGib: 64,
          hostDiskFreeGib: 200,
          hostArch: "x86_64",
          hostModel: "TestMac",
          simdTier: "avx2",
          currentVmCpu: 8,
          currentVmMemoryGib: 32,
          modes: {
            minimum: { cpu: 4, memoryGib: 12, rationale: "Light services" },
            normal: { cpu: 8, memoryGib: 28, rationale: "Daily driver" },
            maximum: { cpu: 12, memoryGib: 48, rationale: "Heavy workloads" },
          },
          fallbackReason: null,
          applied: false,
        };
      }
      if (op === "setContainerModeConfig") return ov;
      return ov;
    });

    render(ContainerModeBar);
    await fireEvent.click(await screen.findByRole("button", { name: /minimum/i }));
    const initDialog = await screen.findByRole("dialog");
    expect(initDialog).toHaveTextContent(/Also resize & restart VM \(8C\/32G → 4C\/12G\)/i);
    await fireEvent.click(screen.getByRole("button", { name: /Start empty/i }));
    await waitFor(() => {
      expect(mockGapOp).toHaveBeenCalledWith(
        "mutation",
        "switchContainerMode",
        expect.objectContaining({
          targetMode: "minimum",
          initStrategy: "empty",
          applyVmResources: true,
          applyVmRestart: true,
        }),
      );
    });

    // AI Suggest flow
    await fireEvent.click(screen.getByRole("button", { name: /AI Suggest/i }));
    expect(await screen.findByTestId("mode-ai-suggestion")).toHaveTextContent("12C / 48G");
    await fireEvent.click(screen.getByRole("button", { name: /Apply & Link VM/i }));
    await waitFor(() => {
      expect(mockGapOp).toHaveBeenCalledWith(
        "mutation",
        "setContainerModeConfig",
        expect.objectContaining({
          linkVmResources: true,
          vmProfiles: {
            minimum: { cpu: 4, memoryGib: 12 },
            normal: { cpu: 8, memoryGib: 28 },
            maximum: { cpu: 12, memoryGib: 48 },
          },
        }),
      );
    });
  });

  it("uses 1-click fast path without previewSwitch and hydrates straight from res.overview", async () => {
    const ov = makeOverview({ linkVmResources: false, confirmBeforeSwitch: false });
    const nextOv = makeOverview({
      activeMode: "maximum",
      linkVmResources: false,
      confirmBeforeSwitch: false,
      liveRunningCount: 3,
    });
    mockGapOp.mockImplementation(async (_kind: string, op: string) => {
      if (op === "containerModes") return ov;
      if (op === "previewContainerModeSwitch") {
        throw new Error("previewContainerModeSwitch must be skipped on fast path");
      }
      if (op === "switchContainerMode") {
        return {
          previousMode: "normal",
          activeMode: "maximum",
          needsInit: false,
          dryRun: false,
          started: ["worker"],
          stopped: [],
          unchanged: ["api", "db"],
          missing: [],
          failed: [],
          vmConfigUpdated: false,
          vmRestarted: false,
          vmRestartRequired: false,
          plan: {
            currentMode: "normal",
            targetMode: "maximum",
            needsInit: false,
            toStart: ["worker"],
            toStop: [],
            unchanged: ["api", "db"],
            missing: [],
            currentRunning: ["api", "db"],
            allExisting: ["api", "db", "worker"],
          },
          overview: nextOv,
        };
      }
      return ov;
    });

    render(ContainerModeBar);
    const maxBtn = await screen.findByRole("button", { name: /maximum/i });
    await fireEvent.click(maxBtn);

    await waitFor(() => {
      expect(mockGapOp).toHaveBeenCalledWith(
        "mutation",
        "switchContainerMode",
        expect.objectContaining({ targetMode: "maximum", applyVmResources: false, applyVmRestart: false }),
      );
    });
    expect(
      mockGapOp.mock.calls.filter(([, op]) => op === "previewContainerModeSwitch"),
    ).toHaveLength(0);
    // Initial mount fetched containerModes once; switch hydrated directly from res.overview.
    expect(mockGapOp.mock.calls.filter(([, op]) => op === "containerModes")).toHaveLength(1);
    expect(await screen.findByRole("button", { name: /maximum/i })).toHaveAttribute(
      "aria-pressed",
      "true",
    );
  });
});
