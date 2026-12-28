import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import {
  SLASH_COMMANDS,
  isAgUiFastPathCandidate,
  isSlashCommand,
  parseAgUiSseChunk,
  parseApprovalPayload,
  parseLegacyApprovalToPayload,
  resumeAgUiInterrupt,
  truncateMessagesAtomic,
  type AgUiEvent,
} from "./aiAgui";

const mockInvoke = vi.fn();
let tauriMode = false;

vi.mock("./client", () => ({
  isTauri: () => tauriMode,
  getInvoke: async () => mockInvoke,
  getApiToken: async () => "test-token",
  resolveApiBase: async () => "http://127.0.0.1:11420",
}));

describe("aiAgui client", () => {
  beforeEach(() => {
    tauriMode = false;
    mockInvoke.mockReset();
  });

  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("exposes all required deterministic slash commands", () => {
    const names = SLASH_COMMANDS.map((c) => c.command);
    expect(names).toEqual([
      "/mode",
      "/ps",
      "/instances",
      "/diagnose",
      "/logs",
      "/status",
      "/clear",
    ]);
    expect(SLASH_COMMANDS.every((c) => c.deterministic)).toBe(true);
  });

  it("detects slash commands and short single-line prompts for System-1 routing", () => {
    expect(isAgUiFastPathCandidate("/ps")).toBe(true);
    expect(isAgUiFastPathCandidate("/mode status")).toBe(true);
    expect(isAgUiFastPathCandidate("/logs searxng")).toBe(true);
    expect(isAgUiFastPathCandidate("/health")).toBe(true);
    expect(isAgUiFastPathCandidate("list running containers")).toBe(true);
    expect(isAgUiFastPathCandidate("switch to minimum mode")).toBe(true);
    // Vietnamese and natural phrasing now go through System-1 Stage 2 first
    expect(isAgUiFastPathCandidate("liệt kê các container đang chạy")).toBe(true);
    expect(isAgUiFastPathCandidate("Check Ollama status")).toBe(true);
    expect(isAgUiFastPathCandidate("Why is my nginx container failing?")).toBe(true);

    // Unknown slash commands, multiline pastes, >200 chars, and diagnostic logs bypass S1
    expect(isAgUiFastPathCandidate("/unknown-cmd")).toBe(false);
    expect(isAgUiFastPathCandidate("line 1\nline 2")).toBe(false);
    expect(isAgUiFastPathCandidate("a".repeat(201))).toBe(false);
    expect(isAgUiFastPathCandidate("[UNTRUSTED_DIAGNOSTIC_LOG] boom")).toBe(false);

    expect(isSlashCommand("/ps")).toBe(true);
    expect(isSlashCommand("list running containers")).toBe(false);
  });

  it("parses complete SSE frames and preserves trailing incomplete chunks", () => {
    const received: AgUiEvent[] = [];
    const chunk1 =
      'data: {"type":"RUN_STARTED","threadId":"t1","runId":"r1"}\n\n' +
      ': keepalive\n\n' +
      'data: {"type":"TEXT_MESSAGE_CONTENT","messageId":"m1","delta":"Hel';

    const rem1 = parseAgUiSseChunk(chunk1, (ev) => received.push(ev));
    expect(received).toHaveLength(1);
    expect(received[0]).toMatchObject({ type: "RUN_STARTED", threadId: "t1", runId: "r1" });
    expect(rem1).toContain("TEXT_MESSAGE_CONTENT");

    const chunk2 = `${rem1}lo"}\n\ndata: {"type":"RUN_FINISHED","outcome":{"type":"success"}}\n\n`;
    const rem2 = parseAgUiSseChunk(chunk2, (ev) => received.push(ev));
    expect(rem2).toBe("");
    expect(received).toHaveLength(3);
    expect(received[1]).toMatchObject({ type: "TEXT_MESSAGE_CONTENT", delta: "Hello" });
    expect(received[2]).toMatchObject({ type: "RUN_FINISHED", outcome: { type: "success" } });
  });

  it("resumes interrupts via Tauri IPC and Web HTTP Bearer auth", async () => {
    tauriMode = true;
    mockInvoke.mockResolvedValueOnce({ status: "dry_run", dryRunOutput: "Would stop redis" });
    const ipcOut = await resumeAgUiInterrupt("run-1", "int-1", "dry_run");
    expect(mockInvoke).toHaveBeenCalledWith("ai_agent_resume", {
      runId: "run-1",
      interruptId: "int-1",
      decision: "dry_run",
    });
    expect(ipcOut.dryRunOutput).toBe("Would stop redis");

    tauriMode = false;
    const fetchMock = vi.fn().mockResolvedValueOnce({
      ok: true,
      json: async () => ({ status: "approved" }),
    });
    vi.stubGlobal("fetch", fetchMock);
    const httpOut = await resumeAgUiInterrupt("run-2", "int-2", "approve");
    expect(fetchMock).toHaveBeenCalledWith(
      "http://127.0.0.1:11420/api/ai/agui/resume",
      expect.objectContaining({
        method: "POST",
        headers: expect.objectContaining({ Authorization: "Bearer test-token" }),
        body: JSON.stringify({ runId: "run-2", interruptId: "int-2", decision: "approve" }),
      }),
    );
    expect(httpOut.status).toBe("approved");
  });

  it("calls atomic truncate endpoint cleanly", async () => {
    tauriMode = false;
    const fetchMock = vi.fn().mockResolvedValueOnce({
      ok: true,
      json: async () => ({ deleted: 3 }),
    });
    vi.stubGlobal("fetch", fetchMock);

    const deleted = await truncateMessagesAtomic("default", "msg-4");
    expect(deleted).toBe(3);
  });

  it("parses structured AG-UI and legacy approval payloads", () => {
    const parsed = parseApprovalPayload({
      title: "Switch to Minimum Mode",
      summary: "Stop 2 background containers.",
      safety: "REVERSIBLE",
      operation: "switchContainerMode",
      diffLines: ["- Stop: redis, worker", "+ Keep: searxng"],
      dryRunSupported: true,
    });
    expect(parsed?.title).toBe("Switch to Minimum Mode");
    expect(parsed?.diffLines).toHaveLength(2);
    expect(parsed?.dryRunSupported).toBe(true);

    const legacy = parseLegacyApprovalToPayload(
      "id-1",
      '[EVENT_APPROVE: prune-images | {"all":true}]',
    );
    expect(legacy.safety).toBe("IRREVERSIBLE");
    expect(legacy.operation).toBe("prune-images");
    expect(legacy.diffLines).toEqual(["~ all: true"]);
  });
});
