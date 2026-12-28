<script lang="ts" module>
  export interface ContainerFsEntry {
    name: string;
    path: string;
    isDir: boolean;
    isSymlink: boolean;
    size: number;
    mode: string;
    modified: string;
  }

  export interface ContainerFilePreview {
    path: string;
    content: string;
    truncated: boolean;
    isBinary: boolean;
    sizeBytes: number;
  }

  export interface ReadOnlyFsView {
    containerId: string;
    subpath: string;
    hostDir: string;
    fileCount: number;
    totalBytes: number;
    opened: boolean;
  }
</script>

<script lang="ts">
  import { t } from "../../lib/i18n.svelte";

  interface Props {
    open: boolean;
    containerId: string;
    containerName?: string;
    currentPath?: string;
    entries?: ContainerFsEntry[];
    preview?: ContainerFilePreview | null;
    lastView?: ReadOnlyFsView | null;
    loading?: boolean;
    previewLoading?: boolean;
    openingFinder?: boolean;
    error?: string | null;
    onNavigate?: (path: string) => void;
    onSelectFile?: (entry: ContainerFsEntry) => void;
    onOpenFinder?: (subpath: string) => void;
    onClose?: () => void;
  }

  let {
    open,
    containerId,
    containerName = "",
    currentPath = "/",
    entries = [],
    preview = null,
    lastView = null,
    loading = false,
    previewLoading = false,
    openingFinder = false,
    error = null,
    onNavigate,
    onSelectFile,
    onOpenFinder,
    onClose,
  }: Props = $props();

  let pathDraft = $derived(currentPath || "/");

  const breadcrumbs = $derived.by(() => {
    const clean = (currentPath || "/").replace(/\/+$/, "") || "/";
    if (clean === "/") return [] as { label: string; path: string }[];
    const parts = clean.split("/").filter(Boolean);
    return parts.map((label, idx) => ({
      label,
      path: `/${parts.slice(0, idx + 1).join("/")}`,
    }));
  });

  const parentPath = $derived.by(() => {
    const clean = (currentPath || "/").replace(/\/+$/, "") || "/";
    if (clean === "/") return null;
    const idx = clean.lastIndexOf("/");
    return idx <= 0 ? "/" : clean.slice(0, idx);
  });

  function formatBytes(bytes: number): string {
    if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
    if (bytes < 1024) return `${bytes} B`;
    if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KiB`;
    return `${(bytes / (1024 * 1024)).toFixed(1)} MiB`;
  }

  function handlePathSubmit(e: Event) {
    e.preventDefault();
    const target = pathDraft.trim() || "/";
    onNavigate?.(target);
  }

  function handleEntryClick(entry: ContainerFsEntry) {
    if (entry.isDir) {
      onNavigate?.(entry.path);
    } else {
      onSelectFile?.(entry);
    }
  }
</script>

{#if open}
  <div
    class="fs-drawer-overlay"
    role="presentation"
    onclick={() => onClose?.()}
  >
    <aside
      class="fs-drawer"
      role="dialog"
      aria-modal="true"
      aria-label={t("containers.fs_drawer.title", { default: "Container Filesystem" })}
      onclick={(e) => e.stopPropagation()}
    >
      <header class="fs-drawer-header">
        <div class="fs-drawer-title-group">
          <div class="fs-drawer-title-row">
            <h2 class="fs-drawer-title">
              {t("containers.fs_drawer.title", { default: "Container Filesystem" })}
            </h2>
            <span class="fs-readonly-pill">
              {t("containers.fs_drawer.readonly_badge", { default: "Read-Only" })}
            </span>
          </div>
          <p class="fs-drawer-subtitle">
            {containerName ? `${containerName} · ` : ""}{containerId}
          </p>
        </div>

        <div class="fs-drawer-actions">
          <button
            type="button"
            class="btn btn-primary fs-finder-btn"
            disabled={openingFinder}
            onclick={() => onOpenFinder?.(currentPath || "/")}
          >
            <svg
              width="14"
              height="14"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              stroke-width="2"
              stroke-linecap="round"
              stroke-linejoin="round"
              aria-hidden="true"
            >
              <path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z" />
            </svg>
            {openingFinder
              ? t("containers.fs_drawer.opening_finder", { default: "Opening in Finder..." })
              : t("containers.fs_drawer.open_finder", { default: "Open Read-Only in Finder" })}
          </button>
          <button
            type="button"
            class="btn btn-ghost btn-icon"
            aria-label={t("containers.fs_drawer.close", { default: "Close" })}
            onclick={() => onClose?.()}
          >
            <svg
              width="16"
              height="16"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              stroke-width="2"
              stroke-linecap="round"
              stroke-linejoin="round"
              aria-hidden="true"
            >
              <line x1="18" y1="6" x2="6" y2="18" />
              <line x1="6" y1="6" x2="18" y2="18" />
            </svg>
          </button>
        </div>
      </header>

      <div class="fs-nav-bar">
        <nav class="fs-breadcrumbs" aria-label={t("containers.fs_drawer.path_label", { default: "Container path" })}>
          {#if parentPath !== null}
            <button
              type="button"
              class="btn btn-ghost fs-crumb-btn"
              onclick={() => onNavigate?.(parentPath)}
              aria-label={t("containers.fs_drawer.up", { default: "Up" })}
            >
              ..
            </button>
          {/if}
          <button
            type="button"
            class="fs-crumb {currentPath === '/' ? 'active' : ''}"
            onclick={() => onNavigate?.("/")}
            aria-label={t("containers.fs_drawer.root", { default: "Root" })}
          >
            /
          </button>
          {#each breadcrumbs as crumb, idx (crumb.path)}
            <span class="fs-crumb-sep" aria-hidden="true">/</span>
            <button
              type="button"
              class="fs-crumb {idx === breadcrumbs.length - 1 ? 'active' : ''}"
              onclick={() => onNavigate?.(crumb.path)}
            >
              {crumb.label}
            </button>
          {/each}
        </nav>

        <form class="fs-path-form" onsubmit={handlePathSubmit}>
          <input
            class="input fs-path-input"
            type="text"
            aria-label={t("containers.fs_drawer.path_label", { default: "Container path" })}
            bind:value={pathDraft}
          />
          <button type="submit" class="btn btn-ghost fs-go-btn">
            {t("containers.fs_drawer.go", { default: "Go" })}
          </button>
        </form>
      </div>

      {#if error}
        <div class="fs-banner fs-banner-error" role="alert">
          {error}
        </div>
      {/if}

      {#if lastView}
        <div class="fs-banner fs-banner-info">
          {t("containers.fs_drawer.snapshot_ready", {
            default: "Read-only snapshot ({files} files, {size}) mounted at {dir}",
            files: lastView.fileCount,
            size: formatBytes(lastView.totalBytes),
            dir: lastView.hostDir,
          })}
        </div>
      {/if}

      <div class="fs-drawer-body">
        <section class="fs-entries-pane">
          {#if loading}
            <div class="fs-state-box" aria-live="polite">
              <span class="fs-spinner" aria-hidden="true"></span>
              <span>{t("containers.fs_drawer.loading", { default: "Loading directory..." })}</span>
            </div>
          {:else if entries.length === 0}
            <div class="fs-state-box">
              <span>{t("containers.fs_drawer.empty_dir", { default: "This directory is empty." })}</span>
            </div>
          {:else}
            <ul class="fs-entry-list">
              {#each entries as entry (entry.path)}
                {const selected = $derived(preview?.path === entry.path)}
                <li>
                  <button
                    type="button"
                    class="fs-entry-row {selected ? 'selected' : ''}"
                    onclick={() => handleEntryClick(entry)}
                  >
                    <span class="fs-entry-icon" aria-hidden="true">
                      {#if entry.isDir}
                        <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                          <path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z" />
                        </svg>
                      {:else}
                        <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                          <path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z" />
                          <polyline points="14 2 14 8 20 8" />
                        </svg>
                      {/if}
                    </span>
                    <span class="fs-entry-name">{entry.name}</span>
                    {#if entry.isSymlink}
                      <span class="fs-entry-tag">
                        {t("containers.fs_drawer.symlink_badge", { default: "symlink" })}
                      </span>
                    {/if}
                    <span class="fs-entry-mode">{entry.mode}</span>
                    <span class="fs-entry-size">{entry.isDir ? "—" : formatBytes(entry.size)}</span>
                  </button>
                </li>
              {/each}
            </ul>
          {/if}
        </section>

        <section class="fs-preview-pane">
          {#if previewLoading}
            <div class="fs-state-box" aria-live="polite">
              <span class="fs-spinner" aria-hidden="true"></span>
              <span>
                {t("containers.fs_drawer.loading_preview", {
                  default: "Loading read-only preview...",
                })}
              </span>
            </div>
          {:else if preview}
            <div class="fs-preview-header">
              <span class="fs-preview-path" title={preview.path}>{preview.path}</span>
              <div class="fs-preview-badges">
                <span class="fs-meta-pill">{formatBytes(preview.sizeBytes)}</span>
                <span class="fs-meta-pill">
                  {t("containers.fs_drawer.redacted_badge", { default: "Redacted" })}
                </span>
                {#if preview.truncated}
                  <span class="fs-meta-pill fs-meta-warn">
                    {t("containers.fs_drawer.truncated_badge", { default: "Truncated (256 KiB cap)" })}
                  </span>
                {/if}
              </div>
            </div>
            {#if preview.isBinary}
              <div class="fs-state-box">
                <p class="fs-binary-text">
                  {t("containers.fs_drawer.binary_notice", {
                    default: "Binary file preview is disabled in read-only text mode.",
                  })}
                </p>
                <button
                  type="button"
                  class="btn btn-ghost"
                  disabled={openingFinder}
                  onclick={() => onOpenFinder?.(currentPath || "/")}
                >
                  {t("containers.fs_drawer.open_finder", { default: "Open Read-Only in Finder" })}
                </button>
              </div>
            {:else}
              <pre class="fs-preview-code"><code>{preview.content}</code></pre>
            {/if}
          {:else}
            <div class="fs-state-box">
              <span>
                {t("containers.fs_drawer.select_file_hint", {
                  default:
                    "Select a file to inspect its redacted read-only contents (up to 256 KiB).",
                })}
              </span>
            </div>
          {/if}
        </section>
      </div>
    </aside>
  </div>
{/if}

<style>
  .fs-drawer-overlay {
    position: fixed;
    inset: 0;
    background: var(--bg-overlay);
    z-index: 120;
    display: flex;
    justify-content: flex-end;
  }

  .fs-drawer {
    width: min(880px, 94vw);
    height: 100%;
    background: var(--bg-card);
    border-left: 1px solid var(--border-primary);
    box-shadow: var(--shadow-xl);
    display: flex;
    flex-direction: column;
    overflow: hidden;
  }

  .fs-drawer-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 16px 20px;
    border-bottom: 1px solid var(--border-primary);
    flex-wrap: wrap;
  }

  .fs-drawer-title-group {
    min-width: 0;
  }

  .fs-drawer-title-row {
    display: flex;
    align-items: center;
    gap: 8px;
  }

  .fs-drawer-title {
    margin: 0;
    font-size: var(--text-lg);
    font-weight: 700;
    color: var(--text-primary);
  }

  .fs-readonly-pill {
    display: inline-flex;
    align-items: center;
    padding: 2px 8px;
    border-radius: var(--radius-full);
    font-size: var(--text-xs);
    font-weight: 600;
    color: var(--accent-cyan);
    background: var(--accent-cyan-glow);
    border: 1px solid var(--accent-cyan);
  }

  .fs-drawer-subtitle {
    margin: 4px 0 0;
    font-size: var(--text-xs);
    font-family: var(--font-mono);
    color: var(--text-muted);
    word-break: break-all;
  }

  .fs-drawer-actions {
    display: flex;
    align-items: center;
    gap: 8px;
  }

  .fs-finder-btn {
    font-size: var(--text-xs);
  }

  .fs-nav-bar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    padding: 10px 20px;
    border-bottom: 1px solid var(--border-subtle);
    background: var(--surface-inset);
    flex-wrap: wrap;
  }

  .fs-breadcrumbs {
    display: flex;
    align-items: center;
    gap: 4px;
    flex-wrap: wrap;
    min-width: 0;
  }

  .fs-crumb-btn {
    padding: 2px 8px;
    font-size: var(--text-xs);
    font-family: var(--font-mono);
  }

  .fs-crumb {
    border: none;
    background: transparent;
    color: var(--text-secondary);
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    padding: 3px 6px;
    border-radius: var(--radius-sm);
    cursor: pointer;
    transition: background var(--transition-fast), color var(--transition-fast);
  }

  .fs-crumb:hover,
  .fs-crumb.active {
    background: var(--surface-selected);
    color: var(--accent-blue);
  }

  .fs-crumb-sep {
    color: var(--text-muted);
    font-size: var(--text-xs);
  }

  .fs-path-form {
    display: flex;
    align-items: center;
    gap: 6px;
  }

  .fs-path-input {
    width: 220px;
    padding: 5px 10px;
    font-family: var(--font-mono);
    font-size: var(--text-xs);
  }

  .fs-go-btn {
    padding: 4px 10px;
    font-size: var(--text-xs);
  }

  .fs-banner {
    padding: 8px 20px;
    font-size: var(--text-xs);
    font-family: var(--font-mono);
    border-bottom: 1px solid var(--border-subtle);
  }

  .fs-banner-error {
    background: var(--accent-red-glow);
    color: var(--accent-red);
  }

  .fs-banner-info {
    background: var(--surface-selected);
    color: var(--accent-blue);
  }

  .fs-drawer-body {
    flex: 1;
    min-height: 0;
    display: grid;
    grid-template-columns: minmax(260px, 1fr) minmax(300px, 1.2fr);
  }

  .fs-entries-pane {
    border-right: 1px solid var(--border-primary);
    overflow-y: auto;
    padding: 8px;
  }

  .fs-entry-list {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .fs-entry-row {
    width: 100%;
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 7px 10px;
    border: 1px solid transparent;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--text-primary);
    font-family: var(--font-sans);
    font-size: var(--text-xs);
    text-align: left;
    cursor: pointer;
    transition: background var(--transition-fast), border-color var(--transition-fast);
  }

  .fs-entry-row:hover {
    background: var(--bg-card-hover);
  }

  .fs-entry-row.selected {
    background: var(--surface-selected);
    border-color: var(--border-selected);
  }

  .fs-entry-icon {
    color: var(--accent-blue);
    display: inline-flex;
    flex-shrink: 0;
  }

  .fs-entry-name {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-family: var(--font-mono);
  }

  .fs-entry-tag {
    padding: 1px 6px;
    border-radius: var(--radius-full);
    background: var(--surface-inset);
    border: 1px solid var(--border-subtle);
    color: var(--text-muted);
    font-size: var(--text-xs);
  }

  .fs-entry-mode,
  .fs-entry-size {
    font-family: var(--font-mono);
    color: var(--text-muted);
    flex-shrink: 0;
  }

  .fs-preview-pane {
    display: flex;
    flex-direction: column;
    min-height: 0;
    overflow: hidden;
    background: var(--surface-inset);
  }

  .fs-preview-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    padding: 10px 14px;
    border-bottom: 1px solid var(--border-subtle);
    background: var(--bg-card);
    flex-wrap: wrap;
  }

  .fs-preview-path {
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    color: var(--text-primary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .fs-preview-badges {
    display: flex;
    align-items: center;
    gap: 6px;
  }

  .fs-meta-pill {
    padding: 2px 8px;
    border-radius: var(--radius-full);
    font-size: var(--text-xs);
    font-family: var(--font-mono);
    color: var(--text-secondary);
    background: var(--surface-inset);
    border: 1px solid var(--border-subtle);
  }

  .fs-meta-warn {
    color: var(--accent-yellow);
    border-color: var(--accent-yellow);
    background: var(--accent-yellow-glow);
  }

  .fs-preview-code {
    flex: 1;
    margin: 0;
    padding: 14px;
    overflow: auto;
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    line-height: 1.5;
    color: var(--text-primary);
    white-space: pre-wrap;
    word-break: break-word;
  }

  .fs-state-box {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 10px;
    padding: 32px 18px;
    text-align: center;
    font-size: var(--text-xs);
    color: var(--text-secondary);
    height: 100%;
  }

  .fs-binary-text {
    margin: 0;
    color: var(--text-secondary);
  }

  .fs-spinner {
    width: 16px;
    height: 16px;
    border-radius: var(--radius-full);
    border: 2px solid var(--border-primary);
    border-top-color: var(--accent-blue);
    animation: fs-drawer-spin 0.8s linear infinite;
  }

  @keyframes fs-drawer-spin {
    to {
      transform: rotate(360deg);
    }
  }

  @media (max-width: 720px) {
    .fs-drawer-body {
      grid-template-columns: 1fr;
      grid-template-rows: 1fr 1fr;
    }

    .fs-entries-pane {
      border-right: none;
      border-bottom: 1px solid var(--border-primary);
    }
  }
</style>
