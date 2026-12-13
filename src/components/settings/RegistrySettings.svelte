<script lang="ts">
  import { onMount } from "svelte";
  import {
    registriesApi,
    type RegistryAccountSummary,
    type RegistryPreset,
  } from "../../lib/api/registries";
  import { globalToast } from "../../lib/globalToast";
  import { t } from "../../lib/i18n.svelte";
  import Icon from "../Icon.svelte";
  import SettingsSection from "./SettingsSection.svelte";

  let presets = $state<RegistryPreset[]>([]);
  let accounts = $state<RegistryAccountSummary[]>([]);
  let selectedPresetId = $state("");
  let serverInput = $state("docker.io");
  let usernameInput = $state("");
  let passwordInput = $state("");
  let proxyMode = $state<"inherited" | "direct" | "manual">("inherited");
  let httpProxyInput = $state("");
  let httpsProxyInput = $state("");
  let noProxyInput = $state("localhost,127.0.0.1");

  let loading = $state(false);
  let savingAuth = $state(false);
  let savingProxy = $state(false);
  let authError = $state<string | null>(null);
  let proxyError = $state<string | null>(null);

  async function refreshAll() {
    if (typeof registriesApi?.presets !== "function") return;
    loading = true;
    try {
      const [pRes, lRes, pxRes] = await Promise.allSettled([
        registriesApi.presets(),
        registriesApi.list(),
        registriesApi.getProxy(),
      ]);
      if (pRes.status === "fulfilled") {
        presets = pRes.value;
      }
      if (lRes.status === "fulfilled") {
        accounts = lRes.value;
      }
      if (pxRes.status === "fulfilled" && pxRes.value) {
        const mode = pxRes.value.mode;
        if (mode === "direct" || mode === "manual" || mode === "inherited") {
          proxyMode = mode;
        }
        httpProxyInput = pxRes.value.httpProxy ?? "";
        httpsProxyInput = pxRes.value.httpsProxy ?? "";
        noProxyInput = pxRes.value.noProxy ?? "localhost,127.0.0.1";
      }
    } finally {
      loading = false;
    }
  }

  function applyPreset(presetId: string) {
    selectedPresetId = presetId;
    const found = presets.find((p) => p.id === presetId);
    if (found) {
      serverInput = found.server;
    }
  }

  async function handleLogin() {
    const srv = serverInput.trim();
    const user = usernameInput.trim();
    const pw = passwordInput;
    if (!srv || !user || !pw.trim()) return;
    savingAuth = true;
    authError = null;
    try {
      const res = await registriesApi.login(srv, user, pw);
      passwordInput = "";
      globalToast(
        "success",
        t("settings.registries.logged_in_toast", {
          default: "Authenticated with {server} (saved in Keychain)",
          server: res.server,
        }),
      );
      await refreshAll();
    } catch (e) {
      authError = String(e);
      globalToast("error", String(e));
    } finally {
      savingAuth = false;
    }
  }

  async function handleLogout(server: string) {
    savingAuth = true;
    authError = null;
    try {
      await registriesApi.logout(server);
      globalToast(
        "success",
        t("settings.registries.logged_out_toast", {
          default: "Logged out from {server}",
          server,
        }),
      );
      await refreshAll();
    } catch (e) {
      authError = String(e);
      globalToast("error", String(e));
    } finally {
      savingAuth = false;
    }
  }

  async function handleSaveProxy() {
    savingProxy = true;
    proxyError = null;
    try {
      await registriesApi.setProxy({
        mode: proxyMode,
        httpProxy: httpProxyInput.trim() || undefined,
        httpsProxy: httpsProxyInput.trim() || undefined,
        noProxy: noProxyInput.trim() || undefined,
      });
      globalToast(
        "success",
        t("settings.registries.proxy_saved_toast", {
          default: "Saved registry proxy mode ({mode})",
          mode: proxyMode,
        }),
      );
    } catch (e) {
      proxyError = String(e);
      globalToast("error", String(e));
    } finally {
      savingProxy = false;
    }
  }

  onMount(() => {
    void refreshAll();
  });
</script>

<SettingsSection
  title={t("settings.registries.title", { default: "Container Registries & Proxy" })}
  icon="Package"
  description={t("settings.registries.desc", {
    default:
      "Authenticate against Docker Hub, GHCR, ECR, GAR, Harbor, and private OCI registries with Keychain storage and explicit proxy rules.",
  })}
>
  <div class="reg-body">
    <!-- Login Card -->
    <div class="reg-subcard">
      <div class="reg-subheader">
        <span class="reg-subtitle">
          {t("settings.registries.login_heading", { default: "Registry Login (Keychain)" })}
        </span>
        <span class="reg-muted">
          {t("settings.registries.presets_count", {
            default: "{count} presets",
            count: presets.length,
          })}
        </span>
      </div>

      <div class="reg-grid">
        <label class="reg-field">
          <span class="reg-label">
            {t("settings.registries.preset_label", { default: "Preset" })}
          </span>
          <select
            class="input select"
            value={selectedPresetId}
            onchange={(e) => applyPreset(e.currentTarget.value)}
          >
            <option value="">
              {t("settings.registries.custom_preset", { default: "Select a registry preset…" })}
            </option>
            {#each presets as p (p.id)}
              <option value={p.id}>{p.name} ({p.server})</option>
            {/each}
          </select>
        </label>

        <label class="reg-field">
          <span class="reg-label">
            {t("settings.registries.server_label", { default: "Registry Server" })}
          </span>
          <input
            type="text"
            class="input"
            placeholder="ghcr.io"
            bind:value={serverInput}
          />
        </label>

        <label class="reg-field">
          <span class="reg-label">
            {t("settings.registries.username_label", { default: "Username" })}
          </span>
          <input
            type="text"
            class="input"
            placeholder="octocat"
            bind:value={usernameInput}
          />
        </label>

        <label class="reg-field">
          <span class="reg-label">
            {t("settings.registries.password_label", { default: "Password / Access Token" })}
          </span>
          <input
            type="password"
            class="input"
            placeholder="••••••••"
            bind:value={passwordInput}
          />
        </label>
      </div>

      {#if authError}
        <div class="reg-error" role="alert">{authError}</div>
      {/if}

      <div class="reg-actions-end">
        <button
          type="button"
          class="btn btn-primary"
          disabled={savingAuth || !serverInput.trim() || !usernameInput.trim() || !passwordInput.trim()}
          onclick={() => void handleLogin()}
        >
          {savingAuth
            ? t("settings.registries.logging_in", { default: "Authenticating…" })
            : t("settings.registries.login_btn", { default: "Log in & Save to Keychain" })}
        </button>
      </div>
    </div>

    <!-- Configured Registries -->
    <div class="reg-subcard">
      <div class="reg-subheader">
        <span class="reg-subtitle">
          {t("settings.registries.accounts_heading", { default: "Configured Registries" })}
        </span>
        <button
          type="button"
          class="btn btn-ghost"
          disabled={loading}
          onclick={() => void refreshAll()}
        >
          <Icon name="Refresh" size={14} />
          {t("settings.registries.refresh", { default: "Refresh" })}
        </button>
      </div>

      {#if accounts.length === 0}
        <div class="reg-muted">
          {t("settings.registries.accounts_empty", {
            default: "No OCI registry logins saved yet.",
          })}
        </div>
      {:else}
        <div class="reg-list">
          {#each accounts as acc (acc.server)}
            <div class="reg-row" data-testid={`registry-row-${acc.server}`}>
              <div class="reg-row-info">
                <code class="reg-mono">{acc.server}</code>
                {#if acc.username}
                  <span class="reg-muted">{acc.username}</span>
                {/if}
                {#if acc.storedInKeychain}
                  <span class="badge badge-running">
                    {t("settings.registries.keychain_badge", { default: "Keychain" })}
                  </span>
                {/if}
              </div>
              <button
                type="button"
                class="btn btn-danger"
                disabled={savingAuth}
                onclick={() => void handleLogout(acc.server)}
              >
                {t("settings.registries.logout_btn", { default: "Log out" })}
              </button>
            </div>
          {/each}
        </div>
      {/if}
    </div>

    <!-- Registry Proxy Mode -->
    <div class="reg-subcard">
      <div class="reg-subheader">
        <span class="reg-subtitle">
          {t("settings.registries.proxy_heading", { default: "Registry Proxy Mode" })}
        </span>
      </div>

      <div class="reg-mode-pills" role="group" aria-label={t("settings.registries.proxy_heading", { default: "Registry Proxy Mode" })}>
        {#each ["inherited", "direct", "manual"] as mode (mode)}
          <button
            type="button"
            class="btn {proxyMode === mode ? 'btn-primary' : 'btn-ghost'}"
            aria-pressed={proxyMode === mode}
            onclick={() => (proxyMode = mode as "inherited" | "direct" | "manual")}
          >
            {mode === "inherited"
              ? t("settings.registries.mode_inherited", { default: "Inherited (Host Env)" })
              : mode === "direct"
                ? t("settings.registries.mode_direct", { default: "Direct (Bypass Proxy)" })
                : t("settings.registries.mode_manual", { default: "Manual" })}
          </button>
        {/each}
      </div>

      {#if proxyMode === "manual"}
        <div class="reg-grid">
          <label class="reg-field">
            <span class="reg-label">HTTP_PROXY</span>
            <input
              type="text"
              class="input"
              placeholder="http://127.0.0.1:7890"
              bind:value={httpProxyInput}
            />
          </label>
          <label class="reg-field">
            <span class="reg-label">HTTPS_PROXY</span>
            <input
              type="text"
              class="input"
              placeholder="https://proxy.local:8443"
              bind:value={httpsProxyInput}
            />
          </label>
          <label class="reg-field reg-field-wide">
            <span class="reg-label">NO_PROXY</span>
            <input
              type="text"
              class="input"
              placeholder="localhost,127.0.0.1,.local"
              bind:value={noProxyInput}
            />
          </label>
        </div>
      {/if}

      {#if proxyError}
        <div class="reg-error" role="alert">{proxyError}</div>
      {/if}

      <div class="reg-actions-end">
        <button
          type="button"
          class="btn btn-primary"
          disabled={savingProxy}
          onclick={() => void handleSaveProxy()}
        >
          {savingProxy
            ? t("settings.registries.saving_proxy", { default: "Saving…" })
            : t("settings.registries.save_proxy_btn", { default: "Save Proxy" })}
        </button>
      </div>
    </div>
  </div>
</SettingsSection>

<style>
  .reg-body,
  .reg-list {
    display: flex;
    flex-direction: column;
    gap: 12px;
  }

  .reg-subcard {
    padding: 12px;
    border-radius: var(--radius-md);
    background: var(--bg-primary);
    border: 1px solid var(--border-subtle);
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  .reg-subheader {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    flex-wrap: wrap;
  }

  .reg-subtitle {
    font-size: var(--text-sm);
    font-weight: 600;
    color: var(--text-primary);
  }

  .reg-grid {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(200px, 1fr));
    gap: 10px;
  }

  .reg-field {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .reg-field-wide {
    grid-column: 1 / -1;
  }

  .reg-label {
    font-size: var(--text-xs);
    color: var(--text-secondary);
  }

  .reg-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    padding: 8px 10px;
    border-radius: var(--radius-sm);
    background: var(--bg-secondary);
    border: 1px solid var(--border-subtle);
  }

  .reg-row-info,
  .reg-mode-pills {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }

  .reg-actions-end {
    display: flex;
    justify-content: flex-end;
  }

  .reg-mono {
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    color: var(--text-primary);
  }

  .reg-muted {
    font-size: var(--text-xs);
    color: var(--text-muted);
  }

  .reg-error {
    font-size: var(--text-xs);
    color: var(--accent-red);
  }
</style>
