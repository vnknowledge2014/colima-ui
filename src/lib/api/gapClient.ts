import { toAppException } from "../errors";
import { getApiToken, getInvoke, isTauri, resolveApiBase } from "./client";

/** Request payload matching `GapExecuteRequest` in `src-tauri/src/gap/mod.rs`. */
export interface GapExecuteRequest {
  query: string;
  variables?: Record<string, unknown>;
  operationName?: string | null;
  includeReceipt?: boolean;
  dryRun?: boolean;
  idempotencyKey?: string | null;
  approvedBy?: string | null;
  approvalId?: string | null;
  extensions?: Record<string, unknown> | null;
}

/** GraphQL error view matching `GapErrorView` in `src-tauri/src/gap/mod.rs`. */
export interface GapErrorView {
  message: string;
  code?: string;
  extensions?: Record<string, unknown>;
}

/** Policy, cost, receipt, and approval extension metadata emitted under `extensions.gap`. */
export interface GapPolicyExtension {
  decision?: string;
  estimatedCost?: number;
  policyVersionHex?: string;
  receipt?: Record<string, unknown>;
  pendingApproval?: { id: string; [key: string]: unknown } | null;
  [key: string]: unknown;
}

/** Response envelope matching `GapExecuteResponse` in `src-tauri/src/gap/mod.rs`. */
export interface GapExecuteResponse {
  data?: unknown;
  errors?: GapErrorView[];
  extensions?: {
    gap?: GapPolicyExtension;
    executionReceipt?: Record<string, unknown>;
    receipt?: Record<string, unknown>;
    [key: string]: unknown;
  };
}

export interface GapOpOptions {
  includeReceipt?: boolean;
  dryRun?: boolean;
  idempotencyKey?: string | null;
  approvedBy?: string | null;
  approvalId?: string | null;
}

export type DecisionQuestionKind = "CHOICE" | "SCORE" | "NOUL";
export type DecisionStatus = "COMPLETED" | "DEGRADED" | "UNAVAILABLE";

export interface DecisionCriterionInput {
  key: string;
  description: string;
}

export interface DecisionQuestionInput {
  key: string;
  kind: DecisionQuestionKind;
  instructions: string;
  criteria?: DecisionCriterionInput[];
}

export interface DecideBatchRequest {
  state_jcs: string;
  questions: DecisionQuestionInput[];
}

export interface DecisionProbabilityView {
  key: string;
  probability: number;
}

export interface DecisionAnswerView {
  key: string;
  kind: DecisionQuestionKind;
  choice?: string | null;
  score?: number | null;
  noul?: number | null;
  yes?: boolean | null;
  confidence: number;
  probabilities: DecisionProbabilityView[];
}

export interface DecisionBatchView {
  status: DecisionStatus;
  model: string;
  router: string;
  inputTokens: number;
  outputTokens: number;
  answers: DecisionAnswerView[];
  warning?: string | null;
}

export interface GapSubscribeEvent {
  topic: string;
  data: unknown;
}

export interface GapSubscribeOptions<T = GapSubscribeEvent> {
  query: string;
  variables?: Record<string, unknown>;
  operationName?: string;
  /** Root subscription field name inside `{ data: { [field]: ... } }`. */
  field: string;
  onEvent: (event: T) => void;
  onOpen?: () => void;
  onError?: (err: unknown) => void;
  onComplete?: () => void;
  /** Exponential backoff reconnect on drop (default `true`). */
  reconnect?: boolean;
}

const INITIAL_RETRY_MS = 2000;
const MAX_RETRY_MS = 30000;

/**
 * Browser-safe SHA-256 hex digest using WebCrypto (`SubtleCrypto`).
 * Never imports `node:crypto` so browser and WKWebView bundles stay clean.
 */
export async function sha256Hex(text: string): Promise<string> {
  const subtle = globalThis.crypto?.subtle;
  if (!subtle) {
    throw new Error("WebCrypto SubtleCrypto is unavailable in this environment");
  }
  const bytes = new TextEncoder().encode(text);
  const digest = await subtle.digest("SHA-256", bytes);
  const view = new Uint8Array(digest);
  let hex = "";
  for (let i = 0; i < view.length; i += 1) {
    hex += view[i].toString(16).padStart(2, "0");
  }
  return hex;
}

function buildHttpExtensions(req: {
  includeReceipt: boolean;
  dryRun: boolean;
  idempotencyKey: string | null;
  approvedBy: string | null;
  approvalId: string | null;
  extensions?: Record<string, unknown> | null;
}): Record<string, unknown> | undefined {
  const gapExt: Record<string, unknown> = {};
  const existingGap = req.extensions?.gap;
  if (existingGap && typeof existingGap === "object" && !Array.isArray(existingGap)) {
    Object.assign(gapExt, existingGap as Record<string, unknown>);
  }
  if (req.includeReceipt) {
    const existingFeatures = Array.isArray(gapExt.features) ? gapExt.features : [];
    if (!existingFeatures.includes("executionReceipt")) {
      gapExt.features = [...existingFeatures, "executionReceipt"];
    }
  }
  if (req.dryRun) gapExt.dryRun = true;
  if (req.idempotencyKey) gapExt.idempotencyKey = req.idempotencyKey;
  if (req.approvedBy) gapExt.approvedBy = req.approvedBy;
  if (req.approvalId) gapExt.approvalId = req.approvalId;

  const merged: Record<string, unknown> = {
    ...(req.extensions ?? {}),
  };
  if (Object.keys(gapExt).length > 0) {
    merged.gap = gapExt;
  }
  return Object.keys(merged).length > 0 ? merged : undefined;
}

/**
 * Execute any GraphQL/GAP-QL query or mutation through the native
 * `GraphProtocol v1.2.6` supergraph gateway.
 *
 * - **Desktop (Tauri):** zero-overhead in-process IPC (`invoke("gap_execute", { request })`).
 * - **Browser / External HTTP:** authenticated `POST /graphql`.
 */
export async function gapExecute(
  request: GapExecuteRequest,
): Promise<GapExecuteResponse> {
  const normalized = {
    query: request.query,
    variables: request.variables ?? {},
    operationName: request.operationName ?? null,
    includeReceipt: request.includeReceipt ?? false,
    dryRun: request.dryRun ?? false,
    idempotencyKey: request.idempotencyKey ?? null,
    approvedBy: request.approvedBy ?? null,
    approvalId: request.approvalId ?? null,
    extensions: request.extensions ?? null,
  };

  if (isTauri()) {
    const invoke = await getInvoke();
    if (invoke) {
      try {
        return (await invoke("gap_execute", {
          request: normalized,
        })) as GapExecuteResponse;
      } catch (err) {
        throw toAppException(err);
      }
    }
  }

  const [base, token] = await Promise.all([resolveApiBase(), getApiToken()]);
  const headers: Record<string, string> = { "Content-Type": "application/json" };
  if (token) {
    headers["Authorization"] = `Bearer ${token}`;
  }

  const extensions = buildHttpExtensions(normalized);
  const body: Record<string, unknown> = {
    query: normalized.query,
    variables: normalized.variables,
  };
  if (normalized.operationName) body.operationName = normalized.operationName;
  if (extensions) body.extensions = extensions;

  const res = await fetch(`${base}/graphql`, {
    method: "POST",
    headers,
    body: JSON.stringify(body),
  });

  if (res.status === 401) {
    throw toAppException(
      token
        ? "Not authorized: the GAP gateway rejected this token."
        : "Not authorized: no API token. Open browser mode through the desktop app so it can hand the token over.",
    );
  }

  const raw =
    typeof res.text === "function"
      ? await res.text()
      : JSON.stringify(await res.json());

  let parsed: GapExecuteResponse | null = null;
  if (raw) {
    try {
      parsed = JSON.parse(raw) as GapExecuteResponse;
    } catch {
      parsed = null;
    }
  }

  if (!parsed || typeof parsed !== "object") {
    throw toAppException(
      `HTTP ${res.status} on /graphql${raw ? `: ${raw.slice(0, 200)}` : ""}`,
    );
  }

  if (!res.ok && (!parsed.errors || parsed.errors.length === 0)) {
    throw toAppException(
      `HTTP ${res.status} on /graphql${raw ? `: ${raw.slice(0, 200)}` : ""}`,
    );
  }

  return parsed;
}

/**
 * Execute a typed branch query or mutation (`{ ok data }`) through GAP and
 * unwrap the domain `data` value or throw a structured `AppErrorException`.
 */
export async function gapOp<T = unknown>(
  kind: "query" | "mutation",
  opName: string,
  input?: Record<string, unknown>,
  opts?: GapOpOptions,
): Promise<T> {
  const doc = `${kind} Colima${opName}($input: JSON) {\n  ${opName}(input: $input) {\n    ok\n    data\n  }\n}`;
  const resp = await gapExecute({
    query: doc,
    operationName: `Colima${opName}`,
    variables: { input: input ?? {} },
    includeReceipt: opts?.includeReceipt,
    dryRun: opts?.dryRun,
    idempotencyKey: opts?.idempotencyKey ?? null,
    approvedBy: opts?.approvedBy ?? null,
    approvalId: opts?.approvalId ?? null,
  });

  if (resp.errors && resp.errors.length > 0) {
    const first = resp.errors[0];
    throw toAppException(first?.message ?? `GAP error in ${opName}`);
  }

  const root = resp.data as Record<string, unknown> | undefined;
  const payload = root?.[opName] as
    | { ok?: boolean; data?: T; error?: unknown }
    | undefined;

  if (!payload || typeof payload !== "object") {
    throw toAppException(`Missing GraphQL payload for operation \`${opName}\``);
  }
  if (payload.ok === false) {
    throw toAppException(payload.error ?? `GAP operation \`${opName}\` failed`);
  }

  return payload.data as T;
}

/**
 * Invoke non-generative System-1 decision evaluation (`Query.gap.decide`, `0` output tokens).
 */
export async function gapDecide(input: {
  state: unknown;
  questions: DecisionQuestionInput[];
}): Promise<DecisionBatchView> {
  if (isTauri()) {
    const invoke = await getInvoke();
    if (invoke) {
      try {
        const stateJcs =
          typeof input.state === "string"
            ? input.state
            : JSON.stringify(input.state ?? {});
        return (await invoke("gap_decide", {
          request: {
            state_jcs: stateJcs,
            questions: input.questions,
          },
        })) as DecisionBatchView;
      } catch (err) {
        throw toAppException(err);
      }
    }
  }

  const resp = await gapExecute({
    query: `query GapDecide($input: DecideInput!) {
  gap {
    decide(input: $input) {
      status
      model
      router
      inputTokens
      outputTokens
      warning
      answers {
        key
        kind
        choice
        score
        noul
        yes
        confidence
        probabilities {
          key
          probability
        }
      }
    }
  }
}`,
    operationName: "GapDecide",
    variables: {
      input: {
        state: input.state ?? {},
        questions: input.questions,
      },
    },
  });

  if (resp.errors && resp.errors.length > 0) {
    throw toAppException(resp.errors[0]?.message ?? "System-1 decision error");
  }

  const decide = (resp.data as { gap?: { decide?: DecisionBatchView } } | undefined)
    ?.gap?.decide;
  if (!decide) {
    throw toAppException("Missing `gap.decide` response payload");
  }
  return decide;
}

/**
 * Subscribe to a GraphQL Subscription over `POST /graphql/stream` (`graphql-sse`)
 * using `fetch` + `ReadableStream` + `AbortController` (works in both Tauri WKWebView
 * and browser mode with `Authorization: Bearer` headers and zero token leakage in URLs).
 */
export function gapSubscribe<T = GapSubscribeEvent>(
  opts: GapSubscribeOptions<T>,
): () => void {
  let cancelled = false;
  let retryDelay = INITIAL_RETRY_MS;
  let retryTimer: ReturnType<typeof setTimeout> | null = null;
  let activeController: AbortController | null = null;
  const shouldReconnect = opts.reconnect !== false;

  const scheduleReconnect = () => {
    if (cancelled || !shouldReconnect) return;
    if (retryTimer) clearTimeout(retryTimer);
    retryTimer = setTimeout(() => {
      retryTimer = null;
      void connect();
    }, retryDelay);
    retryDelay = Math.min(retryDelay * 2, MAX_RETRY_MS);
  };

  async function connect() {
    if (cancelled) return;
    const controller = new AbortController();
    activeController = controller;

    try {
      const [base, token] = await Promise.all([resolveApiBase(), getApiToken()]);
      if (cancelled) return;

      const headers: Record<string, string> = {
        "Content-Type": "application/json",
        Accept: "text/event-stream",
      };
      if (token) {
        headers["Authorization"] = `Bearer ${token}`;
      }

      const body: Record<string, unknown> = {
        query: opts.query,
        variables: opts.variables ?? {},
      };
      if (opts.operationName) {
        body.operationName = opts.operationName;
      }

      const res = await fetch(`${base}/graphql/stream`, {
        method: "POST",
        headers,
        body: JSON.stringify(body),
        signal: controller.signal,
      });

      if (!res.ok) {
        throw new Error(`HTTP ${res.status} on /graphql/stream`);
      }
      if (!res.body) {
        throw new Error("No streaming response body on /graphql/stream");
      }

      retryDelay = INITIAL_RETRY_MS;
      opts.onOpen?.();

      const reader = res.body.getReader();
      const decoder = new TextDecoder("utf-8");
      let lineBuf = "";
      let currentEvent = "next";
      let dataLines: string[] = [];

      const flushFrame = (): "complete" | "continue" => {
        if (dataLines.length === 0) {
          currentEvent = "next";
          return "continue";
        }
        const joined = dataLines.join("\n");
        const evName = currentEvent;
        currentEvent = "next";
        dataLines = [];

        if (evName === "complete") {
          opts.onComplete?.();
          return "complete";
        }

        try {
          const parsed = JSON.parse(joined) as Record<string, unknown>;
          const payloadObj = parsed.payload as Record<string, unknown> | undefined;
          const errors = (payloadObj?.errors ?? parsed.errors) as
            | Array<{ message?: string }>
            | undefined;
          if (Array.isArray(errors) && errors.length > 0) {
            opts.onError?.(new Error(errors[0]?.message ?? "GraphQL subscription error"));
            return "continue";
          }

          const dataRoot =
            (payloadObj?.data as Record<string, unknown> | undefined) ??
            (parsed.data as Record<string, unknown> | undefined);
          const item = dataRoot ? dataRoot[opts.field] : parsed;
          if (item !== undefined) {
            opts.onEvent(item as T);
          }
        } catch {
          // Ignore malformed keepalive or partial comment frames.
        }
        return "continue";
      };

      const processLine = (rawLine: string): "complete" | "continue" => {
        const line = rawLine.endsWith("\r") ? rawLine.slice(0, -1) : rawLine;
        if (line === "") {
          return flushFrame();
        }
        if (line.startsWith(":")) {
          return "continue";
        }
        if (line.startsWith("event:")) {
          currentEvent = line.slice(6).trim() || "next";
        } else if (line.startsWith("data:")) {
          dataLines.push(line.slice(5).trimStart());
        }
        return "continue";
      };

      while (!cancelled) {
        const { value, done } = await reader.read();
        if (done) break;
        if (value) {
          const chunk = value instanceof Uint8Array ? value : new Uint8Array(value);
          lineBuf += decoder.decode(chunk, { stream: true });
        }
        let nl = lineBuf.indexOf("\n");
        while (nl !== -1) {
          const line = lineBuf.slice(0, nl);
          lineBuf = lineBuf.slice(nl + 1);
          if (processLine(line) === "complete") {
            return;
          }
          nl = lineBuf.indexOf("\n");
        }
      }

      lineBuf += decoder.decode();
      if (lineBuf.length > 0) {
        processLine(lineBuf);
      }
      if (flushFrame() === "complete") {
        return;
      }

      scheduleReconnect();
    } catch (err) {
      if (cancelled || controller.signal.aborted) return;
      opts.onError?.(err);
      scheduleReconnect();
    } finally {
      if (activeController === controller) {
        activeController = null;
      }
    }
  }

  void connect();

  return () => {
    cancelled = true;
    if (retryTimer) {
      clearTimeout(retryTimer);
      retryTimer = null;
    }
    if (activeController) {
      activeController.abort();
      activeController = null;
    }
  };
}
