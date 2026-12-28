<script lang="ts">
  import { onMount } from "svelte";
  import {
    gapApi,
    type DecisionBatchView,
    type DecisionQuestionInput,
    type GapRouterStatusSummary,
  } from "../../lib/api/gap";
  import { globalToast } from "../../lib/globalToast";
  import { getAppSetting, setAppSetting } from "../../lib/settingsStore.svelte";
  import { t } from "../../lib/i18n.svelte";
  import Icon from "../Icon.svelte";
  import GapExplorerModal from "../gap/GapExplorerModal.svelte";
  import SettingsSection from "./SettingsSection.svelte";

  const PROVIDER_OPTIONS = [
    { value: "auto", label: "auto — Auto-detect local Ollama decision model (Recommended)" },
    { value: "ollama", label: "ollama — Local Ollama /v1/systemone (laya, kev, d3, tev1)" },
    { value: "local", label: "local — Colima Calibrated Fallback (In-Process)" },
    { value: "laya_candle", label: "laya_candle — Native gap-s1 LayaCandle F16 (In-Process)" },
    { value: "laya_serve", label: "laya_serve — Laya 0.6.0 / Vega-U (/v1/systemone)" },
    { value: "jev", label: "jev — TypeSafe AI Jev (/v1/systemone)" },
    { value: "jev_lts", label: "jev_lts — TypeSafe AI Jev 1.16 LTSafe" },
    { value: "gemini_decision_1", label: "gemini_decision_1 — Google Gemini Decision 1" },
    { value: "gemini_decisions", label: "gemini_decisions — Google Gemini Decisions v2" },
    { value: "receptron_laya", label: "receptron_laya — @receptron/laya ONNX Bridge" },
    { value: "http_sidecar", label: "http_sidecar — Generic /v1/systemone Sidecar" },
  ] as const;

  type TestPresetId = "chat_intent_vi" | "self_heal" | "why_stopped" | "severity_score";

  const TEST_PRESETS: Record<
    TestPresetId,
    { label: string; state: Record<string, unknown>; question: DecisionQuestionInput }
  > = {
    chat_intent_vi: {
      label: "VI Chat Intent Routing (CHOICE)",
      state: { intent: "liệt kê các container đang chạy" },
      question: {
        key: "chat_intent",
        kind: "CHOICE",
        instructions: "Classify a short ColimaUI user chat prompt into an operation or general_llm.",
        criteria: [
          { key: "list_containers", description: "List or show running or stopped Docker containers" },
          { key: "list_instances", description: "List or show Colima VM instances" },
          { key: "mode_minimum", description: "Switch container mode to minimum" },
          { key: "general_llm", description: "General troubleshooting or multi-step reasoning needing LLM" },
        ],
      },
    },
    self_heal: {
      label: "Self-Heal Safety Gate (NOUL)",
      state: { containerName: "redis-cache", action: "restart_container", healthy: false, oom: false },
      question: {
        key: "safe_to_heal",
        kind: "NOUL",
        instructions: "Is it safe to automatically restart this unhealthy container?",
        criteria: [
          { key: "true", description: "Safe, recoverable unhealthy container action with low risk" },
          { key: "false", description: "High risk, irreversible, or potential data corruption" },
        ],
      },
    },
    why_stopped: {
      label: "Container Crash Triage (CHOICE)",
      state: { exitCode: 137, oomKilled: true, dockerError: "Killed by OOM killer", logTail: "Out of memory" },
      question: {
        key: "root_cause",
        kind: "CHOICE",
        instructions: "Classify the primary root cause of this stopped container.",
        criteria: [
          { key: "oom_killed", description: "Out of memory, exit 137, or SIGKILL" },
          { key: "port_conflict", description: "Host port already allocated" },
          { key: "config_error", description: "Missing env var or invalid config syntax" },
          { key: "graceful_exit", description: "Clean stop with exit code 0" },
        ],
      },
    },
    severity_score: {
      label: "Severity Rubric (SCORE)",
      state: { exitCode: 137, production: true, error: "critical memory exhaustion" },
      question: {
        key: "severity",
        kind: "SCORE",
        instructions: "Rate the operational severity of this container failure.",
        criteria: [
          { key: "low", description: "Harmless or expected stop" },
          { key: "medium", description: "Degraded non-critical service" },
          { key: "high", description: "Repeated crashes or OOM in important service" },
          { key: "critical", description: "Production outage or irreversible data risk" },
        ],
      },
    },
  };

  let router = $state<GapRouterStatusSummary | null>(null);
  let loading = $state(false);
  let saving = $state(false);
  let testing = $state(false);
  let errorMsg = $state<string | null>(null);
  let explorerOpen = $state(false);

  let provider = $state("auto");
  let endpoint = $state("");
  let model = $state("");
  let apiKeyEnv = $state("");
  let pqcTlsMode = $state("hybrid_preferred");
  let timeoutMs = $state(1500);
  let minConfidence = $state("");
  let maxLen = $state("");
  let fastModel = $state(getAppSetting("ai_fast_model", ""));

  let selectedPreset = $state<TestPresetId>("chat_intent_vi");
  let testResult = $state<DecisionBatchView | null>(null);
  let testLatencyMs = $state<number | null>(null);
  let testError = $state<string | null>(null);

  const isLocalFallback = $derived(provider === "local");
  const isAutoOrOllama = $derived(provider === "auto" || provider === "ollama");
  const isLayaCandle = $derived(provider === "laya_candle");
  const isRemote = $derived(!isLocalFallback && !isLayaCandle && !isAutoOrOllama);
  const isLayaServe = $derived(provider === "laya_serve");
  const isGemini = $derived(provider === "gemini_decision_1" || provider === "gemini_decisions");
  const ollamaModels = $derived(router?.ollamaDecisionModels ?? []);

  function syncDraft(next: GapRouterStatusSummary) {
    router = next;
    provider = next.provider || "auto";
    endpoint = next.endpoint ?? "";
    model = next.model ?? "";
    apiKeyEnv = next.apiKeyEnv ?? "";
    pqcTlsMode = next.pqcTlsMode || "hybrid_preferred";
    timeoutMs = next.timeoutMs || 1500;
    minConfidence = next.minConfidence !== null && next.minConfidence !== undefined ? String(next.minConfidence) : "";
    maxLen = next.maxLen !== null && next.maxLen !== undefined ? String(next.maxLen) : "";
  }

  async function loadConfig() {
    loading = true;
    errorMsg = null;
    try {
      const cfg = await gapApi.getRouterConfig();
      syncDraft(cfg);
    } catch (e) {
      errorMsg = String(e);
    } finally {
      loading = false;
    }
  }

  async function handleApplyLive() {
    saving = true;
    errorMsg = null;
    try {
      const parsedConf = minConfidence.trim() ? Number(minConfidence) : null;
      const parsedMaxLen = maxLen.trim() ? Number.parseInt(maxLen, 10) : null;
      const res = await gapApi.setRouterConfig({
        provider,
        endpoint: (isRemote || provider === "ollama") ? (endpoint.trim() || null) : null,
        model: !isLocalFallback ? (model.trim() || null) : null,
        apiKeyEnv: isRemote ? (apiKeyEnv.trim() || null) : null,
        pqcTlsMode,
        timeoutMs: Number.isFinite(Number(timeoutMs)) ? Math.max(50, Math.min(30000, Number(timeoutMs))) : 1500,
        minConfidence: isLayaServe && parsedConf !== null && Number.isFinite(parsedConf) ? parsedConf : null,
        maxLen: isLayaServe && parsedMaxLen !== null && Number.isFinite(parsedMaxLen) ? parsedMaxLen : null,
      });
      const nextFastModel = fastModel.trim();
      if (nextFastModel !== getAppSetting("ai_fast_model", "")) {
        void setAppSetting("ai_fast_model", nextFastModel);
      }
      syncDraft(res.router);
      globalToast(
        "success",
        t("s1.applied_live_toast", {
          default: "System-1 Decision switched live to {provider} (no restart required).",
          provider: res.router.provider,
        }),
      );
    } catch (e) {
      errorMsg = String(e);
      globalToast("error", String(e));
    } finally {
      saving = false;
    }
  }

  async function handleRunTest() {
    testing = true;
    testError = null;
    const preset = TEST_PRESETS[selectedPreset];
    const started = typeof performance !== "undefined" ? performance.now() : Date.now();
    try {
      const batch = await gapApi.decide(preset.state, [preset.question]);
      const ended = typeof performance !== "undefined" ? performance.now() : Date.now();
      testResult = batch;
      testLatencyMs = Math.max(0, Math.round(ended - started));
    } catch (e) {
      testError = String(e);
      testResult = null;
      testLatencyMs = null;
    } finally {
      testing = false;
    }
  }

  onMount(() => {
    void loadConfig();
  });
</script>

<SettingsSection
  title={t("s1.section_title", { default: "System-1 Decision Engine (GAP v2.0.1)" })}
  icon="Bolt"
  description={t("s1.section_desc", {
    default:
      "Fast calibrated CHOICE / SCORE / NOUL decisions with strictly 0 output tokens. Powers Why-Stopped triage, Self-Healing risk gates, and A2A fast-path routing.",
  })}
>
  <div class="s1-body">
    <div class="s1-badges-bar">
      <span class="badge s1-badge-primary">
        <Icon name="Robot" size={12} />
        {router?.provider ?? provider}
      </span>
      <span class="badge s1-badge-zero">
        <Icon name="Bolt" size={12} />
        {t("s1.zero_tokens_badge", { default: "0 Output Tokens" })}
      </span>
      <span class="badge s1-badge-live">
        <Icon name="Check" size={12} />
        {t("s1.hot_swap_badge", { default: "Hot-Swappable (Live)" })}
      </span>
      {#if router?.usingNativeS1}
        <span class="badge s1-badge-native">
          <Icon name="Shield" size={12} />
          {t("s1.native_gap_s1_badge", { default: "Native gap-s1" })}
        </span>
      {/if}
    </div>

    {#if router?.activeBackend}
      <div class="s1-active-line">
        <span class="s1-muted">{t("s1.active_backend", { default: "Active backend:" })}</span>
        <code class="s1-code">{router.activeBackend}</code>
      </div>
    {/if}

    {#if router?.degradedWarning}
      <div class="s1-warn-box" role="status">
        {router.degradedWarning}
      </div>
    {/if}

    {#if errorMsg}
      <div class="s1-error-box" role="alert">
        {errorMsg}
      </div>
    {/if}

    <div class="s1-grid">
      <label class="s1-field s1-field-wide">
        <span class="s1-label">{t("s1.provider_label", { default: "Decision Provider" })}</span>
        <select class="input select" bind:value={provider} disabled={loading || saving}>
          {#each PROVIDER_OPTIONS as opt (opt.value)}
            <option value={opt.value}>{opt.label}</option>
          {/each}
        </select>
      </label>

      {#if isAutoOrOllama}
        <label class="s1-field s1-field-wide">
          <span class="s1-label">
            {t("s1.ollama_models_label", { default: "Detected Local Ollama Decision Models" })}
          </span>
          {#if ollamaModels.length > 0}
            <select class="input select s1-mono" bind:value={model}>
              <option value="">
                {t("s1.ollama_auto_best", {
                  default: "Auto-pick best installed ({model})",
                  model: ollamaModels[0].name,
                })}
              </option>
              {#each ollamaModels as om (om.name)}
                <option value={om.name}>{om.name}</option>
              {/each}
            </select>
          {:else}
            <span class="s1-hint">
              {t("s1.ollama_none_detected", {
                default: "No Ollama decision models detected (falling back to local calibrated)",
              })}
            </span>
          {/if}
        </label>
        {#if provider === "ollama"}
          <label class="s1-field s1-field-wide">
            <span class="s1-label">{t("s1.endpoint_label", { default: "Endpoint URL" })}</span>
            <input
              class="input"
              type="url"
              bind:value={endpoint}
              placeholder="http://127.0.0.1:11434"
            />
          </label>
        {/if}
      {/if}

      {#if isLayaCandle}
        <label class="s1-field s1-field-wide">
          <span class="s1-label">
            {t("s1.safetensors_label", { default: "Optional .safetensors weights path" })}
          </span>
          <input
            class="input"
            type="text"
            bind:value={model}
            placeholder={t("s1.safetensors_placeholder", {
              default: "Leave empty for built-in calibrated in-memory F16 LayaCandle weights",
            })}
          />
        </label>
      {/if}

      {#if isRemote}
        <label class="s1-field s1-field-wide">
          <span class="s1-label">{t("s1.endpoint_label", { default: "Endpoint URL" })}</span>
          <input
            class="input"
            type="url"
            bind:value={endpoint}
            placeholder={isGemini
              ? "https://generativelanguage.googleapis.com"
              : "http://127.0.0.1:8080"}
          />
        </label>

        <label class="s1-field">
          <span class="s1-label">{t("s1.model_label", { default: "Model (optional)" })}</span>
          <input
            class="input"
            type="text"
            bind:value={model}
            placeholder={isGemini ? "gemini-decision-2" : "default"}
          />
        </label>

        <label class="s1-field">
          <span class="s1-label">{t("s1.api_key_env_label", { default: "API Key Env Var (INV-15)" })}</span>
          <input
            class="input s1-mono"
            type="text"
            bind:value={apiKeyEnv}
            placeholder={isGemini ? "GEMINI_API_KEY" : "LAYA_API_KEY"}
          />
          <span class="s1-hint">
            {t("s1.api_key_env_hint", {
              default: "Env var name only (^[A-Z][A-Z0-9_]*$) — never paste raw API keys.",
            })}
          </span>
        </label>
      {/if}

      <label class="s1-field">
        <span class="s1-label">{t("s1.pqc_tls_label", { default: "PQC TLS Mode" })}</span>
        <select class="input select" bind:value={pqcTlsMode}>
          <option value="hybrid_preferred">hybrid_preferred</option>
          <option value="hybrid_strict">hybrid_strict</option>
          <option value="classical_only">classical_only</option>
        </select>
      </label>

      <label class="s1-field">
        <span class="s1-label">{t("s1.timeout_label", { default: "Timeout (ms)" })}</span>
        <input class="input s1-mono" type="number" min="50" max="30000" bind:value={timeoutMs} />
      </label>

      {#if isLayaServe}
        <label class="s1-field">
          <span class="s1-label">{t("s1.min_conf_label", { default: "Min Confidence (0–1)" })}</span>
          <input class="input s1-mono" type="text" bind:value={minConfidence} placeholder="0.75" />
        </label>
        <label class="s1-field">
          <span class="s1-label">{t("s1.max_len_label", { default: "Max Len (64–131072)" })}</span>
          <input class="input s1-mono" type="text" bind:value={maxLen} placeholder="4096" />
        </label>
      {/if}
    </div>

    <div class="s1-actions">
      <button
        type="button"
        class="btn btn-primary"
        disabled={saving || loading}
        onclick={() => void handleApplyLive()}
      >
        {saving
          ? t("s1.applying", { default: "Applying…" })
          : t("s1.apply_live", { default: "Apply Live" })}
      </button>
      <button
        type="button"
        class="btn btn-ghost"
        onclick={() => (explorerOpen = true)}
      >
        <Icon name="Topology" size={14} />
        {t("s1.open_workbench", { default: "Open System-1 Workbench" })}
      </button>
    </div>

    <div class="s1-offload-card">
      <div class="s1-tester-title">
        {t("s1.offload_title", { default: "Bidirectional System-1 ⇄ LLM Offload" })}
      </div>
      <p class="s1-hint">
        {t("s1.offload_desc", {
          default:
            "System-1 handles 0-token routing, schema pre-ranking, risk gates, and [DECIDE] batch triage. LLM handles multi-step reasoning, prose, and tool orchestration.",
        })}
      </p>
      <div class="s1-badges-bar">
        <span class="badge s1-badge-live">{t("s1.cap_s1_fast_path", { default: "S1 → LLM Fast-Path" })}</span>
        <span class="badge s1-badge-live">{t("s1.cap_pre_routed", { default: "Pre-Routed Schema" })}</span>
        <span class="badge s1-badge-live">{t("s1.cap_risk_gate", { default: "LLM → S1 Risk Gate" })}</span>
        <span class="badge s1-badge-live">{t("s1.cap_decide_tool", { default: "[DECIDE] Tool" })}</span>
        <span class="badge s1-badge-zero">{t("s1.cap_fast_tier", { default: "Fast-Tier LLM" })}</span>
      </div>
      <label class="s1-field s1-field-wide">
        <span class="s1-label">
          {t("s1.fast_model_label", { default: "Optional Fast-Tier LLM Model (ai_fast_model)" })}
        </span>
        <input
          class="input s1-mono"
          type="text"
          bind:value={fastModel}
          placeholder={t("s1.fast_model_placeholder", {
            default: "e.g. gemma4:e4b (leave empty to always use primary model)",
          })}
        />
        <span class="s1-hint">
          {t("s1.fast_model_hint", {
            default: "Simple escalated turns route here first and fall back to your primary model on error.",
          })}
        </span>
      </label>
    </div>

    <div class="s1-tester">
      <div class="s1-tester-head">
        <span class="s1-tester-title">
          {t("s1.tester_title", { default: "Quick Live Test (Query.gap.decide)" })}
        </span>
        <div class="s1-tester-controls">
          <select
            class="input select s1-preset-select"
            aria-label={t("s1.tester_preset_label", { default: "Decision test scenario" })}
            bind:value={selectedPreset}
          >
            {#each Object.entries(TEST_PRESETS) as [id, cfg] (id)}
              <option value={id}>{cfg.label}</option>
            {/each}
          </select>
          <button
            type="button"
            class="btn btn-ghost"
            disabled={testing}
            onclick={() => void handleRunTest()}
          >
            <Icon name="Bolt" size={14} />
            {testing
              ? t("s1.running_test", { default: "Evaluating…" })
              : t("s1.run_test", { default: "Run System-1 Test" })}
          </button>
        </div>
      </div>

      {#if testError}
        <div class="s1-error-box" role="alert">{testError}</div>
      {/if}

      {#if testResult}
        {const ans = $derived(testResult.answers[0])}
        <div class="s1-result-card">
          <div class="s1-result-meta">
            <span class="badge s1-badge-live">{testResult.status}</span>
            <code class="s1-code">{testResult.model}</code>
            <span class="s1-muted">
              {testResult.inputTokens} in / {testResult.outputTokens} out tokens
            </span>
            {#if testLatencyMs !== null}
              <span class="s1-muted">{testLatencyMs} ms</span>
            {/if}
          </div>
          {#if testResult.warning}
            <div class="s1-warn-box">{testResult.warning}</div>
          {/if}
          {#if ans}
            <div class="s1-verdict">
              <strong>
                {#if ans.choice}
                  {ans.choice}
                {:else if ans.yes !== null && ans.yes !== undefined}
                  {ans.yes ? "YES" : "NO"} (noul={ans.noul?.toFixed(3) ?? "—"})
                {:else if ans.score !== null && ans.score !== undefined}
                  Score {ans.score.toFixed(2)}
                {:else}
                  —
                {/if}
              </strong>
              <span class="s1-muted">
                {t("s1.confidence_label", {
                  default: "Confidence {pct}%",
                  pct: Math.round(ans.confidence * 100),
                })}
              </span>
            </div>
            {#if ans.probabilities.length > 0}
              <div class="s1-probs">
                {#each ans.probabilities as p (p.key)}
                  <div class="s1-prob-row">
                    <span class="s1-prob-key">{p.key}</span>
                    <div class="s1-prob-track">
                      <div
                        class="s1-prob-fill"
                        style={`width: ${Math.max(0, Math.min(100, Math.round(p.probability * 100)))}%`}
                      ></div>
                    </div>
                    <span class="s1-prob-val">{Math.round(p.probability * 100)}%</span>
                  </div>
                {/each}
              </div>
            {/if}
          {/if}
        </div>
      {/if}
    </div>
  </div>
</SettingsSection>

<GapExplorerModal
  open={explorerOpen}
  initialTab="decide"
  onClose={() => {
    explorerOpen = false;
    void loadConfig();
  }}
/>

<style>
  .s1-body {
    display: flex;
    flex-direction: column;
    gap: 14px;
  }

  .s1-badges-bar {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
    align-items: center;
  }

  .s1-badge-primary {
    background: var(--bg-secondary);
    color: var(--accent-purple);
    border: 1px solid var(--accent-purple);
    text-transform: none;
    font-family: var(--font-mono);
  }

  .s1-badge-zero {
    background: var(--bg-secondary);
    color: var(--accent-blue);
    border: 1px solid var(--border-accent);
    text-transform: none;
  }

  .s1-badge-live {
    background: var(--bg-secondary);
    color: var(--accent-green);
    border: 1px solid var(--accent-green);
    text-transform: none;
  }

  .s1-badge-native {
    background: var(--bg-secondary);
    color: var(--accent-yellow);
    border: 1px solid var(--accent-yellow);
    text-transform: none;
  }

  .s1-active-line {
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: var(--text-xs);
    flex-wrap: wrap;
  }

  .s1-grid {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(220px, 1fr));
    gap: 12px;
  }

  .s1-field {
    display: flex;
    flex-direction: column;
    gap: 4px;
    min-width: 0;
  }

  .s1-field-wide {
    grid-column: 1 / -1;
  }

  .s1-label {
    font-size: var(--text-xs);
    font-weight: 600;
    color: var(--text-secondary);
  }

  .s1-hint {
    font-size: var(--text-xs);
    color: var(--text-muted);
  }

  .s1-mono,
  .s1-code {
    font-family: var(--font-mono);
  }

  .s1-code {
    font-size: var(--text-xs);
    padding: 2px 6px;
    border-radius: var(--radius-sm);
    background: var(--bg-primary);
    border: 1px solid var(--border-subtle);
    color: var(--text-primary);
  }

  .s1-actions {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
  }

  .s1-offload-card {
    border-top: 1px solid var(--border-subtle);
    padding-top: 12px;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .s1-tester {
    border-top: 1px solid var(--border-subtle);
    padding-top: 12px;
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  .s1-tester-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    flex-wrap: wrap;
  }

  .s1-tester-title {
    font-size: var(--text-xs);
    font-weight: 600;
    color: var(--text-primary);
  }

  .s1-tester-controls {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }

  .s1-preset-select {
    width: auto;
    min-width: 220px;
  }

  .s1-result-card {
    padding: 12px;
    border-radius: var(--radius-md);
    background: var(--bg-primary);
    border: 1px solid var(--border-subtle);
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  .s1-result-meta {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
    font-size: var(--text-xs);
  }

  .s1-verdict {
    display: flex;
    align-items: baseline;
    gap: 10px;
    flex-wrap: wrap;
    font-size: var(--text-sm);
  }

  .s1-probs {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .s1-prob-row {
    display: grid;
    grid-template-columns: minmax(90px, 140px) minmax(0, 1fr) 44px;
    align-items: center;
    gap: 8px;
    font-size: var(--text-xs);
    font-family: var(--font-mono);
  }

  .s1-prob-key {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--text-secondary);
  }

  .s1-prob-track {
    height: 8px;
    border-radius: var(--radius-sm);
    background: var(--bg-secondary);
    overflow: hidden;
  }

  .s1-prob-fill {
    height: 100%;
    background: var(--accent-blue);
    border-radius: var(--radius-sm);
  }

  .s1-prob-val {
    text-align: right;
    color: var(--text-primary);
  }

  .s1-muted {
    color: var(--text-muted);
  }

  .s1-warn-box {
    font-size: var(--text-xs);
    color: var(--accent-yellow);
    background: var(--bg-primary);
    border: 1px solid var(--accent-yellow);
    border-radius: var(--radius-md);
    padding: 8px 10px;
  }

  .s1-error-box {
    font-size: var(--text-xs);
    color: var(--accent-red);
    background: var(--bg-primary);
    border: 1px solid var(--accent-red);
    border-radius: var(--radius-md);
    padding: 8px 10px;
  }
</style>
