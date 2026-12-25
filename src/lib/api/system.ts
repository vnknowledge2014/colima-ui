import { invokeThinShell, isTauri } from "./client";
import { gapOp } from "./gapClient";
import type { SystemInfo } from "./types";

// ===== System API =====

export interface PlatformInfo {
  os: "macos" | "linux" | "windows";
  arch: string;
  wsl: boolean;
  wsl_available: boolean;
  package_managers: Array<{ name: string; available: boolean; version: string }>;
}

export type CapabilityState =
  | "missing"
  | "installed_not_running"
  | "running"
  | "unknown";

export interface Capability {
  id: string;
  name: string;
  state: CapabilityState;
  version?: string;
  install_hint?: string;
  doc_id?: string;
}

export interface HostSpecs {
  cpu_cores: number;
  memory_gib: number;
  disk_free_gib: number;
  disk_total_gib: number;
  arch: string;
  model: string;
}

export interface EngineResources {
  available: boolean;
  engineName: string;
  serverVersion: string;
  operatingSystem: string;
  cpuCores: number;
  cpuPercent: number;
  memoryTotalBytes: number;
  memoryUsedBytes: number;
  diskUsedBytes: number;
  diskReclaimableBytes: number;
  diskAvailable?: boolean;
  containersRunning: number;
}

export const systemApi = {
  checkSystem: () =>
    gapOp<SystemInfo>("query", "systemCheck"),
  getColimaVersion: () =>
    gapOp<string>("query", "colimaVersion"),
  systemPrune: (all = false) =>
    gapOp<string>("mutation", "dockerPrune", { all }),
  systemDf: () =>
    gapOp<string>("query", "dockerDf"),

  hostSpecs: () =>
    gapOp<HostSpecs>("query", "hostSpecs"),

  engineResources: () =>
    gapOp<EngineResources>("query", "engineResources"),

  getCapabilities: () =>
    gapOp<Capability[]>("query", "systemCapabilities"),

  // Setup Wizard & Thin Shell OS actions
  getPlatform: () =>
    isTauri()
      ? invokeThinShell<PlatformInfo>("get_platform")
      : gapOp<PlatformInfo>("query", "platform"),
  installDep: (name: "colima" | "docker" | "lima", method = "brew") =>
    invokeThinShell<{ success: boolean; output: string }>("install_dependency", {
      name,
      method,
    }),
  checkHomebrew: () =>
    gapOp<{ installed: boolean; version: string }>("query", "homebrew"),
  configureAutostart: (enable: boolean) =>
    invokeThinShell<string>("configure_autostart", { enable }),
  getAutostartStatus: () =>
    isTauri()
      ? invokeThinShell<{ enabled: boolean }>("get_autostart_status")
      : gapOp<{ enabled: boolean }>("query", "autostartStatus"),
  checkTool: (name: string) =>
    gapOp<{ installed: boolean; version: string }>("query", "checkTool", { name }),
};

// ===== System Methods (convenience facade) =====

export const sysMethods = {
  checkSystem: () => systemApi.checkSystem(),
  systemDf: () => systemApi.systemDf(),
  systemPrune: (all = true) => systemApi.systemPrune(all),
  hostSpecs: () => systemApi.hostSpecs(),
  checkTool: (name: string) => systemApi.checkTool(name),
  getPlatform: () => systemApi.getPlatform(),
  checkHomebrew: () => systemApi.checkHomebrew(),
  installDep: (name: "colima" | "docker" | "lima", method = "brew") =>
    systemApi.installDep(name, method),
  configureAutostart: (enable: boolean) => systemApi.configureAutostart(enable),
  setResourceSaver: (enabled: boolean, idleMinutes: number) =>
    gapOp<string>("mutation", "setResourceSaver", {
      enabled,
      threshold: idleMinutes,
    }),
  getRuntimeInfo: () =>
    gapOp<string>("query", "runtimeInfo"),
  savePresetSnapshot: (
    presetId: string,
    profile: string,
    snapshotJson: string,
    isManualOverride = false,
  ) =>
    gapOp<string>("mutation", "savePresetSnapshot", {
      presetId,
      instanceProfile: profile,
      containersJson: snapshotJson,
      isManualOverride,
    }),
  loadPresetSnapshot: (presetId: string, profile: string) =>
    gapOp<{ containers_json: string }>("query", "presetSnapshot", {
      presetId,
      instanceProfile: profile,
    }),
  listAllPresetSnapshots: (profile: string) =>
    gapOp<Array<{
      id: number;
      preset_id: string;
      instance_profile: string;
      snapshot_time: number;
      containers_json: string;
      is_manual_override: boolean;
    }>>("query", "allPresetSnapshots", {
      instanceProfile: profile,
    }),
};

export interface CliInstallStatus {
  status: "app" | "other" | "missing" | string;
  installedPath: string | null;
  bundledPath: string | null;
  targetPath: string;
  translocated: boolean;
  canInstall: boolean;
  version: string;
  manualCommand: string;
  hint: string | null;
}

export const cliInstallApi = {
  getStatus: () => gapOp<CliInstallStatus>("query", "cliInstallStatus"),
  install: () => gapOp<CliInstallStatus>("mutation", "cliInstall"),
};
