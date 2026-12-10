import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { render, cleanup, screen, waitFor } from "@testing-library/svelte";

const { mockGapOp } = vi.hoisted(() => ({
  mockGapOp: vi.fn(),
}));

vi.mock("../lib/api/gapClient", () => ({
  gapOp: mockGapOp,
  gapExecute: vi.fn(),
  gapDecide: vi.fn(),
  gapSubscribe: vi.fn(() => () => {}),
}));

vi.mock("../lib/globalToast", () => ({
  globalToast: vi.fn(),
}));

vi.mock("../store/capabilities.svelte", () => ({
  blockingCapability: vi.fn().mockReturnValue(undefined),
  capability: vi.fn().mockReturnValue({ state: "available" }),
  capabilityNotice: vi.fn().mockReturnValue({ title: "", text: "" }),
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

import Security from "./Security.svelte";

describe("Security.svelte", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mockGapOp.mockImplementation(async (_kind: string, op: string) => {
      if (op === "images") {
        return [
          {
            Id: "sha256:img1",
            Repository: "nginx",
            Tag: "1.27-alpine",
            Size: "43 MB",
            CreatedAt: "2026-11-01T00:00:00Z",
          },
        ];
      }
      if (op === "securityRulePack") {
        return {
          packVersion: "1.0.0",
          componentMax: { hardening: 40, provenance: 30, freshness: 30 },
          rules: [],
        };
      }
      if (op === "securityHistory" || op === "securityTriage" || op === "falcoRules") {
        return [];
      }
      if (op === "rescanSchedule") {
        return { enabled: false, intervalHours: 24 };
      }
      return [];
    });
  });

  afterEach(() => {
    cleanup();
  });

  it("loads image inventory and rule pack without scanning automatically", async () => {
    render(Security);

    await waitFor(() => {
      expect(mockGapOp).toHaveBeenCalledWith("query", "images");
      expect(mockGapOp).toHaveBeenCalledWith("query", "securityRulePack");
    });

    expect(screen.getByText(/Security/i)).toBeInTheDocument();
    expect(mockGapOp).not.toHaveBeenCalledWith("query", "securityAudit", expect.anything());
  });
});
