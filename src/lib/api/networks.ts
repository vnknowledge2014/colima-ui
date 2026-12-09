import { gapOp } from "./gapClient";
import type { DockerNetwork } from "./types";

// ===== Networks API =====

export const networksApi = {
  listNetworks: async (): Promise<DockerNetwork[]> => {
    const raw = await gapOp<unknown>("query", "networks");
    if (!raw) return [];
    const items = Array.isArray(raw) ? raw : [];
    return items.map((v: Record<string, unknown>) => ({
      Id: String(v.Id || v.id || v.ID || ""),
      Name: String(v.Name || v.name || ""),
      Driver: String(v.Driver || v.driver || ""),
      Scope: String(v.Scope || v.scope || ""),
      Ipv6: String(v.Ipv6 || v.ipv6 || v.IPv6 || ""),
      Internal: String(v.Internal || v.internal || ""),
      Labels: String(v.Labels || v.labels || ""),
    }));
  },

  createNetwork: (name: string, driver = "bridge", subnet = "") =>
    gapOp<string>("mutation", "createNetwork", { name, driver, subnet }),

  removeNetwork: (name: string) =>
    gapOp<string>("mutation", "removeNetwork", { networkId: name }),

  inspectNetwork: (name: string) =>
    gapOp<string>("query", "inspectNetwork", { networkId: name }),

  pruneNetworks: () =>
    gapOp<string>("mutation", "pruneNetworks"),
};
