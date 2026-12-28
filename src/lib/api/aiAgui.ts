import { getApiToken, getInvoke, isTauri, resolveApiBase } from "./client";
import type { ChatMessage } from "./ai";
import { newId } from "../ids";

// ===== AG-UI v1.0 Types (matching `gap_agui::AgUiEvent` & `commands/ai_agui.rs`) =====

export type AgUiMode = "ask" | "act";

export type AgUiMentionKind = "container" | "instance" | "page";

export interface AgUiMention {
  kind: AgUiMentionKind;
  id: string;
  label: string;
}

export type AgUiSafetyLevel = "SAFE" | "REVERSIBLE" | "IRREVERSIBLE";

export interface AgUiInterruptApprovalPayload {
  title: string;
  summary: string;
  safety: AgUiSafetyLevel;
  operation: string;
  args?: Record<string, unknown>;
  diffLines: string[];
  dryRunSupported: boolean;
  dryRunOutput?: string;
}

export interface AgUiInterrupt {
  id: string;
  reason: string;
  payload: AgUiInterruptApprovalPayload | Record<string, unknown> | null;
}

export type AgUiRunOutcome =
  | { type: "success" }
  | { type: "interrupt"; interrupts: AgUiInterrupt[] };

export type AgUiEventType =
  | "RUN_STARTED"
  | "RUN_FINISHED"
  | "RUN_ERROR"
  | "STEP_STARTED"
  | "STEP_FINISHED"
  | "TEXT_MESSAGE_START"
  | "TEXT_MESSAGE_CONTENT"
  | "TEXT_MESSAGE_END"
  | "TOOL_CALL_START"
  | "TOOL_CALL_ARGS"
  | "TOOL_CALL_END"
  | "TOOL_CALL_RESULT"
  | "STATE_SNAPSHOT"
  | "STATE_DELTA"
  | "ACTIVITY_SNAPSHOT"
  | "RAW"
  | "CUSTOM";

export interface AgUiEvent {
  type: AgUiEventType;
  timestamp?: number;
  metadata?: Record<string, unknown>;
  subagentRunId?: string;
  rawEvent?: unknown;
  threadId?: string;
  runId?: string;
  parentRunId?: string;
  stepName?: string;
  messageId?: string;
  role?: string;
  delta?: string;
  toolCallId?: string;
  toolCallName?: string;
  content?: string;
  snapshot?: unknown;
  deltaOps?: Record<string, unknown>[];
  result?: unknown;
  outcome?: AgUiRunOutcome;
  message?: string;
  code?: string;
  name?: string;
  value?: unknown;
}

export interface AgUiRunRequest {
  threadId: string;
  runId?: string;
  prompt: string;
  mode?: AgUiMode;
  provider?: string;
  model?: string;
  apiKey?: string;
  endpoint?: string;
  mentions?: AgUiMention[];
  contextSnapshot?: string;
  history?: ChatMessage[];
  deferLlmToClient?: boolean;
}

export interface AgUiEscalationPayload {
  reason?: string;
  s1Model?: string | null;
  s1Choice?: string | null;
  s1Confidence?: number | null;
  s1Margin?: number | null;
  tier?: "fast" | "strong";
  recommendedModel?: string | null;
  preRoutedOpsBlock?: string;
  preRoutedOps?: string[];
  injectionSuspected?: boolean;
}

export interface AgUiRunMeta {
  source: "slash" | "s1-fast" | "llm";
  latencyMs: number;
  outputTokens?: number;
  s1Model?: string;
  tier?: "s1" | "fast" | "strong";
  offloadCount?: number;
}

export type AgUiDecision = "approve" | "deny" | "dry_run";

export interface AiScheduleRow {
  id: string;
  kind: string;
  spec: string;
  prompt: string;
  conversationId: string;
  enabled: boolean | number;
  createdAt: number;
}

// ===== Slash Command Catalog =====

export interface SlashCommandSpec {
  command: string;
  usage: string;
  description: string;
  descriptionKey: string;
  category: "mode" | "inspect" | "diagnose" | "session";
  deterministic: boolean;
  requiresArg?: boolean;
}

export const SLASH_COMMANDS: readonly SlashCommandSpec[] = [
  {
    command: "/mode",
    usage: "/mode [min|normal|max|status]",
    description: "Inspect or switch container resource mode",
    descriptionKey: "ai.slash_mode_desc",
    category: "mode",
    deterministic: true,
  },
  {
    command: "/ps",
    usage: "/ps",
    description: "List running and stopped containers",
    descriptionKey: "ai.slash_ps_desc",
    category: "inspect",
    deterministic: true,
  },
  {
    command: "/instances",
    usage: "/instances",
    description: "List Colima VM profiles and status",
    descriptionKey: "ai.slash_instances_desc",
    category: "inspect",
    deterministic: true,
  },
  {
    command: "/diagnose",
    usage: "/diagnose",
    description: "Run Docker and stopped-container health checks",
    descriptionKey: "ai.slash_diagnose_desc",
    category: "diagnose",
    deterministic: true,
  },
  {
    command: "/logs",
    usage: "/logs <container>",
    description: "Show the last 40 log lines of a container",
    descriptionKey: "ai.slash_logs_desc",
    category: "inspect",
    deterministic: true,
    requiresArg: true,
  },
  {
    command: "/status",
    usage: "/status",
    description: "Show GAP gateway and runtime supervisor health",
    descriptionKey: "ai.slash_status_desc",
    category: "inspect",
    deterministic: true,
  },
  {
    command: "/clear",
    usage: "/clear",
    description: "Clear the current conversation thread",
    descriptionKey: "ai.slash_clear_desc",
    category: "session",
    deterministic: true,
  },
] as const;

const SLASH_COMMAND_SET = new Set<string>([
  ...SLASH_COMMANDS.map((c) => c.command),
  "/health",
]);

/**
 * Returns true when `prompt` is a `/` slash command or a short single-turn prompt
 * (<= 200 chars, no multiline paste) eligible for Rust AG-UI Stage 1/2 routing
 * (with seamless `escalate_to_llm` handoff back to `runAgent` when needed).
 */
export function isAgUiFastPathCandidate(prompt: string): boolean {
  const trimmed = (prompt || "").trim();
  if (!trimmed) return false;
  if (trimmed.startsWith("/")) {
    const cmd = trimmed.split(/\s+/, 1)[0].toLowerCase();
    return SLASH_COMMAND_SET.has(cmd);
  }
  if (trimmed.length > 200 || trimmed.includes("\n")) return false;
  if (trimmed.includes("[UNTRUSTED_DIAGNOSTIC_LOG]")) return false;
  return true;
}

export function isSlashCommand(prompt: string): boolean {
  const trimmed = (prompt || "").trim();
  if (!trimmed.startsWith("/")) return false;
  const cmd = trimmed.split(/\s+/, 1)[0].toLowerCase();
  return SLASH_COMMAND_SET.has(cmd);
}

// ===== SSE Frame Parser =====

/**
 * Parses complete SSE frames from `buffer`, invoking `onEvent` for each valid
 * `AgUiEvent` JSON payload, and returns the trailing incomplete fragment.
 */
export function parseAgUiSseChunk(
  buffer: string,
  onEvent: (event: AgUiEvent) => void,
): string {
  const normalized = buffer.replace(/\r\n/g, "\n");
  const frames = normalized.split("\n\n");
  const remainder = frames.pop() ?? "";

  for (const frame of frames) {
    if (!frame.trim()) continue;
    const dataLines: string[] = [];
    for (const line of frame.split("\n")) {
      if (!line || line.startsWith(":")) continue;
      if (line.startsWith("data:")) {
        dataLines.push(line.slice(5).trimStart());
      }
    }
    if (dataLines.length === 0) continue;
    const raw = dataLines.join("\n").trim();
    if (!raw || raw === "[DONE]") continue;
    try {
      const parsed = JSON.parse(raw) as AgUiEvent;
      if (parsed && typeof parsed.type === "string") {
        onEvent(parsed);
      }
    } catch {
      // Ignore malformed SSE frame fragments to keep stream resilient.
    }
  }

  return remainder;
}

// ===== Approval Payload Helpers =====

function normalizeSafety(value: unknown): AgUiSafetyLevel {
  const upper = typeof value === "string" ? value.trim().toUpperCase() : "";
  if (upper === "SAFE") return "SAFE";
  if (upper === "IRREVERSIBLE" || upper === "DANGEROUS") return "IRREVERSIBLE";
  return "REVERSIBLE";
}

export function parseApprovalPayload(raw: unknown): AgUiInterruptApprovalPayload | null {
  if (!raw || typeof raw !== "object") return null;
  const obj = raw as Record<string, unknown>;
  const title = typeof obj.title === "string" && obj.title.trim()
    ? obj.title.trim()
    : typeof obj.operation === "string" && obj.operation.trim()
      ? obj.operation.trim()
      : "";
  if (!title) return null;

  const diffLines = Array.isArray(obj.diffLines)
    ? obj.diffLines.filter((line): line is string => typeof line === "string")
    : [];

  return {
    title,
    summary: typeof obj.summary === "string" ? obj.summary : "",
    safety: normalizeSafety(obj.safety),
    operation: typeof obj.operation === "string" ? obj.operation : title,
    args: obj.args && typeof obj.args === "object" && !Array.isArray(obj.args)
      ? (obj.args as Record<string, unknown>)
      : undefined,
    diffLines,
    dryRunSupported: Boolean(obj.dryRunSupported),
    dryRunOutput: typeof obj.dryRunOutput === "string" ? obj.dryRunOutput : undefined,
  };
}

export function parseLegacyApprovalToPayload(
  _id: string,
  command: string,
): AgUiInterruptApprovalPayload {
  const trimmed = (command || "").trim();
  const eventMatch = trimmed.match(/^\[EVENT_APPROVE:\s*([^|\]]+)(?:\|\s*([\s\S]*))?\]$/i);
  if (eventMatch) {
    const operation = eventMatch[1].trim();
    const rawArgs = (eventMatch[2] || "").trim();
    let args: Record<string, unknown> | undefined;
    const diffLines: string[] = [];
    if (rawArgs) {
      try {
        const parsed = JSON.parse(rawArgs) as unknown;
        if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
          args = parsed as Record<string, unknown>;
          for (const [k, v] of Object.entries(args)) {
            diffLines.push(`~ ${k}: ${typeof v === "string" ? v : JSON.stringify(v)}`);
          }
        }
      } catch {
        diffLines.push(`~ args: ${rawArgs}`);
      }
    }
    const isDestructive = /delete|remove|prune|destroy|kill|reset/i.test(operation);
    return {
      title: operation.replace(/[-:_]+/g, " ").replace(/\b\w/g, (c) => c.toUpperCase()),
      summary: `Confirm executing action "${operation}".`,
      safety: isDestructive ? "IRREVERSIBLE" : "REVERSIBLE",
      operation,
      args,
      diffLines,
      dryRunSupported: false,
    };
  }

  return {
    title: "Command Approval Required",
    summary: "This command modifies your runtime state and requires confirmation before execution.",
    safety: /rm\s+-rf|prune|delete|remove|kill/i.test(trimmed) ? "IRREVERSIBLE" : "REVERSIBLE",
    operation: trimmed || "command",
    args: trimmed ? { command: trimmed } : undefined,
    diffLines: trimmed ? [`~ Run: ${trimmed}`] : [],
    dryRunSupported: false,
  };
}

// ===== Streaming & Transport API =====

async function buildAuthHeaders(): Promise<{ base: string; headers: Record<string, string> }> {
  const [base, token] = await Promise.all([resolveApiBase(), getApiToken()]);
  const headers: Record<string, string> = { "Content-Type": "application/json" };
  if (token) headers["Authorization"] = `Bearer ${token}`;
  return { base, headers };
}

/**
 * Streams an AG-UI v1.0 run via Tauri IPC (`ai_agent_stream` + `ag-ui-event:{runId}`)
 * or Web SSE (`POST /api/ai/agui` with Bearer auth).
 */
export async function streamAgUiRun(
  req: AgUiRunRequest,
  onEvent: (event: AgUiEvent) => void,
  signal?: AbortSignal,
): Promise<string> {
  const runId = req.runId || newId("run");
  const payload: AgUiRunRequest = {
    ...req,
    runId,
    mode: req.mode ?? "ask",
    mentions: req.mentions ?? [],
    history: req.history ?? [],
  };

  if (isTauri()) {
    const invoke = await getInvoke();
    if (!invoke) {
      throw new Error("Tauri IPC unavailable for ai_agent_stream");
    }
    const { listen } = await import("@tauri-apps/api/event");

    return await new Promise<string>((resolve, reject) => {
      let settled = false;
      let unlistenFn: (() => void) | null = null;
      let activeRunId = runId;

      const cleanup = () => {
        if (signal) signal.removeEventListener("abort", onAbort);
        if (unlistenFn) {
          try {
            unlistenFn();
          } catch {
            // Listener already torn down.
          }
          unlistenFn = null;
        }
      };

      const finish = (err?: unknown) => {
        if (settled) return;
        settled = true;
        cleanup();
        if (err !== undefined) reject(err);
        else resolve(activeRunId);
      };

      const onAbort = () => finish();
      if (signal) {
        if (signal.aborted) {
          finish();
          return;
        }
        signal.addEventListener("abort", onAbort, { once: true });
      }

      listen<AgUiEvent>(`ag-ui-event:${runId}`, (tauriEv) => {
        const ev = tauriEv.payload;
        if (!ev || typeof ev.type !== "string") return;
        if (ev.runId) activeRunId = ev.runId;
        onEvent(ev);
        if (ev.type === "RUN_FINISHED" || ev.type === "RUN_ERROR") {
          finish();
        }
      })
        .then(async (unlisten) => {
          unlistenFn = unlisten;
          if (settled) {
            cleanup();
            return;
          }
          try {
            const returned = (await invoke("ai_agent_stream", { req: payload })) as string | undefined;
            if (returned) activeRunId = returned;
          } catch (err) {
            finish(err);
          }
        })
        .catch(finish);
    });
  }

  const { base, headers } = await buildAuthHeaders();
  const res = await fetch(`${base}/api/ai/agui`, {
    method: "POST",
    headers,
    body: JSON.stringify(payload),
    signal,
  });
  if (!res.ok) {
    throw new Error(`HTTP ${res.status} on /api/ai/agui`);
  }
  if (!res.body) {
    throw new Error("No SSE response body on /api/ai/agui");
  }

  const reader = res.body.getReader();
  const decoder = new TextDecoder("utf-8");
  let buffer = "";
  let activeRunId = runId;

  const dispatch = (ev: AgUiEvent) => {
    if (ev.runId) activeRunId = ev.runId;
    onEvent(ev);
  };

  try {
    while (true) {
      const { value, done } = await reader.read();
      if (done) break;
      buffer += decoder.decode(value, { stream: true });
      buffer = parseAgUiSseChunk(buffer, dispatch);
    }
    if (buffer.trim()) {
      parseAgUiSseChunk(`${buffer}\n\n`, dispatch);
    }
  } finally {
    reader.releaseLock();
  }

  return activeRunId;
}

/** Resumes a paused AG-UI human-in-the-loop interrupt. */
export async function resumeAgUiInterrupt(
  runId: string,
  interruptId: string,
  decision: AgUiDecision,
): Promise<Record<string, unknown>> {
  if (isTauri()) {
    const invoke = await getInvoke();
    if (!invoke) {
      throw new Error("Tauri IPC unavailable for ai_agent_resume");
    }
    return (await invoke("ai_agent_resume", {
      runId,
      interruptId,
      decision,
    })) as Record<string, unknown>;
  }

  const { base, headers } = await buildAuthHeaders();
  const res = await fetch(`${base}/api/ai/agui/resume`, {
    method: "POST",
    headers,
    body: JSON.stringify({ runId, interruptId, decision }),
    signal: AbortSignal.timeout(10000),
  });
  if (!res.ok) {
    throw new Error(`HTTP ${res.status} on /api/ai/agui/resume`);
  }
  return (await res.json()) as Record<string, unknown>;
}

/** Atomically truncates chat messages from `messageId` onwards in SQLite. */
export async function truncateMessagesAtomic(
  conversationId: string,
  messageId: string,
): Promise<number> {
  if (isTauri()) {
    const invoke = await getInvoke();
    if (!invoke) {
      throw new Error("Tauri IPC unavailable for ai_truncate_messages_from");
    }
    return (await invoke("ai_truncate_messages_from", {
      conversationId,
      messageId,
    })) as number;
  }

  const { base, headers } = await buildAuthHeaders();
  const res = await fetch(`${base}/api/ai/truncate`, {
    method: "POST",
    headers,
    body: JSON.stringify({ conversationId, messageId }),
    signal: AbortSignal.timeout(2000),
  });
  if (!res.ok) {
    throw new Error(`HTTP ${res.status} on /api/ai/truncate`);
  }
  const data = (await res.json()) as { deleted?: number } | number;
  return typeof data === "number" ? data : (data?.deleted ?? 0);
}

/** Lists durable AI schedules persisted in SQLite. */
export async function listSchedules(): Promise<AiScheduleRow[]> {
  if (isTauri()) {
    const invoke = await getInvoke();
    if (!invoke) {
      throw new Error("Tauri IPC unavailable for ai_list_schedules");
    }
    return ((await invoke("ai_list_schedules")) as AiScheduleRow[]) ?? [];
  }

  const { base, headers } = await buildAuthHeaders();
  const res = await fetch(`${base}/api/ai/schedules`, {
    method: "GET",
    headers,
    signal: AbortSignal.timeout(5000),
  });
  if (!res.ok) {
    throw new Error(`HTTP ${res.status} on /api/ai/schedules`);
  }
  return ((await res.json()) as AiScheduleRow[]) ?? [];
}

/** Creates or updates a durable AI schedule. */
export async function saveSchedule(schedule: AiScheduleRow): Promise<AiScheduleRow> {
  if (isTauri()) {
    const invoke = await getInvoke();
    if (!invoke) {
      throw new Error("Tauri IPC unavailable for ai_save_schedule");
    }
    return (await invoke("ai_save_schedule", { schedule })) as AiScheduleRow;
  }

  const { base, headers } = await buildAuthHeaders();
  const res = await fetch(`${base}/api/ai/schedules`, {
    method: "POST",
    headers,
    body: JSON.stringify(schedule),
    signal: AbortSignal.timeout(5000),
  });
  if (!res.ok) {
    throw new Error(`HTTP ${res.status} on /api/ai/schedules`);
  }
  return (await res.json()) as AiScheduleRow;
}

/** Deletes a durable AI schedule by id. */
export async function deleteSchedule(id: string): Promise<boolean> {
  if (isTauri()) {
    const invoke = await getInvoke();
    if (!invoke) {
      throw new Error("Tauri IPC unavailable for ai_delete_schedule");
    }
    return Boolean(await invoke("ai_delete_schedule", { id }));
  }

  const { base, headers } = await buildAuthHeaders();
  const res = await fetch(`${base}/api/ai/schedules/${encodeURIComponent(id)}`, {
    method: "DELETE",
    headers,
    signal: AbortSignal.timeout(5000),
  });
  if (!res.ok) {
    throw new Error(`HTTP ${res.status} on DELETE /api/ai/schedules/${id}`);
  }
  return true;
}
