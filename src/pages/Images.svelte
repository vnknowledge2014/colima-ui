<script lang="ts">
  import { onMount } from "svelte";
  import { dockerApi, sysMethods } from "../lib/api";
  import { globalToast } from "../lib/globalToast";
  import { dockerState } from "../store.svelte";
  import * as Icons from "../components/Icons.svelte";
  import { t } from "../lib/i18n.svelte";
  import { normalizeError, errorMessage } from "../lib/errors";
  import { formatTimestamp, formatSize, truncateId } from "../lib/formatters";
  import { viewInTopology } from "../lib/topology-link";
  import { columnResize } from "../lib/columnResize";
  import { blockingCapability, capabilityNotice } from "../store/capabilities.svelte";
  import TransferDialog from "../components/transfer/TransferDialog.svelte";
  import BuildxBuildersPanel from "../components/images/BuildxBuildersPanel.svelte";
  import ImageInspectorDrawer from "../components/images/ImageInspectorDrawer.svelte";
  import ActionOverflowMenu from "../components/ActionOverflowMenu.svelte";
  import type { TransferMode } from "../lib/api/transfer";

  let activeView = $state<"images" | "buildx">("images");

  let searchTerm = $state("");
  let showPull = $state(false);
  let pullName = $state("");
  let actionLoading = $state<string | null>(null);
  let inspecting = $state<string | null>(null);
  let inspectData = $state<string>("");
  let showTag = $state<string | null>(null);
  let tagTarget = $state("");
  let selected = $state<Set<string>>(new Set());
  let batchLoading = $state(false);
  let confirm = $state<{ title: string; message: string; confirmLabel: string; danger: boolean; onConfirm: () => void; onCancel?: () => void } | null>(null);
  let runtimeName = $state("docker");
  /** Which transfer dialog is open, if any. Export carries the current selection. */
  let transfer = $state<{ mode: TransferMode; images: string[] } | null>(null);

  

  async function refreshImages() {
    try {
      const list = await dockerApi.listImages();
      dockerState.images = list;
      dockerState.imagesError = null;
    } catch (e) {
      dockerState.imagesError = errorMessage(normalizeError(e));
    }
  }

  onMount(() => {
    refreshImages();
    sysMethods.getRuntimeInfo().then(r => runtimeName = r).catch(() => {});

    const aiListener = async (e: Event) => {
      const customEvent = e as CustomEvent;
      const { payload, resolve } = customEvent.detail;
      const action = customEvent.type.replace("-image", "");
      try {
        if (action === "pull") {
          await handlePull(payload);
          resolve(`Successfully pulled image ${payload}`);
        } else if (action === "delete") {
          await handleRemove(payload, payload, true);
          resolve(`Successfully removed image ${payload}`);
        }
      } catch (err) {
        resolve(`Failed to ${action} image: ${err}`);
      }
    };

    window.addEventListener("pull-image", aiListener);
    window.addEventListener("delete-image", aiListener);

    return () => {
      window.removeEventListener("pull-image", aiListener);
      window.removeEventListener("delete-image", aiListener);
    };
  });

  $effect(() => {
    // Clear selection on search change
    if (searchTerm !== undefined) {
      selected = new Set();
    }
  });

  async function handlePull(overrideName?: string) {
    const name = (typeof overrideName === 'string' ? overrideName : pullName).trim();
    if (!name) return;
    globalToast("success", `Pulling image "${name}"... This may take a moment.`);
    pullName = "";
    showPull = false;
    try {
      await dockerApi.pullImage(name);
      globalToast("success", `Image "${name}" pulled successfully`);
      refreshImages();
    } catch (e) {
      globalToast("error", `Pull failed: ${e}`);
      throw e;
    }
  }

  async function handleRemove(imageId: string, name: string, forceDelete: boolean = false) {
    if (!forceDelete) {
      return new Promise<void>((resolve, reject) => {
        confirm = {
          title: "Remove Image", danger: true, confirmLabel: "Remove",
          message: `Remove image "${name}"?\n\nIf the image is used by running containers, they will be stopped and removed automatically.`,
          onConfirm: async () => {
            confirm = null;
            try {
              await executeRemove(imageId, name);
              resolve();
            } catch (e) { reject(e); }
          },
          onCancel: () => { confirm = null; reject("User cancelled"); }
        };
      });
    } else {
      await executeRemove(imageId, name);
    }
  }

  async function executeRemove(imageId: string, name: string) {
    actionLoading = imageId;
    try {
      await dockerApi.removeImage(imageId, true);
      selected = new Set();
      globalToast("success", `Image "${name}" removed`);
    } catch (e) {
      const msg = String(e);
      if (msg.includes("being used by running container")) {
        globalToast("error", `Cannot remove "${name}" — it is used by a running container. Stop the container first.`);
      } else if (msg.includes("cannot be forced")) {
        globalToast("error", `Cannot force-remove "${name}" — stop related containers first.`);
      } else {
        globalToast("error", msg);
      }
      throw e;
    } finally {
      actionLoading = null;
      refreshImages();
    }
  }

  async function handlePrune() {
    confirm = {
      title: "Prune Images", danger: false, confirmLabel: "Prune All",
      message: "Remove all unused images? This cannot be undone.",
      onConfirm: async () => {
        confirm = null;
        actionLoading = "prune";
        try {
          await dockerApi.pruneImages();
          selected = new Set();
          globalToast("success", "Unused images pruned");
        } catch (e) {
          globalToast("error", String(e));
        } finally {
          actionLoading = null;
          refreshImages();
        }
      },
      onCancel: () => { confirm = null; }
    };
  }

  async function handleInspect(imageId: string) {
    if (inspecting === imageId) { inspecting = null; return; }
    try {
      const data = await dockerApi.inspectImage(imageId);
      inspectData = data;
      inspecting = imageId;
    } catch (e) {
      globalToast("error", String(e));
    }
  }

  async function handleTag(source: string) {
    if (!tagTarget.trim()) return;
    actionLoading = "tag";
    try {
      await dockerApi.tagImage(source, tagTarget.trim());
      globalToast("success", `Image tagged as "${tagTarget}"`);
      showTag = null;
      tagTarget = "";
      refreshImages();
    } catch (e) {
      globalToast("error", String(e));
    } finally {
      actionLoading = null;
    }
  }

  async function handleBatchRemove() {
    const targets = filteredImages.filter(i => selected.has(i.Id));
    if (targets.length === 0) return;
    const names = targets.map(i => `${i.Repository}:${i.Tag}`);
    confirm = {
      title: "Remove Selected Images", danger: true, confirmLabel: `Remove ${names.length}`,
      message: `Remove ${names.length} image(s)?\n\n${names.join("\n")}\n\nThis cannot be undone.`,
      onConfirm: async () => {
        confirm = null;
        batchLoading = true;
        let ok_count = 0;
        for (const img of targets) {
          try { await dockerApi.removeImage(img.Id, true); ok_count++; } catch { /* continue removing the rest */ }
        }
        globalToast("success", `Removed ${ok_count} image(s)`);
        selected = new Set();
        batchLoading = false;
        refreshImages();
      },
      onCancel: () => { confirm = null; }
    };
  }

  function toggleSelect(id: string) {
    const next = new Set(selected);
    if (next.has(id)) next.delete(id);
    else next.add(id);
    selected = next;
  }
  
  function toggleAll() {
    if (selected.size === filteredImages.length) selected = new Set();
    else selected = new Set(filteredImages.map(i => i.Id));
  }

  /**
   * `docker save` takes references, not ids. A dangling image has no usable tag,
   * so fall back to its id — that is what the CLI accepts for those.
   */
  function exportTargets(): string[] {
    return filteredImages
      .filter(i => selected.has(i.Id))
      .map(i => (i.Repository && i.Repository !== "<none>" && i.Tag && i.Tag !== "<none>")
        ? `${i.Repository}:${i.Tag}`
        : i.Id);
  }

  let filteredImages = $derived(dockerState.images.filter(img => {
    if (!searchTerm) return true;
    const term = searchTerm.toLowerCase();
    return img.Repository.toLowerCase().includes(term) || img.Tag.toLowerCase().includes(term) || img.Id.toLowerCase().includes(term);
  }));

  let totalSize = $derived(dockerState.images.reduce((sum, img) => {
    const sizeStr = String(img.Size || '0');
    const match = sizeStr.match(/([\d.]+)\s*(GB|MB|KB|B)/i);
    if (match) {
      const val = parseFloat(match[1]);
      const unit = match[2].toUpperCase();
      if (unit === "GB") return sum + val * 1024;
      if (unit === "MB") return sum + val;
      if (unit === "KB") return sum + val / 1024;
      if (unit === "B") return sum + val / (1024 * 1024);
    }
    const num = parseFloat(sizeStr);
    if (!isNaN(num) && num > 0) return sum + num / (1024 * 1024);
    return sum;
  }, 0));

</script>

<div class="content-header" data-tauri-drag-region>
  <h1>
    {t('images.title', { default: 'Images' })}
    <span style="font-size: var(--text-sm); color: var(--text-muted); font-weight: 400; margin-left: 12px;" title={`${dockerState.images.length} ${t('images.count', { default: 'images' })} · ${totalSize > 1024 ? `${(totalSize / 1024).toFixed(1)} GB` : `${totalSize.toFixed(0)} MB`}`}>
      {dockerState.images.length} {t('images.count', { default: 'images' })} · {totalSize > 1024 ? `${(totalSize / 1024).toFixed(1)} GB` : `${totalSize.toFixed(0)} MB`}
    </span>
    {#if runtimeName}
      <span class="header-badge" style="font-size: var(--text-xs); background: var(--bg-secondary); border: 1px solid var(--border-primary); padding: 2px 8px; border-radius: 12px; margin-left: 12px; color: var(--text-muted);">
        {#if runtimeName === "podman"}
          🦭 Podman
        {:else if runtimeName === "containerd"}
          📦 Containerd
        {:else}
          {@html Icons.Docker} Docker
        {/if}
      </span>
    {/if}
  </h1>
  <div class="content-header-actions">
    <div class="img-view-tabs" role="tablist">
      <button
        type="button"
        role="tab"
        aria-selected={activeView === "images"}
        class="btn btn-ghost"
        class:active-action={activeView === "images"}
        onclick={() => (activeView = "images")}
      >
        {t('images.title', { default: 'Images' })}
      </button>
      <button
        type="button"
        role="tab"
        aria-selected={activeView === "buildx"}
        class="btn btn-ghost"
        class:active-action={activeView === "buildx"}
        onclick={() => (activeView = "buildx")}
      >
        {t('images.buildx.tab', { default: 'Buildx Builders' })}
      </button>
    </div>
    {#if activeView === "images"}
      <input class="input header-search" placeholder={t('images.search', { default: 'Search images...' })} bind:value={searchTerm} />
      <button class="btn btn-ghost toolbar-secondary" onclick={handlePrune} disabled={actionLoading === "prune"}>{actionLoading === "prune" ? t('images.pruning', { default: 'Pruning...' }) : t('images.prune', { default: 'Prune' })}</button>
      <button class="btn btn-ghost toolbar-secondary" onclick={() => transfer = { mode: "import", images: [] }}>{t('images.import', { default: 'Import TAR' })}</button>
      <!-- Export needs a selection: exporting "whatever is on screen" would be a
           surprising several-gigabyte write. -->
      <button class="btn btn-ghost toolbar-secondary" disabled={selected.size === 0} onclick={() => transfer = { mode: "export", images: exportTargets() }}>{t('images.export', { default: 'Export TAR' })}</button>
      <ActionOverflowMenu
        class="toolbar-overflow"
        label={t("common.more_actions", { default: "More actions" })}
        items={[
          {
            id: "prune",
            label: actionLoading === "prune" ? t('images.pruning', { default: 'Pruning...' }) : t('images.prune', { default: 'Prune' }),
            disabled: actionLoading === "prune",
            onSelect: () => { void handlePrune(); },
          },
          {
            id: "import",
            label: t('images.import', { default: 'Import TAR' }),
            onSelect: () => { transfer = { mode: "import", images: [] }; },
          },
          {
            id: "export",
            label: t('images.export', { default: 'Export TAR' }),
            disabled: selected.size === 0,
            onSelect: () => { transfer = { mode: "export", images: exportTargets() }; },
          },
        ]}
      />
      <button class="btn btn-primary" onclick={() => showPull = !showPull}>{t('images.pull', { default: 'Pull Image' })}</button>
    {/if}
  </div>
</div>

<div class="content-body">
  {#if activeView === "buildx"}
    <BuildxBuildersPanel />
  {:else}
  {#if showPull}
    <div class="card" style="margin-bottom: 16px; padding: 16px;">
      <h3 style="margin: 0 0 12px; font-size: var(--text-base);">{t('images.pull_title', { default: 'Pull Docker Image' })}</h3>
      <div style="display: flex; gap: 12px; align-items: flex-end; flex-wrap: wrap;">
        <div style="flex: 1;">
          <label for="pullImageName" style="display: block; font-size: var(--text-sm); color: var(--text-secondary); margin-bottom: 4px;">{t('images.name', { default: 'Image name' })}</label>
          <input id="pullImageName" class="input" bind:value={pullName} placeholder="nginx:latest, ubuntu:22.04, docker.io/library/redis..." style="width: 100%;" onkeydown={(e) => e.key === 'Enter' && handlePull()} autofocus />
        </div>
        <button class="btn btn-primary" onclick={() => handlePull()} disabled={!pullName.trim()}>{t('images.pull_action', { default: 'Pull' })}</button>
        <button class="btn btn-ghost" onclick={() => showPull = false}>{t('images.cancel', { default: 'Cancel' })}</button>
      </div>
    </div>
  {/if}

  {#if selected.size > 0}
    <div style="display: flex; align-items: center; flex-wrap: wrap; gap: 12px; padding: 10px 16px; margin-bottom: 12px; background: rgba(88,166,255,0.08); border: 1px solid rgba(88,166,255,0.25); border-radius: var(--radius-md);">
      <span style="font-size: var(--text-sm); color: var(--accent-blue); font-weight: 600;">{selected.size} {t('images.selected', { default: 'selected' })}</span>
      <div style="flex: 1;"></div>
      <button class="btn btn-ghost" style="font-size: var(--text-xs); color: var(--accent-red);" onclick={handleBatchRemove} disabled={batchLoading}>{batchLoading ? t('images.removing', { default: 'Removing...' }) : t('images.remove_selected', { default: 'Remove Selected' })}</button>
      <button class="btn btn-ghost" style="font-size: var(--text-xs);" onclick={() => selected = new Set()}>{t('images.clear', { default: 'Clear' })}</button>
    </div>
  {/if}

  {#if filteredImages.length > 0}
    <div class="vtable vtable-adaptive-images" use:columnResize style="--cols: 40px var(--col-1, minmax(180px, 1.85fr)) var(--col-2, minmax(162px, 1.15fr)) var(--col-3, 124px) var(--col-4, minmax(98px, 114px)) var(--col-5, 92px) minmax(168px, max-content);">
      <div class="vtable-x" tabindex="0" role="region" aria-label={t('images.title', { default: 'Images' })}>
      <div class="vtable-table">
      <div class="vtable-header">
        <div class="vtable-header-cell" style="text-align: center;">
          <input type="checkbox" class="checkbox" checked={filteredImages.length > 0 && selected.size === filteredImages.length} indeterminate={selected.size > 0 && selected.size < filteredImages.length} onchange={toggleAll} />
        </div>
        <div class="vtable-header-cell">{t('images.repository', { default: 'Repository' })}</div>
        <div class="vtable-header-cell">{t('images.tag', { default: 'Tag' })}</div>
        <div class="vtable-header-cell vtable-col-secondary">{t('images.id', { default: 'Image ID' })}</div>
        <div class="vtable-header-cell vtable-col-secondary">{t('images.created', { default: 'Created' })}</div>
        <div class="vtable-header-cell" style="text-align: right;">{t('images.size', { default: 'Size' })}</div>
        <div class="vtable-header-cell vtable-header-actions">{t('images.actions', { default: 'Actions' })}</div>
      </div>
      
      <div class="vtable-scroll">
        {#each filteredImages as img (img.Id)}
          <!-- Clicking the row is the quick path to the same inspect output the
               menu opens, so reading an image costs one click. -->
          <div role="button" tabindex="0" class="vtable-row {selected.has(img.Id) ? 'selected' : ''}" onkeydown={(e) => e.key === 'Enter' && e.currentTarget.click()} onclick={() => handleInspect(img.Id)}>
            <div role="button" tabindex="0" class="vtable-cell" style="text-align: center;" onkeydown={(e) => e.key === 'Enter' && e.currentTarget.click()} onclick={(e) => e.stopPropagation()}>
              <input type="checkbox" class="checkbox" checked={selected.has(img.Id)} onchange={() => toggleSelect(img.Id)} />
            </div>
            <div class="vtable-cell vtable-cell-primary" style="font-weight: 500;">
              <div class="vtable-primary-stack">
                <span class="vtable-primary-title" title={img.Repository}>{img.Repository}</span>
                <span class="vtable-compact-meta">{truncateId(img.Id)} · {formatTimestamp(img.CreatedAt)}</span>
              </div>
            </div>
            <div class="vtable-cell">
              <span class="image-tag-pill" class:image-tag-latest={img.Tag === 'latest'} title={img.Tag}>{img.Tag}</span>
            </div>
            <div class="vtable-cell vtable-col-secondary" style="font-family: var(--font-mono); font-size: var(--text-xs); color: var(--text-muted);" title={img.Id}>{truncateId(img.Id)}</div>
            <div class="vtable-cell vtable-col-secondary" style="color: var(--text-secondary); font-size: var(--text-sm);" title={img.CreatedAt}>{formatTimestamp(img.CreatedAt)}</div>
            <div class="vtable-cell" style="font-family: var(--font-mono); font-size: var(--text-sm); text-align: right;" title={img.Size}>{formatSize(img.Size)}</div>
            <div role="button" tabindex="0" class="vtable-cell vtable-cell-actions" onkeydown={(e) => e.key === 'Enter' && e.currentTarget.click()} onclick={(e) => e.stopPropagation()}>
              <div class="vtable-actions">
                <!-- The graph keys image nodes by the reference a container
                     reports, which is repository:tag rather than the image id. -->
                <button
                  class="btn btn-ghost btn-icon vtable-actions-secondary"
                  data-tooltip={t("common.view_in_topology", { default: "View in topology" })}
                  aria-label="{t("common.view_in_topology", { default: "View in topology" })} {img.Repository}:{img.Tag}"
                  onclick={() => viewInTopology("image", `${img.Repository}:${img.Tag}`)}
                >{@html Icons.Topology}</button>
                <button
                  class="btn btn-ghost btn-icon"
                  class:active-action={inspecting === img.Id}
                  data-tooltip={inspecting === img.Id ? t("common.hide_details", { default: "Hide details" }) : t("common.inspect", { default: "Inspect" })}
                  aria-label="{inspecting === img.Id ? t("common.hide_details", { default: "Hide details" }) : t("common.inspect", { default: "Inspect" })} {img.Repository}:{img.Tag}"
                  onclick={() => handleInspect(img.Id)}
                >{@html Icons.Search}</button>
                <button
                  class="btn btn-ghost btn-icon vtable-actions-secondary"
                  class:active-action={showTag === img.Id}
                  data-tooltip={t("images.tag_action", { default: "Tag image" })}
                  aria-label="{t("images.tag_action", { default: "Tag image" })} {img.Repository}:{img.Tag}"
                  onclick={() => { showTag = showTag === img.Id ? null : img.Id; tagTarget = ''; }}
                >{@html Icons.Tag}</button>
                <button
                  class="btn btn-ghost btn-icon danger-action vtable-actions-secondary"
                  data-tooltip={t("images.remove", { default: "Remove image" })}
                  aria-label="{t("images.remove", { default: "Remove image" })} {img.Repository}:{img.Tag}"
                  onclick={() => handleRemove(img.Id, `${img.Repository}:${img.Tag}`)}
                  disabled={actionLoading === img.Id}
                >{@html Icons.Trash}</button>
                <ActionOverflowMenu
                  class="vtable-actions-overflow"
                  compact
                  label="{t('common.more_actions', { default: 'More actions' })} {img.Repository}:{img.Tag}"
                  items={[
                    {
                      id: "topology",
                      label: t("common.view_in_topology", { default: "View in topology" }),
                      icon: "Topology",
                      onSelect: () => viewInTopology("image", `${img.Repository}:${img.Tag}`),
                    },
                    {
                      id: "tag",
                      label: t("images.tag_action", { default: "Tag image" }),
                      icon: "Tag",
                      active: showTag === img.Id,
                      onSelect: () => { showTag = showTag === img.Id ? null : img.Id; tagTarget = ''; },
                    },
                    {
                      id: "remove",
                      label: t("images.remove", { default: "Remove image" }),
                      icon: "Trash",
                      danger: true,
                      disabled: actionLoading === img.Id,
                      onSelect: () => { void handleRemove(img.Id, `${img.Repository}:${img.Tag}`); },
                    },
                  ]}
                />
              </div>
            </div>
          </div>
          
          {#if showTag === img.Id}
            <div class="vtable-expanded" style="padding: 8px 16px; background: var(--bg-secondary); border-bottom: 1px solid var(--border-subtle);">
              <div style="display: flex; gap: 8px; align-items: center; flex-wrap: wrap;">
                <span style="font-size: var(--text-sm); color: var(--text-secondary);">Tag {img.Repository}:{img.Tag} as:</span>
                <input class="input" bind:value={tagTarget} placeholder="myrepo/myimage:v1.0" style="flex: 1; min-width: min(100%, 180px);" onkeydown={(e) => e.key === 'Enter' && handleTag(`${img.Repository}:${img.Tag}`)} autofocus />
                <button class="btn btn-primary" onclick={() => handleTag(`${img.Repository}:${img.Tag}`)} disabled={actionLoading === 'tag' || !tagTarget.trim()} style="font-size: var(--text-sm);">{actionLoading === 'tag' ? '...' : 'Tag'}</button>
                <button class="btn btn-ghost" onclick={() => showTag = null} style="font-size: var(--text-sm);">Cancel</button>
              </div>
            </div>
          {/if}
          
          {#if inspecting === img.Id}
            <ImageInspectorDrawer
              imageId={img.Id}
              imageRef={img.Repository && img.Repository !== "<none>" && img.Tag && img.Tag !== "<none>" ? `${img.Repository}:${img.Tag}` : img.Id}
              inspectData={inspectData}
            />
          {/if}
        {/each}
      </div>
      </div>
      </div>
    </div>
  {:else}
    {@const blocked = searchTerm ? undefined : blockingCapability("colima", "docker")}
    <div class="empty-state">
      {#if blocked}
        <div class="empty-state-title">{capabilityNotice(blocked).title}</div>
        <div class="empty-state-text">{capabilityNotice(blocked).text}</div>
      {:else if dockerState.imagesError}
        <div class="empty-state-title" style="color: var(--accent-red);">{t('images.load_failed_title', { default: 'Could not load Docker images' })}</div>
        <div class="empty-state-text" style="max-width: 560px; word-break: break-word;">{dockerState.imagesError}</div>
        <button type="button" class="btn btn-primary" onclick={refreshImages}>{t('common.retry', { default: 'Retry' })}</button>
      {:else}
        <div class="empty-state-title">{searchTerm ? "No matching images" : "No Docker images"}</div>
        <div class="empty-state-text">{searchTerm ? "Try a different search term." : "Click \"Pull Image\" to download your first image."}</div>
      {/if}
    </div>
  {/if}
  {/if}
</div>

{#if confirm}
  <div role="button" tabindex="0" class="modal-overlay" onkeydown={(e) => e.key === 'Enter' && e.currentTarget.click()} onclick={() => confirm?.onCancel?.()}>
    <div role="button" tabindex="0" class="modal" onkeydown={(e) => e.key === 'Enter' && e.currentTarget.click()} onclick={(e) => e.stopPropagation()} style="width: min(400px, 90vw);">
      <div class="modal-header"><h2 class="modal-title">{confirm.title}</h2></div>
      <p style="color: var(--text-secondary); font-size: var(--text-sm); line-height: 1.6;">{confirm.message}</p>
      <div class="modal-footer">
        <button class="btn btn-ghost" onclick={() => confirm?.onCancel?.()}>Cancel</button>
        <button class="btn {confirm.danger ? 'btn-danger' : 'btn-primary'}" onclick={() => confirm?.onConfirm()}>{confirm.confirmLabel}</button>
      </div>
    </div>
  </div>
{/if}

{#if transfer}
  <TransferDialog
    mode={transfer.mode}
    images={transfer.images}
    onClose={() => {
      // No refresh here any more: this now fires when the transfer *starts*, and
      // an import has added nothing yet. `transferNotifications` refreshes when a
      // transfer actually completes.
      transfer = null;
    }}
  />
{/if}

<style>
  .image-tag-pill {
    display: inline-block;
    max-inline-size: 100%;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    vertical-align: middle;
    padding: 2px 8px;
    border-radius: var(--radius-sm);
    background: rgba(88, 166, 255, 0.1);
    color: var(--accent-blue);
    font-size: var(--text-xs);
    font-weight: 500;
  }

  .image-tag-latest {
    background: rgba(63, 185, 80, 0.1);
    color: var(--accent-green);
  }

  .active-action {
    color: var(--accent-blue);
    border-color: var(--border-accent);
    background: var(--surface-selected);
  }

  .danger-action {
    color: var(--accent-red);
  }

  .img-view-tabs {
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }
</style>
