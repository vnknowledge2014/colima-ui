import { describe, it, expect, vi, afterEach } from "vitest";
import { render, cleanup, screen, fireEvent } from "@testing-library/svelte";
import AiTurnTimeline from "./AiTurnTimeline.svelte";
import { createToolStep } from "../../lib/aiToolStep";

describe("AiTurnTimeline.svelte", () => {
  afterEach(() => {
    cleanup();
  });

  it("collapses completed steps by default with step count and elapsed time", () => {
    const steps = [
      createToolStep({
        id: "s1",
        kind: "query",
        name: "list-containers",
        title: "List Containers",
        safety: "SAFE",
        status: "succeeded",
        timestamp: 1000,
      }),
      createToolStep({
        id: "s2",
        kind: "query",
        name: "list-instances",
        title: "List Instances",
        safety: "SAFE",
        status: "succeeded",
        timestamp: 1400,
      }),
      createToolStep({
        id: "s3",
        kind: "diagnose",
        name: "docker-health",
        title: "Docker Health",
        safety: "SAFE",
        status: "succeeded",
        timestamp: 1400,
      }),
    ];

    const { container } = render(AiTurnTimeline, { steps });
    const details = container.querySelector("details") as HTMLDetailsElement;
    expect(details.open).toBe(false);
    expect(screen.getByText(/Checked 3 steps/i)).toBeInTheDocument();
    expect(screen.getByText(/0\.4s/)).toBeInTheDocument();
  });

  it("auto-expands when any step is running", () => {
    const steps = [
      createToolStep({
        id: "s1",
        kind: "query",
        name: "list-containers",
        title: "List Containers",
        safety: "SAFE",
        status: "succeeded",
      }),
      createToolStep({
        id: "s2",
        kind: "query",
        name: "container-logs",
        title: "Container Logs",
        safety: "SAFE",
        status: "running",
      }),
    ];

    const { container } = render(AiTurnTimeline, { steps });
    const details = container.querySelector("details") as HTMLDetailsElement;
    expect(details.open).toBe(true);
    expect(screen.getByText(/Running 2 steps/i)).toBeInTheDocument();
  });

  it("auto-expands when pending approval and forwards Approve/Deny callbacks", async () => {
    const onApprove = vi.fn();
    const onDeny = vi.fn();
    const steps = [
      createToolStep({
        id: "appr-1",
        kind: "event",
        name: "start-instance",
        title: "Start Instance",
        safety: "NORMAL",
        status: "pending_approval",
      }),
    ];

    const { container } = render(AiTurnTimeline, { steps, onApprove, onDeny });
    const details = container.querySelector("details") as HTMLDetailsElement;
    expect(details.open).toBe(true);
    expect(screen.getByText(/Action awaiting approval/i)).toBeInTheDocument();

    await fireEvent.click(screen.getByRole("button", { name: /approve start instance/i }));
    expect(onApprove).toHaveBeenCalledWith("appr-1");
  });

  it("collapses automatically after an active turn completes", async () => {
    const running = [
      createToolStep({
        id: "s1",
        kind: "query",
        name: "ps",
        title: "List Containers",
        safety: "SAFE",
        status: "running",
      }),
    ];
    const done = [
      createToolStep({
        id: "s1",
        kind: "query",
        name: "ps",
        title: "List Containers",
        safety: "SAFE",
        status: "succeeded",
      }),
    ];

    const { container, rerender } = render(AiTurnTimeline, { steps: running });
    const details = container.querySelector("details") as HTMLDetailsElement;
    expect(details.open).toBe(true);

    await rerender({ steps: done });
    expect(details.open).toBe(false);
    expect(screen.getByText(/Checked 1 step/i)).toBeInTheDocument();
  });

  it("reports failed count cleanly", () => {
    const steps = [
      createToolStep({
        id: "s1",
        kind: "query",
        name: "a",
        title: "Step A",
        safety: "SAFE",
        status: "succeeded",
      }),
      createToolStep({
        id: "s2",
        kind: "query",
        name: "b",
        title: "Step B",
        safety: "SAFE",
        status: "failed",
      }),
    ];

    render(AiTurnTimeline, { steps });
    expect(screen.getByText(/2 steps · 1 failed/i)).toBeInTheDocument();
  });
});
