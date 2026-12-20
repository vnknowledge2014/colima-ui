<script lang="ts">
  /* global __APP_VERSION__:readonly */
  import { gapApi, type ReleaseUpdateCheck } from "../../lib/api/gap";
  import { isRunningInTauri } from "../../lib/env";
  import { globalToast } from "../../lib/globalToast";
  import { openExternal, REPO_URL } from "../../lib/external-links";
  import { t } from "../../lib/i18n.svelte";
  import Icon from "../Icon.svelte";
  import SettingsSection from "./SettingsSection.svelte";

  const inApp = isRunningInTauri();
  const RELEASES_URL = `${REPO_URL}/releases`;
  const appVersion = typeof __APP_VERSION__ === "string" ? __APP_VERSION__ : "0.0.0";

  let checking = $state(false);
  let installing = $state(false);
  let upToDate = $state(false);
  let signedUpdate = $state<{ version: string; notes: string } | null>(null);
  let releaseCheck = $state<ReleaseUpdateCheck | null>(null);
  let checkError = $state<string | null>(null);
  // Kept so we can install a verified signed release when available.
  let pending: { version: string; body?: string; downloadAndInstall: () => Promise<void> } | null = null;

  const isNetworkError = $derived(
    checkError !== null &&
      /error sending request|connection refused|timed out|dns|network|proxy|certificate|tls/i.test(checkError),
  );

  function isManifestMissingMessage(message: string): boolean {
    return /valid release json|\b404\b|not found/i.test(message);
  }

  function isNetworkMessage(message: string): boolean {
    return /error sending request|connection refused|timed out|dns|network|proxy|certificate|tls/i.test(message);
  }

  async function checkViaGitHubReleases() {
    const res = await gapApi.checkReleaseUpdate();
    releaseCheck = res;
    if (res.updateAvailable) {
      upToDate = false;
    } else {
      upToDate = true;
    }
  }

  async function check() {
    checking = true;
    upToDate = false;
    signedUpdate = null;
    releaseCheck = null;
    checkError = null;
    pending = null;
    try {
      if (!inApp) {
        await checkViaGitHubReleases();
        return;
      }

      const { check: tauriCheck } = await import("@tauri-apps/plugin-updater");
      const update = await tauriCheck();
      if (update) {
        pending = update;
        signedUpdate = { version: update.version, notes: update.body ?? "" };
      } else {
        upToDate = true;
      }
    } catch (e) {
      const msg = String(e);
      if (inApp && !isNetworkMessage(msg) && isManifestMissingMessage(msg)) {
        try {
          await checkViaGitHubReleases();
          return;
        } catch (fallbackErr) {
          checkError = String(fallbackErr);
          globalToast(
            "error",
            t("updates.check_failed", { default: "Could not check for updates." }) + " " + String(fallbackErr),
          );
          return;
        }
      }
      // Offline, proxy error, or signature failure — report clearly without claiming up-to-date.
      checkError = msg;
      globalToast(
        "error",
        t("updates.check_failed", { default: "Could not check for updates." }) + " " + msg,
      );
    } finally {
      checking = false;
    }
  }

  async function install() {
    if (!pending) return;
    installing = true;
    try {
      await pending.downloadAndInstall();
      globalToast("success", t("updates.installed", { default: "Update installed. Restart ColimaUI to finish." }));
    } catch (e) {
      globalToast("error", String(e));
    } finally {
      installing = false;
    }
  }
</script>

<SettingsSection
  title={t("updates.title", { default: "Updates" })}
  description={inApp
    ? t("updates.desc", {
        default:
          "Check for a newer signed build or fall back automatically to GitHub Releases when latest.json is unavailable.",
      })
    : t("updates.browser_github_desc", {
        default:
          "Checks the latest ColimaUI release on GitHub Releases. In-app auto-install is available in the desktop app.",
      })}
>
  <div class="updates-toolbar">
    <button class="btn btn-ghost" disabled={checking || installing} onclick={check}>
      <Icon name="Refresh" size={14} />
      {checking
        ? t("updates.checking", { default: "Checking…" })
        : t("updates.check", { default: "Check for updates" })}
    </button>
    <span class="badge updates-ver-badge">v{appVersion}</span>
    <button
      type="button"
      class="btn btn-ghost"
      onclick={() => void openExternal(RELEASES_URL)}
    >
      {t("updates.open_releases", { default: "Open GitHub Releases" })}
    </button>
  </div>

  {#if signedUpdate}
    <div class="card updates-card updates-available">
      <div class="updates-heading updates-accent">
        {t("updates.new_signed_version", {
          default: "New signed version: v{version}",
          version: signedUpdate.version,
        })}
      </div>
      {#if signedUpdate.notes}
        <pre class="updates-notes">{signedUpdate.notes}</pre>
      {/if}
      <button class="btn btn-primary updates-action" disabled={installing} onclick={install}>
        {installing
          ? t("updates.installing", { default: "Installing…" })
          : t("updates.install", { default: "Download & install" })}
      </button>
    </div>
  {:else if releaseCheck && releaseCheck.updateAvailable}
    <div class="card updates-card updates-available">
      <div class="updates-heading updates-accent">
        {t("updates.new_release_github", {
          default: "Update available: v{version}",
          version: releaseCheck.latestVersion,
        })}
      </div>
      <div class="updates-meta">
        {t("updates.github_manual_hint", {
          default:
            "Found via GitHub Releases. Signed in-app manifest (latest.json) is not published for this release yet, so download manually from GitHub.",
        })}
      </div>
      {#if releaseCheck.releaseNotes}
        <pre class="updates-notes">{releaseCheck.releaseNotes}</pre>
      {/if}
      <button
        type="button"
        class="btn btn-primary updates-action"
        onclick={() => void openExternal(releaseCheck?.releaseUrl ?? RELEASES_URL)}
      >
        {t("updates.download_github", { default: "Download from GitHub Releases" })}
      </button>
    </div>
  {:else if upToDate}
    <div class="card updates-card updates-ok">
      <div class="updates-heading updates-ok-text">
        <Icon name="Check" size={14} />
        {t("updates.up_to_date_version", {
          default: "You are on the latest version (v{version}).",
          version: releaseCheck?.currentVersion ?? appVersion,
        })}
      </div>
      {#if releaseCheck}
        <div class="updates-meta">
          {#if releaseCheck.noPublishedRelease}
            {t("updates.no_published_release", {
              default: "Checked via GitHub Releases — no newer release tag is published yet.",
            })}
          {:else}
            {t("updates.checked_via_github", {
              default: "Checked via GitHub Releases (latest tag: v{version}).",
              version: releaseCheck.latestVersion,
            })}
          {/if}
        </div>
      {/if}
    </div>
  {:else if checkError}
    <div class="card updates-card updates-err">
      <div class="updates-heading updates-err-text">
        {t("updates.check_failed", { default: "Could not check for updates." })}
      </div>
      <div class="updates-err-detail">{checkError}</div>
      {#if isNetworkError}
        <div class="updates-meta">
          {t("updates.network_hint", {
            default:
              "Could not reach GitHub. Check your internet connection or proxy settings (HTTPS_PROXY / SSL_CERT_FILE), or download releases manually on GitHub.",
          })}
        </div>
      {/if}
    </div>
  {/if}
</SettingsSection>

<style>
  .updates-toolbar {
    display: flex;
    align-items: center;
    gap: 10px;
    flex-wrap: wrap;
  }

  .updates-ver-badge {
    font-family: var(--font-mono);
    background: var(--bg-secondary);
    color: var(--accent-blue);
    border: 1px solid var(--border-accent);
    text-transform: none;
  }

  .updates-card {
    margin-top: 12px;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .updates-available {
    border-color: var(--accent-blue);
  }

  .updates-ok {
    border-color: var(--accent-green);
  }

  .updates-err {
    border-color: var(--accent-yellow);
  }

  .updates-heading {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-weight: 600;
    font-size: var(--text-sm);
  }

  .updates-accent {
    color: var(--accent-blue);
  }

  .updates-ok-text {
    color: var(--accent-green);
  }

  .updates-err-text {
    color: var(--accent-yellow);
  }

  .updates-err-detail {
    font-size: var(--text-xs);
    color: var(--text-secondary);
    word-break: break-word;
  }

  .updates-meta {
    font-size: var(--text-xs);
    color: var(--text-muted);
  }

  .updates-notes {
    font-size: var(--text-xs);
    white-space: pre-wrap;
    color: var(--text-secondary);
    margin: 0;
    max-height: 180px;
    overflow-y: auto;
  }

  .updates-action {
    align-self: flex-start;
  }
</style>
