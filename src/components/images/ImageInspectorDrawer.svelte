<script lang="ts">
  import {
    dockerApi,
    type ImageLayersReport,
  } from "../../lib/api/docker";
  import type { ContainerFilePreview, ContainerFsEntry } from "../../lib/api/watchFs";
  import { t } from "../../lib/i18n.svelte";

  interface Props {
    imageId: string;
    imageRef: string;
    inspectData: string;
  }

  let { imageId, imageRef, inspectData }: Props = $props();

  let activeTab = $state<"overview" | "layers" | "files">("overview");
  let layersReport = $state<ImageLayersReport | null>(null);
  let layersLoading = $state(false);
  let layersError = $state<string | null>(null);

  let currentPath = $state("/");
  let fsEntries = $state<ContainerFsEntry[]>([]);
  let fsLoading = $state(false);
  let fsError = $state<string | null>(null);
  let preview = $state<ContainerFilePreview | null>(null);
  let previewLoading = $state(false);

  const targetRef = $derived(imageRef || imageId);

  function formatBytes(bytes: number): string {
    if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
    const units = ["B", "KB", "MB", "GB"];
    let idx = 0;
    let val = bytes;
    while (val >= 1024 && idx < units.length - 1) {
      val /= 1024;
      idx += 1;
    }
    return idx === 0 ? `${Math.round(val)} B` : `${val.toFixed(1)} ${units[idx]}`;
  }

  const maxLayerBytes = $derived(
    Math.max(1, ...(layersReport?.layers.map((l) => l.sizeBytes) ?? [1])),
  );

  const pathSegments = $derived(
    currentPath === "/"
      ? []
      : currentPath
          .split("/")
          .filter(Boolean)
          .map((seg, idx, arr) => ({
            label: seg,
            path: `/${arr.slice(0, idx + 1).join("/")}`,
          })),
  );

  async function loadLayers() {
    layersLoading = true;
    layersError = null;
    try {
      layersReport = await dockerApi.imageLayers(targetRef);
    } catch (e) {
      layersError = String(e);
    } finally {
      layersLoading = false;
    }
  }

  async function browseDir(path: string) {
    fsLoading = true;
    fsError = null;
    preview = null;
    try {
      const rows = await dockerApi.imageFsBrowse(targetRef, path);
      currentPath = path;
      fsEntries = rows;
    } catch (e) {
      fsError = String(e);
    } finally {
      fsLoading = false;
    }
  }

  async function openEntry(entry: ContainerFsEntry) {
    if (entry.isDir) {
      await browseDir(entry.path);
      return;
    }
    if (entry.isSymlink) {
      fsError = t("images.inspector.symlink_blocked", {
        default: "Read-only preview blocks direct symlink targets ({path}).",
        path: entry.path,
      });
      return;
    }
    previewLoading = true;
    fsError = null;
    try {
      preview = await dockerApi.imageFsPreview(targetRef, entry.path);
    } catch (e) {
      fsError = String(e);
    } finally {
      previewLoading = false;
    }
  }

  function selectTab(tab: "overview" | "layers" | "files") {
    activeTab = tab;
    if (tab === "layers" && !layersReport && !layersLoading) {
      void loadLayers();
    } else if (tab === "files" && fsEntries.length === 0 && !fsLoading && !fsError) {
      void browseDir("/");
    }
  }
</script>

<div class="vtable-expanded img-insp-wrap">
  <div class="img-insp-tabs" role="tablist">
    <button
      type="button"
      role="tab"
      aria-selected={activeTab === "overview"}
      class={["img-insp-tab", { "img-insp-tab-active": activeTab === "overview" }]}
      onclick={() => selectTab("overview")}
    >
      {t("images.inspector.tab_overview", { default: "Overview JSON" })}
    </button>
    <button
      type="button"
      role="tab"
      aria-selected={activeTab === "layers"}
      class={["img-insp-tab", { "img-insp-tab-active": activeTab === "layers" }]}
      onclick={() => selectTab("layers")}
    >
      {t("images.inspector.tab_layers", { default: "Layers" })}
    </button>
    <button
      type="button"
      role="tab"
      aria-selected={activeTab === "files"}
      class={["img-insp-tab", { "img-insp-tab-active": activeTab === "files" }]}
      onclick={() => selectTab("files")}
    >
      {t("images.inspector.tab_files", { default: "Files (Read-Only)" })}
    </button>
  </div>

  {#if activeTab === "overview"}
    <pre class="img-insp-pre">{inspectData}</pre>
  {:else if activeTab === "layers"}
    <div class="img-insp-pane">
      {#if layersLoading}
        <div class="img-insp-muted">
          {t("images.inspector.loading_layers", { default: "Loading image layers…" })}
        </div>
      {:else if layersError}
        <div class="img-insp-err" role="alert">{layersError}</div>
      {:else if layersReport}
        <div class="img-insp-meta-row">
          {#if layersReport.architecture || layersReport.os}
            <span class="img-insp-pill">{layersReport.os}/{layersReport.architecture}</span>
          {/if}
          <span class="img-insp-pill">
            {t("images.inspector.layer_count", {
              default: "{count} layers",
              count: layersReport.layerCount,
            })}
          </span>
          <span class="img-insp-pill">{formatBytes(layersReport.totalSizeBytes)}</span>
        </div>

        <div class="img-insp-layers">
          {#each layersReport.layers as layer, idx (`${idx}-${layer.id}`)}
            {const pct = $derived(Math.max(2, Math.round((layer.sizeBytes / maxLayerBytes) * 100)))}
            <div class="img-layer-row">
              <div class="img-layer-top">
                <code class="img-layer-cmd">{layer.createdBy || layer.comment || layer.id}</code>
                <span class="img-layer-size">{layer.size}</span>
              </div>
              <div class="img-layer-bar-track">
                <div class="img-layer-bar-fill" style={`width: ${pct}%;`}></div>
              </div>
            </div>
          {/each}
        </div>
      {/if}
    </div>
  {:else}
    <div class="img-insp-pane">
      <div class="img-fs-bar">
        <div class="img-fs-crumbs">
          <button type="button" class="btn btn-ghost img-fs-crumb" onclick={() => void browseDir("/")}>
            /
          </button>
          {#each pathSegments as seg (seg.path)}
            <span class="img-insp-muted">/</span>
            <button
              type="button"
              class="btn btn-ghost img-fs-crumb"
              onclick={() => void browseDir(seg.path)}
            >
              {seg.label}
            </button>
          {/each}
        </div>
        <button
          type="button"
          class="btn btn-ghost img-fs-crumb"
          disabled={fsLoading}
          onclick={() => void browseDir(currentPath)}
        >
          {t("common.refresh", { default: "Refresh" })}
        </button>
      </div>

      {#if fsError}
        <div class="img-insp-err" role="alert">{fsError}</div>
      {/if}

      <div class="img-fs-grid">
        <div class="img-fs-list">
          {#if fsLoading}
            <div class="img-insp-muted">
              {t("images.inspector.loading_fs", { default: "Inspecting exported image archive…" })}
            </div>
          {:else if fsEntries.length === 0}
            <div class="img-insp-muted">
              {t("images.inspector.empty_dir", { default: "Directory is empty." })}
            </div>
          {:else}
            {#each fsEntries as entry (entry.path)}
              <button
                type="button"
                class="img-fs-entry"
                onclick={() => void openEntry(entry)}
              >
                <span class="img-fs-name">
                  {entry.isDir ? `📁 ${entry.name}/` : entry.isSymlink ? `🔗 ${entry.name}` : `📄 ${entry.name}`}
                </span>
                <span class="img-fs-meta">{entry.mode} · {entry.isDir ? "-" : formatBytes(entry.size)}</span>
              </button>
            {/each}
          {/if}
        </div>

        <div class="img-fs-preview">
          {#if previewLoading}
            <div class="img-insp-muted">
              {t("common.loading", { default: "Loading..." })}
            </div>
          {:else if preview}
            <div class="img-insp-meta-row">
              <span class="img-insp-pill">{preview.path}</span>
              <span class="img-insp-pill">{formatBytes(preview.sizeBytes)}</span>
              {#if preview.truncated}
                <span class="img-insp-pill">{t("images.inspector.truncated", { default: "Truncated (256 KiB)" })}</span>
              {/if}
            </div>
            {#if preview.isBinary}
              <div class="img-insp-muted">
                {t("images.inspector.binary_notice", {
                  default: "Binary payload detected; text preview omitted.",
                })}
              </div>
            {:else}
              <pre class="img-insp-pre">{preview.content}</pre>
            {/if}
          {:else}
            <div class="img-insp-muted">
              {t("images.inspector.select_file", {
                default: "Select a regular file inside the image to preview contents (secrets redacted).",
              })}
            </div>
          {/if}
        </div>
      </div>
    </div>
  {/if}
</div>

<style>
  .img-insp-wrap {
    padding: 12px 16px;
    background: var(--bg-app);
    border-bottom: 1px solid var(--border-subtle);
  }

  .img-insp-tabs {
    display: flex;
    gap: 6px;
    margin-bottom: 10px;
    border-bottom: 1px solid var(--border-subtle);
    padding-bottom: 8px;
  }

  .img-insp-tab {
    background: transparent;
    border: 1px solid transparent;
    border-radius: var(--radius-sm);
    padding: 4px 10px;
    font-size: var(--text-xs);
    color: var(--text-secondary);
    cursor: pointer;
  }

  .img-insp-tab-active {
    background: var(--surface-selected);
    border-color: var(--border-accent);
    color: var(--accent-blue);
    font-weight: 600;
  }

  .img-insp-pre {
    margin: 0;
    font-size: var(--text-xs);
    color: var(--text-secondary);
    overflow: auto;
    max-height: 280px;
  }

  .img-insp-pane {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  .img-insp-meta-row,
  .img-fs-bar,
  .img-fs-crumbs {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-wrap: wrap;
  }

  .img-fs-bar {
    justify-content: space-between;
  }

  .img-insp-pill {
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    padding: 2px 7px;
    border-radius: var(--radius-sm);
    background: var(--bg-secondary);
    border: 1px solid var(--border-subtle);
    color: var(--text-secondary);
  }

  .img-insp-layers {
    display: flex;
    flex-direction: column;
    gap: 6px;
    max-height: 260px;
    overflow-y: auto;
  }

  .img-layer-row {
    padding: 6px 8px;
    border-radius: var(--radius-sm);
    background: var(--bg-secondary);
    border: 1px solid var(--border-subtle);
  }

  .img-layer-top {
    display: flex;
    justify-content: space-between;
    gap: 10px;
    font-size: var(--text-xs);
    margin-bottom: 4px;
  }

  .img-layer-cmd {
    font-family: var(--font-mono);
    color: var(--text-primary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .img-layer-size {
    font-family: var(--font-mono);
    color: var(--accent-blue);
    white-space: nowrap;
  }

  .img-layer-bar-track {
    height: 4px;
    border-radius: var(--radius-sm);
    background: var(--bg-primary);
    overflow: hidden;
  }

  .img-layer-bar-fill {
    height: 100%;
    background: var(--accent-blue);
  }

  .img-fs-crumb {
    padding: 2px 6px;
    font-family: var(--font-mono);
    font-size: var(--text-xs);
  }

  .img-fs-grid {
    display: grid;
    grid-template-columns: minmax(220px, 1fr) minmax(240px, 1.3fr);
    gap: 10px;
  }

  @container main-pane (inline-size < 680px) {
    .img-fs-grid {
      grid-template-columns: 1fr;
    }
  }

  .img-fs-list,
  .img-fs-preview {
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-md);
    background: var(--bg-secondary);
    padding: 8px;
    max-height: 260px;
    overflow: auto;
  }

  .img-fs-entry {
    width: 100%;
    display: flex;
    justify-content: space-between;
    gap: 8px;
    padding: 5px 6px;
    background: transparent;
    border: none;
    border-radius: var(--radius-sm);
    color: var(--text-primary);
    font-size: var(--text-xs);
    cursor: pointer;
    text-align: left;
  }

  .img-fs-entry:hover {
    background: var(--bg-primary);
  }

  .img-fs-name {
    font-family: var(--font-mono);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .img-fs-meta,
  .img-insp-muted {
    font-size: var(--text-xs);
    color: var(--text-muted);
  }

  .img-insp-err {
    font-size: var(--text-xs);
    color: var(--accent-red);
  }
</style>
