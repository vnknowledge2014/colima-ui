import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { render, cleanup, screen, fireEvent, waitFor } from "@testing-library/svelte";

const { mockGetRouter, mockSetRouter, mockDecide, mockToast } = vi.hoisted(() => ({
  mockGetRouter: vi.fn(),
  mockSetRouter: vi.fn(),
  mockDecide: vi.fn(),
  mockToast: vi.fn(),
}));

vi.mock("../../lib/api/gap", () => ({
  gapApi: {
    getRouterConfig: mockGetRouter,
    setRouterConfig: mockSetRouter,
    decide: mockDecide,
    getStatus: vi.fn().mockResolvedValue(null),
  },
}));

vi.mock("../../lib/globalToast", () => ({
  globalToast: mockToast,
}));

import System1DecisionSection from "./System1DecisionSection.svelte";

describe("System1DecisionSection.svelte", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mockGetRouter.mockResolvedValue({
      provider: "local",
      endpoint: null,
      model: null,
      apiKeyEnv: null,
      pqcTlsMode: "hybrid_preferred",
      timeoutMs: 400,
      minConfidence: null,
      maxLen: null,
      activeBackend: "local:colima-s1-calibrated",
      usingNativeS1: false,
      degradedWarning: null,
    });
  });

  afterEach(() => {
    cleanup();
  });

  it("renders all 11 System-1 providers and switches live to laya_candle", async () => {
    mockSetRouter.mockResolvedValueOnce({
      router: {
        provider: "laya_candle",
        endpoint: null,
        model: null,
        apiKeyEnv: null,
        pqcTlsMode: "hybrid_preferred",
        timeoutMs: 400,
        minConfidence: null,
        maxLen: null,
        activeBackend: "s1:laya-candle",
        usingNativeS1: true,
        degradedWarning: null,
      },
      restartRequired: false,
      appliedLive: true,
    });

    render(System1DecisionSection);
    const select = await screen.findByLabelText(/Decision Provider/i);
    expect(select.querySelectorAll("option").length).toBe(11);

    await fireEvent.change(select, { target: { value: "laya_candle" } });
    await fireEvent.click(screen.getByRole("button", { name: /Apply Live/i }));

    await waitFor(() =>
      expect(mockSetRouter).toHaveBeenCalledWith(
        expect.objectContaining({ provider: "laya_candle" }),
      ),
    );
    expect(mockToast).toHaveBeenCalledWith(
      "success",
      expect.stringMatching(/switched live to laya_candle/i),
    );
    expect(await screen.findByText("Native gap-s1")).toBeInTheDocument();
  });

  it("shows INV-15 env-var hint when selecting a remote provider", async () => {
    render(System1DecisionSection);
    const select = await screen.findByLabelText(/Decision Provider/i);
    await fireEvent.change(select, { target: { value: "gemini_decisions" } });

    expect(
      screen.getByText(/Env var name only/i),
    ).toBeInTheDocument();
  });

  it("executes a live System-1 test and displays 0 output tokens and confidence", async () => {
    mockDecide.mockResolvedValueOnce({
      status: "COMPLETED",
      model: "laya-candle",
      router: "s1:laya-candle",
      inputTokens: 42,
      outputTokens: 0,
      answers: [
        {
          key: "safe_to_heal",
          kind: "NOUL",
          choice: null,
          score: null,
          noul: 0.87,
          yes: true,
          confidence: 0.87,
          probabilities: [
            { key: "yes", probability: 0.87 },
            { key: "no", probability: 0.13 },
          ],
        },
      ],
      warning: null,
    });

    render(System1DecisionSection);
    await fireEvent.click(screen.getByRole("button", { name: /Run System-1 Test/i }));

    expect(mockDecide).toHaveBeenCalledTimes(1);
    expect(await screen.findByText(/YES \(noul=0\.870\)/i)).toBeInTheDocument();
    expect(screen.getByText(/42 in \/ 0 out tokens/i)).toBeInTheDocument();
    expect(screen.getByText(/Confidence 87%/i)).toBeInTheDocument();
  });
});
