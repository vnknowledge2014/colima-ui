import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { render, cleanup, screen, waitFor } from "@testing-library/svelte";

const { mockGapOp, mockGapSubscribe } = vi.hoisted(() => ({
  mockGapOp: vi.fn(),
  mockGapSubscribe: vi.fn(),
}));

vi.mock("../lib/api/gapClient", () => ({
  gapOp: mockGapOp,
  gapExecute: vi.fn(),
  gapDecide: vi.fn(),
  gapSubscribe: mockGapSubscribe,
}));

vi.mock("../lib/globalToast", () => ({
  globalToast: vi.fn(),
}));

vi.mock("../lib/pro.svelte", () => ({
  proState: { licensed: false, loaded: true, licenseEmail: null, status: null },
  hasFeature: () => false,
  isPro: () => false,
  featureLabel: (k: string) => k,
  featurePriceNote: () => "",
  upgradeCopy: () => ({ headline: "", subhead: "", highlights: [], price: "", cta: "" }),
  openProGate: vi.fn(),
  closeProGate: vi.fn(),
  proGateState: { open: false, feature: null },
  loadProStatus: vi.fn(),
}));

import Activity from "./Activity.svelte";

describe("Activity.svelte", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mockGapSubscribe.mockImplementation(() => () => {});
    mockGapOp.mockImplementation(async (_kind: string, op: string) => {
      if (op === "engineResources") return null;
      if (op === "writerHealth") return { writerDrops: 0, lastWriteMs: 0, sampleCount: 0 };
      if (op === "metricsHistory") return [];
      if (op === "alertsList") return [];
      if (op === "alertHistory") return [];
      if (op === "activityList") return [];
      if (op === "selfHealLog") return [];
      return [];
    });
  });

  afterEach(() => {
    cleanup();
  });

  it("subscribes to metricsAndAlerts stream on mount and unsubscribes on unmount", async () => {
    const unsub = vi.fn();
    mockGapSubscribe.mockReturnValue(unsub);

    const { unmount } = render(Activity);

    expect(screen.getByText(/Activity/i)).toBeInTheDocument();
    await waitFor(() => {
      expect(mockGapSubscribe).toHaveBeenCalledWith(
        expect.objectContaining({
          field: "metricsAndAlerts",
          operationName: "MetricsStream",
        }),
      );
    });

    unmount();
    expect(unsub).toHaveBeenCalled();
  });
});
