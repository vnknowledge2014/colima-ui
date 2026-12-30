import { untrack } from "svelte";
import { uiState } from "../store.svelte";
import { setAppSetting } from "./settingsStore.svelte";

export const SHELL_BREAKPOINTS = {
  wide: 1200,
  sidebarAutoCollapse: 1080,
  aiOverlay: 960,
  minDockedMainPane: 680,
  sidebarDrawer: 620,
} as const;

export type ShellTier = "wide" | "compact" | "narrow";
export type SidebarMode = "expanded" | "rail" | "drawer";

export interface ShellLayoutInput {
  windowWidth: number;
  aiPanelOpen: boolean;
  aiPanelWidth: number;
  userSidebarCollapsed: boolean;
  manualSidebarOverride: boolean | null;
}

export interface ShellLayoutDecision {
  shellTier: ShellTier;
  sidebarMode: SidebarMode;
  aiPanelOverlay: boolean;
  effectiveAiWidth: number;
  wantsAutoCollapse: boolean;
  shouldCollapseSidebar: boolean;
  sidebarAutoCollapsed: boolean;
}

const EXPANDED_SIDEBAR_WIDTH = 240;

/**
 * Compute responsive shell layout decisions without mutating persisted user preferences.
 * Unmeasured shells (`windowWidth <= 0`, such as jsdom tests) leave user state intact.
 */
export function computeShellLayout(input: ShellLayoutInput): ShellLayoutDecision {
  const { windowWidth, aiPanelOpen, aiPanelWidth, userSidebarCollapsed, manualSidebarOverride } =
    input;
  if (windowWidth <= 0) {
    return {
      shellTier: "wide",
      sidebarMode: userSidebarCollapsed ? "rail" : "expanded",
      aiPanelOverlay: false,
      effectiveAiWidth: aiPanelWidth,
      wantsAutoCollapse: false,
      shouldCollapseSidebar: userSidebarCollapsed,
      sidebarAutoCollapsed: false,
    };
  }

  const shellTier: ShellTier =
    windowWidth >= SHELL_BREAKPOINTS.wide
      ? "wide"
      : windowWidth >= 900
        ? "compact"
        : "narrow";

  const aiPanelOverlay = windowWidth < SHELL_BREAKPOINTS.aiOverlay;
  const effectiveAiWidth = aiPanelOverlay
    ? Math.min(aiPanelWidth, Math.max(280, Math.floor(windowWidth * 0.88)))
    : Math.min(aiPanelWidth, Math.max(300, Math.floor(windowWidth * 0.42)));

  if (windowWidth < SHELL_BREAKPOINTS.sidebarDrawer) {
    return {
      shellTier: "narrow",
      sidebarMode: "drawer",
      aiPanelOverlay: true,
      effectiveAiWidth,
      wantsAutoCollapse: true,
      shouldCollapseSidebar: false,
      sidebarAutoCollapsed: false,
    };
  }

  const wantsAutoCollapse =
    windowWidth < SHELL_BREAKPOINTS.sidebarAutoCollapse ||
    (aiPanelOpen &&
      !aiPanelOverlay &&
      windowWidth - EXPANDED_SIDEBAR_WIDTH - effectiveAiWidth <
        SHELL_BREAKPOINTS.minDockedMainPane);

  if (!wantsAutoCollapse) {
    return {
      shellTier,
      sidebarMode: userSidebarCollapsed ? "rail" : "expanded",
      aiPanelOverlay,
      effectiveAiWidth,
      wantsAutoCollapse: false,
      shouldCollapseSidebar: userSidebarCollapsed,
      sidebarAutoCollapsed: false,
    };
  }

  const shouldCollapseSidebar = manualSidebarOverride !== null ? manualSidebarOverride : true;

  return {
    shellTier,
    sidebarMode: shouldCollapseSidebar ? "rail" : "expanded",
    aiPanelOverlay,
    effectiveAiWidth,
    wantsAutoCollapse: true,
    shouldCollapseSidebar,
    sidebarAutoCollapsed: manualSidebarOverride === null,
  };
}

export const layoutState = $state({
  windowWidth: 0,
  mainPaneWidth: 0,
  shellTier: "wide" as ShellTier,
  sidebarMode: "expanded" as SidebarMode,
  sidebarDrawerOpen: false,
  aiPanelOverlay: false,
  aiPanelWidth: 400,
  effectiveAiWidth: 400,
  sidebarAutoCollapsed: false,
  userSidebarCollapsed: false,
  manualSidebarOverride: null as boolean | null,
});

/**
 * Recompute shell tiers, AI overlay mode, and auto-collapse state.
 * Preserves `uiState.sidebarCollapsed` when the shell has not been measured yet.
 */
export function recomputeShellLayout(aiPanelOpen: boolean, preferredAiWidth?: number): void {
  if (
    typeof preferredAiWidth === "number" &&
    Number.isFinite(preferredAiWidth) &&
    preferredAiWidth > 0
  ) {
    layoutState.aiPanelWidth = preferredAiWidth;
  }

  const decision = computeShellLayout({
    windowWidth: layoutState.windowWidth,
    aiPanelOpen,
    aiPanelWidth: layoutState.aiPanelWidth,
    userSidebarCollapsed: layoutState.userSidebarCollapsed,
    manualSidebarOverride: layoutState.manualSidebarOverride,
  });

  if (!decision.wantsAutoCollapse && layoutState.manualSidebarOverride !== null) {
    layoutState.manualSidebarOverride = null;
  }

  if (decision.sidebarMode !== "drawer" && layoutState.sidebarDrawerOpen) {
    layoutState.sidebarDrawerOpen = false;
  }

  layoutState.shellTier = decision.shellTier;
  layoutState.sidebarMode = decision.sidebarMode;
  layoutState.aiPanelOverlay = decision.aiPanelOverlay;
  layoutState.effectiveAiWidth = decision.effectiveAiWidth;
  layoutState.sidebarAutoCollapsed = decision.sidebarAutoCollapsed;

  if (layoutState.windowWidth > 0) {
    uiState.sidebarCollapsed = decision.shouldCollapseSidebar;
  }
}

export function openSidebarDrawer(): void {
  layoutState.sidebarDrawerOpen = true;
}

export function closeSidebarDrawer(): void {
  layoutState.sidebarDrawerOpen = false;
}

export function toggleSidebarDrawer(): void {
  layoutState.sidebarDrawerOpen = !layoutState.sidebarDrawerOpen;
}

/** Sync the persisted user sidebar collapse preference without overwriting it during auto-collapse. */
export function syncUserSidebarPreference(savedCollapsed: boolean): void {
  layoutState.userSidebarCollapsed = savedCollapsed;
  layoutState.manualSidebarOverride = null;
  uiState.sidebarCollapsed = savedCollapsed;
  if (layoutState.windowWidth > 0) {
    recomputeShellLayout(uiState.aiPanelOpen);
  }
}

/** Toggle and persist the user's explicit sidebar collapse choice, honoring manual overrides in narrow bands. */
export function setUserSidebarCollapsed(collapsed: boolean): void {
  if (layoutState.sidebarMode === "drawer") {
    closeSidebarDrawer();
    return;
  }
  layoutState.userSidebarCollapsed = collapsed;
  setAppSetting("colimaui_sidebar_collapsed", collapsed ? "true" : "false");

  if (layoutState.windowWidth > 0) {
    const decision = computeShellLayout({
      windowWidth: layoutState.windowWidth,
      aiPanelOpen: uiState.aiPanelOpen,
      aiPanelWidth: layoutState.aiPanelWidth,
      userSidebarCollapsed: collapsed,
      manualSidebarOverride: collapsed,
    });
    layoutState.manualSidebarOverride = decision.wantsAutoCollapse ? collapsed : null;
    layoutState.sidebarAutoCollapsed = false;
    layoutState.sidebarMode = decision.sidebarMode;
  } else {
    layoutState.manualSidebarOverride = null;
    layoutState.sidebarAutoCollapsed = false;
    layoutState.sidebarMode = collapsed ? "rail" : "expanded";
  }

  uiState.sidebarCollapsed = collapsed;
}

/** Reset shell layout state between unit tests. */
export function resetLayoutState(): void {
  layoutState.windowWidth = 0;
  layoutState.mainPaneWidth = 0;
  layoutState.shellTier = "wide";
  layoutState.sidebarMode = "expanded";
  layoutState.sidebarDrawerOpen = false;
  layoutState.aiPanelOverlay = false;
  layoutState.aiPanelWidth = 400;
  layoutState.effectiveAiWidth = 400;
  layoutState.sidebarAutoCollapsed = false;
  layoutState.userSidebarCollapsed = false;
  layoutState.manualSidebarOverride = null;
}

/** Svelte attachment attached to `.app-layout` to track shell and main-pane inline widths via ResizeObserver. */
export function observeShellLayout(shellEl: HTMLElement): () => void {
  const measure = () => {
    untrack(() => {
      const shellRect = shellEl.getBoundingClientRect();
      const mainEl = shellEl.querySelector<HTMLElement>(".main-content");
      const mainRect = mainEl ? mainEl.getBoundingClientRect() : null;
      const nextWindowWidth = Math.round(shellRect.width || shellEl.clientWidth || 0);
      const nextMainWidth = Math.round(mainRect?.width || 0);
      if (
        nextWindowWidth !== layoutState.windowWidth ||
        nextMainWidth !== layoutState.mainPaneWidth
      ) {
        layoutState.windowWidth = nextWindowWidth;
        layoutState.mainPaneWidth = nextMainWidth;
        recomputeShellLayout(uiState.aiPanelOpen);
      }
    });
  };

  measure();

  let ro: ResizeObserver | null = null;
  if (typeof ResizeObserver !== "undefined") {
    ro = new ResizeObserver(measure);
    ro.observe(shellEl);
    const mainEl = shellEl.querySelector<HTMLElement>(".main-content");
    if (mainEl) ro.observe(mainEl);
  }

  window.addEventListener("resize", measure);
  return () => {
    ro?.disconnect();
    window.removeEventListener("resize", measure);
  };
}
