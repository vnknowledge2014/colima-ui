<script lang="ts">
  import { onMount } from "svelte";
  import { gapApi, type GapStatusSummary } from "../../lib/api/gap";
  import { globalToast } from "../../lib/globalToast";
  import { t } from "../../lib/i18n.svelte";
  import Icon from "../Icon.svelte";
  import GapExplorerModal from "../gap/GapExplorerModal.svelte";
  import SettingsSection from "./SettingsSection.svelte";

  let status = $state<GapStatusSummary | null>(null);
  let loading = $state(false);
  let errorMsg = $state<string | null>(null);
  let explorerOpen = $state(false);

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
      status = await gapApi.getStatus();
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

  onMount(() => {
    void loadStatus();
  });
</script>

<SettingsSection
  title={t("gap.section_title", { default: "GraphProtocol (GAP v1.2.6)" })}
  icon="Network"
  description={t("gap.section_desc", {
    default:
      "Post-quantum verified GraphQL, SSE Subscriptions, MCP (2026-07-28), AG-UI v1.0, and Dual-Mode A2A v1.0 gateway over your local Colima runtime.",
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
          class="btn btn-primary"
          onclick={() => (explorerOpen = true)}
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
  </div>
</SettingsSection>

<GapExplorerModal
  open={explorerOpen}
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
