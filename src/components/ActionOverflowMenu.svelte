<script lang="ts">
  import { onDestroy } from "svelte";
  import Icon from "./Icon.svelte";
  import { t } from "../lib/i18n.svelte";

  export interface OverflowActionItem {
    id: string;
    label: string;
    icon?: string;
    disabled?: boolean;
    danger?: boolean;
    active?: boolean;
    onSelect: () => void;
  }

  interface Props {
    items: OverflowActionItem[];
    label?: string;
    compact?: boolean;
    align?: "end" | "start";
    class?: string;
  }

  let {
    items,
    label = t("common.more_actions", { default: "More actions" }),
    compact = false,
    align = "end",
    class: className = "",
  }: Props = $props();

  const panelId = `overflow-panel-${Math.random().toString(36).slice(2, 10)}`;
  let triggerEl = $state<HTMLButtonElement | null>(null);
  let panelEl = $state<HTMLDivElement | null>(null);
  let open = $state(false);
  let supportsPopover = $state(
    typeof HTMLElement !== "undefined" && "popover" in HTMLElement.prototype,
  );

  function positionFallback() {
    if (!triggerEl || !panelEl) return;
    if (
      typeof CSS !== "undefined" &&
      typeof CSS.supports === "function" &&
      CSS.supports("position-area", "block-end")
    ) {
      panelEl.style.top = "";
      panelEl.style.left = "";
      return;
    }
    const triggerRect = triggerEl.getBoundingClientRect();
    const panelRect = panelEl.getBoundingClientRect();
    const below = triggerRect.bottom + 6 + panelRect.height <= window.innerHeight;
    const top = below
      ? triggerRect.bottom + 6
      : Math.max(8, triggerRect.top - panelRect.height - 6);
    const desiredLeft =
      align === "start" ? triggerRect.left : triggerRect.right - panelRect.width;
    const left = Math.max(
      8,
      Math.min(desiredLeft, window.innerWidth - panelRect.width - 8),
    );
    panelEl.style.top = `${Math.round(top)}px`;
    panelEl.style.left = `${Math.round(left)}px`;
  }

  function handleToggle(event: Event) {
    const newState = (event as Event & { newState?: string }).newState;
    open = newState === "open";
    if (open) {
      queueMicrotask(positionFallback);
    }
  }

  function closePanel() {
    if (!panelEl) {
      open = false;
      return;
    }
    if (typeof panelEl.hidePopover === "function") {
      try {
        panelEl.hidePopover();
      } catch {
        open = false;
      }
    } else {
      open = false;
    }
  }

  function handleTriggerClick(event: MouseEvent) {
    event.stopPropagation();
    if (panelEl && typeof panelEl.togglePopover === "function") {
      supportsPopover = true;
      return;
    }
    // Fallback for engines without native Popover API
    supportsPopover = false;
    open = !open;
    if (open) {
      queueMicrotask(positionFallback);
    }
  }

  function handleSelect(item: OverflowActionItem) {
    if (item.disabled) return;
    closePanel();
    item.onSelect();
  }

  function handleOutsideClick(event: MouseEvent) {
    if (supportsPopover || !open) return;
    const target = event.target as Node | null;
    if (!target) return;
    if (!panelEl?.contains(target) && !triggerEl?.contains(target)) {
      open = false;
    }
  }

  function handleKeydown(event: KeyboardEvent) {
    if (event.key === "Escape" && open) {
      closePanel();
      triggerEl?.focus();
    }
  }

  onDestroy(() => {
    closePanel();
  });
</script>

<svelte:window onclick={handleOutsideClick} onkeydown={handleKeydown} />

<div class="action-overflow-wrap {className}">
  <button
    bind:this={triggerEl}
    type="button"
    class="btn btn-ghost action-overflow-trigger"
    class:btn-icon={compact}
    aria-label={label}
    aria-expanded={open}
    aria-controls={panelId}
    popovertarget={panelId}
    title={label}
    onclick={handleTriggerClick}
  >
    <Icon name="More" size={16} />
    {#if !compact}
      <span class="action-overflow-label">{label}</span>
    {/if}
  </button>

  <div
    bind:this={panelEl}
    id={panelId}
    popover={supportsPopover ? "auto" : undefined}
    class="action-overflow-panel"
    class:align-start={align === "start"}
    class:fallback-open={!supportsPopover && open}
    hidden={!supportsPopover && !open ? true : undefined}
    role="group"
    aria-label={label}
    ontoggle={handleToggle}
    onclick={(e) => e.stopPropagation()}
  >
    {#each items as item (item.id)}
      <button
        type="button"
        class="action-overflow-item"
        class:is-danger={item.danger}
        class:is-active={item.active}
        disabled={item.disabled}
        onclick={() => handleSelect(item)}
      >
        {#if item.icon}
          <span class="action-overflow-icon" aria-hidden="true">
            <Icon name={item.icon} size={14} />
          </span>
        {/if}
        <span class="action-overflow-text">{item.label}</span>
      </button>
    {/each}
  </div>
</div>

<style>
  .action-overflow-wrap {
    position: relative;
    display: inline-flex;
    align-items: center;
    flex-shrink: 0;
  }

  .action-overflow-trigger {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 5px;
    min-inline-size: var(--target-size, 28px);
    min-block-size: var(--target-size, 28px);
    white-space: nowrap;
  }

  .action-overflow-trigger:focus-visible {
    outline: 2px solid var(--accent-blue);
    outline-offset: 2px;
  }

  .action-overflow-label {
    font-size: var(--text-xs);
  }

  .action-overflow-panel {
    min-inline-size: 180px;
    max-inline-size: min(280px, calc(100vw - 16px));
    padding: 4px;
    border: 1px solid var(--border-primary);
    border-radius: var(--radius-lg);
    background: var(--bg-card);
    color: var(--text-primary);
    box-shadow: var(--shadow-lg);
  }

  .action-overflow-panel:is(:popover-open, .\:popover-open),
  .action-overflow-panel.fallback-open {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  @supports not selector(:popover-open) {
    .action-overflow-panel:not(.\:popover-open):not(.fallback-open) {
      display: none;
    }
  }

  @supports (position-area: block-end) {
    .action-overflow-panel {
      inset: auto;
      margin: 0;
      margin-block-start: 6px;
      position-area: block-end span-inline-start;
      position-try-fallbacks: flip-block, flip-inline, flip-block flip-inline;
    }

    .action-overflow-panel.align-start {
      position-area: block-end span-inline-end;
    }
  }

  @supports not (position-area: block-end) {
    .action-overflow-panel {
      position: fixed;
      inset: auto;
      margin: 0;
      z-index: 240;
    }
  }

  .action-overflow-item {
    display: flex;
    align-items: center;
    gap: 8px;
    width: 100%;
    min-block-size: var(--target-size, 28px);
    padding: 7px 10px;
    border: none;
    border-radius: var(--radius-md);
    background: transparent;
    color: var(--text-primary);
    font-family: var(--font-sans);
    font-size: var(--text-sm);
    text-align: left;
    cursor: pointer;
    transition: background var(--transition-fast);
  }

  .action-overflow-item:hover:not(:disabled),
  .action-overflow-item:focus-visible:not(:disabled) {
    background: var(--bg-card-hover);
    outline: none;
  }

  .action-overflow-item.is-active {
    background: var(--surface-selected);
    color: var(--accent-blue);
  }

  .action-overflow-item.is-danger {
    color: var(--accent-red);
  }

  .action-overflow-item.is-danger:hover:not(:disabled) {
    background: rgba(248, 81, 73, 0.12);
  }

  .action-overflow-item:disabled {
    opacity: 0.45;
    cursor: not-allowed;
  }

  .action-overflow-icon {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 15px;
    height: 15px;
    flex-shrink: 0;
    opacity: 0.8;
  }

  .action-overflow-icon :global(svg) {
    width: 14px;
    height: 14px;
  }

  .action-overflow-text {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
</style>
