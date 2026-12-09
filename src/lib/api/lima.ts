import { gapOp } from "./gapClient";

// ===== Lima API =====

export interface LimaInstance {
  name: string;
  status: string;
  arch: string;
  cpus: string;
  memory: string;
  disk: string;
  dir: string;
}

export const limaApi = {
  list: async (): Promise<LimaInstance[]> => {
    const raw = await gapOp<unknown>("query", "limaList");
    if (!raw) return [];
    const toInstance = (v: Record<string, unknown>): LimaInstance => ({
      name: String(v.name || ""),
      status: String(v.status || "Unknown"),
      arch: String(v.arch || ""),
      cpus: String(v.cpus || 0),
      memory: v.memory ? (typeof v.memory === "number" ? formatLimaBytes(v.memory) : String(v.memory)) : "0",
      disk: v.disk ? (typeof v.disk === "number" ? formatLimaBytes(v.disk) : String(v.disk)) : "0",
      dir: String(v.dir || ""),
    });
    if (Array.isArray(raw)) return raw.map((item) => toInstance(item as Record<string, unknown>));
    if (typeof raw !== "string") return [];
    if (!raw.trim()) return [];
    try {
      return raw
        .split("\n")
        .filter((l: string) => l.trim())
        .map((l: string) => {
          const v = JSON.parse(l) as Record<string, unknown>;
          return toInstance(v);
        });
    } catch {
      return [];
    }
  },
  start: (name: string) =>
    gapOp<string>("mutation", "limaStart", { name }),
  stop: (name: string) =>
    gapOp<string>("mutation", "limaStop", { name }),
  delete: (name: string, force = false) =>
    gapOp<string>("mutation", "limaDelete", { name, force }),
  info: () =>
    gapOp<string>("query", "limaInfo", { name: "" }),
  shell: (name: string, command: string) =>
    gapOp<string>("mutation", "limaShell", { name, command }),
  templates: () =>
    gapOp<string>("query", "limaTemplates"),
  create: (config: { name: string; cpus?: number; memory?: number; disk?: number; template?: string }) =>
    gapOp<string>("mutation", "limaCreate", {
      name: config.name,
      cpus: config.cpus ?? 2,
      memory: config.memory ?? 2,
      disk: config.disk ?? 60,
      template: config.template ?? "",
    }),
};

function formatLimaBytes(bytes: number): string {
  if (bytes >= 1073741824) return `${Math.round(bytes / 1073741824)} GiB`;
  if (bytes >= 1048576) return `${Math.round(bytes / 1048576)} MiB`;
  return `${bytes} B`;
}
