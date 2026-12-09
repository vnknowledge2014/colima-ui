import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

let tauriMode = false;
const mockInvoke = vi.fn();

vi.mock("../env", () => ({
  isRunningInTauri: () => tauriMode,
}));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => mockInvoke(...args),
}));

describe("api/client Thin Shell IPC & health discovery", () => {
  beforeEach(() => {
    vi.resetModules();
    vi.clearAllMocks();
    tauriMode = false;
  });

  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("invokes preserved Thin Shell commands with camelCase args in Tauri Desktop mode", async () => {
    tauriMode = true;
    mockInvoke.mockResolvedValue("saved-ok");

    const { invokeThinShell } = await import("./client");
    const out = await invokeThinShell<string>("configure_autostart", { enable: true });

    expect(out).toBe("saved-ok");
    expect(mockInvoke).toHaveBeenCalledWith("configure_autostart", { enable: true });
  });

  it("rejects Thin Shell commands cleanly outside Tauri Desktop mode", async () => {
    tauriMode = false;
    const { AppErrorException } = await import("../errors");
    const { invokeThinShell } = await import("./client");

    await expect(
      invokeThinShell("save_ai_secret", { provider: "openai", apiKey: "k" }),
    ).rejects.toBeInstanceOf(AppErrorException);
  });

  it("probes /api/health across ports and surfaces HTTP errors as AppErrorException", async () => {
    tauriMode = false;
    const fetchMock = vi.fn().mockImplementation(async (url: string) => {
      if (url.startsWith("http://127.0.0.1:11420/api/health")) {
        return {
          ok: false,
          status: 502,
          json: async () => ({}),
        };
      }
      return {
        ok: true,
        status: 200,
        json: async () => ({ ok: true, status: "healthy" }),
      };
    });
    vi.stubGlobal("fetch", fetchMock);

    const { resolveApiBase, apiHealth, resetApiBaseCache } = await import("./client");
    const { AppErrorException } = await import("../errors");

    resetApiBaseCache();
    const base = await resolveApiBase();
    expect(base).toMatch(/^http:\/\/127\.0\.0\.1:1142\d$/);

    await expect(apiHealth("http://127.0.0.1:11420")).rejects.toBeInstanceOf(AppErrorException);
  });
});
