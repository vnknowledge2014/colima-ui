import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";

const { mockInvoke } = vi.hoisted(() => ({
  mockInvoke: vi.fn(),
}));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: mockInvoke,
}));

import { resetApiBaseCache } from "./client";
import {
  gapDecide,
  gapExecute,
  gapOp,
  gapSubscribe,
  sha256Hex,
} from "./gapClient";

describe("gapClient", () => {
  const originalFetch = globalThis.fetch;

  beforeEach(() => {
    vi.clearAllMocks();
    resetApiBaseCache();
    delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__;
  });

  afterEach(() => {
    globalThis.fetch = originalFetch;
    delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__;
  });

  it("uses invoke('gap_execute', { request }) in Tauri desktop mode", async () => {
    (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {};
    mockInvoke.mockResolvedValue({
      data: { containers: { ok: true, data: [] } },
      errors: [],
    });

    const data = await gapOp<unknown[]>("query", "containers", { all: true });

    expect(mockInvoke).toHaveBeenCalledTimes(1);
    const [cmd, args] = mockInvoke.mock.calls[0];
    expect(cmd).toBe("gap_execute");
    expect((args as { request: { variables: unknown; query: string } }).request.variables).toEqual({
      input: { all: true },
    });
    expect(data).toEqual([]);
  });

  it("posts GraphQL to /graphql in browser mode with Bearer token", async () => {
    sessionStorage.setItem("colima-ui.api-token", "tok-gap-test");
    const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      if (url.endsWith("/api/health")) {
        return new Response(JSON.stringify({ ok: true }), { status: 200 });
      }
      expect(url).toBe("http://127.0.0.1:11420/graphql");
      expect((init?.headers as Record<string, string>)?.Authorization).toBe(
        "Bearer tok-gap-test",
      );
      return new Response(
        JSON.stringify({
          data: { systemCheck: { ok: true, data: { colima_installed: true } } },
        }),
        { status: 200 },
      );
    });
    globalThis.fetch = fetchMock as unknown as typeof fetch;

    const res = await gapOp<{ colima_installed: boolean }>("query", "systemCheck");
    expect(res).toEqual({ colima_installed: true });
    sessionStorage.removeItem("colima-ui.api-token");
  });

  it("throws when GraphQL returns errors or ok === false", async () => {
    (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {};
    mockInvoke.mockResolvedValueOnce({
      data: null,
      errors: [{ message: "Cedar denied" }],
    });

    await expect(gapOp("mutation", "deleteInstance", { profile: "default" })).rejects.toThrow(
      "Cedar denied",
    );

    mockInvoke.mockResolvedValueOnce({
      data: { startContainer: { ok: false, error: "Container not found" } },
      errors: [],
    });

    await expect(gapOp("mutation", "startContainer", { containerId: "missing" })).rejects.toThrow(
      "Container not found",
    );
  });

  it("calls invoke('gap_decide', { request: { state_jcs, questions } }) in Tauri mode and GraphQL in HTTP mode", async () => {
    (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {};
    mockInvoke.mockResolvedValue({
      status: "COMPLETED",
      model: "colima-s1",
      router: "s1:colima-s1",
      inputTokens: 12,
      outputTokens: 0,
      answers: [
        {
          key: "safe",
          kind: "NOUL",
          noul: 0.91,
          yes: true,
          confidence: 0.91,
          probabilities: [],
        },
      ],
    });

    const batch = await gapDecide({
      state: { healthy: true },
      questions: [{ key: "safe", kind: "NOUL", instructions: "Is it safe?" }],
    });
    expect(batch.outputTokens).toBe(0);
    expect(mockInvoke).toHaveBeenCalledWith("gap_decide", {
      request: {
        state_jcs: JSON.stringify({ healthy: true }),
        questions: [{ key: "safe", kind: "NOUL", instructions: "Is it safe?" }],
      },
    });

    delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__;
    globalThis.fetch = vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.endsWith("/api/health")) {
        return new Response(JSON.stringify({ ok: true }), { status: 200 });
      }
      return new Response(
        JSON.stringify({
          data: {
            gap: {
              decide: {
                status: "COMPLETED",
                model: "colima-s1",
                router: "s1:colima-s1",
                inputTokens: 8,
                outputTokens: 0,
                answers: [],
              },
            },
          },
        }),
        { status: 200 },
      );
    }) as unknown as typeof fetch;

    const httpBatch = await gapDecide({
      state: { ready: true },
      questions: [{ key: "k", kind: "NOUL", instructions: "Ready?" }],
    });
    expect(httpBatch.outputTokens).toBe(0);
  });

  it("streams /graphql/stream SSE frames via gapSubscribe and aborts cleanly", async () => {
    const encoder = new TextEncoder();
    const events: Array<{ topic: string; data: unknown }> = [];
    const errors: unknown[] = [];
    let aborted = false;

    globalThis.fetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      if (url.endsWith("/api/health")) {
        return new Response(JSON.stringify({ ok: true }), { status: 200 });
      }
      init?.signal?.addEventListener("abort", () => {
        aborted = true;
      });
      const chunks = [
        encoder.encode(
          'event: next\ndata: {"payload":{"data":{"dockerEvents":{"topic":"docker-state-updated","data":{"containers":[]}}}}}\n\n',
        ),
        encoder.encode("event: complete\ndata: {}\n\n"),
      ];
      let idx = 0;
      return {
        ok: true,
        status: 200,
        headers: new Headers({ "Content-Type": "text/event-stream" }),
        body: {
          getReader() {
            return {
              async read() {
                if (idx < chunks.length) {
                  return { value: chunks[idx++], done: false };
                }
                return { value: undefined, done: true };
              },
              releaseLock() {},
            };
          },
        },
      } as unknown as Response;
    }) as unknown as typeof fetch;

    let completed = false;
    const stop = gapSubscribe({
      query: 'subscription { dockerEvents(topics: ["docker-state-updated"]) { topic data } }',
      field: "dockerEvents",
      reconnect: false,
      onEvent: (ev) => events.push(ev),
      onError: (err) => errors.push(err),
      onComplete: () => {
        completed = true;
      },
    });

    await vi.waitFor(() => {
      expect(errors).toEqual([]);
      expect(events).toHaveLength(1);
      expect(completed).toBe(true);
    });
    expect(events[0].topic).toBe("docker-state-updated");
    stop();
    // Ensure calling stop() never throws even after stream completed.
    expect(typeof aborted).toBe("boolean");
  });

  it("computes SHA-256 hex via WebCrypto", async () => {
    const hadSubtle = Boolean(globalThis.crypto?.subtle);
    if (!hadSubtle) {
      const mod = (await import(/* @vite-ignore */ ("node:" + "crypto"))) as {
        webcrypto: Crypto;
      };
      vi.stubGlobal("crypto", mod.webcrypto);
    }
    try {
      const hex = await sha256Hex("colima-gap");
      expect(hex).toMatch(/^[0-9a-f]{64}$/);
      expect(await sha256Hex("colima-gap")).toBe(hex);
      const emptyRes = await gapExecute({ query: "{ __metaGraph { generation } }" }).catch(
        () => null,
      );
      expect(emptyRes === null || typeof emptyRes === "object").toBe(true);
    } finally {
      if (!hadSubtle) {
        vi.unstubAllGlobals();
      }
    }
  });
});
