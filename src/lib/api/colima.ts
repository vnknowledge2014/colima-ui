import { gapOp } from "./gapClient";
import type { ColimaInstance, InstanceStatus, StartConfig } from "./types";

// ===== Colima API =====

export const colimaApi = {
  listInstances: () =>
    gapOp<ColimaInstance[]>("query", "instances"),

  startInstance: (config: StartConfig) =>
    gapOp<string>("mutation", "startInstance", { config }),

  stopInstance: (profile: string, force = false) =>
    gapOp<string>("mutation", "stopInstance", { profile, force }),

  deleteInstance: (profile: string, force = true) =>
    gapOp<string>("mutation", "deleteInstance", { profile, force }),

  instanceStatus: (profile: string) =>
    gapOp<InstanceStatus>("query", "instanceStatus", { profile }),

  getSshCommand: (profile: string) =>
    gapOp<string[]>("query", "sshCommand", { profile }),

  kubernetesAction: (profile: string, action: string) =>
    gapOp<string>("mutation", "k8sAction", { profile, action }),

  createWorkerNode: (
    masterProfile: string,
    workerProfile: string,
    cpus: number,
    memory: number,
  ) =>
    gapOp<string>("mutation", "createWorkerNode", {
      masterProfile,
      workerProfile,
      cpus,
      memory,
    }),
};
