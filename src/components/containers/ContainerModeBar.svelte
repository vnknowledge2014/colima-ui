<script lang="ts">
  import Icon from "../Icon.svelte";
  import { globalToast } from "../../lib/globalToast";
  import { t } from "../../lib/i18n.svelte";
  import {
    CONTAINER_MODES,
    containerModesApi,
    type ContainerMode,
    type ModeSwitchPlan,
  } from "../../lib/api/containerModes";
  import {
    clearContainerModeSuggestion,
    containerModeState,
    getModeOverview,
    loadContainerModes,
    resetContainerModeSnapshot,
    saveModeSnapshot,
    suggestContainerModeProfiles,
    switchContainerMode,
    togglePinContainer,
    undoLastModeSwitch,
    updateContainerModeConfig,
  } from "../../store/containerModes.svelte";

  let {
    compact = false,
    embedded = false,
    profile = "default",
  }: {
    compact?: boolean;
    embedded?: boolean;
    profile?: string;
  } = $props();

  let initModal = $state<{
    target: ContainerMode;
    plan: ModeSwitchPlan;
    selected: Set<string>;
    resizeVm: boolean;
  } | null>(null);

  let confirmModal = $state<{
    target: ContainerMode;
    plan: ModeSwitchPlan;
  } | null>(null);

  let manageOpen = $state(false);
  let manageTab = $state<ContainerMode>("normal");
  let undoBanner = $state<{
    from: ContainerMode;
    to: ContainerMode;
    started: number;
    stopped: number;
    unchanged: number;
    missing: number;
    vmRestartRequired: boolean;
    vmResizedLabel?: string;
  } | null>(null);
  let statusNotice = $state("");
  let previewingTarget = $state<ContainerMode | null>(null);

  const overview = $derived(getModeOverview(profile));
  const activeMode = $derived(overview?.activeMode ?? "normal");
  const isProfileSwitching = $derived(
    containerModeState.switching &&
      (!containerModeState.switchingProfile ||
        containerModeState.switchingProfile === (profile || "default")),
  );
  const busy = $derived(isProfileSwitching || previewingTarget !== null);
  const switchingTarget = $derived(
    isProfileSwitching ? containerModeState.switchingTarget : previewingTarget,
  );
  const switchingPhase = $derived(
    isProfileSwitching ? containerModeState.switchingPhase : null,
  );
  const suggesting = $derived(containerModeState.suggesting);
  const suggestion = $derived(containerModeState.lastSuggestion);

  function modeLabel(mode: ContainerMode): string {
    if (mode === "minimum") return t("modes.minimum", { default: "Minimum" });
    if (mode === "maximum") return t("modes.maximum", { default: "Maximum" });
    return t("modes.normal", { default: "Normal" });
  }

  function modeShort(mode: ContainerMode): string {
    if (mode === "minimum") return t("modes.minimum_short", { default: "Min" });
    if (mode === "maximum") return t("modes.maximum_short", { default: "Max" });
    return t("modes.normal_short", { default: "Normal" });
  }

  function modeIconName(mode: ContainerMode): string {
    if (mode === "minimum") return "ModeMin";
    if (mode === "maximum") return "ModeMax";
    return "ModeNormal";
  }

  function modeSummary(mode: ContainerMode) {
    return overview?.modes.find((m) => m.mode === mode) ?? null;
  }

  $effect(() => {
    const p = profile;
    void loadContainerModes(p);
  });

  async function requestSwitch(target: ContainerMode) {
    if (busy) return;
    const summary = modeSummary(target);
    const hasVmSpecs =
      overview?.currentVmCpu != null && overview?.currentVmMemoryGib != null;
    const vmLinked = Boolean(overview?.linkVmResources);
    const knownVmMatch =
      !vmLinked ||
      (hasVmSpecs &&
        summary != null &&
        summary.vmProfile.cpu === overview?.currentVmCpu &&
        summary.vmProfile.memoryGib === overview?.currentVmMemoryGib);
    const knownVmChange =
      vmLinked &&
      hasVmSpecs &&
      summary != null &&
      (summary.vmProfile.cpu !== overview?.currentVmCpu ||
        summary.vmProfile.memoryGib !== overview?.currentVmMemoryGib);
    const autoRestart = Boolean(overview?.autoRestartVm);

    // 1-click fast path: skip preview round-trip when initialized & no modal is needed.
    if (
      overview != null &&
      summary?.initialized &&
      !overview.confirmBeforeSwitch &&
      (knownVmMatch || (knownVmChange && autoRestart))
    ) {
      await performSwitch(target, {
        applyVmResources: vmLinked,
        applyVmRestart: knownVmChange && autoRestart,
      });
      return;
    }

    if (typeof containerModesApi?.previewSwitch !== "function") return;
    previewingTarget = target;
    try {
      const plan = await containerModesApi.previewSwitch(target, profile);
      if (plan.needsInit) {
        initModal = {
          target,
          plan,
          selected: new Set(plan.currentRunning),
          resizeVm: Boolean(plan.vmResourceChange?.requiresVmRestart),
        };
        return;
      }
      const vmNeedsRestart = Boolean(plan.vmResourceChange?.requiresVmRestart);
      if (overview?.confirmBeforeSwitch || (vmNeedsRestart && !autoRestart)) {
        confirmModal = { target, plan };
        return;
      }
      previewingTarget = null;
      await performSwitch(target, {
        applyVmResources: overview?.linkVmResources,
        applyVmRestart: vmNeedsRestart && autoRestart,
      });
    } catch (e) {
      globalToast("error", String(e));
    } finally {
      previewingTarget = null;
    }
  }

  async function performSwitch(
    target: ContainerMode,
    options: {
      initStrategy?: "empty" | "copy_current" | "all_existing" | "custom";
      customNames?: string[];
      applyVmResources?: boolean;
      applyVmRestart?: boolean;
    } = {},
  ) {
    initModal = null;
    confirmModal = null;
    const res = await switchContainerMode(target, options, profile);
    if (!res) {
      globalToast(
        "error",
        containerModeState.error ||
          t("modes.switch_failed", { default: "Failed to switch container mode" }),
      );
      return;
    }
    if (res.needsInit) {
      initModal = {
        target,
        plan: res.plan,
        selected: new Set(res.plan.currentRunning),
        resizeVm: Boolean(res.plan.vmResourceChange?.requiresVmRestart),
      };
      return;
    }
    const vmResizedLabel =
      res.vmRestarted && res.plan.vmResourceChange
        ? `${res.plan.vmResourceChange.targetCpu}C/${res.plan.vmResourceChange.targetMemoryGib}G`
        : undefined;
    let summaryText = t("modes.switched_summary", {
      default: "Switched to {mode}: stopped {stopped}, started {started}, kept {kept}",
      mode: modeLabel(res.activeMode),
      stopped: res.stopped.length,
      started: res.started.length,
      kept: res.unchanged.length,
    });
    if (vmResizedLabel) {
      summaryText = `${summaryText} · ${t("modes.vm_resized_to", {
        default: "VM resized to {spec}",
        spec: vmResizedLabel,
      })}`;
    } else if (res.vmConfigUpdated && res.vmRestartRequired) {
      summaryText = `${summaryText} · ${t("modes.vm_restart_needed", {
        default: "VM CPU/RAM updated (restart Colima to apply)",
      })}`;
    }
    if (res.failed.length > 0) {
      summaryText = `${summaryText} (${res.failed[0]})`;
    }
    statusNotice = summaryText;
    globalToast(res.failed.length > 0 ? "info" : "success", summaryText);
    undoBanner = {
      from: res.previousMode,
      to: res.activeMode,
      started: res.started.length,
      stopped: res.stopped.length,
      unchanged: res.unchanged.length,
      missing: res.missing.length,
      vmRestartRequired: res.vmRestartRequired,
      vmResizedLabel,
    };
  }

  async function handleToggleVmLink() {
    if (!overview || busy) return;
    const next = !overview.linkVmResources;
    const res = await updateContainerModeConfig({ linkVmResources: next }, profile);
    if (res) {
      globalToast(
        "info",
        next
          ? t("modes.vm_link_enabled_toast", {
              default: "VM CPU/RAM linking enabled for mode switches",
            })
          : t("modes.vm_link_disabled_toast", {
              default: "VM CPU/RAM linking disabled (containers only)",
            }),
      );
    }
  }

  async function handleAiSuggest(openManage = true) {
    if (suggesting) return;
    if (openManage) {
      manageTab = activeMode;
      manageOpen = true;
    }
    const res = await suggestContainerModeProfiles({ useAi: true, apply: false }, profile);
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
      const target = suggestion.modes[m];
      if (target) {
        vmProfiles[m] = { cpu: target.cpu, memoryGib: target.memoryGib };
      }
    }
    const updated = await updateContainerModeConfig(
      { linkVmResources: true, vmProfiles },
      profile,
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

  async function handleUndo() {
    const res = await undoLastModeSwitch(profile);
    undoBanner = null;
    if (res) {
      globalToast(
        "success",
        t("modes.undone", {
          default: "Restored {mode} mode",
          mode: modeLabel(res.activeMode),
        }),
      );
    }
  }

  async function handleSaveNow() {
    const res = await saveModeSnapshot(activeMode, undefined, "manual", profile);
    if (res) {
      globalToast(
        "success",
        t("modes.saved_toast", {
          default: "Saved running containers to {mode}",
          mode: modeLabel(activeMode),
        }),
      );
    }
  }

  function toggleInitSelection(name: string) {
    if (!initModal) return;
    const next = new Set(initModal.selected);
    if (next.has(name)) next.delete(name);
    else next.add(name);
    initModal = { ...initModal, selected: next };
  }

  function formatRelative(ts: number): string {
    if (!ts) return t("modes.never_saved", { default: "Not saved yet" });
    const diff = Math.max(0, Math.floor(Date.now() / 1000) - ts);
    if (diff < 60) return t("modes.just_now", { default: "Just now" });
    if (diff < 3600) return `${Math.floor(diff / 60)}m ago`;
    if (diff < 86400) return `${Math.floor(diff / 3600)}h ago`;
    return `${Math.floor(diff / 86400)}d ago`;
  }
</script>

<div class={["mode-bar-wrap", { compact, embedded }]} aria-busy={busy}>
  <div
    class="mode-toolbar"
    role="toolbar"
    aria-label={t("modes.toolbar_label", { default: "Container modes" })}
  >
    <div class="mode-segmented" role="group" aria-label={t("modes.group_label", { default: "Switch container mode" })}>
      {#each CONTAINER_MODES as mode (mode)}
        {const summary = $derived(modeSummary(mode))}
        {const isActive = $derived(activeMode === mode)}
        {const isTargetBusy = $derived(switchingTarget === mode)}
        {const vmSpec = $derived(summary ? `${summary.vmProfile.cpu}C/${summary.vmProfile.memoryGib}G` : "")}
        <button
          type="button"
          class={["mode-btn", { active: isActive, switching: isTargetBusy }]}
          data-mode={mode}
          aria-pressed={isActive}
          aria-disabled={busy ? "true" : undefined}
          title={summary?.initialized
            ? `${modeLabel(mode)} (${vmSpec}) — ${summary.savedCount} saved (${formatRelative(summary.updatedAt)})`
            : `${modeLabel(mode)} (${vmSpec}) — ${t("modes.uninitialized", { default: "Not set up yet" })}`}
          onclick={() => { if (!busy) void requestSwitch(mode); }}
        >
          <span class="mode-btn-icon" aria-hidden="true">
            {#if isTargetBusy}
              <span class="mode-spinner"></span>
            {:else}
              <Icon name={modeIconName(mode)} size={14} />
            {/if}
          </span>
          <span class="mode-btn-label">{compact ? modeShort(mode) : modeLabel(mode)}</span>
          {#if !compact && overview?.linkVmResources && vmSpec}
            <span class="mode-btn-vm mono" aria-hidden="true">{vmSpec}</span>
          {/if}
          {#if summary?.initialized}
            <span class="mode-btn-count" aria-hidden="true">{summary.savedCount}</span>
          {:else}
            <span class="mode-btn-count mode-btn-new" aria-hidden="true">+</span>
          {/if}
        </button>
      {/each}
    </div>

    {#if isProfileSwitching && switchingTarget && !compact}
      {const targetSum = $derived(modeSummary(switchingTarget))}
      <span class="mode-live-pill" role="status">
        <span class="mode-spinner" aria-hidden="true"></span>
        {#if switchingPhase === "vm_restart" && targetSum}
          {t("modes.restarting_vm_to", {
            default: "Restarting VM ({cpu}C/{mem}G)…",
            cpu: targetSum.vmProfile.cpu,
            mem: targetSum.vmProfile.memoryGib,
          })}
        {:else}
          {t("modes.switching_to", {
            default: "Switching to {mode}…",
            mode: modeLabel(switchingTarget),
          })}
        {/if}
      </span>
    {/if}

    {#if !compact}
      <button
        type="button"
        class={["mode-vm-pill", { linked: overview?.linkVmResources }]}
        aria-pressed={Boolean(overview?.linkVmResources)}
        title={overview?.linkVmResources
          ? t("modes.vm_pill_on_title", { default: "Click to stop resizing Colima VM CPU/RAM on mode switch" })
          : t("modes.vm_pill_off_title", { default: "Click to resize Colima VM CPU/RAM when switching modes" })}
        onclick={() => void handleToggleVmLink()}
      >
        <Icon name="Server" size={12} />
        {#if overview?.linkVmResources}
          <span class="mono">
            {overview.currentVmCpu && overview.currentVmMemoryGib
              ? t("modes.vm_pill_active", {
                  default: "VM: {cpu}C/{mem}G",
                  cpu: overview.currentVmCpu,
                  mem: overview.currentVmMemoryGib,
                })
              : t("modes.vm_pill_linked", { default: "VM linked" })}
          </span>
        {:else}
          <span>{t("modes.vm_pill_off", { default: "VM link: Off" })}</span>
        {/if}
      </button>

      <span class={["mode-sync-pill", { synced: overview?.inSync, dirty: overview && !overview.inSync }]}>
        <span class="mode-sync-dot" aria-hidden="true"></span>
        {overview?.inSync
          ? t("modes.synced", { default: "Synced" })
          : t("modes.modified", { default: "Modified" })}
      </span>

      <div class="mode-toolbar-actions">
        <button
          type="button"
          class="btn btn-ghost btn-sm"
          disabled={suggesting}
          onclick={() => void handleAiSuggest(true)}
        >
          <Icon name="Robot" size={12} />
          {suggesting
            ? t("modes.suggesting", { default: "Analyzing…" })
            : t("modes.ai_suggest_short", { default: "AI Suggest" })}
        </button>
        <button
          type="button"
          class="btn btn-ghost btn-sm"
          disabled={busy}
          onclick={handleSaveNow}
        >
          {t("modes.save_now", { default: "Save now" })}
        </button>
        <button
          type="button"
          class="btn btn-ghost btn-sm"
          onclick={() => {
            manageTab = activeMode;
            manageOpen = true;
            void loadContainerModes(profile);
          }}
        >
          {t("modes.manage", { default: "Manage" })}
        </button>
      </div>
    {/if}
  </div>

  {#if undoBanner && !compact}
    <div class="mode-undo-banner" role="status">
      <div class="mode-undo-text">
        <strong>{modeLabel(undoBanner.to)}</strong>:
        {t("modes.banner_counts", {
          default: "stopped {stopped} · started {started} · kept {kept}",
          stopped: undoBanner.stopped,
          started: undoBanner.started,
          kept: undoBanner.unchanged,
        })}
        {#if undoBanner.missing > 0}
          <span class="mode-undo-warn">
            · {t("modes.missing_count", { default: "{count} missing", count: undoBanner.missing })}
          </span>
        {/if}
        {#if undoBanner.vmResizedLabel}
          <span class="mode-undo-ok">
            · {t("modes.vm_resized_to", { default: "VM resized to {spec}", spec: undoBanner.vmResizedLabel })}
          </span>
        {:else if undoBanner.vmRestartRequired}
          <span class="mode-undo-warn">
            · {t("modes.vm_restart_needed", { default: "VM CPU/RAM updated (restart Colima to apply)" })}
          </span>
        {/if}
      </div>
      <div class="mode-undo-actions">
        <button type="button" class="btn btn-ghost btn-sm" disabled={busy} onclick={handleUndo}>
          {t("modes.undo_to", { default: "Undo → {mode}", mode: modeLabel(undoBanner.from) })}
        </button>
        <button type="button" class="btn btn-ghost btn-sm" aria-label={t("common.dismiss", { default: "Dismiss" })} onclick={() => (undoBanner = null)}>
          ×
        </button>
      </div>
    </div>
  {/if}

  <p class="sr-only" role="status">{statusNotice}</p>
</div>

{#if initModal}
  {const modal = $derived(initModal)}
  <div class="modal-overlay" role="dialog" aria-modal="true" aria-labelledby="mode-init-title">
    <div class="modal mode-modal">
      <div class="modal-header">
        <h2 id="mode-init-title" class="modal-title">
          {t("modes.init_title", { default: "Set up {mode} mode", mode: modeLabel(modal.target) })}
        </h2>
      </div>
      <div class="mode-modal-body">
        <p class="mode-modal-desc">
          {t("modes.init_desc", {
            default: "This mode has no saved container snapshot yet. Choose which containers should run whenever you switch to it.",
          })}
        </p>
        <div class="mode-init-presets">
          <button
            type="button"
            class="btn btn-ghost btn-sm"
            onclick={() =>
              void performSwitch(modal.target, {
                initStrategy: "empty",
                applyVmResources: modal.resizeVm ? true : overview?.linkVmResources,
                applyVmRestart: modal.resizeVm,
              })}
          >
            {t("modes.init_empty", { default: "Start empty" })}
          </button>
          <button
            type="button"
            class="btn btn-ghost btn-sm"
            onclick={() =>
              void performSwitch(modal.target, {
                initStrategy: "copy_current",
                applyVmResources: modal.resizeVm ? true : overview?.linkVmResources,
                applyVmRestart: modal.resizeVm,
              })}
          >
            {t("modes.init_copy", { default: "Copy running ({count})", count: modal.plan.currentRunning.length })}
          </button>
          <button
            type="button"
            class="btn btn-ghost btn-sm"
            onclick={() =>
              void performSwitch(modal.target, {
                initStrategy: "all_existing",
                applyVmResources: modal.resizeVm ? true : overview?.linkVmResources,
                applyVmRestart: modal.resizeVm,
              })}
          >
            {t("modes.init_all", { default: "Select all ({count})", count: modal.plan.allExisting.length })}
          </button>
        </div>

        {#if modal.plan.vmResourceChange?.requiresVmRestart}
          <label class="mode-modal-vm-check">
            <input
              type="checkbox"
              class="checkbox"
              checked={modal.resizeVm}
              onchange={(e) => {
                if (initModal) initModal = { ...initModal, resizeVm: e.currentTarget.checked };
              }}
            />
            <span>
              {t("modes.init_resize_vm", {
                default: "Also resize & restart VM ({c1}C/{m1}G → {c2}C/{m2}G)",
                c1: modal.plan.vmResourceChange.currentCpu,
                m1: modal.plan.vmResourceChange.currentMemoryGib,
                c2: modal.plan.vmResourceChange.targetCpu,
                m2: modal.plan.vmResourceChange.targetMemoryGib,
              })}
            </span>
          </label>
        {/if}

        {#if modal.plan.allExisting.length > 0}
          <div class="mode-checklist" role="group" aria-label={t("modes.init_checklist", { default: "Select containers" })}>
            {#each modal.plan.allExisting as name (name)}
              <label class="mode-check-row">
                <input
                  type="checkbox"
                  class="checkbox"
                  checked={modal.selected.has(name)}
                  onchange={() => toggleInitSelection(name)}
                />
                <span class="mode-check-name">{name}</span>
                {#if modal.plan.currentRunning.includes(name)}
                  <span class="badge badge-running mode-mini-badge">{t("containers.running_lower", { default: "running" })}</span>
                {/if}
              </label>
            {/each}
          </div>
        {/if}
      </div>
      <div class="modal-footer">
        <button type="button" class="btn btn-ghost" onclick={() => (initModal = null)}>
          {t("common.cancel", { default: "Cancel" })}
        </button>
        <button
          type="button"
          class="btn btn-primary"
          onclick={() =>
            void performSwitch(modal.target, {
              initStrategy: "custom",
              customNames: [...modal.selected],
              applyVmResources: modal.resizeVm ? true : overview?.linkVmResources,
              applyVmRestart: modal.resizeVm,
            })}
        >
          {t("modes.init_apply", { default: "Save & switch" })}
        </button>
      </div>
    </div>
  </div>
{/if}

{#if confirmModal}
  {const modal = $derived(confirmModal)}
  <div class="modal-overlay" role="dialog" aria-modal="true" aria-labelledby="mode-confirm-title">
    <div class="modal mode-modal">
      <div class="modal-header">
        <h2 id="mode-confirm-title" class="modal-title">
          {t("modes.confirm_title", { default: "Switch to {mode} mode?", mode: modeLabel(modal.target) })}
        </h2>
      </div>
      <div class="mode-modal-body">
        <div class="mode-diff-grid">
          <div class="mode-diff-box diff-start">
            <div class="mode-diff-label">{t("modes.will_start", { default: "Will Start" })} ({modal.plan.toStart.length})</div>
            <div class="mode-diff-list">{modal.plan.toStart.join(", ") || "—"}</div>
          </div>
          <div class="mode-diff-box diff-stop">
            <div class="mode-diff-label">{t("modes.will_stop", { default: "Will Stop" })} ({modal.plan.toStop.length})</div>
            <div class="mode-diff-list">{modal.plan.toStop.join(", ") || "—"}</div>
          </div>
          <div class="mode-diff-box">
            <div class="mode-diff-label">{t("modes.stay_running", { default: "Stay Running" })} ({modal.plan.unchanged.length})</div>
            <div class="mode-diff-list">{modal.plan.unchanged.join(", ") || "—"}</div>
          </div>
        </div>
        {#if modal.plan.vmResourceChange?.requiresVmRestart}
          <p class="mode-modal-vm-note">
            {t("modes.vm_change_prompt", {
              default: "Linked VM resources will change from {c1}C/{m1}G to {c2}C/{m2}G.",
              c1: modal.plan.vmResourceChange.currentCpu,
              m1: modal.plan.vmResourceChange.currentMemoryGib,
              c2: modal.plan.vmResourceChange.targetCpu,
              m2: modal.plan.vmResourceChange.targetMemoryGib,
            })}
          </p>
        {/if}
      </div>
      <div class="modal-footer">
        <button type="button" class="btn btn-ghost" onclick={() => (confirmModal = null)}>
          {t("common.cancel", { default: "Cancel" })}
        </button>
        {#if modal.plan.vmResourceChange?.requiresVmRestart}
          <button type="button" class="btn btn-ghost" onclick={() => void performSwitch(modal.target, { applyVmResources: false, applyVmRestart: false })}>
            {t("modes.switch_containers_only", { default: "Containers only" })}
          </button>
          <button type="button" class="btn btn-primary" onclick={() => void performSwitch(modal.target, { applyVmResources: true, applyVmRestart: true })}>
            {t("modes.switch_and_restart_vm", { default: "Switch & restart VM" })}
          </button>
        {:else}
          <button type="button" class="btn btn-primary" onclick={() => void performSwitch(modal.target)}>
            {t("modes.confirm_switch", { default: "Switch now" })}
          </button>
        {/if}
      </div>
    </div>
  </div>
{/if}

{#if manageOpen}
  {const activeSnap = $derived(modeSummary(manageTab))}
  <div class="modal-overlay" role="dialog" aria-modal="true" aria-labelledby="mode-manage-title">
    <div class="modal mode-modal">
      <div class="modal-header">
        <h2 id="mode-manage-title" class="modal-title">
          {t("modes.manage_title", { default: "Manage Container Modes" })}
        </h2>
      </div>
      <div class="mode-modal-body">
        <div class="mode-manage-head">
          <div class="mode-segmented" role="tablist" aria-label={t("modes.manage_tabs", { default: "Mode snapshots" })}>
            {#each CONTAINER_MODES as mode (mode)}
              <button
                type="button"
                role="tab"
                aria-selected={manageTab === mode}
                class={["mode-btn", { active: manageTab === mode }]}
                onclick={() => (manageTab = mode)}
              >
                <Icon name={modeIconName(mode)} size={14} />
                <span>{modeLabel(mode)}</span>
              </button>
            {/each}
          </div>
          <button
            type="button"
            class="btn btn-ghost btn-sm"
            disabled={suggesting}
            onclick={() => void handleAiSuggest(false)}
          >
            <Icon name="Robot" size={12} />
            {suggesting
              ? t("modes.suggesting", { default: "Analyzing…" })
              : t("modes.ai_suggest_btn", { default: "AI Suggest by Hardware" })}
          </button>
        </div>

        {#if suggestion}
          <div class="mode-sug-card" data-testid="mode-ai-suggestion">
            <div class="mode-sug-head">
              <strong>{t("modes.suggestion_title", { default: "Recommended VM Profiles" })}</strong>
              <span class="badge">
                {suggestion.model ? `${suggestion.source} · ${suggestion.model}` : suggestion.source}
              </span>
            </div>
            <p class="mode-sug-summary">{suggestion.summary}</p>
            {#if suggestion.fallbackReason}
              <p class="mode-sug-fallback">{suggestion.fallbackReason}</p>
            {/if}
            <div class="mode-sug-grid">
              {#each CONTAINER_MODES as mode (mode)}
                {const rec = $derived(suggestion.modes[mode])}
                {#if rec}
                  <div class="mode-sug-item">
                    <div class="mode-sug-item-head">
                      <span>{modeLabel(mode)}</span>
                      <span class="mono">{rec.cpu}C / {rec.memoryGib}G</span>
                    </div>
                    <div class="mode-sug-rat">{rec.rationale}</div>
                  </div>
                {/if}
              {/each}
            </div>
            <div class="mode-sug-actions">
              <button type="button" class="btn btn-ghost btn-sm" onclick={() => clearContainerModeSuggestion()}>
                {t("common.dismiss", { default: "Dismiss" })}
              </button>
              <button type="button" class="btn btn-primary btn-sm" onclick={() => void handleApplySuggestion()}>
                {t("modes.apply_link_vm", { default: "Apply & Link VM" })}
              </button>
            </div>
          </div>
        {/if}
        {#if activeSnap}
          <div class="mode-manage-meta">
            <span>{activeSnap.initialized ? `${activeSnap.savedCount} saved · ${formatRelative(activeSnap.updatedAt)} (${activeSnap.source})` : t("modes.uninitialized", { default: "Not set up yet" })}</span>
            <span class="mono">{activeSnap.vmProfile.cpu}C / {activeSnap.vmProfile.memoryGib}G</span>
          </div>
          <div class="mode-checklist">
            {#if activeSnap.containers.length === 0}
              <div class="mode-empty">{t("modes.no_saved_containers", { default: "No containers saved in this mode." })}</div>
            {:else}
              {#each activeSnap.containers as entry (entry.name)}
                {const isPinned = $derived(overview?.pinnedContainers.includes(entry.name) ?? false)}
                <div class="mode-check-row">
                  <span class="mode-check-name">{entry.name}</span>
                  <button
                    type="button"
                    class="btn btn-ghost btn-sm"
                    onclick={() => void togglePinContainer(entry.name, profile)}
                  >
                    {isPinned ? t("modes.unpin", { default: "Unpin" }) : t("modes.pin", { default: "Pin" })}
                  </button>
                </div>
              {/each}
            {/if}
          </div>
        {/if}
      </div>
      <div class="modal-footer">
        <button
          type="button"
          class="btn btn-ghost"
          style="color: var(--accent-red); margin-right: auto;"
          onclick={async () => {
            await resetContainerModeSnapshot(manageTab, profile);
            globalToast("info", t("modes.reset_done", { default: "Reset {mode} snapshot", mode: modeLabel(manageTab) }));
          }}
        >
          {t("modes.reset_mode", { default: "Reset mode" })}
        </button>
        <button
          type="button"
          class="btn btn-ghost"
          onclick={async () => {
            await saveModeSnapshot(manageTab, undefined, "manual", profile);
            globalToast("success", t("modes.saved_toast", { default: "Saved running containers to {mode}", mode: modeLabel(manageTab) }));
          }}
        >
          {t("modes.overwrite_with_running", { default: "Save current running here" })}
        </button>
        <button type="button" class="btn btn-primary" onclick={() => (manageOpen = false)}>
          {t("common.done", { default: "Done" })}
        </button>
      </div>
    </div>
  </div>
{/if}

<style>
  .mode-bar-wrap {
    margin-bottom: 12px;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .mode-bar-wrap.compact {
    margin-bottom: 0;
  }
  .mode-bar-wrap.embedded {
    margin-bottom: 0;
  }
  .embedded .mode-toolbar {
    background: var(--bg-primary);
    border-color: var(--border-subtle);
  }
  .mode-toolbar {
    display: flex;
    align-items: center;
    gap: 10px;
    flex-wrap: wrap;
    padding: 8px 10px;
    border-radius: var(--radius-md);
    background: var(--bg-secondary);
    border: 1px solid var(--border-subtle);
    min-inline-size: 0;
  }
  .compact .mode-toolbar {
    padding: 3px;
    background: transparent;
    border: none;
  }
  .mode-segmented {
    display: inline-flex;
    align-items: center;
    gap: 2px;
    padding: 3px;
    border-radius: var(--radius-sm);
    background: var(--bg-primary);
    border: 1px solid var(--border-subtle);
    max-inline-size: 100%;
    overflow-x: auto;
  }
  .mode-btn.switching {
    border-color: var(--accent-blue);
    background: color-mix(in srgb, var(--accent-blue) 14%, var(--bg-card));
    color: var(--text-primary);
  }
  .mode-spinner {
    display: inline-block;
    width: 12px;
    height: 12px;
    border: 2px solid color-mix(in srgb, var(--accent-blue) 30%, transparent);
    border-top-color: var(--accent-blue);
    border-radius: 50%;
    animation: mode-spin 0.7s linear infinite;
    flex-shrink: 0;
  }
  .mode-live-pill {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: var(--text-xs);
    color: var(--accent-blue);
    padding: 3px 9px;
    border-radius: 999px;
    background: color-mix(in srgb, var(--accent-blue) 12%, transparent);
    border: 1px solid color-mix(in srgb, var(--accent-blue) 35%, transparent);
    white-space: nowrap;
  }
  @keyframes mode-spin {
    to {
      transform: rotate(360deg);
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .mode-spinner {
      animation: none;
      border-color: var(--accent-blue);
    }
  }
  .mode-btn {
    position: relative;
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 5px 10px;
    border: 1px solid transparent;
    border-radius: 5px;
    background: transparent;
    color: var(--text-secondary);
    font-size: var(--text-xs);
    font-weight: 500;
    cursor: pointer;
    white-space: nowrap;
  }
  .compact .mode-btn {
    padding: 4px 8px;
  }
  .mode-btn:hover {
    color: var(--text-primary);
    background: var(--bg-card-hover);
  }
  .mode-btn.active,
  .mode-btn[aria-pressed="true"],
  .mode-btn[aria-selected="true"] {
    background: var(--bg-card);
    border-color: var(--accent-blue);
    color: var(--text-primary);
    font-weight: 600;
  }
  .mode-btn[aria-pressed="true"]::after,
  .mode-btn[aria-selected="true"]::after {
    content: "";
    position: absolute;
    inset: auto 8px -1px;
    border-block-end: 2px solid var(--accent-blue);
  }
  .mode-btn-count {
    font-family: var(--font-mono);
    font-size: 10px;
    padding: 0 5px;
    border-radius: 999px;
    background: var(--bg-secondary);
    color: var(--text-muted);
  }
  .mode-btn.active .mode-btn-count {
    color: var(--accent-blue);
  }
  .mode-btn-new {
    opacity: 0.7;
  }
  .mode-btn-vm {
    font-size: 10px;
    color: var(--text-muted);
    opacity: 0.9;
  }
  .mode-btn.active .mode-btn-vm {
    color: var(--text-secondary);
  }
  .mode-vm-pill {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    font-size: var(--text-xs);
    color: var(--text-muted);
    padding: 3px 9px;
    border-radius: 999px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-primary);
    cursor: pointer;
    white-space: nowrap;
  }
  .mode-vm-pill:hover {
    color: var(--text-primary);
    border-color: var(--accent-blue);
  }
  .mode-vm-pill.linked {
    color: var(--text-primary);
    border-color: color-mix(in srgb, var(--accent-blue) 45%, transparent);
    background: color-mix(in srgb, var(--accent-blue) 12%, transparent);
  }
  .mode-undo-ok {
    color: var(--accent-green);
  }
  .mode-modal-vm-check {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 8px 10px;
    border-radius: var(--radius-sm);
    background: color-mix(in srgb, var(--accent-yellow) 10%, transparent);
    border: 1px solid color-mix(in srgb, var(--accent-yellow) 30%, transparent);
    font-size: var(--text-xs);
    color: var(--text-primary);
    cursor: pointer;
  }
  .mode-manage-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    flex-wrap: wrap;
  }
  .mode-sug-card {
    padding: 10px 12px;
    border-radius: var(--radius-sm);
    background: var(--bg-primary);
    border: 1px solid color-mix(in srgb, var(--accent-blue) 40%, transparent);
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .mode-sug-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    font-size: var(--text-xs);
    flex-wrap: wrap;
  }
  .mode-sug-summary {
    margin: 0;
    font-size: var(--text-xs);
    color: var(--text-secondary);
    line-height: 1.45;
  }
  .mode-sug-fallback {
    margin: 0;
    font-size: 11px;
    color: var(--accent-yellow);
  }
  .mode-sug-grid {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(130px, 1fr));
    gap: 6px;
  }
  .mode-sug-item {
    padding: 6px 8px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--border-subtle);
    background: var(--bg-secondary);
    display: flex;
    flex-direction: column;
    gap: 3px;
  }
  .mode-sug-item-head {
    display: flex;
    justify-content: space-between;
    font-size: var(--text-xs);
    font-weight: 600;
    color: var(--text-primary);
  }
  .mode-sug-rat {
    font-size: 11px;
    color: var(--text-muted);
    line-height: 1.35;
  }
  .mode-sug-actions {
    display: flex;
    justify-content: flex-end;
    gap: 6px;
  }
  .mode-sync-pill {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    font-size: var(--text-xs);
    color: var(--text-muted);
    padding: 2px 8px;
    border-radius: 999px;
    border: 1px solid var(--border-subtle);
  }
  .mode-sync-dot {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: var(--text-muted);
  }
  .mode-sync-pill.synced .mode-sync-dot {
    background: var(--accent-green);
  }
  .mode-sync-pill.dirty .mode-sync-dot {
    background: var(--accent-yellow);
  }
  .mode-toolbar-actions {
    margin-left: auto;
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }
  .mode-undo-banner {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    flex-wrap: wrap;
    padding: 8px 12px;
    border-radius: var(--radius-sm);
    background: color-mix(in srgb, var(--accent-blue) 10%, transparent);
    border: 1px solid color-mix(in srgb, var(--accent-blue) 28%, transparent);
    font-size: var(--text-xs);
    color: var(--text-primary);
  }
  .mode-undo-warn {
    color: var(--accent-yellow);
  }
  .mode-undo-actions {
    display: inline-flex;
    gap: 6px;
  }
  .mode-modal {
    width: min(520px, 94vw);
  }
  .mode-modal-body {
    padding: 16px 20px;
    display: flex;
    flex-direction: column;
    gap: 12px;
    max-height: 60vh;
    overflow-y: auto;
  }
  .mode-modal-desc,
  .mode-modal-vm-note {
    margin: 0;
    font-size: var(--text-sm);
    color: var(--text-secondary);
    line-height: 1.5;
  }
  .mode-modal-vm-note {
    padding: 8px 10px;
    border-radius: var(--radius-sm);
    background: color-mix(in srgb, var(--accent-yellow) 10%, transparent);
    border: 1px solid color-mix(in srgb, var(--accent-yellow) 30%, transparent);
    color: var(--text-primary);
  }
  .mode-init-presets {
    display: flex;
    gap: 6px;
    flex-wrap: wrap;
  }
  .mode-checklist {
    display: flex;
    flex-direction: column;
    gap: 4px;
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-sm);
    padding: 8px;
    background: var(--bg-primary);
  }
  .mode-check-row {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 4px 6px;
    border-radius: var(--radius-sm);
    font-size: var(--text-xs);
  }
  .mode-check-name {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-family: var(--font-mono);
  }
  .mode-mini-badge {
    font-size: 10px;
    padding: 1px 6px;
  }
  .mode-diff-grid {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(140px, 1fr));
    gap: 8px;
  }
  .mode-diff-box {
    padding: 10px;
    border-radius: var(--radius-sm);
    background: var(--bg-primary);
    border: 1px solid var(--border-subtle);
    font-size: var(--text-xs);
  }
  .mode-diff-box.diff-start {
    border-color: color-mix(in srgb, var(--accent-green) 40%, transparent);
  }
  .mode-diff-box.diff-stop {
    border-color: color-mix(in srgb, var(--accent-yellow) 40%, transparent);
  }
  .mode-diff-label {
    font-weight: 600;
    margin-bottom: 4px;
    color: var(--text-primary);
  }
  .mode-diff-list {
    color: var(--text-secondary);
    font-family: var(--font-mono);
    word-break: break-word;
  }
  .mode-manage-meta {
    display: flex;
    justify-content: space-between;
    font-size: var(--text-xs);
    color: var(--text-secondary);
  }
  .mode-empty {
    font-size: var(--text-xs);
    color: var(--text-muted);
    padding: 8px;
    text-align: center;
  }
  .sr-only {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip-path: inset(50%);
    white-space: nowrap;
  }
</style>
