<script lang="ts">
  import { onMount } from "svelte";
  import {
    dockerApi,
    type BuildxBuilderInfo,
    type BuildxInspectReport,
  } from "../../lib/api/docker";
  import { globalToast } from "../../lib/globalToast";
  import { t } from "../../lib/i18n.svelte";
  import { confirm } from "../../store/confirm.svelte";

  const PROTECTED_NAMES = new Set(["default", "desktop-linux", "colima"]);

  let builders = $state<BuildxBuilderInfo[]>([]);
  let loading = $state(false);
  let creating = $state(false);
  let busyName = $state<string | null>(null);
  let errorMsg = $state<string | null>(null);

  let inspected = $state<BuildxInspectReport | null>(null);
  let nameInput = $state("");
  let driverInput = $state("docker-container");
  let platformsInput = $state("linux/arm64,linux/amd64");
  let useOnCreate = $state(true);
  let bootstrapOnCreate = $state(false);

  async function refreshBuilders() {
    loading = true;
    errorMsg = null;
    try {
      builders = await dockerApi.buildxList();
    } catch (e) {
      errorMsg = String(e);
    } finally {
      loading = false;
    }
  }

  async function handleCreate() {
    const cleanName = nameInput.trim();
    if (!cleanName) return;
    const platforms = platformsInput
      .split(",")
      .map((s) => s.trim())
      .filter(Boolean);

    creating = true;
    errorMsg = null;
    try {
      const report = await dockerApi.buildxCreate({
        name: cleanName,
        driver: driverInput,
        platforms,
        use: useOnCreate,
        bootstrap: bootstrapOnCreate,
      });
      nameInput = "";
      inspected = report;
      globalToast(
        "success",
        t("images.buildx.created_toast", {
          default: "Created Buildx builder {name}",
          name: report.name,
        }),
      );
      await refreshBuilders();
    } catch (e) {
      errorMsg = String(e);
      globalToast("error", String(e));
    } finally {
      creating = false;
    }
  }

  async function handleUse(name: string) {
    busyName = name;
    errorMsg = null;
    try {
      await dockerApi.buildxUse(name);
      globalToast(
        "success",
        t("images.buildx.activated_toast", {
          default: "Switched active Buildx builder to {name}",
          name,
        }),
      );
      await refreshBuilders();
    } catch (e) {
      errorMsg = String(e);
      globalToast("error", String(e));
    } finally {
      busyName = null;
    }
  }

  async function handleInspect(name: string) {
    if (inspected?.name === name) {
      inspected = null;
      return;
    }
    busyName = name;
    errorMsg = null;
    try {
      inspected = await dockerApi.buildxInspect(name);
    } catch (e) {
      errorMsg = String(e);
      globalToast("error", String(e));
    } finally {
      busyName = null;
    }
  }

  async function handleRemove(b: BuildxBuilderInfo) {
    if (b.isDefault || PROTECTED_NAMES.has(b.name)) return;
    const ok = await confirm({
      title: t("images.buildx.remove_title", { default: "Remove Buildx Builder" }),
      message: t("images.buildx.remove_confirm", {
        default: "Permanently remove Buildx builder '{name}'?",
        name: b.name,
      }),
      variant: "danger",
      confirmText: t("images.buildx.remove_btn", { default: "Remove" }),
    });
    if (!ok) return;

    busyName = b.name;
    errorMsg = null;
    try {
      await dockerApi.buildxRemove(b.name);
      if (inspected?.name === b.name) inspected = null;
      globalToast(
        "success",
        t("images.buildx.removed_toast", {
          default: "Removed Buildx builder {name}",
          name: b.name,
        }),
      );
      await refreshBuilders();
    } catch (e) {
      errorMsg = String(e);
      globalToast("error", String(e));
    } finally {
      busyName = null;
    }
  }

  onMount(() => {
    void refreshBuilders();
  });
</script>

<div class="bx-panel">
  <div class="card bx-create-card">
    <div class="bx-header-row">
      <div>
        <h3 class="bx-title">
          {t("images.buildx.create_heading", { default: "Create Multi-Platform Builder" })}
        </h3>
        <div class="bx-subtitle">
          {t("images.buildx.create_desc", {
            default: "Provision BuildKit builders for multi-arch arm64/amd64 image builds.",
          })}
        </div>
      </div>
      <button type="button" class="btn btn-ghost" disabled={loading} onclick={() => void refreshBuilders()}>
        {loading
          ? t("common.loading", { default: "Loading..." })
          : t("common.refresh", { default: "Refresh" })}
      </button>
    </div>

    <div class="bx-form-grid">
      <label class="bx-field">
        <span class="bx-label">{t("images.buildx.name_label", { default: "Builder Name" })}</span>
        <input
          type="text"
          class="input"
          placeholder="multiarch"
          bind:value={nameInput}
        />
      </label>

      <label class="bx-field">
        <span class="bx-label">{t("images.buildx.driver_label", { default: "Driver" })}</span>
        <select class="input select" bind:value={driverInput}>
          <option value="docker-container">docker-container</option>
          <option value="docker">docker</option>
          <option value="kubernetes">kubernetes</option>
          <option value="remote">remote</option>
        </select>
      </label>

      <label class="bx-field">
        <span class="bx-label">{t("images.buildx.platforms_label", { default: "Platforms" })}</span>
        <input
          type="text"
          class="input"
          placeholder="linux/arm64,linux/amd64"
          bind:value={platformsInput}
        />
      </label>
    </div>

    <div class="bx-form-footer">
      <label class="bx-check">
        <input type="checkbox" class="checkbox" bind:checked={useOnCreate} />
        <span>{t("images.buildx.use_on_create", { default: "Set as active builder" })}</span>
      </label>
      <label class="bx-check">
        <input type="checkbox" class="checkbox" bind:checked={bootstrapOnCreate} />
        <span>{t("images.buildx.bootstrap_on_create", { default: "Bootstrap immediately" })}</span>
      </label>
      <div class="bx-spacer"></div>
      <button
        type="button"
        class="btn btn-primary"
        disabled={creating || !nameInput.trim()}
        onclick={() => void handleCreate()}
      >
        {creating
          ? t("images.buildx.creating", { default: "Creating…" })
          : t("images.buildx.create_btn", { default: "Create Builder" })}
      </button>
    </div>
  </div>

  {#if errorMsg}
    <div class="bx-err" role="alert">{errorMsg}</div>
  {/if}

  {#if builders.length === 0 && !loading}
    <div class="card bx-empty">
      {t("images.buildx.empty", { default: "No Buildx builders detected." })}
    </div>
  {:else}
    <div class="bx-list">
      {#each builders as b (b.name)}
        <div class="card bx-card">
          <div class="bx-card-main">
            <div class="bx-card-info">
              <div class="bx-card-title-row">
                <span class="bx-name">{b.name}</span>
                {#if b.isDefault}
                  <span class="bx-badge bx-badge-active">
                    {t("images.buildx.active_badge", { default: "Active" })}
                  </span>
                {/if}
                {#if b.driver}
                  <span class="bx-badge">{b.driver}</span>
                {/if}
                {#if b.status}
                  <span class="bx-badge">{b.status}</span>
                {/if}
              </div>

              <div class="bx-platforms">
                {#each b.platforms as plat (plat)}
                  <span class="bx-plat-pill">{plat}</span>
                {/each}
              </div>
            </div>

            <div class="bx-card-actions">
              <button
                type="button"
                class="btn btn-ghost"
                disabled={b.isDefault || busyName === b.name}
                onclick={() => void handleUse(b.name)}
              >
                {t("images.buildx.use_btn", { default: "Use" })}
              </button>
              <button
                type="button"
                class="btn btn-ghost"
                disabled={busyName === b.name}
                onclick={() => void handleInspect(b.name)}
              >
                {inspected?.name === b.name
                  ? t("common.hide_details", { default: "Hide details" })
                  : t("common.inspect", { default: "Inspect" })}
              </button>
              <button
                type="button"
                class="btn btn-ghost bx-btn-danger"
                disabled={b.isDefault || PROTECTED_NAMES.has(b.name) || busyName === b.name}
                onclick={() => void handleRemove(b)}
              >
                {t("images.buildx.remove_btn", { default: "Remove" })}
              </button>
            </div>
          </div>

          {#if inspected?.name === b.name}
            <pre class="bx-inspect-pre">{inspected.raw || JSON.stringify(inspected, null, 2)}</pre>
          {/if}
        </div>
      {/each}
    </div>
  {/if}
</div>

<style>
  .bx-panel {
    display: flex;
    flex-direction: column;
    gap: 12px;
  }

  .bx-create-card,
  .bx-card,
  .bx-empty {
    padding: 14px 16px;
  }

  .bx-header-row,
  .bx-card-main,
  .bx-form-footer {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    flex-wrap: wrap;
  }

  .bx-title {
    margin: 0;
    font-size: var(--text-base);
    color: var(--text-primary);
  }

  .bx-subtitle {
    margin-top: 2px;
    font-size: var(--text-xs);
    color: var(--text-muted);
  }

  .bx-form-grid {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(180px, 1fr));
    gap: 10px;
    margin: 12px 0;
  }

  .bx-field {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .bx-label {
    font-size: var(--text-xs);
    color: var(--text-secondary);
  }

  .bx-check {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: var(--text-xs);
    color: var(--text-secondary);
    cursor: pointer;
  }

  .bx-spacer {
    flex: 1;
  }

  .bx-list {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  .bx-card-title-row,
  .bx-platforms,
  .bx-card-actions {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }

  .bx-platforms {
    margin-top: 6px;
  }

  .bx-name {
    font-family: var(--font-mono);
    font-size: var(--text-sm);
    font-weight: 600;
    color: var(--text-primary);
  }

  .bx-badge,
  .bx-plat-pill {
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    padding: 2px 7px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--border-subtle);
    background: var(--bg-primary);
    color: var(--text-secondary);
  }

  .bx-badge-active {
    border-color: var(--accent-green);
    color: var(--accent-green);
  }

  .bx-btn-danger {
    color: var(--accent-red);
  }

  .bx-err {
    padding: 8px 12px;
    border-radius: var(--radius-md);
    border: 1px solid var(--accent-red);
    color: var(--accent-red);
    background: var(--bg-primary);
    font-size: var(--text-xs);
  }

  .bx-inspect-pre {
    margin: 10px 0 0;
    padding: 10px 12px;
    border-radius: var(--radius-md);
    background: var(--bg-app);
    border: 1px solid var(--border-subtle);
    color: var(--text-secondary);
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    overflow-x: auto;
    max-height: 240px;
  }
</style>
