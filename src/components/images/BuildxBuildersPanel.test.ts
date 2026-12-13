import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { render, cleanup, screen, fireEvent, waitFor } from "@testing-library/svelte";

const {
  mockList,
  mockInspect,
  mockCreate,
  mockUse,
  mockRemove,
  mockToast,
  mockConfirm,
} = vi.hoisted(() => ({
  mockList: vi.fn(),
  mockInspect: vi.fn(),
  mockCreate: vi.fn(),
  mockUse: vi.fn(),
  mockRemove: vi.fn(),
  mockToast: vi.fn(),
  mockConfirm: vi.fn(),
}));

vi.mock("../../lib/api/docker", () => ({
  dockerApi: {
    buildxList: mockList,
    buildxInspect: mockInspect,
    buildxCreate: mockCreate,
    buildxUse: mockUse,
    buildxRemove: mockRemove,
  },
}));

vi.mock("../../lib/globalToast", () => ({
  globalToast: mockToast,
}));

vi.mock("../../store/confirm.svelte", () => ({
  confirm: mockConfirm,
}));

import BuildxBuildersPanel from "./BuildxBuildersPanel.svelte";

describe("BuildxBuildersPanel", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mockConfirm.mockResolvedValue(true);
    mockList.mockResolvedValue([
      {
        name: "default",
        driver: "docker",
        endpoint: "unix:///var/run/docker.sock",
        status: "running",
        isDefault: true,
        platforms: ["linux/arm64"],
        nodes: [],
      },
      {
        name: "multiarch",
        driver: "docker-container",
        endpoint: "colima",
        status: "running",
        isDefault: false,
        platforms: ["linux/arm64", "linux/amd64"],
        nodes: [],
      },
    ]);
    mockCreate.mockResolvedValue({
      name: "ci-builder",
      driver: "docker-container",
      status: "inactive",
      platforms: ["linux/arm64", "linux/amd64"],
      raw: "Name: ci-builder\nDriver: docker-container",
    });
    mockUse.mockResolvedValue({ active: "multiarch" });
    mockRemove.mockResolvedValue({ removed: true, name: "multiarch" });
  });

  afterEach(() => {
    cleanup();
  });

  it("renders builders, protects default remove button, creates and switches active builder", async () => {
    render(BuildxBuildersPanel);

    expect(await screen.findByText("multiarch")).toBeInTheDocument();
    expect(screen.getByText("linux/amd64")).toBeInTheDocument();

    const removeButtons = screen.getAllByRole("button", { name: "Remove" });
    expect(removeButtons[0]).toBeDisabled();
    expect(removeButtons[1]).not.toBeDisabled();

    const useButtons = screen.getAllByRole("button", { name: "Use" });
    await fireEvent.click(useButtons[1]);
    await waitFor(() => {
      expect(mockUse).toHaveBeenCalledWith("multiarch");
    });

    const nameInput = screen.getByPlaceholderText("multiarch");
    await fireEvent.input(nameInput, { target: { value: "ci-builder" } });
    await fireEvent.click(screen.getByRole("button", { name: "Create Builder" }));

    await waitFor(() => {
      expect(mockCreate).toHaveBeenCalledWith(
        expect.objectContaining({
          name: "ci-builder",
          driver: "docker-container",
          platforms: ["linux/arm64", "linux/amd64"],
        }),
      );
    });
  });
});
