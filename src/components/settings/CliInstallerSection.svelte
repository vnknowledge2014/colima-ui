<script lang="ts">
  import { onMount } from "svelte";
  import { cliInstallApi, type CliInstallStatus } from "../../lib/api/system";
  import { globalToast } from "../../lib/globalToast";
  import { t } from "../../lib/i18n.svelte";
  import Icon from "../Icon.svelte";
  import SettingsSection from "./SettingsSection.svelte";

  let status = $state<CliInstallStatus | null>(null);
  let loading = $state(false);
  let installing = $state(false);
  let errorMsg = $state<string | null>(null);

  async function refreshStatus() {
    if (typeof cliInstallApi?.getStatus !== "function") return;
    loading = true;
    errorMsg = null;
    try {
      status = await cliInstallApi.getStatus();
    } catch (e) {
      errorMsg = String(e);
    } finally {
      loading = false;
    }
  }

  async function handleInstall() {
    installing = true;
    errorMsg = null;
    try {
      status = await cliInstallApi.install();
      globalToast(
        "success",
        t("settings.cli.installed_toast", {
          default: "Installed `cui` CLI symlink at {path}",
          path: status.targetPath,
        }),
      );
    } catch (e) {
      errorMsg = String(e);
      globalToast("error", String(e));
    } finally {
      installing = false;
    }
  }

  async function copyManualCommand() {
    if (!status?.manualCommand) return;
    if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(status.manualCommand);
    }
    globalToast(
      "success",
      t("settings.cli.copied_toast", {
        default: "Copied manual install command to clipboard",
      }),
    );
  }

  onMount(() => {
    void refreshStatus();
  });
</script>

<SettingsSection
  title={t("settings.cli.title", { default: "Terminal CLI (cui)" })}
  icon="Terminal"
  description={t("settings.cli.desc", {
    default:
      "Link the bundled `cui` binary into your PATH so AI agents, MCP clients, and terminal workflows stay synced with this app version.",
  })}
>
  <div class="cli-inst-body">
    <div class="cli-inst-top">
      <div class="cli-inst-meta">
        {#if status}
          <span
            class="badge {status.status === 'app'
              ? 'badge-running'
              : status.status === 'other'
                ? 'badge-starting'
                : 'badge-stopped'}"
          >
            {status.status === "app"
              ? t("settings.cli.status_app", { default: "LINKED TO APP" })
              : status.status === "other"
                ? t("settings.cli.status_other", { default: "EXTERNAL CLI FOUND" })
                : t("settings.cli.status_missing", { default: "NOT LINKED" })}
          </span>
          <code class="cli-inst-mono">{status.targetPath}</code>
        {/if}
      </div>
      <div class="cli-inst-actions">
        <button
          type="button"
          class="btn btn-ghost"
          disabled={loading || installing}
          onclick={() => void refreshStatus()}
        >
          <Icon name="Refresh" size={14} />
          {t("settings.cli.refresh", { default: "Refresh" })}
        </button>
        {#if status && status.canInstall}
          <button
            type="button"
            class="btn btn-primary"
            disabled={installing}
            onclick={() => void handleInstall()}
          >
            <Icon name="Terminal" size={14} />
            {installing
              ? t("settings.cli.installing", { default: "Installing…" })
              : status.status === "app"
                ? t("settings.cli.relink_btn", { default: "Relink cui CLI" })
                : t("settings.cli.install_btn", { default: "Install cui CLI" })}
          </button>
        {/if}
      </div>
    </div>

    {#if status?.translocated}
      <div class="cli-inst-warn" role="alert">
        <Icon name="Warning" size={14} />
        <span>
          {t("settings.cli.translocated_warn", {
            default:
              "macOS App Translocation detected. Drag ColimaUI.app to /Applications and relaunch before linking `cui`.",
          })}
        </span>
      </div>
    {:else if status?.hint}
      <div class="cli-inst-muted">{status.hint}</div>
    {/if}

    {#if status?.installedPath}
      <div class="cli-inst-muted">
        {t("settings.cli.active_path", { default: "Active binary" })}:
        <code class="cli-inst-mono">{status.installedPath}</code>
      </div>
    {/if}

    {#if status?.manualCommand}
      <div class="cli-inst-cmd-row">
        <code class="cli-inst-cmd">{status.manualCommand}</code>
        <button
          type="button"
          class="btn btn-ghost"
          onclick={() => void copyManualCommand()}
        >
          {t("settings.cli.copy_cmd", { default: "Copy" })}
        </button>
      </div>
    {/if}

    {#if errorMsg}
      <div class="cli-inst-err">{errorMsg}</div>
    {/if}
  </div>
</SettingsSection>

<style>
  .cli-inst-body {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  .cli-inst-top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    flex-wrap: wrap;
  }

  .cli-inst-meta,
  .cli-inst-actions {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }

  .cli-inst-mono {
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    color: var(--text-secondary);
  }

  .cli-inst-muted {
    font-size: var(--text-xs);
    color: var(--text-muted);
  }

  .cli-inst-warn {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 8px 10px;
    border-radius: var(--radius-md);
    border: 1px solid var(--accent-yellow);
    background: var(--bg-primary);
    color: var(--accent-yellow);
    font-size: var(--text-xs);
  }

  .cli-inst-err {
    font-size: var(--text-xs);
    color: var(--accent-red);
  }

  .cli-inst-cmd-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    padding: 8px 10px;
    border-radius: var(--radius-md);
    background: var(--bg-primary);
    border: 1px solid var(--border-subtle);
  }

  .cli-inst-cmd {
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    color: var(--text-secondary);
    overflow-x: auto;
    white-space: nowrap;
  }
</style>
