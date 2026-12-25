<script lang="ts">
  import { t } from "../../lib/i18n.svelte";
  import Icon from "../Icon.svelte";

  export interface SettingsSearchEntry {
    id: string;
    title: string;
    categoryLabel?: string;
    keywords: string[];
  }

  interface Props {
    sections: SettingsSearchEntry[];
    onSelect: (id: string) => void;
  }

  let { sections, onSelect }: Props = $props();

  let query = $state("");
  let inputEl: HTMLInputElement | null = $state(null);

  const normalizedQuery = $derived(query.trim().toLowerCase());

  const matches = $derived.by(() => {
    if (!normalizedQuery) return [];
    return sections.filter((sec) => {
      const haystack = `${sec.id} ${sec.title} ${sec.keywords.join(" ")}`.toLowerCase();
      return haystack.includes(normalizedQuery);
    });
  });

  function handleWindowKeydown(e: KeyboardEvent) {
    if (e.key === "/") {
      const target = e.target as HTMLElement | null;
      const tag = target?.tagName?.toLowerCase();
      if (tag === "input" || tag === "textarea" || tag === "select" || target?.isContentEditable) {
        return;
      }
      e.preventDefault();
      inputEl?.focus();
    } else if (e.key === "Escape" && document.activeElement === inputEl && query) {
      query = "";
    }
  }

  function handlePick(id: string) {
    onSelect(id);
    query = "";
  }

  function handleInputKeydown(e: KeyboardEvent) {
    if (e.key === "Enter" && matches.length > 0) {
      e.preventDefault();
      handlePick(matches[0].id);
    }
  }
</script>

<svelte:window onkeydown={handleWindowKeydown} />

<div class="settings-search-card">
  <div class="settings-search-row">
    <Icon name="Search" size={15} color="var(--text-muted)" />
    <input
      bind:this={inputEl}
      type="search"
      class="settings-search-input"
      aria-label={t("settings.search_label", { default: "Search settings" })}
      placeholder={t("settings.search_placeholder", {
        default: "Search settings (e.g. proxy, keychain, cli, gap, tls)… Press /",
      })}
      bind:value={query}
      onkeydown={handleInputKeydown}
    />
    {#if query}
      <button
        type="button"
        class="btn btn-ghost settings-search-clear"
        aria-label={t("settings.search_clear", { default: "Clear search" })}
        onclick={() => (query = "")}
      >
        <Icon name="Close" size={14} />
      </button>
    {/if}
  </div>

  {#if normalizedQuery}
    {#if matches.length === 0}
      <div class="settings-search-empty">
        {t("settings.search_empty", { default: "No matching settings sections." })}
      </div>
    {:else}
      <div class="settings-search-results" role="listbox">
        {#each matches as m (m.id)}
          <button
            type="button"
            class="settings-search-hit"
            role="option"
            aria-selected="false"
            onclick={() => handlePick(m.id)}
          >
            <span class="settings-search-hit-meta">
              <span class="settings-search-hit-title">{m.title}</span>
              {#if m.categoryLabel}
                <span class="settings-search-hit-cat">{m.categoryLabel}</span>
              {/if}
            </span>
            <span class="settings-search-hit-hint">
              {t("settings.search_jump", { default: "Jump to section" })}
            </span>
          </button>
        {/each}
      </div>
    {/if}
  {/if}
</div>

<style>
  .settings-search-card {
    margin-bottom: 16px;
    padding: 10px 12px;
    border-radius: var(--radius-md);
    background: var(--bg-card);
    border: 1px solid var(--border-primary);
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .settings-search-row {
    display: flex;
    align-items: center;
    gap: 8px;
  }

  .settings-search-input {
    flex: 1;
    border: none;
    background: transparent;
    color: var(--text-primary);
    font-size: var(--text-sm);
    font-family: var(--font-sans);
    outline: none;
  }

  .settings-search-clear {
    padding: 4px 6px;
  }

  .settings-search-results {
    display: flex;
    flex-direction: column;
    gap: 4px;
    border-top: 1px solid var(--border-subtle);
    padding-top: 8px;
  }

  .settings-search-hit {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    padding: 6px 10px;
    border-radius: var(--radius-sm);
    border: 1px solid transparent;
    background: var(--bg-primary);
    color: var(--text-primary);
    font-family: var(--font-sans);
    cursor: pointer;
    text-align: left;
  }

  .settings-search-hit:hover {
    border-color: var(--accent-blue);
    background: var(--bg-card-hover);
  }

  .settings-search-hit-meta {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
    flex-wrap: wrap;
  }

  .settings-search-hit-title {
    font-size: var(--text-xs);
    font-weight: 600;
  }

  .settings-search-hit-cat {
    font-size: 10px;
    padding: 1px 6px;
    border-radius: 999px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-secondary);
    color: var(--text-secondary);
    white-space: nowrap;
  }

  .settings-search-hit-hint,
  .settings-search-empty {
    font-size: var(--text-xs);
    color: var(--text-muted);
  }
</style>
