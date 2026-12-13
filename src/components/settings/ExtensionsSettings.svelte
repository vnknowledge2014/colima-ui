<script lang="ts">
  import { onMount } from "svelte";
  import {
    extensionsApi,
    type ExtensionAction,
    type ExtensionActionResult,
    type ExtensionSummary,
    type ExtensionValidationReport,
  } from "../../lib/api/extensions";
  import { globalToast } from "../../lib/globalToast";
  import { t } from "../../lib/i18n.svelte";
  import SettingsSection from "./SettingsSection.svelte";

  const SAMPLE_MANIFEST = `id: custom-net-pack
name: Custom Network Pack
version: 1.0.0
category: networking
description: Inspect local Colima networks via GAP
actions:
  - id: list-nets
    label: List Networks
    kind: query
    gapOp: networks
    requireConfirm: false`;

  let extensions = $state<ExtensionSummary[]>([]);
  let loading = $state(false);
  let busyKey = $state<string | null>(null);
  let pendingConfirm = $state<{ extId: string; action: ExtensionAction } | null>(null);
  let lastResult = $state<ExtensionActionResult | null>(null);
  let resultExpanded = $state(true);

  let showInstaller = $state(false);
  let manifestText = $state(SAMPLE_MANIFEST);
  let validation = $state<ExtensionValidationReport | null>(null);
  let validating = $state(false);
  let installing = $state(false);
  let errorMsg = $state<string | null>(null);

  async function refreshExtensions() {
    if (typeof extensionsApi?.list !== "function") return;
    loading = true;
    errorMsg = null;
    try {
      const fetched = await extensionsApi.list();
      extensions = Array.isArray(fetched) ? fetched : [];
    } catch (e) {
      errorMsg = String(e);
    } finally {
      loading = false;
    }
  }

  async function toggleEnabled(ext: ExtensionSummary) {
    busyKey = `toggle:${ext.id}`;
    try {
      const updated = await extensionsApi.setEnabled(ext.id, !ext.enabled);
      extensions = extensions.map((e) => (e.id === ext.id ? updated : e));
      globalToast(
        "success",
        updated.enabled
          ? t("settings.extensions.enabled_toast", {
              default: "Enabled extension '{name}'",
              name: updated.name,
            })
          : t("settings.extensions.disabled_toast", {
              default: "Disabled extension '{name}'",
              name: updated.name,
            }),
      );
    } catch (e) {
      globalToast("error", String(e));
    } finally {
      busyKey = null;
    }
  }

  async function removeExtension(ext: ExtensionSummary) {
    if (ext.builtIn) return;
    busyKey = `remove:${ext.id}`;
    try {
      await extensionsApi.remove(ext.id);
      extensions = extensions.filter((e) => e.id !== ext.id);
      if (lastResult?.extensionId === ext.id) {
        lastResult = null;
      }
      globalToast(
        "success",
        t("settings.extensions.removed_toast", {
          default: "Removed extension '{name}'",
          name: ext.name,
        }),
      );
    } catch (e) {
      globalToast("error", String(e));
    } finally {
      busyKey = null;
    }
  }

  function requestRunAction(ext: ExtensionSummary, action: ExtensionAction) {
    if (!ext.enabled) return;
    if (action.requireConfirm) {
      pendingConfirm = { extId: ext.id, action };
      return;
    }
    void executeAction(ext.id, action);
  }

  async function executeAction(extId: string, action: ExtensionAction) {
    pendingConfirm = null;
    busyKey = `run:${extId}:${action.id}`;
    errorMsg = null;
    try {
      const res = await extensionsApi.runAction(extId, action.id);
      lastResult = res;
      resultExpanded = true;
      globalToast(
        "success",
        t("settings.extensions.ran_toast", {
          default: "Executed {op} ({action})",
          op: res.gapOp,
          action: action.label,
        }),
      );
    } catch (e) {
      errorMsg = String(e);
      globalToast("error", String(e));
    } finally {
      busyKey = null;
    }
  }

  async function handleValidate() {
    validating = true;
    errorMsg = null;
    try {
      validation = await extensionsApi.validate(manifestText);
    } catch (e) {
      errorMsg = String(e);
    } finally {
      validating = false;
    }
  }

  async function handleInstall() {
    installing = true;
    errorMsg = null;
    try {
      const rep = await extensionsApi.validate(manifestText);
      validation = rep;
      if (!rep.valid) {
        return;
      }
      const created = await extensionsApi.install(manifestText);
      extensions = [
        ...extensions.filter((e) => e.id !== created.id),
        created,
      ];
      showInstaller = false;
      globalToast(
        "success",
        t("settings.extensions.installed_toast", {
          default: "Installed extension '{name}'",
          name: created.name,
        }),
      );
    } catch (e) {
      errorMsg = String(e);
      globalToast("error", String(e));
    } finally {
      installing = false;
    }
  }

  onMount(() => {
    void refreshExtensions();
  });
</script>

<SettingsSection
  title={t("settings.extensions.title", { default: "Declarative Extensions" })}
  icon="Package"
  description={t("settings.extensions.desc", {
    default:
      "Schema-validated YAML/JSON packs executed strictly through GraphProtocol with zero arbitrary script or WASM execution.",
  })}
>
  <div class="ext-root">
    <div class="ext-toolbar">
      <button
        type="button"
        class="btn btn-ghost"
        disabled={loading}
        onclick={() => void refreshExtensions()}
      >
        {loading
          ? t("common.loading", { default: "Loading..." })
          : t("settings.extensions.refresh", { default: "Refresh" })}
      </button>
      <button
        type="button"
        class="btn btn-primary"
        aria-expanded={showInstaller}
        onclick={() => (showInstaller = !showInstaller)}
      >
        {showInstaller
          ? t("settings.extensions.hide_installer", { default: "Hide Installer" })
          : t("settings.extensions.install_btn", {
              default: "Install Declarative Manifest (YAML / JSON)",
            })}
      </button>
    </div>

    {#if errorMsg}
      <div class="ext-error" role="alert">{errorMsg}</div>
    {/if}

    {#if showInstaller}
      <div class="ext-installer">
        <label class="ext-label" for="ext-manifest-input">
          {t("settings.extensions.manifest_label", {
            default: "Manifest Source (YAML or JSON)",
          })}
        </label>
        <textarea
          id="ext-manifest-input"
          class="input ext-textarea"
          rows="9"
          bind:value={manifestText}
        ></textarea>

        <div class="ext-installer-actions">
          <button
            type="button"
            class="btn btn-ghost"
            disabled={validating || installing}
            onclick={() => void handleValidate()}
          >
            {validating
              ? t("settings.extensions.validating", { default: "Validating…" })
              : t("settings.extensions.validate_btn", { default: "Validate" })}
          </button>
          <button
            type="button"
            class="btn btn-primary"
            disabled={validating || installing}
            onclick={() => void handleInstall()}
          >
            {installing
              ? t("settings.extensions.installing", { default: "Installing…" })
              : t("settings.extensions.confirm_install_btn", { default: "Install" })}
          </button>
        </div>

        {#if validation}
          <div class="ext-validation {validation.valid ? 'ext-val-ok' : 'ext-val-err'}">
            <div class="ext-val-title">
              {validation.valid
                ? t("settings.extensions.val_passed", { default: "Manifest validated safely" })
                : t("settings.extensions.val_failed", { default: "Manifest rejected" })}
            </div>
            {#if validation.errors.length > 0}
              <ul class="ext-val-list">
                {#each validation.errors as err (err)}
                  <li>{err}</li>
                {/each}
              </ul>
            {/if}
            {#if validation.warnings.length > 0}
              <ul class="ext-val-list">
                {#each validation.warnings as warn (warn)}
                  <li>{warn}</li>
                {/each}
              </ul>
            {/if}
          </div>
        {/if}
      </div>
    {/if}

    {#if pendingConfirm}
      <div class="ext-confirm" role="region" aria-label={t("settings.extensions.confirm_heading", { default: "Confirm extension action" })}>
        <span class="ext-confirm-text">
          {t("settings.extensions.confirm_prompt", {
            default: "Confirm running mutation '{label}' ({op})?",
            label: pendingConfirm.action.label,
            op: pendingConfirm.action.gapOp,
          })}
        </span>
        <div class="ext-confirm-btns">
          <button
            type="button"
            class="btn btn-ghost"
            onclick={() => (pendingConfirm = null)}
          >
            {t("common.cancel", { default: "Cancel" })}
          </button>
          <button
            type="button"
            class="btn btn-primary"
            onclick={() =>
              pendingConfirm &&
              void executeAction(pendingConfirm.extId, pendingConfirm.action)}
          >
            {t("settings.extensions.confirm_run", { default: "Confirm" })}
          </button>
        </div>
      </div>
    {/if}

    {#if extensions.length === 0 && !loading}
      <div class="ext-empty">
        {t("settings.extensions.empty", { default: "No extension packs registered." })}
      </div>
    {:else}
      <div class="ext-grid">
        {#each extensions as ext (ext.id)}
          <div class="ext-card {ext.enabled ? '' : 'ext-card-disabled'}">
            <div class="ext-card-top">
              <div class="ext-title-group">
                <span class="ext-name">{ext.name}</span>
                <span class="badge ext-badge">{ext.category}</span>
                <span class="badge ext-badge">
                  {ext.builtIn
                    ? t("settings.extensions.builtin_badge", { default: "built-in" })
                    : t("settings.extensions.user_badge", { default: "user" })}
                </span>
              </div>
              <div class="ext-card-controls">
                <button
                  type="button"
                  class="btn btn-ghost ext-small-btn"
                  disabled={busyKey === `toggle:${ext.id}`}
                  onclick={() => void toggleEnabled(ext)}
                >
                  {ext.enabled
                    ? t("settings.extensions.disable_btn", { default: "Disable" })
                    : t("settings.extensions.enable_btn", { default: "Enable" })}
                </button>
                {#if !ext.builtIn}
                  <button
                    type="button"
                    class="btn btn-ghost ext-small-btn ext-danger"
                    disabled={busyKey === `remove:${ext.id}`}
                    onclick={() => void removeExtension(ext)}
                  >
                    {t("settings.extensions.remove_btn", { default: "Remove" })}
                  </button>
                {/if}
              </div>
            </div>

            {#if ext.description}
              <p class="ext-desc">{ext.description}</p>
            {/if}

            <div class="ext-meta">
              <span>{ext.id}</span>
              <span>v{ext.version}</span>
            </div>

            {#if ext.actions.length > 0}
              <div class="ext-actions-row">
                {#each ext.actions as act (act.id)}
                  <button
                    type="button"
                    class="btn btn-ghost ext-action-btn"
                    disabled={!ext.enabled || busyKey === `run:${ext.id}:${act.id}`}
                    title={`${act.kind}: ${act.gapOp}`}
                    onclick={() => requestRunAction(ext, act)}
                  >
                    {act.label}
                  </button>
                {/each}
              </div>
            {/if}
          </div>
        {/each}
      </div>
    {/if}

    {#if lastResult}
      <div class="ext-output">
        <div class="ext-output-hdr">
          <div class="ext-output-title">
            <code>{lastResult.gapOp}</code>
            {#if lastResult.receiptId}
              <span class="badge badge-running">{lastResult.receiptId}</span>
            {/if}
          </div>
          <button
            type="button"
            class="btn btn-ghost ext-small-btn"
            onclick={() => (resultExpanded = !resultExpanded)}
          >
            {resultExpanded
              ? t("settings.extensions.collapse", { default: "Collapse" })
              : t("settings.extensions.expand", { default: "Expand" })}
          </button>
        </div>
        {#if resultExpanded}
          <pre class="ext-output-pre">{JSON.stringify(lastResult.data, null, 2)}</pre>
        {/if}
      </div>
    {/if}
  </div>
</SettingsSection>

<style>
  .ext-root {
    display: flex;
    flex-direction: column;
    gap: 12px;
  }

  .ext-toolbar {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    flex-wrap: wrap;
  }

  .ext-error {
    padding: 8px 10px;
    border-radius: var(--radius-md);
    border: 1px solid var(--accent-red);
    color: var(--accent-red);
    font-size: var(--text-xs);
  }

  .ext-installer {
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding: 12px;
    border-radius: var(--radius-md);
    background: var(--bg-primary);
    border: 1px solid var(--border-subtle);
  }

  .ext-label {
    font-size: var(--text-xs);
    color: var(--text-secondary);
    font-weight: 500;
  }

  .ext-textarea {
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    min-height: 150px;
    resize: vertical;
  }

  .ext-installer-actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    flex-wrap: wrap;
  }

  .ext-validation {
    padding: 8px 10px;
    border-radius: var(--radius-sm);
    font-size: var(--text-xs);
  }

  .ext-val-ok {
    border: 1px solid var(--accent-green);
    color: var(--accent-green);
    background: var(--bg-secondary);
  }

  .ext-val-err {
    border: 1px solid var(--accent-red);
    color: var(--accent-red);
    background: var(--bg-secondary);
  }

  .ext-val-title {
    font-weight: 600;
  }

  .ext-val-list {
    margin: 4px 0 0;
    padding-left: 18px;
  }

  .ext-confirm {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    flex-wrap: wrap;
    padding: 10px 12px;
    border-radius: var(--radius-md);
    border: 1px solid var(--accent-yellow);
    background: var(--bg-primary);
  }

  .ext-confirm-text {
    font-size: var(--text-xs);
    color: var(--accent-yellow);
  }

  .ext-confirm-btns {
    display: flex;
    gap: 8px;
  }

  .ext-empty {
    font-size: var(--text-xs);
    color: var(--text-muted);
    padding: 8px 0;
  }

  .ext-grid {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(260px, 1fr));
    gap: 10px;
  }

  .ext-card {
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding: 12px;
    border-radius: var(--radius-md);
    background: var(--bg-primary);
    border: 1px solid var(--border-subtle);
  }

  .ext-card-disabled {
    opacity: 0.65;
  }

  .ext-card-top {
    display: flex;
    justify-content: space-between;
    align-items: flex-start;
    gap: 8px;
    flex-wrap: wrap;
  }

  .ext-title-group {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-wrap: wrap;
  }

  .ext-name {
    font-weight: 600;
    font-size: var(--text-sm);
    color: var(--text-primary);
  }

  .ext-badge {
    font-size: var(--text-xs);
  }

  .ext-card-controls {
    display: flex;
    gap: 6px;
  }

  .ext-small-btn {
    font-size: var(--text-xs);
    padding: 4px 8px;
  }

  .ext-danger {
    color: var(--accent-red);
  }

  .ext-desc {
    margin: 0;
    font-size: var(--text-xs);
    color: var(--text-secondary);
    line-height: 1.4;
  }

  .ext-meta {
    display: flex;
    gap: 10px;
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    color: var(--text-muted);
  }

  .ext-actions-row {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    margin-top: 2px;
  }

  .ext-action-btn {
    font-size: var(--text-xs);
    padding: 4px 10px;
  }

  .ext-output {
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-md);
    background: var(--bg-primary);
    padding: 10px;
  }

  .ext-output-hdr {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }

  .ext-output-title {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
    font-size: var(--text-xs);
  }

  .ext-output-pre {
    margin: 8px 0 0;
    padding: 8px;
    border-radius: var(--radius-sm);
    background: var(--bg-app);
    color: var(--text-primary);
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    max-height: 200px;
    overflow: auto;
  }
</style>
