import { describe, it, expect, vi, afterEach } from "vitest";
import { render, screen, fireEvent, cleanup } from "@testing-library/svelte";
import ActionOverflowMenu from "./ActionOverflowMenu.svelte";

afterEach(() => {
  cleanup();
});

describe("ActionOverflowMenu", () => {
  it("renders trigger button and invokes enabled actions while ignoring disabled ones", async () => {
    const onPrune = vi.fn();
    const onExport = vi.fn();

    render(ActionOverflowMenu, {
      props: {
        label: "More actions",
        items: [
          { id: "prune", label: "Prune", onSelect: onPrune },
          { id: "export", label: "Export TAR", disabled: true, onSelect: onExport },
        ],
      },
    });

    const trigger = screen.getByRole("button", { name: "More actions" });
    expect(trigger.getAttribute("aria-expanded")).toBe("false");

    await fireEvent.click(trigger);

    const pruneBtn = screen.getByRole("button", { name: "Prune" });
    const exportBtn = screen.getByRole("button", { name: "Export TAR" });
    expect((exportBtn as HTMLButtonElement).disabled).toBe(true);

    await fireEvent.click(pruneBtn);
    expect(onPrune).toHaveBeenCalledTimes(1);

    await fireEvent.click(exportBtn);
    expect(onExport).not.toHaveBeenCalled();
  });

  it("supports compact icon-only mode with accessible aria-label", () => {
    render(ActionOverflowMenu, {
      props: {
        label: "More actions nginx:latest",
        compact: true,
        items: [{ id: "tag", label: "Tag image", onSelect: vi.fn() }],
      },
    });

    const trigger = screen.getByRole("button", { name: "More actions nginx:latest" });
    expect(trigger.classList.contains("btn-icon")).toBe(true);
  });
});
