<script lang="ts" module>
  export type DiagnosisCause =
    | "missingEnvVar"
    | "portConflict"
    | "oomKilled"
    | "platformMismatch"
    | "permissionDenied"
    | "configSyntaxError"
    | "missingCommand"
    | "dependencyUnreachable"
    | "diskFull"
    | "unknown";

  export type DiagnosisConfidence = "high" | "medium" | "low";

  export type QuickFixAction =
    | { kind: "addEnvVar"; key: string; generateSecret: boolean; suggestedValue?: string | null }
    | { kind: "remapPort"; containerPort: number; suggestedHostPort: number }
    | { kind: "increaseMemory"; currentHint: string }
    | { kind: "switchPlatform"; suggestedPlatform: string }
    | { kind: "fixPermissions"; pathHint: string }
    | { kind: "viewFullLogs" }
    | { kind: "askAiAgent" };

  export interface S1TriageSummary {
    category: string;
    confidence: number;
    model: string;
    router: string;
    outputTokens: number;
    probabilities: Array<{ key: string; probability: number }>;
  }

  export interface StoppedDiagnosis {
    containerId: string;
    image: string;
    cause: DiagnosisCause;
    confidence: DiagnosisConfidence;
    title: string;
    summary: string;
    evidenceLine?: string | null;
    exitCode: number;
    quickFixes: QuickFixAction[];
    s1Triage?: S1TriageSummary | null;
  }

  const SECRET_CHARSET = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";

  /** Generate a uniform CSPRNG alphanumeric secret via Web Crypto. */
  export function generateSecureSecret(length = 24): string {
    const limit = 248; // largest multiple of 62 <= 256
    let out = "";
    const buf = new Uint8Array(Math.max(32, length * 2));
    while (out.length < length) {
      globalThis.crypto.getRandomValues(buf);
      for (const byte of buf) {
        if (byte < limit) {
          out += SECRET_CHARSET[byte % SECRET_CHARSET.length];
          if (out.length === length) break;
        }
      }
    }
    return out;
  }
</script>

<script lang="ts">
  import { t } from "../../lib/i18n.svelte";

  interface Props {
    diagnosis: StoppedDiagnosis | null;
    loading?: boolean;
    onApplyFix?: (fix: QuickFixAction, generatedSecret?: string) => void;
    onAskAi?: (diagnosis: StoppedDiagnosis) => void;
  }

  let { diagnosis, loading = false, onApplyFix, onAskAi }: Props = $props();

  function causeLabel(cause: DiagnosisCause): string {
    switch (cause) {
      case "missingEnvVar":
        return t("containers.why_stopped.cause_missing_env", { default: "Missing Env Var" });
      case "portConflict":
        return t("containers.why_stopped.cause_port_conflict", { default: "Port Conflict" });
      case "oomKilled":
        return t("containers.why_stopped.cause_oom_killed", { default: "Out of Memory" });
      case "platformMismatch":
        return t("containers.why_stopped.cause_platform_mismatch", { default: "Platform Mismatch" });
      case "permissionDenied":
        return t("containers.why_stopped.cause_permission_denied", { default: "Permission Denied" });
      case "configSyntaxError":
        return t("containers.why_stopped.cause_config_syntax", { default: "Config Syntax Error" });
      case "missingCommand":
        return t("containers.why_stopped.cause_missing_command", { default: "Missing Command" });
      case "dependencyUnreachable":
        return t("containers.why_stopped.cause_dependency_unreachable", {
          default: "Dependency Unreachable",
        });
      case "diskFull":
        return t("containers.why_stopped.cause_disk_full", { default: "Disk Full" });
      case "unknown":
        return t("containers.why_stopped.cause_unknown", { default: "Unknown Cause" });
    }
  }

  function causeTone(cause: DiagnosisCause): "critical" | "warning" | "muted" {
    if (cause === "oomKilled" || cause === "diskFull" || cause === "permissionDenied") {
      return "critical";
    }
    if (cause === "unknown") return "muted";
    return "warning";
  }

  function confidenceLabel(confidence: DiagnosisConfidence): string {
    switch (confidence) {
      case "high":
        return t("containers.why_stopped.confidence_high", { default: "High confidence" });
      case "medium":
        return t("containers.why_stopped.confidence_medium", { default: "Medium confidence" });
      case "low":
        return t("containers.why_stopped.confidence_low", { default: "Low confidence" });
    }
  }

  function fixLabel(fix: QuickFixAction): string {
    switch (fix.kind) {
      case "addEnvVar":
        return fix.generateSecret
          ? t("containers.why_stopped.generate_secret_rerun", {
              default: "Generate Secret & Re-run",
            })
          : t("containers.why_stopped.add_env_var", {
              default: "Set {key}",
              key: fix.key,
            });
      case "remapPort":
        return t("containers.why_stopped.remap_port", {
          default: "Remap Port to {port}",
          port: fix.suggestedHostPort,
        });
      case "increaseMemory":
        return t("containers.why_stopped.increase_memory", { default: "Increase Memory" });
      case "switchPlatform":
        return t("containers.why_stopped.switch_platform", {
          default: "Use {platform}",
          platform: fix.suggestedPlatform,
        });
      case "fixPermissions":
        return t("containers.why_stopped.fix_permissions", { default: "Fix Permissions" });
      case "viewFullLogs":
        return t("containers.why_stopped.view_logs", { default: "View Full Logs" });
      case "askAiAgent":
        return t("containers.why_stopped.ask_ai", { default: "Ask AI Agent" });
    }
  }

  function handleActionClick(diag: StoppedDiagnosis, fix: QuickFixAction) {
    if (fix.kind === "askAiAgent") {
      if (onAskAi) {
        onAskAi(diag);
      } else {
        onApplyFix?.(fix);
      }
      return;
    }
    if (fix.kind === "addEnvVar") {
      const secret = fix.generateSecret ? generateSecureSecret(24) : (fix.suggestedValue ?? undefined);
      onApplyFix?.(fix, secret);
      return;
    }
    onApplyFix?.(fix);
  }

  function isPrimaryFix(fix: QuickFixAction): boolean {
    return fix.kind !== "viewFullLogs" && fix.kind !== "askAiAgent";
  }
</script>

{#if loading}
  <section
    class="why-stopped-card why-stopped-loading"
    aria-live="polite"
    aria-label={t("containers.why_stopped.label", { default: "Why Stopped" })}
  >
    <div class="why-stopped-header">
      <span class="why-stopped-spinner" aria-hidden="true"></span>
      <span class="why-stopped-loading-text">
        {t("containers.why_stopped.analyzing", { default: "Analyzing why container stopped..." })}
      </span>
    </div>
  </section>
{:else if diagnosis}
  {const tone = $derived(causeTone(diagnosis.cause))}
  <section
    class="why-stopped-card tone-{tone}"
    aria-label={t("containers.why_stopped.label", { default: "Why Stopped" })}
  >
    <div class="why-stopped-header">
      <div class="why-stopped-badges">
        <span class="cause-badge tone-{tone}">
          <svg
            width="12"
            height="12"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            stroke-width="2.2"
            stroke-linecap="round"
            stroke-linejoin="round"
            aria-hidden="true"
          >
            <circle cx="12" cy="12" r="10" />
            <line x1="12" y1="8" x2="12" y2="12" />
            <line x1="12" y1="16" x2="12.01" y2="16" />
          </svg>
          {causeLabel(diagnosis.cause)}
        </span>
        <span class="meta-pill">
          {t("containers.why_stopped.exit_code", {
            default: "Exit {code}",
            code: diagnosis.exitCode,
          })}
        </span>
        <span class="meta-pill">{confidenceLabel(diagnosis.confidence)}</span>
        {#if diagnosis.s1Triage}
          <span
            class="meta-pill s1-triage-pill"
            title={`System-1 (${diagnosis.s1Triage.model} / ${diagnosis.s1Triage.router})`}
          >
            {t("containers.why_stopped.s1_pill", {
              default: "S1: {category} ({pct}%) · {out} out tok",
              category: diagnosis.s1Triage.category,
              pct: Math.round(diagnosis.s1Triage.confidence * 100),
              out: diagnosis.s1Triage.outputTokens,
            })}
          </span>
        {/if}
      </div>
    </div>

    <h3 class="why-stopped-title">{diagnosis.title}</h3>
    <p class="why-stopped-summary">{diagnosis.summary}</p>

    {#if diagnosis.evidenceLine}
      <div class="why-stopped-evidence-wrap">
        <span class="why-stopped-evidence-label">
          {t("containers.why_stopped.evidence", { default: "Evidence" })}
        </span>
        <pre class="why-stopped-evidence">{diagnosis.evidenceLine}</pre>
      </div>
    {/if}

    {#if diagnosis.quickFixes.length > 0}
      <div class="why-stopped-actions">
        {#each diagnosis.quickFixes as fix, idx (`${fix.kind}-${idx}`)}
          <button
            type="button"
            class="btn {isPrimaryFix(fix) ? 'btn-primary' : 'btn-ghost'} why-stopped-btn"
            onclick={() => handleActionClick(diagnosis, fix)}
          >
            {fixLabel(fix)}
          </button>
        {/each}
      </div>
    {/if}
  </section>
{/if}

<style>
  .why-stopped-card {
    background: var(--bg-card);
    border: 1px solid var(--border-primary);
    border-radius: var(--radius-md);
    padding: 12px 14px;
    margin-bottom: 14px;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .why-stopped-card.tone-critical {
    border-color: var(--accent-red);
    box-shadow: 0 0 0 1px var(--accent-red-glow);
  }

  .why-stopped-card.tone-warning {
    border-color: var(--accent-yellow);
    box-shadow: 0 0 0 1px var(--accent-yellow-glow);
  }

  .why-stopped-loading {
    flex-direction: row;
    align-items: center;
  }

  .why-stopped-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    flex-wrap: wrap;
  }

  .why-stopped-badges {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-wrap: wrap;
  }

  .cause-badge {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    padding: 2px 8px;
    border-radius: var(--radius-full);
    font-size: var(--text-xs);
    font-weight: 700;
    letter-spacing: 0.03em;
    text-transform: uppercase;
  }

  .cause-badge.tone-critical {
    background: var(--accent-red-glow);
    color: var(--accent-red);
    border: 1px solid var(--accent-red);
  }

  .cause-badge.tone-warning {
    background: var(--accent-yellow-glow);
    color: var(--accent-yellow);
    border: 1px solid var(--accent-yellow);
  }

  .cause-badge.tone-muted {
    background: var(--surface-inset);
    color: var(--text-secondary);
    border: 1px solid var(--border-primary);
  }

  .meta-pill {
    display: inline-flex;
    align-items: center;
    padding: 2px 8px;
    border-radius: var(--radius-full);
    font-size: var(--text-xs);
    font-family: var(--font-mono);
    color: var(--text-secondary);
    background: var(--surface-inset);
    border: 1px solid var(--border-subtle);
  }

  .why-stopped-title {
    margin: 0;
    font-size: var(--text-sm);
    font-weight: 600;
    color: var(--text-primary);
  }

  .why-stopped-summary {
    margin: 0;
    font-size: var(--text-xs);
    line-height: 1.5;
    color: var(--text-secondary);
  }

  .why-stopped-evidence-wrap {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .why-stopped-evidence-label {
    font-size: var(--text-xs);
    color: var(--text-muted);
    text-transform: uppercase;
    letter-spacing: 0.04em;
  }

  .why-stopped-evidence {
    margin: 0;
    padding: 8px 10px;
    border-radius: var(--radius-sm);
    background: var(--surface-inset);
    border: 1px solid var(--border-subtle);
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    color: var(--text-primary);
    white-space: pre-wrap;
    word-break: break-word;
    max-height: 120px;
    overflow-y: auto;
  }

  .why-stopped-actions {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
    margin-top: 2px;
  }

  .why-stopped-btn {
    font-size: var(--text-xs);
    padding: 5px 10px;
  }

  .why-stopped-spinner {
    width: 14px;
    height: 14px;
    border-radius: var(--radius-full);
    border: 2px solid var(--border-primary);
    border-top-color: var(--accent-blue);
    animation: why-stopped-spin 0.8s linear infinite;
    flex-shrink: 0;
  }

  .why-stopped-loading-text {
    font-size: var(--text-xs);
    color: var(--text-secondary);
  }

  @keyframes why-stopped-spin {
    to {
      transform: rotate(360deg);
    }
  }

  @media (prefers-reduced-motion: reduce) {
    .why-stopped-spinner {
      animation: none;
    }
  }
</style>
