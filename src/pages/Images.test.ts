import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { render, screen, fireEvent, waitFor, cleanup } from "@testing-library/svelte";
import Images from "./Images.svelte";
import { dockerState } from "../store.svelte";
import { dockerApi } from "../lib/api";
import type { DockerImage } from "../lib/api";

const { mockDockerApi, mockGetRuntimeInfo } = vi.hoisted(() => ({
  mockDockerApi: {
    listImages: vi.fn(),
    pullImage: vi.fn().mockResolvedValue(""),
    removeImage: vi.fn().mockResolvedValue(undefined),
    pruneImages: vi.fn().mockResolvedValue(""),
    inspectImage: vi.fn().mockResolvedValue('{"Id":"sha256:abc"}'),
    tagImage: vi.fn().mockResolvedValue(undefined),
    buildxList: vi.fn().mockResolvedValue([
      {
        name: "default",
        driver: "docker",
        endpoint: "unix:///var/run/docker.sock",
        status: "running",
        isDefault: true,
        platforms: ["linux/arm64"],
        nodes: [],
      },
    ]),
    buildxInspect: vi.fn().mockResolvedValue({
      name: "default",
      driver: "docker",
      status: "running",
      platforms: ["linux/arm64"],
      raw: "Name: default",
    }),
    buildxCreate: vi.fn(),
    buildxUse: vi.fn(),
    buildxRemove: vi.fn(),
    imageLayers: vi.fn().mockResolvedValue({
      image: "gap-ga-runner:ubuntu24.04",
      architecture: "arm64",
      os: "linux",
      digest: "sha256:eab13e8c63001122",
      totalSizeBytes: 1024,
      layerCount: 1,
      layers: [],
    }),
    imageFsBrowse: vi.fn().mockResolvedValue([]),
    imageFsPreview: vi.fn(),
  },
  mockGetRuntimeInfo: vi.fn().mockResolvedValue("docker"),
}));

vi.mock("../lib/api", () => ({
  dockerApi: mockDockerApi,
  sysMethods: {
    getRuntimeInfo: mockGetRuntimeInfo,
  },
}));

vi.mock("../lib/api/docker", () => ({
  dockerApi: mockDockerApi,
}));

vi.mock("../lib/topology-link", () => ({
  viewInTopology: vi.fn(),
}));

vi.mock("../store/capabilities.svelte", () => ({
  blockingCapability: vi.fn().mockReturnValue(undefined),
  capabilityNotice: vi.fn().mockReturnValue({ title: "", text: "" }),
}));

describe("Images.svelte table layout & row action controls", () => {
  const sampleImages: DockerImage[] = [
    {
      Id: "sha256:eab13e8c63001122",
      Repository: "gap-ga-runner",
      Tag: "ubuntu24.04",
      Size: "3.7 GB",
      CreatedAt: "2026-11-20T10:00:00Z",
    },
    {
      Id: "sha256:96f65fd797abcdef",
      Repository: "swebench/sweb.eval.x86_64.sympy_1776_sympy-23117",
      Tag: "22-bookworm-slim",
      Size: "313.7 MB",
      CreatedAt: "2026-08-15T10:00:00Z",
    },
  ];

  beforeEach(() => {
    vi.clearAllMocks();
    dockerState.images = [...sampleImages];
    dockerState.imagesError = null;
    vi.mocked(dockerApi.listImages).mockResolvedValue([...sampleImages]);
  });

  afterEach(() => {
    cleanup();
  });

  it("renders single keyboard-focusable scroll region, balanced full tags, and unclipped sticky action icon buttons", () => {
    const { container } = render(Images);

    const scrollRegion = container.querySelector<HTMLElement>(".vtable-x");
    expect(scrollRegion).not.toBeNull();
    expect(scrollRegion?.getAttribute("role")).toBe("region");
    expect(scrollRegion?.getAttribute("tabindex")).toBe("0");

    const tableTrack = scrollRegion?.querySelector<HTMLElement>(".vtable-table");
    expect(tableTrack).not.toBeNull();

    const headerActions = container.querySelector<HTMLElement>(".vtable-header-actions");
    expect(headerActions).not.toBeNull();

    const rowActionsCells = container.querySelectorAll<HTMLElement>(".vtable-cell-actions");
    expect(rowActionsCells.length).toBe(2);

    const tagPills = Array.from(container.querySelectorAll<HTMLElement>(".image-tag-pill"));
    expect(tagPills.map((el) => el.textContent)).toEqual(["ubuntu24.04", "22-bookworm-slim"]);
    expect(tagPills[0].getAttribute("title")).toBe("ubuntu24.04");
    expect(tagPills[1].getAttribute("title")).toBe("22-bookworm-slim");

    const firstRowActionBtns = rowActionsCells[0].querySelectorAll(".vtable-actions > button");
    expect(firstRowActionBtns.length).toBe(4);
    for (const btn of Array.from(firstRowActionBtns)) {
      expect(btn.classList.contains("btn-icon")).toBe(true);
      expect(btn.getAttribute("data-tooltip")).toBeTruthy();
      expect(btn.getAttribute("aria-label")).toBeTruthy();
    }
    const overflowTrigger = rowActionsCells[0].querySelector(".vtable-actions-overflow .action-overflow-trigger");
    expect(overflowTrigger?.classList.contains("btn-icon")).toBe(true);
    expect(overflowTrigger?.getAttribute("aria-label")).toBeTruthy();
  });

  it("opens inline tag editor, inspects details, and opens confirmation modal via action buttons", async () => {
    const { container } = render(Images);

    const tagBtn = screen.getByRole("button", {
      name: /Tag image gap-ga-runner:ubuntu24\.04/i,
    });
    await fireEvent.click(tagBtn);

    const tagExpanded = container.querySelector<HTMLElement>(".vtable-expanded");
    expect(tagExpanded).not.toBeNull();
    expect(screen.getByPlaceholderText("myrepo/myimage:v1.0")).toBeDefined();

    const inspectBtn = screen.getByRole("button", {
      name: /Inspect gap-ga-runner:ubuntu24\.04/i,
    });
    await fireEvent.click(inspectBtn);

    await waitFor(() => {
      expect(dockerApi.inspectImage).toHaveBeenCalledWith("sha256:eab13e8c63001122");
      expect(screen.getByText('{"Id":"sha256:abc"}')).toBeDefined();
    });

    const removeBtn = screen.getByRole("button", {
      name: /Remove image gap-ga-runner:ubuntu24\.04/i,
    });
    await fireEvent.click(removeBtn);

    expect(screen.getByRole("heading", { level: 2, name: /Remove Image/i })).toBeDefined();
  });

  it("switches to Buildx Builders tab and lists configured builders", async () => {
    render(Images);

    await fireEvent.click(screen.getByRole("tab", { name: "Buildx Builders" }));
    expect(await screen.findByText("Create Multi-Platform Builder")).toBeDefined();
    await waitFor(() => {
      expect(dockerApi.buildxList).toHaveBeenCalled();
    });
  });
});
