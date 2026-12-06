<script lang="ts" module>
  export type ShareProviderKind = "cloudflared" | "tailscaleFunnel";

  export interface ShareProviderInfo {
    kind: ShareProviderKind;
    name: string;
    installed: boolean;
    version?: string | null;
    installHint: string;
  }

  export interface ShareTunnelInfo {
    id: string;
    provider: ShareProviderKind;
    containerId: string;
    containerName: string;
    targetPort: number;
    meterPort: number;
    publicUrl?: string | null;
    status: "starting" | "active" | "stopped" | "error" | string;
    error?: string | null;
    startedAt: string;
    requestsCount: number;
    bytesIn: number;
    bytesOut: number;
  }

  export interface ShareContainerOption {
    containerId: string;
    containerName: string;
    ports: number[];
  }

  export interface StartShareTunnelPayload {
    provider: ShareProviderKind;
    containerId: string;
    containerName: string;
    targetPort: number;
  }

  /** Format byte counts cleanly for live traffic badges. */
  export function formatByteCount(bytes: number): string {
    if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
    const units = ["B", "KB", "MB", "GB", "TB"];
    let value = bytes;
    let idx = 0;
    while (value >= 1024 && idx < units.length - 1) {
      value /= 1024;
      idx += 1;
    }
    if (idx === 0) return `${Math.round(value)} B`;
    return `${value.toFixed(value >= 10 ? 1 : 2)} ${units[idx]}`;
  }

  /** Parse published TCP host ports from a `docker ps` Ports string. */
  export function parsePublishedHostPorts(portsStr: string): number[] {
    if (!portsStr) return [];
    const ports = new Set<number>();
    for (const segment of portsStr.split(",")) {
      const arrowIdx = segment.indexOf("->");
      if (arrowIdx === -1) continue;
      const hostPart = segment.slice(0, arrowIdx).trim();
      const colonIdx = hostPart.lastIndexOf(":");
      if (colonIdx === -1) continue;
      const rawPort = hostPart.slice(colonIdx + 1).trim();
      const parsed = Number.parseInt(rawPort, 10);
      if (Number.isInteger(parsed) && parsed >= 1 && parsed <= 65535) {
        ports.add(parsed);
      }
    }
    return [...ports].sort((a, b) => a - b);
  }

  /** Validate that a public tunnel URL uses HTTPS and contains no unsafe characters. */
  export function isSafeHttpsUrl(url?: string | null): url is string {
    if (!url || typeof url !== "string") return false;
    if (!url.startsWith("https://")) return false;
    for (let i = 0; i < url.length; i += 1) {
      const code = url.charCodeAt(i);
      if (code < 0x20 || code === 0x7f) return false;
    }
    return !/[\s<>"'`\\]/.test(url);
  }
</script>

<script lang="ts">
  import { onMount } from "svelte";
  import { call } from "../../lib/api/client";
  import { dockerApi } from "../../lib/api/docker";
  import type { DockerContainer } from "../../lib/api/types";
  import { globalToast } from "../../lib/globalToast";
  import { t } from "../../lib/i18n.svelte";
  import { dockerState } from "../../store.svelte";

  interface Props {
    providers?: ShareProviderInfo[];
    tunnels?: ShareTunnelInfo[];
    containers?: ShareContainerOption[];
    busy?: boolean;
    onStartTunnel?: (payload: StartShareTunnelPayload) => void | Promise<void>;
    onStopTunnel?: (tunnelId: string) => void | Promise<void>;
    onRefresh?: () => void | Promise<void>;
    onCopyUrl?: (url: string) => void | Promise<void>;
    onOpenUrl?: (url: string) => void | Promise<void>;
  }

  let {
    providers = undefined,
    tunnels = undefined,
    containers = undefined,
    busy = false,
    onStartTunnel = undefined,
    onStopTunnel = undefined,
    onRefresh = undefined,
    onCopyUrl = undefined,
    onOpenUrl = undefined,
  }: Props = $props();

  let internalProviders = $state<ShareProviderInfo[]>([]);
  let internalTunnels = $state<ShareTunnelInfo[]>([]);
  let internalContainers = $state<DockerContainer[]>([]);
  let internalBusy = $state(false);
  let internalError = $state("");

  let selectedProvider = $state<ShareProviderKind>("cloudflared");
  let providerUserPicked = $state(false);
  let selectedContainerId = $state("");
  let containerUserPicked = $state(false);
  let manualContainerId = $state("localhost");
  let targetPortInput = $state(8080);
  let portUserEdited = $state(false);

  let copiedValue = $state<string | null>(null);
  let copyTimer: ReturnType<typeof setTimeout> | null = null;
  let pollTimer: ReturnType<typeof setInterval> | null = null;

  const isControlled = $derived(providers !== undefined || tunnels !== undefined);
  const currentProviders = $derived(providers !== undefined ? providers : internalProviders);
  const currentTunnels = $derived(tunnels !== undefined ? tunnels : internalTunnels);
  const isBusy = $derived(busy || internalBusy);

  const containerOptions = $derived.by((): ShareContainerOption[] => {
    if (containers !== undefined) return containers;
    const source =
      dockerState.containers.length > 0 ? dockerState.containers : internalContainers;
    return source
      .filter((c) => c.State?.toLowerCase() === "running" || c.Status?.toLowerCase().startsWith("up"))
      .map((c) => ({
        containerId: c.Id,
        containerName: (c.Names || c.Id).replace(/^\//, ""),
        ports: parsePublishedHostPorts(c.Ports || ""),
      }));
  });

  const selectedContainer = $derived(
    containerOptions.find((c) => c.containerId === selectedContainerId) ?? null,
  );

  const selectedProviderInfo = $derived(
    currentProviders.find((p) => p.kind === selectedProvider) ?? null,
  );

  const canStart = $derived.by(() => {
    if (isBusy) return false;
    const portNum = Number(targetPortInput);
    if (!Number.isInteger(portNum) || portNum < 1 || portNum > 65535) return false;
    if (containerOptions.length > 0 && !selectedContainer) return false;
    if (containerOptions.length === 0 && !manualContainerId.trim()) return false;
    if (selectedProviderInfo && !selectedProviderInfo.installed && !onStartTunnel) return false;
    return true;
  });

  const activeTunnelCount = $derived(
    currentTunnels.filter((tun) => tun.status === "active" || tun.status === "starting").length,
  );

  $effect(() => {
    if (providerUserPicked || currentProviders.length === 0) return;
    const installed = currentProviders.find((p) => p.installed);
    if (installed) {
      selectedProvider = installed.kind;
    }
  });

  $effect(() => {
    if (containerOptions.length === 0) return;
    const exists = containerOptions.some((c) => c.containerId === selectedContainerId);
    if (!containerUserPicked || !exists) {
      const first = containerOptions[0];
      selectedContainerId = first.containerId;
      if (!portUserEdited && first.ports.length > 0) {
        targetPortInput = first.ports[0];
      }
    }
  });

  async function loadAll() {
    if (isControlled) return;
    try {
      const [provList, tunList] = await Promise.all([
        call<ShareProviderInfo[]>(
          "detect_share_providers",
          undefined,
          "GET",
          "/api/share-tunnels/providers",
        ),
        call<ShareTunnelInfo[]>("list_share_tunnels", undefined, "GET", "/api/share-tunnels"),
      ]);
      internalProviders = Array.isArray(provList) ? provList : [];
      internalTunnels = Array.isArray(tunList) ? tunList : [];
      if (dockerState.containers.length === 0 && containers === undefined) {
        try {
          internalContainers = await dockerApi.listContainers(false);
        } catch {
          /* Container polling may be unavailable before daemon starts. */
        }
      }
      internalError = "";
    } catch (e) {
      internalError = String(e);
    }
  }

  async function pollTunnels() {
    if (isControlled) return;
    try {
      const tunList = await call<ShareTunnelInfo[]>(
        "list_share_tunnels",
        undefined,
        "GET",
        "/api/share-tunnels",
      );
      if (Array.isArray(tunList)) {
        internalTunnels = tunList;
      }
    } catch {
      /* Background metering poll skips transient errors quietly. */
    }
  }

  onMount(() => {
    if (!isControlled) {
      void loadAll();
      pollTimer = setInterval(() => {
        void pollTunnels();
      }, 2500);
    }
    return () => {
      if (copyTimer !== null) clearTimeout(copyTimer);
      if (pollTimer !== null) clearInterval(pollTimer);
    };
  });

  function handleContainerChange(event: Event) {
    const target = event.currentTarget as HTMLSelectElement;
    containerUserPicked = true;
    selectedContainerId = target.value;
    const match = containerOptions.find((c) => c.containerId === target.value);
    if (match && match.ports.length > 0) {
      targetPortInput = match.ports[0];
      portUserEdited = false;
    }
  }

  function handleProviderChange(event: Event) {
    const target = event.currentTarget as HTMLSelectElement;
    providerUserPicked = true;
    selectedProvider = target.value as ShareProviderKind;
  }

  function pickPortPreset(port: number) {
    portUserEdited = true;
    targetPortInput = port;
  }

  async function handleStart(event: SubmitEvent) {
    event.preventDefault();
    const targetPort = Number(targetPortInput);
    if (!Number.isInteger(targetPort) || targetPort < 1 || targetPort > 65535) return;

    const containerId = selectedContainer
      ? selectedContainer.containerId
      : manualContainerId.trim();
    const containerName = selectedContainer
      ? selectedContainer.containerName
      : manualContainerId.trim();
    if (!containerId) return;

    const payload: StartShareTunnelPayload = {
      provider: selectedProvider,
      containerId,
      containerName,
      targetPort,
    };

    if (onStartTunnel) {
      await onStartTunnel(payload);
      return;
    }

    internalBusy = true;
    internalError = "";
    try {
      const started = await call<ShareTunnelInfo>(
        "start_share_tunnel",
        {
          provider: payload.provider,
          containerId: payload.containerId,
          containerName: payload.containerName,
          targetPort: payload.targetPort,
        },
        "POST",
        "/api/share-tunnels/start",
        undefined,
        payload,
      );
      internalTunnels = [started, ...internalTunnels.filter((tun) => tun.id !== started.id)];
    } catch (e) {
      internalError = String(e);
      globalToast("error", internalError);
    } finally {
      internalBusy = false;
    }
  }

  async function handleStop(tunnelId: string) {
    if (onStopTunnel) {
      await onStopTunnel(tunnelId);
      return;
    }

    internalBusy = true;
    internalError = "";
    try {
      const stopped = await call<ShareTunnelInfo>(
        "stop_share_tunnel",
        { tunnelId },
        "POST",
        "/api/share-tunnels/stop",
        undefined,
        { tunnelId },
      );
      internalTunnels = internalTunnels.map((tun) => (tun.id === stopped.id ? stopped : tun));
    } catch (e) {
      internalError = String(e);
      globalToast("error", internalError);
    } finally {
      internalBusy = false;
    }
  }

  async function handleRefresh() {
    if (onRefresh) {
      await onRefresh();
      return;
    }
    internalBusy = true;
    try {
      await loadAll();
    } finally {
      internalBusy = false;
    }
  }

  async function handleCopy(value: string) {
    if (onCopyUrl) {
      await onCopyUrl(value);
    } else if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
      try {
        await navigator.clipboard.writeText(value);
      } catch {
        /* Clipboard may be unavailable in headless/test environments. */
      }
    }
    copiedValue = value;
    if (copyTimer !== null) clearTimeout(copyTimer);
    copyTimer = setTimeout(() => {
      copiedValue = null;
    }, 1800);
  }

  function handleUrlClick(event: MouseEvent, url: string) {
    if (onOpenUrl) {
      event.preventDefault();
      void onOpenUrl(url);
    }
  }

  function statusPillClass(status: string): string {
    switch (status) {
      case "active":
        return "st-pill st-pill-ok";
      case "starting":
        return "st-pill st-pill-warn";
      case "error":
        return "st-pill st-pill-err";
      default:
        return "st-pill st-pill-muted";
    }
  }

  function statusLabel(status: string): string {
    switch (status) {
      case "active":
        return t("share_tunnel.status_active", { default: "Active" });
      case "starting":
        return t("share_tunnel.status_starting", { default: "Starting" });
      case "error":
        return t("share_tunnel.status_error", { default: "Error" });
      default:
        return t("share_tunnel.status_stopped", { default: "Stopped" });
    }
  }
</script>

<section class="card share-tunnel-card" aria-label={t("share_tunnel.title", { default: "Public Share Tunnels" })}>
  <div class="st-header">
    <div class="st-title-group">
      <div class="st-title-row">
        <h2 class="st-title">{t("share_tunnel.title", { default: "Public Share Tunnels" })}</h2>
        <span class="st-pill {activeTunnelCount > 0 ? 'st-pill-ok' : 'st-pill-muted'}" data-testid="share-active-count">
          <span class="st-dot {activeTunnelCount > 0 ? 'st-dot-ok' : 'st-dot-muted'}"></span>
          {t("share_tunnel.active_count", { default: "{count} active", count: activeTunnelCount })}
        </span>
      </div>
      <p class="st-subtitle">
        {t("share_tunnel.subtitle", {
          default: "Expose a local container port temporarily over HTTPS with live traffic metering",
        })}
      </p>
    </div>

    <button
      type="button"
      class="btn btn-ghost"
      disabled={isBusy}
      onclick={handleRefresh}
    >
      {t("share_tunnel.refresh", { default: "Refresh" })}
    </button>
  </div>

  {#if currentProviders.length > 0}
    <div class="st-providers-grid" data-testid="share-providers-list">
      {#each currentProviders as provider (provider.kind)}
        <div class="st-provider-card" data-testid={`provider-${provider.kind}`}>
          <div class="st-provider-top">
            <span class="st-provider-name">{provider.name}</span>
            {#if provider.installed}
              <span class="st-pill st-pill-ok">
                {t("share_tunnel.provider_installed", { default: "Installed" })}
              </span>
            {:else}
              <span class="st-pill st-pill-warn">
                {t("share_tunnel.provider_missing", { default: "Not Installed" })}
              </span>
            {/if}
          </div>

          {#if provider.installed && provider.version}
            <code class="st-provider-version">{provider.version}</code>
          {:else if !provider.installed && provider.installHint}
            <div class="st-install-hint" data-testid={`install-hint-${provider.kind}`}>
              <span class="st-hint-label">{t("share_tunnel.install_hint_label", { default: "Install:" })}</span>
              <code>{provider.installHint}</code>
              <button
                type="button"
                class="st-copy-btn"
                onclick={() => handleCopy(provider.installHint)}
                aria-label={`${t("share_tunnel.copy", { default: "Copy" })} ${provider.installHint}`}
              >
                {copiedValue === provider.installHint
                  ? t("share_tunnel.copied", { default: "Copied" })
                  : t("share_tunnel.copy", { default: "Copy" })}
              </button>
            </div>
          {/if}
        </div>
      {/each}
    </div>
  {/if}

  <form class="st-form" onsubmit={handleStart}>
    {#if containerOptions.length > 0}
      <label class="st-field st-field-grow">
        <span>{t("share_tunnel.container_label", { default: "Container" })}</span>
        <select
          class="st-input"
          value={selectedContainerId}
          onchange={handleContainerChange}
          disabled={isBusy}
          aria-label={t("share_tunnel.container_label", { default: "Container" })}
        >
          {#each containerOptions as container (container.containerId)}
            <option value={container.containerId}>
              {container.containerName} ({container.containerId.slice(0, 12)})
            </option>
          {/each}
        </select>
      </label>
    {:else}
      <label class="st-field st-field-grow">
        <span>{t("share_tunnel.container_id_label", { default: "Container ID" })}</span>
        <input
          type="text"
          class="st-input st-mono"
          bind:value={manualContainerId}
          disabled={isBusy}
          placeholder="web-app"
          aria-label={t("share_tunnel.container_id_label", { default: "Container ID" })}
        />
      </label>
    {/if}

    <label class="st-field st-field-port">
      <span>{t("share_tunnel.port_label", { default: "Port" })}</span>
      <input
        type="number"
        class="st-input st-mono"
        min="1"
        max="65535"
        bind:value={targetPortInput}
        oninput={() => { portUserEdited = true; }}
        disabled={isBusy}
        aria-label={t("share_tunnel.port_label", { default: "Port" })}
      />
    </label>

    <label class="st-field">
      <span>{t("share_tunnel.provider_label", { default: "Provider" })}</span>
      <select
        class="st-input"
        value={selectedProvider}
        onchange={handleProviderChange}
        disabled={isBusy}
        aria-label={t("share_tunnel.provider_label", { default: "Provider" })}
      >
        {#if currentProviders.length > 0}
          {#each currentProviders as provider (provider.kind)}
            <option value={provider.kind}>{provider.name}</option>
          {/each}
        {:else}
          <option value="cloudflared">Cloudflare Tunnel (cloudflared)</option>
          <option value="tailscaleFunnel">Tailscale Funnel</option>
        {/if}
      </select>
    </label>

    <button
      type="submit"
      class="btn btn-primary"
      disabled={!canStart}
      data-testid="start-tunnel-btn"
    >
      {isBusy
        ? t("share_tunnel.starting_button", { default: "Starting..." })
        : t("share_tunnel.start_button", { default: "Start Tunnel" })}
    </button>
  </form>

  {#if selectedContainer && selectedContainer.ports.length > 0}
    <div class="st-port-pills">
      {#each selectedContainer.ports as port (port)}
        <button
          type="button"
          class="st-port-pill {Number(targetPortInput) === port ? 'is-selected' : ''}"
          onclick={() => pickPortPreset(port)}
        >
          :{port}
        </button>
      {/each}
    </div>
  {:else if containerOptions.length === 0}
    <p class="st-form-note">
      {t("share_tunnel.no_running_containers", {
        default: "No running containers found — enter a container ID and localhost port manually",
      })}
    </p>
  {/if}

  {#if internalError}
    <div class="st-banner st-banner-error" role="alert">
      {internalError}
    </div>
  {/if}

  <div class="st-section">
    <div class="st-section-head">
      <h3>
        {t("share_tunnel.tunnels_heading", {
          default: "Shared Tunnels ({count})",
          count: currentTunnels.length,
        })}
      </h3>
    </div>

    {#if currentTunnels.length === 0}
      <div class="st-empty">
        {t("share_tunnel.empty_tunnels", {
          default:
            "No active share tunnels. Select a running container port and provider above to expose it over HTTPS.",
        })}
      </div>
    {:else}
      <ul class="st-tunnel-list">
        {#each currentTunnels as tunnel (tunnel.id)}
          <li class="st-tunnel-row" data-testid={`tunnel-row-${tunnel.id}`}>
            <div class="st-tunnel-main">
              <div class="st-tunnel-top">
                <span class={statusPillClass(tunnel.status)}>{statusLabel(tunnel.status)}</span>
                <span class="st-provider-badge">{tunnel.provider}</span>
                <span class="st-container-name">{tunnel.containerName}</span>
                <code class="st-hop-addr">
                  {t("share_tunnel.localhost_hop", {
                    default: "127.0.0.1:{target} -> meter :{meter}",
                    target: tunnel.targetPort,
                    meter: tunnel.meterPort,
                  })}
                </code>
              </div>

              {#if isSafeHttpsUrl(tunnel.publicUrl)}
                <div class="st-url-line">
                  <a
                    class="st-url-link"
                    href={tunnel.publicUrl}
                    target="_blank"
                    rel="noopener noreferrer"
                    onclick={(e) => handleUrlClick(e, tunnel.publicUrl ?? "")}
                  >
                    {tunnel.publicUrl}
                  </a>
                  <button
                    type="button"
                    class="st-copy-btn"
                    onclick={() => handleCopy(tunnel.publicUrl ?? "")}
                    aria-label={`${t("share_tunnel.copy", { default: "Copy" })} ${tunnel.publicUrl}`}
                  >
                    {copiedValue === tunnel.publicUrl
                      ? t("share_tunnel.copied", { default: "Copied" })
                      : t("share_tunnel.copy", { default: "Copy" })}
                  </button>
                </div>
              {:else if tunnel.status === "starting"}
                <div class="st-waiting-url">
                  {t("share_tunnel.waiting_url", { default: "Waiting for public HTTPS URL..." })}
                </div>
              {/if}

              {#if tunnel.error}
                <div class="st-row-error">{tunnel.error}</div>
              {/if}
            </div>

            <div class="st-tunnel-right">
              <div class="st-metrics" data-testid={`tunnel-metrics-${tunnel.id}`}>
                <span class="st-metric-chip">
                  {t("share_tunnel.requests_label", {
                    default: "{count} reqs",
                    count: tunnel.requestsCount,
                  })}
                </span>
                <span class="st-metric-chip">
                  {t("share_tunnel.bytes_in_label", {
                    default: "In: {size}",
                    size: formatByteCount(tunnel.bytesIn),
                  })}
                </span>
                <span class="st-metric-chip">
                  {t("share_tunnel.bytes_out_label", {
                    default: "Out: {size}",
                    size: formatByteCount(tunnel.bytesOut),
                  })}
                </span>
              </div>

              {#if tunnel.status === "active" || tunnel.status === "starting"}
                <button
                  type="button"
                  class="btn btn-danger"
                  disabled={isBusy}
                  onclick={() => handleStop(tunnel.id)}
                  aria-label={`${t("share_tunnel.stop_button", { default: "Stop" })} ${tunnel.containerName}`}
                >
                  {t("share_tunnel.stop_button", { default: "Stop" })}
                </button>
              {/if}
            </div>
          </li>
        {/each}
      </ul>
    {/if}
  </div>
</section>

<style>
  .share-tunnel-card {
    display: flex;
    flex-direction: column;
    gap: 14px;
    margin-bottom: 16px;
  }

  .st-header {
    display: flex;
    justify-content: space-between;
    align-items: flex-start;
    gap: 16px;
    flex-wrap: wrap;
  }

  .st-title-group {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .st-title-row {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }

  .st-title {
    margin: 0;
    font-size: var(--text-lg);
    font-weight: 600;
    color: var(--text-primary);
  }

  .st-subtitle {
    margin: 0;
    font-size: var(--text-xs);
    color: var(--text-secondary);
  }

  .st-providers-grid {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(240px, 1fr));
    gap: 10px;
  }

  .st-provider-card {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 10px 12px;
    border-radius: var(--radius-md);
    background: var(--surface-inset);
    border: 1px solid var(--border-subtle);
  }

  .st-provider-top {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 8px;
  }

  .st-provider-name {
    font-size: var(--text-sm);
    font-weight: 600;
    color: var(--text-primary);
  }

  .st-provider-version {
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    color: var(--text-secondary);
  }

  .st-install-hint {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-wrap: wrap;
    font-size: var(--text-xs);
    color: var(--text-secondary);
  }

  .st-install-hint code {
    font-family: var(--font-mono);
    color: var(--accent-cyan);
    word-break: break-all;
  }

  .st-hint-label {
    color: var(--text-muted);
  }

  .st-form {
    display: flex;
    align-items: flex-end;
    gap: 10px;
    flex-wrap: wrap;
  }

  .st-field {
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-size: var(--text-xs);
    color: var(--text-secondary);
  }

  .st-field-grow {
    flex: 1;
    min-width: 180px;
  }

  .st-field-port {
    width: 100px;
  }

  .st-input {
    padding: 7px 10px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--border-primary);
    background: var(--bg-input);
    color: var(--text-primary);
    font-family: var(--font-sans);
    font-size: var(--text-sm);
  }

  .st-mono {
    font-family: var(--font-mono);
  }

  .st-port-pills {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-wrap: wrap;
  }

  .st-port-pill {
    padding: 2px 8px;
    border-radius: var(--radius-full);
    border: 1px solid var(--border-primary);
    background: var(--bg-secondary);
    color: var(--text-secondary);
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    cursor: pointer;
    transition: border-color var(--transition-fast), color var(--transition-fast);
  }

  .st-port-pill.is-selected,
  .st-port-pill:hover {
    border-color: var(--accent-blue);
    color: var(--accent-blue);
  }

  .st-form-note {
    margin: 0;
    font-size: var(--text-xs);
    color: var(--text-muted);
  }

  .st-pill {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 2px 9px;
    border-radius: var(--radius-full);
    font-size: var(--text-xs);
    font-weight: 600;
    border: 1px solid var(--border-primary);
  }

  .st-pill-ok {
    color: var(--accent-green);
    background: var(--accent-green-glow);
    border-color: var(--accent-green);
  }

  .st-pill-warn {
    color: var(--accent-yellow);
    background: var(--accent-yellow-glow);
    border-color: var(--accent-yellow);
  }

  .st-pill-err {
    color: var(--accent-red);
    background: var(--accent-red-glow);
    border-color: var(--accent-red);
  }

  .st-pill-muted {
    color: var(--text-muted);
    background: var(--bg-secondary);
  }

  .st-dot {
    width: 7px;
    height: 7px;
    border-radius: var(--radius-full);
    flex-shrink: 0;
  }

  .st-dot-ok {
    background: var(--accent-green);
  }

  .st-dot-muted {
    background: var(--text-muted);
  }

  .st-banner {
    padding: 10px 12px;
    border-radius: var(--radius-md);
    font-size: var(--text-sm);
    line-height: 1.45;
  }

  .st-banner-error {
    background: var(--accent-red-glow);
    border: 1px solid var(--accent-red);
    color: var(--accent-red);
  }

  .st-section {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .st-section-head h3 {
    margin: 0;
    font-size: var(--text-sm);
    font-weight: 600;
    color: var(--text-secondary);
  }

  .st-empty {
    padding: 12px 14px;
    border-radius: var(--radius-md);
    background: var(--surface-inset);
    border: 1px solid var(--border-subtle);
    color: var(--text-muted);
    font-size: var(--text-sm);
  }

  .st-tunnel-list {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .st-tunnel-row {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 12px;
    flex-wrap: wrap;
    padding: 10px 12px;
    border-radius: var(--radius-md);
    background: var(--surface-inset);
    border: 1px solid var(--border-subtle);
    transition: border-color var(--transition-fast);
  }

  .st-tunnel-row:hover {
    border-color: var(--border-accent);
  }

  .st-tunnel-main {
    display: flex;
    flex-direction: column;
    gap: 6px;
    min-width: 0;
  }

  .st-tunnel-top {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }

  .st-provider-badge {
    padding: 2px 6px;
    border-radius: var(--radius-sm);
    background: var(--bg-secondary);
    border: 1px solid var(--border-primary);
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    color: var(--accent-blue);
  }

  .st-container-name {
    font-size: var(--text-sm);
    font-weight: 600;
    color: var(--text-primary);
  }

  .st-hop-addr {
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    color: var(--text-secondary);
  }

  .st-url-line {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }

  .st-url-link {
    color: var(--accent-green);
    font-family: var(--font-mono);
    font-size: var(--text-sm);
    text-decoration: none;
    word-break: break-all;
  }

  .st-url-link:hover {
    text-decoration: underline;
  }

  .st-waiting-url {
    font-size: var(--text-xs);
    color: var(--accent-yellow);
  }

  .st-row-error {
    font-size: var(--text-xs);
    color: var(--accent-red);
  }

  .st-copy-btn {
    padding: 2px 8px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--border-primary);
    background: var(--bg-secondary);
    color: var(--text-secondary);
    font-family: var(--font-sans);
    font-size: var(--text-xs);
    cursor: pointer;
    transition: background var(--transition-fast), color var(--transition-fast);
  }

  .st-copy-btn:hover {
    background: var(--surface-hover);
    color: var(--text-primary);
  }

  .st-tunnel-right {
    display: flex;
    align-items: center;
    gap: 10px;
    flex-wrap: wrap;
  }

  .st-metrics {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-wrap: wrap;
  }

  .st-metric-chip {
    padding: 3px 8px;
    border-radius: var(--radius-sm);
    background: var(--bg-secondary);
    border: 1px solid var(--border-primary);
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    color: var(--text-primary);
  }
</style>
