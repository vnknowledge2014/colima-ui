import type { ChatMessage } from "./api";
import { redact } from "./redact";
import { normalizeOllamaBaseUrl, normalizeOpenAiBaseUrl } from "./aiProviderConfig";

function isTauriDesktop(): boolean {
  return (
    typeof window !== "undefined" &&
    "__TAURI_INTERNALS__" in window &&
    Boolean((window as Window & { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__)
  );
}

function makeAbortError(signal?: AbortSignal): Error {
  if (signal?.reason instanceof Error) return signal.reason;
  if (typeof DOMException !== "undefined") {
    return new DOMException("Aborted", "AbortError");
  }
  const err = new Error("Aborted");
  err.name = "AbortError";
  return err;
}

async function chatStreamViaTauri(
  provider: string,
  model: string,
  apiKey: string,
  messages: ChatMessage[],
  endpoint: string,
  onChunk: (text: string) => void,
  signal?: AbortSignal
): Promise<void> {
  if (signal?.aborted) {
    throw makeAbortError(signal);
  }

  const [{ invoke }, { listen }] = await Promise.all([
    import("@tauri-apps/api/core"),
    import("@tauri-apps/api/event"),
  ]);

  if (signal?.aborted) {
    throw makeAbortError(signal);
  }

  const streamId =
    typeof crypto !== "undefined" && typeof crypto.randomUUID === "function"
      ? crypto.randomUUID()
      : `ai-stream-${Date.now()}-${Math.random().toString(36).slice(2, 10)}`;

  let unlistenChunk: (() => void) | null = null;
  let unlistenDone: (() => void) | null = null;
  let unlistenError: (() => void) | null = null;
  let abortHandler: (() => void) | null = null;
  let fallbackTimer: ReturnType<typeof setTimeout> | null = null;
  let settled = false;

  const cleanup = () => {
    if (fallbackTimer !== null) {
      clearTimeout(fallbackTimer);
      fallbackTimer = null;
    }
    if (abortHandler && signal) {
      signal.removeEventListener("abort", abortHandler);
      abortHandler = null;
    }
    unlistenChunk?.();
    unlistenChunk = null;
    unlistenDone?.();
    unlistenDone = null;
    unlistenError?.();
    unlistenError = null;
  };

  try {
    await new Promise<void>((resolve, reject) => {
      const finishResolve = () => {
        if (settled) return;
        settled = true;
        cleanup();
        resolve();
      };
      const finishReject = (err: unknown) => {
        if (settled) return;
        settled = true;
        cleanup();
        reject(err);
      };

      if (signal) {
        abortHandler = () => {
          finishReject(makeAbortError(signal));
        };
        signal.addEventListener("abort", abortHandler, { once: true });
      }

      Promise.all([
        listen<{ streamId?: string; text?: string }>("ai-chat-stream-chunk", (event) => {
          if (settled || event.payload?.streamId !== streamId) return;
          if (typeof event.payload?.text === "string" && event.payload.text.length > 0) {
            onChunk(event.payload.text);
          }
        }),
        listen<{ streamId?: string }>("ai-chat-stream-done", (event) => {
          if (event.payload?.streamId !== streamId) return;
          finishResolve();
        }),
        listen<{ streamId?: string; message?: string }>("ai-chat-stream-error", (event) => {
          if (event.payload?.streamId !== streamId) return;
          const msg = event.payload?.message || "AI stream error";
          finishReject(new Error(redact(msg)));
        }),
      ])
        .then(([uChunk, uDone, uError]) => {
          unlistenChunk = uChunk;
          unlistenDone = uDone;
          unlistenError = uError;
          if (settled || signal?.aborted) {
            cleanup();
            return;
          }
          return invoke("ai_chat_stream", {
            streamId,
            req: {
              provider,
              model,
              api_key: apiKey,
              messages,
              endpoint,
            },
          });
        })
        .then(() => {
          // Allow queued `ai-chat-stream-chunk` / `ai-chat-stream-done` IPC
          // events to flush before falling back if `done` was not emitted.
          if (!settled) {
            fallbackTimer = setTimeout(() => {
              finishResolve();
            }, 30);
          }
        })
        .catch((err) => {
          if (settled) return;
          if (signal?.aborted) {
            finishReject(makeAbortError(signal));
            return;
          }
          const msg =
            err instanceof Error
              ? err.message
              : typeof err === "object" && err !== null && "message" in err
                ? String((err as { message?: unknown }).message)
                : String(err);
          finishReject(new Error(redact(msg)));
        });
    });
  } finally {
    cleanup();
  }
}

export const DEFAULT_MODELS = {
  anthropic: "claude-3-5-sonnet-latest",
  openai: "gpt-4o-mini",
  gemini: "gemini-2.0-flash",
  "ollama-local": "llama3",
  "ollama-cloud": "llama3",
  "openai-compatible": "gpt-4o-mini",
} as const;

export const POPULAR_MODELS = {
  anthropic: ["claude-3-5-sonnet-latest", "claude-3-7-sonnet-latest"],
  openai: ["gpt-4o", "gpt-4o-mini"],
  gemini: ["gemini-2.0-flash"],
} as const;

export async function chatStream(
  provider: string,
  model: string,
  apiKey: string,
  messages: ChatMessage[],
  endpoint: string,
  onChunk: (text: string) => void,
  signal?: AbortSignal
): Promise<void> {
  if (isTauriDesktop()) {
    await chatStreamViaTauri(provider, model, apiKey, messages, endpoint, onChunk, signal);
    return;
  }

  const isAnthropic = provider === "anthropic";
  const isGemini = provider === "gemini";
  const isOllama = provider === "ollama-local" || provider === "ollama-cloud";
  // Any gateway that speaks the OpenAI wire format — OpenRouter, Groq, vLLM,
  // LM Studio — differs from OpenAI only in its base URL.
  const isOpenAI = provider === "openai" || provider === "openai-compatible";

  let url: string;
  const headers: Record<string, string> = { "Content-Type": "application/json" };
  let body: Record<string, unknown>;

  if (isOllama) {
    // Normalized so a host pasted straight from Ollama's docs — which quote the
    // full `/api/chat` URL — does not end up with the path twice.
    const base = endpoint ? normalizeOllamaBaseUrl(endpoint) : "http://localhost:11434";
    url = `${base}/api/chat`;
    if (apiKey) headers["Authorization"] = `Bearer ${apiKey}`;
    body = { model: model || DEFAULT_MODELS["ollama-local"], messages, stream: true };
  } else if (isAnthropic) {
    url = "https://api.anthropic.com/v1/messages";
    headers["x-api-key"] = apiKey;
    headers["anthropic-version"] = "2023-06-01";
    headers["anthropic-dangerous-direct-browser-access"] = "true";
    const sys = messages.filter(m => m.role === "system").map(m => m.content).join("\n\n");
    const msg = messages.filter(m => m.role !== "system");
    body = { model: model || DEFAULT_MODELS.anthropic, system: sys, messages: msg, max_tokens: 4096, stream: true };
  } else if (isOpenAI) {
    // Normalized to a base here and by the same rules on the Rust side, so one
    // value configured in settings works for both the streaming and the
    // non-streaming path no matter which form the user pasted.
    const base = endpoint ? normalizeOpenAiBaseUrl(endpoint) : "https://api.openai.com/v1";
    url = `${base}/chat/completions`;
    if (apiKey) headers["Authorization"] = `Bearer ${apiKey}`;
    body = { model: model || DEFAULT_MODELS.openai, messages, stream: true };
  } else if (isGemini) {
    const m = (model || DEFAULT_MODELS.gemini).trim();
    if (!m || m.includes("..") || /[/?#\\\s]/.test(m)) {
      throw new Error(`Invalid Gemini model identifier: ${m}`);
    }
    // Key in a header, not the query string: a failing request surfaces its URL
    // in the error message, which the user then copies into a bug report.
    url = `https://generativelanguage.googleapis.com/v1beta/models/${encodeURIComponent(m)}:streamGenerateContent?alt=sse`;
    headers["x-goog-api-key"] = apiKey;
    const contents = messages.filter(m => m.role !== "system").map(m => ({
      role: m.role === "assistant" ? "model" : "user",
      parts: [{ text: m.content }]
    }));
    const sys = messages.filter(m => m.role === "system").map(m => m.content).join("\n\n");
    if (sys) {
      body = { system_instruction: { parts: { text: sys } }, contents };
    } else {
      body = { contents };
    }
  } else {
    throw new Error(`Unknown provider: ${provider}`);
  }

  const fetchFn = globalThis.fetch.bind(globalThis);

  // A wrong Endpoint URL surfaces from fetch as a bare `TypeError: Failed to
  // fetch`, which names neither the provider nor the setting that produced it.
  let response: Response;
  try {
    response = await fetchFn(url, {
      method: "POST",
      headers,
      body: JSON.stringify(body),
      signal,
    });
  } catch (networkErr) {
    // An abort is the user pressing Stop, not a misconfiguration. Rethrow it
    // untouched so the caller's abort handling still recognises it.
    if (signal?.aborted) throw networkErr;
    // The query string is dropped and the result redacted: a user-pasted
    // endpoint can carry a key, and this message ends up in bug reports.
    const safeUrl = url.replace(/\?.*$/, "");
    throw new Error(
      redact(
        `Could not reach ${provider} at ${safeUrl}. ` +
        `Check the Endpoint URL in Settings. ` +
        `(${networkErr instanceof Error ? networkErr.message : String(networkErr)})`
      ),
      { cause: networkErr }
    );
  }

  if (!response.ok) {
    // The body is redacted because a provider can echo the credential back.
    throw new Error(redact(`HTTP Error ${response.status}: ${await response.text()}`));
  }

  if (!response.body) throw new Error("No response body");

  const reader = response.body.getReader();
  const decoder = new TextDecoder("utf-8");

  let buffer = "";
  let inThinking = false;

  const handleThinking = (text: string) => {
    if (!text) return;
    const clean = text.replace(/<\/?think>/gi, "");
    if (!clean) return;
    if (!inThinking) {
      onChunk("<think>");
      inThinking = true;
    }
    onChunk(clean);
  };

  const handleContent = (text: string) => {
    if (!text) return;
    if (inThinking) {
      onChunk("</think>\n\n");
      inThinking = false;
    }
    onChunk(text);
  };

  const throwIfStreamError = (data: Record<string, unknown> | null | undefined) => {
    if (!data || typeof data !== "object") return;
    if (data.error || data.type === "error") {
      const errField = data.error;
      let detail: string;
      if (typeof errField === "string") {
        detail = errField;
      } else if (errField && typeof errField === "object") {
        const errObj = errField as Record<string, unknown>;
        detail =
          (typeof errObj.message === "string" && errObj.message) ||
          JSON.stringify(errField);
      } else if (typeof data.message === "string" && data.message) {
        detail = data.message;
      } else {
        detail = JSON.stringify(data);
      }
      throw new Error(redact(`LLM stream error: ${detail}`));
    }
  };

  const processLine = (trimmed: string) => {
    if (!trimmed) return;

    if (isOllama) {
      let dataStr = trimmed;
      if (dataStr.startsWith("data: ")) {
        dataStr = dataStr.slice(6).trim();
      }
      if (dataStr === "[DONE]") return;
      let data: Record<string, unknown>;
      try {
        data = JSON.parse(dataStr);
      } catch {
        // A non-JSON line is not part of the Ollama stream; ignore it.
        return;
      }
      throwIfStreamError(data);
      const msg = data.message as { thinking?: unknown; content?: unknown } | undefined;
      if (typeof msg?.thinking === "string" && msg.thinking) {
        handleThinking(msg.thinking);
      }
      if (typeof msg?.content === "string" && msg.content) {
        handleContent(msg.content);
      }
    } else if (trimmed.startsWith("data: ")) {
      const dataStr = trimmed.slice(6).trim();
      if (dataStr === "[DONE]") return;
      let data: Record<string, unknown>;
      try {
        data = JSON.parse(dataStr);
      } catch {
        // SSE keep-alive lines and malformed frames are skipped.
        return;
      }
      throwIfStreamError(data);
      if (isGemini) {
        const candidates = data.candidates as
          | { content?: { parts?: { thought?: boolean; text?: unknown }[] } }[]
          | undefined;
        const parts = candidates?.[0]?.content?.parts;
        if (Array.isArray(parts)) {
          for (const part of parts) {
            if (part.thought) {
              if (typeof part.text === "string" && part.text) {
                handleThinking(part.text);
              }
            } else if (typeof part.text === "string" && part.text) {
              handleContent(part.text);
            }
          }
        }
      } else if (isOpenAI) {
        const choices = data.choices as
          | { delta?: { reasoning_content?: unknown; reasoning?: unknown; content?: unknown } }[]
          | undefined;
        const delta = choices?.[0]?.delta;
        if (delta) {
          const reasoning = delta.reasoning_content ?? delta.reasoning;
          if (typeof reasoning === "string" && reasoning) {
            handleThinking(reasoning);
          }
          if (typeof delta.content === "string" && delta.content) {
            handleContent(delta.content);
          }
        }
      } else if (isAnthropic) {
        if (data.type === "content_block_delta") {
          const delta = data.delta as
            | { type?: unknown; thinking?: unknown; thinking_delta?: unknown; text?: unknown }
            | undefined;
          const thinking =
            delta?.type === "thinking_delta"
              ? delta?.thinking
              : (delta?.thinking ?? delta?.thinking_delta);
          if (typeof thinking === "string" && thinking) {
            handleThinking(thinking);
          }
          const text = delta?.text;
          if (typeof text === "string" && text) {
            handleContent(text);
          }
        }
      }
    } else if (isGemini) {
      // Fallback in case a proxy strips alt=sse and returns raw JSON objects
      let jsonStr = trimmed;
      if (jsonStr.startsWith(", {") || jsonStr.startsWith(",{")) {
        jsonStr = jsonStr.slice(jsonStr.indexOf("{"));
      }
      if (jsonStr.startsWith("{")) {
        let data: Record<string, unknown>;
        try {
          data = JSON.parse(jsonStr);
        } catch {
          // Incomplete or non-JSON chunk
          return;
        }
        throwIfStreamError(data);
        const candidates = data.candidates as
          | { content?: { parts?: { thought?: boolean; text?: unknown }[] } }[]
          | undefined;
        const parts = candidates?.[0]?.content?.parts;
        if (Array.isArray(parts)) {
          for (const part of parts) {
            if (part.thought) {
              if (typeof part.text === "string" && part.text) {
                handleThinking(part.text);
              }
            } else if (typeof part.text === "string" && part.text) {
              handleContent(part.text);
            }
          }
        }
      }
    }
  };

  while (true) {
    if (signal?.aborted) {
      await reader.cancel().catch(() => {});
      break;
    }
    const { done, value } = await reader.read();
    if (done) break;
    buffer += decoder.decode(value, { stream: true });
    const lines = buffer.split("\n");
    buffer = lines.pop() || ""; // Keep incomplete line in buffer

    for (const line of lines) {
      processLine(line.trim());
    }
  }

  if (buffer.trim()) {
    processLine(buffer.trim());
  }

  if (inThinking) {
    onChunk("</think>\n\n");
    inThinking = false;
  }
}
