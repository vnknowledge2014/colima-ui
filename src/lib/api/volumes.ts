import { gapOp } from "./gapClient";
import type { DockerVolume } from "./types";

// ===== Volumes API =====

export const volumesApi = {
  listVolumes: async (): Promise<DockerVolume[]> => {
    const raw = await gapOp<unknown>("query", "volumes");
    if (!raw) return [];
    const items = Array.isArray(raw) ? raw : [];
    return items.map((v: Record<string, unknown>) => ({
      Name: String(v.Name || v.name || ""),
      Driver: String(v.Driver || v.driver || ""),
      Mountpoint: String(v.Mountpoint || v.mountpoint || v.mount_point || ""),
      Scope: String(v.Scope || v.scope || ""),
      Labels: String(v.Labels || v.labels || ""),
    }));
  },

  createVolume: (name: string, driver = "local") =>
    gapOp<string>("mutation", "createVolume", { name, driver }),

  removeVolume: (name: string, force = false) =>
    gapOp<string>("mutation", "removeVolume", { volumeName: name, force }),

  pruneVolumes: () =>
    gapOp<string>("mutation", "pruneVolumes"),

  inspectVolume: (name: string) =>
    gapOp<string>("query", "inspectVolume", { volumeName: name }),
};
