<script lang="ts">
  import { onMount } from "svelte";
  import SettingsSection from "./SettingsSection.svelte";
  import Icon from "../Icon.svelte";
  import { globalToast } from "../../lib/globalToast";
  import { t } from "../../lib/i18n.svelte";
  import { CONTAINER_MODES, type ContainerMode } from "../../lib/api/containerModes";
  import {
    clearContainerModeSuggestion,
    containerModeState,
    loadContainerModes,
    resetContainerModeSnapshot,
    suggestContainerModeProfiles,
    togglePinContainer,
    updateContainerModeConfig,
  } from "../../store/containerModes.svelte";

  const overview = $derived(containerModeState.overview);
  const suggesting = $derived(containerModeState.suggesting);
  const suggestion = $derived(containerModeState.lastSuggestion);

  let pinInput = $state("");

  onMount(() => {
    void loadContainerModes("default");
  });

  function modeLabel(mode: ContainerMode): string {
    if (mode === "minimum") return t("modes.minimum", { default: "Minimum" });
    if (mode === "maximum") return t("modes.maximum", { default: "Maximum" });
    return t("modes.normal", { default: "Normal" });
  }

  async function handleSuggest() {
    const res = await suggestContainerModeProfiles({ useAi: true, apply: false }, "default");
    if (!res) {
      globalToast(
        "error",
        containerModeState.error ||
          t("modes.suggest_failed", { default: "Failed to generate hardware suggestions" }),
      );
    }
  }

  async function handleApplySuggestion() {
    if (!suggestion) return;
    const vmProfiles: Partial<Record<ContainerMode, { cpu: number; memoryGib: number }>> = {};
    for (const m of CONTAINER_MODES) {
      const rec = suggestion.modes[m];
      if (rec) vmProfiles[m] = { cpu: rec.cpu, memoryGib: rec.memoryGib };
    }
    const updated = await updateContainerModeConfig(
      { linkVmResources: true, vmProfiles },
      "default",
    );
    if (updated) {
      clearContainerModeSuggestion();
      globalToast(
        "success",
        t("modes.suggestion_applied", {
          default: "Applied suggested VM profiles and enabled VM linking",
        }),
      );
    }
  }

  async function updateVmField(mode: ContainerMode, field: "cpu" | "memoryGib", raw: string) {
    if (!overview) return;
    const summary = overview.modes.find((m) => m.mode === mode);
    if (!summary) return;
    const val = Math.max(field === "cpu" ? 1 : 2, Number.parseInt(raw, 10) || (field === "cpu" ? 1 : 2));
    await updateContainerModeConfig({
      vmProfiles: {
        [mode]: {
          ...summary.vmProfile,
          [field]: val,
        },
      },
    });
  }

  async function addPinned() {
    const clean = pinInput.trim().replace(/^\/+/, "");
    if (!clean) return;
    const current = overview?.pinnedContainers ?? [];
    if (!current.includes(clean)) {
      await updateContainerModeConfig({ pinnedContainers: [...current, clean] });
    }
    pinInput = "";
  }
</script>

<SettingsSection
  title={t("modes.settings_title", { default: "Container Modes (Minimum / Normal / Maximum)" })}
  description={t("modes.settings_desc", {
    default: "Remember the last running containers for each mode so switching brings back exactly what you last used.",
  })}
  icon="Container"
>
  {#if !overview}
    <div style="font-size: var(--text-xs); color: var(--text-muted);">
      {t("modes.loading", { default: "Loading container modes…" })}
    </div>
  {:else}
    <div class="cms-stack">
      <div class="cms-hw-strip">
        <div class="cms-hw-info">
          {#if overview.hostCpu && overview.hostMemoryGib}
            <span>
              <strong>{t("modes.host_label", { default: "Host" })}:</strong>
              <span class="mono">
                {overview.hostCpu} CPU · {overview.hostMemoryGib} GiB RAM
                {#if overview.hostDiskFreeGib} · {overview.hostDiskFreeGib} GiB free{/if}
                {#if overview.hostArch} ({overview.hostArch}){/if}
              </span>
            </span>
          {/if}
          {#if overview.currentVmCpu && overview.currentVmMemoryGib}
            <span class="cms-hw-sep" aria-hidden="true">|</span>
            <span>
              <strong>{t("modes.active_vm_label", { default: "Active VM" })}:</strong>
              <span class="mono">{overview.currentVmCpu}C / {overview.currentVmMemoryGib}G</span>
            </span>
          {/if}
        </div>
        <button
          type="button"
          class="btn btn-primary btn-sm"
          disabled={suggesting}
          onclick={() => void handleSuggest()}
        >
          <Icon name="Robot" size={12} />
          {suggesting
            ? t("modes.suggesting", { default: "Analyzing…" })
            : t("modes.ai_suggest_btn", { default: "AI Suggest by Hardware" })}
        </button>
      </div>

      {#if suggestion}
        <div class="cms-sug-card" data-testid="settings-mode-ai-suggestion">
          <div class="cms-sug-head">
            <strong>{t("modes.suggestion_title", { default: "Recommended VM Profiles" })}</strong>
            <span class="badge">
              {suggestion.model ? `${suggestion.source} · ${suggestion.model}` : suggestion.source}
            </span>
          </div>
          <p class="cms-row-desc">{suggestion.summary}</p>
          {#if suggestion.fallbackReason}
            <p class="cms-sug-fallback">{suggestion.fallbackReason}</p>
          {/if}
          <div class="cms-grid">
            {#each CONTAINER_MODES as mode (mode)}
              {const rec = $derived(suggestion.modes[mode])}
              {#if rec}
                <div class="cms-sug-item">
                  <div class="cms-card-head">
                    <strong>{modeLabel(mode)}</strong>
                    <span class="mono">{rec.cpu}C / {rec.memoryGib}G</span>
                  </div>
                  <div class="cms-row-desc">{rec.rationale}</div>
                </div>
              {/if}
            {/each}
          </div>
          <div class="cms-sug-actions">
            <button type="button" class="btn btn-ghost btn-sm" onclick={() => clearContainerModeSuggestion()}>
              {t("common.dismiss", { default: "Dismiss" })}
            </button>
            <button type="button" class="btn btn-primary btn-sm" onclick={() => void handleApplySuggestion()}>
              {t("modes.apply_link_vm", { default: "Apply & Link VM" })}
            </button>
          </div>
        </div>
      {/if}

      <label class="cms-toggle-row">
        <div>
          <div class="cms-row-title">{t("modes.auto_save_title", { default: "Auto-save last used containers" })}</div>
          <div class="cms-row-desc">{t("modes.auto_save_desc", { default: "Save running containers automatically before switching modes and after lifecycle actions." })}</div>
        </div>
        <input
          type="checkbox"
          class="checkbox"
          checked={overview.autoSave}
          onchange={(e) => void updateContainerModeConfig({ autoSave: e.currentTarget.checked })}
        />
      </label>

      <label class="cms-toggle-row">
        <div>
          <div class="cms-row-title">{t("modes.confirm_title_opt", { default: "Confirm diff before switching" })}</div>
          <div class="cms-row-desc">{t("modes.confirm_desc_opt", { default: "Preview Will Start / Will Stop / Stay Running before every mode change." })}</div>
        </div>
        <input
          type="checkbox"
          class="checkbox"
          checked={overview.confirmBeforeSwitch}
          onchange={(e) => void updateContainerModeConfig({ confirmBeforeSwitch: e.currentTarget.checked })}
        />
      </label>

      <label class="cms-toggle-row">
        <div>
          <div class="cms-row-title">{t("modes.link_vm_title", { default: "Link VM CPU & RAM to modes" })}</div>
          <div class="cms-row-desc">{t("modes.link_vm_desc", { default: "Optional: update colima.yaml CPU/RAM targets when switching modes (preserves unmanaged fields)." })}</div>
        </div>
        <input
          type="checkbox"
          class="checkbox"
          checked={overview.linkVmResources}
          onchange={(e) => void updateContainerModeConfig({ linkVmResources: e.currentTarget.checked })}
        />
      </label>

      {#if overview.linkVmResources}
        <label class="cms-toggle-row cms-indented">
          <div>
            <div class="cms-row-title">{t("modes.auto_restart_vm_title", { default: "Auto-restart VM when CPU/RAM changes" })}</div>
            <div class="cms-row-desc">{t("modes.auto_restart_vm_desc", { default: "Off by default so active SSH/container sessions aren't interrupted unexpectedly." })}</div>
          </div>
          <input
            type="checkbox"
            class="checkbox"
            checked={overview.autoRestartVm}
            onchange={(e) => void updateContainerModeConfig({ autoRestartVm: e.currentTarget.checked })}
          />
        </label>
      {/if}

      <div class="cms-grid">
        {#each CONTAINER_MODES as mode (mode)}
          {const snap = $derived(overview.modes.find((m) => m.mode === mode))}
          {#if snap}
            <div class={["cms-mode-card", { active: overview.activeMode === mode }]}>
              <div class="cms-card-head">
                <strong>{modeLabel(mode)}</strong>
                <span class="badge">{snap.initialized ? `${snap.savedCount}` : t("modes.uninit_short", { default: "Empty" })}</span>
              </div>
              {#if overview.linkVmResources}
                <div class="cms-vm-inputs">
                  <label>
                    <span>CPU</span>
                    <input
                      type="number"
                      min="1"
                      class="input"
                      value={snap.vmProfile.cpu}
                      onchange={(e) => void updateVmField(mode, "cpu", e.currentTarget.value)}
                    />
                  </label>
                  <label>
                    <span>RAM (GiB)</span>
                    <input
                      type="number"
                      min="2"
                      class="input"
                      value={snap.vmProfile.memoryGib}
                      onchange={(e) => void updateVmField(mode, "memoryGib", e.currentTarget.value)}
                    />
                  </label>
                </div>
              {/if}
              <button
                type="button"
                class="btn btn-ghost btn-sm"
                onclick={async () => {
                  await resetContainerModeSnapshot(mode);
                  globalToast("info", t("modes.reset_done", { default: "Reset {mode} snapshot", mode: modeLabel(mode) }));
                }}
              >
                {t("modes.reset_mode", { default: "Reset mode" })}
              </button>
            </div>
          {/if}
        {/each}
      </div>

      <div class="cms-pins">
        <div class="cms-row-title">{t("modes.pinned_title", { default: "Pinned Containers (never stopped on switch)" })}</div>
        <div class="cms-pin-input-row">
          <input
            type="text"
            class="input"
            bind:value={pinInput}
            placeholder={t("modes.pin_placeholder", { default: "Container name (e.g. traefik)" })}
            onkeydown={(e) => { if (e.key === "Enter") void addPinned(); }}
          />
          <button type="button" class="btn btn-ghost" onclick={() => void addPinned()}>
            {t("modes.pin", { default: "Pin" })}
          </button>
        </div>
        {#if overview.pinnedContainers.length > 0}
          <div class="cms-pin-chips">
            {#each overview.pinnedContainers as name (name)}
              <span class="cms-pin-chip">
                {name}
                <button type="button" aria-label="Unpin {name}" onclick={() => void togglePinContainer(name)}>×</button>
              </span>
            {/each}
          </div>
        {/if}
      </div>
    </div>
  {/if}
</SettingsSection>

<style>
  .cms-stack {
    display: flex;
    flex-direction: column;
    gap: 14px;
  }
  .cms-hw-strip {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    flex-wrap: wrap;
    padding: 10px 12px;
    border-radius: var(--radius-md);
    background: var(--bg-primary);
    border: 1px solid var(--border-subtle);
    font-size: var(--text-xs);
    color: var(--text-secondary);
  }
  .cms-hw-info {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }
  .cms-hw-sep {
    color: var(--text-muted);
  }
  .cms-sug-card {
    padding: 12px;
    border-radius: var(--radius-md);
    background: var(--bg-primary);
    border: 1px solid color-mix(in srgb, var(--accent-blue) 45%, transparent);
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .cms-sug-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    font-size: var(--text-sm);
    flex-wrap: wrap;
  }
  .cms-sug-fallback {
    margin: 0;
    font-size: var(--text-xs);
    color: var(--accent-yellow);
  }
  .cms-sug-item {
    padding: 8px 10px;
    border-radius: var(--radius-sm);
    background: var(--bg-secondary);
    border: 1px solid var(--border-subtle);
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .cms-sug-actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
  }
  .cms-toggle-row {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 14px;
    padding-bottom: 10px;
    border-bottom: 1px solid var(--border-subtle);
    cursor: pointer;
  }
  .cms-indented {
    padding-left: 16px;
  }
  .cms-row-title {
    font-weight: 500;
    font-size: var(--text-sm);
    color: var(--text-primary);
  }
  .cms-row-desc {
    font-size: var(--text-xs);
    color: var(--text-secondary);
    margin-top: 2px;
  }
  .cms-grid {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(170px, 1fr));
    gap: 10px;
  }
  .cms-mode-card {
    padding: 10px 12px;
    border-radius: var(--radius-md);
    background: var(--bg-primary);
    border: 1px solid var(--border-subtle);
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .cms-mode-card.active {
    border-color: var(--accent-blue);
  }
  .cms-card-head {
    display: flex;
    justify-content: space-between;
    align-items: center;
    font-size: var(--text-sm);
  }
  .cms-vm-inputs {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 6px;
    font-size: var(--text-xs);
    color: var(--text-muted);
  }
  .cms-vm-inputs label {
    display: flex;
    flex-direction: column;
    gap: 3px;
  }
  .cms-pins {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .cms-pin-input-row {
    display: flex;
    gap: 8px;
  }
  .cms-pin-chips {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  .cms-pin-chip {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 3px 8px;
    border-radius: 999px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-primary);
    font-size: var(--text-xs);
    font-family: var(--font-mono);
  }
  .cms-pin-chip button {
    border: none;
    background: transparent;
    color: var(--text-muted);
    cursor: pointer;
    padding: 0 2px;
  }
</style>
