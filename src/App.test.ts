import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
// Raw source, not the compiled component: the assertion is about how many times
// the tag appears in the markup, which the compiled output no longer shows.
import appSource from "./App.svelte?raw";
import iconsSource from "./components/Icons.svelte?raw";
import sidebarSource from "./components/Sidebar.svelte?raw";
import settingsSource from "./pages/Settings.svelte?raw";

vi.mock("./lib/api/client", () => ({
  API_BASE: "http://127.0.0.1:11420",
  isTauri: () => false,
  resolveApiBase: () => Promise.resolve("http://127.0.0.1:11420"),
  getApiToken: () => Promise.resolve("test-token"),
  invokeThinShell: () => Promise.resolve(null),
}));

vi.mock("./lib/api/gapClient", () => ({
  gapOp: (_kind: string, op: string) => {
    switch (op) {
      case "colimaConfig":
        return Promise.resolve({
          profile: "default",
          values: { cpu: 4, memory: 8, disk: 60, runtime: "docker", vmType: "vz", mountType: "virtiofs" },
          mtime: 1,
        });
      case "hostSpecs":
        return Promise.resolve({ cpu_cores: 8, memory_gib: 16 });
      case "telemetryConsent":
        return Promise.resolve("declined");
      case "telemetryPreview":
      case "selfHealRules":
      case "selfHealLog":
      case "kbMemoriesAll":
      case "aiModels":
        return Promise.resolve([]);
      case "selfHealEnabled":
        return Promise.resolve(false);
      case "allSettings":
        return Promise.resolve({});
      default:
        return Promise.resolve(null);
    }
  },
  gapExecute: () => Promise.resolve({ data: null, errors: [] }),
  gapDecide: () => Promise.resolve({ status: "UNAVAILABLE", model: "", router: "s1", inputTokens: 0, outputTokens: 0, answers: [] }),
  gapSubscribe: () => () => {},
  sha256Hex: () => Promise.resolve("0".repeat(64)),
}));

import Sidebar from "./components/Sidebar.svelte";
import Settings from "./pages/Settings.svelte";
import { dashboardState, uiState } from "./store.svelte";

afterEach(() => {
  uiState.sidebarCollapsed = false;
  dashboardState.colimaInstances = [];
  cleanup();
});

// Each ToastContainer keeps its own `toasts` state and subscribes to the global
// toast bus independently, so a second instance renders every toast twice. That
// is a structural constraint, not runtime behaviour — checking the source is
// enough and avoids mounting the whole component tree.
it("renders exactly one ToastContainer", () => {
  expect(appSource.match(/<ToastContainer \/>/g)).toHaveLength(1);
});

it("gives every exported SVG icon in Icons.svelte explicit width and height attributes", () => {
  const exports = [...iconsSource.matchAll(/export const (\w+)\s*=\s*`([^`]+)`/g)];
  expect(exports.length).toBeGreaterThan(20);
  for (const [, name, svg] of exports) {
    const openTag = svg.match(/<svg\b[^>]*>/)?.[0] ?? "";
    expect(openTag, `${name} should define explicit width="..."`).toMatch(/\bwidth="\d+"/);
    expect(openTag, `${name} should define explicit height="..."`).toMatch(/\bheight="\d+"/);
  }
});

it("does not mount or import any Sign-in or Account surfaces", () => {
  expect(appSource).not.toMatch(/SignInPanel|account\.svelte/);
  expect(sidebarSource).not.toMatch(/UserBadge|account/);
  expect(settingsSource).not.toMatch(/<Account\b|settings\/Account/);
});

describe("Sidebar and Settings runtime rendering without Sign-in / Account", () => {
  const sampleSystemInfo = {
    colima_installed: true,
    colima_version: "colima version 0.8.1",
    docker_installed: true,
    docker_version: "Docker version 27.5.1",
    lima_installed: true,
    lima_version: "limactl version 1.0.4",
    kubectl_installed: false,
    kubectl_version: "",
  };

  it("renders Sidebar footer in expanded and collapsed rail modes with no Sign-in badge", async () => {
    const { container } = render(Sidebar, {
      props: { systemInfo: sampleSystemInfo, onStartTour: vi.fn() },
    });

    const aside = container.querySelector("aside.sidebar");
    const footer = container.querySelector(".sidebar-footer");
    expect(aside).not.toBeNull();
    expect(aside?.classList.contains("collapsed")).toBe(false);
    expect(footer).not.toBeNull();
    expect(footer?.querySelector(".account-badge")).toBeNull();
    expect(footer?.querySelector(".footer-status")).not.toBeNull();
    expect(footer?.querySelector(".footer-controls")).not.toBeNull();
    expect(footer?.querySelector('[data-tour-id="nav-settings"]')).not.toBeNull();
    const groupLabels = Array.from(container.querySelectorAll(".nav-section-label")).map((el) =>
      el.textContent?.trim(),
    );
    expect(groupLabels).toEqual([
      "Workspace",
      "Docker Resources",
      "Infrastructure",
      "Observe & Secure",
      "AI & Developer",
    ]);
    expect(screen.queryByRole("button", { name: /sign\s*in|sign\s*out|account/i })).toBeNull();

    const collapseBtn = screen.getByRole("button", { name: /collapse sidebar/i });
    await fireEvent.click(collapseBtn);

    expect(aside?.classList.contains("collapsed")).toBe(true);
    expect(screen.getByRole("button", { name: /expand sidebar/i })).toBeTruthy();
    const navButtons = Array.from(container.querySelectorAll<HTMLButtonElement>(".nav-item"));
    expect(navButtons.length).toBeGreaterThan(10);
    for (const btn of navButtons) {
      expect(btn.getAttribute("aria-label")?.trim().length ?? 0).toBeGreaterThan(0);
    }
    expect(footer?.querySelector(".account-badge")).toBeNull();
    expect(screen.queryByRole("button", { name: /sign\s*in|sign\s*out|account/i })).toBeNull();
  });

  it("renders Settings sections cleanly without an Account section or Sign-in actions", async () => {
    const { container } = render(Settings, {
      props: { systemInfo: sampleSystemInfo },
    });

    expect(await screen.findByText(/Allow self-healing to act/i)).toBeTruthy();
    expect(screen.getByRole("heading", { name: "Settings" })).toBeTruthy();
    expect(screen.getAllByText("Appearance").length).toBeGreaterThanOrEqual(1);
    expect(screen.getAllByText("System Dependencies").length).toBeGreaterThanOrEqual(1);
    expect(screen.getAllByText("About ColimaUI").length).toBeGreaterThanOrEqual(1);
    expect(screen.queryByText(/^Account$/)).toBeNull();
    expect(screen.queryByRole("button", { name: /sign\s*in|sign\s*out|manage account/i })).toBeNull();
    expect(container.textContent).not.toMatch(/Sign in to ColimaUI|Signed in with/);
  });
});

describe("Sidebar Colima detection status", () => {
  const missingSystemInfo = {
    colima_installed: false,
    colima_version: "",
    docker_installed: false,
    docker_version: "",
    lima_installed: false,
    lima_version: "",
  };

  const runningInstance = {
    name: "default",
    status: "Running",
    arch: "aarch64",
    cpus: 4,
    memory: 8,
    disk: 60,
    runtime: "docker",
    address: "192.168.5.15",
    kubernetes: false,
  };

  it("displays Colima and running status when instances exist without colima_version", () => {
    dashboardState.colimaInstances = [runningInstance];
    const { container } = render(Sidebar, {
      props: { systemInfo: missingSystemInfo, onStartTour: vi.fn() },
    });

    expect(container.querySelector(".footer-status-label")?.textContent).toBe("Colima");
    expect(container.querySelector(".footer-status-detail")?.textContent).toBe("1 running");
    expect(screen.queryByText(/Colima not detected/i)).toBeNull();
  });

  it("displays Colima with instance status when colima_installed is true without colima_version", () => {
    const installedWithoutVersion = {
      ...missingSystemInfo,
      colima_installed: true,
    };
    const { container: stoppedContainer } = render(Sidebar, {
      props: { systemInfo: installedWithoutVersion, onStartTour: vi.fn() },
    });
    expect(stoppedContainer.querySelector(".footer-status-label")?.textContent).toBe("Colima");
    expect(stoppedContainer.querySelector(".footer-status-detail")?.textContent).toBe("Stopped");
    expect(screen.queryByText(/Colima not detected/i)).toBeNull();

    cleanup();
    dashboardState.colimaInstances = [runningInstance];
    const { container: runningContainer } = render(Sidebar, {
      props: { systemInfo: installedWithoutVersion, onStartTour: vi.fn() },
    });
    expect(runningContainer.querySelector(".footer-status-label")?.textContent).toBe("Colima");
    expect(runningContainer.querySelector(".footer-status-detail")?.textContent).toBe("1 running");
    expect(screen.queryByText(/Colima not detected/i)).toBeNull();
  });

  it("displays Colima not detected only when version, colima_installed, and instances are all absent", () => {
    const { container } = render(Sidebar, {
      props: { systemInfo: missingSystemInfo, onStartTour: vi.fn() },
    });

    expect(container.querySelector(".footer-status-label")?.textContent).toBe("Colima not detected");
    expect(container.querySelector(".footer-status-detail")?.textContent).toBe("Open Help to install it");
  });
});
