<script lang="ts">
  import type { AgUiInterruptApprovalPayload } from "../../lib/api/aiAgui";
  import { t } from "../../lib/i18n.svelte";

  interface Props {
    id: string;
    payload: AgUiInterruptApprovalPayload;
    isSubmitting?: boolean;
    dryRunResult?: string | null;
    onApprove?: (id: string) => void;
    onDeny?: (id: string) => void;
    onDryRun?: (id: string) => void | Promise<void>;
  }

  let {
    id,
    payload,
    isSubmitting = false,
    dryRunResult = null,
    onApprove,
    onDeny,
    onDryRun,
  }: Props = $props();

  const safetyClass = $derived(payload.safety.toLowerCase());
  const effectiveDryRunOutput = $derived(dryRunResult ?? payload.dryRunOutput ?? "");
  const rawDetailsJson = $derived.by(() => {
    const details = payload.args ? { operation: payload.operation, args: payload.args } : { operation: payload.operation };
    return JSON.stringify(details, null, 2);
  });

  function diffKind(line: string): "add" | "remove" | "modify" | "neutral" {
    const trimmed = line.trimStart();
    if (trimmed.startsWith("+")) return "add";
    if (trimmed.startsWith("-")) return "remove";
    if (trimmed.startsWith("~")) return "modify";
    return "neutral";
  }

  function safetyLabel(safety: AgUiInterruptApprovalPayload["safety"]): string {
    switch (safety) {
      case "SAFE":
        return t("ai.approval_safety_safe", { default: "SAFE" });
      case "IRREVERSIBLE":
        return t("ai.approval_safety_irreversible", { default: "IRREVERSIBLE" });
      default:
        return t("ai.approval_safety_reversible", { default: "REVERSIBLE" });
    }
  }
</script>

<div
  class="ai-approval-card safety-{safetyClass}"
  role="region"
  aria-label={payload.title}
>
  <div class="ai-approval-header">
    <div class="ai-approval-icon" aria-hidden="true">
      <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
        <path d="M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10z"></path>
        {#if payload.safety === "IRREVERSIBLE"}
          <line x1="12" y1="8" x2="12" y2="12"></line>
          <line x1="12" y1="16" x2="12.01" y2="16"></line>
        {/if}
      </svg>
    </div>
    <div class="ai-approval-title-wrap">
      <h4 class="ai-approval-title">{payload.title}</h4>
      <span class="ai-approval-op">{payload.operation}</span>
    </div>
    <span class="ai-approval-badge safety-{safetyClass}">
      {safetyLabel(payload.safety)}
    </span>
  </div>

  {#if payload.summary}
    <p class="ai-approval-summary">{payload.summary}</p>
  {/if}

  {#if payload.diffLines.length > 0}
    <ul class="ai-approval-diff" aria-label={t("ai.approval_changes_label", { default: "Planned changes" })}>
      {#each payload.diffLines as line, i (`${i}-${line}`)}
        <li class="ai-diff-line kind-{diffKind(line)}">{line}</li>
      {/each}
    </ul>
  {/if}

  {#if effectiveDryRunOutput}
    <div class="ai-dryrun-box" role="status">
      <div class="ai-dryrun-label">{t("ai.approval_dry_run_preview", { default: "Dry-run preview" })}</div>
      <pre class="ai-dryrun-output">{effectiveDryRunOutput}</pre>
    </div>
  {/if}

  <details class="ai-approval-raw">
    <summary>{t("ai.approval_raw_details", { default: "Technical details" })}</summary>
    <pre class="ai-approval-raw-pre"><code>{rawDetailsJson}</code></pre>
  </details>

  <div class="ai-approval-actions">
    {#if payload.dryRunSupported && onDryRun}
      <button
        type="button"
        class="ai-approval-btn btn-dryrun"
        disabled={isSubmitting}
        onclick={() => onDryRun?.(id)}
        aria-label={t("ai.approval_dry_run_action", {
          default: "Dry-Run {title}",
          title: payload.title,
        })}
      >
        {t("ai.approval_dry_run", { default: "Dry-Run" })}
      </button>
    {/if}

    <button
      type="button"
      class="ai-approval-btn btn-deny"
      disabled={isSubmitting}
      onclick={() => onDeny?.(id)}
      aria-label={t("ai.deny_action", {
        default: "Deny {title}",
        title: payload.title,
      })}
    >
      {t("ai.deny", { default: "Deny" })}
    </button>

    <button
      type="button"
      class="ai-approval-btn btn-approve safety-{safetyClass}"
      disabled={isSubmitting}
      onclick={() => onApprove?.(id)}
      aria-label={t("ai.approve_action", {
        default: "Approve {title}",
        title: payload.title,
      })}
    >
      {t("ai.approve", { default: "Approve" })}
    </button>
  </div>
</div>

<style>
  .ai-approval-card {
    background: var(--bg-card);
    border: 1px solid color-mix(in srgb, var(--accent-yellow) 45%, transparent);
    border-radius: var(--radius-md);
    padding: 12px;
    display: flex;
    flex-direction: column;
    gap: 10px;
    box-shadow: var(--shadow-sm);
  }

  .ai-approval-card.safety-safe {
    border-color: color-mix(in srgb, var(--accent-green) 45%, transparent);
  }

  .ai-approval-card.safety-irreversible {
    border-color: color-mix(in srgb, var(--accent-red) 55%, transparent);
  }

  .ai-approval-header {
    display: flex;
    align-items: center;
    gap: 10px;
    min-width: 0;
  }

  .ai-approval-icon {
    width: 28px;
    height: 28px;
    border-radius: var(--radius-sm);
    background: var(--surface-inset);
    color: var(--accent-yellow);
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex-shrink: 0;
  }

  .ai-approval-card.safety-safe .ai-approval-icon {
    color: var(--accent-green);
  }

  .ai-approval-card.safety-irreversible .ai-approval-icon {
    color: var(--accent-red);
  }

  .ai-approval-title-wrap {
    flex: 1;
    min-width: 0;
  }

  .ai-approval-title {
    margin: 0;
    font-size: var(--text-sm);
    font-weight: 600;
    color: var(--text-primary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .ai-approval-op {
    font-family: var(--font-mono);
    font-size: 11px;
    color: var(--text-muted);
  }

  .ai-approval-badge {
    font-size: 10px;
    font-weight: 700;
    letter-spacing: 0.04em;
    padding: 2px 7px;
    border-radius: var(--radius-full);
    flex-shrink: 0;
    background: color-mix(in srgb, var(--accent-yellow) 14%, transparent);
    color: var(--accent-yellow);
    border: 1px solid color-mix(in srgb, var(--accent-yellow) 35%, transparent);
  }

  .ai-approval-badge.safety-safe {
    background: color-mix(in srgb, var(--accent-green) 14%, transparent);
    color: var(--accent-green);
    border-color: color-mix(in srgb, var(--accent-green) 35%, transparent);
  }

  .ai-approval-badge.safety-irreversible {
    background: color-mix(in srgb, var(--accent-red) 14%, transparent);
    color: var(--accent-red);
    border-color: color-mix(in srgb, var(--accent-red) 35%, transparent);
  }

  .ai-approval-summary {
    margin: 0;
    font-size: var(--text-xs);
    color: var(--text-secondary);
    line-height: 1.5;
  }

  .ai-approval-diff {
    list-style: none;
    margin: 0;
    padding: 6px;
    background: var(--surface-inset);
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-sm);
    display: flex;
    flex-direction: column;
    gap: 3px;
    font-family: var(--font-mono);
    font-size: 11px;
  }

  .ai-diff-line {
    padding: 3px 7px;
    border-radius: var(--radius-sm);
    color: var(--text-primary);
    overflow-wrap: anywhere;
  }

  .ai-diff-line.kind-add {
    background: color-mix(in srgb, var(--accent-green) 12%, transparent);
    color: var(--accent-green);
  }

  .ai-diff-line.kind-remove {
    background: color-mix(in srgb, var(--accent-red) 12%, transparent);
    color: var(--accent-red);
  }

  .ai-diff-line.kind-modify {
    background: color-mix(in srgb, var(--accent-blue) 12%, transparent);
    color: var(--accent-blue);
  }

  .ai-dryrun-box {
    background: var(--surface-inset);
    border: 1px solid color-mix(in srgb, var(--accent-blue) 35%, transparent);
    border-radius: var(--radius-sm);
    padding: 8px;
  }

  .ai-dryrun-label {
    font-size: 10px;
    font-weight: 600;
    color: var(--accent-blue);
    text-transform: uppercase;
    letter-spacing: 0.04em;
    margin-bottom: 4px;
  }

  .ai-dryrun-output {
    margin: 0;
    font-family: var(--font-mono);
    font-size: 11px;
    color: var(--text-primary);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    max-height: 160px;
    overflow-y: auto;
  }

  .ai-approval-raw {
    font-size: var(--text-xs);
    color: var(--text-muted);
  }

  .ai-approval-raw summary {
    cursor: pointer;
    user-select: none;
  }

  .ai-approval-raw summary:hover {
    color: var(--text-primary);
  }

  .ai-approval-raw-pre {
    margin: 6px 0 0;
    padding: 8px;
    background: var(--surface-inset);
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-sm);
    font-family: var(--font-mono);
    font-size: 11px;
    color: var(--text-secondary);
    overflow-x: auto;
    max-height: 160px;
  }

  .ai-approval-actions {
    display: flex;
    align-items: center;
    justify-content: flex-end;
    flex-wrap: wrap;
    gap: 8px;
  }

  .ai-approval-btn {
    padding: 6px 12px;
    border-radius: var(--radius-sm);
    font-size: var(--text-xs);
    font-weight: 600;
    font-family: inherit;
    cursor: pointer;
    transition: filter var(--transition-fast), background var(--transition-fast), border-color var(--transition-fast);
  }

  .ai-approval-btn:disabled {
    opacity: 0.5;
    cursor: not-allowed;
  }

  .btn-dryrun {
    background: transparent;
    border: 1px solid color-mix(in srgb, var(--accent-blue) 45%, transparent);
    color: var(--accent-blue);
    margin-right: auto;
  }

  .btn-dryrun:hover:not(:disabled) {
    background: color-mix(in srgb, var(--accent-blue) 12%, transparent);
  }

  .btn-deny {
    background: transparent;
    border: 1px solid var(--border-primary);
    color: var(--text-secondary);
  }

  .btn-deny:hover:not(:disabled) {
    background: color-mix(in srgb, var(--accent-red) 12%, transparent);
    border-color: var(--accent-red);
    color: var(--accent-red);
  }

  .btn-approve {
    background: var(--accent-green);
    border: none;
    color: var(--bg-app);
  }

  .btn-approve.safety-irreversible {
    background: var(--accent-red);
  }

  .btn-approve:hover:not(:disabled) {
    filter: brightness(1.08);
  }
</style>
