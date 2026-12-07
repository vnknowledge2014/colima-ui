<script lang="ts">
  /* global __APP_VERSION__:readonly */
  import { onMount } from "svelte";
  import * as api from "../lib/api";
  import { type SystemInfo } from "../lib/api";
  import type { TlsTrustSummary, tlsTrustApi as tlsTrustApiType } from "../lib/api/secrets";
  import { setLanguage, getLanguage, t } from "../lib/i18n.svelte";
  import { dashboardState, uiState } from "../store.svelte";
  import AIPanelSettings from "../components/settings/AIPanelSettings.svelte";
  import GraphProtocolSection from "../components/settings/GraphProtocolSection.svelte";
  import PrivacySettings from "../components/settings/PrivacySettings.svelte";
  import SettingsSection from "../components/settings/SettingsSection.svelte";
  import UpdateSettings from "../components/settings/UpdateSettings.svelte";
  import ResourceSaverSettings from "../components/settings/ResourceSaverSettings.svelte";
  import TraySettings from "../components/settings/TraySettings.svelte";
  import NotificationSettings from "../components/settings/NotificationSettings.svelte";
  import EngineMigrationModal from "../components/migration/EngineMigrationModal.svelte";
  import SelfHealing from "./settings/SelfHealing.svelte";
  import ColimaConfig from "./settings/ColimaConfig.svelte";

  let { systemInfo }: { systemInfo: SystemInfo | null } = $props();
  let showMigrationModal = $state(false);
  let tlsSummary = $state<TlsTrustSummary | null>(null);
  let tlsLoading = $state(false);
  let tlsError = $state<string | null>(null);

  function getTlsTrustApi(): typeof tlsTrustApiType | undefined {
    try {
      return (api as { tlsTrustApi?: typeof tlsTrustApiType }).tlsTrustApi;
    } catch {
      return undefined;
    }
  }

  async function refreshTlsTrustSummary() {
    const tlsApi = getTlsTrustApi();
    if (typeof tlsApi?.getStatus !== "function") return;
    tlsLoading = true;
    tlsError = null;
    try {
      const res = await tlsApi.getStatus();
      if (res && typeof res.totalRoots === "number") {
        tlsSummary = res;
      }
    } catch (e) {
      tlsError = String(e);
    } finally {
      tlsLoading = false;
    }
  }

  onMount(() => {
    void refreshTlsTrustSummary();
  });

  // Fix: use version string presence as fallback for installed status in case backend boolean is unreliable
  const deps = $derived([
    { name: "Colima", desc: "Container runtime manager", installed: systemInfo?.colima_installed === true || !!(systemInfo?.colima_version), version: systemInfo?.colima_version },
    { name: "Docker", desc: "Container engine client", installed: systemInfo?.docker_installed === true || !!(systemInfo?.docker_version), version: systemInfo?.docker_version },
    { name: "Lima", desc: "Linux virtual machine manager", installed: systemInfo?.lima_installed === true || !!(systemInfo?.lima_version), version: systemInfo?.lima_version },
  ]);
</script>

<div class="content-header" data-tauri-drag-region>
  <div>
    <h1>{t('settings.title', { default: 'Settings' })}</h1>
    <div class="content-header-subtitle">{t('settings.subtitle', { default: 'Configure ColimaUI, AI behavior, and resources' })}</div>
  </div>
</div>

<div class="content-body">
  <div style="max-width: 800px; padding-bottom: 60px;">
  
    <!-- Appearance Settings -->
    <SettingsSection title={t('settings.appearance', { default: 'Appearance' })} icon="Settings">
      <div style="display: flex; flex-direction: column; gap: 16px;">
        <div style="display: flex; justify-content: space-between; align-items: center;">
          <div>
            <div style="font-weight: 500;">{t('settings.language', { default: 'Language' })}</div>
            <div style="font-size: var(--text-sm); color: var(--text-secondary); margin-top: 2px;">{t('settings.language_desc', { default: 'Change the application language' })}</div>
          </div>
          <select class="input select" style="width: 200px;" value={getLanguage()} onchange={(e) => {
            setLanguage(e.currentTarget.value);
          }}>
            <option value="en">English</option>
            <option value="vi">Tiếng Việt</option>
            <option value="zh">中文</option>
            <option value="ja">日本語</option>
          </select>
        </div>
      </div>
    </SettingsSection>

  <!-- System Dependencies -->
  <SettingsSection title="System Dependencies">
    <div style="display: flex; flex-direction: column; gap: 0;">
      {#each deps as dep, i (dep.name)}
        <div style="display: flex; justify-content: space-between; align-items: center; gap: 12px; flex-wrap: wrap; padding: 12px 0; border-bottom: {i < deps.length - 1 ? '1px solid var(--border-subtle)' : 'none'};">
          <div style="min-width: 140px; flex: 1;">
            <div style="font-weight: 500;">{dep.name}</div>
            <div style="font-size: var(--text-xs); color: var(--text-muted);">{dep.desc}</div>
          </div>
          <div style="text-align: right; max-width: 100%; min-width: 0;">
            <span class="badge {dep.installed ? 'badge-running' : 'badge-stopped'}">
              {dep.installed ? "INSTALLED" : "NOT FOUND"}
            </span>
            {#if dep.version}
              {@const verLine = dep.version.split("\n")[0]}
              <div style="font-size: var(--text-xs); color: var(--text-muted); font-family: var(--font-mono); margin-top: 4px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; max-width: 340px;" title={verLine}>
                {verLine}
              </div>
            {/if}
          </div>
        </div>
      {/each}
    </div>
  </SettingsSection>

  <ColimaConfig />

  <SettingsSection title={t('settings.migration_domains_title', { default: 'Migration & Local Domains' })}>
    <div style="display: flex; flex-direction: column; gap: 16px;">
      <div style="display: flex; justify-content: space-between; align-items: center; gap: 16px; flex-wrap: wrap;">
        <div style="flex: 1; min-width: 240px;">
          <div style="font-weight: 500;">{t('settings.engine_migration_title', { default: 'Import from External Engine' })}</div>
          <div style="font-size: var(--text-sm); color: var(--text-secondary); margin-top: 2px;">
            {t('settings.engine_migration_desc', { default: 'Migrate images and read-only volumes with preserved uid/gid from Docker Desktop, OrbStack, Podman, or Rancher Desktop.' })}
          </div>
        </div>
        <button type="button" class="btn btn-primary" onclick={() => (showMigrationModal = true)}>
          {t('settings.open_migration_wizard', { default: 'Open Migration Wizard' })}
        </button>
      </div>

      <div style="border-top: 1px solid var(--border-subtle); padding-top: 16px; display: flex; justify-content: space-between; align-items: center; gap: 16px; flex-wrap: wrap;">
        <div style="flex: 1; min-width: 240px;">
          <div style="font-weight: 500;">{t('settings.local_domains_title', { default: 'Local Domains (*.colima.localhost)' })}</div>
          <div style="font-size: var(--text-sm); color: var(--text-secondary); margin-top: 2px;">
            {t('settings.local_domains_desc', { default: 'Manage the local reverse proxy, automatic port-yield (step_aside), and constrained Root CA.' })}
          </div>
        </div>
        <button type="button" class="btn btn-ghost" onclick={() => (uiState.currentPage = 'networks')}>
          {t('settings.open_local_domains', { default: 'Open Local Domains' })}
        </button>
      </div>
    </div>
  </SettingsSection>

  <TraySettings />

  <NotificationSettings />
  <SelfHealing />
  <ResourceSaverSettings />
  <AIPanelSettings />
  <GraphProtocolSection />
  <SettingsSection title={t('settings.tls_trust_title', { default: 'TLS Trust Store' })}>
    <div style="display: flex; flex-direction: column; gap: 12px;">
      <div style="display: flex; justify-content: space-between; align-items: center; gap: 12px; flex-wrap: wrap;">
        <div style="flex: 1; min-width: 220px;">
          <div style="font-size: var(--text-sm); color: var(--text-secondary);">
            {t('settings.tls_trust_desc', { default: 'Merged OS Keychain roots, compiled Mozilla WebPKI roots, and optional SSL_CERT_FILE / REQUESTS_CA_BUNDLE PEM certificates.' })}
          </div>
        </div>
        <button type="button" class="btn btn-ghost" onclick={refreshTlsTrustSummary} disabled={tlsLoading}>
          {tlsLoading ? t('settings.tls_trust_refreshing', { default: 'Refreshing…' }) : t('settings.tls_trust_refresh', { default: 'Refresh' })}
        </button>
      </div>
      {#if tlsError}
        <div style="font-size: var(--text-xs); color: var(--accent-red);">{tlsError}</div>
      {:else if tlsSummary}
        <div style="display: grid; grid-template-columns: repeat(auto-fit, minmax(150px, 1fr)); gap: 10px;">
          <div style="padding: 10px 12px; border-radius: var(--radius-md); background: var(--bg-primary); border: 1px solid var(--border-subtle);">
            <div style="font-size: var(--text-xs); color: var(--text-muted);">{t('settings.tls_total_roots', { default: 'Total Trusted Roots' })}</div>
            <div style="font-size: var(--text-lg); font-weight: 600; font-family: var(--font-mono); color: var(--text-primary);">{tlsSummary.totalRoots}</div>
          </div>
          <div style="padding: 10px 12px; border-radius: var(--radius-md); background: var(--bg-primary); border: 1px solid var(--border-subtle);">
            <div style="font-size: var(--text-xs); color: var(--text-muted);">{t('settings.tls_os_roots', { default: 'OS Keychain Roots' })}</div>
            <div style="font-size: var(--text-lg); font-weight: 600; font-family: var(--font-mono); color: var(--accent-green);">{tlsSummary.osRootsLoaded}</div>
          </div>
          <div style="padding: 10px 12px; border-radius: var(--radius-md); background: var(--bg-primary); border: 1px solid var(--border-subtle);">
            <div style="font-size: var(--text-xs); color: var(--text-muted);">{t('settings.tls_mozilla_roots', { default: 'Mozilla WebPKI Roots' })}</div>
            <div style="font-size: var(--text-lg); font-weight: 600; font-family: var(--font-mono); color: var(--accent-blue);">{tlsSummary.mozillaRootsLoaded}</div>
          </div>
          <div style="padding: 10px 12px; border-radius: var(--radius-md); background: var(--bg-primary); border: 1px solid var(--border-subtle);">
            <div style="font-size: var(--text-xs); color: var(--text-muted);">{t('settings.tls_custom_roots', { default: 'Custom Env CA Roots' })}</div>
            <div style="font-size: var(--text-lg); font-weight: 600; font-family: var(--font-mono); color: var(--text-primary);">{tlsSummary.customEnvRootsLoaded}</div>
            {#if tlsSummary.customCaEnvVar}
              <div style="font-size: var(--text-xs); color: var(--text-muted); font-family: var(--font-mono);">{tlsSummary.customCaEnvVar}</div>
            {/if}
          </div>
        </div>
        {#if tlsSummary.osErrors.length > 0}
          <div style="font-size: var(--text-xs); color: var(--accent-yellow);">
            {t('settings.tls_os_warnings', { default: 'OS store warnings:' })} {tlsSummary.osErrors.join('; ')}
          </div>
        {/if}
      {:else}
        <div style="font-size: var(--text-xs); color: var(--text-muted);">
          {t('settings.tls_trust_unavailable', { default: 'TLS trust store summary unavailable.' })}
        </div>
      {/if}
    </div>
  </SettingsSection>
  <PrivacySettings />
  <UpdateSettings />

  <!-- About -->
  <SettingsSection title="About ColimaUI">
    <p style="font-size: var(--text-sm); color: var(--text-secondary); line-height: 1.7; margin: 0;">
      ColimaUI is a cross-platform graphical interface for managing Colima instances,
      Docker containers, Kubernetes clusters, and Linux VMs. Built with Tauri v2 and Svelte 5.
    </p>
    <div style="margin-top: 16px; display: flex; gap: 12px; flex-wrap: wrap;">
      <!-- Each tint is mixed from the colour it sits next to, so text and
           background can never come from two different palettes. Svelte's
           orange is a brand colour and stays a literal. -->
      <span class="badge" style="background: color-mix(in srgb, var(--accent-blue) 12%, transparent); color: var(--accent-blue);">v{__APP_VERSION__}</span>
      <span class="badge" style="background: color-mix(in srgb, var(--accent-purple) 12%, transparent); color: var(--accent-purple);">Tauri v2</span>
      <span class="badge" style="background: color-mix(in srgb, #ff3e00 12%, transparent); color: #ff3e00;">Svelte 5</span>
      <span class="badge" style="background: color-mix(in srgb, var(--accent-green) 12%, transparent); color: var(--accent-green);">Rust</span>
    </div>
  </SettingsSection>

  <!-- Third-party notices. EPL-2.0 obliges us to name the component, state the
       licence, and point at the source we redistribute. -->
  <SettingsSection title="Open Source Licenses">
    <p style="font-size: var(--text-sm); color: var(--text-secondary); line-height: 1.7; margin: 0;">
      ColimaUI bundles third-party components. Their licenses apply to those components only.
    </p>
    <ul style="font-size: var(--text-sm); color: var(--text-secondary); line-height: 1.8; margin: 12px 0 0; padding-left: 18px;">
      <li>
        <strong>ELK (elkjs)</strong> — graph layout for the Topology view.
        Eclipse Public License 2.0 —
        <a href="https://github.com/kieler/elkjs" target="_blank" rel="noreferrer noopener">github.com/kieler/elkjs</a>
      </li>
      <li>
        <strong>xterm.js</strong> — terminal emulator. MIT License —
        <a href="https://github.com/xtermjs/xterm.js" target="_blank" rel="noreferrer noopener">github.com/xtermjs/xterm.js</a>
      </li>
    </ul>
  </SettingsSection>
  </div>
</div>

<EngineMigrationModal
  open={showMigrationModal}
  availableProfiles={dashboardState.colimaInstances.map((i) => i.name)}
  onClose={() => (showMigrationModal = false)}
/>
