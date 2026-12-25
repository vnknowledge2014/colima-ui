import { describe, expect, it, vi, beforeEach } from "vitest";
import { render, screen, fireEvent } from "@testing-library/svelte";

const { mockLabsApi } = vi.hoisted(() => ({
  mockLabsApi: {
    list: vi.fn(),
    get: vi.fn(),
    verifyStep: vi.fn(),
    reset: vi.fn(),
  },
}));

vi.mock("../../lib/api/labs", () => ({
  labsApi: mockLabsApi,
}));

vi.mock("../../lib/globalToast", () => ({
  globalToast: vi.fn(),
}));

import InteractiveLabsPanel from "./InteractiveLabsPanel.svelte";
import { uiState } from "../../store.svelte";

const LABS_FIXTURE = [
  {
    id: "lab-gap-pqc",
    title: "GraphProtocol v2.0.1 & PQC Receipt Verification",
    summary: "Inspect 8-branch GAP supergraph and PQC keys.",
    difficulty: "advanced",
    estimatedMinutes: 10,
    category: "graphprotocol",
    completedSteps: 0,
    totalSteps: 1,
    steps: [
      {
        id: "check-gap-supergraph",
        title: "Verify Embedded Supergraph Health",
        instruction: "Confirm 8 branches and >= 300 ops.",
        cliHint: "cui gap metagraph",
        uiPage: "settings",
        verifierId: "check-gap-supergraph",
        completed: false,
        lastMessage: null,
        verifiedAt: null,
      },
    ],
  },
];

describe("InteractiveLabsPanel", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    uiState.currentPage = "help";
    mockLabsApi.list.mockResolvedValue(JSON.parse(JSON.stringify(LABS_FIXTURE)));
    mockLabsApi.verifyStep.mockResolvedValue({
      labId: "lab-gap-pqc",
      stepId: "check-gap-supergraph",
      passed: true,
      message: "Embedded 8-branch GAP v2.0.1 supergraph healthy.",
      observedSummary: "protocol=2.0.1, branches=8, ops=310",
      verifiedAt: "2026-12-14T00:00:00Z",
    });
    mockLabsApi.reset.mockResolvedValue(JSON.parse(JSON.stringify(LABS_FIXTURE)));
  });

  it("renders labs, verifies a step with observed summary, navigates Open Page, and resets progress", async () => {
    render(InteractiveLabsPanel);

    expect(
      await screen.findByRole("heading", {
        name: "GraphProtocol v2.0.1 & PQC Receipt Verification",
      }),
    ).toBeTruthy();

    await fireEvent.click(screen.getByRole("button", { name: "Verify Step" }));
    expect(mockLabsApi.verifyStep).toHaveBeenCalledWith(
      "lab-gap-pqc",
      "check-gap-supergraph",
    );
    expect(await screen.findByText("PASSED")).toBeTruthy();
    expect(screen.getByText(/protocol=2\.0\.1, branches=8, ops=310/)).toBeTruthy();

    await fireEvent.click(screen.getByRole("button", { name: "Open Page" }));
    expect(uiState.currentPage).toBe("settings");

    await fireEvent.click(screen.getByRole("button", { name: "Reset Progress" }));
    expect(mockLabsApi.reset).toHaveBeenCalledWith("lab-gap-pqc");
  });
});
