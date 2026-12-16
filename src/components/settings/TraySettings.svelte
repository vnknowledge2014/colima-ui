<script lang="ts">
  import { setAppSetting, getAppSetting } from "../../lib/settingsStore.svelte";
  import { isTauri } from "../../lib/api/client";
  import SettingsSection from "./SettingsSection.svelte";

  // Absent means "not configured yet", and the Rust side defaults to showing
  // the tray — so only an explicit "false" turns it off.
  let showTray = $state(getAppSetting("colimaui_show_tray") !== "false");
  let touched = $state(false);

  $effect(() => {
    // Skip the first run so merely opening Settings does not write the value.
    if (!touched) return;
    setAppSetting("colimaui_show_tray", String(showTray));
  });
</script>

{#if isTauri()}
  <SettingsSection
    title="Menu Bar"
    description="Show instance status in the menu bar and start or stop instances without opening the window."
  >
    <label class="checkbox-label">
      <input
        type="checkbox"
        class="checkbox"
        bind:checked={showTray}
        onchange={() => touched = true}
      />
      <span>Show menu bar icon</span>
    </label>
    <p class="checkbox-hint">
      Takes effect the next time ColimaUI starts.
    </p>
  </SettingsSection>
{/if}
