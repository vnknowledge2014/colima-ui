import { colimaApi, dockerApi, volumesApi, networksApi, sysMethods, gapSubscribe, type ColimaInstance, type SystemInfo } from "./api";
import { loadCapabilities } from "../store/capabilities.svelte";
import { normalizeContainer, normalizeImage } from "./normalizers";
import { dockerState, resourceState, dashboardState, isEventCooldownActive, uiState, isValidPage } from "../store.svelte";
import { getAppSetting } from "./settingsStore.svelte";
import { setVisibleInterval } from "./visibleInterval";
import { globalToast } from "./globalToast";
import { t } from "./i18n.svelte";
import { normalizeError, errorMessage } from "./errors";
import { applyModeOverview, recomputeLiveModeDrift } from "../store/containerModes.svelte";

import { isRunningInTauri } from "./env";
let _refetchRetryCount = 0;
const MAX_REFETCH_RETRIES = 10;
let stopPolling: (() => void) | null = null;
let refetchRetryTimeout: ReturnType<typeof setTimeout> | null = null;
let disposed = false;
let stopSysPoll: (() => void) | null = null;
let activeUnlisteners: (() => void)[] = [];

function trackUnlisten(promise: Promise<() => void>) {
  promise
    .then((unlisten) => {
      if (disposed) {
        unlisten();
        return;
      }
      activeUnlisteners.push(unlisten);
    })
    .catch(() => {});
}

/**
 * Keep a previously detected system probe if a later refresh returns an
 * all-false timeout payload (all three core binaries missing simultaneously).
 */
export function mergeSystemInfo(prev: SystemInfo | null, next: SystemInfo): SystemInfo {
  if (
    prev?.colima_installed &&
    !next.colima_installed &&
    !next.docker_installed &&
    !next.lima_installed
  ) {
    return prev;
  }
  return next;
}

export async function refreshInstancesFast() {
  try {
    const instanceList = await colimaApi.listInstances();
    dashboardState.colimaInstances = instanceList;
    dashboardState.instancesLoaded = true;
  } catch {
    // Keep existing instances visible during transient probe failures.
  }
}

export async function refreshContainersFast() {
  try {
    const list = await dockerApi.listContainers(true);
    dockerState.containers = list;
    dockerState.containersError = null;
    dockerState.loading = false;
    recomputeLiveModeDrift(dockerState.containers);
  } catch {
    // Keep existing containers visible during transient daemon errors.
  }
}

export async function refreshManual() {
  try {
    const [instanceList, sysInfo] = await Promise.all([
      colimaApi.listInstances().catch(() => [] as ColimaInstance[]),
      sysMethods.checkSystem().catch(() => null),
    ]);
    dashboardState.colimaInstances = instanceList;
    dashboardState.instancesLoaded = true;
    if (sysInfo) dashboardState.systemInfo = mergeSystemInfo(dashboardState.systemInfo, sysInfo);
  } catch (e) {
    uiState.globalError = String(e);
  } finally {
    // loading handled by consumer or not needed globally anymore
  }
}

export async function refetchAllResources() {
  if (disposed) return;
  let fetchFailed = false;
  const [containersRes, imagesRes] = await Promise.allSettled([
    dockerApi.listContainers(true),
    dockerApi.listImages(),
  ]);

  if (containersRes.status === "fulfilled") {
    dockerState.containers = containersRes.value;
    dockerState.containersError = null;
    dockerState.loading = false;
    recomputeLiveModeDrift(dockerState.containers);
  } else {
    fetchFailed = true;
    dockerState.containers = [];
    dockerState.containersError = errorMessage(normalizeError(containersRes.reason));
    refreshManual();
  }

  if (imagesRes.status === "fulfilled") {
    dockerState.images = imagesRes.value;
    dockerState.imagesError = null;
  } else {
    fetchFailed = true;
    dockerState.imagesError = errorMessage(normalizeError(imagesRes.reason));
  }

  try {
    resourceState.volumes = await volumesApi.listVolumes();
    resourceState.volumesLoading = false;
  } catch {
    fetchFailed = true;
  }

  try {
    resourceState.networks = await networksApi.listNetworks();
    resourceState.networksLoading = false;
  } catch {
    fetchFailed = true;
  }

  if (fetchFailed) {
    // Checked before the retry branch below: a teardown mid-flight must not
    // schedule retries when it never got to retry at all.
    if (disposed) return;
    if (refetchRetryTimeout) {
      clearTimeout(refetchRetryTimeout);
      refetchRetryTimeout = null;
    }
    _refetchRetryCount++;
    const delay = _refetchRetryCount < MAX_REFETCH_RETRIES ? 5000 : 15000;
    refetchRetryTimeout = setTimeout(() => {
      if (disposed) return;
      if (typeof document === "undefined" || document.visibilityState === "visible") {
        refetchAllResources();
      } else {
        const onVisible = () => {
          document.removeEventListener("visibilitychange", onVisible);
          if (!disposed) refetchAllResources();
        };
        document.addEventListener("visibilitychange", onVisible, { once: true });
      }
    }, delay);
  } else {
    _refetchRetryCount = 0;
  }
}

function handleDockerStateUpdated(data: { containers?: unknown[]; images?: unknown[] }) {
  if (isEventCooldownActive()) return;

  dockerState.containers = (data.containers || []).map((c) => normalizeContainer(c as Record<string, unknown>));
  dockerState.images = (data.images || []).map((i) => normalizeImage(i as Record<string, unknown>));
  dockerState.containersError = null;
  dockerState.loading = false;
  recomputeLiveModeDrift(dockerState.containers);
  
  setTimeout(() => {
    volumesApi.listVolumes().then((v) => { resourceState.volumes = v; resourceState.volumesLoading = false; }).catch(() => {});
    networksApi.listNetworks().then((n) => { resourceState.networks = n; resourceState.networksLoading = false; }).catch(() => {});
  }, 1000);
}

function handleConnectionLost() {
  dockerState.containers = [];
  dockerState.images = [];
  resourceState.volumes = [];
  resourceState.networks = [];
  dockerState.loading = true;
  resourceState.volumesLoading = true;
  resourceState.networksLoading = true;
}

function showUnsupportedRuntimeToast(payload: { runtime?: string; profiles?: string[] }) {
  const runtime = payload.runtime || "containerd";
  const profiles = payload.profiles?.join(", ") || "unknown";
  globalToast(
    "error",
    t("docker.unsupported_runtime", {
      default: "{runtime} runtime is not supported",
      runtime,
      profiles,
    }),
    {
      hint: t("docker.unsupported_runtime_hint", {
        default: "ColimaUI requires the Docker runtime. Stop the profile and run: colima start --runtime docker",
      }),
    }
  );
}

export function startDataPoller() {
  // A second start after a teardown (HMR, or a re-mounted root) must not
  // inherit the previous run's disposed flag or its retry count.
  disposed = false;
  _refetchRetryCount = 0;
  refreshManual();
  refetchAllResources();
  // Load once at startup so pages can explain an empty list ("Colima isn't
  // installed") instead of just showing nothing. The backend caches this and
  // drops the cache when an instance changes state, so refreshing is cheap.
  loadCapabilities();

  const rsEnabled = getAppSetting("colimaui_auto_pause") === "true";
  const rsMins = parseInt(getAppSetting("colimaui_auto_pause_mins") || "15", 10);
  sysMethods.setResourceSaver(rsEnabled, rsMins).catch(() => {});

  stopSysPoll = setVisibleInterval(() => {
    sysMethods
      .checkSystem()
      .then((s) => {
        if (s) dashboardState.systemInfo = mergeSystemInfo(dashboardState.systemInfo, s);
      })
      .catch(() => {});
  }, 30000);

  const staleUnlisteners = activeUnlisteners;
  activeUnlisteners = [];
  for (const fn of staleUnlisteners) {
    fn();
  }

  if (isRunningInTauri()) {
    import("@tauri-apps/api/event").then((mod) => {
      if (disposed) return;
      trackUnlisten(
        mod.listen("instances-update", (event: { payload: { instances?: ColimaInstance[] } }) => {
          if (event.payload.instances) dashboardState.colimaInstances = event.payload.instances;
          dashboardState.instancesLoaded = true;
          // Starting or stopping an instance flips Colima and Docker between
          // "installed but not running" and "usable".
          loadCapabilities();
        })
      );
      trackUnlisten(
        mod.listen("docker-state-updated", (event: { payload: { containers?: unknown[]; images?: unknown[] } }) =>
          handleDockerStateUpdated(event.payload)
        )
      );
      trackUnlisten(mod.listen("docker-connection-lost", handleConnectionLost));
      trackUnlisten(mod.listen("docker-reconnected", refetchAllResources));
      trackUnlisten(
        mod.listen("docker-unsupported-runtime", (event: { payload: { runtime?: string; profiles?: string[] } }) =>
          showUnsupportedRuntimeToast(event.payload)
        )
      );
      trackUnlisten(
        mod.listen("container-modes-updated", (event: { payload: unknown }) => {
          applyModeOverview(event.payload);
        })
      );
      // Tray menu navigation (container click / Help) drives the active page.
      trackUnlisten(
        mod.listen("navigate", (event: { payload?: { page?: unknown } }) => {
          const page = event.payload?.page;
          if (typeof page === "string" && isValidPage(page)) {
            uiState.currentPage = page;
          }
        })
      );
    }).catch(() => {});
  } else {
    const startFallbackPolling = () => {
      if (!stopPolling && !disposed) {
        stopPolling = setVisibleInterval(() => {
          refreshManual();
          refetchAllResources();
        }, 5000);
      }
    };
    const stopFallbackPolling = () => {
      if (stopPolling) {
        stopPolling();
        stopPolling = null;
      }
    };

    const unsubInstances = gapSubscribe<{ topic?: string; data?: unknown }>({
      query: `subscription InstanceEventsStream($topics: [String!]) {
  instanceEvents(topics: $topics) {
    topic
    data
  }
}`,
      operationName: "InstanceEventsStream",
      variables: { topics: ["instances-update"] },
      field: "instanceEvents",
      onOpen: stopFallbackPolling,
      onError: startFallbackPolling,
      onEvent: (ev) => {
        if (ev?.topic === "instances-update" && ev.data && typeof ev.data === "object") {
          const payload = ev.data as { instances?: ColimaInstance[] };
          if (payload.instances) dashboardState.colimaInstances = payload.instances;
          dashboardState.instancesLoaded = true;
          loadCapabilities();
        }
      },
    });

    const unsubDocker = gapSubscribe<{ topic?: string; data?: unknown }>({
      query: `subscription DockerEventsStream($topics: [String!]) {
  dockerEvents(topics: $topics) {
    topic
    data
  }
}`,
      operationName: "DockerEventsStream",
      variables: {
        topics: [
          "docker-state-updated",
          "docker-connection-lost",
          "docker-reconnected",
          "docker-unsupported-runtime",
          "container-modes-updated",
        ],
      },
      field: "dockerEvents",
      onOpen: stopFallbackPolling,
      onError: startFallbackPolling,
      onEvent: (ev) => {
        if (!ev?.topic) return;
        if (ev.topic === "docker-state-updated" && ev.data && typeof ev.data === "object") {
          handleDockerStateUpdated(ev.data as { containers?: unknown[]; images?: unknown[] });
        } else if (ev.topic === "docker-connection-lost") {
          handleConnectionLost();
        } else if (ev.topic === "docker-reconnected") {
          refetchAllResources();
        } else if (ev.topic === "container-modes-updated") {
          applyModeOverview(ev.data);
        } else if (
          ev.topic === "docker-unsupported-runtime" &&
          ev.data &&
          typeof ev.data === "object"
        ) {
          showUnsupportedRuntimeToast(ev.data as { runtime?: string; profiles?: string[] });
        }
      },
    });

    activeUnlisteners.push(unsubInstances, unsubDocker);
  }

  return stopDataPoller;
}

export function stopDataPoller() {
  disposed = true;
  if (stopSysPoll) { stopSysPoll(); stopSysPoll = null; }
  if (stopPolling) { stopPolling(); stopPolling = null; }
  if (refetchRetryTimeout) { clearTimeout(refetchRetryTimeout); refetchRetryTimeout = null; }
  const registered = activeUnlisteners;
  activeUnlisteners = [];
  for (const fn of registered) {
    fn();
  }
}
