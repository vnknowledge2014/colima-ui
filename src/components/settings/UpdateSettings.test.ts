import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { render, cleanup, screen, fireEvent, waitFor } from "@testing-library/svelte";

const { mockUpdaterCheck, mockReleaseCheck, mockIsTauri, mockGlobalToast, mockOpenExternal } = vi.hoisted(() => ({
  mockUpdaterCheck: vi.fn(),
  mockReleaseCheck: vi.fn(),
  mockIsTauri: vi.fn(() => true),
  mockGlobalToast: vi.fn(),
  mockOpenExternal: vi.fn().mockResolvedValue(undefined),
}));

vi.mock("@tauri-apps/plugin-updater", () => ({
  check: mockUpdaterCheck,
}));

vi.mock("../../lib/api/gap", () => ({
  gapApi: {
    checkReleaseUpdate: mockReleaseCheck,
  },
}));

vi.mock("../../lib/env", () => ({
  isRunningInTauri: () => mockIsTauri(),
}));

vi.mock("../../lib/globalToast", () => ({
  globalToast: mockGlobalToast,
}));

vi.mock("../../lib/external-links", () => ({
  REPO_URL: "https://github.com/vnknowledge2014/omni-colima-ui",
  openExternal: mockOpenExternal,
}));

import UpdateSettings from "./UpdateSettings.svelte";

describe("UpdateSettings.svelte", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mockIsTauri.mockReturnValue(true);
  });

  afterEach(() => {
    cleanup();
  });

  it("checks via GitHub Releases API when running outside Tauri desktop app", async () => {
    mockIsTauri.mockReturnValue(false);
    mockReleaseCheck.mockResolvedValueOnce({
      currentVersion: "0.4.0",
      latestVersion: "0.4.0",
      updateAvailable: false,
      releaseUrl: "https://github.com/vnknowledge2014/omni-colima-ui/releases/tag/v0.4.0",
      releaseName: "v0.4.0",
      releaseNotes: "",
      hasSignedManifest: false,
      noPublishedRelease: false,
      source: "github_releases_api",
    });
    render(UpdateSettings);

    expect(
      screen.getByText(/Checks the latest ColimaUI release on GitHub Releases/i),
    ).toBeInTheDocument();
    await fireEvent.click(screen.getByRole("button", { name: /check for updates/i }));

    expect(mockUpdaterCheck).not.toHaveBeenCalled();
    expect(mockReleaseCheck).toHaveBeenCalledTimes(1);
    expect(
      await screen.findByText(/You are on the latest version \(v0\.4\.0\)/i),
    ).toBeInTheDocument();
  });

  it("reports up-to-date when signed updater returns null", async () => {
    mockUpdaterCheck.mockResolvedValueOnce(null);
    render(UpdateSettings);

    await fireEvent.click(screen.getByRole("button", { name: /check for updates/i }));

    expect(
      await screen.findByText(/You are on the latest version/i),
    ).toBeInTheDocument();
    expect(mockReleaseCheck).not.toHaveBeenCalled();
  });

  it("falls back silently to GitHub Releases and shows up-to-date when latest.json is missing", async () => {
    mockUpdaterCheck.mockRejectedValueOnce(
      new Error("Could not fetch a valid release JSON from the remote"),
    );
    mockReleaseCheck.mockResolvedValueOnce({
      currentVersion: "0.4.0",
      latestVersion: "0.4.0",
      updateAvailable: false,
      releaseUrl: "https://github.com/vnknowledge2014/omni-colima-ui/releases/tag/v0.4.0",
      releaseName: "v0.4.0",
      releaseNotes: "",
      hasSignedManifest: false,
      noPublishedRelease: false,
      source: "github_releases_api",
    });
    render(UpdateSettings);

    await fireEvent.click(screen.getByRole("button", { name: /check for updates/i }));

    expect(
      await screen.findByText(/You are on the latest version \(v0\.4\.0\)/i),
    ).toBeInTheDocument();
    expect(screen.getByText(/Checked via GitHub Releases/i)).toBeInTheDocument();
    expect(screen.queryByText(/Could not check for updates/i)).not.toBeInTheDocument();
    expect(mockGlobalToast).not.toHaveBeenCalled();
  });

  it("falls back to GitHub Releases and shows manual download card when a newer tag exists", async () => {
    mockUpdaterCheck.mockRejectedValueOnce(
      new Error("Could not fetch a valid release JSON from the remote"),
    );
    mockReleaseCheck.mockResolvedValueOnce({
      currentVersion: "0.4.0",
      latestVersion: "0.5.0",
      updateAvailable: true,
      releaseUrl: "https://github.com/vnknowledge2014/omni-colima-ui/releases/tag/v0.5.0",
      releaseName: "v0.5.0",
      releaseNotes: "System-1 Router v2 and adaptive UI",
      hasSignedManifest: false,
      noPublishedRelease: false,
      source: "github_releases_api",
    });
    render(UpdateSettings);

    await fireEvent.click(screen.getByRole("button", { name: /check for updates/i }));

    expect(await screen.findByText(/Update available: v0\.5\.0/i)).toBeInTheDocument();
    expect(screen.getByText(/System-1 Router v2 and adaptive UI/i)).toBeInTheDocument();
    expect(screen.queryByText(/Could not check for updates/i)).not.toBeInTheDocument();

    await fireEvent.click(
      screen.getByRole("button", { name: /Download from GitHub Releases/i }),
    );
    expect(mockOpenExternal).toHaveBeenCalledWith(
      "https://github.com/vnknowledge2014/omni-colima-ui/releases/tag/v0.5.0",
    );
  });

  it("distinguishes network/proxy errors without falling back blindly", async () => {
    mockUpdaterCheck.mockRejectedValueOnce(
      new Error(
        "error sending request for url (https://github.com/vnknowledge2014/omni-colima-ui/releases/latest/download/latest.json)",
      ),
    );
    render(UpdateSettings);

    await fireEvent.click(screen.getByRole("button", { name: /check for updates/i }));

    expect(
      await screen.findByText(/Check your internet connection or proxy settings/i),
    ).toBeInTheDocument();
    expect(mockReleaseCheck).not.toHaveBeenCalled();
    expect(screen.getByRole("button", { name: /Open GitHub Releases/i })).toBeInTheDocument();
  });

  it("displays signed update details and installs on click", async () => {
    const downloadAndInstall = vi.fn().mockResolvedValue(undefined);
    mockUpdaterCheck.mockResolvedValueOnce({
      version: "0.5.1",
      body: "Signed GraphProtocol updates",
      downloadAndInstall,
    });
    render(UpdateSettings);

    await fireEvent.click(screen.getByRole("button", { name: /check for updates/i }));

    expect(await screen.findByText(/New signed version: v0\.5\.1/i)).toBeInTheDocument();
    await fireEvent.click(screen.getByRole("button", { name: /Download & install/i }));

    await waitFor(() => expect(downloadAndInstall).toHaveBeenCalledTimes(1));
    expect(mockGlobalToast).toHaveBeenCalledWith(
      "success",
      expect.stringMatching(/Update installed/i),
    );
  });
});
