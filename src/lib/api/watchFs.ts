import { call } from "./client";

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
    call<BindMountInfo[]>(
      "detect_container_bind_mounts",
      { containerId },
      "GET",
      "/api/watch-bridges/mounts",
      { containerId },
    ),
  list: () =>
    call<WatchBridgeStatus[]>(
      "list_file_watch_bridges",
      undefined,
      "GET",
      "/api/watch-bridges",
    ),
  start: (containerId: string, hostPath: string, guestPath: string) =>
    call<WatchBridgeStatus>(
      "start_file_watch_bridge",
      { containerId, hostPath, guestPath },
      "POST",
      "/api/watch-bridges/start",
      undefined,
      { containerId, hostPath, guestPath },
    ),
  stop: (bridgeId: string) =>
    call<WatchBridgeStatus>(
      "stop_file_watch_bridge",
      { bridgeId },
      "POST",
      "/api/watch-bridges/stop",
      undefined,
      { bridgeId },
    ),
};

export const containerFsApi = {
  browse: (containerId: string, path: string) =>
    call<ContainerFsEntry[]>(
      "browse_container_fs",
      { containerId, path },
      "GET",
      "/api/container-fs/browse",
      { containerId, path },
    ),
  preview: (containerId: string, path: string) =>
    call<ContainerFilePreview>(
      "preview_container_file",
      { containerId, path },
      "GET",
      "/api/container-fs/preview",
      { containerId, path },
    ),
  openReadOnly: (containerId: string, subpath: string) =>
    call<ReadOnlyFsView>(
      "open_container_fs_readonly",
      { containerId, subpath },
      "POST",
      "/api/container-fs/open",
      undefined,
      { containerId, subpath },
    ),
  cleanupViews: () =>
    call<number>(
      "cleanup_container_fs_views",
      undefined,
      "POST",
      "/api/container-fs/cleanup",
    ),
};
