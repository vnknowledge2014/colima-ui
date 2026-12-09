import { gapOp } from "./gapClient";
import type { AiModel } from "./types";

// ===== Models API =====

export const modelsApi = {
  listModels: (profile: string, runner = "") =>
    gapOp<AiModel[]>("query", "modelsList", {
      profile,
      ...(runner ? { runner } : {}),
    }),

  pullModel: (profile: string, modelName: string, runner = "") =>
    gapOp<string>("mutation", "modelPull", {
      profile,
      modelName,
      ...(runner ? { runner } : {}),
    }),

  serveModel: (profile: string, modelName: string, port: number, runner = "") =>
    gapOp<string>("mutation", "modelServe", {
      profile,
      modelName,
      port,
      ...(runner ? { runner } : {}),
    }),

  deleteModel: (profile: string, modelName: string, runner = "") =>
    gapOp<string>("mutation", "modelDelete", {
      profile,
      modelName,
      ...(runner ? { runner } : {}),
    }),
};
