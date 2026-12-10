import { describe, it, expect, vi, afterEach } from "vitest";
import { columnResize } from "./columnResize";

function buildVTable(columnCount: number): HTMLElement {
  const root = document.createElement("div");
  root.className = "vtable";
  const header = document.createElement("div");
  header.className = "vtable-header";

  for (let i = 0; i < columnCount; i++) {
    const cell = document.createElement("div");
    cell.className = "vtable-header-cell";
    cell.textContent = `Col ${i}`;
    vi.spyOn(cell, "getBoundingClientRect").mockReturnValue({
      width: 140,
      height: 36,
      top: 0,
      left: i * 140,
      bottom: 36,
      right: (i + 1) * 140,
      x: i * 140,
      y: 0,
      toJSON: () => ({}),
    });
    header.appendChild(cell);
  }

  root.appendChild(header);
  document.body.appendChild(root);
  return root;
}

describe("columnResize action", () => {
  afterEach(() => {
    document.body.innerHTML = "";
    vi.restoreAllMocks();
  });

  it("attaches resize handles only to resizable middle columns, clamps minimum width, resets on dblclick, and cleans up", () => {
    const table = buildVTable(4);
    const cells = table.querySelectorAll<HTMLElement>(".vtable-header-cell");
    const { destroy } = columnResize(table);

    // Checkbox column (0) and Actions column (3) do not get handles.
    expect(cells[0].querySelector(".vtable-col-resize")).toBeNull();
    expect(cells[3].querySelector(".vtable-col-resize")).toBeNull();

    const handle1 = cells[1].querySelector<HTMLElement>(".vtable-col-resize");
    const handle2 = cells[2].querySelector<HTMLElement>(".vtable-col-resize");
    expect(handle1).not.toBeNull();
    expect(handle2).not.toBeNull();

    const EvCtor = typeof PointerEvent !== "undefined" ? PointerEvent : MouseEvent;

    handle1!.dispatchEvent(new EvCtor("pointerdown", { bubbles: true, clientX: 200 }));
    expect(table.classList.contains("resizing")).toBe(true);

    // Growing wider updates --col-1.
    window.dispatchEvent(new EvCtor("pointermove", { bubbles: true, clientX: 260 }));
    expect(table.style.getPropertyValue("--col-1")).toBe("200px");

    // Shrinking below floor clamps at 64px.
    window.dispatchEvent(new EvCtor("pointermove", { bubbles: true, clientX: 0 }));
    expect(table.style.getPropertyValue("--col-1")).toBe("64px");

    window.dispatchEvent(new EvCtor("pointerup", { bubbles: true }));
    expect(table.classList.contains("resizing")).toBe(false);

    // Double-clicking resets custom width back to default template track.
    handle1!.dispatchEvent(new MouseEvent("dblclick", { bubbles: true }));
    expect(table.style.getPropertyValue("--col-1")).toBe("");

    destroy();
    expect(table.querySelectorAll(".vtable-col-resize").length).toBe(0);
  });
});
