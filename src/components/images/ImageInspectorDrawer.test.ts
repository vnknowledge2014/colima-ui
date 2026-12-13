import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { render, cleanup, screen, fireEvent, waitFor } from "@testing-library/svelte";

const { mockLayers, mockBrowse, mockPreview } = vi.hoisted(() => ({
  mockLayers: vi.fn(),
  mockBrowse: vi.fn(),
  mockPreview: vi.fn(),
}));

vi.mock("../../lib/api/docker", () => ({
  dockerApi: {
    imageLayers: mockLayers,
    imageFsBrowse: mockBrowse,
    imageFsPreview: mockPreview,
  },
}));

import ImageInspectorDrawer from "./ImageInspectorDrawer.svelte";

describe("ImageInspectorDrawer", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mockLayers.mockResolvedValue({
      image: "nginx:alpine",
      architecture: "arm64",
      os: "linux",
      digest: "sha256:aaa",
      totalSizeBytes: 25_000_000,
      layerCount: 2,
      layers: [
        {
          id: "sha256:111",
          createdAt: "2026-12-01",
          createdBy: "CMD [\"nginx\",\"-g\",\"daemon off;\"]",
          size: "0B",
          sizeBytes: 0,
          comment: "",
          emptyLayer: true,
        },
        {
          id: "sha256:222",
          createdAt: "2026-12-01",
          createdBy: "apk add --no-cache nginx",
          size: "25MB",
          sizeBytes: 25_000_000,
          comment: "",
          emptyLayer: false,
        },
      ],
    });
    mockBrowse.mockImplementation(async (_img: string, path: string) => {
      if (path === "/") {
        return [
          {
            name: "etc",
            path: "/etc",
            isDir: true,
            isSymlink: false,
            size: 0,
            mode: "drwxr-xr-x",
            modified: "",
          },
        ];
      }
      return [
        {
          name: "nginx.conf",
          path: "/etc/nginx.conf",
          isDir: false,
          isSymlink: false,
          size: 24,
          mode: "-rw-r--r--",
          modified: "",
        },
      ];
    });
    mockPreview.mockResolvedValue({
      path: "/etc/nginx.conf",
      content: "worker_processes auto;",
      truncated: false,
      isBinary: false,
      sizeBytes: 24,
    });
  });

  afterEach(() => {
    cleanup();
  });

  it("shows overview JSON immediately and lazily loads Layers and Read-Only Files", async () => {
    render(ImageInspectorDrawer, {
      props: {
        imageId: "sha256:abc",
        imageRef: "nginx:alpine",
        inspectData: '{"Id":"sha256:abc"}',
      },
    });

    expect(screen.getByText('{"Id":"sha256:abc"}')).toBeInTheDocument();

    await fireEvent.click(screen.getByRole("tab", { name: "Layers" }));
    expect(await screen.findByText(/apk add --no-cache nginx/)).toBeInTheDocument();
    expect(screen.getByText("linux/arm64")).toBeInTheDocument();

    await fireEvent.click(screen.getByRole("tab", { name: /Files \(Read-Only\)/i }));
    const etcBtn = await screen.findByRole("button", { name: /etc\//i });
    await fireEvent.click(etcBtn);
    const confBtn = await screen.findByRole("button", { name: /nginx\.conf/i });
    await fireEvent.click(confBtn);

    await waitFor(() => {
      expect(mockPreview).toHaveBeenCalledWith("nginx:alpine", "/etc/nginx.conf");
      expect(screen.getByText("worker_processes auto;")).toBeInTheDocument();
    });
  });
});
