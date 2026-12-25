import { describe, it, expect, vi, afterEach } from "vitest";
import { render, cleanup, screen, fireEvent } from "@testing-library/svelte";
import AiApprovalCard from "./AiApprovalCard.svelte";
import type { AgUiInterruptApprovalPayload } from "../../lib/api/aiAgui";

describe("AiApprovalCard.svelte", () => {
  afterEach(() => {
    cleanup();
  });

  const payload: AgUiInterruptApprovalPayload = {
    title: "Switch to Minimum Mode",
    summary: "Frees RAM by stopping non-essential services.",
    safety: "REVERSIBLE",
    operation: "switchContainerMode",
    args: { targetMode: "minimum" },
    diffLines: [
      "- Stop: redis, worker",
      "+ Keep: searxng",
      "~ VM: 8C/32G → 4C/16G",
    ],
    dryRunSupported: true,
  };

  it("renders human-readable diff lines, Cedar safety badge, and invokes Dry-Run/Approve/Deny", async () => {
    const onDryRun = vi.fn();
    const onApprove = vi.fn();
    const onDeny = vi.fn();

    const { container } = render(AiApprovalCard, {
      id: "int-1",
      payload,
      onDryRun,
      onApprove,
      onDeny,
    });

    expect(screen.getByText("Switch to Minimum Mode")).toBeInTheDocument();
    expect(screen.getByText("REVERSIBLE")).toBeInTheDocument();
    expect(screen.getByText("- Stop: redis, worker")).toBeInTheDocument();
    expect(screen.getByText("+ Keep: searxng")).toBeInTheDocument();
    expect(screen.getByText("~ VM: 8C/32G → 4C/16G")).toBeInTheDocument();
    expect(container.querySelector(".ai-diff-line.kind-remove")).toBeInTheDocument();
    expect(container.querySelector(".ai-diff-line.kind-add")).toBeInTheDocument();
    expect(container.querySelector(".ai-diff-line.kind-modify")).toBeInTheDocument();

    await fireEvent.click(screen.getByRole("button", { name: /dry-run/i }));
    await fireEvent.click(screen.getByRole("button", { name: /approve/i }));
    await fireEvent.click(screen.getByRole("button", { name: /deny/i }));

    expect(onDryRun).toHaveBeenCalledWith("int-1");
    expect(onApprove).toHaveBeenCalledWith("int-1");
    expect(onDeny).toHaveBeenCalledWith("int-1");
  });

  it("displays inline dry-run output and hides Dry-Run button when unsupported", () => {
    render(AiApprovalCard, {
      id: "int-2",
      payload: {
        ...payload,
        safety: "IRREVERSIBLE",
        dryRunSupported: false,
      },
      dryRunResult: "Dry-run simulated: 2 containers would stop.",
    });

    expect(screen.getByText("IRREVERSIBLE")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /dry-run/i })).not.toBeInTheDocument();
    expect(screen.getByText(/Dry-run simulated: 2 containers would stop/i)).toBeInTheDocument();
  });
});
