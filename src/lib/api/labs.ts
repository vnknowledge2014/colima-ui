import { gapOp } from "./gapClient";

export interface LabStepView {
  id: string;
  title: string;
  instruction: string;
  cliHint: string;
  uiPage: string;
  verifierId: string;
  completed: boolean;
  lastMessage: string | null;
  verifiedAt: string | null;
}

export interface LabView {
  id: string;
  title: string;
  summary: string;
  difficulty: "beginner" | "intermediate" | "advanced" | string;
  estimatedMinutes: number;
  category: string;
  completedSteps: number;
  totalSteps: number;
  steps: LabStepView[];
}

export interface LabVerifyResult {
  labId: string;
  stepId: string;
  passed: boolean;
  message: string;
  observedSummary: string;
  verifiedAt: string;
}

export const labsApi = {
  list: () => gapOp<LabView[]>("query", "labsList"),
  get: (id: string) => gapOp<LabView>("query", "labGet", { id }),
  verifyStep: (labId: string, stepId: string) =>
    gapOp<LabVerifyResult>("mutation", "labVerifyStep", { labId, stepId }),
  reset: (labId: string) => gapOp<LabView>("mutation", "labReset", { labId }),
};
