<script lang="ts">
  /* global __APP_VERSION__:readonly */
  import { onMount } from "svelte";
  import * as api from "../lib/api";
  import { type SystemInfo } from "../lib/api";
  import type { TlsTrustSummary, tlsTrustApi as tlsTrustApiType } from "../lib/api/secrets";
  import { setLanguage, getLanguage, t } from "../lib/i18n.svelte";
  import { dashboardState, uiState } from "../store.svelte";
  import AIPanelSettings from "../components/settings/AIPanelSettings.svelte";
  import CliInstallerSection from "../components/settings/CliInstallerSection.svelte";
  import ExtensionsSettings from "../components/settings/ExtensionsSettings.svelte";
  import GraphProtocolSection from "../components/settings/GraphProtocolSection.svelte";
  import PrivacySettings from "../components/settings/PrivacySettings.svelte";
  import RegistrySettings from "../components/settings/RegistrySettings.svelte";
  import SettingsSearchBar from "../components/settings/SettingsSearchBar.svelte";
  import SettingsSection from "../components/settings/SettingsSection.svelte";
  import System1DecisionSection from "../components/settings/System1DecisionSection.svelte";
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
  let highlightedSection = $state<string | null>(null);
  let activeTocSection = $state<string>("appearance");
  let highlightTimer: ReturnType<typeof setTimeout> | undefined;

  function jumpToSection(id: string) {
    activeTocSection = id;
    highlightedSection = id;
    if (highlightTimer) clearTimeout(highlightTimer);
    highlightTimer = setTimeout(() => {
      highlightedSection = null;
    }, 2000);
    if (typeof document !== "undefined") {
      const targetEl = document.getElementById(`settings-${id}`);
      targetEl?.scrollIntoView({ behavior: "smooth", block: "start" });
      targetEl?.focus({ preventScroll: true });
    }
  }

  $effect(() => {
    const target = uiState.settingsSection;
    if (target) {
      uiState.settingsSection = null;
      jumpToSection(target);
    }
  });

  const searchableSections = $derived([
    {
      id: "appearance",
      title: t("settings.appearance", { default: "Appearance" }),
      keywords: ["language", "ngôn ngữ", "言語", "语言", "theme", "appearance"],
    },
    {
      id: "dependencies",
      title: t("settings.deps_title", { default: "System Dependencies" }),
      keywords: ["colima", "docker", "lima", "binary", "dependencies", "phụ thuộc", "依存"],
    },
    {
      id: "colima-config",
      title: t("settings.colima_config_title", { default: "Colima Configuration" }),
      keywords: ["cpu", "ram", "memory", "disk", "vm", "vz", "qemu", "rosetta", "cấu hình"],
    },
    {
      id: "cli-installer",
      title: t("settings.cli.title", { default: "Terminal CLI (cui)" }),
      keywords: ["cli", "cui", "symlink", "/usr/local/bin", "path", "apptranslocation", "cài đặt cli"],
    },
    {
      id: "registries",
      title: t("settings.registries.title", { default: "Container Registries & Proxy" }),
      keywords: ["registry", "registries", "login", "keychain", "ghcr", "ecr", "proxy", "http_proxy", "no_proxy", "đăng nhập"],
    },
    {
      id: "migration-domains",
      title: t("settings.migration_domains_title", { default: "Migration & Local Domains" }),
      keywords: ["import", "migration", "orbstack", "podman", "rancher", "domains", ".colima.localhost", "dns"],
    },
    {
      id: "tray",
      title: t("settings.tray_title", { default: "Menu Bar & Tray" }),
      keywords: ["tray", "menubar", "autostart", "khay hệ thống", "メニューバー"],
    },
    {
      id: "notifications",
      title: t("settings.notifications_title", { default: "Notifications" }),
      keywords: ["notification", "alert", "thông báo", "通知"],
    },
    {
      id: "self-healing",
      title: t("settings.self_heal_title", { default: "Self-Healing" }),
      keywords: ["self-heal", "recovery", "auto repair", "tự phục hồi", "自動修復"],
    },
    {
      id: "resource-saver",
      title: t("settings.resource_saver_title", { default: "Resource Saver" }),
      keywords: ["resource saver", "auto pause", "idle", "tiết kiệm", "省リソース"],
    },
    {
      id: "ai-panel",
      title: t("settings.ai_panel_title", { default: "AI Assistant" }),
      keywords: ["ai", "ollama", "anthropic", "openai", "gemini", "model", "keychain", "assistant"],
    },
    {
      id: "system1-decision",
      title: t("settings.system1_title", { default: "System-1 Decision Engine" }),
      keywords: ["system-1", "system1", "decide", "decision", "laya", "laya_candle", "jev", "gemini", "noul", "choice", "score", "zero tokens", "router"],
    },
    {
      id: "graphprotocol",
      title: t("gap.section_title", { default: "GraphProtocol (GAP v1.5.1)" }),
      keywords: ["graphprotocol", "gap", "mcp", "a2a", "ag-ui", "pqc", "ml-dsa-65", "uds", "hub.sock", "lan", "qr", "responsecache", "snapshotcache", "operationcache", "gapb", "lmax", "cua", "browser", "computer", "webmcp", "axtree", "kill switch", "router", "system-1"],
    },
    {
      id: "extensions",
      title: t("settings.extensions.title", { default: "Declarative Extensions" }),
      keywords: ["extension", "extensions", "plugin", "manifest", "declarative", "pack", "tiện ích"],
    },
    {
      id: "tls-trust",
      title: t("settings.tls_trust_title", { default: "TLS Trust Store" }),
      keywords: ["tls", "ssl", "certificate", "ca", "ssl_cert_file", "roots", "keychain", "chứng chỉ"],
    },
    {
      id: "privacy",
      title: t("settings.privacy_title", { default: "Privacy & Telemetry" }),
      keywords: ["privacy", "telemetry", "analytics", "riêng tư", "プライバシー"],
    },
    {
      id: "updates",
      title: t("settings.updates_title", { default: "Updates" }),
      keywords: ["update", "updater", "version", "cập nhật", "アップデート"],
    },
    {
      id: "about",
      title: t("settings.about_title", { default: "About ColimaUI" }),
      keywords: ["about", "version", "tauri", "svelte", "rust", "giới thiệu", "ライセンス"],
    },
  ]);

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
    if (typeof window === "undefined") return;
    const supportsScrollTargetGroup =
      typeof CSS !== "undefined" &&
      typeof CSS.supports === "function" &&
      CSS.supports("scroll-target-group: auto");
    let observer: IntersectionObserver | null = null;
    if (!supportsScrollTargetGroup && typeof IntersectionObserver !== "undefined") {
      observer = new IntersectionObserver(
        (entries) => {
          for (const entry of entries) {
            if (entry.isIntersecting) {
              const id = entry.target.getAttribute("id") ?? "";
              if (id.startsWith("settings-")) {
                activeTocSection = id.slice("settings-".length);
              }
            }
          }
        },
        { rootMargin: "-25% 0px -60% 0px", threshold: 0 },
      );
      for (const sec of searchableSections) {
        const el = document.getElementById(`settings-${sec.id}`);
        if (el) observer.observe(el);
      }
    }
    const syncAria = () => {
      if (!supportsScrollTargetGroup) return;
      const current = document.querySelector(".settings-toc a:target-current");
      const href = current?.getAttribute("href") ?? "";
      if (href.startsWith("#settings-")) {
        activeTocSection = href.slice("#settings-".length);
      }
    };
    if (supportsScrollTargetGroup) {
      document.addEventListener("scrollend", syncAria, true);
    }
    return () => {
      observer?.disconnect();
      if (supportsScrollTargetGroup) {
        document.removeEventListener("scrollend", syncAria, true);
      }
      if (highlightTimer) clearTimeout(highlightTimer);
    };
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

<div class="content-body settings-scroll-root">
  <div class="settings-layout">
    <nav
      class="settings-toc"
      aria-label={t("settings.nav_label", { default: "Settings sections" })}
    >
      {#each searchableSections as sec (sec.id)}
        <a
          href={`#settings-${sec.id}`}
          class="settings-toc-link"
          class:target-current={activeTocSection === sec.id}
          aria-current={activeTocSection === sec.id ? "true" : undefined}
          onclick={(e) => {
            e.preventDefault();
            jumpToSection(sec.id);
          }}
        >
          {sec.title}
        </a>
      {/each}
    </nav>

    <div class="settings-main">
      <SettingsSearchBar sections={searchableSections} onSelect={jumpToSection} />

      <!-- Appearance Settings -->
      <div id="settings-appearance" tabindex="-1" class:settings-highlight={highlightedSection === "appearance"}>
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
    </div>

  <!-- System Dependencies -->
  <div id="settings-dependencies" tabindex="-1" class:settings-highlight={highlightedSection === "dependencies"}>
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
  </div>

  <div id="settings-colima-config" tabindex="-1" class:settings-highlight={highlightedSection === "colima-config"}>
    <ColimaConfig />
  </div>

  <div id="settings-cli-installer" tabindex="-1" class:settings-highlight={highlightedSection === "cli-installer"}>
    <CliInstallerSection />
  </div>

  <div id="settings-registries" tabindex="-1" class:settings-highlight={highlightedSection === "registries"}>
    <RegistrySettings />
  </div>

  <div id="settings-migration-domains" tabindex="-1" class:settings-highlight={highlightedSection === "migration-domains"}>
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
  </div>

  <div id="settings-tray" tabindex="-1" class:settings-highlight={highlightedSection === "tray"}>
    <TraySettings />
  </div>

  <div id="settings-notifications" tabindex="-1" class:settings-highlight={highlightedSection === "notifications"}>
    <NotificationSettings />
  </div>
  <div id="settings-self-healing" tabindex="-1" class:settings-highlight={highlightedSection === "self-healing"}>
    <SelfHealing />
  </div>
  <div id="settings-resource-saver" tabindex="-1" class:settings-highlight={highlightedSection === "resource-saver"}>
    <ResourceSaverSettings />
  </div>
  <div id="settings-ai-panel" tabindex="-1" class:settings-highlight={highlightedSection === "ai-panel"}>
    <AIPanelSettings />
  </div>
  <div id="settings-system1-decision" tabindex="-1" class:settings-highlight={highlightedSection === "system1-decision"}>
    <System1DecisionSection />
  </div>
  <div id="settings-graphprotocol" tabindex="-1" class:settings-highlight={highlightedSection === "graphprotocol"}>
    <GraphProtocolSection />
  </div>
  <div id="settings-extensions" tabindex="-1" class:settings-highlight={highlightedSection === "extensions"}>
    <ExtensionsSettings />
  </div>
  <div id="settings-tls-trust" tabindex="-1" class:settings-highlight={highlightedSection === "tls-trust"}>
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
  </div>
  <div id="settings-privacy" tabindex="-1" class:settings-highlight={highlightedSection === "privacy"}>
    <PrivacySettings />
  </div>
  <div id="settings-updates" tabindex="-1" class:settings-highlight={highlightedSection === "updates"}>
    <UpdateSettings />
  </div>

  <!-- About -->
  <div id="settings-about" tabindex="-1" class:settings-highlight={highlightedSection === "about"}>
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
      <span class="badge" style="background: color-mix(in srgb, var(--accent-purple) 12%, transparent); color: var(--accent-purple);">GAP v1.5.1</span>
    </div>
  </SettingsSection>
  </div>

  <!-- Third-party notices. EPL-2.0 obliges us to name the component, state the
       licence, and point at the source we redistribute. -->
  <div id="settings-licenses" tabindex="-1" class:settings-highlight={highlightedSection === "licenses"}>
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
  </div>
</div>

<EngineMigrationModal
  open={showMigrationModal}
  availableProfiles={dashboardState.colimaInstances.map((i) => i.name)}
  onClose={() => (showMigrationModal = false)}
/>

<style>
  .settings-scroll-root {
    container-type: inline-size;
    container-name: settings-pane;
  }

  .settings-layout {
    width: 100%;
    max-width: 920px;
    margin-inline: auto;
  }

  .settings-toc {
    display: none;
  }

  .settings-main {
    width: 100%;
    min-width: 0;
    padding-bottom: 60px;
  }

  @container settings-pane (min-width: 1020px) {
    .settings-layout {
      display: grid;
      grid-template-columns: 224px minmax(0, 1fr);
      gap: 24px;
      align-items: start;
      max-width: 1280px;
    }

    .settings-toc {
      display: flex;
      flex-direction: column;
      gap: 2px;
      position: sticky;
      top: 0;
      max-height: calc(100dvh - 120px);
      overflow-y: auto;
      scroll-target-group: auto;
      padding: 10px;
      border-radius: var(--radius-md);
      background: var(--bg-secondary);
      border: 1px solid var(--border-subtle);
    }

    .settings-toc-link {
      display: block;
      padding: 6px 10px;
      border-radius: var(--radius-sm);
      font-size: var(--text-xs);
      color: var(--text-secondary);
      text-decoration: none;
      border-left: 2px solid transparent;
      transition: background 0.15s ease, color 0.15s ease, border-color 0.15s ease;
    }

    .settings-toc-link:hover {
      background: var(--bg-primary);
      color: var(--text-primary);
    }

    .settings-toc-link:is(:target-current, .target-current) {
      color: var(--accent-blue);
      background: var(--bg-primary);
      border-left-color: var(--accent-blue);
      font-weight: 600;
    }

    .settings-main {
      max-width: 980px;
    }
  }

  .settings-highlight {
    border-radius: var(--radius-md);
    box-shadow: 0 0 0 2px var(--accent-blue);
    transition: box-shadow 0.2s ease;
  }
</style>
