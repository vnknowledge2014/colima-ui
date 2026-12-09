import { getApiToken, resolveApiBase } from "./client";
import { gapOp } from "./gapClient";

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
  chat: (
    provider: string,
    model: string,
    apiKey: string,
    messages: ChatMessage[],
    endpoint = "",
  ) =>
    gapOp<string>("mutation", "aiChat", {
      provider,
      model,
      api_key: apiKey,
      messages,
      endpoint,
    }),
  listModels: (provider: string, apiKey: string, endpoint = "") =>
    gapOp<string>("query", "aiModels", {
      provider,
      apiKey,
      endpoint,
    }),
  search: (
    query: string,
    instances?: string[],
    maxResults?: number,
    timeoutSecs?: number,
  ) =>
    gapOp<SearchResult[]>("query", "aiSearch", {
      query,
      ...(instances ? { instances } : {}),
      ...(maxResults !== undefined ? { maxResults } : {}),
      ...(timeoutSecs !== undefined ? { timeoutSecs } : {}),
    }),
  fetchPageMarkdown: (url: string, maxLength?: number, mode?: string) =>
    gapOp<string>("query", "aiFetchPage", {
      url,
      ...(maxLength !== undefined ? { maxLength } : {}),
      ...(mode ? { mode } : {}),
    }),
  getAppContext: () =>
    gapOp<string>("query", "appContext"),
  loadHistory: (conversationId?: string) =>
    gapOp<ChatMessage[]>(
      "query",
      "aiHistory",
      conversationId ? { conversationId } : {},
    ),
  saveMessage: (message: ChatMessage, conversationId?: string) =>
    gapOp<void>("mutation", "aiSaveMessage", {
      message,
      ...(conversationId ? { conversationId } : {}),
    }),
  clearHistory: (conversationId?: string) =>
    gapOp<void>(
      "mutation",
      "aiClearHistory",
      conversationId ? { conversationId } : {},
    ),
  listConversations: () =>
    gapOp<AiConversation[]>("query", "aiConversations"),
  createConversation: (id: string, title = "") =>
    gapOp<void>("mutation", "aiConversationCreate", { id, title }),
  renameConversation: (id: string, title: string) =>
    gapOp<void>("mutation", "aiConversationRename", { id, title }),
  deleteConversation: (id: string) =>
    gapOp<void>("mutation", "aiConversationDelete", { id }),
  readReference: (path: string) =>
    gapOp<string>("query", "readReference", { path }),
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
