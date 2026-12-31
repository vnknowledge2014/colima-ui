import { test, expect, type Page, type Route } from "@playwright/test";

const E2E_TOKEN = "e2e-visual-matrix-token";
const API_ORIGIN = "http://127.0.0.1:11420";

const VIEWPORTS = [
  { name: "desktop-1440", width: 1440, height: 900, expectCollapsed: false, expectOverlayAi: false, expectDrawer: false },
  { name: "laptop-1280", width: 1280, height: 800, expectCollapsed: false, expectOverlayAi: false, expectDrawer: false },
  { name: "tablet-1024", width: 1024, height: 768, expectCollapsed: true, expectOverlayAi: false, expectDrawer: false },
  { name: "split-768", width: 768, height: 680, expectCollapsed: true, expectOverlayAi: true, expectDrawer: false },
  { name: "compact-640", width: 640, height: 640, expectCollapsed: true, expectOverlayAi: true, expectDrawer: false },
  { name: "drawer-520", width: 520, height: 760, expectCollapsed: false, expectOverlayAi: true, expectDrawer: true },
] as const;

const MATRIX_OP_DATA: Record<string, unknown> = {
  allSettings: {
    "app.language": "en",
    "telemetry.consent": "granted",
    colimaui_setup_complete: "true",
    colimaui_tour_complete: "true",
    ai_provider: "ollama-local",
    ai_model: "",
    "ai_model.ollama-local": "gemma4:31b-cloud",
  },
  setSetting: "Setting saved",
  telemetryShouldPrompt: false,
  telemetryConsent: "granted",
  announcements: [],
  proStatus: { licensed: false, licenseEmail: null },
  entitlementCheck: { licensed: false },
  autostartStatus: { enabled: false },
  localDomainsStatus: { running: false, domains: [], routes: [] },
  shareTunnelStatus: { active: false, tunnels: [] },
  platform: { os: "macos", arch: "aarch64", wsl: false, wsl_available: false, package_managers: [] },
  engineResources: null,
  runtimeInfo: "docker",
  kindList: "No kind clusters found.",
  limaList: [],
  selfHealConfig: { enabled: false, rules: [] },
  extensionsList: [
    {
      id: "gap-audit-pack",
      name: "GraphProtocol Audit Pack",
      version: "1.0.0",
      description: "Inspect GAP v2.0.1 supergraph health and receipts.",
      author: "ColimaUI",
      category: "security",
      actions: [
        {
          id: "gateway-status",
          label: "Gateway Status",
          description: "Inspect gateway",
          kind: "query",
          gapOp: "gapStatus",
          defaultInput: {},
          requireConfirm: false,
        },
      ],
      widgets: [],
      builtIn: true,
      enabled: true,
      source: "builtin",
      installedAt: "bundled",
    },
  ],
  labsList: [
    {
      id: "lab-gap-pqc",
      title: "GraphProtocol v2.0.1 & PQC Receipt Verification",
      summary: "Inspect the 8-branch supergraph and hybrid keys.",
      difficulty: "advanced",
      estimatedMinutes: 10,
      category: "graphprotocol",
      completedSteps: 0,
      totalSteps: 1,
      steps: [
        {
          id: "check-gap-supergraph",
          title: "Verify Embedded Supergraph Health",
          instruction: "Confirm 8 branches and >= 300 ops compose cleanly.",
          cliHint: "cui gap metagraph",
          uiPage: "settings",
          verifierId: "check-gap-supergraph",
          completed: false,
          lastMessage: null,
          verifiedAt: null,
        },
      ],
    },
  ],
  labVerifyStep: {
    labId: "lab-gap-pqc",
    stepId: "check-gap-supergraph",
    passed: true,
    message: "Embedded 8-branch GAP v2.0.1 supergraph healthy.",
    observedSummary: "protocol=2.0.1, branches=8, ops=321",
    verifiedAt: "2026-12-14T00:00:00Z",
  },
  gapStatus: {
    protocolVersion: "2.0.1",
    issuer: "did:web:localhost:colima-ui",
    snapshotGeneration: 1,
    branchSetHash: "bhash-visual-matrix",
    branchCount: 8,
    operationCount: 321,
    readOnlyCount: 164,
    mutatingCount: 157,
    policyVersionHex: "0xdeadbeef01",
    policyVersionU64: 1,
    ed25519KeyId: "colimaui-ed25519-1",
    mldsa65KeyId: "colimaui-mldsa65-1",
    pendingApprovals: 0,
    receiptCount: 1,
    peerInbound: false,
    snapshotCacheHit: true,
    responseCacheEnabled: true,
    cua: {
      browser: {
        enabled: false,
        trustTier: "T2",
        killSwitchTripped: false,
        cdpEndpoint: null,
        allowedHosts: [],
        webmcpEnabled: true,
        allowScreenshots: false,
        allowSetOfMark: false,
        maxActionsPerSession: 100,
        sessionTimeoutMs: 30000,
      },
      computer: {
        enabled: false,
        trustTier: "T2",
        isolation: "sandboxed",
        driver: "sandboxed",
        killSwitchTripped: false,
        allowedApps: [],
        deniedAppsCount: 23,
        allowScreenshots: false,
        allowSetOfMark: false,
        maxActionsPerSession: 100,
        sessionTimeoutMs: 30000,
      },
      responseCacheExcludesCua: true,
      executionTierPriority: true,
    },
    router: {
      provider: "local",
      endpoint: null,
      model: null,
      apiKeyEnv: null,
      pqcTlsMode: "hybrid_preferred",
      timeoutMs: 400,
      minConfidence: null,
      maxLen: null,
      activeBackend: "local",
    },
    warnings: [],
    endpoints: {
      graphql: `${API_ORIGIN}/graphql`,
      graphqlStream: `${API_ORIGIN}/graphql/stream`,
      mcp: `${API_ORIGIN}/mcp`,
      a2a: `${API_ORIGIN}/a2a`,
      agUi: `${API_ORIGIN}/ag-ui`,
      agUiCapabilities: `${API_ORIGIN}/ag-ui/capabilities`,
      agentCard: `${API_ORIGIN}/.well-known/agent-card.json`,
      jwks: `${API_ORIGIN}/.well-known/gap-jwks.json`,
    },
  },
  gapCuaStatus: {
    browser: {
      enabled: false,
      trustTier: "T2",
      killSwitchTripped: false,
      cdpEndpoint: null,
      allowedHosts: [],
      webmcpEnabled: true,
      allowScreenshots: false,
      allowSetOfMark: false,
      maxActionsPerSession: 100,
      sessionTimeoutMs: 30000,
    },
    computer: {
      enabled: false,
      trustTier: "T2",
      isolation: "sandboxed",
      driver: "sandboxed",
      killSwitchTripped: false,
      allowedApps: [],
      deniedAppsCount: 23,
      allowScreenshots: false,
      allowSetOfMark: false,
      maxActionsPerSession: 100,
      sessionTimeoutMs: 30000,
    },
    responseCacheExcludesCua: true,
    executionTierPriority: true,
  },
  gapRouterConfig: {
    provider: "local",
    endpoint: null,
    model: null,
    apiKeyEnv: null,
    pqcTlsMode: "hybrid_preferred",
    timeoutMs: 400,
    minConfidence: null,
    maxLen: null,
    activeBackend: "local:colima-s1-calibrated",
    usingNativeS1: false,
    degradedWarning: null,
  },
  checkReleaseUpdate: {
    currentVersion: "0.4.0",
    latestVersion: "0.4.0",
    updateAvailable: false,
    releaseUrl: "https://github.com/vnknowledge2014/omni-colima-ui/releases/tag/v0.4.0",
    releaseName: "v0.4.0",
    releaseNotes: "",
    hasSignedManifest: false,
    noPublishedRelease: false,
    source: "github_releases_api",
  },
  systemCheck: {
    os: "macos",
    arch: "aarch64",
    colima_installed: true,
    docker_installed: true,
    lima_installed: true,
    colima_version: "colima version 0.10.3",
    docker_version: "29.2.1",
    lima_version: "2.0.3",
    instances: [
      {
        name: "default",
        status: "Running",
        arch: "aarch64",
        cpus: 4,
        memory: 8589934592,
        disk: 64424509440,
        runtime: "docker",
        address: "192.168.106.2",
        kubernetes: true,
      },
    ],
  },
  instances: [
    {
      name: "default",
      status: "Running",
      arch: "aarch64",
      cpus: 4,
      memory: 8589934592,
      disk: 64424509440,
      runtime: "docker",
      address: "192.168.106.2",
      kubernetes: true,
    },
  ],
  containers: [
    {
      Id: "c1234567890",
      Names: "/e2e-nginx",
      Image: "nginx:alpine",
      State: "running",
      Status: "Up 10 minutes",
      Ports: "0.0.0.0:8080->80/tcp",
      CreatedAt: "2026-12-10T00:00:00Z",
      Size: "48MB",
      Command: "nginx -g 'daemon off;'",
    },
  ],
  images: [
    {
      Id: "sha256:img11223344",
      Repository: "nginx",
      Tag: "latest",
      Size: "192 MB",
      CreatedAt: "2026-12-10T00:00:00Z",
    },
  ],
  inspectImage: JSON.stringify([{ Id: "sha256:img11223344", Architecture: "arm64", Os: "linux" }], null, 2),
  imageLayers: {
    image: "nginx:latest",
    architecture: "arm64",
    os: "linux",
    digest: "sha256:img11223344",
    totalSizeBytes: 192_000_000,
    layerCount: 2,
    layers: [
      {
        id: "sha256:l1",
        createdAt: "2026-12-10",
        createdBy: "CMD [\"nginx\",\"-g\",\"daemon off;\"]",
        size: "0B",
        sizeBytes: 0,
        comment: "",
        emptyLayer: true,
      },
      {
        id: "sha256:l2",
        createdAt: "2026-12-10",
        createdBy: "apk add --no-cache nginx",
        size: "25MB",
        sizeBytes: 25_000_000,
        comment: "",
        emptyLayer: false,
      },
    ],
  },
  imageFsPreview: {
    path: "/etc/nginx.conf",
    content: "worker_processes auto;",
    truncated: false,
    isBinary: false,
    sizeBytes: 22,
  },
  buildxList: [
    {
      name: "default",
      driver: "docker",
      endpoint: "unix:///var/run/docker.sock",
      status: "running",
      isDefault: true,
      platforms: ["linux/arm64"],
      nodes: [],
    },
    {
      name: "multiarch",
      driver: "docker-container",
      endpoint: "colima",
      status: "running",
      isDefault: false,
      platforms: ["linux/arm64", "linux/amd64"],
      nodes: [],
    },
  ],
  sandboxList: [
    {
      id: "sb-matrix01",
      name: "agent-fix",
      repoPath: "/Users/dev/demo-repo",
      reference: "main",
      baseCommit: "deadbeef1234",
      image: "ubuntu:24.04",
      workspacePath: "/Users/dev/.colima-ui/sandboxes/sb-matrix01/workspace",
      containerId: null,
      containerName: "colimaui-sb-matrix01",
      allowNetwork: false,
      workspaceOnly: true,
      status: "workspace_ready",
      createdAt: "2026-12-14T00:00:00Z",
    },
  ],
  sandboxBranches: [{ name: "main", commit: "deadbeef", isHead: true }],
  sandboxDiff: {
    id: "sb-matrix01",
    baseCommit: "deadbeef",
    filesChanged: 1,
    insertions: 2,
    deletions: 0,
    truncated: false,
    diff: "+fixed",
  },
  k8sContexts: "colima\nkind-prod",
  k8sCurrentContext: "colima",
  k8sCheck: "Kubernetes control plane is running at https://127.0.0.1:6443",
  k8sNamespaces: [{ name: "default", status: "Active", age: "2026-12-01T00:00:00Z" }],
  k8sPfList: "",
  k8sCrds: JSON.stringify({ items: [] }),
  k8sPods: [
    {
      name: "web-api-7d9",
      namespace: "default",
      status: "Running",
      ready: "1/1",
      restarts: "0",
      age: "2026-12-10T00:00:00Z",
      node: "colima",
    },
  ],
  k8sResources: JSON.stringify({
    items: [
      {
        metadata: {
          name: "web-api",
          namespace: "default",
          creationTimestamp: "2026-12-10T00:00:00Z",
        },
        spec: {
          replicas: 2,
          template: {
            spec: { containers: [{ name: "web", image: "nginx:1.27" }] },
          },
        },
        status: { readyReplicas: 2, availableReplicas: 2 },
      },
    ],
  }),
  k8sDescribe: "Name: web-api\nNamespace: default\nReplicas: 2 desired | 2 ready",
  k8sYaml: "apiVersion: apps/v1\nkind: Deployment\nmetadata:\n  name: web-api\n",
  k8sRoutes: {
    available: false,
    routes: [],
    hint: "OpenShift Route API (route.openshift.io) is not installed on this cluster.",
  },
  k8sWorkloadExport: {
    kind: "Deployment",
    sourceName: "web-api",
    sourceNamespace: "default",
    targetName: "web-api",
    targetNamespace: "default",
    targetContext: null,
    strippedFields: ["status", "metadata.uid", "spec.template.spec.nodeName"],
    warnings: ["References PersistentVolumeClaim 'web-pvc' (ensure PVC exists in target cluster/namespace)"],
    cleanYaml: "apiVersion: apps/v1\nkind: Deployment\nmetadata:\n  name: web-api\n  namespace: default\n",
  },
  cliInstallStatus: {
    status: "missing",
    installedPath: null,
    bundledPath: "/Applications/ColimaUI.app/Contents/Resources/resources/bin/cui",
    targetPath: "/usr/local/bin/cui",
    translocated: false,
    canInstall: true,
    version: "0.4.0",
    manualCommand: "sudo ln -sf '/Applications/ColimaUI.app/Contents/Resources/resources/bin/cui' '/usr/local/bin/cui'",
    hint: null,
  },
  registryPresets: [
    {
      id: "dockerhub",
      name: "Docker Hub",
      server: "docker.io",
      category: "public",
      hint: "Default public & Docker Hub Pro registry",
    },
  ],
  registryList: [],
  registryProxyGet: {
    mode: "inherited",
    httpProxy: "",
    httpsProxy: "",
    noProxy: "localhost,127.0.0.1",
  },
  tlsTrustStatus: {
    osRootsLoaded: 150,
    mozillaRootsLoaded: 140,
    customEnvRootsLoaded: 0,
    totalRoots: 290,
    osErrors: [],
    customCaEnvVar: null,
  },
  composeList: [],
  volumes: [],
  networks: [],
  limaList: [],
  engineResources: null,
  systemCapabilities: [],
  platform: { os: "macos", arch: "aarch64", wsl: false, wsl_available: false, package_managers: [] },
  autostartStatus: { enabled: false },
  runtimeInfo: "docker",
  secretStoreStatus: {
    backend: "macos-keychain",
    storedProviders: [],
    migratedCount: 0,
    plaintextRemaining: 0,
  },
  containerModes: {
    profile: "default",
    activeMode: "normal",
    autoSave: true,
    confirmBeforeSwitch: false,
    linkVmResources: false,
    autoRestartVm: false,
    pinnedContainers: ["traefik"],
    lastSwitchedAt: 1700000000,
    inSync: true,
    liveRunningCount: 1,
    unsavedAdded: [],
    unsavedRemoved: [],
    modes: [
      { mode: "minimum", initialized: false, savedCount: 0, containers: [], updatedAt: 0, source: "none", vmProfile: { cpu: 2, memoryGib: 4 } },
      { mode: "normal", initialized: true, savedCount: 1, containers: [{ name: "web", lastId: "c1", image: "nginx:latest", desiredState: "running" }], updatedAt: 1700000000, source: "auto", vmProfile: { cpu: 4, memoryGib: 8 } },
      { mode: "maximum", initialized: false, savedCount: 0, containers: [], updatedAt: 0, source: "none", vmProfile: { cpu: 8, memoryGib: 16 } },
    ],
  },
  previewContainerModeSwitch: {
    currentMode: "normal",
    targetMode: "minimum",
    needsInit: true,
    toStart: [],
    toStop: [],
    unchanged: [],
    missing: [],
    currentRunning: ["web"],
    allExisting: ["web"],
    vmResourceChange: null,
  },
};

async function installMatrixRoutes(page: Page) {
  await page.route(`${API_ORIGIN}/**`, async (route: Route) => {
    const req = route.request();
    const url = new URL(req.url());

    if (req.method() === "OPTIONS") {
      await route.fulfill({ status: 204 });
      return;
    }
    if (url.pathname === "/api/health") {
      await route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({ ok: true, protocol: "gap-v2.0.1", service: "colima-ui" }),
      });
      return;
    }
    if (url.pathname === "/graphql/stream") {
      await route.fulfill({
        status: 200,
        contentType: "text/event-stream",
        body: ": keepalive\n\n",
      });
      return;
    }
    if (url.pathname !== "/graphql") {
      await route.fulfill({ status: 404, body: "Not found" });
      return;
    }

    const body = (req.postDataJSON() ?? {}) as {
      query?: string;
      variables?: Record<string, unknown>;
    };
    const q = body.query ?? "";
    const vars = body.variables ?? {};

    if (q.includes("gap {") && q.includes("decide(")) {
      await route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          data: {
            gap: {
              decide: {
                status: "COMPLETED",
                model: "laya-candle",
                router: "s1:laya-candle",
                inputTokens: 38,
                outputTokens: 0,
                warning: null,
                answers: [
                  {
                    key: "safe_to_heal",
                    kind: "NOUL",
                    choice: null,
                    score: null,
                    noul: 0.84,
                    yes: true,
                    confidence: 0.84,
                    probabilities: [
                      { key: "yes", probability: 0.84 },
                      { key: "no", probability: 0.16 },
                    ],
                  },
                ],
              },
            },
          },
        }),
      });
      return;
    }

    if (q.includes("__metaGraph")) {
      await route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          data: {
            __metaGraph: {
              generation: 1,
              groupCount: 321,
              tokensEstimate: 100,
              branches: [],
            },
          },
        }),
      });
      return;
    }

    const opMatch = q.match(/\{\s*([A-Za-z0-9_]+)\s*(?:\(|{|\s)/);
    const opName = opMatch?.[1] ?? "";

    let payload: unknown = [];
    if (opName === "imageFsBrowse") {
      const path = String((vars.input as Record<string, unknown> | undefined)?.path ?? "/");
      payload =
        path === "/etc"
          ? [
              {
                name: "nginx.conf",
                path: "/etc/nginx.conf",
                isDir: false,
                isSymlink: false,
                size: 22,
                mode: "-rw-r--r--",
                modified: "",
              },
            ]
          : [
              {
                name: "etc",
                path: "/etc",
                isDir: true,
                isSymlink: false,
                size: 0,
                mode: "drwxr-xr-x",
                modified: "",
              },
            ];
    } else if (opName === "gapSetRouterConfig") {
      await route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          data: {
            gapSetRouterConfig: {
              ok: true,
              data: {
                restartRequired: false,
                appliedLive: true,
                router: {
                  ...MATRIX_OP_DATA.gapRouterConfig,
                  provider: "laya_candle",
                  activeBackend: "s1:laya-candle",
                  usingNativeS1: true,
                },
              },
            },
          },
        }),
      });
      return;
    } else if (opName in MATRIX_OP_DATA) {
      payload = MATRIX_OP_DATA[opName];
    }

    await route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({ data: { [opName || "unknown"]: { ok: true, data: payload } } }),
    });
  });
}

async function assertNoHorizontalOverflow(page: Page, contextLabel: string) {
  const overflow = await page.evaluate(
    () => document.documentElement.scrollWidth > window.innerWidth + 1,
  );
  expect(overflow, `Horizontal overflow at ${contextLabel}`).toBe(false);
}

async function assertSidebarGeometry(
  page: Page,
  contextLabel: string,
  expectCollapsed: boolean,
) {
  const metrics = await page.evaluate(() => {
    const aside = document.querySelector<HTMLElement>("aside.sidebar");
    if (!aside) return null;
    const asideRect = aside.getBoundingClientRect();
    const logoRect = document.querySelector<HTMLElement>(".sidebar-logo")?.getBoundingClientRect() ?? null;
    const bellRect = document.querySelector<HTMLElement>(".notif-button")?.getBoundingClientRect() ?? null;
    const svgs = Array.from(document.querySelectorAll<SVGElement>("aside.sidebar .nav-item svg")).map(
      (svg) => {
        const r = svg.getBoundingClientRect();
        return { width: r.width, height: r.height };
      },
    );
    return {
      collapsed: aside.classList.contains("collapsed"),
      asideLeft: asideRect.left,
      asideRight: asideRect.right,
      logoRect: logoRect ? { left: logoRect.left, right: logoRect.right } : null,
      bellRect: bellRect ? { left: bellRect.left, right: bellRect.right } : null,
      svgs,
    };
  });
  expect(metrics, `Sidebar present at ${contextLabel}`).not.toBeNull();
  if (!metrics) return;
  expect(metrics.collapsed, `Sidebar collapse state at ${contextLabel}`).toBe(expectCollapsed);
  expect(metrics.svgs.length).toBeGreaterThan(10);
  for (const box of metrics.svgs) {
    expect(box.width, `Sidebar SVG width at ${contextLabel}`).toBeGreaterThanOrEqual(14);
    expect(box.width, `Sidebar SVG width at ${contextLabel}`).toBeLessThanOrEqual(22);
    expect(box.height, `Sidebar SVG height at ${contextLabel}`).toBeGreaterThanOrEqual(14);
    expect(box.height, `Sidebar SVG height at ${contextLabel}`).toBeLessThanOrEqual(22);
  }
  if (expectCollapsed && metrics.logoRect && metrics.bellRect) {
    expect(metrics.logoRect.left, `Collapsed logo left at ${contextLabel}`).toBeGreaterThanOrEqual(
      metrics.asideLeft - 0.5,
    );
    expect(metrics.bellRect.right, `Collapsed bell right at ${contextLabel}`).toBeLessThanOrEqual(
      metrics.asideRight + 0.5,
    );
  }
}

async function assertConsistentCheckboxes(page: Page, contextLabel: string) {
  const boxes = await page.evaluate(() => {
    const els = Array.from(document.querySelectorAll<HTMLInputElement>('input[type="checkbox"]'));
    return els
      .filter((el) => !el.closest(".toggle-switch"))
      .map((el) => {
        const rect = el.getBoundingClientRect();
        const cs = getComputedStyle(el);
        return {
          visible: rect.width > 0 && rect.height > 0 && cs.visibility !== "hidden",
          width: rect.width,
          height: rect.height,
          appearance: cs.appearance || cs.webkitAppearance,
          backgroundColor: cs.backgroundColor,
          checked: el.checked,
        };
      })
      .filter((item) => item.visible);
  });
  expect(boxes.length, `Visible checkboxes at ${contextLabel}`).toBeGreaterThan(0);
  for (const box of boxes) {
    expect(box.appearance, `Checkbox appearance at ${contextLabel}`).toBe("none");
    expect(box.width, `Checkbox width at ${contextLabel}`).toBeGreaterThanOrEqual(15);
    expect(box.width, `Checkbox width at ${contextLabel}`).toBeLessThanOrEqual(17);
    expect(box.height, `Checkbox height at ${contextLabel}`).toBeGreaterThanOrEqual(15);
    expect(box.height, `Checkbox height at ${contextLabel}`).toBeLessThanOrEqual(17);
    expect(box.backgroundColor, `Not stark white checkbox at ${contextLabel}`).not.toBe(
      "rgb(255, 255, 255)",
    );
  }
}

test.describe("Playwright Visual Matrix QA", () => {
  for (const vp of VIEWPORTS) {
    test(`renders Dashboard, Images+Buildx+Drawer, Sandboxes, Kubernetes+Routes+Migration, and Settings without overflow (${vp.name})`, async ({
      page,
    }) => {
      const pageErrors: string[] = [];
      const consoleErrors: string[] = [];
      page.on("pageerror", (err) => pageErrors.push(err.message));
      page.on("console", (msg) => {
        if (msg.type() === "error") consoleErrors.push(msg.text());
      });

      await page.setViewportSize({ width: vp.width, height: vp.height });
      await installMatrixRoutes(page);
      await page.goto(`/#token=${E2E_TOKEN}`);

      // 1. Dashboard / initial view + shell auto-collapse / drawer / icon geometry
      if (vp.expectDrawer) {
        const navTrigger = page.getByRole("button", { name: /Open navigation/i });
        await expect(navTrigger).toBeVisible({ timeout: 10_000 });
        await navTrigger.click();
        await expect(page.locator("aside.sidebar.drawer-open")).toBeVisible();
        await page.locator('[data-tour-id="nav-dashboard"]').click();
        await expect(page.locator("aside.sidebar.drawer-open")).toHaveCount(0);
        await assertNoHorizontalOverflow(page, `${vp.name}:dashboard`);
      } else {
        await expect(page.locator('[data-tour-id="nav-dashboard"]')).toBeVisible({ timeout: 10_000 });
        await page.locator('[data-tour-id="nav-dashboard"]').click();
        await assertSidebarGeometry(page, `${vp.name}:dashboard`, vp.expectCollapsed);
        await assertNoHorizontalOverflow(page, `${vp.name}:dashboard`);
      }

      if (vp.expectOverlayAi && !vp.expectDrawer) {
        await page.locator('[data-tour-id="nav-ai-chat"]').click();
        await expect(page.locator(".ai-panel.overlay")).toBeVisible();
        await expect(page.locator(".ai-panel-backdrop")).toBeVisible();
        await assertNoHorizontalOverflow(page, `${vp.name}:ai-overlay`);
        await page.locator(".ai-panel-backdrop").click({ position: { x: 24, y: 120 } });
        await expect(page.locator(".ai-panel.overlay")).toBeHidden();
      }

      const openNavIfDrawer = async () => {
        if (vp.expectDrawer) {
          await page.getByRole("button", { name: /Open navigation/i }).click();
          await expect(page.locator("aside.sidebar.drawer-open")).toBeVisible();
        }
      };

      // 1b. Containers -> ContainerModeBar
      await openNavIfDrawer();
      await page.locator('[data-tour-id="nav-containers"]').click();
      await expect(page.getByRole("toolbar", { name: /Container modes/i })).toBeVisible();
      await assertNoHorizontalOverflow(page, `${vp.name}:containers`);

      // 2. Images -> Adaptive vtable -> Priority+ overflow -> Image Inspector Drawer (Layers + Files) -> Buildx Builders
      await openNavIfDrawer();
      await page.locator('[data-tour-id="nav-images"]').click();
      await expect(page.getByText("nginx")).toBeVisible();
      await assertNoHorizontalOverflow(page, `${vp.name}:images`);
      if (vp.width <= 640) {
        const vtableFits = await page.evaluate(() => {
          const el = document.querySelector<HTMLElement>(".vtable-x");
          return el ? el.scrollWidth <= el.clientWidth + 2 : false;
        });
        expect(vtableFits, `Images vtable card mode fits at ${vp.name}`).toBe(true);
        const overflowBtn = page.locator(".content-header-actions .toolbar-overflow .action-overflow-trigger");
        await expect(overflowBtn).toBeVisible();
      }

      await page.getByRole("button", { name: "Inspect nginx:latest", exact: true }).click();
      await expect(page.getByRole("tab", { name: "Layers" })).toBeVisible();
      await page.getByRole("tab", { name: "Layers" }).click();
      await expect(page.getByText(/apk add --no-cache nginx/i)).toBeVisible();
      await page.getByRole("tab", { name: /Files \(Read-Only\)/i }).click();
      await page.getByRole("button", { name: /etc\//i }).click();
      await page.getByRole("button", { name: /nginx\.conf/i }).click();
      await expect(page.getByText("worker_processes auto;")).toBeVisible();
      await assertNoHorizontalOverflow(page, `${vp.name}:images-drawer`);

      await page.getByRole("tab", { name: "Buildx Builders" }).click();
      await expect(page.getByText("Create Multi-Platform Builder")).toBeVisible();
      await expect(page.getByText("multiarch")).toBeVisible();
      await assertNoHorizontalOverflow(page, `${vp.name}:buildx`);

      // 3. Sandboxes
      await openNavIfDrawer();
      await page.locator('[data-tour-id="nav-sandboxes"]').click();
      await expect(page.getByText("agent-fix")).toBeVisible();
      await assertConsistentCheckboxes(page, `${vp.name}:sandboxes`);
      if (vp.width >= 1024) {
        const cbBox = await page
          .getByRole("checkbox", { name: /Allow network access inside sandbox/i })
          .boundingBox();
        const refInputBox = await page
          .locator(".sb-form-grid label.sb-field")
          .last()
          .locator("input, select")
          .boundingBox();
        expect(cbBox, `Sandboxes checkbox box at ${vp.name}`).not.toBeNull();
        expect(refInputBox, `Sandboxes ref input box at ${vp.name}`).not.toBeNull();
        if (cbBox && refInputBox) {
          const cbMid = cbBox.y + cbBox.height / 2;
          const refMid = refInputBox.y + refInputBox.height / 2;
          expect(
            Math.abs(cbMid - refMid),
            `Sandboxes checkbox vertically aligned with adjacent input at ${vp.name}`,
          ).toBeLessThanOrEqual(4);
        }
      }
      await assertNoHorizontalOverflow(page, `${vp.name}:sandboxes`);

      // 4. Kubernetes -> Deployments + Migrate Modal -> OpenShift Routes
      await openNavIfDrawer();
      await page.locator('[data-tour-id="nav-kubernetes"]').click();
      await page.getByRole("button", { name: /^Deployments$/i }).click();
      await expect(page.getByText("web-api")).toBeVisible();
      await assertNoHorizontalOverflow(page, `${vp.name}:k8s-deployments`);

      await page.getByText("web-api").first().click();
      const migrateBtn = page.getByRole("button", { name: "Migrate / YAML", exact: true });
      await expect(migrateBtn).toBeVisible();
      await migrateBtn.click();
      const migrateDialog = page.getByRole("dialog");
      await expect(migrateDialog).toBeVisible();
      await expect(migrateDialog.getByText(/web-pvc/)).toBeVisible();
      await migrateDialog.getByRole("button", { name: /^Close$/i }).click();
      await expect(migrateDialog).toBeHidden();
      await page.getByRole("button", { name: "Close details", exact: true }).click();

      await page.getByRole("button", { name: /^Routes$/i }).click();
      await expect(page.getByText(/OpenShift Route API/i)).toBeVisible();
      await assertNoHorizontalOverflow(page, `${vp.name}:k8s-routes`);

      // 5. Settings -> 5-category accessible tabs, Search Bar, Container Modes, Registries/Proxy, System-1 & GAP v2.0.1 CUA tab
      await openNavIfDrawer();
      await page.locator('[data-tour-id="nav-settings"]').click();
      const searchBox = page.getByRole("searchbox", { name: /Search settings/i });
      await expect(searchBox).toBeVisible();
      const box = await searchBox.boundingBox();
      expect(box).not.toBeNull();
      if (box) {
        expect(box.x + box.width).toBeLessThanOrEqual(vp.width + 1);
      }

      // Verify 5-category navigation rail (sticky left rail on wide panes, horizontal strip on narrow)
      const settingsNav = page.locator("nav.settings-nav");
      await expect(settingsNav).toBeVisible();
      await expect(settingsNav.getByRole("tab")).toHaveCount(5);
      if (vp.width >= 1440) {
        const layoutBox = await page.locator(".settings-layout").boundingBox();
        expect(layoutBox).not.toBeNull();
        if (layoutBox) {
          expect(layoutBox.width).toBeGreaterThan(950);
        }
      }

      // General tab (default): Updates & Announcements checkbox consistency
      await page.getByRole("button", { name: /Check for updates/i }).click();
      await expect(page.getByText(/You are on the latest version/i)).toBeVisible();
      await assertConsistentCheckboxes(page, `${vp.name}:settings-general`);
      const announcementsBox = page.getByRole("checkbox", {
        name: /Show release notes and security advisories/i,
      });
      await announcementsBox.scrollIntoViewIfNeeded();
      await expect(announcementsBox).toBeChecked();
      await announcementsBox.hover();
      const hoveredBg = await announcementsBox.evaluate(
        (el) => getComputedStyle(el).backgroundColor,
      );
      expect(hoveredBg, `Checked hover background stays solid at ${vp.name}`).not.toMatch(
        /rgba\([^)]*,\s*0(\.\d+)?\)|transparent|rgb\(255,\s*255,\s*255\)/,
      );
      await assertNoHorizontalOverflow(page, `${vp.name}:settings-general`);

      // Runtime & Containers tab: Container Modes settings + checkboxes
      await settingsNav.getByRole("tab", { name: /Runtime & Containers/i }).click();
      await expect(page.locator("#settings-container-modes").getByText(/Auto-save last used containers/i)).toBeVisible();
      await assertConsistentCheckboxes(page, `${vp.name}:settings-runtime`);
      await assertNoHorizontalOverflow(page, `${vp.name}:settings-runtime`);

      // Registries & Security tab: Registry Login & Docker Hub preset
      await settingsNav.getByRole("tab", { name: /Registries & Security/i }).click();
      await expect(page.getByText("Registry Login (Keychain)")).toBeVisible();
      await expect(page.locator("option", { hasText: "Docker Hub (docker.io)" })).toHaveCount(1);
      await assertNoHorizontalOverflow(page, `${vp.name}:settings-security`);

      // AI & Decision Engine tab: System-1 live test
      await settingsNav.getByRole("tab", { name: /AI & Decision Engine/i }).click();
      await expect(page.locator("#settings-system1-decision").getByText(/System-1 Decision Engine/i)).toBeVisible();
      await page.getByRole("button", { name: /Run System-1 Test/i }).click();
      await expect(page.getByText(/38 in \/ 0 out tokens/i)).toBeVisible();
      await assertNoHorizontalOverflow(page, `${vp.name}:settings-ai`);

      // Protocol & Extensions tab: Extensions + GAP Explorer
      await settingsNav.getByRole("tab", { name: /Protocol & Extensions/i }).click();
      await expect(page.locator("#settings-extensions").getByText("Declarative Extensions")).toBeVisible();
      await expect(page.getByText("GraphProtocol Audit Pack")).toBeVisible();
      await assertNoHorizontalOverflow(page, `${vp.name}:settings-protocol`);

      // Verify GAP Explorer CUA tab renders cleanly with zero overflow
      await page.getByRole("button", { name: /Open GAP Explorer/i }).click();
      const gapDialog = page.getByRole("dialog");
      await expect(gapDialog).toBeVisible();
      await gapDialog.getByRole("tab", { name: /System-1 Decide/i }).click();
      await expect(gapDialog.getByTestId("gap-decide-panel")).toBeVisible();
      await assertNoHorizontalOverflow(page, `${vp.name}:gap-decide`);
      await gapDialog.getByRole("tab", { name: /Computer-Use \(CUA\)/i }).click();
      await expect(gapDialog.getByTestId("gap-cua-panel")).toBeVisible();
      await assertNoHorizontalOverflow(page, `${vp.name}:gap-cua`);
      await gapDialog.getByRole("button", { name: /^Close$/i }).click();
      await expect(gapDialog).toBeHidden();

      // Verify simulated macOS Overlay traffic-light safe-area (x: 0..84, y: 0..38) on compact/drawer widths
      if (vp.width <= 640) {
        const overlaps = await page.evaluate(() => {
          const shell = document.querySelector<HTMLElement>(".app-layout");
          if (!shell) return ["missing .app-layout"];
          const hadTauri = shell.classList.contains("tauri-app");
          shell.classList.add("tauri-app");
          void shell.offsetHeight;
          const hits: string[] = [];
          const candidates = Array.from(
            document.querySelectorAll<HTMLElement>(
              ".drawer-nav-trigger, .sidebar-header button, .content-header button",
            ),
          );
          for (const el of candidates) {
            const r = el.getBoundingClientRect();
            if (r.width === 0 || r.height === 0) continue;
            const overlapsX = r.left < 84 && r.right > 0;
            const overlapsY = r.top < 38 && r.bottom > 0;
            if (overlapsX && overlapsY) {
              hits.push(`${el.tagName}.${el.className}@(${Math.round(r.left)},${Math.round(r.top)})`);
            }
          }
          if (!hadTauri) shell.classList.remove("tauri-app");
          return hits;
        });
        expect(overlaps, `macOS traffic-light safe-area overlaps at ${vp.name}`).toEqual([]);
      }

      // 6. Help -> Interactive Labs -> Verify Step
      await openNavIfDrawer();
      await page.getByRole("button", { name: "Help", exact: true }).click();
      await page.getByRole("tab", { name: "Interactive Labs" }).click();
      await expect(
        page.getByRole("heading", { name: "GraphProtocol v2.0.1 & PQC Receipt Verification" }),
      ).toBeVisible();
      await page.getByRole("button", { name: "Verify Step" }).first().click();
      await expect(page.getByText("PASSED")).toBeVisible();
      await assertNoHorizontalOverflow(page, `${vp.name}:help-labs`);

      expect(pageErrors, `Uncaught page errors at ${vp.name}`).toEqual([]);
      expect(consoleErrors, `Console errors at ${vp.name}`).toEqual([]);
    });
  }
});
