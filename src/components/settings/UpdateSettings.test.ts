import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { render, cleanup, screen, fireEvent, waitFor } from "@testing-library/svelte";

const { mockUpdaterCheck, mockIsTauri, mockGlobalToast, mockOpenExternal } = vi.hoisted(() => ({
  mockUpdaterCheck: vi.fn(),
  mockIsTauri: vi.fn(() => true),
  mockGlobalToast: vi.fn(),
  mockOpenExternal: vi.fn().mockResolvedValue(undefined),
}));

vi.mock("@tauri-apps/plugin-updater", () => ({
  check: mockUpdaterCheck,
}));

vi.mock("../../lib/env", () => ({
  isRunningInTauri: () => mockIsTauri(),
}));

vi.mock("../../lib/globalToast", () => ({
  globalToast: mockGlobalToast,
}));

vi.mock("../../lib/external-links", () => ({
  REPO_URL: "https://github.com/vnknowledge2014/colima-ui",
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

  it("shows browser-only description when outside Tauri desktop app", () => {
    mockIsTauri.mockReturnValue(false);
    render(UpdateSettings);

    expect(
      screen.getByText(/Automatic updates are available in the desktop app/i),
    ).toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: /check for updates/i }),
    ).not.toBeInTheDocument();
  });

  it("reports up-to-date when updater returns null", async () => {
    mockUpdaterCheck.mockResolvedValueOnce(null);
    render(UpdateSettings);

    await fireEvent.click(screen.getByRole("button", { name: /check for updates/i }));

    expect(
      await screen.findByText(/You are on the latest version/i),
    ).toBeInTheDocument();
  });

  it("renders graceful unsigned hint and Open GitHub Releases button on missing latest.json", async () => {
    mockUpdaterCheck.mockRejectedValueOnce(
      new Error("Could not fetch a valid release JSON from the remote"),
    );
    render(UpdateSettings);

    await fireEvent.click(screen.getByRole("button", { name: /check for updates/i }));

    expect(
      await screen.findByText(/Could not check for updates/i),
    ).toBeInTheDocument();
    expect(
      screen.getByText(/does not publish a signed updater manifest \(latest\.json\) yet/i),
    ).toBeInTheDocument();

    const openBtn = screen.getByRole("button", { name: /Open GitHub Releases/i });
    await fireEvent.click(openBtn);
    expect(mockOpenExternal).toHaveBeenCalledWith(
      "https://github.com/vnknowledge2014/colima-ui/releases",
    );
  });

  it("distinguishes network/proxy errors from missing latest.json manifest", async () => {
    mockUpdaterCheck.mockRejectedValueOnce(
      new Error(
        "error sending request for url (https://github.com/vnknowledge2014/colima-ui/releases/latest/download/latest.json)",
      ),
    );
    render(UpdateSettings);

    await fireEvent.click(screen.getByRole("button", { name: /check for updates/i }));

    expect(
      await screen.findByText(/Check your internet connection or proxy settings/i),
    ).toBeInTheDocument();
    expect(
      screen.queryByText(/does not publish a signed updater manifest \(latest\.json\) yet/i),
    ).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: /Open GitHub Releases/i })).toBeInTheDocument();
  });

  it("displays available update details and installs on click", async () => {
    const downloadAndInstall = vi.fn().mockResolvedValue(undefined);
    mockUpdaterCheck.mockResolvedValueOnce({
      version: "0.3.13",
      body: "GraphProtocol updates",
      downloadAndInstall,
    });
    render(UpdateSettings);

    await fireEvent.click(screen.getByRole("button", { name: /check for updates/i }));

    expect(await screen.findByText(/New version: 0\.3\.13/i)).toBeInTheDocument();
    await fireEvent.click(screen.getByRole("button", { name: /Download & install/i }));

    await waitFor(() => expect(downloadAndInstall).toHaveBeenCalledTimes(1));
    expect(mockGlobalToast).toHaveBeenCalledWith(
      "success",
      expect.stringMatching(/Update installed/i),
    );
  });
});
