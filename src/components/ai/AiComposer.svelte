<script lang="ts">
  import { tick } from "svelte";
  import { t } from "../../lib/i18n.svelte";
  import { normalizeMemoryToGiB } from "../../lib/normalizers";
  import type { ColimaInstance, DockerContainer } from "../../lib/api/types";
  import {
    SLASH_COMMANDS,
    type AgUiMention,
    type AgUiRunMeta,
    type SlashCommandSpec,
  } from "../../lib/api/aiAgui";

  interface Props {
    value?: string;
    isProcessing?: boolean;
    queuedMessage?: string;
    liveContextEnabled?: boolean;
    activeContextLabel?: string;
    pinnedMentions?: AgUiMention[];
    lastRunMeta?: AgUiRunMeta | null;
    containers?: DockerContainer[];
    instances?: ColimaInstance[];
    inputEl?: HTMLTextAreaElement;
    onSend?: () => void;
    onStop?: () => void;
    onCancelQueued?: () => void;
    onToggleLiveContext?: (enabled: boolean) => void;
    onAddMention?: (mention: AgUiMention) => void;
    onRemoveMention?: (kind: AgUiMention["kind"], id: string) => void;
    onSelectSlashCommand?: (command: SlashCommandSpec) => void;
  }

  let {
    value = $bindable(""),
    isProcessing = false,
    queuedMessage = "",
    liveContextEnabled = true,
    activeContextLabel = "",
    pinnedMentions = [],
    lastRunMeta = null,
    containers = [],
    instances = [],
    inputEl = $bindable(),
    onSend,
    onStop,
    onCancelQueued,
    onToggleLiveContext,
    onAddMention,
    onRemoveMention,
    onSelectSlashCommand,
  }: Props = $props();

  const INPUT_MIN_HEIGHT = 36;
  const INPUT_MAX_HEIGHT = 140;

  let inputWidth = $state(0);
  let activePopoverIdx = $state(0);
  let dismissedSlashQuery = $state<string | null>(null);
  let dismissedMentionQuery = $state<string | null>(null);

  /**
   * True while an IME is assembling a character.
   * Guarded manually in addition to `KeyboardEvent.isComposing` because the
   * trailing Enter that commits a Vietnamese/CJK candidate can fire with
   * `isComposing === false` in Chromium.
   */
  let isComposing = false;

  function autoGrowTextarea() {
    if (!inputEl) return;
    if (!inputEl.value) {
      inputEl.style.height = `${INPUT_MIN_HEIGHT}px`;
      return;
    }
    if (!inputEl.clientWidth) return;
    inputEl.style.height = "auto";
    inputEl.style.height = `${Math.min(inputEl.scrollHeight, INPUT_MAX_HEIGHT)}px`;
  }

  $effect(() => {
    void value;
    if (inputWidth > 0) autoGrowTextarea();
  });

  // ===== `/` Slash Command Detection =====
  const slashQuery = $derived.by(() => {
    const match = value.match(/^\/([a-z]*)$/i);
    if (!match) return null;
    if (dismissedSlashQuery === value) return null;
    return match[1].toLowerCase();
  });

  const matchingSlashCommands = $derived.by(() => {
    if (slashQuery === null) return [];
    return SLASH_COMMANDS.filter((c) =>
      c.command.slice(1).toLowerCase().startsWith(slashQuery),
    );
  });

  const showSlashPopover = $derived(
    slashQuery !== null && matchingSlashCommands.length > 0,
  );

  // ===== `@` Resource Mention Detection =====
  interface MentionCandidate {
    mention: AgUiMention;
    subtext: string;
  }

  const mentionMatch = $derived.by(() => {
    if (showSlashPopover) return null;
    const match = value.match(/(?:^|\s)(@([^\s]*))$/);
    if (!match) return null;
    if (dismissedMentionQuery === match[1]) return null;
    return { token: match[1], query: match[2].toLowerCase() };
  });

  const matchingMentions = $derived.by((): MentionCandidate[] => {
    if (!mentionMatch) return [];
    const q = mentionMatch.query;
    const items: MentionCandidate[] = [];

    for (const c of containers) {
      const rawName = (Array.isArray(c.Names) ? c.Names[0] : c.Names) || c.Id?.slice(0, 12) || "";
      const cleanName = String(rawName).replace(/^\//, "").trim();
      if (!cleanName) continue;
      if (q && !cleanName.toLowerCase().includes(q) && !`container:${cleanName}`.toLowerCase().includes(q)) {
        continue;
      }
      items.push({
        mention: { kind: "container", id: cleanName, label: cleanName },
        subtext: [c.State || c.Status, c.Image].filter(Boolean).join(" · "),
      });
    }

    for (const inst of instances) {
      if (!inst?.name) continue;
      if (q && !inst.name.toLowerCase().includes(q) && !`instance:${inst.name}`.toLowerCase().includes(q)) {
        continue;
      }
      items.push({
        mention: { kind: "instance", id: inst.name, label: inst.name },
        subtext: `${inst.status || "Unknown"} · ${inst.cpus}C/${normalizeMemoryToGiB(inst.memory)}G`,
      });
    }

    return items.slice(0, 8);
  });

  const showMentionPopover = $derived(
    mentionMatch !== null && matchingMentions.length > 0,
  );

  $effect(() => {
    const count = showSlashPopover
      ? matchingSlashCommands.length
      : showMentionPopover
        ? matchingMentions.length
        : 0;
    if (activePopoverIdx >= count) activePopoverIdx = 0;
  });

  const runSpeedBadge = $derived.by(() => {
    if (!lastRunMeta) return null;
    const durationText = lastRunMeta.latencyMs >= 1000
      ? `${(lastRunMeta.latencyMs / 1000).toFixed(1)}s`
      : `${Math.round(lastRunMeta.latencyMs)}ms`;
    if (lastRunMeta.source === "slash" || lastRunMeta.source === "s1-fast") {
      const tokens = lastRunMeta.outputTokens ?? 0;
      return {
        fast: true,
        text: t("ai.fast_path_badge", {
          default: "⚡ S1 · {tokens} tokens · {ms}ms",
          tokens,
          ms: Math.max(0, Math.round(lastRunMeta.latencyMs)),
        }),
        title: t("ai.fast_path_badge_title", {
          default: "Executed deterministically via System-1 / AG-UI fast-path ({model})",
          model: lastRunMeta.s1Model || "ag-ui",
        }),
      };
    }
    if ((lastRunMeta.offloadCount ?? 0) > 0) {
      return {
        fast: true,
        text: t("ai.llm_offload_badge", {
          default: "LLM + S1 (×{count}) · {duration}",
          count: lastRunMeta.offloadCount ?? 0,
          duration: durationText,
        }),
        title: t("ai.llm_offload_badge_title", {
          default: "LLM turn assisted by {count} System-1 offloads (0 output tokens each)",
          count: lastRunMeta.offloadCount ?? 0,
        }),
      };
    }
    if (lastRunMeta.tier === "fast") {
      return {
        fast: true,
        text: t("ai.fast_llm_badge", {
          default: "⚡ Fast LLM · {duration}",
          duration: durationText,
        }),
        title: t("ai.fast_llm_badge_title", {
          default: "Routed by System-1 to the configured fast-tier LLM",
        }),
      };
    }
    return {
      fast: false,
      text: durationText,
      title: t("ai.llm_latency_title", { default: "Last LLM turn duration" }),
    };
  });

  function selectSlashCommand(cmd: SlashCommandSpec) {
    dismissedSlashQuery = null;
    const needsSpace = Boolean(cmd.requiresArg || cmd.command === "/mode");
    value = needsSpace ? `${cmd.command} ` : cmd.command;
    onSelectSlashCommand?.(cmd);
    tick().then(() => {
      inputEl?.focus();
      autoGrowTextarea();
    });
  }

  function selectMention(candidate: MentionCandidate) {
    if (mentionMatch) {
      const idx = value.lastIndexOf(mentionMatch.token);
      if (idx !== -1) {
        const before = value.slice(0, idx).replace(/\s+$/, "");
        value = before ? `${before} ` : "";
      }
    }
    dismissedMentionQuery = null;
    onAddMention?.(candidate.mention);
    tick().then(() => {
      inputEl?.focus();
      autoGrowTextarea();
    });
  }

  function handleCompositionStart() {
    isComposing = true;
  }

  function handleCompositionEnd() {
    setTimeout(() => { isComposing = false; }, 0);
  }

  function handleKeydown(e: KeyboardEvent) {
    if (isComposing || e.isComposing || e.keyCode === 229) return;

    if (showSlashPopover) {
      if (e.key === "ArrowDown") {
        e.preventDefault();
        activePopoverIdx = (activePopoverIdx + 1) % matchingSlashCommands.length;
        return;
      }
      if (e.key === "ArrowUp") {
        e.preventDefault();
        activePopoverIdx = (activePopoverIdx - 1 + matchingSlashCommands.length) % matchingSlashCommands.length;
        return;
      }
      if (e.key === "Tab" || e.key === "Enter") {
        e.preventDefault();
        selectSlashCommand(matchingSlashCommands[activePopoverIdx] ?? matchingSlashCommands[0]);
        return;
      }
      if (e.key === "Escape") {
        e.preventDefault();
        dismissedSlashQuery = value;
        return;
      }
    }

    if (showMentionPopover && mentionMatch) {
      if (e.key === "ArrowDown") {
        e.preventDefault();
        activePopoverIdx = (activePopoverIdx + 1) % matchingMentions.length;
        return;
      }
      if (e.key === "ArrowUp") {
        e.preventDefault();
        activePopoverIdx = (activePopoverIdx - 1 + matchingMentions.length) % matchingMentions.length;
        return;
      }
      if (e.key === "Tab" || e.key === "Enter") {
        e.preventDefault();
        selectMention(matchingMentions[activePopoverIdx] ?? matchingMentions[0]);
        return;
      }
      if (e.key === "Escape") {
        e.preventDefault();
        dismissedMentionQuery = mentionMatch.token;
        return;
      }
    }

    if (e.key !== "Enter" || e.shiftKey) return;
    e.preventDefault();
    onSend?.();
  }

  function handleInput() {
    if (dismissedSlashQuery !== null && dismissedSlashQuery !== value) {
      dismissedSlashQuery = null;
    }
    if (dismissedMentionQuery !== null && !value.endsWith(dismissedMentionQuery)) {
      dismissedMentionQuery = null;
    }
  }
</script>

<div class="ai-composer">
  {#if showSlashPopover}
    <div
      class="ai-autocomplete-popover"
      role="listbox"
      aria-label={t("ai.slash_palette_label", { default: "Slash commands" })}
    >
      {#each matchingSlashCommands as cmd, i (cmd.command)}
        <button
          type="button"
          class={["ai-autocomplete-item", { active: i === activePopoverIdx }]}
          role="option"
          aria-selected={i === activePopoverIdx}
          onclick={() => selectSlashCommand(cmd)}
        >
          <span class="ai-cmd-usage">{cmd.usage}</span>
          <span class="ai-cmd-desc">{t(cmd.descriptionKey, { default: cmd.description })}</span>
          {#if cmd.deterministic}
            <span class="ai-zero-token-badge">{t("ai.zero_token_badge", { default: "0-token" })}</span>
          {/if}
        </button>
      {/each}
    </div>
  {:else if showMentionPopover}
    <div
      class="ai-autocomplete-popover"
      role="listbox"
      aria-label={t("ai.mention_palette_label", { default: "Resource mentions" })}
    >
      {#each matchingMentions as item, i (`${item.mention.kind}:${item.mention.id}`)}
        <button
          type="button"
          class={["ai-autocomplete-item", { active: i === activePopoverIdx }]}
          role="option"
          aria-selected={i === activePopoverIdx}
          onclick={() => selectMention(item)}
        >
          <span class="ai-mention-kind kind-{item.mention.kind}">{item.mention.kind}</span>
          <span class="ai-mention-name">{item.mention.label}</span>
          {#if item.subtext}
            <span class="ai-mention-sub">{item.subtext}</span>
          {/if}
        </button>
      {/each}
    </div>
  {/if}

  <div class="ai-context-strip" aria-label={t("ai.context_strip_label", { default: "Active prompt context" })}>
    <div class="ai-context-pills">
      {#if liveContextEnabled && activeContextLabel}
        <span class="ai-context-pill active">
          <span class="ai-context-pill-dot" aria-hidden="true"></span>
          <span class="ai-context-pill-text">{activeContextLabel}</span>
          <button
            type="button"
            class="ai-pill-remove"
            onclick={() => onToggleLiveContext?.(false)}
            title={t("ai.context_disable_pill", { default: "Remove live context" })}
            aria-label={t("ai.context_disable_pill", { default: "Remove live context" })}
          >
            ×
          </button>
        </span>
      {:else}
        <button
          type="button"
          class="ai-context-pill inactive"
          onclick={() => onToggleLiveContext?.(true)}
          title={t("ai.context_enable_pill", { default: "Include live screen context" })}
        >
          + {t("ai.context_chip_short", { default: "Context" })}
        </button>
      {/if}

      {#each pinnedMentions as mention (`${mention.kind}:${mention.id}`)}
        <span class="ai-mention-chip kind-{mention.kind}">
          <span>@{mention.kind}:{mention.label}</span>
          <button
            type="button"
            class="ai-pill-remove"
            onclick={() => onRemoveMention?.(mention.kind, mention.id)}
            aria-label={t("ai.remove_mention", {
              default: "Remove mention {label}",
              label: `${mention.kind}:${mention.label}`,
            })}
          >
            ×
          </button>
        </span>
      {/each}
    </div>

    {#if runSpeedBadge}
      <span
        class={["ai-speed-badge", { fast: runSpeedBadge.fast }]}
        title={runSpeedBadge.title}
      >
        {runSpeedBadge.text}
      </span>
    {/if}
  </div>

  {#if queuedMessage}
    <div class="ai-queued-chip">
      <span class="ai-queued-chip-label">{t("ai.queued", { default: "Will send when done" })}</span>
      <span class="ai-queued-chip-text">{queuedMessage}</span>
      <button
        type="button"
        onclick={() => onCancelQueued?.()}
        title={t("ai.cancel_queued", { default: "Cancel queued message" })}
        aria-label={t("ai.cancel_queued", { default: "Cancel queued message" })}
      >
        <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <line x1="18" y1="6" x2="6" y2="18"></line>
          <line x1="6" y1="6" x2="18" y2="18"></line>
        </svg>
      </button>
    </div>
  {/if}

  <div class="ai-input-pill">
    <textarea
      bind:this={inputEl}
      bind:value
      bind:clientWidth={inputWidth}
      placeholder={t("ai.input_placeholder", { default: "Type a message…" })}
      title={t("ai.composer_hint", { default: "Enter to send · / commands · @ mention · Shift+Enter newline" })}
      oninput={handleInput}
      onkeydown={handleKeydown}
      oncompositionstart={handleCompositionStart}
      oncompositionend={handleCompositionEnd}
    ></textarea>

    {#if isProcessing}
      <button
        type="button"
        class="ai-send-btn ai-stop-btn"
        aria-label={t("ai.stop", { default: "Stop generating" })}
        title={t("ai.stop", { default: "Stop generating" })}
        onclick={() => onStop?.()}
      >
        <svg width="14" height="14" viewBox="0 0 24 24" fill="currentColor" stroke="none" aria-hidden="true">
          <rect x="6" y="6" width="12" height="12" rx="2"></rect>
        </svg>
      </button>
    {:else}
      <button
        type="button"
        class="ai-send-btn"
        aria-label={t("ai.send", { default: "Send message" })}
        disabled={!value.trim()}
        onclick={() => onSend?.()}
      >
        <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <line x1="22" y1="2" x2="11" y2="13"></line>
          <polygon points="22 2 15 22 11 13 2 9 22 2"></polygon>
        </svg>
      </button>
    {/if}
  </div>
</div>

<style>
  .ai-composer {
    position: relative;
    padding: 8px 12px 12px;
    border-top: 1px solid var(--border-primary);
    background: var(--bg-sidebar);
    display: flex;
    flex-direction: column;
    gap: 6px;
    flex-shrink: 0;
  }

  .ai-autocomplete-popover {
    position: absolute;
    left: 12px;
    right: 12px;
    bottom: calc(100% + 4px);
    background: var(--bg-card);
    border: 1px solid var(--border-primary);
    border-radius: var(--radius-md);
    box-shadow: var(--shadow-lg);
    padding: 4px;
    display: flex;
    flex-direction: column;
    gap: 2px;
    max-height: 220px;
    overflow-y: auto;
    z-index: 65;
  }

  .ai-autocomplete-item {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 6px 8px;
    border: none;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--text-primary);
    font-size: var(--text-xs);
    text-align: left;
    cursor: pointer;
    min-width: 0;
  }

  .ai-autocomplete-item:hover,
  .ai-autocomplete-item.active {
    background: var(--surface-selected);
  }

  .ai-cmd-usage {
    font-family: var(--font-mono);
    font-weight: 600;
    color: var(--accent-blue);
    white-space: nowrap;
    flex-shrink: 0;
  }

  .ai-cmd-desc {
    flex: 1;
    min-width: 0;
    color: var(--text-secondary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .ai-zero-token-badge {
    font-size: 10px;
    font-weight: 600;
    color: var(--accent-green);
    background: color-mix(in srgb, var(--accent-green) 14%, transparent);
    border: 1px solid color-mix(in srgb, var(--accent-green) 32%, transparent);
    border-radius: var(--radius-full);
    padding: 1px 6px;
    flex-shrink: 0;
  }

  .ai-mention-kind {
    font-size: 10px;
    font-weight: 600;
    text-transform: uppercase;
    padding: 1px 5px;
    border-radius: var(--radius-sm);
    flex-shrink: 0;
    background: color-mix(in srgb, var(--accent-cyan) 14%, transparent);
    color: var(--accent-cyan);
  }

  .ai-mention-kind.kind-instance {
    background: color-mix(in srgb, var(--accent-purple) 14%, transparent);
    color: var(--accent-purple);
  }

  .ai-mention-name {
    font-family: var(--font-mono);
    font-weight: 500;
    color: var(--text-primary);
    flex-shrink: 0;
  }

  .ai-mention-sub {
    flex: 1;
    min-width: 0;
    color: var(--text-muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-size: 11px;
  }

  .ai-context-strip {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 6px;
    min-width: 0;
  }

  .ai-context-pills {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 5px;
    min-width: 0;
    flex: 1;
  }

  .ai-context-pill,
  .ai-mention-chip {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    font-size: 11px;
    padding: 2px 7px;
    border-radius: var(--radius-full);
    max-width: 100%;
    min-width: 0;
  }

  .ai-context-pill.active {
    background: var(--surface-selected);
    border: 1px solid var(--border-selected);
    color: var(--accent-blue);
  }

  .ai-context-pill.inactive {
    background: transparent;
    border: 1px dashed var(--border-primary);
    color: var(--text-muted);
    cursor: pointer;
  }

  .ai-context-pill.inactive:hover {
    color: var(--text-primary);
    border-color: var(--border-accent);
  }

  .ai-context-pill-dot {
    width: 5px;
    height: 5px;
    border-radius: var(--radius-full);
    background: var(--status-running);
    flex-shrink: 0;
  }

  .ai-context-pill-text {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .ai-mention-chip {
    background: color-mix(in srgb, var(--accent-cyan) 12%, transparent);
    border: 1px solid color-mix(in srgb, var(--accent-cyan) 32%, transparent);
    color: var(--accent-cyan);
    font-family: var(--font-mono);
  }

  .ai-mention-chip.kind-instance {
    background: color-mix(in srgb, var(--accent-purple) 12%, transparent);
    border-color: color-mix(in srgb, var(--accent-purple) 32%, transparent);
    color: var(--accent-purple);
  }

  .ai-pill-remove {
    background: transparent;
    border: none;
    color: inherit;
    opacity: 0.7;
    cursor: pointer;
    padding: 0 1px;
    font-size: 13px;
    line-height: 1;
    flex-shrink: 0;
  }

  .ai-pill-remove:hover {
    opacity: 1;
  }

  .ai-speed-badge {
    font-size: 10px;
    font-family: var(--font-mono);
    color: var(--text-muted);
    white-space: nowrap;
    flex-shrink: 0;
    padding: 2px 6px;
    border-radius: var(--radius-full);
    background: var(--bg-card);
    border: 1px solid var(--border-subtle);
  }

  .ai-speed-badge.fast {
    color: var(--accent-green);
    background: color-mix(in srgb, var(--accent-green) 10%, transparent);
    border-color: color-mix(in srgb, var(--accent-green) 30%, transparent);
  }

  .ai-queued-chip {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 5px 6px 5px 10px;
    border: 1px dashed var(--border-primary);
    border-radius: var(--radius-md);
    background: var(--bg-card);
    font-size: var(--text-xs);
  }

  .ai-queued-chip-label {
    color: var(--accent-blue);
    white-space: nowrap;
  }

  .ai-queued-chip-text {
    flex: 1;
    min-width: 0;
    color: var(--text-secondary);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .ai-queued-chip button {
    flex-shrink: 0;
    width: 20px;
    height: 20px;
    display: flex;
    align-items: center;
    justify-content: center;
    background: transparent;
    border: none;
    border-radius: var(--radius-sm);
    color: var(--text-muted);
    cursor: pointer;
  }

  .ai-queued-chip button:hover {
    background: var(--bg-app);
    color: var(--text-primary);
  }

  .ai-input-pill {
    display: flex;
    align-items: flex-end;
    gap: 8px;
    background: var(--bg-input);
    border: 1px solid var(--border-primary);
    border-radius: var(--radius-xl);
    padding: 6px 6px 6px 14px;
    transition: border-color var(--transition-fast), box-shadow var(--transition-fast), background var(--transition-fast);
  }

  .ai-input-pill:hover {
    border-color: var(--border-accent);
  }

  .ai-input-pill:focus-within {
    border-color: var(--accent-blue);
    box-shadow: 0 0 0 2px var(--accent-blue-glow);
    background: var(--bg-card);
  }

  .ai-input-pill textarea {
    flex: 1;
    background: transparent;
    border: none;
    outline: none;
    padding: 8px 0;
    color: var(--text-primary);
    font-size: var(--text-sm);
    resize: none;
    overflow-y: auto;
    height: 36px;
    min-height: 36px;
    max-height: 140px;
    font-family: inherit;
    line-height: 1.5;
    caret-color: var(--accent-blue);
  }

  .ai-input-pill textarea::placeholder {
    color: var(--text-muted);
    opacity: 1;
  }

  .ai-send-btn {
    width: 36px;
    height: 36px;
    border-radius: var(--radius-full);
    background: var(--accent-blue);
    color: var(--bg-app);
    border: none;
    display: flex;
    align-items: center;
    justify-content: center;
    cursor: pointer;
    transition: background var(--transition-fast), transform var(--transition-fast), box-shadow var(--transition-fast), filter var(--transition-fast);
    flex-shrink: 0;
    box-shadow: var(--shadow-sm);
  }

  .ai-send-btn:hover:not(:disabled) {
    filter: brightness(1.1);
    transform: scale(1.05);
    box-shadow: var(--shadow-glow-blue);
  }

  .ai-send-btn:active:not(:disabled) {
    transform: scale(0.92);
  }

  .ai-stop-btn {
    background: var(--accent-red);
    color: var(--bg-app);
  }

  .ai-stop-btn:hover:not(:disabled) {
    filter: brightness(1.1);
    box-shadow: 0 0 12px var(--accent-red-glow);
  }

  .ai-send-btn:disabled {
    background: var(--bg-card);
    border: 1px solid var(--border-subtle);
    color: var(--text-muted);
    cursor: not-allowed;
    transform: none;
  }
</style>
