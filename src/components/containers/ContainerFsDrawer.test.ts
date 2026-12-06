import { describe, it, expect, vi, afterEach } from "vitest";
import { render, cleanup, screen, fireEvent } from "@testing-library/svelte";
import type { ComponentProps } from "svelte";
import ContainerFsDrawer from "./ContainerFsDrawer.svelte";
import FileWatchBridgeCard from "./FileWatchBridgeCard.svelte";

type FsEntry = NonNullable<ComponentProps<typeof ContainerFsDrawer>["entries"]>[number];
type FsPreview = NonNullable<ComponentProps<typeof ContainerFsDrawer>["preview"]>;
type FsView = NonNullable<ComponentProps<typeof ContainerFsDrawer>["lastView"]>;
type BindMount = NonNullable<ComponentProps<typeof FileWatchBridgeCard>["mounts"]>[number];
type WatchBridge = NonNullable<ComponentProps<typeof FileWatchBridgeCard>["bridges"]>[number];

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

describe("ContainerFsDrawer", () => {
  it("renders nothing when closed", () => {
    const { container } = render(ContainerFsDrawer, {
      props: { open: false, containerId: "web-1" },
    });
    expect(container.querySelector(".fs-drawer")).toBeNull();
  });

  it("navigates directories via entries, breadcrumbs, up button, and path input", async () => {
    const onNavigate = vi.fn();
    const onSelectFile = vi.fn();
    const entries: FsEntry[] = [
      {
        name: "routes",
        path: "/app/src/routes",
        isDir: true,
        isSymlink: false,
        size: 4096,
        mode: "drwxr-xr-x",
        modified: "Dec 6 12:30",
      },
      {
        name: "server.ts",
        path: "/app/src/server.ts",
        isDir: false,
        isSymlink: false,
        size: 1024,
        mode: "-rw-r--r--",
        modified: "Dec 6 12:31",
      },
    ];

    render(ContainerFsDrawer, {
      props: {
        open: true,
        containerId: "web-1",
        containerName: "api-server",
        currentPath: "/app/src",
        entries,
        onNavigate,
        onSelectFile,
      },
    });

    await fireEvent.click(screen.getByRole("button", { name: /routes/i }));
    expect(onNavigate).toHaveBeenCalledWith("/app/src/routes");

    await fireEvent.click(screen.getByRole("button", { name: "app" }));
    expect(onNavigate).toHaveBeenCalledWith("/app");

    await fireEvent.click(screen.getByRole("button", { name: "Up" }));
    expect(onNavigate).toHaveBeenCalledWith("/app");

    const pathInput = screen.getByRole("textbox", { name: /Container path/i });
    await fireEvent.input(pathInput, { target: { value: "/etc/nginx" } });
    await fireEvent.click(screen.getByRole("button", { name: "Go" }));
    expect(onNavigate).toHaveBeenCalledWith("/etc/nginx");

    await fireEvent.click(screen.getByRole("button", { name: /server\.ts/i }));
    expect(onSelectFile).toHaveBeenCalledWith(entries[1]);
  });

  it("renders redacted read-only preview, binary notice, and dispatches Open Read-Only in Finder", async () => {
    const onOpenFinder = vi.fn();
    const preview: FsPreview = {
      path: "/app/.env",
      content: "API_KEY=<redacted>\nPORT=3000\n",
      truncated: true,
      isBinary: false,
      sizeBytes: 300_000,
    };
    const lastView: FsView = {
      containerId: "web-1",
      subpath: "/app",
      hostDir: "/tmp/cui-fs/web-1-abc",
      fileCount: 12,
      totalBytes: 4096,
      opened: true,
    };

    const { rerender } = render(ContainerFsDrawer, {
      props: {
        open: true,
        containerId: "web-1",
        currentPath: "/app",
        preview,
        lastView,
        onOpenFinder,
      },
    });

    expect(screen.getByText("Redacted")).toBeInTheDocument();
    expect(screen.getByText("Truncated (256 KiB cap)")).toBeInTheDocument();
    expect(screen.getByText(/API_KEY=<redacted>/)).toBeInTheDocument();
    expect(screen.getByText(/\/tmp\/cui-fs\/web-1-abc/)).toBeInTheDocument();

    await fireEvent.click(screen.getByRole("button", { name: /Open Read-Only in Finder/i }));
    expect(onOpenFinder).toHaveBeenCalledWith("/app");

    await rerender({
      open: true,
      containerId: "web-1",
      currentPath: "/app",
      preview: {
        path: "/app/logo.png",
        content: "",
        truncated: false,
        isBinary: true,
        sizeBytes: 2048,
      },
      onOpenFinder,
    });
    expect(
      screen.getByText(/Binary file preview is disabled in read-only text mode/i),
    ).toBeInTheDocument();
  });
});

describe("FileWatchBridgeCard", () => {
  it("renders empty state when no bind mounts exist", () => {
    render(FileWatchBridgeCard, {
      props: { containerId: "web-1", mounts: [], bridges: [] },
    });
    expect(
      screen.getByText(/No host bind mounts detected for this container/i),
    ).toBeInTheDocument();
  });

  it("starts a watch bridge for an idle bind mount and displays live eventsSynced + stop callback", async () => {
    const onStartBridge = vi.fn();
    const onStopBridge = vi.fn();
    const onRefresh = vi.fn();

    const mount: BindMount = {
      containerId: "web-1",
      containerName: "vite-dev",
      hostPath: "/Users/dev/frontend",
      guestPath: "/app",
      rw: true,
    };

    const { rerender } = render(FileWatchBridgeCard, {
      props: {
        containerId: "web-1",
        mounts: [mount],
        bridges: [],
        onStartBridge,
        onStopBridge,
        onRefresh,
      },
    });

    expect(screen.getByText("/Users/dev/frontend")).toBeInTheDocument();
    expect(screen.getByText("/app")).toBeInTheDocument();
    expect(screen.getByText("Idle")).toBeInTheDocument();

    await fireEvent.click(screen.getByRole("button", { name: /Start Watch Bridge/i }));
    expect(onStartBridge).toHaveBeenCalledWith(mount);

    await fireEvent.click(screen.getByRole("button", { name: /Refresh/i }));
    expect(onRefresh).toHaveBeenCalledTimes(1);

    const activeBridge: WatchBridge = {
      id: "wb-1234",
      containerId: "web-1",
      containerName: "vite-dev",
      hostPath: "/Users/dev/frontend",
      guestPath: "/app",
      running: true,
      eventsSynced: 14,
      lastEventAt: "2026-12-06T18:00:00Z",
      ignoredPatterns: [".git", "node_modules"],
    };

    await rerender({
      containerId: "web-1",
      mounts: [mount],
      bridges: [activeBridge],
      onStartBridge,
      onStopBridge,
      onRefresh,
    });

    expect(screen.getByText("Watching")).toBeInTheDocument();
    expect(screen.getByText("14 events synced")).toBeInTheDocument();
    expect(screen.getByText(/Ignoring: \.git, node_modules/)).toBeInTheDocument();

    await fireEvent.click(screen.getByRole("button", { name: /Stop Watch Bridge/i }));
    expect(onStopBridge).toHaveBeenCalledWith(activeBridge);
  });
});
