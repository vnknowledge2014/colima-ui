import { gapOp } from "./gapClient";

export type ContainerMode = "minimum" | "normal" | "maximum";

export const CONTAINER_MODES: ContainerMode[] = ["minimum", "normal", "maximum"];

export interface VmModeResourceTarget {
  cpu: number;
  memoryGib: number;
}

export interface ModeContainerEntry {
  name: string;
  lastId: string;
  image: string;
  composeProject?: string | null;
  composeService?: string | null;
  desiredState: string;
}

export interface ModeSnapshotSummary {
  mode: ContainerMode;
  initialized: boolean;
  savedCount: number;
  containers: ModeContainerEntry[];
  updatedAt: number;
  source: string;
  vmProfile: VmModeResourceTarget;
}

export interface VmResourceChangePlan {
  willChange: boolean;
  currentCpu: number;
  targetCpu: number;
  currentMemoryGib: number;
  targetMemoryGib: number;
  requiresVmRestart: boolean;
}

export interface ContainerModesOverview {
  profile: string;
  activeMode: ContainerMode;
  autoSave: boolean;
  confirmBeforeSwitch: boolean;
  linkVmResources: boolean;
  autoRestartVm: boolean;
  pinnedContainers: string[];
  lastSwitchedAt: number;
  inSync: boolean;
  liveRunningCount: number;
  unsavedAdded: string[];
  unsavedRemoved: string[];
  modes: ModeSnapshotSummary[];
  hostCpu?: number;
  hostMemoryGib?: number;
  hostDiskFreeGib?: number;
  hostArch?: string;
  hostModel?: string;
  currentVmCpu?: number | null;
  currentVmMemoryGib?: number | null;
}

export interface SuggestedModeProfile {
  cpu: number;
  memoryGib: number;
  rationale: string;
}

export interface ModeProfileSuggestion {
  profile: string;
  source: string;
  model?: string | null;
  summary: string;
  hostCpu: number;
  hostMemoryGib: number;
  hostDiskFreeGib: number;
  hostArch: string;
  hostModel: string;
  simdTier: string;
  currentVmCpu?: number | null;
  currentVmMemoryGib?: number | null;
  modes: Partial<Record<ContainerMode, SuggestedModeProfile>>;
  fallbackReason?: string | null;
  applied: boolean;
}

export interface ModeSuggestOptions {
  useAi?: boolean;
  apply?: boolean;
  enableLinkVm?: boolean;
}

export interface ModeSwitchPlan {
  currentMode: ContainerMode;
  targetMode: ContainerMode;
  needsInit: boolean;
  toStart: string[];
  toStop: string[];
  unchanged: string[];
  missing: string[];
  currentRunning: string[];
  allExisting: string[];
  vmResourceChange?: VmResourceChangePlan | null;
}

export interface ModeSwitchOptions {
  dryRun?: boolean;
  initStrategy?: "empty" | "copy_current" | "all_existing" | "custom";
  customNames?: string[];
  saveOutgoing?: boolean;
  applyVmResources?: boolean;
  applyVmRestart?: boolean;
}

export interface ModeSwitchResult {
  previousMode: ContainerMode;
  activeMode: ContainerMode;
  needsInit: boolean;
  dryRun: boolean;
  started: string[];
  stopped: string[];
  unchanged: string[];
  missing: string[];
  failed: string[];
  vmConfigUpdated: boolean;
  vmRestarted: boolean;
  vmRestartRequired: boolean;
  plan: ModeSwitchPlan;
  overview?: ContainerModesOverview | null;
}

export interface ModeConfigPatch {
  autoSave?: boolean;
  confirmBeforeSwitch?: boolean;
  linkVmResources?: boolean;
  autoRestartVm?: boolean;
  pinnedContainers?: string[];
  vmProfiles?: Partial<Record<ContainerMode, VmModeResourceTarget>>;
}

export const containerModesApi = {
  getOverview: (profile = "default") =>
    gapOp<ContainerModesOverview>("query", "containerModes", { profile }),

  previewSwitch: (targetMode: ContainerMode, profile = "default") =>
    gapOp<ModeSwitchPlan>("query", "previewContainerModeSwitch", {
      profile,
      targetMode,
    }),

  switchMode: (
    targetMode: ContainerMode,
    options: ModeSwitchOptions = {},
    profile = "default",
  ) =>
    gapOp<ModeSwitchResult>("mutation", "switchContainerMode", {
      profile,
      targetMode,
      ...options,
    }),

  saveSnapshot: (
    mode?: ContainerMode,
    customNames?: string[],
    source = "manual",
    profile = "default",
  ) =>
    gapOp<ContainerModesOverview>("mutation", "saveContainerModeSnapshot", {
      profile,
      ...(mode ? { mode } : {}),
      ...(customNames ? { customNames } : {}),
      source,
    }),

  setConfig: (patch: ModeConfigPatch, profile = "default") =>
    gapOp<ContainerModesOverview>("mutation", "setContainerModeConfig", {
      profile,
      ...patch,
    }),

  resetMode: (mode: ContainerMode, profile = "default") =>
    gapOp<ContainerModesOverview>("mutation", "resetContainerMode", {
      profile,
      mode,
    }),

  suggestProfiles: (options: ModeSuggestOptions = {}, profile = "default") =>
    gapOp<ModeProfileSuggestion>("mutation", "suggestContainerModeProfiles", {
      profile,
      ...options,
    }),
};
