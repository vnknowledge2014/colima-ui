import type { DockerContainer } from "../lib/api";
import {
  containerModesApi,
  type ContainerMode,
  type ContainerModesOverview,
  type ModeConfigPatch,
  type ModeProfileSuggestion,
  type ModeSuggestOptions,
  type ModeSwitchOptions,
  type ModeSwitchResult,
} from "../lib/api/containerModes";
import {
  refreshContainersFast,
  refreshInstancesFast,
  refreshManual,
} from "../lib/dataPoller";

export interface PendingVmRestartInfo {
  targetCpu: number;
  targetMemoryGib: number;
  mode: ContainerMode;
}

const MODE_SWR_TTL_MS = 2000;

export const containerModeState = $state<{
  overview: ContainerModesOverview | null;
  overviewsByProfile: Record<string, ContainerModesOverview>;
  lastFetchedAtByProfile: Record<string, number>;
  loading: boolean;
  switching: boolean;
  switchingTarget: ContainerMode | null;
  switchingProfile: string | null;
  switchingPhase: "containers" | "vm_restart" | null;
  suggesting: boolean;
  error: string | null;
  lastPreviousMode: ContainerMode | null;
  lastSwitchResult: ModeSwitchResult | null;
  lastSuggestion: ModeProfileSuggestion | null;
  pendingVmRestartByProfile: Record<string, PendingVmRestartInfo>;
}>({
  overview: null,
  overviewsByProfile: {},
  lastFetchedAtByProfile: {},
  loading: false,
  switching: false,
  switchingTarget: null,
  switchingProfile: null,
  switchingPhase: null,
  suggesting: false,
  error: null,
  lastPreviousMode: null,
  lastSwitchResult: null,
  lastSuggestion: null,
  pendingVmRestartByProfile: {},
});

let autoSaveTimer: ReturnType<typeof setTimeout> | null = null;

function normalizeName(raw: string): string {
  return raw.trim().replace(/^\/+/, "");
}

function isValidOverview(value: unknown): value is ContainerModesOverview {
  return (
    Boolean(value) &&
    typeof value === "object" &&
    Array.isArray((value as Partial<ContainerModesOverview>).modes)
  );
}

export function getModeOverview(profile = "default"): ContainerModesOverview | null {
  const clean = profile || "default";
  const cached = containerModeState.overviewsByProfile[clean];
  if (cached) return cached;
  if (
    containerModeState.overview &&
    (containerModeState.overview.profile || "default") === clean
  ) {
    return containerModeState.overview;
  }
  return null;
}

export function applyModeOverview(raw: unknown): void {
  if (!isValidOverview(raw)) return;
  const prof = raw.profile || "default";
  containerModeState.overviewsByProfile = {
    ...containerModeState.overviewsByProfile,
    [prof]: raw,
  };
  containerModeState.lastFetchedAtByProfile = {
    ...containerModeState.lastFetchedAtByProfile,
    [prof]: Date.now(),
  };
  if (
    prof === "default" ||
    !containerModeState.overview ||
    (containerModeState.overview.profile || "default") === prof
  ) {
    containerModeState.overview = raw;
  }
}

export function clearPendingVmRestart(profile = "default"): void {
  const clean = profile || "default";
  if (!(clean in containerModeState.pendingVmRestartByProfile)) return;
  const next = { ...containerModeState.pendingVmRestartByProfile };
  delete next[clean];
  containerModeState.pendingVmRestartByProfile = next;
}

function computeDriftForOverview(
  ov: ContainerModesOverview,
  runningNames: Set<string>,
): ContainerModesOverview {
  const activeSnap = ov.modes.find((m) => m.mode === ov.activeMode);
  const savedNames = new Set<string>();
  if (activeSnap?.initialized) {
    for (const c of activeSnap.containers) {
      if ((c.desiredState || "running").toLowerCase() === "running") {
        savedNames.add(normalizeName(c.name));
      }
    }
  }
  const unsavedAdded = [...runningNames].filter((n) => !savedNames.has(n)).sort();
  const unsavedRemoved = activeSnap?.initialized
    ? [...savedNames].filter((n) => !runningNames.has(n)).sort()
    : [];
  const inSync = activeSnap?.initialized
    ? unsavedAdded.length === 0 && unsavedRemoved.length === 0
    : false;
  if (
    ov.liveRunningCount === runningNames.size &&
    ov.inSync === inSync &&
    ov.unsavedAdded.length === unsavedAdded.length &&
    ov.unsavedRemoved.length === unsavedRemoved.length &&
    ov.unsavedAdded.every((v, i) => v === unsavedAdded[i]) &&
    ov.unsavedRemoved.every((v, i) => v === unsavedRemoved[i])
  ) {
    return ov;
  }
  return {
    ...ov,
    liveRunningCount: runningNames.size,
    unsavedAdded,
    unsavedRemoved,
    inSync,
  };
}

/**
 * Recompute `liveRunningCount`, `unsavedAdded`, `unsavedRemoved`, and `inSync`
 * purely in memory whenever Docker container state changes (0ms, zero IPC).
 */
export function recomputeLiveModeDrift(liveContainers: DockerContainer[]): void {
  const runningNames = new Set<string>();
  for (const c of liveContainers) {
    const state = String(c.State || "").toLowerCase();
    const status = String(c.Status || "").toLowerCase();
    if (state === "running" && !status.includes("paused")) {
      const name = normalizeName(String(c.Names || ""));
      if (name) runningNames.add(name);
    }
  }

  let mapChanged = false;
  const nextMap: Record<string, ContainerModesOverview> = {
    ...containerModeState.overviewsByProfile,
  };
  for (const [prof, ov] of Object.entries(nextMap)) {
    const updated = computeDriftForOverview(ov, runningNames);
    if (updated !== ov) {
      nextMap[prof] = updated;
      mapChanged = true;
    }
  }
  if (mapChanged) {
    containerModeState.overviewsByProfile = nextMap;
  }
  if (containerModeState.overview) {
    const updatedMain = computeDriftForOverview(containerModeState.overview, runningNames);
    if (updatedMain !== containerModeState.overview) {
      containerModeState.overview = updatedMain;
    }
  }
}

export async function loadContainerModes(
  profile = "default",
  opts: { force?: boolean; silent?: boolean } = {},
): Promise<ContainerModesOverview | null> {
  if (typeof containerModesApi?.getOverview !== "function") return null;
  const clean = profile || "default";
  const cached = getModeOverview(clean);
  const fetchedAt = containerModeState.lastFetchedAtByProfile[clean] ?? 0;
  if (!opts.force && cached && Date.now() - fetchedAt < MODE_SWR_TTL_MS) {
    return cached;
  }
  if (!opts.silent && !cached) {
    containerModeState.loading = true;
  }
  containerModeState.error = null;
  try {
    const res = await containerModesApi.getOverview(clean);
    if (isValidOverview(res)) {
      applyModeOverview(res);
    }
    return res;
  } catch (e) {
    containerModeState.error = e instanceof Error ? e.message : String(e);
    return null;
  } finally {
    if (!opts.silent && !cached) {
      containerModeState.loading = false;
    }
  }
}

export function scheduleAutoSaveCurrentMode(profile = "default", delayMs = 750): void {
  const ov = getModeOverview(profile);
  if (ov && !ov.autoSave) return;
  if (autoSaveTimer) clearTimeout(autoSaveTimer);
  autoSaveTimer = setTimeout(() => {
    autoSaveTimer = null;
    void saveModeSnapshot(undefined, undefined, "auto", profile);
  }, delayMs);
}

export async function saveModeSnapshot(
  mode?: ContainerMode,
  customNames?: string[],
  source = "manual",
  profile = "default",
): Promise<ContainerModesOverview | null> {
  try {
    const res = await containerModesApi.saveSnapshot(mode, customNames, source, profile);
    if (isValidOverview(res)) {
      applyModeOverview(res);
    }
    return res;
  } catch (e) {
    containerModeState.error = e instanceof Error ? e.message : String(e);
    return null;
  }
}

export async function switchContainerMode(
  targetMode: ContainerMode,
  options: ModeSwitchOptions = {},
  profile = "default",
): Promise<ModeSwitchResult | null> {
  if (autoSaveTimer) {
    clearTimeout(autoSaveTimer);
    autoSaveTimer = null;
  }
  const clean = profile || "default";
  containerModeState.switching = true;
  containerModeState.switchingTarget = targetMode;
  containerModeState.switchingProfile = clean;
  containerModeState.switchingPhase = options.applyVmRestart ? "vm_restart" : "containers";
  containerModeState.error = null;
  try {
    const res = await containerModesApi.switchMode(targetMode, options, clean);
    containerModeState.lastSwitchResult = res;
    if (!res.needsInit && !res.dryRun) {
      containerModeState.lastPreviousMode = res.previousMode;
      if (res.vmRestartRequired && res.plan.vmResourceChange) {
        containerModeState.pendingVmRestartByProfile = {
          ...containerModeState.pendingVmRestartByProfile,
          [clean]: {
            targetCpu: res.plan.vmResourceChange.targetCpu,
            targetMemoryGib: res.plan.vmResourceChange.targetMemoryGib,
            mode: res.activeMode,
          },
        };
      } else if (res.vmRestarted || !res.vmRestartRequired) {
        clearPendingVmRestart(clean);
      }

      if (isValidOverview(res.overview)) {
        applyModeOverview(res.overview);
      }

      const fastInstances =
        typeof refreshInstancesFast === "function" ? refreshInstancesFast : refreshManual;
      const fastContainers =
        typeof refreshContainersFast === "function"
          ? refreshContainersFast
          : () => Promise.resolve();
      await Promise.allSettled([
        !isValidOverview(res.overview)
          ? loadContainerModes(clean, { force: true, silent: true })
          : Promise.resolve(),
        fastInstances(),
        fastContainers(),
      ]);
    }
    return res;
  } catch (e) {
    containerModeState.error = e instanceof Error ? e.message : String(e);
    return null;
  } finally {
    containerModeState.switching = false;
    containerModeState.switchingTarget = null;
    containerModeState.switchingProfile = null;
    containerModeState.switchingPhase = null;
  }
}

export async function undoLastModeSwitch(profile = "default"): Promise<ModeSwitchResult | null> {
  const prev = containerModeState.lastPreviousMode;
  if (!prev) return null;
  // Don't overwrite the mode we are undoing away from so the user returns cleanly.
  const res = await switchContainerMode(prev, { saveOutgoing: false }, profile);
  if (res && !res.needsInit) {
    containerModeState.lastPreviousMode = null;
  }
  return res;
}

export async function updateContainerModeConfig(
  patch: ModeConfigPatch,
  profile = "default",
): Promise<ContainerModesOverview | null> {
  try {
    const res = await containerModesApi.setConfig(patch, profile);
    if (isValidOverview(res)) {
      applyModeOverview(res);
    }
    return res;
  } catch (e) {
    containerModeState.error = e instanceof Error ? e.message : String(e);
    return null;
  }
}

export async function resetContainerModeSnapshot(
  mode: ContainerMode,
  profile = "default",
): Promise<ContainerModesOverview | null> {
  try {
    const res = await containerModesApi.resetMode(mode, profile);
    if (isValidOverview(res)) {
      applyModeOverview(res);
    }
    return res;
  } catch (e) {
    containerModeState.error = e instanceof Error ? e.message : String(e);
    return null;
  }
}

export async function suggestContainerModeProfiles(
  options: ModeSuggestOptions = { useAi: true, apply: false },
  profile = "default",
): Promise<ModeProfileSuggestion | null> {
  if (typeof containerModesApi?.suggestProfiles !== "function") return null;
  containerModeState.suggesting = true;
  containerModeState.error = null;
  try {
    const res = await containerModesApi.suggestProfiles(options, profile);
    containerModeState.lastSuggestion = res;
    if (options.apply && res?.applied) {
      await loadContainerModes(profile, { force: true, silent: true });
    }
    return res;
  } catch (e) {
    containerModeState.error = e instanceof Error ? e.message : String(e);
    return null;
  } finally {
    containerModeState.suggesting = false;
  }
}

export function clearContainerModeSuggestion(): void {
  containerModeState.lastSuggestion = null;
}

export async function togglePinContainer(
  containerName: string,
  profile = "default",
): Promise<boolean> {
  const clean = normalizeName(containerName);
  if (!clean) return false;
  const ov = getModeOverview(profile) ?? (await loadContainerModes(profile, { force: true }));
  const current = ov?.pinnedContainers ?? [];
  const isPinned = current.includes(clean);
  const next = isPinned ? current.filter((n) => n !== clean) : [...current, clean];
  await updateContainerModeConfig({ pinnedContainers: next }, profile);
  return !isPinned;
}

export function getContainerModeBadges(
  containerName: string,
  profile = "default",
): {
  pinned: boolean;
  modes: ContainerMode[];
} {
  const clean = normalizeName(containerName);
  const ov = getModeOverview(profile);
  if (!ov || !clean) return { pinned: false, modes: [] };
  const pinned = ov.pinnedContainers.includes(clean);
  const modes: ContainerMode[] = [];
  for (const m of ov.modes) {
    if (
      m.initialized &&
      m.containers.some(
        (c) => normalizeName(c.name) === clean && c.desiredState === "running",
      )
    ) {
      modes.push(m.mode);
    }
  }
  return { pinned, modes };
}
