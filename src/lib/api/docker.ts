import { gapOp } from "./gapClient";
import type { DockerContainer, DockerImage } from "./types";
import type { ContainerFilePreview, ContainerFsEntry } from "./watchFs";
import { normalizeContainer } from "../normalizers";

export type DiagnosisCause =
  | "missingEnvVar"
  | "portConflict"
  | "oomKilled"
  | "platformMismatch"
  | "permissionDenied"
  | "configSyntaxError"
  | "missingCommand"
  | "dependencyUnreachable"
  | "diskFull"
  | "unknown";

export type DiagnosisConfidence = "high" | "medium" | "low";

export type QuickFixAction =
  | { kind: "addEnvVar"; key: string; generateSecret: boolean; suggestedValue?: string | null }
  | { kind: "remapPort"; containerPort: number; suggestedHostPort: number }
  | { kind: "increaseMemory"; currentHint: string }
  | { kind: "switchPlatform"; suggestedPlatform: string }
  | { kind: "fixPermissions"; pathHint: string }
  | { kind: "viewFullLogs" }
  | { kind: "askAiAgent" };

export interface S1TriageSummary {
  category: string;
  confidence: number;
  model: string;
  router: string;
  outputTokens: number;
  probabilities: Array<{ key: string; probability: number }>;
}

export interface StoppedDiagnosis {
  containerId: string;
  image: string;
  cause: DiagnosisCause;
  confidence: DiagnosisConfidence;
  title: string;
  summary: string;
  evidenceLine?: string | null;
  exitCode: number;
  quickFixes: QuickFixAction[];
  s1Triage?: S1TriageSummary | null;
}

export interface EnvNeed {
  key: string;
  required: boolean;
  isSecret: boolean;
  defaultValue?: string | null;
  description: string;
}

export interface ImageNeedsReport {
  image: string;
  requiredEnv: EnvNeed[];
  recommendedEnv: EnvNeed[];
  exposedPorts: string[];
  volumes: string[];
  source: string;
}

export interface BuildxNodeInfo {
  name: string;
  endpoint: string;
  status: string;
  buildkitVersion: string;
  platforms: string[];
}

export interface BuildxBuilderInfo {
  name: string;
  driver: string;
  endpoint: string;
  status: string;
  isDefault: boolean;
  platforms: string[];
  nodes: BuildxNodeInfo[];
}

export interface BuildxInspectReport {
  name: string;
  driver: string;
  status: string;
  platforms: string[];
  raw: string;
}

export interface ImageLayerEntry {
  id: string;
  createdAt: string;
  createdBy: string;
  size: string;
  sizeBytes: number;
  comment: string;
  emptyLayer: boolean;
}

export interface ImageLayersReport {
  image: string;
  architecture: string;
  os: string;
  digest: string;
  totalSizeBytes: number;
  layerCount: number;
  layers: ImageLayerEntry[];
}

// ===== Docker API =====

export const dockerApi = {
  listContainers: async (all = true): Promise<DockerContainer[]> => {
    const raw = await gapOp<unknown>("query", "containers", { all });
    if (!raw) return [];
    const items = Array.isArray(raw) ? raw : [];
    // Normalize field names for GraphQL / legacy compat while preserving Labels
    return items.map((v) => normalizeContainer(v as Record<string, unknown>));
  },

  startContainer: (containerId: string) =>
    gapOp<string>("mutation", "startContainer", { containerId }),

  stopContainer: (containerId: string) =>
    gapOp<string>("mutation", "stopContainer", { containerId }),

  restartContainer: (containerId: string) =>
    gapOp<string>("mutation", "restartContainer", { containerId }),

  removeContainer: (containerId: string, force = false) =>
    gapOp<string>("mutation", "removeContainer", { containerId, force }),

  containerLogs: (containerId: string, lines = 200) =>
    gapOp<string>("query", "containerLogs", { containerId, lines }),

  listImages: async (): Promise<DockerImage[]> => {
    const raw = await gapOp<unknown>("query", "images");
    if (!raw) return [];
    const items = Array.isArray(raw) ? raw : [];
    return items.map((v: Record<string, unknown>) => ({
      Id: String(v.Id || v.id || v.ID || ""),
      Repository: String(v.Repository || v.repository || ""),
      Tag: String(v.Tag || v.tag || ""),
      Size: String(v.Size || v.size || ""),
      CreatedAt: String(v.CreatedAt || v.created_at || v.createdAt || ""),
    }));
  },

  inspectContainer: (containerId: string) =>
    gapOp<string>("query", "inspectContainer", { containerId }),

  // Image management
  removeImage: (imageId: string, force = false) =>
    gapOp<string>("mutation", "removeImage", { imageId, force }),

  pullImage: (imageName: string) =>
    gapOp<string>("mutation", "pullImage", { imageName }),

  pruneImages: () =>
    gapOp<string>("mutation", "pruneImages"),

  inspectImage: (imageId: string) =>
    gapOp<string>("query", "inspectImage", { imageId }),

  tagImage: (source: string, target: string) =>
    gapOp<string>("mutation", "tagImage", { source, target }),

  // Container enhancement
  containerStats: (containerId: string) =>
    gapOp<string>("query", "containerStats", { containerId }),

  allContainerStats: () =>
    gapOp<string>("query", "allContainerStats"),

  containerTop: (containerId: string) =>
    gapOp<string>("query", "containerTop", { containerId }),

  containerExec: (containerId: string, command: string) =>
    gapOp<string>("mutation", "containerExec", { containerId, command }),

  runContainer: (
    image: string,
    name = "",
    ports: string[] = [],
    envVars: string[] = [],
    volumes: string[] = [],
    detach = true,
    removeOnExit = false,
    extraArgs: string[] = [],
  ) =>
    gapOp<string>("mutation", "runContainer", {
      image,
      name,
      ports,
      envVars,
      volumes,
      detach,
      removeOnExit,
      extraArgs,
    }),

  renameContainer: (containerId: string, newName: string) =>
    gapOp<string>("mutation", "renameContainer", { containerId, newName }),

  pauseContainer: (containerId: string) =>
    gapOp<string>("mutation", "pauseContainer", { containerId }),

  unpauseContainer: (containerId: string) =>
    gapOp<string>("mutation", "unpauseContainer", { containerId }),

  systemDf: () =>
    gapOp<string>("query", "dockerDf"),

  systemPrune: (all = true) =>
    gapOp<string>("mutation", "dockerPrune", { all }),

  diagnoseStoppedContainer: (containerId: string) =>
    gapOp<StoppedDiagnosis>("query", "diagnoseStoppedContainer", { containerId }),

  inspectImageNeeds: (image: string) =>
    gapOp<ImageNeedsReport>("query", "imageNeeds", { image }),

  buildxList: async (): Promise<BuildxBuilderInfo[]> => {
    const raw = await gapOp<BuildxBuilderInfo[]>("query", "buildxList");
    return Array.isArray(raw) ? raw : [];
  },

  buildxInspect: (name: string) =>
    gapOp<BuildxInspectReport>("query", "buildxInspect", { name }),

  buildxCreate: (input: {
    name: string;
    driver?: string;
    platforms?: string[];
    use?: boolean;
    bootstrap?: boolean;
  }) => gapOp<BuildxInspectReport>("mutation", "buildxCreate", { ...input }),

  buildxUse: (name: string) =>
    gapOp<{ active: string }>("mutation", "buildxUse", { name }),

  buildxRemove: (name: string) =>
    gapOp<{ removed: boolean; name: string }>("mutation", "buildxRemove", { name }),

  imageLayers: (image: string) =>
    gapOp<ImageLayersReport>("query", "imageLayers", { image }),

  imageFsBrowse: async (image: string, path = "/"): Promise<ContainerFsEntry[]> => {
    const raw = await gapOp<ContainerFsEntry[]>("query", "imageFsBrowse", { image, path });
    return Array.isArray(raw) ? raw : [];
  },

  imageFsPreview: (image: string, path: string) =>
    gapOp<ContainerFilePreview>("query", "imageFsPreview", { image, path }),
};
