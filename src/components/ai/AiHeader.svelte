<script lang="ts">
  import { t } from "../../lib/i18n.svelte";
  import { aiApi } from "../../lib/api";
  import type { AgUiMode } from "../../lib/api/aiAgui";
  import {
    AI_PROVIDERS,
    findProvider,
    getActiveProvider,
    getProviderField,
    activateProvider,
    setProviderField,
  } from "../../lib/aiProviderConfig";

  interface Props {
    isProcessing?: boolean;
    statusText?: string;
    agentMode?: AgUiMode;
    activeProviderId?: string;
    activeModel?: string;
    messageCount?: number;
    showHistory?: boolean;
    onModeChange?: (mode: AgUiMode) => void;
    onSelectModel?: (provider: string, model: string) => void;
    onNewChat?: () => void;
    onToggleHistory?: () => void;
    onClear?: () => void;
    onOpenSettings?: () => void;
    onHide?: () => void;
  }

  let {
    isProcessing = false,
    statusText = "",
    agentMode = "ask",
    activeProviderId = "",
    activeModel = "",
    messageCount = 0,
    showHistory = false,
    onModeChange,
    onSelectModel,
    onToggleHistory,
    onNewChat,
    onClear,
    onOpenSettings,
    onHide,
  }: Props = $props();

  const POPULAR_PRESETS: Record<string, string[]> = {
    "ollama-local": ["qwen2.5-coder:7b", "llama3.2", "deepseek-r1:8b"],
    anthropic: ["claude-3-5-sonnet-latest", "claude-3-7-sonnet-latest", "claude-3-5-haiku-latest"],
    openai: ["gpt-4o", "gpt-4o-mini", "o3-mini"],
    gemini: ["gemini-2.0-flash", "gemini-2.5-flash-preview", "gemini-1.5-pro"],
    "openai-compatible": ["openai/gpt-4o", "anthropic/claude-3-5-sonnet", "deepseek/deepseek-r1"],
    "ollama-cloud": ["gpt-oss:120b", "llama3.3:70b"],
  };

  let modelPopoverOpen = $state(false);
  let selectedProvider = $state(getActiveProvider());
  let modelInput = $state(getProviderField(getActiveProvider(), "model"));
  let availableModels = $state<string[]>([]);
  let isFetchingModels = $state(false);
  let fetchError = $state<string | null>(null);

  let popoverEl = $state<HTMLDivElement>();
  let pillBtnEl = $state<HTMLButtonElement>();

  const effectiveProvider = $derived(activeProviderId || selectedProvider || getActiveProvider());
  const providerSpec = $derived(findProvider(effectiveProvider));
  const selectedProviderSpec = $derived(findProvider(selectedProvider));
  const effectiveModel = $derived(activeModel || getProviderField(effectiveProvider, "model") || "default");

  const isConfigured = $derived.by(() => {
    if (!providerSpec) return false;
    const rawModel = (activeModel || getProviderField(effectiveProvider, "model")).trim();
    if (!rawModel) return false;
    const endpoint = getProviderField(effectiveProvider, "endpoint").trim();
    if (providerSpec.needsEndpoint && !endpoint) return false;
    const keyRequired = providerSpec.needsKey && !(providerSpec.needsEndpoint && Boolean(endpoint));
    if (keyRequired) {
      return Boolean(getProviderField(effectiveProvider, "api_key").trim());
    }
    return true;
  });

  const currentPresets = $derived(POPULAR_PRESETS[selectedProvider] || []);

  $effect(() => {
    if (!modelPopoverOpen) return;
    function handleOutsideClick(e: MouseEvent) {
      const target = e.target as Node;
      if (
        popoverEl &&
        !popoverEl.contains(target) &&
        pillBtnEl &&
        !pillBtnEl.contains(target)
      ) {
        modelPopoverOpen = false;
      }
    }
    function handleKeyDown(e: KeyboardEvent) {
      if (e.key === "Escape") {
        modelPopoverOpen = false;
        pillBtnEl?.focus();
      }
    }
    window.addEventListener("mousedown", handleOutsideClick);
    window.addEventListener("keydown", handleKeyDown);
    return () => {
      window.removeEventListener("mousedown", handleOutsideClick);
      window.removeEventListener("keydown", handleKeyDown);
    };
  });

  function toggleModelPopover() {
    modelPopoverOpen = !modelPopoverOpen;
    if (modelPopoverOpen) {
      selectedProvider = effectiveProvider;
      modelInput = effectiveModel;
      fetchError = null;
    }
  }

  function handleSelectProviderTab(provId: string) {
    selectedProvider = provId;
    modelInput = getProviderField(provId, "model") || POPULAR_PRESETS[provId]?.[0] || "";
    availableModels = [];
    fetchError = null;
  }

  function applyModelChoice(targetProvider: string, targetModel: string) {
    const trimmed = targetModel.trim();
    if (!trimmed) return;
    if (targetProvider !== getActiveProvider()) {
      activateProvider(targetProvider);
    }
    setProviderField(targetProvider, "model", trimmed);
    onSelectModel?.(targetProvider, trimmed);
    modelPopoverOpen = false;
  }

  async function handleFetchModels() {
    if (isFetchingModels) return;
    isFetchingModels = true;
    fetchError = null;
    try {
      const apiKey = getProviderField(selectedProvider, "api_key");
      const endpoint = getProviderField(selectedProvider, "endpoint");
      const raw = await aiApi.listModels(selectedProvider, apiKey, endpoint);
      const parsed: string[] = JSON.parse(typeof raw === "string" ? raw : "[]");
      availableModels = [...new Set(parsed)];
      if (availableModels.length === 0) {
        fetchError = selectedProviderSpec?.needsKey && !apiKey
          ? t("ai.quickbar_key_missing", { default: "API key not configured" })
          : t("ai.quickbar_no_models", { default: "No models returned" });
      }
    } catch (e: unknown) {
      availableModels = [];
      fetchError = e instanceof Error ? e.message : String(e);
    } finally {
      isFetchingModels = false;
    }
  }
</script>

<header class="ai-header">
  <div class="ai-header-left">
    <span class="ai-brand" title={statusText || t("ai.role_assistant", { default: "Colima AI" })}>
      <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
        <polygon points="13 2 3 14 12 14 11 22 21 10 12 10 13 2"></polygon>
      </svg>
      <span class="ai-brand-text">{t("ai.role_assistant", { default: "Colima AI" })}</span>
      {#if isProcessing}
        <span
          class="ai-status-pulse"
          aria-label={statusText || t("ai.processing", { default: "Processing..." })}
          title={statusText || t("ai.processing", { default: "Processing..." })}
        ></span>
      {/if}
    </span>

    <div
      class="ai-mode-toggle"
      role="group"
      aria-label={t("ai.mode_toggle_label", { default: "AI execution mode" })}
    >
      <button
        type="button"
        class="ai-mode-btn"
        class:active={agentMode === "ask"}
        aria-pressed={agentMode === "ask"}
        title={t("ai.mode_ask_tooltip", { default: "Ask: read-only safe inspection and answers" })}
        onclick={() => onModeChange?.("ask")}
      >
        {t("ai.mode_ask", { default: "Ask" })}
      </button>
      <button
        type="button"
        class="ai-mode-btn act"
        class:active={agentMode === "act"}
        aria-pressed={agentMode === "act"}
        title={t("ai.mode_act_tooltip", { default: "Act: can propose and run changes with confirmation" })}
        onclick={() => onModeChange?.("act")}
      >
        {t("ai.mode_act", { default: "Act" })}
      </button>
    </div>
  </div>

  <div class="ai-header-right">
    <button
      bind:this={pillBtnEl}
      type="button"
      class="ai-model-pill"
      class:open={modelPopoverOpen}
      onclick={toggleModelPopover}
      aria-expanded={modelPopoverOpen}
      aria-haspopup="dialog"
      title={t("ai.quickbar_provider_model", {
        default: "Provider & Model: {provider} / {model}",
        provider: providerSpec?.label || effectiveProvider,
        model: effectiveModel,
      })}
    >
      <span
        class="ai-model-dot"
        class:connected={isConfigured}
        class:warning={!isConfigured}
        aria-hidden="true"
      ></span>
      <span class="ai-model-name">{effectiveModel}</span>
      <svg
        class="ai-chevron"
        class:rotated={modelPopoverOpen}
        width="10"
        height="10"
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        stroke-width="2.5"
        aria-hidden="true"
      >
        <polyline points="6 9 12 15 18 9"></polyline>
      </svg>
    </button>

    <div class="ai-header-actions">
      <button
        type="button"
        class="ai-icon-btn"
        onclick={() => onNewChat?.()}
        title={t("ai.new_chat", { default: "New chat" })}
        aria-label={t("ai.new_chat", { default: "New chat" })}
      >
        <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <line x1="12" y1="5" x2="12" y2="19"></line>
          <line x1="5" y1="12" x2="19" y2="12"></line>
        </svg>
      </button>
      <button
        type="button"
        class="ai-icon-btn"
        class:active={showHistory}
        onclick={() => onToggleHistory?.()}
        title={t("ai.chat_history", { default: "Chat history" })}
        aria-label={t("ai.chat_history", { default: "Chat history" })}
        aria-pressed={showHistory}
      >
        <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <circle cx="12" cy="12" r="10"></circle>
          <polyline points="12 6 12 12 16 14"></polyline>
        </svg>
      </button>
      <button
        type="button"
        class="ai-icon-btn"
        onclick={() => onClear?.()}
        disabled={messageCount === 0}
        title={t("ai.clear_chat", { default: "Clear this chat" })}
        aria-label={t("ai.clear_chat", { default: "Clear this chat" })}
      >
        <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <polyline points="3 6 5 6 21 6"></polyline>
          <path d="M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6m3 0V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2"></path>
        </svg>
      </button>
      <button
        type="button"
        class="ai-icon-btn"
        onclick={() => onHide?.()}
        title={t("ai.hide_panel", { default: "Hide chat (keeps running)" })}
        aria-label={t("ai.hide_panel", { default: "Hide chat (keeps running)" })}
      >
        <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <polyline points="13 17 18 12 13 7"></polyline>
          <polyline points="6 17 11 12 6 7"></polyline>
        </svg>
      </button>
    </div>
  </div>

  {#if modelPopoverOpen}
    <div
      bind:this={popoverEl}
      class="ai-model-popover"
      role="dialog"
      aria-label={t("ai.quickbar_select_model", { default: "Select Model" })}
    >
      <div class="ai-popover-top">
        <span class="ai-popover-heading">{t("ai.quickbar_select_provider", { default: "Select AI Provider" })}</span>
        <button
          type="button"
          class="ai-popover-settings"
          onclick={() => { modelPopoverOpen = false; onOpenSettings?.(); }}
        >
          {t("ai.open_settings", { default: "Open Settings" })}
        </button>
      </div>

      <div class="ai-provider-tabs">
        {#each AI_PROVIDERS as prov (prov.id)}
          <button
            type="button"
            class="ai-provider-tab"
            class:active={selectedProvider === prov.id}
            onclick={() => handleSelectProviderTab(prov.id)}
          >
            {prov.label.split(" ")[0]}
          </button>
        {/each}
      </div>

      {#if selectedProviderSpec?.needsKey && !getProviderField(selectedProvider, "api_key")}
        <div class="ai-popover-warning">
          <span>{t("ai.quickbar_key_missing", { default: "API key not configured" })}</span>
          <button
            type="button"
            class="ai-popover-link"
            onclick={() => { modelPopoverOpen = false; onOpenSettings?.(); }}
          >
            {t("ai.quickbar_configure_key", { default: "Configure in Settings" })}
          </button>
        </div>
      {/if}

      <div class="ai-model-input-row">
        <input
          type="text"
          class="ai-model-input"
          bind:value={modelInput}
          placeholder={t("ai.quickbar_model_placeholder", { default: "Enter model name (e.g. llama3.2)..." })}
          onkeydown={(e) => {
            if (e.key === "Enter") {
              e.preventDefault();
              if (e.isComposing || e.keyCode === 229) return;
              applyModelChoice(selectedProvider, modelInput);
            }
          }}
        />
        <button
          type="button"
          class="ai-fetch-btn"
          disabled={isFetchingModels}
          onclick={handleFetchModels}
          title={t("ai.quickbar_fetch_models", { default: "Fetch Models" })}
          aria-label={t("ai.quickbar_fetch_models", { default: "Fetch Models" })}
        >
          {#if isFetchingModels}
            <span class="ai-spinner" aria-hidden="true"></span>
          {:else}
            <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true">
              <polyline points="23 4 23 10 17 10"></polyline>
              <polyline points="1 20 1 14 7 14"></polyline>
              <path d="M3.51 9a9 9 0 0 1 14.85-3.36L23 10M1 14l4.64 4.36A9 9 0 0 0 20.49 15"></path>
            </svg>
          {/if}
        </button>
      </div>

      {#if fetchError}
        <div class="ai-fetch-error">{fetchError}</div>
      {/if}

      {#if currentPresets.length > 0}
        <div class="ai-presets-grid">
          {#each currentPresets as preset (preset)}
            <button
              type="button"
              class="ai-preset-chip"
              class:active={effectiveModel === preset && effectiveProvider === selectedProvider}
              onclick={() => applyModelChoice(selectedProvider, preset)}
            >
              {preset}
            </button>
          {/each}
        </div>
      {/if}

      {#if availableModels.length > 0}
        <div class="ai-fetched-list">
          {#each availableModels as modelName (modelName)}
            <button
              type="button"
              class="ai-model-option"
              class:active={effectiveModel === modelName && effectiveProvider === selectedProvider}
              onclick={() => applyModelChoice(selectedProvider, modelName)}
            >
              <span>{modelName}</span>
            </button>
          {/each}
        </div>
      {/if}

      <div class="ai-popover-footer">
        <button
          type="button"
          class="ai-apply-btn"
          disabled={!modelInput.trim()}
          onclick={() => applyModelChoice(selectedProvider, modelInput)}
        >
          {t("ai.apply", { default: "Apply" })}
        </button>
      </div>
    </div>
  {/if}
</header>

<style>
  .ai-header {
    height: var(--header-height);
    padding: var(--header-pad-top) 10px var(--header-pad-bottom);
    flex-shrink: 0;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 6px;
    border-bottom: 1px solid var(--border-primary);
    background: var(--bg-sidebar);
    position: relative;
    z-index: 30;
    container-type: inline-size;
    min-width: 0;
  }

  .ai-header-left {
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
    flex: 0 1 auto;
  }

  .ai-brand {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    font-size: var(--text-sm);
    font-weight: 600;
    color: var(--text-primary);
    white-space: nowrap;
    flex-shrink: 0;
  }

  .ai-brand svg {
    color: var(--accent-blue);
    flex-shrink: 0;
  }

  .ai-status-pulse {
    width: 6px;
    height: 6px;
    border-radius: var(--radius-full);
    background: var(--accent-blue);
    box-shadow: 0 0 0 2px var(--accent-blue-glow);
    animation: ai-header-pulse 1.6s ease-in-out infinite;
    flex-shrink: 0;
  }

  @keyframes ai-header-pulse {
    0%, 100% { opacity: 1; transform: scale(1); }
    50% { opacity: 0.45; transform: scale(0.8); }
  }

  .ai-mode-toggle {
    display: inline-flex;
    align-items: center;
    padding: 2px;
    border-radius: var(--radius-md);
    background: var(--bg-card);
    border: 1px solid var(--border-primary);
    flex-shrink: 0;
  }

  .ai-mode-btn {
    padding: 2px 7px;
    border: none;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--text-muted);
    font-size: 11px;
    font-weight: 600;
    font-family: inherit;
    cursor: pointer;
    transition: background var(--transition-fast), color var(--transition-fast);
    line-height: 1.4;
  }

  .ai-mode-btn:hover {
    color: var(--text-primary);
  }

  .ai-mode-btn.active {
    background: var(--surface-selected);
    color: var(--accent-blue);
  }

  .ai-mode-btn.act.active {
    background: color-mix(in srgb, var(--accent-orange) 16%, transparent);
    color: var(--accent-orange);
  }

  .ai-header-right {
    display: flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
    flex: 1 1 auto;
    justify-content: flex-end;
  }

  .ai-model-pill {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    padding: 3px 7px;
    background: var(--bg-card);
    border: 1px solid var(--border-primary);
    border-radius: var(--radius-full);
    color: var(--text-secondary);
    font-size: 11px;
    font-family: var(--font-mono);
    cursor: pointer;
    min-width: 0;
    max-width: 126px;
    transition: border-color var(--transition-fast), color var(--transition-fast), background var(--transition-fast);
  }

  .ai-model-pill:hover,
  .ai-model-pill.open {
    border-color: var(--border-accent);
    background: var(--bg-card-hover);
    color: var(--text-primary);
  }

  .ai-model-dot {
    width: 6px;
    height: 6px;
    border-radius: var(--radius-full);
    background: var(--text-muted);
    flex-shrink: 0;
  }

  .ai-model-dot.connected {
    background: var(--status-running);
  }

  .ai-model-dot.warning {
    background: var(--accent-yellow);
  }

  .ai-model-name {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    min-width: 0;
  }

  .ai-chevron {
    flex-shrink: 0;
    transition: transform var(--transition-fast);
  }

  .ai-chevron.rotated {
    transform: rotate(180deg);
  }

  .ai-header-actions {
    display: flex;
    align-items: center;
    gap: 2px;
    flex-shrink: 0;
  }

  .ai-icon-btn {
    width: 24px;
    height: 24px;
    padding: 0;
    border: none;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--text-muted);
    display: inline-flex;
    align-items: center;
    justify-content: center;
    cursor: pointer;
    transition: background var(--transition-fast), color var(--transition-fast);
  }

  .ai-icon-btn:hover:not(:disabled) {
    background: var(--bg-card-hover);
    color: var(--text-primary);
  }

  .ai-icon-btn:disabled {
    opacity: 0.35;
    cursor: not-allowed;
  }

  .ai-icon-btn.active {
    background: var(--surface-selected);
    color: var(--accent-blue);
  }

  @container (max-width: 400px) {
    .ai-brand-text {
      display: none;
    }
    .ai-model-pill {
      max-width: 96px;
    }
  }

  .ai-model-popover {
    position: absolute;
    top: calc(100% + 4px);
    right: 10px;
    width: min(312px, calc(100% - 20px));
    background: var(--bg-card);
    border: 1px solid var(--border-primary);
    border-radius: var(--radius-md);
    box-shadow: var(--shadow-lg);
    padding: 10px;
    display: flex;
    flex-direction: column;
    gap: 8px;
    z-index: 70;
  }

  .ai-popover-top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
  }

  .ai-popover-heading {
    font-size: 10px;
    font-weight: 600;
    color: var(--text-muted);
    text-transform: uppercase;
    letter-spacing: 0.05em;
  }

  .ai-popover-settings {
    background: none;
    border: none;
    color: var(--accent-blue);
    font-size: 11px;
    cursor: pointer;
    padding: 0;
  }

  .ai-popover-settings:hover {
    text-decoration: underline;
  }

  .ai-provider-tabs {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
  }

  .ai-provider-tab {
    padding: 3px 7px;
    border-radius: var(--radius-sm);
    background: var(--bg-secondary);
    border: 1px solid var(--border-subtle);
    color: var(--text-secondary);
    font-size: 11px;
    cursor: pointer;
  }

  .ai-provider-tab.active {
    background: var(--surface-selected);
    border-color: var(--border-selected);
    color: var(--accent-blue);
    font-weight: 500;
  }

  .ai-popover-warning {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 6px;
    padding: 5px 8px;
    background: color-mix(in srgb, var(--accent-yellow) 10%, transparent);
    border: 1px solid var(--accent-yellow-glow);
    border-radius: var(--radius-sm);
    font-size: 11px;
    color: var(--accent-yellow);
  }

  .ai-popover-link {
    background: none;
    border: none;
    color: var(--accent-blue);
    text-decoration: underline;
    font-size: 11px;
    cursor: pointer;
    padding: 0;
  }

  .ai-model-input-row {
    display: flex;
    gap: 4px;
  }

  .ai-model-input {
    flex: 1;
    min-width: 0;
    padding: 5px 8px;
    background: var(--bg-input);
    border: 1px solid var(--border-primary);
    border-radius: var(--radius-sm);
    color: var(--text-primary);
    font-family: var(--font-mono);
    font-size: var(--text-xs);
  }

  .ai-model-input:focus {
    outline: none;
    border-color: var(--accent-blue);
  }

  .ai-fetch-btn {
    width: 28px;
    background: var(--bg-secondary);
    border: 1px solid var(--border-primary);
    border-radius: var(--radius-sm);
    color: var(--text-secondary);
    display: inline-flex;
    align-items: center;
    justify-content: center;
    cursor: pointer;
  }

  .ai-fetch-btn:hover:not(:disabled) {
    color: var(--text-primary);
    background: var(--bg-card-hover);
  }

  .ai-spinner {
    width: 12px;
    height: 12px;
    border: 1.5px solid var(--border-primary);
    border-top-color: var(--accent-blue);
    border-radius: var(--radius-full);
    animation: ai-header-spin 0.8s linear infinite;
  }

  @keyframes ai-header-spin {
    to { transform: rotate(360deg); }
  }

  .ai-fetch-error {
    font-size: 11px;
    color: var(--accent-red);
  }

  .ai-presets-grid {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
  }

  .ai-preset-chip {
    padding: 3px 6px;
    background: var(--bg-secondary);
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-sm);
    font-family: var(--font-mono);
    font-size: 11px;
    color: var(--text-secondary);
    cursor: pointer;
  }

  .ai-preset-chip.active {
    background: var(--surface-selected);
    border-color: var(--border-selected);
    color: var(--accent-green);
  }

  .ai-fetched-list {
    max-height: 132px;
    overflow-y: auto;
    display: flex;
    flex-direction: column;
    gap: 2px;
    background: var(--bg-secondary);
    border: 1px solid var(--border-primary);
    border-radius: var(--radius-sm);
    padding: 3px;
  }

  .ai-model-option {
    padding: 4px 6px;
    background: transparent;
    border: none;
    border-radius: var(--radius-sm);
    color: var(--text-primary);
    font-family: var(--font-mono);
    font-size: 11px;
    text-align: left;
    cursor: pointer;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .ai-model-option:hover {
    background: var(--bg-card-hover);
  }

  .ai-model-option.active {
    color: var(--accent-green);
    font-weight: 500;
  }

  .ai-popover-footer {
    display: flex;
    justify-content: flex-end;
  }

  .ai-apply-btn {
    padding: 4px 10px;
    background: var(--accent-blue);
    border: none;
    border-radius: var(--radius-sm);
    color: var(--bg-app);
    font-size: var(--text-xs);
    font-weight: 600;
    cursor: pointer;
  }

  .ai-apply-btn:disabled {
    opacity: 0.45;
    cursor: not-allowed;
  }
</style>
