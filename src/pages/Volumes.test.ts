import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { render, cleanup, screen, fireEvent, waitFor } from "@testing-library/svelte";

const { mockGapOp, mockGlobalToast } = vi.hoisted(() => ({
  mockGapOp: vi.fn(),
  mockGlobalToast: vi.fn(),
}));

vi.mock("../lib/api/gapClient", () => ({
  gapOp: mockGapOp,
  gapExecute: vi.fn(),
  gapDecide: vi.fn(),
  gapSubscribe: vi.fn(() => () => {}),
}));

vi.mock("../lib/globalToast", () => ({
  globalToast: mockGlobalToast,
}));

vi.mock("../store/capabilities.svelte", () => ({
  blockingCapability: vi.fn().mockReturnValue(undefined),
  capabilityNotice: vi.fn().mockReturnValue({ title: "", text: "" }),
}));

import Volumes from "./Volumes.svelte";
import { resourceState } from "../store.svelte";

describe("Volumes.svelte", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    resourceState.volumes = [
      {
        Name: "pg_data",
        Driver: "local",
        Mountpoint: "/var/lib/docker/volumes/pg_data/_data",
        Scope: "local",
        Labels: "",
      },
    ];
    resourceState.volumesLoading = false;
    mockGapOp.mockImplementation(async (_kind: string, op: string) => {
      if (op === "volumes") return resourceState.volumes;
      if (op === "runtimeInfo") return "docker";
      if (op === "inspectVolume") return '[{"Name":"pg_data"}]';
      return "ok";
    });
  });

  afterEach(() => {
    cleanup();
  });

  it("renders volume table rows and dispatches volume creation via GAP", async () => {
    render(Volumes);

    expect(await screen.findByText("pg_data")).toBeInTheDocument();
    const createToggle = screen.getByRole("button", { name: /New Volume|Create Volume/i });
    await fireEvent.click(createToggle);

    const nameInput = screen.getByPlaceholderText("my-volume");
    await fireEvent.input(nameInput, { target: { value: "redis_data" } });
    await fireEvent.click(screen.getByRole("button", { name: /^Create$/i }));

    await waitFor(() => {
      expect(mockGapOp).toHaveBeenCalledWith("mutation", "createVolume", {
        name: "redis_data",
        driver: "local",
      });
    });
  });
});
