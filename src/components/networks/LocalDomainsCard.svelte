<script lang="ts" module>
  export interface LocalDomainsRoute {
    hostname: string;
    containerId: string;
    containerName: string;
    composeProject?: string | null;
    composeService?: string | null;
    upstreamAddr: string;
    upstreamPort: number;
    httpUrl: string;
    httpsUrl?: string | null;
    active: boolean;
  }

  export interface LocalCaStatus {
    initialized: boolean;
    certPath: string;
    fingerprintSha256: string;
    trustedByOs: boolean;
    permittedSuffix: string;
    excludedIps: string[];
    trustInstructions?: string;
  }

  export interface LocalDomainsStatus {
    running: boolean;
    tlsEnabled: boolean;
    httpPort: number;
    httpsPort: number;
    steppedAside: boolean;
    conflictPort?: number | null;
    conflictContainer?: string | null;
    conflictReason?: string | null;
    routeCount: number;
    lastError?: string | null;
    caStatus: LocalCaStatus;
  }

  export interface ToggleProxyOptions {
    httpPort: number;
    httpsPort: number;
    tlsEnabled: boolean;
  }
</script>

<script lang="ts">
  import { onMount } from "svelte";
  import { call } from "../../lib/api/client";
  import { globalToast } from "../../lib/globalToast";
  import { t } from "../../lib/i18n.svelte";

  interface Props {
    status?: LocalDomainsStatus | null;
    routes?: LocalDomainsRoute[];
    busy?: boolean;
    onToggleProxy?: (start: boolean, options: ToggleProxyOptions) => void | Promise<void>;
    onRefresh?: () => void | Promise<void>;
    onInitCa?: () => void | Promise<void>;
    onInstallCa?: () => void | Promise<void>;
    onUninstallCa?: () => void | Promise<void>;
    onCopyUrl?: (url: string) => void | Promise<void>;
    onOpenUrl?: (url: string) => void | Promise<void>;
  }

  let {
    status = undefined,
    routes = undefined,
    busy = false,
    onToggleProxy = undefined,
    onRefresh = undefined,
    onInitCa = undefined,
    onInstallCa = undefined,
    onUninstallCa = undefined,
    onCopyUrl = undefined,
    onOpenUrl = undefined,
  }: Props = $props();

  let internalStatus = $state<LocalDomainsStatus | null>(null);
  let internalRoutes = $state<LocalDomainsRoute[]>([]);
  let internalBusy = $state(false);
  let internalError = $state("");

  let httpPortInput = $state(8080);
  let httpsPortInput = $state(8443);
  let tlsEnabledInput = $state(false);
  let copiedUrl = $state<string | null>(null);
  let copyTimer: ReturnType<typeof setTimeout> | null = null;

  const isControlled = $derived(status !== undefined);
  const currentStatus = $derived(isControlled ? (status ?? null) : internalStatus);
  const currentRoutes = $derived(routes !== undefined ? routes : internalRoutes);
  const isBusy = $derived(busy || internalBusy);

  $effect(() => {
    if (currentStatus) {
      httpPortInput = currentStatus.httpPort;
      httpsPortInput = currentStatus.httpsPort;
      tlsEnabledInput = currentStatus.tlsEnabled;
    }
  });

  async function loadAll() {
    if (isControlled) return;
    try {
      const [st, list] = await Promise.all([
        call<LocalDomainsStatus>("get_local_domains_status", undefined, "GET", "/api/local-domains/status"),
        call<LocalDomainsRoute[]>("list_local_domains", undefined, "GET", "/api/local-domains"),
      ]);
      internalStatus = st;
      internalRoutes = Array.isArray(list) ? list : [];
      internalError = "";
    } catch (e) {
      internalError = String(e);
    }
  }

  onMount(() => {
    if (!isControlled) {
      void loadAll();
    }
    return () => {
      if (copyTimer !== null) clearTimeout(copyTimer);
    };
  });

  async function handleToggleProxy() {
    const start = !(currentStatus?.running || currentStatus?.steppedAside);
    const opts: ToggleProxyOptions = {
      httpPort: Number(httpPortInput) || 8080,
      httpsPort: Number(httpsPortInput) || 8443,
      tlsEnabled: tlsEnabledInput,
    };

    if (onToggleProxy) {
      await onToggleProxy(start, opts);
      return;
    }

    internalBusy = true;
    internalError = "";
    try {
      if (start) {
        internalStatus = await call<LocalDomainsStatus>(
          "start_local_domains_proxy",
          { httpPort: opts.httpPort, httpsPort: opts.httpsPort, tlsEnabled: opts.tlsEnabled },
          "POST",
          "/api/local-domains/start",
          undefined,
          opts,
        );
      } else {
        internalStatus = await call<LocalDomainsStatus>(
          "stop_local_domains_proxy",
          undefined,
          "POST",
          "/api/local-domains/stop",
        );
      }
      internalRoutes = await call<LocalDomainsRoute[]>(
        "refresh_local_domains",
        undefined,
        "POST",
        "/api/local-domains/refresh",
      );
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
    internalError = "";
    try {
      const [list, st] = await Promise.all([
        call<LocalDomainsRoute[]>("refresh_local_domains", undefined, "POST", "/api/local-domains/refresh"),
        call<LocalDomainsStatus>("get_local_domains_status", undefined, "GET", "/api/local-domains/status"),
      ]);
      internalRoutes = Array.isArray(list) ? list : [];
      internalStatus = st;
    } catch (e) {
      internalError = String(e);
      globalToast("error", internalError);
    } finally {
      internalBusy = false;
    }
  }

  async function handleInitCa() {
    if (onInitCa) {
      await onInitCa();
      return;
    }
    internalBusy = true;
    internalError = "";
    try {
      const caStatus = await call<LocalCaStatus>("init_local_ca", undefined, "POST", "/api/local-domains/ca/init");
      if (internalStatus) {
        internalStatus = { ...internalStatus, caStatus };
      } else {
        await loadAll();
      }
      tlsEnabledInput = true;
    } catch (e) {
      internalError = String(e);
      globalToast("error", internalError);
    } finally {
      internalBusy = false;
    }
  }

  async function handleInstallCa() {
    if (onInstallCa) {
      await onInstallCa();
      return;
    }
    internalBusy = true;
    internalError = "";
    try {
      const caStatus = await call<LocalCaStatus>("install_local_ca", undefined, "POST", "/api/local-domains/ca/install");
      if (internalStatus) {
        internalStatus = { ...internalStatus, caStatus };
      } else {
        await loadAll();
      }
    } catch (e) {
      internalError = String(e);
      globalToast("error", internalError);
    } finally {
      internalBusy = false;
    }
  }

  async function handleUninstallCa() {
    if (onUninstallCa) {
      await onUninstallCa();
      return;
    }
    internalBusy = true;
    internalError = "";
    try {
      const caStatus = await call<LocalCaStatus>("uninstall_local_ca", undefined, "POST", "/api/local-domains/ca/uninstall");
      if (internalStatus) {
        internalStatus = { ...internalStatus, caStatus };
      } else {
        await loadAll();
      }
    } catch (e) {
      internalError = String(e);
      globalToast("error", internalError);
    } finally {
      internalBusy = false;
    }
  }

  async function handleCopy(url: string) {
    if (onCopyUrl) {
      await onCopyUrl(url);
    } else if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
      try {
        await navigator.clipboard.writeText(url);
      } catch {
        // Ignore clipboard unavailability in restricted webviews.
      }
    }
    copiedUrl = url;
    if (copyTimer !== null) clearTimeout(copyTimer);
    copyTimer = setTimeout(() => {
      copiedUrl = null;
    }, 1800);
  }

  function handleUrlClick(event: MouseEvent, url: string) {
    if (onOpenUrl) {
      event.preventDefault();
      void onOpenUrl(url);
    }
  }

  const proxyActive = $derived(Boolean(currentStatus?.running || currentStatus?.steppedAside));
  const caInitialized = $derived(Boolean(currentStatus?.caStatus?.initialized));
  const caTrusted = $derived(Boolean(currentStatus?.caStatus?.trustedByOs));
  const activeRouteCount = $derived(currentRoutes.filter((r) => r.active).length);
</script>

<section class="card local-domains-card" aria-label={t("local_domains.title", { default: "Local Domains" })}>
  <div class="ld-header">
    <div class="ld-title-group">
      <div class="ld-title-row">
        <h2 class="ld-title">{t("local_domains.title", { default: "Local Domains" })}</h2>
        <span class="ld-suffix-pill">*.colima.localhost</span>

        {#if currentStatus?.steppedAside}
          <span class="ld-pill ld-pill-warn" data-testid="step-aside-pill">
            <span class="ld-dot ld-dot-warn"></span>
            {t("local_domains.status_stepped_aside", {
              default: "Stepped Aside (port {port})",
              port: currentStatus.conflictPort ?? currentStatus.httpPort,
            })}
          </span>
        {:else if currentStatus?.running}
          <span class="ld-pill ld-pill-ok" data-testid="proxy-running-pill">
            <span class="ld-dot ld-dot-ok"></span>
            {t("local_domains.status_listening", {
              default: "Listening on :{port}",
              port: currentStatus.httpPort,
            })}
            {#if currentStatus.tlsEnabled}
              / :{currentStatus.httpsPort}
            {/if}
          </span>
        {:else}
          <span class="ld-pill ld-pill-muted" data-testid="proxy-stopped-pill">
            <span class="ld-dot ld-dot-muted"></span>
            {t("local_domains.status_stopped", { default: "Stopped" })}
          </span>
        {/if}
      </div>
      <p class="ld-subtitle">
        {t("local_domains.subtitle", {
          default: "Zero-config local reverse proxy with automatic port yield",
        })}
      </p>
    </div>

    <div class="ld-controls">
      <label class="ld-port-field">
        <span>{t("local_domains.http_port", { default: "HTTP Port" })}</span>
        <input
          type="number"
          min="1"
          max="65535"
          bind:value={httpPortInput}
          disabled={proxyActive || isBusy}
          aria-label={t("local_domains.http_port", { default: "HTTP Port" })}
        />
      </label>

      <label class="ld-port-field">
        <span>{t("local_domains.https_port", { default: "HTTPS Port" })}</span>
        <input
          type="number"
          min="1"
          max="65535"
          bind:value={httpsPortInput}
          disabled={proxyActive || isBusy}
          aria-label={t("local_domains.https_port", { default: "HTTPS Port" })}
        />
      </label>

      <label class="ld-tls-check">
        <input
          type="checkbox"
          bind:checked={tlsEnabledInput}
          disabled={proxyActive || isBusy}
        />
        <span>{t("local_domains.tls_toggle", { default: "HTTPS" })}</span>
      </label>

      <button
        type="button"
        class={proxyActive ? "btn btn-danger" : "btn btn-primary"}
        disabled={isBusy}
        onclick={handleToggleProxy}
      >
        {proxyActive
          ? t("local_domains.stop_proxy", { default: "Stop Proxy" })
          : t("local_domains.start_proxy", { default: "Start Proxy" })}
      </button>

      <button
        type="button"
        class="btn btn-ghost"
        disabled={isBusy}
        onclick={handleRefresh}
      >
        {t("local_domains.refresh", { default: "Refresh" })}
      </button>
    </div>
  </div>

  {#if currentStatus?.steppedAside}
    <div class="ld-banner ld-banner-warn" role="status" data-testid="step-aside-banner">
      {t("local_domains.step_aside_banner", {
        default:
          "Proxy yielded port {port} to container {container} (step_aside active). Listening will resume automatically when that container stops.",
        port: currentStatus.conflictPort ?? currentStatus.httpPort,
        container:
          currentStatus.conflictContainer ??
          t("local_domains.step_aside_unknown_container", { default: "another container" }),
      })}
    </div>
  {/if}

  {#if currentStatus?.lastError || internalError}
    <div class="ld-banner ld-banner-error" role="alert">
      {currentStatus?.lastError || internalError}
    </div>
  {/if}

  <div class="ld-section">
    <div class="ld-section-head">
      <h3>
        {t("local_domains.routes_heading", {
          default: "Active Routes ({count})",
          count: activeRouteCount,
        })}
      </h3>
    </div>

    {#if currentRoutes.length === 0}
      <div class="ld-empty">
        {t("local_domains.empty_routes", {
          default:
            "No running containers with published TCP ports found. Start a container exposing a port to access it via *.colima.localhost.",
        })}
      </div>
    {:else}
      <ul class="ld-route-list">
        {#each currentRoutes as route (route.hostname)}
          <li class="ld-route-row {route.active ? '' : 'is-inactive'}">
            <div class="ld-route-main">
              <span class="ld-dot {route.active ? 'ld-dot-ok' : 'ld-dot-muted'}"></span>
              <div class="ld-route-urls">
                <div class="ld-url-line">
                  <a
                    class="ld-url-link"
                    href={route.httpUrl}
                    target="_blank"
                    rel="noopener noreferrer"
                    onclick={(e) => handleUrlClick(e, route.httpUrl)}
                  >
                    {route.httpUrl}
                  </a>
                  <button
                    type="button"
                    class="ld-copy-btn"
                    onclick={() => handleCopy(route.httpUrl)}
                    aria-label={`${t("local_domains.copy_url", { default: "Copy" })} ${route.httpUrl}`}
                  >
                    {copiedUrl === route.httpUrl
                      ? t("local_domains.copied_url", { default: "Copied" })
                      : t("local_domains.copy_url", { default: "Copy" })}
                  </button>
                </div>

                {#if route.httpsUrl}
                  <div class="ld-url-line">
                    <a
                      class="ld-url-link ld-url-https"
                      href={route.httpsUrl}
                      target="_blank"
                      rel="noopener noreferrer"
                      onclick={(e) => handleUrlClick(e, route.httpsUrl ?? "")}
                    >
                      {route.httpsUrl}
                    </a>
                    <button
                      type="button"
                      class="ld-copy-btn"
                      onclick={() => handleCopy(route.httpsUrl ?? "")}
                      aria-label={`${t("local_domains.copy_url", { default: "Copy" })} ${route.httpsUrl}`}
                    >
                      {copiedUrl === route.httpsUrl
                        ? t("local_domains.copied_url", { default: "Copied" })
                        : t("local_domains.copy_url", { default: "Copy" })}
                    </button>
                  </div>
                {/if}
              </div>
            </div>

            <div class="ld-route-meta">
              <code class="ld-upstream">{route.upstreamAddr}</code>
              <span class="ld-container-name">{route.containerName}</span>
              {#if route.composeProject && route.composeService}
                <span class="ld-compose-pill">{route.composeProject}/{route.composeService}</span>
              {/if}
              {#if !route.active}
                <span class="ld-inactive-pill">
                  {t("local_domains.inactive_badge", { default: "stopped" })}
                </span>
              {/if}
            </div>
          </li>
        {/each}
      </ul>
    {/if}
  </div>

  <div class="ld-ca-panel">
    <div class="ld-ca-header">
      <div class="ld-ca-title-group">
        <span class="ld-ca-title">{t("local_domains.ca_title", { default: "Constrained Local Root CA" })}</span>
        <span class="ld-nc-badge" data-testid="ca-name-constraints-badge">
          {t("local_domains.ca_constraints_badge", {
            default: "NameConstraints: .colima.localhost only, IPs excluded",
          })}
        </span>
        {#if caInitialized}
          <span class="ld-pill ld-pill-ok">
            {t("local_domains.ca_initialized", { default: "CA Ready" })}
          </span>
        {:else}
          <span class="ld-pill ld-pill-muted">
            {t("local_domains.ca_not_initialized", { default: "Not Initialized" })}
          </span>
        {/if}
        {#if caTrusted}
          <span class="ld-pill ld-pill-info">
            {t("local_domains.ca_trusted", { default: "OS Trusted" })}
          </span>
        {:else if caInitialized}
          <span class="ld-pill ld-pill-warn">
            {t("local_domains.ca_untrusted", { default: "Not OS Trusted" })}
          </span>
        {/if}
      </div>

      <div class="ld-ca-actions">
        {#if !caInitialized}
          <button
            type="button"
            class="btn btn-ghost"
            disabled={isBusy}
            onclick={handleInitCa}
          >
            {t("local_domains.ca_init_btn", { default: "Initialize CA" })}
          </button>
        {:else}
          {#if !caTrusted}
            <button
              type="button"
              class="btn btn-primary"
              disabled={isBusy}
              onclick={handleInstallCa}
            >
              {t("local_domains.ca_trust_btn", { default: "Trust CA" })}
            </button>
          {/if}
          <button
            type="button"
            class="btn btn-ghost"
            disabled={isBusy}
            onclick={handleUninstallCa}
          >
            {t("local_domains.ca_untrust_btn", { default: "Remove CA" })}
          </button>
        {/if}
      </div>
    </div>

    {#if currentStatus?.caStatus?.initialized}
      <dl class="ld-ca-meta">
        <div>
          <dt>{t("local_domains.ca_cert_path", { default: "Certificate" })}</dt>
          <dd><code>{currentStatus.caStatus.certPath}</code></dd>
        </div>
        {#if currentStatus.caStatus.fingerprintSha256}
          <div>
            <dt>{t("local_domains.ca_fingerprint", { default: "SHA-256" })}</dt>
            <dd><code>{currentStatus.caStatus.fingerprintSha256}</code></dd>
          </div>
        {/if}
        {#if currentStatus.caStatus.trustInstructions}
          <div class="ld-ca-cmd-row">
            <dt>{t("local_domains.ca_manual_cmd", { default: "Manual OS trust command" })}</dt>
            <dd>
              <code>{currentStatus.caStatus.trustInstructions}</code>
              <button
                type="button"
                class="ld-copy-btn"
                onclick={() => handleCopy(currentStatus?.caStatus?.trustInstructions ?? "")}
              >
                {copiedUrl === currentStatus.caStatus.trustInstructions
                  ? t("local_domains.copied_url", { default: "Copied" })
                  : t("local_domains.copy_url", { default: "Copy" })}
              </button>
            </dd>
          </div>
        {/if}
      </dl>
    {/if}
  </div>
</section>

<style>
  .local-domains-card {
    display: flex;
    flex-direction: column;
    gap: 14px;
    margin-bottom: 16px;
  }

  .ld-header {
    display: flex;
    justify-content: space-between;
    align-items: flex-start;
    gap: 16px;
    flex-wrap: wrap;
  }

  .ld-title-group {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .ld-title-row {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }

  .ld-title {
    margin: 0;
    font-size: var(--text-lg);
    font-weight: 600;
    color: var(--text-primary);
  }

  .ld-subtitle {
    margin: 0;
    font-size: var(--text-xs);
    color: var(--text-secondary);
  }

  .ld-suffix-pill {
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    padding: 2px 8px;
    border-radius: var(--radius-full);
    background: var(--bg-secondary);
    border: 1px solid var(--border-primary);
    color: var(--accent-cyan);
  }

  .ld-controls {
    display: flex;
    align-items: flex-end;
    gap: 10px;
    flex-wrap: wrap;
  }

  .ld-port-field {
    display: flex;
    flex-direction: column;
    gap: 3px;
    font-size: var(--text-xs);
    color: var(--text-secondary);
  }

  .ld-port-field input {
    width: 82px;
    padding: 6px 8px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--border-primary);
    background: var(--bg-input);
    color: var(--text-primary);
    font-family: var(--font-mono);
    font-size: var(--text-xs);
  }

  .ld-tls-check {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 6px 8px;
    font-size: var(--text-xs);
    color: var(--text-secondary);
    cursor: pointer;
  }

  .ld-pill {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 2px 9px;
    border-radius: var(--radius-full);
    font-size: var(--text-xs);
    font-weight: 600;
    border: 1px solid var(--border-primary);
  }

  .ld-pill-ok {
    color: var(--accent-green);
    background: var(--accent-green-glow);
    border-color: var(--accent-green);
  }

  .ld-pill-warn {
    color: var(--accent-yellow);
    background: var(--accent-yellow-glow);
    border-color: var(--accent-yellow);
  }

  .ld-pill-info {
    color: var(--accent-blue);
    background: var(--accent-blue-glow);
    border-color: var(--accent-blue);
  }

  .ld-pill-muted {
    color: var(--text-muted);
    background: var(--bg-secondary);
  }

  .ld-dot {
    width: 7px;
    height: 7px;
    border-radius: var(--radius-full);
    flex-shrink: 0;
  }

  .ld-dot-ok {
    background: var(--accent-green);
  }

  .ld-dot-warn {
    background: var(--accent-yellow);
  }

  .ld-dot-muted {
    background: var(--text-muted);
  }

  .ld-banner {
    padding: 10px 12px;
    border-radius: var(--radius-md);
    font-size: var(--text-sm);
    line-height: 1.45;
  }

  .ld-banner-warn {
    background: var(--accent-yellow-glow);
    border: 1px solid var(--accent-yellow);
    color: var(--text-primary);
  }

  .ld-banner-error {
    background: var(--accent-red-glow);
    border: 1px solid var(--accent-red);
    color: var(--accent-red);
  }

  .ld-section {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .ld-section-head h3 {
    margin: 0;
    font-size: var(--text-sm);
    font-weight: 600;
    color: var(--text-secondary);
  }

  .ld-empty {
    padding: 12px 14px;
    border-radius: var(--radius-md);
    background: var(--surface-inset);
    border: 1px solid var(--border-subtle);
    color: var(--text-muted);
    font-size: var(--text-sm);
  }

  .ld-route-list {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .ld-route-row {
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

  .ld-route-row:hover {
    border-color: var(--border-accent);
  }

  .ld-route-row.is-inactive {
    opacity: 0.6;
  }

  .ld-route-main {
    display: flex;
    align-items: center;
    gap: 10px;
    min-width: 0;
  }

  .ld-route-urls {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .ld-url-line {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }

  .ld-url-link {
    color: var(--accent-blue);
    font-family: var(--font-mono);
    font-size: var(--text-sm);
    text-decoration: none;
  }

  .ld-url-link:hover {
    text-decoration: underline;
  }

  .ld-url-https {
    color: var(--accent-green);
  }

  .ld-copy-btn {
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

  .ld-copy-btn:hover {
    background: var(--surface-hover);
    color: var(--text-primary);
  }

  .ld-route-meta {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
    font-size: var(--text-xs);
    color: var(--text-secondary);
  }

  .ld-upstream {
    font-family: var(--font-mono);
    color: var(--accent-cyan);
  }

  .ld-container-name {
    color: var(--text-primary);
    font-weight: 500;
  }

  .ld-compose-pill,
  .ld-inactive-pill {
    padding: 2px 6px;
    border-radius: var(--radius-sm);
    background: var(--bg-secondary);
    border: 1px solid var(--border-primary);
    font-size: var(--text-xs);
    color: var(--text-muted);
  }

  .ld-ca-panel {
    padding: 12px;
    border-radius: var(--radius-md);
    background: var(--bg-secondary);
    border: 1px solid var(--border-primary);
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  .ld-ca-header {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 12px;
    flex-wrap: wrap;
  }

  .ld-ca-title-group {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }

  .ld-ca-title {
    font-size: var(--text-sm);
    font-weight: 600;
    color: var(--text-primary);
  }

  .ld-nc-badge {
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    padding: 2px 8px;
    border-radius: var(--radius-sm);
    background: var(--surface-inset);
    border: 1px solid var(--border-accent);
    color: var(--accent-green);
  }

  .ld-ca-actions {
    display: flex;
    align-items: center;
    gap: 8px;
  }

  .ld-ca-meta {
    margin: 0;
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-size: var(--text-xs);
  }

  .ld-ca-meta div {
    display: flex;
    align-items: baseline;
    gap: 8px;
    flex-wrap: wrap;
  }

  .ld-ca-meta dt {
    color: var(--text-muted);
    min-width: 96px;
  }

  .ld-ca-meta dd {
    margin: 0;
    color: var(--text-secondary);
    display: inline-flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
    word-break: break-all;
  }

  .ld-ca-meta code {
    font-family: var(--font-mono);
    color: var(--text-primary);
  }
</style>
