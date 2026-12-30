import { describe, it, expect, afterEach } from "vitest";
import {
  computeShellLayout,
  layoutState,
  resetLayoutState,
  recomputeShellLayout,
  openSidebarDrawer,
  closeSidebarDrawer,
  observeShellLayout,
} from "./layout.svelte";
import { uiState } from "../store.svelte";

afterEach(() => {
  resetLayoutState();
  uiState.sidebarCollapsed = false;
  uiState.aiPanelOpen = false;
});

describe("computeShellLayout adaptive rules", () => {
  it("preserves user sidebar state when windowWidth is unmeasured (<= 0)", () => {
    const res = computeShellLayout({
      windowWidth: 0,
      aiPanelOpen: true,
      aiPanelWidth: 420,
      userSidebarCollapsed: false,
      manualSidebarOverride: null,
    });
    expect(res.shellTier).toBe("wide");
    expect(res.aiPanelOverlay).toBe(false);
    expect(res.shouldCollapseSidebar).toBe(false);
    expect(res.sidebarAutoCollapsed).toBe(false);
  });

  it("keeps sidebar expanded and AI panel docked at 1440px when user pref is expanded", () => {
    const res = computeShellLayout({
      windowWidth: 1440,
      aiPanelOpen: true,
      aiPanelWidth: 500,
      userSidebarCollapsed: false,
      manualSidebarOverride: null,
    });
    expect(res.shellTier).toBe("wide");
    expect(res.aiPanelOverlay).toBe(false);
    expect(res.effectiveAiWidth).toBe(500);
    expect(res.wantsAutoCollapse).toBe(false);
    expect(res.shouldCollapseSidebar).toBe(false);
    expect(res.sidebarAutoCollapsed).toBe(false);
  });

  it("auto-collapses sidebar at 1140px when docked AI panel shrinks main pane below 680px", () => {
    const res = computeShellLayout({
      windowWidth: 1140,
      aiPanelOpen: true,
      aiPanelWidth: 400,
      userSidebarCollapsed: false,
      manualSidebarOverride: null,
    });
    expect(res.shellTier).toBe("compact");
    expect(res.aiPanelOverlay).toBe(false);
    expect(res.wantsAutoCollapse).toBe(true);
    expect(res.shouldCollapseSidebar).toBe(true);
    expect(res.sidebarAutoCollapsed).toBe(true);
  });

  it("auto-collapses sidebar and clamps docked AI width to <= 42% at 1024px", () => {
    const res = computeShellLayout({
      windowWidth: 1024,
      aiPanelOpen: true,
      aiPanelWidth: 600,
      userSidebarCollapsed: false,
      manualSidebarOverride: null,
    });
    expect(res.shellTier).toBe("compact");
    expect(res.aiPanelOverlay).toBe(false);
    expect(res.effectiveAiWidth).toBe(Math.floor(1024 * 0.42));
    expect(res.shouldCollapseSidebar).toBe(true);
  });

  it("switches AI panel to overlay drawer and collapses sidebar at 768px and 640px", () => {
    for (const width of [768, 640]) {
      const res = computeShellLayout({
        windowWidth: width,
        aiPanelOpen: true,
        aiPanelWidth: 700,
        userSidebarCollapsed: false,
        manualSidebarOverride: null,
      });
      expect(res.shellTier).toBe("narrow");
      expect(res.aiPanelOverlay).toBe(true);
      expect(res.effectiveAiWidth).toBeLessThanOrEqual(Math.floor(width * 0.88));
      expect(res.shouldCollapseSidebar).toBe(true);
      expect(res.sidebarAutoCollapsed).toBe(true);
    }
  });

  it("honors manual sidebar override inside narrow band and clears it when widening back", () => {
    layoutState.windowWidth = 768;
    layoutState.userSidebarCollapsed = false;
    layoutState.manualSidebarOverride = false;
    recomputeShellLayout(false);
    expect(uiState.sidebarCollapsed).toBe(false);
    expect(layoutState.manualSidebarOverride).toBe(false);

    layoutState.windowWidth = 1440;
    recomputeShellLayout(false);
    expect(layoutState.manualSidebarOverride).toBeNull();
    expect(uiState.sidebarCollapsed).toBe(false);
  });

  it("switches sidebar to drawer mode below 620px and auto-closes drawer when widening", () => {
    const res = computeShellLayout({
      windowWidth: 520,
      aiPanelOpen: false,
      aiPanelWidth: 400,
      userSidebarCollapsed: true,
      manualSidebarOverride: null,
    });
    expect(res.shellTier).toBe("narrow");
    expect(res.sidebarMode).toBe("drawer");
    expect(res.aiPanelOverlay).toBe(true);
    expect(res.shouldCollapseSidebar).toBe(false);

    layoutState.windowWidth = 520;
    recomputeShellLayout(false);
    expect(layoutState.sidebarMode).toBe("drawer");
    openSidebarDrawer();
    expect(layoutState.sidebarDrawerOpen).toBe(true);
    closeSidebarDrawer();
    expect(layoutState.sidebarDrawerOpen).toBe(false);

    openSidebarDrawer();
    layoutState.windowWidth = 768;
    recomputeShellLayout(false);
    expect(layoutState.sidebarMode).toBe("rail");
    expect(layoutState.sidebarDrawerOpen).toBe(false);
  });

  it("observeShellLayout measures container width safely without leaking reactive tracking", () => {
    const shell = document.createElement("div");
    const main = document.createElement("div");
    main.className = "main-content";
    shell.appendChild(main);
    shell.getBoundingClientRect = () =>
      ({ width: 1024, height: 768, top: 0, left: 0, right: 1024, bottom: 768, x: 0, y: 0, toJSON: () => ({}) });
    main.getBoundingClientRect = () =>
      ({ width: 960, height: 768, top: 0, left: 64, right: 1024, bottom: 768, x: 64, y: 0, toJSON: () => ({}) });

    const cleanup = observeShellLayout(shell);
    expect(layoutState.windowWidth).toBe(1024);
    expect(layoutState.mainPaneWidth).toBe(960);
    expect(layoutState.sidebarMode).toBe("rail");
    expect(uiState.sidebarCollapsed).toBe(true);
    cleanup();
  });
});
