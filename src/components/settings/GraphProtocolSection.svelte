<script lang="ts">
  import { onMount } from "svelte";
  import { gapApi, type GapStatusSummary } from "../../lib/api/gap";
  import { globalToast } from "../../lib/globalToast";
  import { t } from "../../lib/i18n.svelte";
  import Icon from "../Icon.svelte";
  import GapExplorerModal, { type GapExplorerTab } from "../gap/GapExplorerModal.svelte";
  import SettingsSection from "./SettingsSection.svelte";

  let status = $state<GapStatusSummary | null>(null);
  let loading = $state(false);
  let togglingSetting = $state<string | null>(null);
  let errorMsg = $state<string | null>(null);
  let explorerOpen = $state(false);
  let explorerTab = $state<GapExplorerTab>("playground");
  let routerProviderDraft = $state("local");
  let routerTlsDraft = $state("hybrid_preferred");

  const cuaActiveCount = $derived(
    (status?.cua?.browser?.enabled ? 1 : 0) + (status?.cua?.computer?.enabled ? 1 : 0),
  );
  const cuaKillTripped = $derived(
    Boolean(status?.cua?.browser?.killSwitchTripped || status?.cua?.computer?.killSwitchTripped),
  );

  const quickEndpoints = $derived([
    {
      path: "/mcp",
      url: status?.endpoints?.mcp ?? "http://127.0.0.1:11420/mcp",
    },
    {
      path: "/graphql",
      url: status?.endpoints?.graphql ?? "http://127.0.0.1:11420/graphql",
    },
    {
      path: "/graphql/stream",
      url: status?.endpoints?.graphqlStream ?? "http://127.0.0.1:11420/graphql/stream",
    },
    {
      path: "/a2a",
      url: status?.endpoints?.a2a ?? "http://127.0.0.1:11420/a2a",
    },
    {
      path: "/ag-ui",
      url: status?.endpoints?.agUi ?? "http://127.0.0.1:11420/ag-ui",
    },
    {
      path: "/.well-known/agent-card.json",
      url:
        status?.endpoints?.agentCard ??
        "http://127.0.0.1:11420/.well-known/agent-card.json",
    },
  ]);

  function shortHash(hex: string | undefined): string {
    if (!hex) return "—";
    return hex.length > 12 ? `${hex.slice(0, 12)}...` : hex;
  }

  async function loadStatus() {
    loading = true;
    errorMsg = null;
    try {
      const next = await gapApi.getStatus();
      status = next;
      if (next.router?.provider) routerProviderDraft = next.router.provider;
      if (next.router?.pqcTlsMode) routerTlsDraft = next.router.pqcTlsMode;
    } catch (e) {
      errorMsg = String(e);
    } finally {
      loading = false;
    }
  }

  async function copyEndpoint(path: string, url: string) {
    try {
      if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(url);
      }
      globalToast(
        "success",
        t("gap.copied_toast", {
          default: "Copied {label} to clipboard",
          label: path,
        }),
      );
    } catch (e) {
      globalToast("error", String(e));
    }
  }

  function openExplorer(tab: GapExplorerTab = "playground") {
    explorerTab = tab;
    explorerOpen = true;
  }

  async function handleToggleLocalIpc() {
    if (!status) return;
    togglingSetting = "local_ipc";
    try {
      const nextEnabled = !(status.transportModes?.local_ipc?.enabled ?? false);
      const updatedModes = await gapApi.setTransportModes({
        localIpcEnabled: nextEnabled,
      });
      status = { ...status, transportModes: updatedModes };
      globalToast(
        "success",
        t("gap.local_ipc_updated_toast", {
          default: "Local IPC transport updated",
        }),
      );
    } catch (e) {
      globalToast("error", String(e));
    } finally {
      togglingSetting = null;
    }
  }

  async function handleToggleNgcUds() {
    if (!status) return;
    togglingSetting = "ngc_uds";
    try {
      const nextEnabled = !(status.subgraph?.ngcUdsEnabled ?? false);
      const res = await gapApi.setTransportModes({ ngcUdsEnabled: nextEnabled });
      const extra = res as unknown as { ngcPeerUds?: GapStatusSummary["subgraph"] };
      status = {
        ...status,
        transportModes: res,
        ...(extra.ngcPeerUds ? { subgraph: extra.ngcPeerUds } : {}),
      };
      globalToast(
        "success",
        t("gap.ngc_uds_updated_toast", {
          default: "NGC subgraph Unix socket updated",
        }),
      );
    } catch (e) {
      globalToast("error", String(e));
    } finally {
      togglingSetting = null;
    }
  }

  async function handleToggleHttpServer() {
    if (!status) return;
    togglingSetting = "http_server";
    try {
      const nextEnabled = !(status.subgraph?.httpServerEnabled ?? true);
      const res = await gapApi.setTransportModes({ httpServerEnabled: nextEnabled });
      const extra = res as unknown as { ngcPeerUds?: GapStatusSummary["subgraph"] };
      status = {
        ...status,
        transportModes: res,
        ...(extra.ngcPeerUds ? { subgraph: extra.ngcPeerUds } : {}),
      };
      globalToast(
        "success",
        t("gap.restart_required_toast", {
          default: "{setting} saved — restart ColimaUI to apply",
          setting: t("gap.toggle_http_server", {
            default: "HTTP Loopback Server",
          }),
        }),
      );
    } catch (e) {
      globalToast("error", String(e));
    } finally {
      togglingSetting = null;
    }
  }

  async function handleToggleResponseCache() {
    if (!status) return;
    togglingSetting = "response_cache";
    try {
      const nextEnabled = !(status.responseCacheEnabled ?? false);
      const res = await gapApi.setResponseCache(nextEnabled);
      status = { ...status, responseCacheEnabled: res.responseCacheEnabled };
      globalToast(
        "success",
        t("gap.restart_required_toast", {
          default: "{setting} saved — restart ColimaUI to apply",
          setting: t("gap.toggle_response_cache", {
            default: "ResponseCache (15s)",
          }),
        }),
      );
    } catch (e) {
      globalToast("error", String(e));
    } finally {
      togglingSetting = null;
    }
  }

  async function handleTogglePeerInbound() {
    if (!status) return;
    togglingSetting = "peer_inbound";
    try {
      const nextEnabled = !status.peerInbound;
      const res = await gapApi.setPeerInbound(nextEnabled);
      status = { ...status, peerInbound: res.peerInbound };
      globalToast(
        "success",
        t("gap.restart_required_toast", {
          default: "{setting} saved — restart ColimaUI to apply",
          setting: t("gap.toggle_peer_inbound", {
            default: "Subgraph Federation",
          }),
        }),
      );
    } catch (e) {
      globalToast("error", String(e));
    } finally {
      togglingSetting = null;
    }
  }

  async function handleSaveRouter() {
    if (!status) return;
    togglingSetting = "router";
    try {
      const res = await gapApi.setRouterConfig({
        provider: routerProviderDraft,
        pqcTlsMode: routerTlsDraft,
      });
      status = { ...status, router: res.router };
      globalToast(
        "success",
        res.restartRequired
          ? t("gap.router_saved_toast", {
              default: "System-1 Router v2 saved ({provider}) — restart ColimaUI to apply",
              provider: res.router.provider,
            })
          : t("s1.applied_live_toast", {
              default: "System-1 Decision switched live to {provider} (no restart required).",
              provider: res.router.provider,
            }),
      );
    } catch (e) {
      globalToast("error", String(e));
    } finally {
      togglingSetting = null;
    }
  }

  onMount(() => {
    void loadStatus();
  });
</script>

<SettingsSection
  title={t("gap.section_title", { default: "GraphProtocol (GAP v2.0.1)" })}
  icon="Network"
  description={t("gap.section_desc", {
    default:
      "Post-quantum verified GraphQL, live SSE Subscriptions, MCP (2026-07-28), AG-UI v1.0, Dual-Mode A2A v1.0, System-1 Router v2, and opt-in Computer-Use (browser/computer).",
  })}
>
  <div class="gap-section-body">
    <div class="gap-top-bar">
      <div class="gap-crypto-badges">
        <span class="badge gap-badge-pqc">
          <Icon name="Shield" size={12} />
          {t("gap.pqc_badge", { default: "ML-DSA-65" })}
          {#if status?.mldsa65KeyId}
            <span class="gap-key-id">{status.mldsa65KeyId}</span>
          {/if}
        </span>
        <span class="badge gap-badge-ed">
          <Icon name="Check" size={12} />
          {t("gap.classical_badge", { default: "Ed25519" })}
          {#if status?.ed25519KeyId}
            <span class="gap-key-id">{status.ed25519KeyId}</span>
          {/if}
        </span>
        {#if status}
          <span class="badge gap-badge-cache">
            <Icon name="Bolt" size={12} />
            {status.snapshotCacheHit
              ? t("gap.snapshot_cache_warm", { default: "SnapshotCache: Warm" })
              : t("gap.snapshot_cache_cold", { default: "SnapshotCache: Cold" })}
          </span>
          {#if status.transportModes?.local_ipc?.enabled}
            <span class="badge gap-badge-ipc">
              <Icon name="Terminal" size={12} />
              {t("gap.local_ipc_badge", { default: "UDS IPC Active" })}
            </span>
          {/if}
          {#if status.subgraph?.ngcUdsBound}
            <span class="badge gap-badge-ipc">
              <Icon name="Network" size={12} />
              {t("gap.ngc_uds_badge", { default: "NGC UDS Active" })}
            </span>
          {/if}
          {#if status.subgraph?.pureChildMode}
            <span class="badge gap-badge-cache">
              <Icon name="Shield" size={12} />
              {t("gap.pure_child_badge", { default: "Pure Child (0 TCP)" })}
            </span>
          {/if}
          {#if status.operationCacheEnabled}
            <span class="badge gap-badge-cache">
              <Icon name="Bolt" size={12} />
              {t("gap.fast_path_badge", { default: "LMAX Fast-Path · GAPB v1" })}
            </span>
          {/if}
          {#if status.adaptiveEngine}
            <span class="badge gap-badge-cache">
              <Icon name="Bolt" size={12} />
              {t("gap.adaptive_badge", {
                default: "M21 Adaptive · {simd} · {cores}C",
                simd: status.adaptiveEngine.simdTier.toUpperCase(),
                cores: status.adaptiveEngine.logicalCores,
              })}
            </span>
          {/if}
          <span class="badge {cuaKillTripped ? 'gap-badge-danger' : cuaActiveCount > 0 ? 'gap-badge-ipc' : 'gap-badge-cache'}">
            <Icon name="Shield" size={12} />
            {#if cuaKillTripped}
              {t("gap.cua_badge_killed", { default: "CUA: Kill Switch Tripped" })}
            {:else if cuaActiveCount > 0}
              {t("gap.cua_badge_active", { default: "CUA: {count} active", count: cuaActiveCount })}
            {:else}
              {t("gap.cua_badge_ready", { default: "CUA: Off (Fail-Closed)" })}
            {/if}
          </span>
          <span class="badge gap-badge-pqc">
            <Icon name="Robot" size={12} />
            {t("gap.router_badge", {
              default: "S1: {provider}",
              provider: status.router?.provider ?? "local",
            })}
          </span>
        {/if}
      </div>

      <div class="gap-top-actions">
        <button
          type="button"
          class="btn btn-ghost"
          disabled={loading}
          onclick={() => void loadStatus()}
        >
          <Icon name="Refresh" size={14} />
          {t("gap.refresh", { default: "Refresh" })}
        </button>
        <button
          type="button"
          class="btn btn-ghost"
          onclick={() => openExplorer("decide")}
        >
          <Icon name="Bolt" size={14} />
          {t("gap.open_decide_tab", { default: "System-1 Decide" })}
        </button>
        <button
          type="button"
          class="btn btn-ghost"
          onclick={() => openExplorer("cua")}
        >
          <Icon name="Shield" size={14} />
          {t("gap.open_cua_tab", { default: "Computer-Use (CUA)" })}
        </button>
        <button
          type="button"
          class="btn btn-ghost"
          onclick={() => openExplorer("mesh")}
        >
          <Icon name="Network" size={14} />
          {t("gap.open_mesh_tab", { default: "Mesh & LAN" })}
        </button>
        <button
          type="button"
          class="btn btn-primary"
          onclick={() => openExplorer("playground")}
        >
          <Icon name="Topology" size={14} />
          {t("gap.open_explorer", { default: "Open GAP Explorer" })}
        </button>
      </div>
    </div>

    {#if loading && !status}
      <div class="gap-muted-line">
        {t("gap.loading_status", {
          default: "Loading GraphProtocol gateway status…",
        })}
      </div>
    {:else if errorMsg && !status}
      <div class="gap-error-line">
        {t("gap.status_unavailable", {
          default: "GAP gateway status unavailable.",
        })}
        <span class="gap-mono">{errorMsg}</span>
      </div>
    {:else if status}
      <div class="gap-kpi-grid">
        <div class="gap-kpi-card">
          <div class="gap-kpi-label">
            {t("gap.kpi_snapshot_gen", { default: "Snapshot Gen" })}
          </div>
          <div class="gap-kpi-value">#{status.snapshotGeneration}</div>
          <div class="gap-kpi-sub" title={status.branchSetHash}>
            {shortHash(status.branchSetHash)}
          </div>
        </div>

        <div class="gap-kpi-card">
          <div class="gap-kpi-label">
            {t("gap.kpi_branches_ops", { default: "Branches / Ops" })}
          </div>
          <div class="gap-kpi-value">
            {status.branchCount} / {status.operationCount}
          </div>
          <div class="gap-kpi-sub">
            {t("gap.kpi_ops_breakdown", {
              default: "{readOnly} read · {mutating} mutating",
              readOnly: status.readOnlyCount,
              mutating: status.mutatingCount,
            })}
          </div>
        </div>

        <div class="gap-kpi-card">
          <div class="gap-kpi-label">
            {t("gap.kpi_policy_hash", { default: "Cedar Policy Hash" })}
          </div>
          <div class="gap-kpi-value" title={status.policyVersionHex}>
            {shortHash(status.policyVersionHex)}
          </div>
          <div class="gap-kpi-sub">v{status.policyVersionU64}</div>
        </div>

        <div class="gap-kpi-card">
          <div class="gap-kpi-label">
            {t("gap.kpi_pending_approvals", { default: "Pending Approvals" })}
          </div>
          <div
            class="gap-kpi-value"
            class:has-pending={status.pendingApprovals > 0}
          >
            {status.pendingApprovals}
          </div>
          <div class="gap-kpi-sub">
            {t("gap.kpi_receipts_issued", {
              default: "{count} receipts",
              count: status.receiptCount,
            })}
          </div>
        </div>
      </div>
    {/if}

    {#if status}
      <div class="gap-controls-strip" aria-label={t("gap.controls_label", { default: "Transport & Caching Controls" })}>
        <div class="gap-control-row">
          <div class="gap-control-copy">
            <span class="gap-control-title">
              {t("gap.toggle_local_ipc", { default: "Local IPC (hub.sock)" })}
            </span>
            <span class="gap-control-desc">
              {status.transportModes?.local_ipc?.bound_endpoint ||
                status.ipcSocketPath ||
                t("gap.toggle_local_ipc_desc", {
                  default: "Fast zero-HTTP Unix domain socket for local CLI & agent workflows",
                })}
            </span>
          </div>
          <button
            type="button"
            class="btn gap-toggle-btn {status.transportModes?.local_ipc?.enabled ? 'btn-primary' : 'btn-ghost'}"
            aria-pressed={Boolean(status.transportModes?.local_ipc?.enabled)}
            disabled={togglingSetting !== null}
            onclick={() => void handleToggleLocalIpc()}
          >
            {status.transportModes?.local_ipc?.enabled
              ? t("gap.state_on", { default: "On" })
              : t("gap.state_off", { default: "Off" })}
          </button>
        </div>

        <div class="gap-control-row">
          <div class="gap-control-copy">
            <span class="gap-control-title">
              {t("gap.toggle_ngc_uds", { default: "NGC Subgraph Socket (colima-ui.sock)" })}
            </span>
            <span class="gap-control-desc">
              {status.subgraph?.ngcUdsSocket ||
                t("gap.toggle_ngc_uds_desc", {
                  default: "Standard ~/.gap/run/colima-ui.sock peer socket for Master Supergraphs (Model C)",
                })}
            </span>
          </div>
          <button
            type="button"
            class="btn gap-toggle-btn {status.subgraph?.ngcUdsEnabled ? 'btn-primary' : 'btn-ghost'}"
            aria-pressed={Boolean(status.subgraph?.ngcUdsEnabled)}
            disabled={togglingSetting !== null}
            onclick={() => void handleToggleNgcUds()}
          >
            {status.subgraph?.ngcUdsEnabled
              ? t("gap.state_on", { default: "On" })
              : t("gap.state_off", { default: "Off" })}
          </button>
        </div>

        <div class="gap-control-row">
          <div class="gap-control-copy">
            <span class="gap-control-title">
              {t("gap.toggle_http_server", { default: "HTTP Loopback Server" })}
            </span>
            <span class="gap-control-desc">
              {t("gap.toggle_http_server_desc", {
                default: "Turn Off to run Pure Child IPC-only mode (0 TCP ports; restart required)",
              })}
            </span>
          </div>
          <button
            type="button"
            class="btn gap-toggle-btn {(status.subgraph?.httpServerEnabled ?? true) ? 'btn-primary' : 'btn-ghost'}"
            aria-pressed={Boolean(status.subgraph?.httpServerEnabled ?? true)}
            disabled={togglingSetting !== null}
            onclick={() => void handleToggleHttpServer()}
          >
            {(status.subgraph?.httpServerEnabled ?? true)
              ? t("gap.state_on", { default: "On" })
              : t("gap.state_off", { default: "Off" })}
          </button>
        </div>

        <div class="gap-control-row">
          <div class="gap-control-copy">
            <span class="gap-control-title">
              {t("gap.toggle_response_cache", { default: "ResponseCache (15s)" })}
            </span>
            <span class="gap-control-desc">
              {t("gap.toggle_response_cache_desc", {
                default: "Cedar-scoped read query cache with automatic branch mutation invalidation",
              })}
            </span>
          </div>
          <button
            type="button"
            class="btn gap-toggle-btn {status.responseCacheEnabled ? 'btn-primary' : 'btn-ghost'}"
            aria-pressed={Boolean(status.responseCacheEnabled)}
            disabled={togglingSetting !== null}
            onclick={() => void handleToggleResponseCache()}
          >
            {status.responseCacheEnabled
              ? t("gap.state_on", { default: "On" })
              : t("gap.state_off", { default: "Off" })}
          </button>
        </div>

        <div class="gap-control-row">
          <div class="gap-control-copy">
            <span class="gap-control-title">
              {t("gap.toggle_peer_inbound", { default: "Subgraph Federation" })}
            </span>
            <span class="gap-control-desc">
              {t("gap.toggle_peer_inbound_desc", {
                default: "Expose /gap/ngc/v1/* for upstream supergraph gateways",
              })}
            </span>
          </div>
          <button
            type="button"
            class="btn gap-toggle-btn {status.peerInbound ? 'btn-primary' : 'btn-ghost'}"
            aria-pressed={status.peerInbound}
            disabled={togglingSetting !== null}
            onclick={() => void handleTogglePeerInbound()}
          >
            {status.peerInbound
              ? t("gap.state_on", { default: "On" })
              : t("gap.state_off", { default: "Off" })}
          </button>
        </div>

        <div class="gap-control-row">
          <div class="gap-control-copy">
            <span class="gap-control-title">
              {t("gap.router_label", { default: "System-1 Router v2" })}
            </span>
            <span class="gap-control-desc">
              {t("gap.router_desc", {
                default: "Select local calibrated or remote /v1/systemone & Gemini Decisions v2 router",
              })}
            </span>
          </div>
          <div class="gap-router-inline">
            <select
              class="input select gap-router-select"
              aria-label={t("gap.router_label", { default: "System-1 Router v2" })}
              bind:value={routerProviderDraft}
            >
              <option value="local">local</option>
              <option value="laya_candle">laya_candle</option>
              <option value="laya_serve">laya_serve</option>
              <option value="jev">jev</option>
              <option value="jev_lts">jev_lts</option>
              <option value="gemini_decision_1">gemini_decision_1</option>
              <option value="gemini_decisions">gemini_decisions</option>
              <option value="receptron_laya">receptron_laya</option>
              <option value="http_sidecar">http_sidecar</option>
            </select>
            <button
              type="button"
              class="btn btn-ghost gap-toggle-btn"
              disabled={togglingSetting !== null}
              onclick={() => void handleSaveRouter()}
            >
              {t("gap.router_save_btn", { default: "Save" })}
            </button>
          </div>
        </div>
      </div>
    {/if}

    <div class="gap-endpoints-bar">
      <span class="gap-endpoints-label">
        {t("gap.endpoints_label", { default: "Quick Copy Endpoints" })}
      </span>
      <div class="gap-endpoints-buttons">
        {#each quickEndpoints as ep (ep.path)}
          <button
            type="button"
            class="btn btn-ghost gap-endpoint-btn"
            aria-label={t("gap.copy_endpoint", {
              default: "Copy {path}",
              path: ep.path,
            })}
            title={ep.url}
            onclick={() => void copyEndpoint(ep.path, ep.url)}
          >
            <Icon name="CopyOut" size={12} />
            <span>{ep.path}</span>
          </button>
        {/each}
      </div>
    </div>

    {#if status?.subgraph}
      <details class="gap-subgraph-details">
        <summary class="gap-subgraph-summary">
          {t("gap.master_config_title", {
            default: "Connect to a Master Supergraph (gap.toml)",
          })}
          <span class="gap-key-id">
            {t("gap.peer_ops_count", {
              default: "{count} peer ops",
              count: status.subgraph.peerCallableOps,
            })}
          </span>
        </summary>
        <div class="gap-subgraph-grid">
          <div class="gap-subgraph-card">
            <div class="gap-subgraph-card-head">
              <strong>{t("gap.model_c_label", { default: "Model C — Local Unix Socket" })}</strong>
              <button
                type="button"
                class="btn btn-ghost btn-sm"
                onclick={() => void copyEndpoint("gap.toml (unix)", status!.subgraph!.unixGapToml)}
              >
                <Icon name="CopyOut" size={12} />
                {t("gap.copy_toml", { default: "Copy" })}
              </button>
            </div>
            <pre class="gap-toml-pre">{status.subgraph.unixGapToml}</pre>
          </div>
          <div class="gap-subgraph-card">
            <div class="gap-subgraph-card-head">
              <strong>{t("gap.model_b_label", { default: "Model B — Serverless Stdio" })}</strong>
              <button
                type="button"
                class="btn btn-ghost btn-sm"
                onclick={() => void copyEndpoint("gap.toml (stdio)", status!.subgraph!.stdioGapToml)}
              >
                <Icon name="CopyOut" size={12} />
                {t("gap.copy_toml", { default: "Copy" })}
              </button>
            </div>
            <pre class="gap-toml-pre">{status.subgraph.stdioGapToml}</pre>
          </div>
        </div>
      </details>
    {/if}
  </div>
</SettingsSection>

<GapExplorerModal
  open={explorerOpen}
  initialTab={explorerTab}
  onClose={() => {
    explorerOpen = false;
    void loadStatus();
  }}
/>

<style>
  .gap-section-body {
    display: flex;
    flex-direction: column;
    gap: 14px;
  }

  .gap-top-bar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    flex-wrap: wrap;
  }

  .gap-crypto-badges {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }

  .gap-badge-pqc {
    background: var(--bg-secondary);
    color: var(--accent-purple);
    border: 1px solid var(--accent-purple);
    text-transform: none;
  }

  .gap-badge-ed {
    background: var(--bg-secondary);
    color: var(--accent-green);
    border: 1px solid var(--accent-green);
    text-transform: none;
  }

  .gap-badge-cache {
    background: var(--bg-secondary);
    color: var(--accent-blue);
    border: 1px solid var(--border-accent);
    text-transform: none;
  }

  .gap-badge-ipc {
    background: var(--bg-secondary);
    color: var(--accent-green);
    border: 1px solid var(--border-primary);
    text-transform: none;
  }

  .gap-subgraph-details {
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-md);
    background: var(--bg-primary);
    padding: 10px 12px;
  }

  .gap-subgraph-summary {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    cursor: pointer;
    font-size: var(--text-sm);
    font-weight: 500;
    color: var(--text-primary);
  }

  .gap-subgraph-grid {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(260px, 1fr));
    gap: 10px;
    margin-top: 10px;
  }

  .gap-subgraph-card {
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-sm);
    background: var(--bg-secondary);
    padding: 8px 10px;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .gap-subgraph-card-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    font-size: var(--text-xs);
    color: var(--text-primary);
  }

  .gap-toml-pre {
    margin: 0;
    padding: 8px;
    border-radius: var(--radius-sm);
    background: var(--bg-primary);
    border: 1px solid var(--border-subtle);
    font-family: var(--font-mono);
    font-size: 11px;
    color: var(--text-secondary);
    overflow-x: auto;
    white-space: pre;
  }

  .gap-badge-danger {
    background: var(--bg-secondary);
    color: var(--accent-red);
    border: 1px solid var(--accent-red);
    text-transform: none;
  }

  .gap-router-inline {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-shrink: 0;
  }

  .gap-router-select {
    width: auto;
    padding: 4px 8px;
    font-size: var(--text-xs);
  }

  .gap-controls-strip {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(220px, 1fr));
    gap: 10px;
  }

  .gap-control-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    padding: 10px 12px;
    border-radius: var(--radius-md);
    background: var(--bg-primary);
    border: 1px solid var(--border-subtle);
  }

  .gap-control-copy {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }

  .gap-control-title {
    font-size: var(--text-xs);
    font-weight: 600;
    color: var(--text-primary);
  }

  .gap-control-desc {
    font-size: var(--text-xs);
    color: var(--text-muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .gap-toggle-btn {
    padding: 4px 12px;
    font-size: var(--text-xs);
    flex-shrink: 0;
  }

  .gap-key-id {
    font-family: var(--font-mono);
    font-weight: 400;
    color: var(--text-secondary);
  }

  .gap-top-actions {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }

  .gap-kpi-grid {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(150px, 1fr));
    gap: 10px;
  }

  .gap-kpi-card {
    padding: 10px 12px;
    border-radius: var(--radius-md);
    background: var(--bg-primary);
    border: 1px solid var(--border-subtle);
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .gap-kpi-label {
    font-size: var(--text-xs);
    color: var(--text-muted);
  }

  .gap-kpi-value {
    font-size: var(--text-lg);
    font-weight: 600;
    font-family: var(--font-mono);
    color: var(--text-primary);
  }

  .gap-kpi-value.has-pending {
    color: var(--accent-yellow);
  }

  .gap-kpi-sub {
    font-size: var(--text-xs);
    color: var(--text-secondary);
    font-family: var(--font-mono);
  }

  .gap-endpoints-bar {
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding-top: 8px;
    border-top: 1px solid var(--border-subtle);
  }

  .gap-endpoints-label {
    font-size: var(--text-xs);
    font-weight: 600;
    color: var(--text-secondary);
  }

  .gap-endpoints-buttons {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
  }

  .gap-endpoint-btn {
    padding: 4px 10px;
    font-size: var(--text-xs);
    font-family: var(--font-mono);
  }

  .gap-muted-line {
    font-size: var(--text-xs);
    color: var(--text-muted);
  }

  .gap-error-line {
    font-size: var(--text-xs);
    color: var(--accent-red);
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .gap-mono {
    font-family: var(--font-mono);
  }
</style>
