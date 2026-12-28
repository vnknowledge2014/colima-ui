<script lang="ts">
  import { onMount } from "svelte";
  import {
    labsApi,
    type LabVerifyResult,
    type LabView,
  } from "../../lib/api/labs";
  import { globalToast } from "../../lib/globalToast";
  import { t } from "../../lib/i18n.svelte";
  import { uiState } from "../../store.svelte";

  let labs = $state<LabView[]>([]);
  let selectedId = $state<string | null>(null);
  let loading = $state(true);
  let verifyingStep = $state<string | null>(null);
  let resetting = $state(false);
  let errorMsg = $state<string | null>(null);
  let verifyOutputs = $state<Record<string, LabVerifyResult>>({});

  const activeLab = $derived(
    labs.find((l) => l.id === selectedId) ?? labs[0] ?? null,
  );

  async function loadLabs() {
    loading = true;
    errorMsg = null;
    try {
      const fetched = await labsApi.list();
      const list = Array.isArray(fetched) ? fetched : [];
      labs = list;
      if (!selectedId || !list.some((l) => l.id === selectedId)) {
        selectedId = list[0]?.id ?? null;
      }
    } catch (e) {
      errorMsg = String(e);
    } finally {
      loading = false;
    }
  }

  async function verifyStep(labId: string, stepId: string) {
    verifyingStep = stepId;
    errorMsg = null;
    try {
      const res = await labsApi.verifyStep(labId, stepId);
      verifyOutputs = { ...verifyOutputs, [stepId]: res };
      labs = labs.map((lab) => {
        if (lab.id !== labId) return lab;
        const steps = lab.steps.map((s) =>
          s.id === stepId
            ? {
                ...s,
                completed: s.completed || res.passed,
                lastMessage: res.message,
                verifiedAt: res.verifiedAt,
              }
            : s,
        );
        return {
          ...lab,
          steps,
          completedSteps: steps.filter((s) => s.completed).length,
        };
      });
      globalToast(
        res.passed ? "success" : "info",
        res.message,
      );
    } catch (e) {
      errorMsg = String(e);
      globalToast("error", String(e));
    } finally {
      verifyingStep = null;
    }
  }

  async function resetLab(labId: string) {
    resetting = true;
    errorMsg = null;
    try {
      const updated = await labsApi.reset(labId);
      labs = labs.map((l) => (l.id === labId ? updated : l));
      verifyOutputs = {};
      globalToast(
        "success",
        t("help.labs.reset_toast", { default: "Lab progress reset" }),
      );
    } catch (e) {
      errorMsg = String(e);
      globalToast("error", String(e));
    } finally {
      resetting = false;
    }
  }

  async function copyCliHint(cli: string) {
    if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(cli);
    }
    globalToast(
      "success",
      t("help.labs.copied_cli", { default: "Copied CLI hint to clipboard" }),
    );
  }

  function openPage(page: string) {
    uiState.currentPage = page;
  }

  onMount(() => {
    void loadLabs();
  });
</script>

{#if loading}
  <p class="labs-muted">{t("common.loading", { default: "Loading..." })}</p>
{:else}
  <div class="labs-layout">
    <aside class="labs-sidebar">
      {#each labs as lab (lab.id)}
        <button
          type="button"
          class="labs-item {activeLab?.id === lab.id ? 'active' : ''}"
          onclick={() => (selectedId = lab.id)}
        >
          <div class="labs-item-title">{lab.title}</div>
          <div class="labs-item-meta">
            <span class="badge labs-diff">{lab.difficulty}</span>
            <span class="labs-progress">
              {lab.completedSteps}/{lab.totalSteps}
            </span>
          </div>
        </button>
      {/each}
    </aside>

    <section class="labs-detail card">
      {#if errorMsg}
        <div class="labs-err" role="alert">{errorMsg}</div>
      {/if}

      {#if activeLab}
        <div class="labs-header">
          <div>
            <h2 class="labs-title">{activeLab.title}</h2>
            <p class="labs-summary">{activeLab.summary}</p>
          </div>
          <div class="labs-hdr-actions">
            <span class="badge">
              {activeLab.completedSteps}/{activeLab.totalSteps}
              {t("help.labs.completed_label", { default: "completed" })}
            </span>
            <button
              type="button"
              class="btn btn-ghost"
              disabled={resetting}
              onclick={() => void resetLab(activeLab.id)}
            >
              {t("help.labs.reset_btn", { default: "Reset Progress" })}
            </button>
          </div>
        </div>

        <div class="labs-steps">
          {#each activeLab.steps as step, idx (step.id)}
            {const latest = $derived(verifyOutputs[step.id])}
            <div class="lab-step {step.completed ? 'lab-step-done' : ''}">
              <div class="lab-step-top">
                <div class="lab-step-title-row">
                  <span class="lab-step-num">{idx + 1}.</span>
                  <span class="lab-step-title">{step.title}</span>
                  {#if step.completed}
                    <span class="badge badge-running">
                      {t("help.labs.passed_badge", { default: "PASSED" })}
                    </span>
                  {/if}
                </div>
                <div class="lab-step-btns">
                  <button
                    type="button"
                    class="btn btn-ghost lab-small-btn"
                    onclick={() => openPage(step.uiPage)}
                  >
                    {t("help.labs.open_page", { default: "Open Page" })}
                  </button>
                  <button
                    type="button"
                    class="btn btn-primary lab-small-btn"
                    disabled={verifyingStep === step.id}
                    onclick={() => void verifyStep(activeLab.id, step.id)}
                  >
                    {verifyingStep === step.id
                      ? t("help.labs.verifying", { default: "Verifying…" })
                      : t("help.labs.verify_btn", { default: "Verify Step" })}
                  </button>
                </div>
              </div>

              <p class="lab-step-instr">{step.instruction}</p>

              <div class="lab-cli-row">
                <code class="lab-cli">{step.cliHint}</code>
                <button
                  type="button"
                  class="btn btn-ghost lab-small-btn"
                  onclick={() => void copyCliHint(step.cliHint)}
                >
                  {t("help.labs.copy_cli", { default: "Copy CLI" })}
                </button>
              </div>

              {#if latest}
                <div class="lab-feedback {latest.passed ? 'lab-fb-ok' : 'lab-fb-fail'}">
                  <div>{latest.message}</div>
                  {#if latest.observedSummary}
                    <code class="lab-obs">{latest.observedSummary}</code>
                  {/if}
                </div>
              {:else if step.lastMessage}
                <div class="lab-feedback {step.completed ? 'lab-fb-ok' : 'lab-fb-fail'}">
                  <div>{step.lastMessage}</div>
                </div>
              {/if}
            </div>
          {/each}
        </div>
      {:else}
        <p class="labs-muted">{t("help.labs.empty", { default: "No interactive labs available." })}</p>
      {/if}
    </section>
  </div>
{/if}

<style>
  .labs-muted {
    font-size: var(--text-sm);
    color: var(--text-secondary);
  }

  .labs-layout {
    display: grid;
    grid-template-columns: minmax(220px, 280px) minmax(0, 1fr);
    gap: 16px;
    align-items: start;
  }

  @media (max-width: 960px) {
    .labs-layout {
      grid-template-columns: 1fr;
    }
  }

  .labs-sidebar {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .labs-item {
    display: flex;
    flex-direction: column;
    gap: 6px;
    width: 100%;
    text-align: left;
    padding: 10px 12px;
    border-radius: var(--radius-md);
    border: 1px solid var(--border-subtle);
    background: var(--bg-primary);
    color: var(--text-secondary);
    cursor: pointer;
    font: inherit;
  }

  .labs-item.active {
    background: var(--bg-secondary);
    border-color: var(--accent-blue);
    color: var(--text-primary);
  }

  .labs-item-title {
    font-size: var(--text-sm);
    font-weight: 600;
  }

  .labs-item-meta {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
  }

  .labs-diff {
    font-size: var(--text-xs);
    text-transform: capitalize;
  }

  .labs-progress {
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    color: var(--text-muted);
  }

  .labs-detail {
    padding: 18px;
    display: flex;
    flex-direction: column;
    gap: 14px;
    min-width: 0;
  }

  .labs-err {
    padding: 8px 10px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--accent-red);
    color: var(--accent-red);
    font-size: var(--text-xs);
  }

  .labs-header {
    display: flex;
    justify-content: space-between;
    align-items: flex-start;
    gap: 12px;
    flex-wrap: wrap;
    padding-bottom: 12px;
    border-bottom: 1px solid var(--border-subtle);
  }

  .labs-title {
    margin: 0;
    font-size: var(--text-lg);
    color: var(--text-primary);
  }

  .labs-summary {
    margin: 4px 0 0;
    font-size: var(--text-xs);
    color: var(--text-secondary);
  }

  .labs-hdr-actions {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }

  .labs-steps {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  .lab-step {
    padding: 12px;
    border-radius: var(--radius-md);
    background: var(--bg-primary);
    border: 1px solid var(--border-subtle);
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .lab-step-done {
    border-color: var(--accent-green);
  }

  .lab-step-top {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }

  .lab-step-title-row {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-wrap: wrap;
  }

  .lab-step-num {
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    color: var(--text-muted);
  }

  .lab-step-title {
    font-size: var(--text-sm);
    font-weight: 600;
    color: var(--text-primary);
  }

  .lab-step-btns {
    display: flex;
    gap: 6px;
    flex-wrap: wrap;
  }

  .lab-small-btn {
    font-size: var(--text-xs);
    padding: 4px 10px;
  }

  .lab-step-instr {
    margin: 0;
    font-size: var(--text-xs);
    color: var(--text-secondary);
    line-height: 1.45;
  }

  .lab-cli-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    flex-wrap: wrap;
    padding: 6px 8px;
    border-radius: var(--radius-sm);
    background: var(--bg-app);
  }

  .lab-cli {
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    color: var(--text-primary);
    overflow-wrap: anywhere;
  }

  .lab-feedback {
    padding: 8px 10px;
    border-radius: var(--radius-sm);
    font-size: var(--text-xs);
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .lab-fb-ok {
    border: 1px solid var(--accent-green);
    color: var(--accent-green);
    background: var(--bg-secondary);
  }

  .lab-fb-fail {
    border: 1px solid var(--accent-yellow);
    color: var(--accent-yellow);
    background: var(--bg-secondary);
  }

  .lab-obs {
    font-family: var(--font-mono);
    color: var(--text-primary);
    overflow-wrap: anywhere;
  }
</style>
