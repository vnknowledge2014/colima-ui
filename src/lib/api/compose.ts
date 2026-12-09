import { gapOp } from "./gapClient";

// ===== Compose API =====

export interface ComposeProject {
  Name: string;
  Status: string;
  ConfigFiles: string;
}

/** Mirrors `ComposeValidation` in `compose_diagnose.rs`. */
export interface ComposeValidation {
  valid: boolean;
  raw_error: string;
  signature: string;
  category: string;
}

/** Mirrors `KBMatch` in `knowledge_bank.rs`. */
export interface ComposeKBSolution {
  id: number;
  error_pattern: string;
  error_category: string;
  solution_text: string;
  root_cause: string;
  commands: string;
  likes: number;
  dislikes: number;
  source: string;
}

/** Mirrors `ComposeTriage` in `compose_diagnose.rs`. */
export interface ComposeTriage {
  severity_score: number;
  severity_label: string;
  auto_fixable_prob: number;
  confidence: number;
}

/** Mirrors `ComposeDiagnosis` in `compose_diagnose.rs`. */
export interface ComposeDiagnosis {
  validation: ComposeValidation;
  kb_solutions: ComposeKBSolution[];
  kb_anti_patterns: { id: number; error_pattern: string; bad_suggestion: string; reason: string }[];
  /** Already redacted backend-side. Shown to the user before anything is sent. */
  llm_payload_preview: string;
  needs_llm: boolean;
  triage?: ComposeTriage;
}

/** Mirrors `Patch` in `compose_autofix.rs`. */
export interface ComposePatch {
  id: string;
  unified_diff: string;
  /** The whole file as it would be written. Applying is a straight write. */
  new_content: string;
  explanation: string;
  source: "deterministic" | "kb" | "llm";
  confidence: number;
  /** False when the fix reflows the document and the user's comments are lost. */
  comments_preserved: boolean;
  declared_removals: string[];
  category: string;
}

/** Mirrors `AutofixProposal` in `compose_autofix.rs`. */
export interface ComposeAutofixProposal {
  patches: ComposePatch[];
  resolved: boolean;
  /** What Docker still reports when `resolved` is false. */
  remaining_error: string;
  /** Patches the backend key check refused. Non-empty means a fixer defect. */
  refused: { path: string }[];
}

/** Mirrors `FixRecord` in `compose_autofix_apply.rs`. */
export interface ComposeFixRecord {
  fix_id: string;
  file_path: string;
  applied_at: string;
  explanation: string;
  undone: boolean;
}

export type ServiceRole =
  | "database"
  | "cache"
  | "queue"
  | "proxy"
  | "search"
  | "monitoring"
  | "storage"
  | "frontend"
  | "backend"
  | "ai_ml"
  | "worker"
  | "other";

export interface ComposeServiceIntel {
  name: string;
  image: string;
  role: ServiceRole;
  tech_label: string;
  depends_on: string[];
  ports: string[];
  volumes: string[];
  profiles: string[];
  resolved_via: string;
}

export interface ComposeDependencyEdge {
  from: string;
  to: string;
}

export interface ComposeStackIntel {
  project_name: string;
  services: ComposeServiceIntel[];
  dependency_edges: ComposeDependencyEdge[];
  resolved_via: string;
  warnings: string[];
}

export const composeApi = {
  list: async (): Promise<ComposeProject[]> => {
    const raw = await gapOp<unknown>("query", "composeList");
    if (!raw) return [];

    const normalize = (items: unknown[]): ComposeProject[] =>
      items.map((item) => {
        const v = item as Record<string, unknown>;
        return {
          Name: String(v.Name || v.name || ""),
          Status: String(v.Status || v.status || ""),
          ConfigFiles: String(v.ConfigFiles || v.config_files || v.configFiles || ""),
        };
      });

    if (Array.isArray(raw)) return normalize(raw);
    if (typeof raw === "string") {
      if (!raw.trim()) return [];
      try {
        return normalize(JSON.parse(raw));
      } catch {
        return [];
      }
    }
    return [];
  },
  up: (projectDir = "", detach = true) =>
    gapOp<string>("mutation", "composeUp", { projectDir, detach }),
  start: (projectName: string) =>
    gapOp<string>("mutation", "composeStart", { projectName }),
  down: (projectName: string) =>
    gapOp<string>("mutation", "composeDown", { projectName }),
  restart: (projectName: string) =>
    gapOp<string>("mutation", "composeRestart", { projectName }),
  stop: (projectName: string) =>
    gapOp<string>("mutation", "composeStop", { projectName }),
  logs: (projectName: string, lines = 200) =>
    gapOp<string>("query", "composeLogs", { projectName, lines }),
  ps: (projectName: string) =>
    gapOp<string>("query", "composePs", { projectName }),
  diagnose: (filePath: string) =>
    gapOp<ComposeDiagnosis>("mutation", "composeDiagnose", { filePath }),
  autofixPropose: (filePath: string) =>
    gapOp<ComposeAutofixProposal>("mutation", "composeAutofixPropose", { filePath }),
  /**
   * `declaredRemovals` travels with the content because the backend re-runs its
   * key check on apply and cannot tell an intended rename from an accidental
   * deletion without it. Pass the patch's own field, never an empty array.
   */
  autofixApply: (filePath: string, patch: ComposePatch) =>
    gapOp<ComposeFixRecord>("mutation", "composeAutofixApply", {
      filePath,
      newContent: patch.new_content,
      explanation: patch.explanation,
      declaredRemovals: patch.declared_removals,
    }),
  autofixUndo: (fixId: string) =>
    gapOp<ComposeFixRecord>("mutation", "composeAutofixUndo", { fixId }),
  autofixHistory: () =>
    gapOp<ComposeFixRecord[]>("query", "composeAutofixHistory"),
  inspectStackIntel: (projectName: string, configFiles: string[] = []) =>
    gapOp<ComposeStackIntel>("mutation", "composeIntel", {
      projectName,
      configFiles,
    }),
};
