import { invokeThinShell } from "./client";
import { gapOp } from "./gapClient";

export interface BindMountInfo {
  containerId: string;
  containerName: string;
  hostPath: string;
  guestPath: string;
  rw: boolean;
}

export interface WatchBridgeStatus {
  id: string;
  containerId: string;
  containerName: string;
  hostPath: string;
  guestPath: string;
  running: boolean;
  eventsSynced: number;
  lastEventAt?: string | null;
  ignoredPatterns: string[];
}

export interface ContainerFsEntry {
  name: string;
  path: string;
  isDir: boolean;
  isSymlink: boolean;
  size: number;
  mode: string;
  modified: string;
}

export interface ContainerFilePreview {
  path: string;
  content: string;
  truncated: boolean;
  isBinary: boolean;
  sizeBytes: number;
}

export interface ReadOnlyFsView {
  containerId: string;
  subpath: string;
  hostDir: string;
  fileCount: number;
  totalBytes: number;
  opened: boolean;
}

export const watchBridgeApi = {
  detectMounts: (containerId: string) =>
    gapOp<BindMountInfo[]>("query", "watchMounts", { containerId }),
  list: () =>
    gapOp<WatchBridgeStatus[]>("query", "watchList"),
  start: (containerId: string, hostPath: string, guestPath: string) =>
    gapOp<WatchBridgeStatus>("mutation", "watchStart", {
      containerId,
      hostPath,
      guestPath,
    }),
  stop: (bridgeId: string) =>
    gapOp<WatchBridgeStatus>("mutation", "watchStop", { bridgeId }),
};

export const containerFsApi = {
  browse: (containerId: string, path: string) =>
    gapOp<ContainerFsEntry[]>("query", "containerFsBrowse", { containerId, path }),
  preview: (containerId: string, path: string) =>
    gapOp<ContainerFilePreview>("query", "containerFsPreview", { containerId, path }),
  openReadOnly: (containerId: string, subpath: string) =>
    invokeThinShell<ReadOnlyFsView>("open_container_fs_readonly", {
      containerId,
      subpath,
    }),
  cleanupViews: () =>
    gapOp<number>("mutation", "containerFsCleanup"),
};
