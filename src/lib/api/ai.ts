import { call, getApiToken, resolveApiBase } from "./client";

// ===== AI Chat API =====

export interface ChatMessage {
  role: "system" | "user" | "assistant";
  content: string;
}

/** A chat thread in the AI panel. Mirrors `AiConversation` in `ai_chat.rs`. */
export interface AiConversation {
  id: string;
  title: string;
  updated_at: number;
  message_count: number;
  preview: string;
}

export const aiApi = {
  chat: (provider: string, model: string, apiKey: string, messages: ChatMessage[], endpoint = "") =>
    call<string>("ai_chat", {
      request: { provider, model, api_key: apiKey, messages, endpoint }
    }, "POST", "/api/ai/chat", undefined, {
      provider, model, api_key: apiKey, messages, endpoint
    }),
  // Tauri derives the expected argument names from the Rust parameters and
  // camelCases them; only the HTTP body stays snake_case, matching serde on the
  // axum handler. Passing snake_case to `invoke` fails with
  // "missing required key apiKey" before the command is ever entered.
  listModels: (provider: string, apiKey: string, endpoint = "") =>
    call<string>("ai_list_models", {
      provider, apiKey, endpoint
    }, "POST", "/api/ai/models", undefined, {
      provider, api_key: apiKey, endpoint
    }),
  search: (query: string, instances?: string[], maxResults?: number, timeoutSecs?: number) =>
    call<SearchResult[]>("searxng_search", {
      query, instances, maxResults, timeoutSecs
    }, "POST", "/api/ai/search", undefined, {
      query, instances, max_results: maxResults, timeout_secs: timeoutSecs
    }),
  fetchPageMarkdown: (url: string, maxLength?: number, mode?: string) =>
    call<string>("fetch_page_as_markdown", {
      url, maxLength, mode
    }, "POST", "/api/ai/fetch-page", undefined, {
      url, max_length: maxLength, mode
    }),
  getAppContext: () =>
    call<string>("get_app_context", {}, "GET", "/api/ai/context"),
  loadHistory: (conversationId?: string) =>
    call<ChatMessage[]>("ai_chat_load_history", { conversationId }, "GET", "/api/ai/history",
      conversationId ? { conversationId } : undefined),
  saveMessage: (message: ChatMessage, conversationId?: string) =>
    call<void>("ai_chat_save_message", { message, conversationId }, "POST", "/api/ai/history", undefined, { message, conversationId }),
  // Distinct path from `saveMessage`: both are POSTs and would otherwise share
  // one route, leaving the server to guess which one the caller meant.
  clearHistory: (conversationId?: string) =>
    call<void>("ai_chat_clear_history", { conversationId }, "POST", "/api/ai/history/clear", undefined, { conversationId }),
  listConversations: () =>
    call<AiConversation[]>("ai_chat_list_conversations", {}, "GET", "/api/ai/conversations"),
  createConversation: (id: string, title = "") =>
    call<void>("ai_chat_create_conversation", { id, title }, "POST", "/api/ai/conversations", undefined, { id, title }),
  renameConversation: (id: string, title: string) =>
    call<void>("ai_chat_rename_conversation", { id, title }, "POST", "/api/ai/conversations/rename", undefined, { id, title }),
  deleteConversation: (id: string) =>
    call<void>("ai_chat_delete_conversation", { id }, "POST", "/api/ai/conversations/delete", undefined, { id }),
  readReference: (path: string) =>
    call<string>("read_reference", { path }, "GET", "/api/system/reference", { path }),
  /**
   * Stream AI chat completions via the authenticated Rust SSE endpoint (`/api/ai/chat/stream`).
   */
  chatStreamHttp: async (
    provider: string,
    model: string,
    apiKey: string,
    messages: ChatMessage[],
    endpoint: string,
    onChunk: (text: string) => void,
    signal?: AbortSignal,
  ): Promise<void> => {
    const [base, token] = await Promise.all([resolveApiBase(), getApiToken()]);
    const headers: Record<string, string> = { "Content-Type": "application/json" };
    if (token) headers["Authorization"] = `Bearer ${token}`;

    const res = await fetch(`${base}/api/ai/chat/stream`, {
      method: "POST",
      headers,
      body: JSON.stringify({ provider, model, api_key: apiKey, messages, endpoint }),
      signal,
    });
    if (!res.ok) {
      throw new Error(`HTTP ${res.status} on /api/ai/chat/stream`);
    }
    if (!res.body) throw new Error("No SSE response body");

    const reader = res.body.getReader();
    const decoder = new TextDecoder("utf-8");
    let buffer = "";
    let currentEvent = "message";

    const handleFrame = (eventName: string, dataLine: string) => {
      if (!dataLine) return;
      let parsed: { text?: string; message?: string } | null;
      try {
        parsed = JSON.parse(dataLine) as { text?: string; message?: string };
      } catch {
        parsed = null;
      }
      if (eventName === "chunk" && parsed?.text) {
        onChunk(parsed.text);
      } else if (eventName === "error") {
        throw new Error(parsed?.message || "AI stream error");
      }
    };

    while (true) {
      const { value, done } = await reader.read();
      if (done) break;
      buffer += decoder.decode(value, { stream: true });
      const lines = buffer.split("\n");
      buffer = lines.pop() ?? "";
      for (const raw of lines) {
        const line = raw.trimEnd();
        if (!line) {
          currentEvent = "message";
          continue;
        }
        if (line.startsWith("event:")) {
          currentEvent = line.slice(6).trim();
        } else if (line.startsWith("data:")) {
          const dataStr = line.slice(5).trim();
          handleFrame(currentEvent, dataStr);
          if (currentEvent === "done") return;
        }
      }
    }
  },
};

export interface SearchResult {
  title: string;
  url: string;
  content: string;
  engine: string;
}
