import { gapOp } from "./gapClient";

export type ExternalEngineKind =
  | "docker_desktop"
  | "orb_stack"
  | "podman"
  | "rancher_desktop";

export interface DetectedEngine {
  kind: ExternalEngineKind;
  name: string;
  socket_path: string;
  available: boolean;
  image_count: number;
  volume_count: number;
  container_count: number;
}

export interface MigrationImage {
  id: string;
  repository: string;
  tag: string;
  reference: string;
  size: string;
  created_at: string;
}

export interface MigrationVolume {
  name: string;
  driver: string;
  mountpoint: string;
  scope: string;
}

export interface MigrationInventory {
  engine: DetectedEngine;
  images: MigrationImage[];
  volumes: MigrationVolume[];
}

export interface MigrationPlan {
  source_engine: ExternalEngineKind;
  target_profile: string;
  selected_images: string[];
  selected_volumes: string[];
  dry_run: boolean;
}

export interface MigrationReport {
  migrated_images: string[];
  migrated_volumes: string[];
  skipped: string[];
  errors: string[];
  dry_run: boolean;
  planned_steps?: string[];
}

export const migrationApi = {
  detectEngines: () =>
    gapOp<DetectedEngine[]>("query", "migrationEngines"),
  inspectSource: (socketPath: string) =>
    gapOp<MigrationInventory>("query", "migrationInspect", { socketPath }),
  execute: (plan: MigrationPlan) =>
    gapOp<MigrationReport>(
      "mutation",
      "migrationExecute",
      plan as unknown as Record<string, unknown>,
    ),
};
