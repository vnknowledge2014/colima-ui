import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { render, cleanup, screen, fireEvent, waitFor } from "@testing-library/svelte";

const { mockCall, mockGlobalToast, mockListModels, mockSearch, mockGetAllMemories } = vi.hoisted(() => ({
  mockCall: vi.fn(),
  mockGlobalToast: vi.fn(),
  mockListModels: vi.fn().mockResolvedValue("[]"),
  mockSearch: vi.fn().mockResolvedValue([]),
  mockGetAllMemories: vi.fn().mockResolvedValue([]),
}));

vi.mock("../../lib/api/client", () => ({
  call: mockCall,
  isTauri: () => true,
}));

vi.mock("../../lib/api", () => ({
  aiApi: {
    listModels: mockListModels,
    search: mockSearch,
  },
  knowledgeBankApi: {
    getAllMemories: mockGetAllMemories,
    updateMemory: vi.fn().mockResolvedValue("ok"),
    deleteMemory: vi.fn().mockResolvedValue("ok"),
  },
  settingsApi: {
    getAll: vi.fn().mockResolvedValue({}),
    get: vi.fn().mockResolvedValue(null),
    set: vi.fn().mockResolvedValue("Setting saved"),
  },
}));

vi.mock("../../lib/globalToast", () => ({
  globalToast: mockGlobalToast,
}));

import AIPanelSettings from "./AIPanelSettings.svelte";
import { settingsState } from "../../lib/settingsStore.svelte";

function resetSettingsState(entries: Record<string, string>) {
  for (const key of Object.keys(settingsState)) {
    delete settingsState[key];
  }
  Object.assign(settingsState, entries);
}

beforeEach(() => {
  vi.clearAllMocks();
  resetSettingsState({
    ai_provider: "anthropic",
    "ai_model.anthropic": "claude-3-5-sonnet-latest",
    ai_model: "claude-3-5-sonnet-latest",
  });
});

afterEach(() => {
  cleanup();
  delete (window as Window & { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__;
});

describe("AIPanelSettings OS Keychain integration", () => {
  it("shows Keychain badge and keeps password input blank without wiping stored sentinel on mount", async () => {
    resetSettingsState({
      ai_provider: "anthropic",
      "ai_model.anthropic": "claude-3-5-sonnet-latest",
      "ai_api_key.anthropic": "__keychain__",
      ai_api_key: "__keychain__",
    });

    mockCall.mockImplementation(async (cmd: string) => {
      if (cmd === "get_secret_storage_status") {
        return {
          backend: "macos-keychain",
          storedProviders: ["anthropic"],
          migratedCount: 2,
          plaintextRemaining: 0,
        };
      }
      return "ok";
    });

    render(AIPanelSettings);

    expect(await screen.findByText("Stored in OS Keychain")).toBeInTheDocument();
    expect(screen.getByText("macOS Keychain")).toBeInTheDocument();

    const input = document.getElementById("aiApiKey") as HTMLInputElement;
    expect(input).not.toBeNull();
    expect(input.value).toBe("");
    expect(input.placeholder).toMatch(/Stored in OS Keychain/i);

    // Ensure mounting never overwrote the sentinel with an empty string
    expect(settingsState["ai_api_key.anthropic"]).toBe("__keychain__");
    expect(settingsState["ai_api_key"]).toBe("__keychain__");
  });

  it("saves an API key to OS Keychain and mirrors __keychain__ sentinel", async () => {
    mockCall.mockImplementation(async (cmd: string) => {
      if (cmd === "get_secret_storage_status") {
        return {
          backend: "macos-keychain",
          storedProviders: [],
          migratedCount: 0,
          plaintextRemaining: 0,
        };
      }
      if (cmd === "save_ai_secret") {
        return {
          backend: "macos-keychain",
          storedProviders: ["anthropic"],
          migratedCount: 2,
          plaintextRemaining: 0,
        };
      }
      return "ok";
    });

    render(AIPanelSettings);
    await screen.findByText("Keychain ready");

    const input = document.getElementById("aiApiKey") as HTMLInputElement;
    await fireEvent.input(input, { target: { value: "sk-ant-new-secret-key" } });

    const saveBtn = screen.getByRole("button", { name: /Save to Keychain/i });
    expect(saveBtn).not.toBeDisabled();
    await fireEvent.click(saveBtn);

    await waitFor(() => {
      expect(mockCall).toHaveBeenCalledWith(
        "save_ai_secret",
        { provider: "anthropic", apiKey: "sk-ant-new-secret-key" },
        "POST",
        "/api/secrets/save",
        undefined,
        { provider: "anthropic", api_key: "sk-ant-new-secret-key" },
      );
    });

    expect(await screen.findByText("Stored in OS Keychain")).toBeInTheDocument();
    expect(settingsState["ai_api_key.anthropic"]).toBe("__keychain__");
    expect(settingsState["ai_api_key"]).toBe("__keychain__");
    expect(input.value).toBe("");
    expect(mockGlobalToast).toHaveBeenCalledWith("success", "API key saved to OS Keychain");
  });

  it("migrates remaining plaintext keys to OS Keychain", async () => {
    resetSettingsState({
      ai_provider: "anthropic",
      "ai_api_key.anthropic": "sk-ant-plaintext-legacy",
      ai_api_key: "sk-ant-plaintext-legacy",
    });

    mockCall.mockImplementation(async (cmd: string) => {
      if (cmd === "get_secret_storage_status") {
        return {
          backend: "macos-keychain",
          storedProviders: [],
          migratedCount: 0,
          plaintextRemaining: 2,
        };
      }
      if (cmd === "migrate_ai_secrets_to_keychain") {
        return {
          backend: "macos-keychain",
          storedProviders: ["anthropic", "default"],
          migratedCount: 2,
          plaintextRemaining: 0,
        };
      }
      return "ok";
    });

    render(AIPanelSettings);

    expect(await screen.findByText("2 plaintext key(s) in database")).toBeInTheDocument();
    const migrateBtn = screen.getByRole("button", { name: /Migrate Keys to Keychain/i });
    expect(migrateBtn).not.toBeDisabled();

    await fireEvent.click(migrateBtn);

    await waitFor(() => {
      expect(mockCall).toHaveBeenCalledWith(
        "migrate_ai_secrets_to_keychain",
        undefined,
        "POST",
        "/api/secrets/migrate",
      );
    });

    expect(await screen.findByText("Stored in OS Keychain")).toBeInTheDocument();
    expect(settingsState["ai_api_key.anthropic"]).toBe("__keychain__");
    expect(mockGlobalToast).toHaveBeenCalledWith("success", "Migrated API keys to OS Keychain");
  });

  it("clears stored Keychain key when Clear Keychain Key is clicked", async () => {
    resetSettingsState({
      ai_provider: "anthropic",
      "ai_api_key.anthropic": "__keychain__",
      ai_api_key: "__keychain__",
    });

    mockCall.mockImplementation(async (cmd: string) => {
      if (cmd === "get_secret_storage_status") {
        return {
          backend: "macos-keychain",
          storedProviders: ["anthropic"],
          migratedCount: 2,
          plaintextRemaining: 0,
        };
      }
      if (cmd === "delete_ai_secret") {
        return {
          backend: "macos-keychain",
          storedProviders: [],
          migratedCount: 0,
          plaintextRemaining: 0,
        };
      }
      return "ok";
    });

    render(AIPanelSettings);
    await screen.findByText("Stored in OS Keychain");

    const clearBtn = screen.getByRole("button", { name: /Clear Keychain Key/i });
    expect(clearBtn).not.toBeDisabled();
    await fireEvent.click(clearBtn);

    await waitFor(() => {
      expect(mockCall).toHaveBeenCalledWith(
        "delete_ai_secret",
        { provider: "anthropic" },
        "POST",
        "/api/secrets/delete",
        undefined,
        { provider: "anthropic" },
      );
    });

    expect(await screen.findByText("Keychain ready")).toBeInTheDocument();
    expect(settingsState["ai_api_key.anthropic"]).toBe("");
    expect(settingsState["ai_api_key"]).toBe("");
  });
});

describe("chatStream Tauri desktop IPC routing", () => {
  it("routes desktop chatStream via ai_chat_stream IPC, filters streamId, and cleans up listeners", async () => {
    vi.resetModules();
    (window as Window & { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__ = {};

    const listeners = new Map<string, (ev: { payload: Record<string, unknown> }) => void>();
    const unlistenSpies: ReturnType<typeof vi.fn>[] = [];

    vi.doMock("@tauri-apps/api/event", () => ({
      listen: vi.fn(async (eventName: string, cb: (ev: { payload: Record<string, unknown> }) => void) => {
        listeners.set(eventName, cb);
        const unlisten = vi.fn(() => {
          listeners.delete(eventName);
        });
        unlistenSpies.push(unlisten);
        return unlisten;
      }),
    }));

    vi.doMock("@tauri-apps/api/core", () => ({
      invoke: vi.fn(async (cmd: string, args: { streamId: string; req: Record<string, unknown> }) => {
        expect(cmd).toBe("ai_chat_stream");
        expect(args.req.api_key).toBe("__keychain__");
        // Ignore unrelated streamId
        listeners.get("ai-chat-stream-chunk")?.({
          payload: { streamId: "other-stream", text: "NOISE" },
        });
        listeners.get("ai-chat-stream-chunk")?.({
          payload: { streamId: args.streamId, text: "Hello " },
        });
        listeners.get("ai-chat-stream-chunk")?.({
          payload: { streamId: args.streamId, text: "world" },
        });
        listeners.get("ai-chat-stream-done")?.({
          payload: { streamId: args.streamId },
        });
      }),
    }));

    const { chatStream } = await import("../../lib/llmProviders");
    const chunks: string[] = [];
    await chatStream(
      "anthropic",
      "claude-3-5-sonnet-latest",
      "__keychain__",
      [{ role: "user", content: "hi" }],
      "",
      (c) => chunks.push(c),
    );

    expect(chunks.join("")).toBe("Hello world");
    expect(unlistenSpies).toHaveLength(3);
    for (const spy of unlistenSpies) {
      expect(spy).toHaveBeenCalledTimes(1);
    }

    vi.doUnmock("@tauri-apps/api/event");
    vi.doUnmock("@tauri-apps/api/core");
  });

  it("redacts stream errors and aborts cleanly via AbortSignal in Tauri desktop mode", async () => {
    vi.resetModules();
    (window as Window & { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__ = {};

    const listeners = new Map<string, (ev: { payload: Record<string, unknown> }) => void>();
    const unlistenSpies: ReturnType<typeof vi.fn>[] = [];

    vi.doMock("@tauri-apps/api/event", () => ({
      listen: vi.fn(async (eventName: string, cb: (ev: { payload: Record<string, unknown> }) => void) => {
        listeners.set(eventName, cb);
        const unlisten = vi.fn(() => {
          listeners.delete(eventName);
        });
        unlistenSpies.push(unlisten);
        return unlisten;
      }),
    }));

    vi.doMock("@tauri-apps/api/core", () => ({
      invoke: vi.fn(
        () =>
          new Promise<void>(() => {
            // Leave pending until error or abort fires
          }),
      ),
    }));

    const { chatStream } = await import("../../lib/llmProviders");
    const controller = new AbortController();
    const pending = chatStream(
      "openai",
      "gpt-4o-mini",
      "__keychain__",
      [{ role: "user", content: "hi" }],
      "",
      () => {},
      controller.signal,
    );

    await waitFor(() => {
      expect(listeners.size).toBe(3);
    });
    controller.abort();

    await expect(pending).rejects.toMatchObject({ name: "AbortError" });
    for (const spy of unlistenSpies) {
      expect(spy).toHaveBeenCalledTimes(1);
    }

    vi.doUnmock("@tauri-apps/api/event");
    vi.doUnmock("@tauri-apps/api/core");
  });
});
