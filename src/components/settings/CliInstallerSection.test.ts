import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { render, cleanup, screen, fireEvent, waitFor } from "@testing-library/svelte";

const { mockGetStatus, mockInstall, mockToast } = vi.hoisted(() => ({
  mockGetStatus: vi.fn(),
  mockInstall: vi.fn(),
  mockToast: vi.fn(),
}));

vi.mock("../../lib/api/system", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../lib/api/system")>();
  return {
    ...actual,
    cliInstallApi: {
      getStatus: mockGetStatus,
      install: mockInstall,
    },
  };
});

vi.mock("../../lib/globalToast", () => ({
  globalToast: mockToast,
}));

import CliInstallerSection from "./CliInstallerSection.svelte";

describe("CliInstallerSection", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  afterEach(() => {
    cleanup();
  });

  it("installs bundled cui symlink on click", async () => {
    mockGetStatus.mockResolvedValue({
      status: "missing",
      installedPath: null,
      bundledPath: "/Applications/ColimaUI.app/Contents/Resources/resources/bin/cui",
      targetPath: "/usr/local/bin/cui",
      translocated: false,
      canInstall: true,
      version: "0.4.0",
      manualCommand: "sudo ln -sf ...",
      hint: null,
    });
    mockInstall.mockResolvedValue({
      status: "app",
      installedPath: "/usr/local/bin/cui",
      bundledPath: "/Applications/ColimaUI.app/Contents/Resources/resources/bin/cui",
      targetPath: "/usr/local/bin/cui",
      translocated: false,
      canInstall: true,
      version: "0.4.0",
      manualCommand: "sudo ln -sf ...",
      hint: null,
    });

    render(CliInstallerSection);
    expect(await screen.findByText("NOT LINKED")).toBeInTheDocument();

    await fireEvent.click(
      screen.getByRole("button", { name: /install cui cli/i }),
    );
    await waitFor(() => expect(mockInstall).toHaveBeenCalledTimes(1));
    expect(await screen.findByText("LINKED TO APP")).toBeInTheDocument();
  });

  it("warns and disables install under AppTranslocation", async () => {
    mockGetStatus.mockResolvedValue({
      status: "missing",
      installedPath: null,
      bundledPath: null,
      targetPath: "/usr/local/bin/cui",
      translocated: true,
      canInstall: false,
      version: "0.4.0",
      manualCommand: "sudo ln -sf ...",
      hint: "Move app to /Applications",
    });

    render(CliInstallerSection);
    expect(
      await screen.findByText(/App Translocation detected/i),
    ).toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: /install cui cli/i }),
    ).toBeNull();
  });
});
