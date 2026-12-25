import { expect, test, type Page, type Route } from "@playwright/test";

const API_ORIGIN = "http://127.0.0.1:11420";
const E2E_TOKEN = "e2e-web-token-colimaui";

const METAGRAPH_PAYLOAD = {
  generation: 1,
  branchSetHash: "bhash-e2e-123456",
  groupCount: 321,
  tokensEstimate: 100,
  branches: [
    {
      id: "net",
      protocol: "graphql",
      trust: "T0",
      status: "ACTIVE",
      synopsis: "Local .localhost domains & tunnels",
      nodeCategories: ["DomainRoute"],
      edgePredicates: ["ROUTES_TO"],
      operationCount: 13,
      readOnlyCount: 5,
      mutatingCount: 8,
    },
    {
      id: "security",
      protocol: "graphql",
      trust: "T1",
      status: "ACTIVE",
      synopsis: "Trivy scans & policies",
      nodeCategories: ["Vulnerability"],
      edgePredicates: ["HAS_CVE"],
      operationCount: 25,
      readOnlyCount: 10,
      mutatingCount: 15,
    },
    {
      id: "system",
      protocol: "graphql",
      trust: "T0",
      status: "ACTIVE",
      synopsis: "System info, settings, TLS roots & GAP status",
      nodeCategories: ["Setting"],
      edgePredicates: ["CONFIGURES"],
      operationCount: 76,
      readOnlyCount: 45,
      mutatingCount: 31,
    },
    {
      id: "kb",
      protocol: "graphql",
      trust: "T0",
      status: "ACTIVE",
      synopsis: "Knowledge bank, memory & AI chat",
      nodeCategories: ["Article"],
      edgePredicates: ["SOLVES"],
      operationCount: 49,
      readOnlyCount: 24,
      mutatingCount: 25,
    },
    {
      id: "k8s",
      protocol: "graphql",
      trust: "T1",
      status: "ACTIVE",
      synopsis: "Kubernetes & kind cluster control",
      nodeCategories: ["Pod"],
      edgePredicates: ["SCHEDULED_ON"],
      operationCount: 40,
      readOnlyCount: 26,
      mutatingCount: 14,
    },
    {
      id: "docker",
      protocol: "graphql",
      trust: "T0",
      status: "ACTIVE",
      synopsis: "Containers, Images, Volumes & Networks",
      nodeCategories: ["Container"],
      edgePredicates: ["RUNS_IMAGE"],
      operationCount: 86,
      readOnlyCount: 38,
      mutatingCount: 48,
    },
    {
      id: "colima",
      protocol: "graphql",
      trust: "T0",
      status: "ACTIVE",
      synopsis: "Colima & Lima VMs",
      nodeCategories: ["ColimaInstance"],
      edgePredicates: ["RUNS"],
      operationCount: 23,
      readOnlyCount: 9,
      mutatingCount: 14,
    },
    {
      id: "sandbox",
      protocol: "graphql",
      trust: "T0",
      status: "ACTIVE",
      synopsis: "Git-backed AI coding sandboxes, patch export & Scoped MCP",
      nodeCategories: ["Sandbox"],
      edgePredicates: ["CLONED_FROM"],
      operationCount: 9,
      readOnlyCount: 4,
      mutatingCount: 5,
    },
  ],
};

const GAP_STATUS_PAYLOAD = {
  protocolVersion: "2.0.1",
  issuer: "did:web:localhost:colima-ui",
  snapshotGeneration: 1,
  branchSetHash: "bhash-e2e-123456",
  branchCount: 8,
  operationCount: 321,
  readOnlyCount: 164,
  mutatingCount: 157,
  policyVersionHex: "0xdeadbeef12345678",
  policyVersionU64: 1,
  ed25519KeyId: "colima-ed-1",
  mldsa65KeyId: "colima-pqc-1",
  pendingApprovals: 0,
  receiptCount: 1,
  peerInbound: false,
  snapshotCacheHit: true,
  responseCacheEnabled: false,
  operationCacheEnabled: true,
  preParseResponseCache: false,
  ipcFraming: "gapb-v1+ndjson",
  ipcSocketPath: "/tmp/colima-e2e-hub.sock",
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
};

function wrapOp(op: string, data: unknown, includeReceipt = false) {
  return {
    data: { [op]: { ok: true, data } },
    extensions: {
      gap: { cost: { actual: 1, planned: 3 }, generation: 1, partial: false },
      ...(includeReceipt
        ? {
            executionReceipt: {
              id: "urn:uuid:rcpt-e2e-99",
              issuer: "did:web:localhost:colima-ui",
              proof: [{ cryptosuite: "mldsa65-jcs-2026" }],
            },
          }
        : {}),
    },
  };
}

async function installWebBackendRoutes(page: Page) {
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
        body: JSON.stringify({
          ok: true,
          protocol: "gap-v2.0.1",
          service: "colima-ui",
        }),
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

    const auth = req.headers()["authorization"] ?? "";
    if (auth !== `Bearer ${E2E_TOKEN}`) {
      await route.fulfill({
        status: 401,
        contentType: "application/json",
        body: JSON.stringify({ errors: [{ message: "Unauthorized" }] }),
      });
      return;
    }

    const body = (req.postDataJSON() ?? {}) as {
      query?: string;
      operationName?: string | null;
      variables?: Record<string, unknown>;
      extensions?: { gap?: { features?: string[] } };
    };
    const q = body.query ?? "";
    const vars = body.variables ?? {};
    const wantReceipt =
      body.extensions?.gap?.features?.includes("executionReceipt") === true;

    if (q.includes("__metaGraph") && !q.includes("explain")) {
      await route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          data: { __metaGraph: METAGRAPH_PAYLOAD },
          extensions: {
            gap: { cost: { actual: 1, planned: 3 }, generation: 1, partial: false },
            ...(wantReceipt
              ? {
                  executionReceipt: {
                    id: "urn:uuid:rcpt-e2e-metagraph",
                    proof: [{ cryptosuite: "mldsa65-jcs-2026" }],
                  },
                }
              : {}),
          },
        }),
      });
      return;
    }

    if (q.includes("explain(") || body.operationName === "GapExplain") {
      const doc = String(vars.doc ?? "");
      if (doc.includes("__metaGraph")) {
        await route.fulfill({
          status: 200,
          contentType: "application/json",
          body: JSON.stringify({
            data: null,
            errors: [
              {
                message:
                  "built-in discovery/introspection root field `__metaGraph` is not planned as a branch Fetch",
                extensions: { code: "GAP_UNSUPPORTED_FEATURE" },
              },
            ],
          }),
        });
        return;
      }
      await route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          data: {
            gap: {
              explain: {
                plan: { operationKind: "query", maxDepth: 2, aliasCount: 0, decision: "ALLOW" },
                branchesTouched: ["docker"],
                estimatedCost: 1,
                pushdowns: ["containers"],
                warnings: [],
              },
            },
          },
        }),
      });
      return;
    }

    if (q.includes("__search(") || body.operationName === "GapSearch") {
      await route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          data: {
            __search: { tokensEstimate: 45, abstained: false, hits: [] },
          },
        }),
      });
      return;
    }

    const opMatch = q.match(/\{\s*([A-Za-z0-9_]+)\s*(?:\(|{|\s)/);
    const opName = opMatch?.[1] ?? "";

    const OP_DATA: Record<string, unknown> = {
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
      gapStatus: GAP_STATUS_PAYLOAD,
      cliInstallStatus: {
        status: "missing",
        installedPath: null,
        bundledPath: "/Applications/ColimaUI.app/Contents/Resources/resources/bin/cui",
        targetPath: "/usr/local/bin/cui",
        translocated: false,
        canInstall: true,
        version: "0.4.0",
        manualCommand:
          "sudo mkdir -p '/usr/local/bin' && sudo ln -sf '/Applications/ColimaUI.app/Contents/Resources/resources/bin/cui' '/usr/local/bin/cui'",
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
        {
          id: "ghcr",
          name: "GitHub Container Registry",
          server: "ghcr.io",
          category: "public",
          hint: "Use a GitHub PAT with write:packages",
        },
      ],
      registryList: [],
      extensionsList: [],
      labsList: [],
      registryProxyGet: {
        mode: "inherited",
        httpProxy: "",
        httpsProxy: "",
        noProxy: "localhost,127.0.0.1",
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
      ],
      imageLayers: {
        image: "nginx:alpine",
        architecture: "arm64",
        os: "linux",
        digest: "sha256:abc",
        totalSizeBytes: 25_000_000,
        layerCount: 1,
        layers: [],
      },
      imageFsBrowse: [],
      k8sRoutes: {
        available: false,
        routes: [],
        hint: "OpenShift Route API (route.openshift.io) is not installed on this cluster.",
      },
      gapReceipts: [],
      gapApprovals: { pending: [], pendingCount: 0, tasks: [] },
      containerModes: {
        profile: "default",
        activeMode: "normal",
        autoSave: true,
        confirmBeforeSwitch: false,
        linkVmResources: false,
        autoRestartVm: false,
        pinnedContainers: [],
        lastSwitchedAt: 1700000000,
        inSync: true,
        liveRunningCount: 1,
        unsavedAdded: [],
        unsavedRemoved: [],
        modes: [
          { mode: "minimum", initialized: false, savedCount: 0, containers: [], updatedAt: 0, source: "none", vmProfile: { cpu: 2, memoryGib: 4 } },
          { mode: "normal", initialized: true, savedCount: 1, containers: [{ name: "e2e-nginx", lastId: "c1234567890", image: "nginx:latest", desiredState: "running" }], updatedAt: 1700000000, source: "auto", vmProfile: { cpu: 4, memoryGib: 8 } },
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
        currentRunning: ["e2e-nginx"],
        allExisting: ["e2e-nginx"],
        vmResourceChange: null,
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
            status: "Stopped",
            arch: "x86_64",
            cpus: 8,
            memory: 25769803776,
            disk: 85899345920,
            runtime: "docker",
            address: "",
            kubernetes: false,
          },
        ],
      },
      instances: [
        {
          name: "default",
          status: "Stopped",
          arch: "x86_64",
          cpus: 8,
          memory: 25769803776,
          disk: 85899345920,
          runtime: "docker",
          address: "",
          kubernetes: false,
        },
      ],
      containers: [
        {
          Id: "c1234567890",
          Names: "/e2e-nginx",
          Image: "nginx:latest",
          State: "running",
          Status: "Up 5 minutes",
          Ports: "0.0.0.0:8080->80/tcp",
          CreatedAt: "2026-11-10T00:00:00Z",
          Size: "192MB",
          Command: "nginx -g 'daemon off;'",
        },
      ],
      images: [
        {
          Id: "sha256:img11223344",
          Repository: "nginx",
          Tag: "latest",
          Size: "192 MB",
          CreatedAt: "2026-11-10T00:00:00Z",
        },
      ],
      volumes: [
        {
          Name: "pg_data",
          Driver: "local",
          Mountpoint: "/var/lib/docker/volumes/pg_data/_data",
          Scope: "local",
          Labels: "",
        },
      ],
      networks: [
        {
          Id: "net123",
          Name: "bridge",
          Driver: "bridge",
          Scope: "local",
          Ipv6: "false",
          Internal: "false",
          Labels: "",
        },
      ],
      composeList: [],
      k8sCheck: false,
      kindList: "No kind clusters found.",
      limaList: [],
      engineResources: null,
      systemCapabilities: [],
      platform: { os: "macos", arch: "aarch64", wsl: false, wsl_available: false, package_managers: [] },
      autostartStatus: { enabled: false },
      runtimeInfo: "docker",
      tlsTrustStatus: {
        osRootsLoaded: 150,
        mozillaRootsLoaded: 140,
        customEnvRootsLoaded: 0,
        totalRoots: 290,
        osErrors: [],
        customCaEnvVar: null,
      },
      localDomainsStatus: { running: false, domains: [], routes: [] },
      shareTunnelStatus: { active: false, tunnels: [] },
      proStatus: { licensed: false, licenseEmail: null },
      entitlementCheck: { licensed: false },
      telemetryShouldPrompt: false,
      announcements: [],
      aiHistory: [],
      aiConversations: [],
      appContext: "ColimaUI v0.4.0 E2E",
      kbQuery: { context_text: "" },
      kbMemorySearch: [],
      kbMemoriesAll: [],
      colimaConfig: { yaml: "cpu: 8\nmemory: 24\ndisk: 80\n", path: "~/.colima/default/colima.yaml", mtime: 1 },
      selfHealConfig: { enabled: false, rules: [] },
      selfHealRules: [],
      selfHealLog: [],
    };

    const payload = opName in OP_DATA ? OP_DATA[opName] : [];
    await route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify(wrapOp(opName || "unknown", payload, wantReceipt)),
    });
  });

  // Intercept browser-mode streaming request to local Ollama
  await page.route("http://**/api/chat", async (route: Route) => {
    const ndjson = `${JSON.stringify({
      message: {
        content:
          "Docker Engine is reachable.\n\n[SUGGEST: Verify connectivity | Check if Docker daemon responds]\n",
      },
    })}\n`;
    await route.fulfill({
      status: 200,
      contentType: "application/x-ndjson",
      body: ndjson,
    });
  });
}

test.describe("ColimaUI Web Mode E2E", () => {
  test("navigates across pages cleanly, renders fixed GAP Explorer & Command Center, and keeps zero horizontal overflow", async ({
    page,
  }) => {
    const pageErrors: string[] = [];
    page.on("pageerror", (err) => pageErrors.push(err.message));

    await installWebBackendRoutes(page);
    await page.setViewportSize({ width: 1280, height: 800 });
    await page.goto(`/#token=${E2E_TOKEN}`);

    await expect(page.getByText("VM Instances")).toBeVisible({ timeout: 10_000 });

    // Check key navigation pages for clean layout & zero horizontal overflow
    for (const label of ["Instances", "Containers", "Images", "Volumes", "Networks", "Settings"]) {
      await page.getByRole("button", { name: new RegExp(`^${label}$`, "i") }).click();
      const overflow = await page.evaluate(
        () => document.documentElement.scrollWidth > window.innerWidth,
      );
      expect(overflow, `Horizontal overflow detected on ${label}`).toBe(false);
    }

    // Settings shows bumped version v0.4.0 & GitHub Releases update checker text
    await expect(page.locator("#settings-about").getByText("About ColimaUI")).toBeVisible();
    await expect(page.locator("#settings-about").getByText(/v0\.4\.0/i)).toBeVisible();
    await expect(
      page.locator("#settings-updates").getByText(/Checks the latest ColimaUI release on GitHub Releases/i),
    ).toBeVisible();

    // Verify 5-category tabs and switch to Protocol & Extensions to open GAP Explorer
    await expect(page.getByRole("tab")).toHaveCount(5);
    await page.getByRole("tab", { name: /Protocol & Extensions/i }).click();

    // GraphProtocol Explorer fixes (branch count, built-in Explain, Cost & Inspect Receipt)
    await page.getByRole("button", { name: /Open GAP Explorer/i }).click();
    const dialog = page.getByRole("dialog");
    await expect(dialog).toBeVisible();
    await expect(
      dialog.getByText(/Gen #1 · 8 branches · 321 ops · ~100 tokens/i),
    ).toBeVisible();
    await expect(dialog.getByText(/321 branches/i)).toHaveCount(0);

    await dialog.getByRole("button", { name: /^Explain$/i }).click();
    await expect(dialog.getByTestId("gap-explain-report")).toBeVisible();
    await expect(dialog.getByText(/is not planned as a branch Fetch/i)).toHaveCount(0);

    await dialog.getByLabel(/Attach W3C VC/i).check();
    await dialog.getByRole("button", { name: /^Execute$/i }).click();
    const costBar = dialog.getByTestId("gap-policy-cost-bar");
    await expect(costBar).toBeVisible();
    await expect(costBar).toContainText("ALLOW");
    await expect(costBar).toContainText("1 / 3");
    await expect(dialog.getByRole("button", { name: /Inspect Receipt/i })).toBeVisible();

    await dialog.getByRole("button", { name: /Close/i }).click();
    await expect(dialog).toBeHidden();

    // Command Center fixes (scoped model resolution, clean [SUGGEST] chip)
    await page.locator("button.ai-bubble-trigger").click();
    const input = page.getByPlaceholder(/Type a message/i);
    await expect(input).toBeVisible();
    await input.fill("Check connectivity");
    await page.getByRole("button", { name: /Send message/i }).click();

    await expect(page.getByText(/Docker Engine is reachable\./i)).toBeVisible();
    await expect(page.getByText(/No AI model selected/i)).toHaveCount(0);
    await expect(
      page.getByRole("button", { name: /Send suggestion: Verify connectivity/i }),
    ).toHaveText("Verify connectivity");
    await expect(page.getByText(/\[SUGGEST:/i)).toHaveCount(0);

    expect(pageErrors).toEqual([]);
  });
});
