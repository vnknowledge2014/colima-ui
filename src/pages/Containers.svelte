<script lang="ts">
  import { onMount } from "svelte";
  import * as api from "../lib/api";
  import {
    dockerApi,
    sysMethods,
    type DockerContainer,
    type StoppedDiagnosis,
    type QuickFixAction,
    type ImageNeedsReport,
  } from "../lib/api";
  import type {
    BindMountInfo,
    WatchBridgeStatus,
    ContainerFsEntry,
    ContainerFilePreview,
    ReadOnlyFsView,
    watchBridgeApi as watchBridgeApiType,
    containerFsApi as containerFsApiType,
  } from "../lib/api/watchFs";
  import { globalToast } from "../lib/globalToast";
  import { reportError } from "../lib/errorReporter";
  import { t } from "../lib/i18n.svelte";
  import * as Icons from "../components/Icons.svelte";
  import ActionOverflowMenu from "../components/ActionOverflowMenu.svelte";
  import { viewInTopology, consumeFocus } from "../lib/topology-link";

  import {
    dashboardState,
    dockerState,
    uiState,
    openSettingsSection,
    openTerminalSession,
    setEventCooldown,
    clearEventCooldown,
  } from "../store.svelte";
  import { aiState, pushAiMessage } from "../store/ai.svelte";
  import { newId } from "../lib/ids";
  import WhyStoppedCard from "../components/containers/WhyStoppedCard.svelte";
  import ImageNeedsFields from "../components/containers/ImageNeedsFields.svelte";
  import ContainerFsDrawer from "../components/containers/ContainerFsDrawer.svelte";
  import FileWatchBridgeCard from "../components/containers/FileWatchBridgeCard.svelte";
  import ContainerModeBar from "../components/containers/ContainerModeBar.svelte";
  import {
    getContainerModeBadges,
    scheduleAutoSaveCurrentMode,
    togglePinContainer,
  } from "../store/containerModes.svelte";
  import { refreshManual } from "../lib/dataPoller";
  import { blockingCapability, capabilityNotice } from "../store/capabilities.svelte";
  import { groupContainersByProject, type ContainerGroup } from "../lib/composeGrouping";
  import { withErrorReport } from "../lib/errorReporter";
  import { normalizeError, errorMessage } from "../lib/errors";
  import { columnResize } from "../lib/columnResize";
  import TransferDialog from "../components/transfer/TransferDialog.svelte";
  import ContextMenu from "../components/ContextMenu.svelte";
  import type { TransferMode } from "../lib/api/transfer";
  import { getAppSetting, setAppSetting } from "../lib/settingsStore.svelte";
  import { setVisibleInterval } from "../lib/visibleInterval";
  import { isTauri } from "../lib/api/client";

  let filter = $state<"all" | "running" | "stopped">("all");
  const containerFilters: ("all" | "running" | "stopped")[] = ["all", "running", "stopped"];
  const detailTabs: ("overview" | "logs" | "stats" | "exec" | "inspect")[] = ["overview", "logs", "stats", "exec", "inspect"];
  let searchTerm = $state("");
  /** Open copy dialog, carrying which container and which direction. */
  let transfer = $state<{ mode: TransferMode; containerId: string; label: string } | null>(null);
  let actionLoading = $state<string | null>(null);
  let rowErrors = $state<Record<string, string>>({});
  /** Overflow menu for a row: secondary and destructive actions live here so the
      inline cluster stays down to the lifecycle controls people reach for. */
  let rowMenu = $state<{ x: number; y: number; container: DockerContainer } | null>(null);

  function openContainerShell(c: DockerContainer) {
    if (!isTauri()) {
      globalToast(
        "info",
        t("containers.terminal_desktop_only", {
          default: "Interactive PTY terminal requires the ColimaUI Desktop app.",
        }),
      );
      return;
    }
    selectedContainerId = null;
    openTerminalSession({ kind: "dockerExec", container: c.Id, label: c.Names });
  }

  function rowMenuItems(c: DockerContainer) {
    const busy = !!actionLoading?.startsWith(c.Id);
    const desktop = isTauri();
    return [
      {
        label: t('containers.open_terminal', { default: 'Open terminal' }),
        icon: Icons.Terminal,
        disabled: busy || c.State !== 'running' || !desktop,
        action: () => openContainerShell(c),
      },
      {
        label: t('containers.restart', { default: 'Restart' }),
        icon: Icons.Refresh,
        disabled: busy,
        action: () => handleAction(c.Id, c.Names, 'restart'),
      },
      {
        label: t('containers.copy_in', { default: 'Copy file into container' }),
        icon: Icons.CopyIn,
        disabled: busy,
        action: () => { transfer = { mode: 'copy-in', containerId: c.Id, label: c.Names }; },
      },
      {
        label: t('containers.copy_out', { default: 'Copy file from container' }),
        icon: Icons.CopyOut,
        disabled: busy,
        action: () => { transfer = { mode: 'copy-out', containerId: c.Id, label: c.Names }; },
      },
      {
        label: t('containers.browse_fs', { default: 'Browse files (Read-Only)' }),
        icon: Icons.Search,
        disabled: busy,
        action: () => { void openFsDrawer(c); },
      },
      {
        label: t('common.view_in_topology', { default: 'View in topology' }),
        icon: Icons.Topology,
        action: () => viewInTopology('container', c.Id),
      },
      {
        label: getContainerModeBadges(c.Names).pinned
          ? t('modes.unpin_from_modes', { default: 'Unpin from modes' })
          : t('modes.pin_across_modes', { default: 'Pin across all modes' }),
        icon: Icons.Pin,
        disabled: busy,
        action: () => {
          void togglePinContainer(c.Names).then((pinned) => {
            globalToast(
              "info",
              pinned
                ? t("modes.pinned_toast", { default: "Pinned '{name}' across all modes", name: c.Names })
                : t("modes.unpinned_toast", { default: "Unpinned '{name}' from modes", name: c.Names }),
            );
          });
        },
      },
      { divider: true, label: '', action: () => {} },
      {
        label: t('containers.remove', { default: 'Remove' }),
        icon: Icons.Trash,
        danger: true,
        disabled: busy,
        action: () => handleAction(c.Id, c.Names, 'remove'),
      },
    ];
  }

  function openRowMenu(e: MouseEvent, c: DockerContainer) {
    e.stopPropagation();
    const rect = (e.currentTarget as HTMLElement).getBoundingClientRect();
    rowMenu = { x: rect.right, y: rect.bottom + 4, container: c };
  }

  function setRowError(id: string, e: unknown) {
    rowErrors = { ...rowErrors, [id]: errorMessage(normalizeError(e)) };
    setTimeout(() => clearRowError(id), 15000);
  }

  function clearRowError(id: string) {
    if (!rowErrors[id]) return;
    const next = { ...rowErrors };
    delete next[id];
    rowErrors = next;
  }
  let selectedContainerId = $state<string | null>(null);
  const selectedContainer = $derived(selectedContainerId ? dockerState.containers.find((c) => c.Id === selectedContainerId) ?? null : null);
  let showRunModal = $state(false);
  let runtimeName = $state("docker");
  const activeProfile = $derived.by(() => {
    const running = dashboardState.colimaInstances.find(
      (i) => (i.status || "").toLowerCase() === "running",
    );
    const chosen = running ?? dashboardState.colimaInstances[0];
    if (!chosen?.name) return "default";
    return chosen.name === "colima" ? "default" : chosen.name.replace(/^colima-/, "");
  });
  let selected = $state<Set<string>>(new Set());
  let batchLoading = $state(false);
  let confirm = $state<{ title: string; message: string; confirmLabel: string; danger: boolean; onConfirm: () => void; onCancel?: () => void } | null>(null);

  async function refreshContainers() {
    try {
      const list = await dockerApi.listContainers(true);
      dockerState.containers = list;
      dockerState.containersError = null;
    } catch (e) {
      dockerState.containersError = errorMessage(normalizeError(e));
    }
  }

  $effect(() => {
    // Clear selection on filter change
    if (filter || searchTerm) {
      selected = new Set();
    }
  });

  onMount(() => {
    refreshContainers().then(() => {
      // Arrived from the topology graph's "Open in Containers": open the same
      // container's detail panel rather than dropping the user at a list they
      // then have to search. A container that has since gone is ignored.
      const focus = consumeFocus("containers");
      if (!focus) return;
      const match = dockerState.containers.find((c) => c.Id === focus || c.Id.startsWith(focus));
      if (match) selectedContainerId = match.Id;
    });
    sysMethods.getRuntimeInfo().then(r => runtimeName = r).catch(() => {});

    const aiListener = async (e: Event) => {
      const customEvent = e as CustomEvent;
      const { payload, resolve } = customEvent.detail;
      let action = customEvent.type.replace("-container", "");
      if (action === "delete") action = "remove";
      try {
        await handleAction(payload, payload, action);
        resolve(`Successfully executed ${action} on container ${payload}`);
      } catch (err) {
        resolve(`Failed to ${action} container: ${err}`);
      }
    };

    window.addEventListener("start-container", aiListener);
    window.addEventListener("stop-container", aiListener);
    window.addEventListener("restart-container", aiListener);
    window.addEventListener("delete-container", aiListener);

    return () => {
      window.removeEventListener("start-container", aiListener);
      window.removeEventListener("stop-container", aiListener);
      window.removeEventListener("restart-container", aiListener);
      window.removeEventListener("delete-container", aiListener);
    };
  });

  async function handleAction(id: string, name: string, action: string) {
    actionLoading = `${id}-${action}`;
    setEventCooldown();
    try {
      if (action === "start") await dockerApi.startContainer(id);
      else if (action === "stop") await dockerApi.stopContainer(id);
      else if (action === "restart") await dockerApi.restartContainer(id);
      else if (action === "remove") {
        return new Promise<void>((resolve, reject) => {
          confirm = {
            title: "Remove Container", danger: true, confirmLabel: "Remove",
            message: `Remove container "${name}"?\n\nThis will permanently delete the container and its data.`,
            onConfirm: async () => {
              confirm = null;
              try {
                await dockerApi.removeContainer(id, true);
                selected = new Set();
                globalToast("success", `Container '${name}' removed`);
                await refreshContainers();
                scheduleAutoSaveCurrentMode();
                resolve();
              } catch (e) {
                reportError(e, { action: `Remove container '${name}'` });
                setRowError(id, e);
                clearEventCooldown();
                await Promise.allSettled([refreshContainers(), refreshManual()]);
                reject(e);
              } finally {
                actionLoading = null;
              }
            },
            onCancel: () => { confirm = null; actionLoading = null; reject("cancelled"); }
          };
        });
      }
      else if (action === "pause") await dockerApi.pauseContainer(id);
      else if (action === "unpause") await dockerApi.unpauseContainer(id);

      const past: Record<string, string> = { start: "started", stop: "stopped", restart: "restarted", remove: "removed", pause: "paused", unpause: "unpaused" };
      globalToast("success", `Container '${name}' ${past[action] || action}`);
      clearRowError(id);
      await refreshContainers();
      scheduleAutoSaveCurrentMode();
    } catch (e) {
      reportError(e, { action: `${action} container '${name}'` });
      setRowError(id, e);
      clearEventCooldown();
      await Promise.allSettled([refreshContainers(), refreshManual()]);
    } finally {
      if (action !== "remove") actionLoading = null;
    }
  }

  type BatchAction = "start" | "stop" | "restart" | "remove";

  const BATCH_SPEC: Record<BatchAction, {
    run: (id: string) => Promise<unknown>;
    eligible: (c: DockerContainer) => boolean;
    danger: boolean;
    past: string;
  }> = {
    start:   { run: (id) => dockerApi.startContainer(id),        eligible: (c) => c.State !== "running", danger: false, past: "Started" },
    stop:    { run: (id) => dockerApi.stopContainer(id),         eligible: (c) => c.State === "running", danger: false, past: "Stopped" },
    restart: { run: (id) => dockerApi.restartContainer(id),      eligible: (c) => c.State === "running", danger: false, past: "Restarted" },
    remove:  { run: (id) => dockerApi.removeContainer(id, true), eligible: () => true,                   danger: true,  past: "Removed" },
  };

  const titleCase = (s: string) => s[0].toUpperCase() + s.slice(1);

  // Docker handles concurrency well, but firing every request at once can
  // saturate the socket on a large selection, so the work goes out in batches.
  const BATCH_CHUNK = 10;

  async function handleBatch(action: BatchAction) {
    const spec = BATCH_SPEC[action];
    const targets = filtered.filter((c) => selected.has(c.Id) && spec.eligible(c));
    if (targets.length === 0) return;
    confirm = {
      title: `${titleCase(action)} Selected`,
      danger: spec.danger,
      confirmLabel: spec.danger ? `Remove ${targets.length}` : `${titleCase(action)} All`,
      message:
        `${titleCase(action)} ${targets.length} container(s)?\n\n` +
        targets.map((c) => c.Names).join(", ") +
        (spec.danger ? "\n\nThis cannot be undone." : ""),
      onConfirm: async () => {
        confirm = null; batchLoading = true; setEventCooldown();
        // Concurrent, not sequential: 20 containers at ~1s each was 20 seconds
        // of frozen UI, and one failure used to block the other 19.
        const results: PromiseSettledResult<unknown>[] = [];
        for (let i = 0; i < targets.length; i += BATCH_CHUNK) {
          results.push(...await Promise.allSettled(
            targets.slice(i, i + BATCH_CHUNK).map((c) => spec.run(c.Id))
          ));
        }
        let ok = 0;
        results.forEach((r, i) => {
          if (r.status === "fulfilled") ok++;
          else setRowError(targets[i].Id, r.reason);
        });
        const failed = targets.length - ok;
        if (ok > 0) globalToast("success", `${spec.past} ${ok} container(s)`);
        if (failed > 0) {
          clearEventCooldown();
          globalToast("error", `${failed} container(s) failed — see the row for details`);
        }
        selected = new Set();
        batchLoading = false;
        refreshContainers();
        if (ok > 0) scheduleAutoSaveCurrentMode();
      },
      onCancel: () => { confirm = null; }
    };
  }

  /** Quick-select by state, so a big list does not need 30 clicks. */
  function selectByState(state: "running" | "stopped" | "all") {
    if (state === "all") { selected = new Set(filtered.map((c) => c.Id)); return; }
    const want = state === "running";
    selected = new Set(filtered.filter((c) => (c.State === "running") === want).map((c) => c.Id));
  }

  let filtered = $derived(dockerState.containers.filter(c => {
    if (filter === "running") return c.State === "running";
    if (filter === "stopped") return c.State !== "running";
    return true;
  }).filter(c => {
    if (!searchTerm) return true;
    const term = searchTerm.toLowerCase();
    return c.Names.toLowerCase().includes(term) || c.Image.toLowerCase().includes(term) || c.Id.toLowerCase().includes(term);
  }));

  let runningCount = $derived(dockerState.containers.filter(c => c.State === "running").length);

  // ===== Compose grouping =====

  /** Id of the synthetic group used in flat mode, so one loop renders both. */
  const FLAT_GROUP = "__flat__";

  let grouped = $state(getAppSetting("colimaui_group_containers") !== "false");
  let collapsedGroups = $state<Set<string>>(new Set());

  function toggleGrouped() {
    grouped = !grouped;
    setAppSetting("colimaui_group_containers", String(grouped));
  }

  function toggleGroup(id: string) {
    const next = new Set(collapsedGroups);
    if (next.has(id)) next.delete(id);
    else next.add(id);
    collapsedGroups = next;
  }

  // Flat mode renders through the same markup as grouped mode by wrapping the
  // list in a single unnamed group — otherwise the whole row template would
  // have to be duplicated.
  let renderGroups = $derived(
    grouped
      ? groupContainersByProject(filtered)
      : [{
          id: FLAT_GROUP,
          project: "",
          containers: filtered,
          total: filtered.length,
          running: filtered.filter(c => c.State === "running").length,
        }]
  );

  /** Start or stop every container in a Compose project. */
  async function handleGroupAction(group: ContainerGroup, action: "start" | "stop") {
    const targets = group.containers.filter(c =>
      action === "stop" ? c.State === "running" : c.State !== "running"
    );
    if (targets.length === 0) return;

    batchLoading = true;
    setEventCooldown();
    let ok = 0;
    for (const c of targets) {
      const result = await withErrorReport(
        () => action === "stop" ? dockerApi.stopContainer(c.Id) : dockerApi.startContainer(c.Id),
        { action: `${action} ${c.Names}` },
      );
      if (result !== undefined) ok++;
    }
    const failed = targets.length - ok;
    if (ok > 0) {
      globalToast("success", `${action === "stop" ? "Stopped" : "Started"} ${ok} container(s) in ${group.project}`);
    }
    if (failed > 0) {
      clearEventCooldown();
    }
    batchLoading = false;
    refreshContainers();
    if (ok > 0) scheduleAutoSaveCurrentMode();
  }

  function toggleSelect(id: string) {
    const next = new Set(selected);
    if (next.has(id)) next.delete(id);
    else next.add(id);
    selected = next;
  }

  function toggleAll() {
    if (selected.size === filtered.length) selected = new Set();
    else selected = new Set(filtered.map(c => c.Id));
  }

  // --- Run Modal State ---
  let runImage = $state("");
  let runName = $state("");
  let runPorts = $state("");
  let runEnv = $state("");
  let runVols = $state("");
  let runDetach = $state(true);
  let runRemove = $state(false);
  let runLoading = $state(false);
  let imageNeedsReport = $state<ImageNeedsReport | null>(null);
  let imageNeedsLoading = $state(false);
  let imageNeedsEnv = $state<Record<string, string>>({});

  let stoppedDiagnosis = $state<StoppedDiagnosis | null>(null);
  let diagnosisLoading = $state(false);
  let lastDiagnosedId = "";

  function upsertEnvLine(rawEnv: string, key: string, value: string): string {
    const lines = rawEnv
      .split("\n")
      .map((s) => s.trim())
      .filter(Boolean);
    const prefix = `${key}=`;
    const filtered = lines.filter((l) => !l.startsWith(prefix));
    if (value.length > 0) {
      filtered.push(`${key}=${value}`);
    }
    return filtered.join("\n");
  }

  function handleImageNeedEnvChange(key: string, value: string) {
    imageNeedsEnv = { ...imageNeedsEnv, [key]: value };
    runEnv = upsertEnvLine(runEnv, key, value);
  }

  function handleImageNeedAddPort(portMapping: string) {
    const lines = runPorts
      .split("\n")
      .map((s) => s.trim())
      .filter(Boolean);
    if (!lines.includes(portMapping)) {
      runPorts = [...lines, portMapping].join("\n");
    }
  }

  function handleImageNeedAddVolume(volPath: string) {
    const lines = runVols
      .split("\n")
      .map((s) => s.trim())
      .filter(Boolean);
    const entry = volPath.includes(":") ? volPath : `colima-data:${volPath}`;
    if (!lines.some((l) => l === volPath || l.endsWith(`:${volPath}`))) {
      runVols = [...lines, entry].join("\n");
    }
  }

  $effect(() => {
    if (!showRunModal) {
      imageNeedsReport = null;
      imageNeedsLoading = false;
      return;
    }
    const image = runImage.trim();
    if (!image) {
      imageNeedsReport = null;
      imageNeedsLoading = false;
      return;
    }
    const inspectFn = dockerApi.inspectImageNeeds;
    if (typeof inspectFn !== "function") return;
    imageNeedsLoading = true;
    const timer = setTimeout(() => {
      inspectFn(image)
        .then((res) => {
          if (showRunModal && runImage.trim() === image) {
            imageNeedsReport = res;
          }
        })
        .catch(() => {
          if (showRunModal && runImage.trim() === image) {
            imageNeedsReport = null;
          }
        })
        .finally(() => {
          if (runImage.trim() === image) {
            imageNeedsLoading = false;
          }
        });
    }, 220);
    return () => clearTimeout(timer);
  });

  $effect(() => {
    const current = selectedContainer;
    if (!current || current.State === "running") {
      stoppedDiagnosis = null;
      diagnosisLoading = false;
      lastDiagnosedId = "";
      return;
    }
    if (lastDiagnosedId === current.Id) return;
    lastDiagnosedId = current.Id;
    const diagnoseFn = dockerApi.diagnoseStoppedContainer;
    if (typeof diagnoseFn !== "function") return;
    diagnosisLoading = true;
    diagnoseFn(current.Id)
      .then((diag) => {
        if (selectedContainer?.Id === current.Id) {
          stoppedDiagnosis = diag;
        }
      })
      .catch(() => {
        if (selectedContainer?.Id === current.Id) {
          stoppedDiagnosis = null;
        }
      })
      .finally(() => {
        if (selectedContainer?.Id === current.Id) {
          diagnosisLoading = false;
        }
      });
  });

  function handleApplyDiagnosisFix(fix: QuickFixAction, generatedSecret?: string) {
    const current = selectedContainer;
    if (fix.kind === "viewFullLogs") {
      detailTab = "logs";
      return;
    }
    if (fix.kind === "askAiAgent") {
      if (stoppedDiagnosis) handleAskDiagnosisAi(stoppedDiagnosis);
      return;
    }
    if (fix.kind === "increaseMemory") {
      selectedContainerId = null;
      openSettingsSection("colima-config");
      globalToast("info", fix.currentHint);
      return;
    }
    if (fix.kind === "fixPermissions") {
      detailTab = "logs";
      globalToast("info", fix.pathHint);
      return;
    }
    if (!current) return;
    if (fix.kind === "addEnvVar") {
      const value = generatedSecret ?? fix.suggestedValue ?? "";
      runImage = current.Image;
      runName = `${current.Names.replace(/^\//, "")}-fixed`;
      runEnv = upsertEnvLine(runEnv, fix.key, value);
      if (value) {
        imageNeedsEnv = { ...imageNeedsEnv, [fix.key]: value };
      }
      selectedContainerId = null;
      showRunModal = true;
      globalToast(
        "info",
        t("containers.why_stopped.prefilled_fix", {
          default: "Prefilled {key} in Run Container",
          key: fix.key,
        }),
      );
      return;
    }
    if (fix.kind === "remapPort") {
      runImage = current.Image;
      runName = `${current.Names.replace(/^\//, "")}-fixed`;
      handleImageNeedAddPort(`${fix.suggestedHostPort}:${fix.containerPort}`);
      selectedContainerId = null;
      showRunModal = true;
      globalToast(
        "info",
        t("containers.why_stopped.prefilled_port", {
          default: "Prefilled port {port} in Run Container",
          port: fix.suggestedHostPort,
        }),
      );
      return;
    }
    if (fix.kind === "switchPlatform") {
      runImage = current.Image;
      runName = `${current.Names.replace(/^\//, "")}-fixed`;
      selectedContainerId = null;
      showRunModal = true;
      globalToast(
        "info",
        t("containers.why_stopped.switch_platform_hint", {
          default: "Recommended platform: {platform}",
          platform: fix.suggestedPlatform,
        }),
      );
    }
  }

  function handleAskDiagnosisAi(diagnosis: StoppedDiagnosis) {
    uiState.aiPanelOpen = true;
    aiState.isOpen = true;
    void pushAiMessage({
      id: newId(),
      role: "system",
      content: `Container diagnosis (${diagnosis.cause}, exit ${diagnosis.exitCode}): ${diagnosis.title} — ${diagnosis.summary}${diagnosis.evidenceLine ? `\nEvidence: ${diagnosis.evidenceLine}` : ""}`,
    });
  }

  async function handleRun() {
    if (!runImage.trim()) return;
    runLoading = true;
    try {
      const p = runPorts.split("\n").map(s => s.trim()).filter(Boolean);
      const eLines = runEnv.split("\n").map(s => s.trim()).filter(Boolean);
      for (const [k, v] of Object.entries(imageNeedsEnv)) {
        if (v && !eLines.some((line) => line.startsWith(`${k}=`))) {
          eLines.push(`${k}=${v}`);
        }
      }
      const v = runVols.split("\n").map(s => s.trim()).filter(Boolean);
      await dockerApi.runContainer(runImage.trim(), runName.trim(), p, eLines, v, runDetach, runRemove);
      globalToast("success", "Container started!");
      showRunModal = false;
      refreshContainers();
      scheduleAutoSaveCurrentMode();
    } catch (e) {
      reportError(e, { action: "Run container" });
    } finally {
      runLoading = false;
    }
  }

  // --- Detail View State ---
  let detailTab = $state<"overview" | "logs" | "stats" | "exec" | "inspect">("overview");
  let detailLogs = $state("");
  let detailStats = $state("");
  let detailStatsError = $state("");
  let detailTop = $state("");
  let detailInspect = $state("");
  let detailLogLines = $state(200);
  let detailLogLoading = $state(false);
  let detailAutoScroll = $state(true);
  let detailExecCmd = $state("");
  let detailExecOutput = $state<string[]>([]);
  let detailExecLoading = $state(false);
  
  let logRef: HTMLDivElement | undefined = $state();
  let execRef: HTMLDivElement | undefined = $state();

  // --- P2.4 Host Watch Bridge & Read-Only Container FS State ---
  let watchMounts = $state<BindMountInfo[]>([]);
  let watchBridges = $state<WatchBridgeStatus[]>([]);
  let watchLoading = $state(false);
  let watchBusyKey = $state<string | null>(null);
  let watchError = $state<string | null>(null);
  let lastWatchContainerId = $state("");

  function getWatchBridgeApi(): typeof watchBridgeApiType | undefined {
    try {
      return (api as { watchBridgeApi?: typeof watchBridgeApiType }).watchBridgeApi;
    } catch {
      return undefined;
    }
  }

  function getContainerFsApi(): typeof containerFsApiType | undefined {
    try {
      return (api as { containerFsApi?: typeof containerFsApiType }).containerFsApi;
    } catch {
      return undefined;
    }
  }

  async function refreshWatchBridgeState(containerId: string) {
    const watchApi = getWatchBridgeApi();
    if (
      typeof watchApi?.detectMounts !== "function" ||
      typeof watchApi?.list !== "function"
    ) {
      return;
    }
    watchLoading = true;
    watchError = null;
    try {
      const [mounts, bridges] = await Promise.all([
        watchApi.detectMounts(containerId),
        watchApi.list(),
      ]);
      if (selectedContainer?.Id === containerId) {
        watchMounts = Array.isArray(mounts) ? mounts : [];
        watchBridges = Array.isArray(bridges) ? bridges : [];
      }
    } catch (e) {
      if (selectedContainer?.Id === containerId) {
        watchError = errorMessage(normalizeError(e));
      }
    } finally {
      if (selectedContainer?.Id === containerId) {
        watchLoading = false;
      }
    }
  }

  $effect(() => {
    const current = selectedContainer;
    if (!current) {
      watchMounts = [];
      watchBridges = [];
      watchError = null;
      watchLoading = false;
      lastWatchContainerId = "";
      return;
    }
    if (lastWatchContainerId === current.Id) return;
    lastWatchContainerId = current.Id;
    void refreshWatchBridgeState(current.Id);
  });

  async function handleStartWatchBridge(mount: BindMountInfo) {
    const watchApi = getWatchBridgeApi();
    if (typeof watchApi?.start !== "function") return;
    const key = `${mount.hostPath}:${mount.guestPath}`;
    watchBusyKey = key;
    watchError = null;
    try {
      await watchApi.start(mount.containerId, mount.hostPath, mount.guestPath);
      await refreshWatchBridgeState(mount.containerId);
      globalToast(
        "success",
        t("containers.watch_bridge.started_toast", { default: "Watch bridge started" }),
      );
    } catch (e) {
      watchError = errorMessage(normalizeError(e));
      globalToast("error", watchError);
    } finally {
      watchBusyKey = null;
    }
  }

  async function handleStopWatchBridge(bridge: WatchBridgeStatus) {
    const watchApi = getWatchBridgeApi();
    if (typeof watchApi?.stop !== "function") return;
    watchBusyKey = bridge.id;
    watchError = null;
    try {
      await watchApi.stop(bridge.id);
      await refreshWatchBridgeState(bridge.containerId);
      globalToast(
        "success",
        t("containers.watch_bridge.stopped_toast", { default: "Watch bridge stopped" }),
      );
    } catch (e) {
      watchError = errorMessage(normalizeError(e));
      globalToast("error", watchError);
    } finally {
      watchBusyKey = null;
    }
  }

  let fsDrawerOpen = $state(false);
  let fsDrawerContainer = $state<{ id: string; name: string } | null>(null);
  let fsCurrentPath = $state("/");
  let fsEntries = $state<ContainerFsEntry[]>([]);
  let fsPreview = $state<ContainerFilePreview | null>(null);
  let fsLastView = $state<ReadOnlyFsView | null>(null);
  let fsLoading = $state(false);
  let fsPreviewLoading = $state(false);
  let fsOpeningFinder = $state(false);
  let fsError = $state<string | null>(null);

  async function navigateContainerFs(path: string) {
    const target = fsDrawerContainer;
    const fsApi = getContainerFsApi();
    if (!target || typeof fsApi?.browse !== "function") return;
    fsLoading = true;
    fsError = null;
    try {
      const list = await fsApi.browse(target.id, path);
      if (fsDrawerContainer?.id === target.id) {
        fsCurrentPath = path || "/";
        fsEntries = Array.isArray(list) ? list : [];
        fsPreview = null;
      }
    } catch (e) {
      if (fsDrawerContainer?.id === target.id) {
        fsError = errorMessage(normalizeError(e));
      }
    } finally {
      if (fsDrawerContainer?.id === target.id) {
        fsLoading = false;
      }
    }
  }

  async function openFsDrawer(c: DockerContainer) {
    fsDrawerContainer = { id: c.Id, name: c.Names };
    fsCurrentPath = "/";
    fsEntries = [];
    fsPreview = null;
    fsLastView = null;
    fsError = null;
    fsDrawerOpen = true;
    await navigateContainerFs("/");
  }

  async function handleSelectContainerFile(entry: ContainerFsEntry) {
    const target = fsDrawerContainer;
    const fsApi = getContainerFsApi();
    if (!target || typeof fsApi?.preview !== "function") return;
    fsPreviewLoading = true;
    fsError = null;
    try {
      const prev = await fsApi.preview(target.id, entry.path);
      if (fsDrawerContainer?.id === target.id) {
        fsPreview = prev;
      }
    } catch (e) {
      if (fsDrawerContainer?.id === target.id) {
        fsError = errorMessage(normalizeError(e));
      }
    } finally {
      if (fsDrawerContainer?.id === target.id) {
        fsPreviewLoading = false;
      }
    }
  }

  async function handleOpenContainerFsFinder(subpath: string) {
    const target = fsDrawerContainer;
    const fsApi = getContainerFsApi();
    if (!target || typeof fsApi?.openReadOnly !== "function") return;
    fsOpeningFinder = true;
    fsError = null;
    try {
      const view = await fsApi.openReadOnly(target.id, subpath || "/");
      if (fsDrawerContainer?.id === target.id) {
        fsLastView = view;
      }
    } catch (e) {
      if (fsDrawerContainer?.id === target.id) {
        fsError = errorMessage(normalizeError(e));
        globalToast("error", fsError);
      }
    } finally {
      if (fsDrawerContainer?.id === target.id) {
        fsOpeningFinder = false;
      }
    }
  }

  async function fetchLogs() {
    if (!selectedContainer) return;
    detailLogLoading = true;
    try {
      detailLogs = await dockerApi.containerLogs(selectedContainer.Id, detailLogLines);
      if (detailAutoScroll && logRef) {
        setTimeout(() => logRef?.scrollTo(0, logRef.scrollHeight), 50);
      }
    } catch (e) { detailLogs = `Error: ${e}`; }
    finally { detailLogLoading = false; }
  }

  /**
   * `docker stats --format json` emits one JSON object per line. Reduce it to the
   * CPU / memory / IO figures the tab actually shows; the raw JSON used to be
   * dumped verbatim, which read as "the stats are broken".
   */
  function parseStats(raw: string) {
    const line = raw.split("\n").map(l => l.trim()).find(Boolean);
    if (!line) return null;
    try {
      const s = JSON.parse(line);
      return {
        cpu: s.CPUPerc ?? "--",
        mem: s.MemUsage ?? "--",
        memPerc: s.MemPerc ?? "--",
        net: s.NetIO ?? "--",
        block: s.BlockIO ?? "--",
        pids: s.PIDs ?? "--",
      };
    } catch {
      return null;
    }
  }

  let detailStatsParsed = $derived(parseStats(detailStats));

  async function fetchStats() {
    if (!selectedContainer) return;
    detailStatsError = "";
    try {
      detailStats = await dockerApi.containerStats(selectedContainer.Id);
      detailTop = await dockerApi.containerTop(selectedContainer.Id);
    } catch (e) {
      detailStats = "";
      detailStatsError = `${e}`;
    }
  }

  async function fetchInspect() {
    if (!selectedContainer) return;
    try {
      detailInspect = JSON.stringify(JSON.parse(await dockerApi.inspectContainer(selectedContainer.Id)), null, 2);
    } catch (e) { detailInspect = `Error: ${e}`; }
  }

  $effect(() => {
    if (selectedContainer) {
      if (detailTab === "logs") fetchLogs();
      if (detailTab === "stats") fetchStats();
      if (detailTab === "inspect") fetchInspect();
    }
  });

  // Polling for detail view
  $effect(() => {
    if (!selectedContainer) return;
    let stop: (() => void) | undefined;
    if (detailTab === "logs") stop = setVisibleInterval(fetchLogs, 3000);
    if (detailTab === "stats") stop = setVisibleInterval(fetchStats, 5000);
    return () => stop?.();
  });

  async function handleExec() {
    if (!detailExecCmd.trim() || !selectedContainer) return;
    detailExecLoading = true;
    const cmd = detailExecCmd;
    detailExecOutput = [...detailExecOutput, `${selectedContainer.Names}$ ${cmd}`];
    detailExecCmd = "";
    try {
      const res = await dockerApi.containerExec(selectedContainer.Id, cmd);
      detailExecOutput = [...detailExecOutput, res];
    } catch(e) { detailExecOutput = [...detailExecOutput, `Error: ${e}`]; }
    finally { 
      detailExecLoading = false; 
      if (execRef) setTimeout(() => execRef?.scrollTo(0, execRef.scrollHeight), 50);
    }
  }

</script>

<div class="content-header" data-tauri-drag-region>
  <h1>
    {t('containers.title', { default: 'Containers' })}
    <span style="font-size: var(--text-sm); color: var(--text-muted); font-weight: 400; margin-left: 12px;" title={`${runningCount} ${t('containers.running', { default: 'running' })} · ${dockerState.containers.length} ${t('containers.total', { default: 'total' })}`}>
      {runningCount} {t('containers.running', { default: 'running' })} · {dockerState.containers.length} {t('containers.total', { default: 'total' })}
    </span>
    {#if runtimeName}
      <span class="header-badge" style="font-size: var(--text-xs); background: var(--bg-secondary); border: 1px solid var(--border-primary); padding: 2px 8px; border-radius: 12px; margin-left: 12px; color: var(--text-muted);">
        {#if runtimeName === "podman"}
          🦭 Podman
        {:else if runtimeName === "containerd"}
          📦 Containerd
        {:else}
          {@html Icons.Docker} Docker
        {/if}
      </span>
    {/if}
  </h1>
  <div class="content-header-actions">
    <input class="input header-search" placeholder={t('containers.search', { default: 'Search containers...' })} bind:value={searchTerm} />
    <button
      class="btn toolbar-secondary"
      style="background: {grouped ? 'var(--bg-card-hover)' : 'transparent'}; color: {grouped ? 'var(--text-primary)' : 'var(--text-muted)'}; border: none; font-size: var(--text-xs); padding: 4px 10px;"
      aria-pressed={grouped}
      onclick={toggleGrouped}
    >
      {t('containers.group_by_project', { default: 'Group by project' })}
    </button>
    <div class="toolbar-secondary" style="display: flex; gap: 2px; background: var(--bg-card); border-radius: var(--radius-md); padding: 2px;">
      {#each containerFilters as f (f)}
        <button class="btn" style="background: {filter === f ? 'var(--bg-card-hover)' : 'transparent'}; color: {filter === f ? 'var(--text-primary)' : 'var(--text-muted)'}; border: none; font-size: var(--text-xs); padding: 4px 10px; text-transform: capitalize;" onclick={() => filter = f}>
          {t(`containers.filter_${f}`, { default: f })}
        </button>
      {/each}
    </div>
    <ActionOverflowMenu
      class="toolbar-overflow"
      label={t("common.more_actions", { default: "More actions" })}
      items={[
        {
          id: "group",
          label: t('containers.group_by_project', { default: 'Group by project' }),
          active: grouped,
          onSelect: toggleGrouped,
        },
        ...containerFilters.map((f) => ({
          id: `filter-${f}`,
          label: t(`containers.filter_${f}`, { default: f }),
          active: filter === f,
          onSelect: () => { filter = f; },
        })),
      ]}
    />
    <button class="btn btn-primary" style="display: flex; align-items: center; gap: 4px;" onclick={() => showRunModal = true}>
      {t('containers.run', { default: 'Run' })}
    </button>
  </div>
</div>

<div class="content-body">
  {#if dockerState.containersError}
    <div class="card" role="alert" style="display: flex; align-items: center; justify-content: space-between; gap: 12px; padding: 10px 14px; margin-bottom: 12px; border-color: var(--accent-red);">
      <div style="min-width: 0; font-size: var(--text-xs); color: var(--accent-red);">
        <strong>{t('containers.load_failed_title', { default: 'Could not refresh containers' })}:</strong>
        <span style="color: var(--text-secondary); margin-left: 6px; word-break: break-word;">{dockerState.containersError}</span>
      </div>
      <button type="button" class="btn btn-ghost btn-sm" style="flex-shrink: 0;" onclick={refreshContainers}>
        {t('common.retry', { default: 'Retry' })}
      </button>
    </div>
  {/if}
  <ContainerModeBar profile={activeProfile} />

  {#if selected.size > 0}
    <div style="display: flex; align-items: center; flex-wrap: wrap; gap: 12px; padding: 10px 16px; margin-bottom: 12px; background: rgba(88,166,255,0.08); border: 1px solid rgba(88,166,255,0.25); border-radius: var(--radius-md);">
      <span style="font-size: var(--text-sm); color: var(--accent-blue); font-weight: 600;">{selected.size} {t('containers.selected', { default: 'selected' })}</span>
      <button class="btn btn-ghost" style="font-size: var(--text-xs);" onclick={() => selectByState('running')}>{t('containers.select_running', { default: 'All running' })}</button>
      <button class="btn btn-ghost" style="font-size: var(--text-xs);" onclick={() => selectByState('stopped')}>{t('containers.select_stopped', { default: 'All stopped' })}</button>
      <div style="flex: 1;"></div>
      <button class="btn btn-ghost" style="font-size: var(--text-xs); color: var(--accent-green);" onclick={() => handleBatch('start')} disabled={batchLoading}>{t('containers.start_selected', { default: 'Start Selected' })}</button>
      <button class="btn btn-ghost" style="font-size: var(--text-xs); color: var(--accent-yellow);" onclick={() => handleBatch('stop')} disabled={batchLoading}>{t('containers.stop_selected', { default: 'Stop Selected' })}</button>
      <button class="btn btn-ghost" style="font-size: var(--text-xs);" onclick={() => handleBatch('restart')} disabled={batchLoading}>{t('containers.restart_selected', { default: 'Restart Selected' })}</button>
      <button class="btn btn-ghost" style="font-size: var(--text-xs); color: var(--accent-red);" onclick={() => handleBatch('remove')} disabled={batchLoading}>{batchLoading ? t('containers.removing', { default: 'Removing...' }) : t('containers.remove_selected', { default: 'Remove Selected' })}</button>
      <button class="btn btn-ghost" style="font-size: var(--text-xs);" onclick={() => selected = new Set()}>{t('containers.clear', { default: 'Clear' })}</button>
    </div>
  {/if}

  {#if filtered.length > 0}
    <div class="vtable vtable-adaptive-containers" {@attach columnResize} style="--cols: 40px var(--col-1, minmax(150px, 1.5fr)) var(--col-2, minmax(120px, 1.1fr)) var(--col-3, minmax(135px, 175px)) var(--col-4, minmax(90px, 0.8fr)) minmax(168px, max-content);">
      <div class="vtable-x" tabindex="0" role="region" aria-label={t('containers.title', { default: 'Containers' })}>
      <div class="vtable-table">
      <div class="vtable-header">
        <div class="vtable-header-cell" style="text-align: center;">
          <input type="checkbox" class="checkbox" checked={filtered.length > 0 && selected.size === filtered.length} indeterminate={selected.size > 0 && selected.size < filtered.length} onchange={toggleAll} />
        </div>
        <div class="vtable-header-cell">{t('containers.name', { default: 'Name' })}</div>
        <div class="vtable-header-cell">{t('containers.image', { default: 'Image' })}</div>
        <div class="vtable-header-cell">{t('containers.status', { default: 'Status' })}</div>
        <div class="vtable-header-cell vtable-col-secondary">{t('containers.ports', { default: 'Ports' })}</div>
        <div class="vtable-header-cell vtable-header-actions">{t('containers.actions', { default: 'Actions' })}</div>
      </div>
      
      <div class="vtable-scroll">
        {#each renderGroups as group (group.id)}
          {#if grouped && group.id !== FLAT_GROUP}
            {const collapsed = $derived(collapsedGroups.has(group.id))}
            <div class="vtable-row vtable-expanded compose-group-header">
              <button
                class="compose-group-toggle"
                aria-expanded={!collapsed}
                onclick={() => toggleGroup(group.id)}
              >
                <span class={["compose-group-caret", { collapsed }]}>▾</span>
                <span class="compose-group-name">
                  {group.project || t('containers.standalone', { default: 'Standalone' })}
                </span>
                <span class="compose-group-count">
                  {group.running}/{group.total} {t('containers.running_lower', { default: 'running' })}
                </span>
              </button>
              {#if group.project}
                <div class="compose-group-actions">
                  <button
                    class="btn btn-ghost btn-sm"
                    disabled={batchLoading || group.running === 0}
                    onclick={() => handleGroupAction(group, 'stop')}
                  >{t('containers.stop', { default: 'Stop' })}</button>
                  <button
                    class="btn btn-ghost btn-sm"
                    disabled={batchLoading || group.running === group.total}
                    onclick={() => handleGroupAction(group, 'start')}
                  >{t('containers.start', { default: 'Start' })}</button>
                </div>
              {/if}
            </div>
          {/if}

          {#if !(grouped && collapsedGroups.has(group.id))}
        {#each group.containers as c (c.Id)}
          {const isRunning = $derived(c.State === "running")}
          {const isPaused = $derived(c.Status.toLowerCase().includes("paused"))}
          {const isLoading = $derived(actionLoading?.startsWith(c.Id))}
          {const modeBadges = $derived(getContainerModeBadges(c.Names))}
          <div role="button" tabindex="0" class="vtable-row {selected.has(c.Id) ? 'selected' : ''}" style="opacity: {isLoading ? 0.6 : 1};" onkeydown={(e) => e.key === 'Enter' && e.currentTarget.click()} onclick={() => selectedContainerId = c.Id}>
            <div role="button" tabindex="0" class="vtable-cell" style="text-align: center;" onkeydown={(e) => e.key === 'Enter' && e.currentTarget.click()} onclick={(e) => e.stopPropagation()}>
              <input type="checkbox" class="checkbox" checked={selected.has(c.Id)} onchange={() => toggleSelect(c.Id)} />
            </div>
            <div class="vtable-cell vtable-cell-primary">
              <div class="vtable-primary-stack">
                <div style="display: flex; align-items: center; gap: 6px; min-inline-size: 0;">
                  <div style="width: 8px; height: 8px; border-radius: 50%; background: {isPaused ? 'var(--accent-yellow)' : isRunning ? 'var(--status-running)' : 'var(--status-stopped)'}; box-shadow: {isRunning && !isPaused ? '0 0 6px var(--status-running)' : 'none'}; flex-shrink: 0;"></div>
                  <span style="font-weight: 500; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; min-width: 0;" title={c.Names}>{c.Names}</span>
                  {#if modeBadges.pinned}
                    <span class="mode-row-badge mode-row-pinned" title={t('modes.pinned_badge_title', { default: 'Pinned across all modes' })}>{t('modes.pinned_short', { default: 'Pin' })}</span>
                  {/if}
                  {#each modeBadges.modes as modeBadge (modeBadge)}
                    <span class="mode-row-badge mode-row-{modeBadge}">{modeBadge === 'minimum' ? t('modes.minimum_short', { default: 'Min' }) : modeBadge === 'maximum' ? t('modes.maximum_short', { default: 'Max' }) : t('modes.normal_short', { default: 'Normal' })}</span>
                  {/each}
                  {#if rowErrors[c.Id]}
                    <span class="row-error-badge" role="img" aria-label={rowErrors[c.Id]} data-tooltip={rowErrors[c.Id]}>!</span>
                  {/if}
                </div>
                <span class="vtable-compact-meta">{c.Ports || c.Image}</span>
              </div>
            </div>
            <div class="vtable-cell" style="color: var(--text-secondary); font-family: var(--font-mono); font-size: var(--text-xs); overflow: hidden; text-overflow: ellipsis; white-space: nowrap;" title={c.Image}>{c.Image}</div>
            <div class="vtable-cell">
              <span class="badge badge-{isPaused ? 'stopped' : isRunning ? 'running' : 'stopped'}" title={c.Status}>
                <span class="badge-dot"></span>
                <span class="badge-label">{isPaused ? t('containers.paused', { default: 'Paused' }) : c.State}</span>
                <span class="badge-detail">{c.Status.replace(/^\S+\s*/, "")}</span>
              </span>
            </div>
            <div class="vtable-cell vtable-col-secondary" style="font-family: var(--font-mono); font-size: var(--text-xs); color: var(--text-muted); overflow: hidden; text-overflow: ellipsis; white-space: nowrap;" title={c.Ports || ""}>{c.Ports || "—"}</div>
            <div role="button" tabindex="0" class="vtable-cell vtable-cell-actions" onkeydown={(e) => e.key === 'Enter' && e.currentTarget.click()} onclick={(e) => e.stopPropagation()}>
              <div class="table-actions" style="justify-content: flex-end; flex-wrap: nowrap;">
                <!-- One lifecycle button reflecting the state the row is actually
                     in, so the primary move is never ambiguous. -->
                {#if isPaused}
                  <button class="btn btn-ghost btn-icon btn-play" data-tooltip={t('containers.unpause', { default: 'Unpause' })} aria-label={t('containers.unpause', { default: 'Unpause' })} disabled={!!isLoading} onclick={() => handleAction(c.Id, c.Names, 'unpause')}>{@html Icons.Play}</button>
                {:else if isRunning}
                  <button class="btn btn-ghost btn-icon btn-stop" data-tooltip={t('containers.stop', { default: 'Stop' })} aria-label={t('containers.stop', { default: 'Stop' })} disabled={!!isLoading} onclick={() => handleAction(c.Id, c.Names, 'stop')}>{@html Icons.Stop}</button>
                {:else}
                  <button class="btn btn-ghost btn-icon btn-play" data-tooltip={t('containers.start', { default: 'Start' })} aria-label={t('containers.start', { default: 'Start' })} disabled={!!isLoading} onclick={() => handleAction(c.Id, c.Names, 'start')}>{@html Icons.Play}</button>
                {/if}
                {#if isRunning}
                  <button
                    class="btn btn-ghost btn-icon vtable-actions-secondary"
                    data-tooltip={isTauri() ? t('containers.open_terminal', { default: 'Open terminal' }) : t('containers.terminal_desktop_only', { default: 'Interactive PTY terminal requires the ColimaUI Desktop app.' })}
                    aria-label="{t('containers.open_terminal', { default: 'Open terminal' })} {c.Names}"
                    disabled={!!isLoading}
                    onclick={() => openContainerShell(c)}
                  >{@html Icons.Terminal}</button>
                {/if}
                <button class="btn btn-ghost btn-icon vtable-actions-secondary" data-tooltip={t('containers.restart', { default: 'Restart' })} aria-label="{t('containers.restart', { default: 'Restart' })} {c.Names}" disabled={!!isLoading} onclick={() => handleAction(c.Id, c.Names, 'restart')}>{@html Icons.Refresh}</button>
                <button class="btn btn-ghost btn-icon" data-tooltip={t('common.more_actions', { default: 'More actions' })} aria-label="{t('common.more_actions', { default: 'More actions' })} {c.Names}" aria-haspopup="menu" onclick={(e) => openRowMenu(e, c)}>{@html Icons.More}</button>
              </div>
            </div>
          </div>
        {/each}
          {/if}
        {/each}
      </div>
      </div>
      </div>
    </div>
  {:else}
    {const blocked = $derived(blockingCapability("colima", "docker"))}
    <div class="empty-state">
      {#if blocked}
        <!-- The list is empty because a tool is missing or stopped, not because
             the user has nothing. Saying "No containers" here sends them
             looking for a Run button that cannot work. -->
        <div class="empty-state-title">{capabilityNotice(blocked).title}</div>
        <div class="empty-state-text">{capabilityNotice(blocked).text}</div>
      {:else}
        <div class="empty-state-title">{t('containers.no_containers', { default: 'No containers' })}</div>
        <div class="empty-state-text">{t('containers.empty_text', { default: 'Click "Run" to start a container from an image.' })}</div>
      {/if}
    </div>
  {/if}
</div>

{#if showRunModal}
  <div role="button" tabindex="0" class="modal-overlay" onkeydown={(e) => e.key === 'Enter' && e.currentTarget.click()} onclick={() => showRunModal = false}>
    <div role="button" tabindex="0" class="modal" onkeydown={(e) => e.key === 'Enter' && e.currentTarget.click()} onclick={(e) => e.stopPropagation()} style="width: min(600px, 95vw);">
      <div class="modal-header"><h2 class="modal-title">Run Container</h2></div>
      <div style="display: flex; flex-direction: column; gap: 12px;">
        <input class="input" bind:value={runImage} placeholder="Image (e.g. nginx:latest) *" />
        <ImageNeedsFields
          report={imageNeedsReport}
          loading={imageNeedsLoading}
          envValues={imageNeedsEnv}
          onEnvChange={handleImageNeedEnvChange}
          onAddPort={handleImageNeedAddPort}
          onAddVolume={handleImageNeedAddVolume}
        />
        <input class="input" bind:value={runName} placeholder="Container Name (optional)" />
        <textarea class="input" bind:value={runPorts} placeholder="Ports (host:container, one per line)" style="min-height: 50px;"></textarea>
        <textarea class="input" bind:value={runEnv} placeholder="Environment Variables (KEY=VALUE, one per line)" style="min-height: 50px;"></textarea>
        <textarea class="input" bind:value={runVols} placeholder="Volumes (host:container, one per line)" style="min-height: 50px;"></textarea>
        <div style="display: flex; gap: 16px;">
          <label class="checkbox-label"><input type="checkbox" class="checkbox" bind:checked={runDetach} /> <span>Detached mode</span></label>
          <label class="checkbox-label"><input type="checkbox" class="checkbox" bind:checked={runRemove} /> <span>Remove on exit</span></label>
        </div>
      </div>
      <div class="modal-footer">
        <button class="btn btn-ghost" onclick={() => showRunModal = false}>Cancel</button>
        <button class="btn btn-primary" onclick={handleRun} disabled={runLoading || !runImage.trim()}>{runLoading ? "Starting..." : "Run Container"}</button>
      </div>
    </div>
  </div>
{/if}

{#if selectedContainer}
  {const isRunning = $derived(selectedContainer.State === "running")}
  <div role="button" tabindex="0" class="modal-overlay" onkeydown={(e) => e.key === 'Enter' && e.currentTarget.click()} onclick={() => selectedContainerId = null}>
    <div role="button" tabindex="0" class="modal" onkeydown={(e) => e.key === 'Enter' && e.currentTarget.click()} onclick={(e) => e.stopPropagation()} style="width: min(960px, 95vw); max-height: 85vh;">
      <div class="modal-header">
        <div>
          <h2 class="modal-title" style="display: flex; align-items: center; gap: 8px;">
            <span style="width: 8px; height: 8px; border-radius: 50%; background: {isRunning ? 'var(--status-running)' : 'var(--status-stopped)'}; display: inline-block;"></span>
            {selectedContainer.Names}
          </h2>
          <p style="font-size: var(--text-xs); color: var(--text-muted); font-family: var(--font-mono); margin-top: 4px;">{selectedContainer.Image} · {selectedContainer.Id.substring(0, 12)}</p>
        </div>
        <div style="display: flex; gap: 6px; align-items: center;">
          {#if isRunning}
            <button
              class="btn btn-ghost"
              style="font-size: var(--text-xs); display: inline-flex; align-items: center; gap: 4px;"
              data-tooltip={!isTauri() ? t('containers.terminal_desktop_only', { default: 'Interactive PTY terminal requires the ColimaUI Desktop app.' }) : undefined}
              onclick={() => openContainerShell(selectedContainer!)}
            >{@html Icons.Terminal} {t('sidebar.terminal', { default: 'Terminal' })}</button>
            <button class="btn btn-ghost" style="font-size: var(--text-xs);" onclick={() => handleAction(selectedContainer!.Id, selectedContainer!.Names, "stop")}>Stop</button>
            <button class="btn btn-ghost" style="font-size: var(--text-xs);" onclick={() => handleAction(selectedContainer!.Id, selectedContainer!.Names, "restart")}>Restart</button>
          {:else}
            <button class="btn btn-primary" style="font-size: var(--text-xs);" onclick={() => handleAction(selectedContainer!.Id, selectedContainer!.Names, "start")}>Start</button>
          {/if}
          <button
            class="btn btn-ghost"
            style="font-size: var(--text-xs);"
            onclick={() => void openFsDrawer(selectedContainer!)}
          >{t('containers.browse_fs_short', { default: 'Files' })}</button>
          <button class="btn btn-icon btn-ghost" onclick={() => selectedContainerId = null}>X</button>
        </div>
      </div>

      <div style="display: flex; gap: 2px; border-bottom: 1px solid var(--border-primary); margin-bottom: 16px;">
        {#each detailTabs as t (t)}
          <button class="btn" style="background: transparent; border: none; border-bottom: {detailTab === t ? '2px solid var(--accent-blue)' : '2px solid transparent'}; color: {detailTab === t ? 'var(--text-primary)' : 'var(--text-secondary)'}; border-radius: 0; padding: 8px 16px; font-weight: {detailTab === t ? 600 : 400}; text-transform: capitalize;" onclick={() => detailTab = t}>{t}</button>
        {/each}
      </div>

      {#if detailTab === "overview"}
        {#if !isRunning}
          <WhyStoppedCard
            diagnosis={stoppedDiagnosis}
            loading={diagnosisLoading}
            onApplyFix={handleApplyDiagnosisFix}
            onAskAi={handleAskDiagnosisAi}
          />
        {/if}
        <div style="display: grid; grid-template-columns: repeat(auto-fit, minmax(min(100%, 240px), 1fr)); gap: 16px;">
          <div><span style="font-size: var(--text-xs); color: var(--text-muted);">Status</span><div style="font-size: var(--text-sm);">{selectedContainer.Status}</div></div>
          <div><span style="font-size: var(--text-xs); color: var(--text-muted);">Created</span><div style="font-size: var(--text-sm);">{selectedContainer.CreatedAt}</div></div>
          <div><span style="font-size: var(--text-xs); color: var(--text-muted);">Image</span><div style="font-size: var(--text-sm); font-family: var(--font-mono); word-break: break-all;">{selectedContainer.Image}</div></div>
          <div><span style="font-size: var(--text-xs); color: var(--text-muted);">Command</span><div style="font-size: var(--text-sm); font-family: var(--font-mono); word-break: break-all;">{selectedContainer.Command}</div></div>
          <div><span style="font-size: var(--text-xs); color: var(--text-muted);">Ports</span><div style="font-size: var(--text-sm); font-family: var(--font-mono); word-break: break-all;">{selectedContainer.Ports || "None"}</div></div>
          <div><span style="font-size: var(--text-xs); color: var(--text-muted);">Size</span><div style="font-size: var(--text-sm);">{selectedContainer.Size || "N/A"}</div></div>
        </div>
        <div style="margin-top: 16px;">
          <FileWatchBridgeCard
            containerId={selectedContainer.Id}
            mounts={watchMounts}
            bridges={watchBridges}
            loading={watchLoading}
            busyKey={watchBusyKey}
            error={watchError}
            onStartBridge={handleStartWatchBridge}
            onStopBridge={handleStopWatchBridge}
            onRefresh={() => void refreshWatchBridgeState(selectedContainer!.Id)}
          />
        </div>
      {:else if detailTab === "logs"}
        <div style="display: flex; gap: 8px; margin-bottom: 12px; align-items: center;">
          <select class="input select" style="width: 100px;" bind:value={detailLogLines}>
            <option value={50}>50 lines</option>
            <option value={200}>200 lines</option>
            <option value={500}>500 lines</option>
            <option value={1000}>1000 lines</option>
          </select>
          <label style="display: flex; align-items: center; gap: 8px; font-size: var(--text-xs); cursor: pointer;">
            <input type="checkbox" class="checkbox" bind:checked={detailAutoScroll} /> Auto-scroll
          </label>
          <button class="btn btn-ghost" style="padding: 4px 8px; font-size: var(--text-xs);" onclick={fetchLogs}>{detailLogLoading ? "..." : "↻ Refresh"}</button>
        </div>
        <div class="log-viewer" bind:this={logRef} style="max-height: 50vh;">
          <pre style="margin: 0;">{detailLogs || "No logs available"}</pre>
        </div>
      {:else if detailTab === "stats"}
        {#if isRunning}
          <div style="display: flex; justify-content: space-between; align-items: center; margin-bottom: 8px;">
            <h3 style="margin: 0; font-size: var(--text-sm); font-weight: 600;">Resource usage</h3>
            <button class="btn btn-ghost" style="font-size: var(--text-xs); padding: 2px 8px;" onclick={fetchStats}>↻</button>
          </div>
          {#if detailStatsError}
            <div style="padding: 12px; background: var(--bg-primary); border-radius: 8px; font-size: var(--text-xs); color: var(--accent-red);">{detailStatsError}</div>
          {:else if detailStatsParsed}
            <div style="display: grid; grid-template-columns: repeat(auto-fit, minmax(150px, 1fr)); gap: 8px;">
              <div class="stat-tile"><span class="stat-tile-label">CPU</span><span class="stat-tile-value">{detailStatsParsed.cpu}</span></div>
              <div class="stat-tile"><span class="stat-tile-label">Memory</span><span class="stat-tile-value">{detailStatsParsed.mem}</span><span class="stat-tile-label">{detailStatsParsed.memPerc}</span></div>
              <div class="stat-tile"><span class="stat-tile-label">Net I/O</span><span class="stat-tile-value">{detailStatsParsed.net}</span></div>
              <div class="stat-tile"><span class="stat-tile-label">Block I/O</span><span class="stat-tile-value">{detailStatsParsed.block}</span></div>
              <div class="stat-tile"><span class="stat-tile-label">PIDs</span><span class="stat-tile-value">{detailStatsParsed.pids}</span></div>
            </div>
          {:else}
            <div style="padding: 12px; background: var(--bg-primary); border-radius: 8px; font-size: var(--text-xs); color: var(--text-muted);">No stats available</div>
          {/if}
          <h3 style="margin: 16px 0 8px; font-size: var(--text-sm); font-weight: 600;">Processes</h3>
          <pre style="padding: 12px; background: var(--bg-primary); border-radius: 8px; font-size: var(--text-xs); overflow: auto; max-height: 30vh; color: var(--text-secondary); margin: 0;">{detailTop || "No processes running"}</pre>
        {:else}
          <div style="text-align: center; padding: 40px; color: var(--text-muted);">Container is not running</div>
        {/if}
      {:else if detailTab === "exec"}
        {#if isRunning}
          <div style="display: flex; align-items: center; justify-content: space-between; gap: 12px; padding: 8px 12px; margin-bottom: 12px; background: var(--bg-secondary); border: 1px solid var(--border-primary); border-radius: var(--radius-md);">
            <span style="font-size: var(--text-xs); color: var(--text-secondary);">
              Interactive PTY shell (<code>vim</code>, <code>htop</code>, tab-completion, <code>Ctrl+C</code>, resize)
            </span>
            <button
              class="btn btn-primary"
              style="font-size: var(--text-xs); display: inline-flex; align-items: center; gap: 6px; flex-shrink: 0;"
              data-tooltip={!isTauri() ? t('containers.terminal_desktop_only', { default: 'Interactive PTY terminal requires the ColimaUI Desktop app.' }) : undefined}
              onclick={() => openContainerShell(selectedContainer!)}
            >
              {@html Icons.Terminal}
              {t('containers.open_interactive_terminal', { default: 'Open Interactive Terminal (PTY)' })}
            </button>
          </div>
          <div bind:this={execRef} style="background: var(--bg-primary); border-radius: 8px; padding: 12px; max-height: 40vh; overflow: auto; margin-bottom: 12px; min-height: 120px;">
            {#if detailExecOutput.length === 0}
              <div style="color: var(--text-muted); font-size: var(--text-sm);">Run commands inside '{selectedContainer.Names}'. Output will appear here.</div>
            {:else}
              {#each detailExecOutput as line, i (i)}
                <div style="font-family: var(--font-mono); font-size: var(--text-xs); color: {line.startsWith(selectedContainer.Names + '$') ? 'var(--accent-green)' : line.startsWith('Error') ? 'var(--accent-red)' : 'var(--text-secondary)'}; white-space: pre-wrap; padding: 1px 0;">{line}</div>
              {/each}
            {/if}
          </div>
          <div style="display: flex; gap: 8px;">
            <input class="input" bind:value={detailExecCmd} placeholder="{selectedContainer.Names}$ Enter command..." style="flex: 1; font-family: var(--font-mono);" onkeydown={(e) => e.key === 'Enter' && handleExec()} autofocus />
            <button class="btn btn-primary" onclick={handleExec} disabled={detailExecLoading || !detailExecCmd.trim()}>{detailExecLoading ? "Running..." : "Run"}</button>
            <button class="btn btn-ghost" onclick={() => detailExecOutput = []}>Clear</button>
          </div>
        {:else}
          <div style="text-align: center; padding: 40px; color: var(--text-muted);">Container must be running to execute commands</div>
        {/if}
      {:else if detailTab === "inspect"}
        <div class="log-viewer" style="max-height: 55vh;">
          <pre style="margin: 0; color: var(--text-secondary);">{detailInspect}</pre>
        </div>
      {/if}

      <div class="modal-footer">
        <button class="btn btn-primary" onclick={() => selectedContainerId = null}>Close</button>
      </div>
    </div>
  </div>
{/if}

{#if confirm}
  <div role="button" tabindex="0" class="modal-overlay" onkeydown={(e) => e.key === 'Enter' && e.currentTarget.click()} onclick={() => confirm?.onCancel?.()}>
    <div role="button" tabindex="0" class="modal" onkeydown={(e) => e.key === 'Enter' && e.currentTarget.click()} onclick={(e) => e.stopPropagation()} style="width: min(400px, 90vw);">
      <div class="modal-header"><h2 class="modal-title">{confirm.title}</h2></div>
      <p style="color: var(--text-secondary); font-size: var(--text-sm); line-height: 1.6;">{confirm.message}</p>
      <div class="modal-footer">
        <button class="btn btn-ghost" onclick={() => confirm?.onCancel?.()}>Cancel</button>
        <button class="btn {confirm.danger ? 'btn-danger' : 'btn-primary'}" onclick={() => confirm?.onConfirm()}>{confirm.confirmLabel}</button>
      </div>
    </div>
  </div>
{/if}

{#if transfer}
  <TransferDialog
    mode={transfer.mode}
    containerId={transfer.containerId}
    containerLabel={transfer.label}
    onClose={() => (transfer = null)}
  />
{/if}

{#if rowMenu}
  <ContextMenu
    x={rowMenu.x}
    y={rowMenu.y}
    items={rowMenuItems(rowMenu.container)}
    onClose={() => (rowMenu = null)}
  />
{/if}

{#if fsDrawerContainer}
  <ContainerFsDrawer
    open={fsDrawerOpen}
    containerId={fsDrawerContainer.id}
    containerName={fsDrawerContainer.name}
    currentPath={fsCurrentPath}
    entries={fsEntries}
    preview={fsPreview}
    lastView={fsLastView}
    loading={fsLoading}
    previewLoading={fsPreviewLoading}
    openingFinder={fsOpeningFinder}
    error={fsError}
    onNavigate={(p) => void navigateContainerFs(p)}
    onSelectFile={(entry) => void handleSelectContainerFile(entry)}
    onOpenFinder={(subpath) => void handleOpenContainerFsFinder(subpath)}
    onClose={() => { fsDrawerOpen = false; }}
  />
{/if}

<style>
  /* Lifecycle buttons carry the state colour used by the row status dot, so the
     icon shape and the colour agree on what the action will do. */
  .btn-play {
    color: var(--status-running);
  }

  .btn-stop {
    color: var(--accent-yellow);
  }

  /* Group header sits in the same virtual table as the rows, so it inherits the
     row chrome and only overrides what makes it a header. */
  .row-error-badge {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 14px;
    height: 14px;
    border-radius: 50%;
    background: var(--accent-red);
    color: #fff;
    font-size: 9px;
    font-weight: 700;
    line-height: 1;
    flex-shrink: 0;
    cursor: help;
  }

  .compose-group-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 6px 12px;
    background: var(--bg-card);
    border-top: 1px solid var(--border-primary);
    cursor: default;
  }

  .compose-group-toggle {
    display: flex;
    align-items: center;
    gap: 8px;
    min-inline-size: 0;
    overflow: hidden;
    background: none;
    border: none;
    color: inherit;
    font: inherit;
    cursor: pointer;
    padding: 2px 0;
  }

  .compose-group-caret {
    display: inline-block;
    transition: transform 120ms ease;
    color: var(--text-muted);
    flex-shrink: 0;
  }

  .compose-group-caret.collapsed {
    transform: rotate(-90deg);
  }

  .compose-group-name {
    font-weight: 600;
    font-size: var(--text-sm);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .compose-group-count {
    font-size: var(--text-xs);
    color: var(--text-muted);
    flex-shrink: 0;
  }

  .compose-group-actions {
    display: flex;
    gap: 4px;
    flex-shrink: 0;
  }

  .mode-row-badge {
    display: inline-flex;
    align-items: center;
    padding: 1px 5px;
    border-radius: 999px;
    font-size: 10px;
    font-weight: 600;
    line-height: 1.3;
    letter-spacing: 0.01em;
    flex-shrink: 0;
    border: 1px solid var(--border-subtle);
    color: var(--text-secondary);
    background: var(--bg-secondary);
  }
  .mode-row-pinned {
    color: var(--accent-yellow);
    border-color: color-mix(in srgb, var(--accent-yellow) 40%, transparent);
    background: color-mix(in srgb, var(--accent-yellow) 12%, transparent);
  }
  .mode-row-minimum {
    color: var(--accent-green);
    border-color: color-mix(in srgb, var(--accent-green) 35%, transparent);
    background: color-mix(in srgb, var(--accent-green) 10%, transparent);
  }
  .mode-row-normal {
    color: var(--accent-blue);
    border-color: color-mix(in srgb, var(--accent-blue) 35%, transparent);
    background: color-mix(in srgb, var(--accent-blue) 10%, transparent);
  }
  .mode-row-maximum {
    color: var(--accent-purple);
    border-color: color-mix(in srgb, var(--accent-purple) 35%, transparent);
    background: color-mix(in srgb, var(--accent-purple) 10%, transparent);
  }

  @media (prefers-reduced-motion: reduce) {
    .compose-group-caret {
      transition: none;
    }
  }
</style>
