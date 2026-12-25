<script lang="ts">
  import type { ToolStepPayload } from "../../lib/aiToolStep";
  import { t } from "../../lib/i18n.svelte";
  import ToolStepCard from "./ToolStepCard.svelte";

  interface Props {
    steps: ToolStepPayload[];
    defaultOpen?: boolean;
    onApprove?: (id: string) => void;
    onDeny?: (id: string) => void;
  }

  let {
    steps = [],
    defaultOpen,
    onApprove,
    onDeny,
  }: Props = $props();

  const hasPending = $derived(steps.some((s) => s.status === "pending_approval"));
  const hasRunning = $derived(steps.some((s) => s.status === "running"));
  const failedCount = $derived(steps.filter((s) => s.status === "failed").length);
  const deniedCount = $derived(steps.filter((s) => s.status === "denied").length);

  const isActive = $derived(hasPending || hasRunning);

  const overallStatus = $derived.by(() => {
    if (hasPending) return "pending_approval";
    if (hasRunning) return "running";
    if (failedCount > 0) return "failed";
    if (deniedCount > 0) return "denied";
    return "succeeded";
  });

  const elapsedLabel = $derived.by(() => {
    const timestamps = steps
      .map((s) => s.timestamp)
      .filter((ts): ts is number => typeof ts === "number" && Number.isFinite(ts));
    if (timestamps.length < 2) return "";
    const diffMs = Math.max(...timestamps) - Math.min(...timestamps);
    if (diffMs <= 0) return "";
    if (diffMs < 100) return "<0.1s";
    return `${(diffMs / 1000).toFixed(1)}s`;
  });

  const summaryText = $derived.by(() => {
    const count = steps.length;
    if (hasPending) {
      return count === 1
        ? t("ai.timeline_pending_single", { default: "Action awaiting approval" })
        : t("ai.timeline_pending_multi", {
            default: "Action awaiting approval · {count} steps",
            count,
          });
    }
    if (hasRunning) {
      return count === 1
        ? t("ai.timeline_running_single", { default: "Running 1 step…" })
        : t("ai.timeline_running_multi", {
            default: "Running {count} steps…",
            count,
          });
    }
    if (failedCount > 0) {
      return t("ai.timeline_failed", {
        default: "{count} steps · {failed} failed",
        count,
        failed: failedCount,
      });
    }
    if (deniedCount > 0) {
      return t("ai.timeline_denied", {
        default: "{count} steps · {denied} denied",
        count,
        denied: deniedCount,
      });
    }
    return count === 1
      ? t("ai.timeline_checked_single", { default: "Checked 1 step" })
      : t("ai.timeline_checked_multi", {
          default: "Checked {count} steps",
          count,
        });
  });

  // Track whether the user manually toggled while settled; auto-expand while active
  // and auto-collapse as soon as an active turn finishes.
  let openState = $state(false);
  let initialized = false;
  let wasActive = false;

  $effect(() => {
    const active = isActive;
    if (!initialized) {
      initialized = true;
      wasActive = active;
      openState = defaultOpen ?? active;
      return;
    }
    if (active && !wasActive) {
      openState = true;
    } else if (!active && wasActive) {
      openState = false;
    }
    wasActive = active;
  });

  function handleToggle(e: Event) {
    const details = e.currentTarget as HTMLDetailsElement;
    openState = details.open;
  }
</script>

<details
  class="ai-timeline status-{overallStatus}"
  open={openState}
  ontoggle={handleToggle}
>
  <summary class="ai-timeline-summary">
    <span class="ai-timeline-dot status-{overallStatus}" aria-hidden="true"></span>
    <span class="ai-timeline-label">{summaryText}</span>
    {#if elapsedLabel}
      <span class="ai-timeline-meta">· {elapsedLabel}</span>
    {/if}
    <svg
      class="ai-timeline-chevron"
      class:open={openState}
      width="12"
      height="12"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      stroke-width="2.5"
      aria-hidden="true"
    >
      <polyline points="6 9 12 15 18 9"></polyline>
    </svg>
  </summary>

  <div class="ai-timeline-body">
    {#each steps as step, idx (step.id ?? `${step.name}-${idx}`)}
      <ToolStepCard {step} {onApprove} {onDeny} />
    {/each}
  </div>
</details>

<style>
  .ai-timeline {
    background: var(--bg-card);
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-md);
    overflow: hidden;
    transition: border-color var(--transition-fast);
  }

  .ai-timeline.status-running {
    border-color: color-mix(in srgb, var(--accent-blue) 45%, transparent);
  }

  .ai-timeline.status-pending_approval {
    border-color: color-mix(in srgb, var(--accent-yellow) 55%, transparent);
  }

  .ai-timeline.status-failed {
    border-color: color-mix(in srgb, var(--accent-red) 45%, transparent);
  }

  .ai-timeline-summary {
    list-style: none;
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 7px 12px;
    cursor: pointer;
    user-select: none;
    font-size: var(--text-xs);
    color: var(--text-secondary);
    transition: background var(--transition-fast), color var(--transition-fast);
  }

  .ai-timeline-summary::-webkit-details-marker {
    display: none;
  }

  .ai-timeline-summary:hover {
    background: var(--bg-card-hover);
    color: var(--text-primary);
  }

  .ai-timeline-dot {
    width: 8px;
    height: 8px;
    border-radius: var(--radius-full);
    flex-shrink: 0;
  }

  .ai-timeline-dot.status-succeeded {
    background: var(--accent-green);
  }

  .ai-timeline-dot.status-running {
    background: transparent;
    border: 2px solid color-mix(in srgb, var(--accent-blue) 25%, transparent);
    border-top-color: var(--accent-blue);
    animation: ai-timeline-spin 0.9s linear infinite;
  }

  .ai-timeline-dot.status-pending_approval {
    background: var(--accent-yellow);
    box-shadow: 0 0 0 2px var(--accent-yellow-glow);
  }

  .ai-timeline-dot.status-failed {
    background: var(--accent-red);
  }

  .ai-timeline-dot.status-denied {
    background: var(--text-muted);
  }

  @keyframes ai-timeline-spin {
    to { transform: rotate(360deg); }
  }

  .ai-timeline-label {
    font-weight: 500;
    color: var(--text-primary);
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .ai-timeline-meta {
    color: var(--text-muted);
    font-family: var(--font-mono);
    font-size: 11px;
    flex-shrink: 0;
  }

  .ai-timeline-chevron {
    margin-left: auto;
    color: var(--text-muted);
    flex-shrink: 0;
    transition: transform var(--transition-fast);
  }

  .ai-timeline-chevron.open {
    transform: rotate(180deg);
  }

  .ai-timeline-body {
    padding: 4px 10px 10px;
    border-top: 1px solid var(--border-subtle);
    background: var(--surface-inset);
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
</style>
