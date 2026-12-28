<script lang="ts" module>
  export interface EnvNeed {
    key: string;
    required: boolean;
    isSecret: boolean;
    defaultValue?: string | null;
    description: string;
  }

  export interface ImageNeedsReport {
    image: string;
    requiredEnv: EnvNeed[];
    recommendedEnv: EnvNeed[];
    exposedPorts: string[];
    volumes: string[];
    source: string;
  }
</script>

<script lang="ts">
  import { t } from "../../lib/i18n.svelte";
  import { generateSecureSecret } from "./WhyStoppedCard.svelte";

  interface Props {
    report: ImageNeedsReport | null;
    loading?: boolean;
    envValues?: Record<string, string>;
    onEnvChange?: (key: string, value: string) => void;
    onAddPort?: (portMapping: string) => void;
    onAddVolume?: (volumePath: string) => void;
  }

  let {
    report,
    loading = false,
    envValues = {},
    onEnvChange,
    onAddPort,
    onAddVolume,
  }: Props = $props();

  let localValues = $state<Record<string, string>>({});
  let revealed = $state<Record<string, boolean>>({});
  let showRecommended = $state(false);

  function valueFor(need: EnvNeed): string {
    if (need.key in envValues) return envValues[need.key] ?? "";
    if (need.key in localValues) return localValues[need.key] ?? "";
    return need.defaultValue ?? "";
  }

  function updateEnv(key: string, value: string) {
    localValues = { ...localValues, [key]: value };
    onEnvChange?.(key, value);
  }

  function handleGenerateSecret(key: string) {
    const secret = generateSecureSecret(24);
    updateEnv(key, secret);
  }

  function toggleReveal(key: string) {
    revealed = { ...revealed, [key]: !revealed[key] };
  }

  function cleanPort(port: string): string {
    return port.replace(/\/(tcp|udp)$/i, "").trim();
  }

  function sourceLabel(source: string): string {
    if (source === "entrypoint+heuristics") {
      return t("containers.image_needs.source_entrypoint", {
        default: "entrypoint + heuristics",
      });
    }
    if (source === "inspect") {
      return t("containers.image_needs.source_inspect", { default: "image inspect" });
    }
    return t("containers.image_needs.source_heuristics", { default: "heuristics" });
  }

  const hasContent = $derived(
    !!report &&
      (report.requiredEnv.length > 0 ||
        report.recommendedEnv.length > 0 ||
        report.exposedPorts.length > 0 ||
        report.volumes.length > 0),
  );
</script>

{#snippet envRow(need: EnvNeed, showRequiredBadge: boolean)}
  <div class="env-row">
    <div class="env-row-meta">
      <code class="env-key">{need.key}</code>
      {#if showRequiredBadge}
        <span class="need-badge need-required">
          {t("containers.image_needs.required_badge", { default: "Required" })}
        </span>
      {/if}
      {#if need.isSecret}
        <span class="need-badge need-secret">
          {t("containers.image_needs.secret_badge", { default: "Secret" })}
        </span>
      {/if}
    </div>
    <p class="env-desc">{need.description}</p>
    <div class="env-input-row">
      <input
        class="input env-input"
        type={need.isSecret && !revealed[need.key] ? "password" : "text"}
        value={valueFor(need)}
        aria-label={need.key}
        placeholder={t("containers.image_needs.enter_value", {
          default: "Enter value for {key}",
          key: need.key,
        })}
        oninput={(e) => updateEnv(need.key, (e.currentTarget as HTMLInputElement).value)}
      />
      {#if need.isSecret}
        <button
          type="button"
          class="btn btn-ghost env-action-btn"
          aria-label={revealed[need.key]
            ? t("containers.image_needs.hide_secret", { default: "Hide secret" })
            : t("containers.image_needs.show_secret", { default: "Show secret" })}
          onclick={() => toggleReveal(need.key)}
        >
          {revealed[need.key]
            ? t("containers.image_needs.hide_secret", { default: "Hide secret" })
            : t("containers.image_needs.show_secret", { default: "Show secret" })}
        </button>
        <button
          type="button"
          class="btn btn-primary env-action-btn"
          onclick={() => handleGenerateSecret(need.key)}
        >
          {t("containers.image_needs.generate_secret", { default: "Generate Secret" })}
        </button>
      {/if}
    </div>
  </div>
{/snippet}

{#if loading}
  <div class="image-needs-panel image-needs-loading" aria-live="polite">
    <span class="image-needs-spinner" aria-hidden="true"></span>
    <span class="image-needs-muted">
      {t("containers.image_needs.inspecting", { default: "Inspecting image requirements..." })}
    </span>
  </div>
{:else if report && hasContent}
  <div class="image-needs-panel">
    <div class="image-needs-head">
      <span class="image-needs-title">
        {t("containers.image_needs.title", { default: "Detected Image Requirements" })}
      </span>
      <span class="source-pill">{sourceLabel(report.source)}</span>
    </div>

    {#if report.requiredEnv.length > 0}
      <div class="env-group">
        <div class="env-group-label">
          {t("containers.image_needs.required_env", { default: "Required environment variables" })}
        </div>
        {#each report.requiredEnv as need (need.key)}
          {@render envRow(need, true)}
        {/each}
      </div>
    {/if}

    {#if report.recommendedEnv.length > 0}
      <div class="env-group">
        <button
          type="button"
          class="env-toggle-btn"
          aria-expanded={showRecommended || report.requiredEnv.length === 0}
          onclick={() => (showRecommended = !showRecommended)}
        >
          <span>
            {t("containers.image_needs.recommended_env", {
              default: "Recommended environment variables",
            })} ({report.recommendedEnv.length})
          </span>
          <span class="toggle-caret">{showRecommended || report.requiredEnv.length === 0 ? "▾" : "▸"}</span>
        </button>

        {#if showRecommended || report.requiredEnv.length === 0}
          {#each report.recommendedEnv as need (need.key)}
            {@render envRow(need, false)}
          {/each}
        {/if}
      </div>
    {/if}

    {#if report.exposedPorts.length > 0}
      <div class="hints-row">
        <span class="hints-label">
          {t("containers.image_needs.exposed_ports", { default: "Exposed ports" })}
        </span>
        <div class="hint-pills">
          {#each report.exposedPorts as port (port)}
            {const clean = $derived(cleanPort(port))}
            <button
              type="button"
              class="hint-pill"
              title={t("containers.image_needs.add_port_hint", {
                default: "Add port mapping {port}:{port}",
                port: clean,
              })}
              onclick={() => onAddPort?.(`${clean}:${clean}`)}
            >
              + {clean}:{clean}
            </button>
          {/each}
        </div>
      </div>
    {/if}

    {#if report.volumes.length > 0}
      <div class="hints-row">
        <span class="hints-label">
          {t("containers.image_needs.volumes", { default: "Data volumes" })}
        </span>
        <div class="hint-pills">
          {#each report.volumes as vol (vol)}
            <button
              type="button"
              class="hint-pill hint-pill-muted"
              title={t("containers.image_needs.add_volume_hint", {
                default: "Add volume mount for {volume}",
                volume: vol,
              })}
              onclick={() => onAddVolume?.(vol)}
            >
              {vol}
            </button>
          {/each}
        </div>
      </div>
    {/if}
  </div>
{/if}

<style>
  .image-needs-panel {
    background: var(--surface-inset);
    border: 1px solid var(--border-primary);
    border-radius: var(--radius-md);
    padding: 10px 12px;
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  .image-needs-loading {
    flex-direction: row;
    align-items: center;
    gap: 8px;
  }

  .image-needs-spinner {
    width: 12px;
    height: 12px;
    border-radius: var(--radius-full);
    border: 2px solid var(--border-primary);
    border-top-color: var(--accent-blue);
    animation: image-needs-spin 0.8s linear infinite;
    flex-shrink: 0;
  }

  .image-needs-muted {
    font-size: var(--text-xs);
    color: var(--text-secondary);
  }

  .image-needs-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
  }

  .image-needs-title {
    font-size: var(--text-xs);
    font-weight: 600;
    color: var(--text-primary);
    text-transform: uppercase;
    letter-spacing: 0.04em;
  }

  .source-pill {
    font-size: var(--text-xs);
    font-family: var(--font-mono);
    color: var(--text-muted);
    background: var(--bg-card);
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-full);
    padding: 1px 8px;
  }

  .env-group {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .env-group-label {
    font-size: var(--text-xs);
    font-weight: 600;
    color: var(--text-secondary);
  }

  .env-toggle-btn {
    display: flex;
    align-items: center;
    justify-content: space-between;
    background: none;
    border: none;
    padding: 2px 0;
    color: var(--text-secondary);
    font-size: var(--text-xs);
    font-weight: 600;
    font-family: var(--font-sans);
    cursor: pointer;
    text-align: left;
  }

  .env-toggle-btn:hover {
    color: var(--text-primary);
  }

  .toggle-caret {
    color: var(--text-muted);
  }

  .env-row {
    background: var(--bg-card);
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-sm);
    padding: 8px 10px;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .env-row-meta {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-wrap: wrap;
  }

  .env-key {
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    font-weight: 600;
    color: var(--text-primary);
  }

  .need-badge {
    font-size: var(--text-xs);
    padding: 1px 6px;
    border-radius: var(--radius-full);
    font-weight: 600;
  }

  .need-required {
    background: var(--accent-yellow-glow);
    color: var(--accent-yellow);
    border: 1px solid var(--accent-yellow);
  }

  .need-secret {
    background: var(--accent-purple-glow);
    color: var(--accent-purple);
    border: 1px solid var(--accent-purple);
  }

  .env-desc {
    margin: 0;
    font-size: var(--text-xs);
    color: var(--text-muted);
    line-height: 1.4;
  }

  .env-input-row {
    display: flex;
    align-items: center;
    gap: 6px;
    margin-top: 2px;
  }

  .env-input {
    flex: 1;
    padding: 6px 8px;
    font-family: var(--font-mono);
    font-size: var(--text-xs);
  }

  .env-action-btn {
    font-size: var(--text-xs);
    padding: 5px 8px;
    flex-shrink: 0;
  }

  .hints-row {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }

  .hints-label {
    font-size: var(--text-xs);
    color: var(--text-secondary);
    font-weight: 500;
  }

  .hint-pills {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-wrap: wrap;
  }

  .hint-pill {
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    padding: 2px 8px;
    border-radius: var(--radius-full);
    background: var(--accent-blue-glow);
    color: var(--accent-blue);
    border: 1px solid var(--border-accent);
    cursor: pointer;
    transition: background var(--transition-fast);
  }

  .hint-pill:hover {
    background: var(--surface-hover);
  }

  .hint-pill-muted {
    background: var(--bg-card);
    color: var(--text-secondary);
    border: 1px solid var(--border-subtle);
  }

  @keyframes image-needs-spin {
    to {
      transform: rotate(360deg);
    }
  }

  @media (prefers-reduced-motion: reduce) {
    .image-needs-spinner {
      animation: none;
    }
  }
</style>
