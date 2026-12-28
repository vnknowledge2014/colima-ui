<script lang="ts" module>
  export interface BindMountInfo {
    containerId: string;
    containerName: string;
    hostPath: string;
    guestPath: string;
    rw: boolean;
  }

  export interface WatchBridgeStatus {
    id: string;
    containerId: string;
    containerName: string;
    hostPath: string;
    guestPath: string;
    running: boolean;
    eventsSynced: number;
    lastEventAt?: string | null;
    ignoredPatterns: string[];
  }
</script>

<script lang="ts">
  import { t } from "../../lib/i18n.svelte";

  interface Props {
    containerId: string;
    mounts?: BindMountInfo[];
    bridges?: WatchBridgeStatus[];
    loading?: boolean;
    busyKey?: string | null;
    error?: string | null;
    onStartBridge?: (mount: BindMountInfo) => void;
    onStopBridge?: (bridge: WatchBridgeStatus) => void;
    onRefresh?: () => void;
  }

  let {
    containerId,
    mounts = [],
    bridges = [],
    loading = false,
    busyKey = null,
    error = null,
    onStartBridge,
    onStopBridge,
    onRefresh,
  }: Props = $props();

  function activeBridgeForMount(mount: BindMountInfo): WatchBridgeStatus | undefined {
    return bridges.find(
      (b) =>
        b.running &&
        b.containerId === mount.containerId &&
        b.guestPath === mount.guestPath &&
        (b.hostPath === mount.hostPath ||
          b.hostPath.endsWith(mount.hostPath) ||
          mount.hostPath.endsWith(b.hostPath)),
    );
  }

  const unmatchedActiveBridges = $derived(
    bridges.filter(
      (b) =>
        b.running &&
        b.containerId === containerId &&
        !mounts.some((m) => activeBridgeForMount(m)?.id === b.id),
    ),
  );
</script>

<section
  class="watch-bridge-card"
  aria-label={t("containers.watch_bridge.title", { default: "Host File Watch Bridge" })}
>
  <div class="watch-bridge-header">
    <div>
      <h3 class="watch-bridge-title">
        {t("containers.watch_bridge.title", { default: "Host File Watch Bridge" })}
      </h3>
      <p class="watch-bridge-subtitle">
        {t("containers.watch_bridge.subtitle", {
          default:
            "Nudges guest container inotify on host file edits without leaking OS watchers.",
        })}
      </p>
    </div>

    {#if onRefresh}
      <button
        type="button"
        class="btn btn-ghost watch-bridge-refresh"
        disabled={loading}
        onclick={() => onRefresh?.()}
      >
        {t("containers.watch_bridge.refresh", { default: "Refresh" })}
      </button>
    {/if}
  </div>

  {#if error}
    <div class="watch-bridge-error" role="alert">
      {error}
    </div>
  {/if}

  {#if loading}
    <div class="watch-bridge-empty" aria-live="polite">
      <span class="watch-bridge-spinner" aria-hidden="true"></span>
      <span>
        {t("containers.watch_bridge.loading", {
          default: "Inspecting container bind mounts...",
        })}
      </span>
    </div>
  {:else if mounts.length === 0 && unmatchedActiveBridges.length === 0}
    <div class="watch-bridge-empty">
      <span>
        {t("containers.watch_bridge.no_mounts", {
          default: "No host bind mounts detected for this container.",
        })}
      </span>
    </div>
  {:else}
    <div class="watch-bridge-list">
      {#each mounts as mount (`${mount.hostPath}:${mount.guestPath}`)}
        {const bridge = $derived(activeBridgeForMount(mount))}
        {const mountKey = $derived(`${mount.hostPath}:${mount.guestPath}`)}
        {const isBusy = $derived(busyKey === mountKey || (bridge && busyKey === bridge.id))}
        <div class="watch-bridge-row {bridge ? 'is-running' : ''}">
          <div class="watch-bridge-paths">
            <div class="watch-bridge-path-line">
              <span class="watch-bridge-mono">{mount.hostPath}</span>
              <span class="watch-bridge-arrow" aria-hidden="true">→</span>
              <span class="watch-bridge-mono">{mount.guestPath}</span>
              <span class="watch-mode-pill">
                {mount.rw
                  ? t("containers.watch_bridge.mode_rw", { default: "RW" })
                  : t("containers.watch_bridge.mode_ro", { default: "RO" })}
              </span>
            </div>

            <div class="watch-bridge-meta">
              {#if bridge}
                <span class="watch-status-pill is-running">
                  {t("containers.watch_bridge.watching", { default: "Watching" })}
                </span>
                <span class="watch-events-pill">
                  {t("containers.watch_bridge.events_synced", {
                    default: "{count} events synced",
                    count: bridge.eventsSynced,
                  })}
                </span>
                {#if bridge.lastEventAt}
                  <span class="watch-meta-text">
                    {t("containers.watch_bridge.last_event", {
                      default: "Last sync: {time}",
                      time: bridge.lastEventAt,
                    })}
                  </span>
                {/if}
                {#if bridge.ignoredPatterns.length > 0}
                  <span class="watch-meta-text">
                    {t("containers.watch_bridge.ignored", {
                      default: "Ignoring: {patterns}",
                      patterns: bridge.ignoredPatterns.join(", "),
                    })}
                  </span>
                {/if}
              {:else}
                <span class="watch-status-pill">
                  {t("containers.watch_bridge.stopped", { default: "Idle" })}
                </span>
              {/if}
            </div>
          </div>

          <div class="watch-bridge-row-actions">
            {#if bridge}
              <button
                type="button"
                class="btn btn-ghost watch-action-btn watch-stop-btn"
                disabled={!!isBusy}
                onclick={() => onStopBridge?.(bridge)}
              >
                {isBusy
                  ? t("containers.watch_bridge.stopping", { default: "Stopping..." })
                  : t("containers.watch_bridge.stop", { default: "Stop Watch Bridge" })}
              </button>
            {:else}
              <button
                type="button"
                class="btn btn-primary watch-action-btn"
                disabled={!!isBusy}
                onclick={() => onStartBridge?.(mount)}
              >
                {isBusy
                  ? t("containers.watch_bridge.starting", { default: "Starting..." })
                  : t("containers.watch_bridge.start", { default: "Start Watch Bridge" })}
              </button>
            {/if}
          </div>
        </div>
      {/each}

      {#each unmatchedActiveBridges as bridge (bridge.id)}
        {const isBusy = $derived(busyKey === bridge.id)}
        <div class="watch-bridge-row is-running">
          <div class="watch-bridge-paths">
            <div class="watch-bridge-path-line">
              <span class="watch-bridge-mono">{bridge.hostPath}</span>
              <span class="watch-bridge-arrow" aria-hidden="true">→</span>
              <span class="watch-bridge-mono">{bridge.guestPath}</span>
            </div>
            <div class="watch-bridge-meta">
              <span class="watch-status-pill is-running">
                {t("containers.watch_bridge.watching", { default: "Watching" })}
              </span>
              <span class="watch-events-pill">
                {t("containers.watch_bridge.events_synced", {
                  default: "{count} events synced",
                  count: bridge.eventsSynced,
                })}
              </span>
            </div>
          </div>

          <div class="watch-bridge-row-actions">
            <button
              type="button"
              class="btn btn-ghost watch-action-btn watch-stop-btn"
              disabled={isBusy}
              onclick={() => onStopBridge?.(bridge)}
            >
              {isBusy
                ? t("containers.watch_bridge.stopping", { default: "Stopping..." })
                : t("containers.watch_bridge.stop", { default: "Stop Watch Bridge" })}
            </button>
          </div>
        </div>
      {/each}
    </div>
  {/if}
</section>

<style>
  .watch-bridge-card {
    background: var(--bg-card);
    border: 1px solid var(--border-primary);
    border-radius: var(--radius-md);
    padding: 14px 16px;
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  .watch-bridge-header {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: 10px;
  }

  .watch-bridge-title {
    margin: 0;
    font-size: var(--text-sm);
    font-weight: 600;
    color: var(--text-primary);
  }

  .watch-bridge-subtitle {
    margin: 3px 0 0;
    font-size: var(--text-xs);
    color: var(--text-secondary);
  }

  .watch-bridge-refresh {
    font-size: var(--text-xs);
    padding: 4px 10px;
  }

  .watch-bridge-error {
    padding: 8px 10px;
    border-radius: var(--radius-sm);
    background: var(--accent-red-glow);
    border: 1px solid var(--accent-red);
    color: var(--accent-red);
    font-size: var(--text-xs);
  }

  .watch-bridge-empty {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 12px;
    border-radius: var(--radius-sm);
    background: var(--surface-inset);
    border: 1px solid var(--border-subtle);
    font-size: var(--text-xs);
    color: var(--text-muted);
  }

  .watch-bridge-list {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .watch-bridge-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 10px 12px;
    border-radius: var(--radius-sm);
    background: var(--surface-inset);
    border: 1px solid var(--border-subtle);
    flex-wrap: wrap;
  }

  .watch-bridge-row.is-running {
    border-color: var(--border-accent);
  }

  .watch-bridge-paths {
    display: flex;
    flex-direction: column;
    gap: 6px;
    min-width: 0;
    flex: 1;
  }

  .watch-bridge-path-line {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-wrap: wrap;
  }

  .watch-bridge-mono {
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    color: var(--text-primary);
    word-break: break-all;
  }

  .watch-bridge-arrow {
    color: var(--accent-blue);
    font-size: var(--text-xs);
  }

  .watch-mode-pill,
  .watch-status-pill,
  .watch-events-pill {
    display: inline-flex;
    align-items: center;
    padding: 2px 8px;
    border-radius: var(--radius-full);
    font-size: var(--text-xs);
    font-family: var(--font-mono);
    border: 1px solid var(--border-subtle);
    background: var(--bg-card);
    color: var(--text-secondary);
  }

  .watch-status-pill.is-running {
    color: var(--accent-green);
    background: var(--accent-green-glow);
    border-color: var(--accent-green);
    font-weight: 600;
  }

  .watch-events-pill {
    color: var(--accent-blue);
    background: var(--surface-selected);
    border-color: var(--border-selected);
    font-weight: 600;
  }

  .watch-bridge-meta {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }

  .watch-meta-text {
    font-size: var(--text-xs);
    color: var(--text-muted);
  }

  .watch-bridge-row-actions {
    flex-shrink: 0;
  }

  .watch-action-btn {
    font-size: var(--text-xs);
    padding: 5px 12px;
  }

  .watch-stop-btn {
    color: var(--accent-red);
    border-color: var(--accent-red);
  }

  .watch-bridge-spinner {
    width: 14px;
    height: 14px;
    border-radius: var(--radius-full);
    border: 2px solid var(--border-primary);
    border-top-color: var(--accent-blue);
    animation: watch-bridge-spin 0.8s linear infinite;
    flex-shrink: 0;
  }

  @keyframes watch-bridge-spin {
    to {
      transform: rotate(360deg);
    }
  }
</style>
