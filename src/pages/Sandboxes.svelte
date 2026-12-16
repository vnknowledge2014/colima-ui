<script lang="ts">
  import { onMount } from "svelte";
  import {
    codingSandboxApi,
    type GitBranchInfo,
    type SandboxApplyReport,
    type SandboxDiffReport,
    type SandboxExecReport,
    type SandboxMcpConfigReport,
    type SandboxMeta,
    type SandboxPatchReport,
  } from "../lib/api/sandbox";
  import { globalToast } from "../lib/globalToast";
  import { t } from "../lib/i18n.svelte";
  import { confirm } from "../store/confirm.svelte";
  import Icon from "../components/Icon.svelte";
  import UnifiedDiffView from "../components/UnifiedDiffView.svelte";

  const SANDBOX_IMAGES = [
    "ubuntu:24.04",
    "node:22-bookworm",
    "rust:1-bookworm",
    "python:3.12-slim",
  ];

  let sandboxes = $state<SandboxMeta[]>([]);
  let loading = $state(true);
  let creating = $state(false);
  let busyId = $state<string | null>(null);
  let errorMsg = $state<string | null>(null);

  let sandboxName = $state("agent-fix");
  let repoPath = $state("");
  let selectedRef = $state("HEAD");
  let branches = $state<GitBranchInfo[]>([]);
  let loadingBranches = $state(false);
  let selectedImage = $state("ubuntu:24.04");
  let allowNetwork = $state(false);

  let selectedSandbox = $state<SandboxMeta | null>(null);
  let execCommandInput = $state("git status");
  let execReport = $state<SandboxExecReport | null>(null);
  let diffReport = $state<SandboxDiffReport | null>(null);
  let patchReport = $state<SandboxPatchReport | null>(null);
  let applyReport = $state<SandboxApplyReport | null>(null);
  let mcpConfig = $state<SandboxMcpConfigReport | null>(null);
  let detailBusy = $state(false);

  async function refreshList() {
    loading = true;
    errorMsg = null;
    try {
      const list = await codingSandboxApi.list();
      sandboxes = list;
      if (selectedSandbox) {
        const updated = list.find((s) => s.id === selectedSandbox?.id) ?? null;
        selectedSandbox = updated;
      }
    } catch (e) {
      errorMsg = String(e);
    } finally {
      loading = false;
    }
  }

  async function handleLoadBranches() {
    const rp = repoPath.trim();
    if (!rp) return;
    loadingBranches = true;
    errorMsg = null;
    try {
      const list = await codingSandboxApi.branches(rp);
      branches = list;
      const head = list.find((b) => b.isHead);
      if (head) selectedRef = head.name;
    } catch (e) {
      errorMsg = String(e);
    } finally {
      loadingBranches = false;
    }
  }

  async function handleCreate() {
    const cleanName = sandboxName.trim();
    const rp = repoPath.trim();
    if (!cleanName || !rp) return;
    creating = true;
    errorMsg = null;
    try {
      const created = await codingSandboxApi.create({
        name: cleanName,
        repo: rp,
        reference: selectedRef.trim() || "HEAD",
        image: selectedImage,
        allowNetwork,
      });
      globalToast(
        "success",
        t("sandboxes.created_toast", {
          default: "Created sandbox {id}",
          id: created.id,
        }),
      );
      await refreshList();
      await selectSandbox(created);
    } catch (e) {
      errorMsg = String(e);
      globalToast("error", String(e));
    } finally {
      creating = false;
    }
  }

  async function selectSandbox(sb: SandboxMeta) {
    selectedSandbox = sb;
    execReport = null;
    diffReport = null;
    patchReport = null;
    applyReport = null;
    mcpConfig = null;
    await Promise.allSettled([loadDiff(sb.id), loadMcp("sandbox", sb.id)]);
  }

  async function loadDiff(id: string) {
    detailBusy = true;
    try {
      diffReport = await codingSandboxApi.diff(id);
    } catch (e) {
      globalToast("error", String(e));
    } finally {
      detailBusy = false;
    }
  }

  async function handleRunExec() {
    if (!selectedSandbox) return;
    const parts = execCommandInput
      .trim()
      .split(/\s+/)
      .filter(Boolean);
    if (parts.length === 0) return;
    detailBusy = true;
    try {
      execReport = await codingSandboxApi.exec(selectedSandbox.id, parts);
      await loadDiff(selectedSandbox.id);
    } catch (e) {
      globalToast("error", String(e));
    } finally {
      detailBusy = false;
    }
  }

  async function handleExportPatch() {
    if (!selectedSandbox) return;
    detailBusy = true;
    try {
      patchReport = await codingSandboxApi.exportPatch(selectedSandbox.id);
      globalToast(
        "success",
        t("sandboxes.patch_exported_toast", {
          default: "Exported patch ({bytes} bytes)",
          bytes: patchReport.bytes,
        }),
      );
    } catch (e) {
      globalToast("error", String(e));
    } finally {
      detailBusy = false;
    }
  }

  async function handleCheckApply(dryRun: boolean) {
    if (!selectedSandbox) return;
    if (!dryRun) {
      const ok = await confirm({
        title: t("sandboxes.apply_confirm_title", {
          default: "Apply sandbox patch to host repository?",
        }),
        message: t("sandboxes.apply_confirm_msg", {
          default:
            "This will apply the sandbox diff directly onto {repo}. Clean check passed.",
          repo: selectedSandbox.repoPath,
        }),
        confirmText: t("sandboxes.apply_btn", { default: "Apply Patch" }),
        variant: "warning",
      });
      if (!ok) return;
    }
    detailBusy = true;
    try {
      applyReport = await codingSandboxApi.applyPatch(
        selectedSandbox.id,
        undefined,
        dryRun,
      );
      if (applyReport.applied) {
        globalToast("success", applyReport.message);
      }
    } catch (e) {
      globalToast("error", String(e));
    } finally {
      detailBusy = false;
    }
  }

  async function loadMcp(scope: "sandbox" | "repo", target: string) {
    try {
      mcpConfig = await codingSandboxApi.mcpConfig(scope, target);
    } catch {
      // Scoped MCP config preview is best-effort.
    }
  }

  async function copyMcpConfig() {
    if (!mcpConfig) return;
    const text = JSON.stringify(mcpConfig.mcpServersJson, null, 2);
    if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text);
    }
    globalToast(
      "success",
      t("sandboxes.mcp_copied_toast", {
        default: "Copied Scoped MCP config to clipboard",
      }),
    );
  }

  async function handleRemove(sb: SandboxMeta) {
    const ok = await confirm({
      title: t("sandboxes.delete_confirm_title", { default: "Delete Sandbox" }),
      message: t("sandboxes.delete_confirm_msg", {
        default: "Permanently remove sandbox {id} and its isolated workspace?",
        id: sb.id,
      }),
      confirmText: t("sandboxes.delete_btn", { default: "Delete" }),
      variant: "danger",
    });
    if (!ok) return;
    busyId = sb.id;
    try {
      await codingSandboxApi.remove(sb.id);
      if (selectedSandbox?.id === sb.id) {
        selectedSandbox = null;
      }
      globalToast(
        "success",
        t("sandboxes.removed_toast", {
          default: "Removed sandbox {id}",
          id: sb.id,
        }),
      );
      await refreshList();
    } catch (e) {
      globalToast("error", String(e));
    } finally {
      busyId = null;
    }
  }

  onMount(() => {
    void refreshList();
  });
</script>

<div class="content-header" data-tauri-drag-region>
  <div>
    <h1>{t("sandboxes.title", { default: "AI Coding Sandboxes" })}</h1>
    <div class="content-header-subtitle">
      {t("sandboxes.subtitle", {
        default:
          "Launch isolated Git archive containers with unified patch export and strictly Scoped MCP servers.",
      })}
    </div>
  </div>
  <div class="sb-header-actions">
    <button
      type="button"
      class="btn btn-ghost"
      disabled={loading}
      onclick={() => void refreshList()}
    >
      <Icon name="Refresh" size={14} />
      {t("sandboxes.refresh", { default: "Refresh" })}
    </button>
  </div>
</div>

<div class="content-body sb-page-stack">
  {#if errorMsg}
    <div class="sb-alert-error" role="alert">
      <Icon name="Warning" size={14} />
      <span>{errorMsg}</span>
    </div>
  {/if}

  <!-- Create Sandbox Card -->
  <section class="card sb-card">
    <div class="sb-card-header">
      <h2 class="sb-card-title">
        {t("sandboxes.create_heading", { default: "Create Git Sandbox" })}
      </h2>
    </div>
    <div class="sb-form-grid">
      <label class="sb-field">
        <span class="sb-label">
          {t("sandboxes.name_label", { default: "Sandbox Name" })}
        </span>
        <input
          type="text"
          class="input"
          placeholder="agent-fix"
          bind:value={sandboxName}
        />
      </label>

      <label class="sb-field">
        <span class="sb-label">
          {t("sandboxes.image_label", { default: "Base Image" })}
        </span>
        <select class="input select" bind:value={selectedImage}>
          {#each SANDBOX_IMAGES as img (img)}
            <option value={img}>{img}</option>
          {/each}
        </select>
      </label>

      <div class="sb-field sb-field-wide">
        <span class="sb-label">
          {t("sandboxes.repo_label", { default: "Host Git Repository Path" })}
        </span>
        <div class="sb-inline-row">
          <input
            type="text"
            class="input sb-flex-1"
            placeholder={t("sandboxes.repo_placeholder", {
              default: "/path/to/your/git/repo",
            })}
            bind:value={repoPath}
          />
          <button
            type="button"
            class="btn btn-ghost"
            disabled={loadingBranches || !repoPath.trim()}
            onclick={() => void handleLoadBranches()}
          >
            {loadingBranches
              ? t("sandboxes.loading_branches", { default: "Loading…" })
              : t("sandboxes.load_branches", { default: "Load Branches" })}
          </button>
        </div>
      </div>

      <label class="sb-field">
        <span class="sb-label">
          {t("sandboxes.branch_label", { default: "Git Reference / Branch" })}
        </span>
        {#if branches.length > 0}
          <select class="input select" bind:value={selectedRef}>
            <option value="HEAD">HEAD</option>
            {#each branches as b (b.name)}
              <option value={b.name}>{b.name} ({b.commit})</option>
            {/each}
          </select>
        {:else}
          <input type="text" class="input" bind:value={selectedRef} />
        {/if}
      </label>

      <label class="sb-checkbox-row">
        <input type="checkbox" class="checkbox" bind:checked={allowNetwork} />
        <span>
          {t("sandboxes.allow_network", {
            default: "Allow network access inside sandbox",
          })}
        </span>
      </label>
    </div>

    <div class="sb-form-footer">
      <button
        type="button"
        class="btn btn-primary"
        disabled={creating || !sandboxName.trim() || !repoPath.trim()}
        onclick={() => void handleCreate()}
      >
        {creating
          ? t("sandboxes.creating", { default: "Creating Sandbox…" })
          : t("sandboxes.create_btn", { default: "Create Sandbox" })}
      </button>
    </div>
  </section>

  <!-- Active Sandboxes List -->
  <section class="card sb-card">
    <div class="sb-card-header">
      <h2 class="sb-card-title">
        {t("sandboxes.list_heading", { default: "Sandboxes" })}
      </h2>
      <span class="sb-muted-mono">{sandboxes.length}</span>
    </div>

    {#if loading && sandboxes.length === 0}
      <div class="sb-empty">
        {t("sandboxes.loading", { default: "Loading sandboxes…" })}
      </div>
    {:else if sandboxes.length === 0}
      <div class="sb-empty">
        {t("sandboxes.empty", {
          default: "No sandboxes yet. Snapshot a local Git repository above to start.",
        })}
      </div>
    {:else}
      <div class="sb-list">
        {#each sandboxes as sb (sb.id)}
          <div
            class="sb-row"
            class:selected={selectedSandbox?.id === sb.id}
            data-testid={`sandbox-row-${sb.id}`}
          >
            <div class="sb-row-main">
              <div class="sb-row-top">
                <strong>{sb.name}</strong>
                <code class="sb-muted-mono">{sb.id}</code>
                <span class="badge {sb.status === 'running' || sb.status === 'workspace_ready' ? 'badge-running' : 'badge-stopped'}">
                  {sb.status}
                </span>
                <span class="badge">{sb.image}</span>
                <code class="sb-muted-mono">{sb.reference}@{sb.baseCommit.slice(0, 8)}</code>
              </div>
              <div class="sb-muted-mono">{sb.repoPath}</div>
            </div>
            <div class="sb-row-actions">
              <button
                type="button"
                class="btn btn-ghost"
                onclick={() => void selectSandbox(sb)}
              >
                {t("sandboxes.inspect_btn", { default: "Inspect & Diff" })}
              </button>
              <button
                type="button"
                class="btn btn-danger"
                disabled={busyId === sb.id}
                onclick={() => void handleRemove(sb)}
              >
                {t("sandboxes.delete_btn", { default: "Delete" })}
              </button>
            </div>
          </div>
        {/each}
      </div>
    {/if}
  </section>

  <!-- Inspector Drawer -->
  {#if selectedSandbox}
    <section class="card sb-card" data-testid="sandbox-inspector">
      <div class="sb-card-header">
        <div>
          <h2 class="sb-card-title">
            {selectedSandbox.name} (<code class="sb-muted-mono">{selectedSandbox.id}</code>)
          </h2>
          <div class="sb-muted-mono">{selectedSandbox.workspacePath}</div>
        </div>
        <div class="sb-inline-row">
          <button
            type="button"
            class="btn btn-ghost"
            disabled={detailBusy}
            onclick={() => selectedSandbox && void loadDiff(selectedSandbox.id)}
          >
            {t("sandboxes.refresh_diff", { default: "Refresh Diff" })}
          </button>
          <button
            type="button"
            class="btn btn-ghost"
            disabled={detailBusy}
            onclick={() => void handleExportPatch()}
          >
            {t("sandboxes.export_patch_btn", { default: "Export Patch" })}
          </button>
          <button
            type="button"
            class="btn btn-ghost"
            disabled={detailBusy}
            onclick={() => void handleCheckApply(true)}
          >
            {t("sandboxes.check_patch_btn", { default: "Check Patch" })}
          </button>
          <button
            type="button"
            class="btn btn-primary"
            disabled={detailBusy}
            onclick={() => void handleCheckApply(false)}
          >
            {t("sandboxes.apply_btn", { default: "Apply Patch" })}
          </button>
        </div>
      </div>

      <!-- Command Execution inside Sandbox Container -->
      {#if !selectedSandbox.workspaceOnly}
        <div class="sb-inline-row">
          <input
            type="text"
            class="input sb-flex-1"
            aria-label={t("sandboxes.exec_label", { default: "Sandbox command" })}
            bind:value={execCommandInput}
          />
          <button
            type="button"
            class="btn btn-primary"
            disabled={detailBusy}
            onclick={() => void handleRunExec()}
          >
            {t("sandboxes.exec_btn", { default: "Run" })}
          </button>
        </div>
      {/if}

      {#if execReport}
        <div class="sb-subbox">
          <div class="sb-muted-mono">exit={execReport.exitCode}</div>
          {#if execReport.stdout}
            <pre class="sb-pre">{execReport.stdout}</pre>
          {/if}
          {#if execReport.stderr}
            <pre class="sb-pre sb-stderr">{execReport.stderr}</pre>
          {/if}
        </div>
      {/if}

      {#if applyReport}
        <div class="sb-subbox">
          <strong>{applyReport.message}</strong>
        </div>
      {/if}

      <!-- Unified Diff -->
      {#if diffReport}
        <div class="sb-subbox">
          <div class="sb-card-header">
            <span class="sb-label">
              {t("sandboxes.diff_summary", {
                default: "{files} file(s) changed (+{ins} / -{del})",
                files: diffReport.filesChanged,
                ins: diffReport.insertions,
                del: diffReport.deletions,
              })}
            </span>
          </div>
          {#if diffReport.diff}
            <UnifiedDiffView diff={diffReport.diff} />
          {:else}
            <div class="sb-muted-mono">
              {t("sandboxes.no_changes", { default: "No uncommitted workspace edits yet." })}
            </div>
          {/if}
        </div>
      {/if}

      {#if patchReport}
        <div class="sb-subbox">
          <div class="sb-muted-mono">SHA-256: {patchReport.sha256}</div>
        </div>
      {/if}

      <!-- Scoped MCP Config -->
      {#if mcpConfig}
        <div class="sb-subbox">
          <div class="sb-card-header">
            <span class="sb-label">
              {t("sandboxes.scoped_mcp_title", {
                default: "Scoped MCP Config ({scope})",
                scope: mcpConfig.scope,
              })}
            </span>
            <div class="sb-inline-row">
              <button
                type="button"
                class="btn btn-ghost"
                onclick={() => selectedSandbox && void loadMcp("sandbox", selectedSandbox.id)}
              >
                {t("sandboxes.scope_sandbox", { default: "Scope: Sandbox" })}
              </button>
              <button
                type="button"
                class="btn btn-ghost"
                onclick={() => selectedSandbox && void loadMcp("repo", selectedSandbox.repoPath)}
              >
                {t("sandboxes.scope_repo", { default: "Scope: Repo" })}
              </button>
              <button type="button" class="btn btn-primary" onclick={() => void copyMcpConfig()}>
                {t("sandboxes.copy_mcp_btn", { default: "Copy MCP Config" })}
              </button>
            </div>
          </div>
          <pre class="sb-pre">{JSON.stringify(mcpConfig.mcpServersJson, null, 2)}</pre>
        </div>
      {/if}
    </section>
  {/if}
</div>

<style>
  .sb-page-stack {
    display: flex;
    flex-direction: column;
    gap: 16px;
  }

  .sb-card {
    padding: 16px;
    display: flex;
    flex-direction: column;
    gap: 12px;
  }

  .sb-card-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    flex-wrap: wrap;
  }

  .sb-card-title {
    margin: 0;
    font-size: var(--text-base);
    font-weight: 600;
    color: var(--text-primary);
  }

  .sb-form-grid {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(min(100%, 220px), 1fr));
    gap: 12px;
  }

  .sb-field {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .sb-field-wide {
    grid-column: 1 / -1;
  }

  .sb-label {
    font-size: var(--text-xs);
    font-weight: 600;
    color: var(--text-secondary);
  }

  .sb-inline-row {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }

  .sb-flex-1 {
    flex: 1;
    min-width: min(200px, 100%);
  }

  .sb-checkbox-row {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    min-height: 38px;
    font-size: var(--text-sm);
    font-weight: 500;
    color: var(--text-primary);
    align-self: end;
    padding: 0;
    cursor: pointer;
    user-select: none;
  }

  .sb-form-footer {
    display: flex;
    justify-content: flex-end;
  }

  .sb-list {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .sb-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 10px 12px;
    border-radius: var(--radius-md);
    border: 1px solid var(--border-subtle);
    background: var(--bg-primary);
    flex-wrap: wrap;
  }

  .sb-row.selected {
    border-color: var(--accent-blue);
  }

  .sb-row-main {
    display: flex;
    flex-direction: column;
    gap: 4px;
    min-width: 0;
    flex: 1;
  }

  .sb-row-top {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }

  .sb-row-actions,
  .sb-header-actions {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }

  .sb-subbox {
    padding: 10px 12px;
    border-radius: var(--radius-md);
    background: var(--bg-primary);
    border: 1px solid var(--border-subtle);
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .sb-muted-mono {
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    color: var(--text-muted);
    word-break: break-all;
  }

  .sb-pre {
    margin: 0;
    padding: 8px;
    border-radius: var(--radius-sm);
    background: var(--bg-secondary);
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    overflow-x: auto;
    color: var(--text-primary);
  }

  .sb-stderr {
    color: var(--accent-red);
  }

  .sb-empty {
    padding: 16px;
    text-align: center;
    font-size: var(--text-xs);
    color: var(--text-muted);
  }

  .sb-alert-error {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 8px 12px;
    border-radius: var(--radius-md);
    border: 1px solid var(--accent-red);
    background: var(--bg-secondary);
    color: var(--accent-red);
    font-size: var(--text-xs);
  }
</style>
