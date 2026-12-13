<script lang="ts">
  import { onMount } from "svelte";
  import {
    k8sApi,
    type WorkloadMigrationPlan,
    type WorkloadMigrationResult,
  } from "../../lib/api/k8s";
  import { globalToast } from "../../lib/globalToast";
  import { t } from "../../lib/i18n.svelte";

  interface Props {
    kind: string;
    sourceNamespace: string;
    name: string;
    contexts: string[];
    namespaces: string[];
    onClose: () => void;
    onMigrated?: () => void;
  }

  let {
    kind,
    sourceNamespace,
    name,
    contexts,
    namespaces,
    onClose,
    onMigrated,
  }: Props = $props();

  let targetContext = $state("");
  let targetNamespace = $state("");
  let newName = $state("");
  let stripNodeAffinity = $state(true);

  let loading = $state(false);
  let migrating = $state(false);
  let plan = $state<WorkloadMigrationPlan | null>(null);
  let result = $state<WorkloadMigrationResult | null>(null);
  let errorMsg = $state<string | null>(null);

  $effect(() => {
    targetNamespace = sourceNamespace || "default";
    newName = name;
  });

  async function loadPlan() {
    loading = true;
    errorMsg = null;
    result = null;
    try {
      plan = await k8sApi.workloadExport({
        kind,
        namespace: sourceNamespace || "default",
        name,
        targetNamespace: targetNamespace.trim() || undefined,
        newName: newName.trim() || undefined,
        stripNodeAffinity,
      });
    } catch (e) {
      errorMsg = String(e);
    } finally {
      loading = false;
    }
  }

  async function runMigrate(dryRun: boolean) {
    migrating = true;
    errorMsg = null;
    try {
      const res = await k8sApi.workloadMigrate({
        kind,
        sourceNamespace: sourceNamespace || "default",
        name,
        targetContext: targetContext.trim() || undefined,
        targetNamespace: targetNamespace.trim() || undefined,
        newName: newName.trim() || undefined,
        stripNodeAffinity,
        dryRun,
      });
      result = res;
      plan = res.plan;
      globalToast(
        "success",
        dryRun
          ? t("k8s.migrate.dry_ok", { default: "Dry-run check passed cleanly" })
          : t("k8s.migrate.applied_ok", {
              default: "Migrated {name} to {ns}",
              name: res.plan.targetName,
              ns: res.plan.targetNamespace,
            }),
      );
      if (!dryRun) {
        onMigrated?.();
      }
    } catch (e) {
      errorMsg = String(e);
      globalToast("error", String(e));
    } finally {
      migrating = false;
    }
  }

  async function copyYaml() {
    if (!plan?.cleanYaml) return;
    await navigator.clipboard.writeText(plan.cleanYaml);
    globalToast(
      "success",
      t("k8s.migrate.copied", { default: "Copied clean YAML to clipboard" }),
    );
  }

  onMount(() => {
    void loadPlan();
  });
</script>

<div
  class="modal-overlay wm-overlay"
  role="dialog"
  aria-modal="true"
  aria-label={t("k8s.migrate.title", { default: "Migrate Workload / Export Clean YAML" })}
  onclick={(e) => {
    if (e.target === e.currentTarget) onClose();
  }}
  onkeydown={(e) => e.key === "Escape" && onClose()}
>
  <div class="modal wm-modal">
    <div class="modal-header">
      <div>
        <h2 class="modal-title">
          {t("k8s.migrate.title", { default: "Migrate Workload / Export Clean YAML" })}
        </h2>
        <div class="wm-sub">
          {kind}/{name} ({sourceNamespace || "default"})
        </div>
      </div>
      <button
        type="button"
        class="btn btn-ghost"
        aria-label={t("common.close", { default: "Close" })}
        onclick={onClose}
      >
        ×
      </button>
    </div>

    <div class="wm-body">
      <div class="wm-grid">
        <label class="wm-field">
          <span class="wm-label">
            {t("k8s.migrate.target_ctx", { default: "Target Context" })}
          </span>
          <select class="input select" bind:value={targetContext}>
            <option value="">
              {t("k8s.migrate.current_ctx", { default: "Current active context" })}
            </option>
            {#each contexts as ctx (ctx)}
              <option value={ctx}>{ctx}</option>
            {/each}
          </select>
        </label>

        <label class="wm-field">
          <span class="wm-label">
            {t("k8s.migrate.target_ns", { default: "Target Namespace" })}
          </span>
          <input
            type="text"
            class="input"
            list="wm-ns-options"
            bind:value={targetNamespace}
          />
          <datalist id="wm-ns-options">
            {#each namespaces as ns (ns)}
              <option value={ns}></option>
            {/each}
          </datalist>
        </label>

        <label class="wm-field">
          <span class="wm-label">
            {t("k8s.migrate.target_name", { default: "Workload Name" })}
          </span>
          <input type="text" class="input" bind:value={newName} />
        </label>
      </div>

      <div class="wm-toolbar">
        <label class="wm-check">
          <input type="checkbox" class="checkbox" bind:checked={stripNodeAffinity} />
          <span>
            {t("k8s.migrate.strip_affinity", {
              default: "Strip nodeName, nodeSelector & affinity rules",
            })}
          </span>
        </label>
        <button
          type="button"
          class="btn btn-ghost"
          disabled={loading}
          onclick={() => void loadPlan()}
        >
          {loading
            ? t("common.loading", { default: "Loading..." })
            : t("k8s.migrate.refresh_yaml", { default: "Regenerate Clean YAML" })}
        </button>
      </div>

      {#if errorMsg}
        <div class="wm-err" role="alert">{errorMsg}</div>
      {/if}

      {#if plan}
        {#if plan.warnings.length > 0}
          <div class="wm-warn">
            <div class="wm-warn-title">
              {t("k8s.migrate.warnings_heading", {
                default: "Referenced Resources Requiring Manual Check",
              })}
            </div>
            <ul class="wm-warn-list">
              {#each plan.warnings as w (w)}
                <li>{w}</li>
              {/each}
            </ul>
          </div>
        {/if}

        {#if plan.strippedFields.length > 0}
          <div class="wm-chips">
            <span class="wm-label">
              {t("k8s.migrate.stripped_label", { default: "Stripped ephemeral fields:" })}
            </span>
            {#each plan.strippedFields as field (field)}
              <span class="wm-chip">{field}</span>
            {/each}
          </div>
        {/if}

        <pre class="wm-yaml">{plan.cleanYaml}</pre>
      {/if}

      {#if result}
        <div class="wm-result">
          <span class="wm-result-title">
            {result.dryRun
              ? t("k8s.migrate.dry_result", { default: "Dry-run output:" })
              : t("k8s.migrate.apply_result", { default: "Applied output:" })}
          </span>
          <code class="wm-result-code">{result.output || "ok"}</code>
        </div>
      {/if}
    </div>

    <div class="modal-footer">
      <button type="button" class="btn btn-ghost" disabled={!plan} onclick={() => void copyYaml()}>
        {t("k8s.migrate.copy_yaml", { default: "Copy YAML" })}
      </button>
      <button
        type="button"
        class="btn btn-ghost"
        disabled={migrating || loading || !plan}
        onclick={() => void runMigrate(true)}
      >
        {t("k8s.migrate.dry_run_btn", { default: "Dry-Run Apply" })}
      </button>
      <button
        type="button"
        class="btn btn-primary"
        disabled={migrating || loading || !plan}
        onclick={() => void runMigrate(false)}
      >
        {migrating
          ? t("k8s.migrate.applying", { default: "Applying…" })
          : t("k8s.migrate.apply_btn", { default: "Migrate Workload" })}
      </button>
    </div>
  </div>
</div>

<style>
  .wm-overlay {
    z-index: 2100;
  }

  .wm-modal {
    width: min(760px, 94vw);
    max-height: 90vh;
    display: flex;
    flex-direction: column;
  }

  .wm-sub {
    margin-top: 2px;
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    color: var(--text-muted);
  }

  .wm-body {
    display: flex;
    flex-direction: column;
    gap: 10px;
    overflow-y: auto;
    padding: 4px 0;
  }

  .wm-grid {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(180px, 1fr));
    gap: 10px;
  }

  .wm-field {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .wm-label {
    font-size: var(--text-xs);
    color: var(--text-secondary);
  }

  .wm-toolbar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    flex-wrap: wrap;
  }

  .wm-check {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: var(--text-xs);
    color: var(--text-secondary);
    cursor: pointer;
  }

  .wm-warn {
    padding: 8px 10px;
    border-radius: var(--radius-md);
    border: 1px solid var(--accent-yellow);
    background: var(--bg-app);
    color: var(--accent-yellow);
    font-size: var(--text-xs);
  }

  .wm-warn-title {
    font-weight: 600;
    margin-bottom: 4px;
  }

  .wm-warn-list {
    margin: 0;
    padding-left: 18px;
  }

  .wm-chips {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-wrap: wrap;
  }

  .wm-chip {
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    padding: 1px 6px;
    border-radius: var(--radius-sm);
    background: var(--bg-secondary);
    border: 1px solid var(--border-subtle);
    color: var(--text-secondary);
  }

  .wm-yaml {
    margin: 0;
    padding: 10px 12px;
    border-radius: var(--radius-md);
    border: 1px solid var(--border-subtle);
    background: var(--bg-app);
    color: var(--text-primary);
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    max-height: 260px;
    overflow: auto;
  }

  .wm-err {
    padding: 8px 10px;
    border-radius: var(--radius-md);
    border: 1px solid var(--accent-red);
    color: var(--accent-red);
    font-size: var(--text-xs);
  }

  .wm-result {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
    font-size: var(--text-xs);
    padding: 6px 10px;
    border-radius: var(--radius-sm);
    background: var(--bg-secondary);
    border: 1px solid var(--accent-green);
    color: var(--accent-green);
  }

  .wm-result-title {
    font-weight: 600;
  }

  .wm-result-code {
    font-family: var(--font-mono);
    color: var(--text-primary);
  }
</style>
