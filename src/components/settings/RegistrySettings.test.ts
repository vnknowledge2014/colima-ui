import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { render, cleanup, screen, fireEvent, waitFor } from "@testing-library/svelte";

const {
  mockPresets,
  mockList,
  mockLogin,
  mockLogout,
  mockGetProxy,
  mockSetProxy,
  mockToast,
} = vi.hoisted(() => ({
  mockPresets: vi.fn(),
  mockList: vi.fn(),
  mockLogin: vi.fn(),
  mockLogout: vi.fn(),
  mockGetProxy: vi.fn(),
  mockSetProxy: vi.fn(),
  mockToast: vi.fn(),
}));

vi.mock("../../lib/api/registries", () => ({
  registriesApi: {
    presets: mockPresets,
    list: mockList,
    login: mockLogin,
    logout: mockLogout,
    getProxy: mockGetProxy,
    setProxy: mockSetProxy,
  },
}));

vi.mock("../../lib/globalToast", () => ({
  globalToast: mockToast,
}));

import RegistrySettings from "./RegistrySettings.svelte";

describe("RegistrySettings", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mockPresets.mockResolvedValue([
      { id: "ghcr", name: "GitHub Container Registry", server: "ghcr.io", category: "public", hint: "PAT" },
      { id: "nvcr", name: "NVIDIA NGC", server: "nvcr.io", category: "cloud", hint: "NGC key" },
    ]);
    mockList.mockResolvedValue([
      { server: "ghcr.io", username: "octocat", storedInKeychain: true, hasDockerAuth: true },
    ]);
    mockGetProxy.mockResolvedValue({
      mode: "inherited",
      httpProxy: "",
      httpsProxy: "",
      noProxy: "localhost,127.0.0.1",
    });
    mockLogin.mockResolvedValue({
      server: "nvcr.io",
      username: "$oauthtoken",
      storedInKeychain: true,
      hasDockerAuth: true,
    });
    mockSetProxy.mockResolvedValue({
      mode: "manual",
      httpProxy: "http://127.0.0.1:7890",
      httpsProxy: "",
      noProxy: "localhost,127.0.0.1",
    });
  });

  afterEach(() => {
    cleanup();
  });

  it("renders presets, logs in to Keychain, and saves manual proxy config", async () => {
    render(RegistrySettings);

    expect(await screen.findByTestId("registry-row-ghcr.io")).toBeInTheDocument();
    expect(screen.getByText(/2 presets/i)).toBeInTheDocument();

    const presetSelect = screen.getByLabelText(/preset/i);
    await fireEvent.change(presetSelect, { target: { value: "nvcr" } });

    await fireEvent.input(screen.getByLabelText(/username/i), {
      target: { value: "$oauthtoken" },
    });
    await fireEvent.input(screen.getByLabelText(/password/i), {
      target: { value: "nvapi-secret" },
    });

    await fireEvent.click(
      screen.getByRole("button", { name: /log in & save to keychain/i }),
    );
    await waitFor(() =>
      expect(mockLogin).toHaveBeenCalledWith("nvcr.io", "$oauthtoken", "nvapi-secret"),
    );

    await fireEvent.click(screen.getByRole("button", { name: /^manual$/i }));
    await fireEvent.input(screen.getByLabelText("HTTP_PROXY"), {
      target: { value: "http://127.0.0.1:7890" },
    });
    await fireEvent.click(screen.getByRole("button", { name: /save proxy/i }));
    await waitFor(() =>
      expect(mockSetProxy).toHaveBeenCalledWith(
        expect.objectContaining({
          mode: "manual",
          httpProxy: "http://127.0.0.1:7890",
        }),
      ),
    );
  });
});
