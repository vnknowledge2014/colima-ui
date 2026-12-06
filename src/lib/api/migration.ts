import { call } from "./client";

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
    call<DetectedEngine[]>("detect_external_engines", undefined, "GET", "/api/migration/engines"),
  inspectSource: (socketPath: string) =>
    call<MigrationInventory>(
      "inspect_engine_migration_source",
      { socketPath },
      "GET",
      "/api/migration/inspect",
      { socketPath },
    ),
  execute: (plan: MigrationPlan) =>
    call<MigrationReport>(
      "migrate_from_external_engine",
      { plan },
      "POST",
      "/api/migration/execute",
      undefined,
      plan,
    ),
};
