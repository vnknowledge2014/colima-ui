import { gapOp } from "./gapClient";

// ===== Knowledge Bank API =====

export interface AgentMemoryItem {
  id: string;
  memory_type: string;
  content: string;
  created_at: number;
}

export const knowledgeBankApi = {
  query: (errorText: string) =>
    gapOp<{ context_text: string }>("query", "kbQuery", { errorText }),
  feedback: (solutionId: number, isLike: boolean) =>
    gapOp<string>("mutation", "kbFeedback", { solutionId, isLike }),
  learn: (errorPattern: string, solutionText: string) =>
    gapOp<number>("mutation", "kbLearn", { errorPattern, solutionText }),
  addMemory: (memoryType: string, content: string) =>
    gapOp<string>("mutation", "kbMemoryAdd", { memoryType, content }),
  searchMemory: (query: string, limit = 10) =>
    gapOp<string[]>("query", "kbMemoriesSearch", { query, limit }),
  getAllMemories: () =>
    gapOp<AgentMemoryItem[]>("query", "kbMemoriesAll"),
  updateMemory: (id: string, content: string) =>
    gapOp<string>("mutation", "kbMemoryUpdate", { id, content }),
  deleteMemory: (id: string) =>
    gapOp<string>("mutation", "kbMemoryDelete", { id }),
  collectDiagnosticLogs: (profile: string) =>
    gapOp<string>("query", "diagnosticLogs", { profile }),
};
