<script lang="ts" module>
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
</script>

<script lang="ts">
  import { untrack } from "svelte";
  import { call } from "../../lib/api/client";
  import { t } from "../../lib/i18n.svelte";
  import * as Icons from "../Icons.svelte";

  interface Props {
    open?: boolean;
    targetProfile?: string;
    availableProfiles?: string[];
    onClose: () => void;
    onMigrated?: (report: MigrationReport) => void;
    onDetectEngines?: () => Promise<DetectedEngine[]>;
    onInspectSource?: (socketPath: string) => Promise<MigrationInventory>;
    onExecuteMigration?: (plan: MigrationPlan) => Promise<MigrationReport>;
  }

  let {
    open = true,
    targetProfile = "default",
    availableProfiles = [],
    onClose,
    onMigrated,
    onDetectEngines,
    onInspectSource,
    onExecuteMigration,
  }: Props = $props();

  let step = $state<1 | 2 | 3>(1);
  let engines = $state<DetectedEngine[]>([]);
  let detecting = $state(false);
  let selectedSocket = $state("");
  // Initialized from prop when the modal opens; updated by user input afterward.
  // svelte-ignore state_referenced_locally
  let chosenProfile = $state(targetProfile || "default");

  let inspecting = $state(false);
  let inventory = $state<MigrationInventory | null>(null);
  let selectedImages = $state<string[]>([]);
  let selectedVolumes = $state<string[]>([]);

  let previewing = $state(false);
  let dryRunReport = $state<MigrationReport | null>(null);

  let migrating = $state(false);
  let report = $state<MigrationReport | null>(null);
  let errorMsg = $state("");

  const selectedEngine = $derived(
    engines.find((e) => e.socket_path === selectedSocket) ?? null
  );

  const hasSelection = $derived(
    selectedImages.length > 0 || selectedVolumes.length > 0
  );

  const profileChoices = $derived.by(() => {
    const list = availableProfiles.filter((p) => p.trim().length > 0);
    if (list.length === 0) return [];
    return list.includes(chosenProfile) ? list : [chosenProfile, ...list];
  });

  async function detectEngines() {
    detecting = true;
    errorMsg = "";
    try {
      const fn =
        onDetectEngines ??
        (() =>
          call<DetectedEngine[]>(
            "detect_external_engines",
            undefined,
            "GET",
            "/api/migration/engines"
          ));
      const found = await fn();
      engines = found;
      const currentStillValid = found.some(
        (e) => e.socket_path === selectedSocket && e.available
      );
      if (!currentStillValid) {
        const firstAvailable = found.find((e) => e.available);
        selectedSocket = firstAvailable ? firstAvailable.socket_path : "";
      }
    } catch (e) {
      errorMsg = String(e);
      engines = [];
    } finally {
      detecting = false;
    }
  }

  let wasOpen = false;
  $effect(() => {
    if (open && !wasOpen) {
      wasOpen = true;
      untrack(() => {
        step = 1;
        chosenProfile = targetProfile || "default";
        inventory = null;
        selectedImages = [];
        selectedVolumes = [];
        dryRunReport = null;
        report = null;
        errorMsg = "";
        void detectEngines();
      });
    } else if (!open && wasOpen) {
      wasOpen = false;
    }
  });

  async function proceedToSelection() {
    if (!selectedEngine || !selectedEngine.available) return;
    inspecting = true;
    errorMsg = "";
    dryRunReport = null;
    try {
      const fn =
        onInspectSource ??
        ((socketPath: string) =>
          call<MigrationInventory>(
            "inspect_engine_migration_source",
            { socketPath },
            "GET",
            "/api/migration/inspect",
            { socketPath }
          ));
      const inv = await fn(selectedEngine.socket_path);
      inventory = inv;
      selectedImages = inv.images.map((i) => i.reference);
      selectedVolumes = inv.volumes.map((v) => v.name);
      step = 2;
    } catch (e) {
      errorMsg = String(e);
    } finally {
      inspecting = false;
    }
  }

  function toggleImage(reference: string) {
    dryRunReport = null;
    if (selectedImages.includes(reference)) {
      selectedImages = selectedImages.filter((r) => r !== reference);
    } else {
      selectedImages = [...selectedImages, reference];
    }
  }

  function toggleVolume(name: string) {
    dryRunReport = null;
    if (selectedVolumes.includes(name)) {
      selectedVolumes = selectedVolumes.filter((v) => v !== name);
    } else {
      selectedVolumes = [...selectedVolumes, name];
    }
  }

  function toggleAllImages() {
    if (!inventory) return;
    dryRunReport = null;
    if (selectedImages.length === inventory.images.length) {
      selectedImages = [];
    } else {
      selectedImages = inventory.images.map((i) => i.reference);
    }
  }

  function toggleAllVolumes() {
    if (!inventory) return;
    dryRunReport = null;
    if (selectedVolumes.length === inventory.volumes.length) {
      selectedVolumes = [];
    } else {
      selectedVolumes = inventory.volumes.map((v) => v.name);
    }
  }

  function buildPlan(dryRun: boolean): MigrationPlan | null {
    if (!selectedEngine) return null;
    return {
      source_engine: selectedEngine.kind,
      target_profile: chosenProfile.trim() || "default",
      selected_images: [...selectedImages],
      selected_volumes: [...selectedVolumes],
      dry_run: dryRun,
    };
  }

  async function runExecutor(plan: MigrationPlan): Promise<MigrationReport> {
    const fn =
      onExecuteMigration ??
      ((payload: MigrationPlan) =>
        call<MigrationReport>(
          "migrate_from_external_engine",
          { plan: payload },
          "POST",
          "/api/migration/execute",
          undefined,
          payload
        ));
    return fn(plan);
  }

  async function runDryRun() {
    const plan = buildPlan(true);
    if (!plan || !hasSelection) return;
    previewing = true;
    errorMsg = "";
    try {
      dryRunReport = await runExecutor(plan);
    } catch (e) {
      errorMsg = String(e);
      dryRunReport = null;
    } finally {
      previewing = false;
    }
  }

  async function startMigration() {
    const plan = buildPlan(false);
    if (!plan || !hasSelection) return;
    step = 3;
    migrating = true;
    report = null;
    errorMsg = "";
    try {
      const res = await runExecutor(plan);
      report = res;
      onMigrated?.(res);
    } catch (e) {
      errorMsg = String(e);
    } finally {
      migrating = false;
    }
  }
</script>

{#if open}
  <div class="modal-overlay" role="presentation" onclick={onClose}>
    <div
      class="modal migration-modal"
      role="dialog"
      aria-modal="true"
      aria-label={t("migration.title", { default: "Migrate from External Engine" })}
      tabindex="-1"
      onclick={(e) => e.stopPropagation()}
    >
      <div class="modal-header">
        <div>
          <span class="modal-title">
            {t("migration.title", { default: "Migrate from External Engine" })}
          </span>
          <p class="modal-subtitle">
            {t("migration.subtitle", {
              default: "Stream images and volumes into Colima safely without touching your source engine.",
            })}
          </p>
        </div>
        <button
          type="button"
          class="btn btn-ghost btn-icon"
          aria-label={t("migration.close", { default: "Close" })}
          onclick={onClose}
        >
          <span class="icon-box">{@html Icons.Close}</span>
        </button>
      </div>

      <!-- 3-Step Indicator -->
      <div class="stepper" role="tablist" aria-label={t("migration.steps_label", { default: "Migration steps" })}>
        <div class="step-pill" class:active={step === 1} class:completed={step > 1}>
          <span class="step-num">1</span>
          <span>{t("migration.step_detect", { default: "Detect Engine" })}</span>
        </div>
        <div class="step-divider"></div>
        <div class="step-pill" class:active={step === 2} class:completed={step > 2}>
          <span class="step-num">2</span>
          <span>{t("migration.step_select", { default: "Select & Preview" })}</span>
        </div>
        <div class="step-divider"></div>
        <div class="step-pill" class:active={step === 3}>
          <span class="step-num">3</span>
          <span>{t("migration.step_report", { default: "Migrate & Report" })}</span>
        </div>
      </div>

      {#if errorMsg}
        <div class="alert-box alert-error" role="alert">
          <span class="icon-box icon-sm">{@html Icons.Warning}</span>
          <span>{errorMsg}</span>
        </div>
      {/if}

      <div class="wizard-body">
        {#if step === 1}
          <div class="section-row">
            <span class="section-heading">
              {t("migration.detected_engines", { default: "Detected external engines" })}
            </span>
            <button
              type="button"
              class="btn btn-ghost btn-sm"
              disabled={detecting}
              onclick={detectEngines}
            >
              <span class="icon-box icon-sm">{@html Icons.Refresh}</span>
              {detecting
                ? t("migration.scanning", { default: "Scanning…" })
                : t("migration.rescan", { default: "Rescan" })}
            </button>
          </div>

          {#if detecting}
            <div class="empty-panel">
              <span>{t("migration.detecting", { default: "Probing external engine sockets…" })}</span>
            </div>
          {:else if engines.length === 0}
            <div class="empty-panel">
              <span>
                {t("migration.none_detected", {
                  default: "No external container engine sockets found (Docker Desktop, OrbStack, Podman, or Rancher Desktop).",
                })}
              </span>
            </div>
          {:else}
            <div class="engine-list" role="radiogroup" aria-label={t("migration.detected_engines", { default: "Detected external engines" })}>
              {#each engines as engine (engine.socket_path)}
                <button
                  type="button"
                  role="radio"
                  aria-checked={selectedSocket === engine.socket_path}
                  class="engine-card"
                  class:selected={selectedSocket === engine.socket_path}
                  disabled={!engine.available}
                  onclick={() => {
                    selectedSocket = engine.socket_path;
                  }}
                >
                  <div class="engine-card-top">
                    <div class="engine-name-row">
                      <span class="icon-box icon-sm">{@html Icons.Server}</span>
                      <span class="engine-name">{engine.name}</span>
                    </div>
                    <span class="badge {engine.available ? 'badge-running' : 'badge-stopped'}">
                      <span class="badge-dot"></span>
                      {engine.available
                        ? t("migration.available", { default: "Available" })
                        : t("migration.unavailable", { default: "Stopped" })}
                    </span>
                  </div>
                  <div class="engine-socket">{engine.socket_path}</div>
                  {#if engine.available}
                    <div class="engine-counts">
                      <span>{engine.image_count} {t("migration.images_label", { default: "images" })}</span>
                      <span>·</span>
                      <span>{engine.volume_count} {t("migration.volumes_label", { default: "volumes" })}</span>
                      <span>·</span>
                      <span>{engine.container_count} {t("migration.containers_label", { default: "containers" })}</span>
                    </div>
                  {/if}
                </button>
              {/each}
            </div>
          {/if}

          <div class="form-group target-profile-group">
            <label class="form-label" for="migration-target-profile">
              {t("migration.target_profile", { default: "Target Colima profile" })}
            </label>
            {#if profileChoices.length > 0}
              <select
                id="migration-target-profile"
                class="input select"
                bind:value={chosenProfile}
              >
                {#each profileChoices as profile (profile)}
                  <option value={profile}>{profile}</option>
                {/each}
              </select>
            {:else}
              <input
                id="migration-target-profile"
                class="input"
                type="text"
                bind:value={chosenProfile}
                placeholder="default"
              />
            {/if}
          </div>
        {:else if step === 2 && inventory}
          <div class="context-banner">
            <span>
              <strong>{inventory.engine.name}</strong> → Colima (<code>{chosenProfile}</code>)
            </span>
            <span class="readonly-pill">
              {t("migration.readonly_guarantee", { default: "Source mounted read-only (:ro)" })}
            </span>
          </div>

          <div class="resource-grid">
            <div class="resource-box">
              <div class="resource-box-header">
                <div class="resource-box-title">
                  <span class="icon-box icon-sm">{@html Icons.Image}</span>
                  <span>
                    {t("migration.select_images", { default: "Images" })}
                    ({selectedImages.length}/{inventory.images.length})
                  </span>
                </div>
                {#if inventory.images.length > 0}
                  <button type="button" class="link-btn" onclick={toggleAllImages}>
                    {selectedImages.length === inventory.images.length
                      ? t("migration.deselect_all", { default: "Deselect all" })
                      : t("migration.select_all", { default: "Select all" })}
                  </button>
                {/if}
              </div>

              {#if inventory.images.length === 0}
                <p class="empty-mini">
                  {t("migration.no_images", { default: "No images found on source engine." })}
                </p>
              {:else}
                <div class="check-list">
                  {#each inventory.images as img (img.reference)}
                    <label class="check-row">
                      <input
                        type="checkbox"
                        class="checkbox"
                        checked={selectedImages.includes(img.reference)}
                        onchange={() => toggleImage(img.reference)}
                      />
                      <span class="check-main">{img.reference}</span>
                      <span class="check-meta">{img.size}</span>
                    </label>
                  {/each}
                </div>
              {/if}
            </div>

            <div class="resource-box">
              <div class="resource-box-header">
                <div class="resource-box-title">
                  <span class="icon-box icon-sm">{@html Icons.Volume}</span>
                  <span>
                    {t("migration.select_volumes", { default: "Volumes" })}
                    ({selectedVolumes.length}/{inventory.volumes.length})
                  </span>
                </div>
                {#if inventory.volumes.length > 0}
                  <button type="button" class="link-btn" onclick={toggleAllVolumes}>
                    {selectedVolumes.length === inventory.volumes.length
                      ? t("migration.deselect_all", { default: "Deselect all" })
                      : t("migration.select_all", { default: "Select all" })}
                  </button>
                {/if}
              </div>

              {#if inventory.volumes.length === 0}
                <p class="empty-mini">
                  {t("migration.no_volumes", { default: "No volumes found on source engine." })}
                </p>
              {:else}
                <div class="check-list">
                  {#each inventory.volumes as vol (vol.name)}
                    <label class="check-row">
                      <input
                        type="checkbox"
                        class="checkbox"
                        checked={selectedVolumes.includes(vol.name)}
                        onchange={() => toggleVolume(vol.name)}
                      />
                      <span class="check-main">{vol.name}</span>
                      <span class="check-meta">{vol.driver || "local"}</span>
                    </label>
                  {/each}
                </div>
              {/if}
            </div>
          </div>

          {#if dryRunReport}
            <div class="preview-card" data-testid="dry-run-preview">
              <div class="preview-header">
                <span class="badge badge-starting">
                  {t("migration.dry_run_badge", { default: "DRY RUN PREVIEW" })}
                </span>
                <span class="preview-summary">
                  {dryRunReport.migrated_images.length} {t("migration.images_label", { default: "images" })},
                  {dryRunReport.migrated_volumes.length} {t("migration.volumes_label", { default: "volumes" })}
                </span>
              </div>
              {#if dryRunReport.planned_steps && dryRunReport.planned_steps.length > 0}
                <pre class="preview-commands">{dryRunReport.planned_steps.join("\n")}</pre>
              {/if}
              {#if dryRunReport.skipped.length > 0}
                <div class="preview-skipped">
                  {t("migration.skipped_label", { default: "Skipped" })}: {dryRunReport.skipped.join(", ")}
                </div>
              {/if}
            </div>
          {/if}
        {:else if step === 3}
          {#if migrating}
            <div class="empty-panel">
              <span>
                {t("migration.migrating_progress", {
                  default: "Streaming selected images and volumes into Colima…",
                })}
              </span>
            </div>
          {:else if report}
            <div class="report-banner" class:has-errors={report.errors.length > 0}>
              <span class="icon-box icon-sm">
                {@html report.errors.length > 0 ? Icons.Warning : Icons.Check}
              </span>
              <span>
                {report.errors.length > 0
                  ? t("migration.completed_with_errors", {
                      default: "Migration completed with errors",
                    })
                  : t("migration.completed_success", {
                      default: "Migration completed successfully",
                    })}
              </span>
            </div>

            <div class="report-stats">
              <div class="stat-tile">
                <span class="stat-val">{report.migrated_images.length}</span>
                <span class="stat-lbl">{t("migration.migrated_images", { default: "Images migrated" })}</span>
              </div>
              <div class="stat-tile">
                <span class="stat-val">{report.migrated_volumes.length}</span>
                <span class="stat-lbl">{t("migration.migrated_volumes", { default: "Volumes migrated" })}</span>
              </div>
              <div class="stat-tile">
                <span class="stat-val">{report.skipped.length}</span>
                <span class="stat-lbl">{t("migration.skipped_label", { default: "Skipped" })}</span>
              </div>
              <div class="stat-tile">
                <span class="stat-val">{report.errors.length}</span>
                <span class="stat-lbl">{t("migration.errors_label", { default: "Errors" })}</span>
              </div>
            </div>

            <div class="uid-note" data-testid="uid-gid-note">
              {t("migration.uid_gid_note", {
                default:
                  "Volume ownership (uid/gid) and POSIX permissions were preserved via --numeric-owner tar streaming from read-only (:ro) source mounts.",
              })}
            </div>

            {#if report.errors.length > 0}
              <div class="report-list report-errors">
                {#each report.errors as err (err)}
                  <div class="report-item">{err}</div>
                {/each}
              </div>
            {/if}
          {/if}
        {/if}
      </div>

      <div class="modal-footer">
        {#if step === 1}
          <button type="button" class="btn btn-ghost" onclick={onClose}>
            {t("migration.cancel", { default: "Cancel" })}
          </button>
          <button
            type="button"
            class="btn btn-primary"
            disabled={!selectedEngine || !selectedEngine.available || inspecting}
            onclick={proceedToSelection}
          >
            {inspecting
              ? t("migration.inspecting", { default: "Inspecting…" })
              : t("migration.next", { default: "Next" })}
          </button>
        {:else if step === 2}
          <button
            type="button"
            class="btn btn-ghost"
            disabled={previewing || migrating}
            onclick={() => {
              step = 1;
              errorMsg = "";
            }}
          >
            {t("migration.back", { default: "Back" })}
          </button>
          <button type="button" class="btn btn-ghost" onclick={onClose}>
            {t("migration.cancel", { default: "Cancel" })}
          </button>
          <button
            type="button"
            class="btn btn-ghost"
            disabled={!hasSelection || previewing || migrating}
            onclick={runDryRun}
          >
            {previewing
              ? t("migration.previewing", { default: "Previewing…" })
              : t("migration.preview_dry_run", { default: "Preview Dry Run" })}
          </button>
          <button
            type="button"
            class="btn btn-primary"
            disabled={!hasSelection || previewing || migrating}
            onclick={startMigration}
          >
            {t("migration.start_migration", { default: "Start Migration" })}
          </button>
        {:else}
          <button
            type="button"
            class="btn btn-primary"
            disabled={migrating}
            onclick={onClose}
          >
            {t("migration.done", { default: "Done" })}
          </button>
        {/if}
      </div>
    </div>
  </div>
{/if}

<style>
  .migration-modal {
    width: min(680px, 94vw);
  }

  .modal-subtitle {
    margin: 4px 0 0;
    font-size: var(--text-xs);
    color: var(--text-secondary);
  }

  .icon-box {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 16px;
    height: 16px;
    flex-shrink: 0;
  }

  .icon-box.icon-sm {
    width: 14px;
    height: 14px;
  }

  .icon-box :global(svg) {
    width: 100%;
    height: 100%;
  }

  .stepper {
    display: flex;
    align-items: center;
    gap: 8px;
    margin-bottom: 16px;
    padding: 10px 12px;
    background: var(--surface-inset);
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-md);
  }

  .step-pill {
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: var(--text-xs);
    color: var(--text-muted);
    font-weight: 500;
    white-space: nowrap;
  }

  .step-pill.active {
    color: var(--text-primary);
    font-weight: 600;
  }

  .step-pill.completed {
    color: var(--accent-green);
  }

  .step-num {
    width: 20px;
    height: 20px;
    border-radius: var(--radius-full);
    display: inline-flex;
    align-items: center;
    justify-content: center;
    font-size: var(--text-xs);
    background: var(--bg-secondary);
    border: 1px solid var(--border-primary);
  }

  .step-pill.active .step-num {
    background: var(--surface-selected);
    border-color: var(--accent-blue);
    color: var(--accent-blue);
  }

  .step-pill.completed .step-num {
    border-color: var(--accent-green);
    color: var(--accent-green);
  }

  .step-divider {
    flex: 1;
    height: 1px;
    background: var(--border-subtle);
    min-width: 12px;
  }

  .wizard-body {
    display: flex;
    flex-direction: column;
    gap: 14px;
  }

  .section-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
  }

  .section-heading {
    font-size: var(--text-sm);
    font-weight: 600;
    color: var(--text-primary);
  }

  .btn-sm {
    padding: 4px 10px;
    font-size: var(--text-xs);
  }

  .empty-panel {
    padding: 20px;
    border-radius: var(--radius-md);
    border: 1px dashed var(--border-primary);
    background: var(--surface-inset);
    color: var(--text-secondary);
    font-size: var(--text-sm);
    text-align: center;
  }

  .engine-list {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .engine-card {
    text-align: left;
    padding: 12px 14px;
    border-radius: var(--radius-md);
    border: 1px solid var(--border-primary);
    background: var(--bg-secondary);
    color: var(--text-primary);
    cursor: pointer;
    transition: border-color var(--transition-fast), background var(--transition-fast);
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-family: var(--font-sans);
  }

  .engine-card:hover:not(:disabled) {
    border-color: var(--border-accent);
    background: var(--bg-card-hover);
  }

  .engine-card.selected {
    border-color: var(--border-selected);
    background: var(--surface-selected);
  }

  .engine-card:disabled {
    opacity: 0.55;
    cursor: not-allowed;
  }

  .engine-card-top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
  }

  .engine-name-row {
    display: flex;
    align-items: center;
    gap: 8px;
    font-weight: 600;
    font-size: var(--text-sm);
  }

  .engine-socket {
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    color: var(--text-muted);
    word-break: break-all;
  }

  .engine-counts {
    display: flex;
    gap: 8px;
    font-size: var(--text-xs);
    color: var(--text-secondary);
    margin-top: 2px;
  }

  .target-profile-group {
    margin-bottom: 0;
  }

  .context-banner {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    flex-wrap: wrap;
    padding: 8px 12px;
    border-radius: var(--radius-md);
    background: var(--surface-inset);
    border: 1px solid var(--border-subtle);
    font-size: var(--text-xs);
    color: var(--text-secondary);
  }

  .context-banner code {
    font-family: var(--font-mono);
    color: var(--text-primary);
  }

  .readonly-pill {
    color: var(--accent-green);
    font-weight: 500;
  }

  .resource-grid {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(260px, 1fr));
    gap: 12px;
  }

  .resource-box {
    border: 1px solid var(--border-primary);
    border-radius: var(--radius-md);
    background: var(--surface-inset);
    padding: 10px 12px;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .resource-box-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
  }

  .resource-box-title {
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: var(--text-xs);
    font-weight: 600;
    color: var(--text-primary);
  }

  .link-btn {
    background: transparent;
    border: none;
    color: var(--accent-blue);
    font-size: var(--text-xs);
    cursor: pointer;
    padding: 0;
    font-family: var(--font-sans);
  }

  .check-list {
    display: flex;
    flex-direction: column;
    gap: 6px;
    max-height: 180px;
    overflow-y: auto;
  }

  .check-row {
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: var(--text-xs);
    color: var(--text-primary);
    cursor: pointer;
    padding: 4px 6px;
    border-radius: var(--radius-sm);
  }

  .check-row:hover {
    background: var(--surface-hover);
  }

  .check-main {
    flex: 1;
    min-width: 0;
    font-family: var(--font-mono);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .check-meta {
    color: var(--text-muted);
    flex-shrink: 0;
  }

  .empty-mini {
    margin: 0;
    font-size: var(--text-xs);
    color: var(--text-muted);
  }

  .preview-card {
    border: 1px solid var(--border-accent);
    background: var(--bg-secondary);
    border-radius: var(--radius-md);
    padding: 10px 12px;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .preview-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
  }

  .preview-summary {
    font-size: var(--text-xs);
    color: var(--text-secondary);
  }

  .preview-commands {
    margin: 0;
    padding: 8px;
    border-radius: var(--radius-sm);
    background: var(--surface-inset);
    color: var(--text-secondary);
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    max-height: 120px;
    overflow: auto;
    white-space: pre-wrap;
    word-break: break-all;
  }

  .preview-skipped {
    font-size: var(--text-xs);
    color: var(--accent-yellow);
  }

  .alert-box {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 10px 12px;
    border-radius: var(--radius-md);
    font-size: var(--text-xs);
    margin-bottom: 12px;
  }

  .alert-error {
    border: 1px solid var(--accent-red);
    background: var(--surface-sunken);
    color: var(--accent-red);
  }

  .report-banner {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 10px 12px;
    border-radius: var(--radius-md);
    border: 1px solid var(--accent-green);
    color: var(--accent-green);
    font-size: var(--text-sm);
    font-weight: 600;
    background: var(--surface-inset);
  }

  .report-banner.has-errors {
    border-color: var(--accent-yellow);
    color: var(--accent-yellow);
  }

  .report-stats {
    display: grid;
    grid-template-columns: repeat(4, minmax(0, 1fr));
    gap: 8px;
  }

  .stat-tile {
    padding: 10px;
    border-radius: var(--radius-md);
    border: 1px solid var(--border-subtle);
    background: var(--surface-inset);
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .stat-val {
    font-size: var(--text-base);
    font-weight: 700;
    color: var(--text-primary);
  }

  .stat-lbl {
    font-size: var(--text-xs);
    color: var(--text-muted);
  }

  .uid-note {
    padding: 10px 12px;
    border-radius: var(--radius-md);
    border: 1px solid var(--border-accent);
    background: var(--surface-selected);
    color: var(--text-primary);
    font-size: var(--text-xs);
    line-height: 1.5;
  }

  .report-list {
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-size: var(--text-xs);
    font-family: var(--font-mono);
  }

  .report-errors {
    color: var(--accent-red);
  }
</style>
