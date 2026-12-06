import { describe, it, expect, afterEach, vi } from "vitest";
import { render, cleanup, screen, fireEvent } from "@testing-library/svelte";

import LocalDomainsCard from "./LocalDomainsCard.svelte";

interface LocalCaStatus {
  initialized: boolean;
  certPath: string;
  fingerprintSha256: string;
  trustedByOs: boolean;
  permittedSuffix: string;
  excludedIps: string[];
  trustInstructions?: string;
}

interface LocalDomainsStatus {
  running: boolean;
  tlsEnabled: boolean;
  httpPort: number;
  httpsPort: number;
  steppedAside: boolean;
  conflictPort?: number | null;
  conflictContainer?: string | null;
  conflictReason?: string | null;
  routeCount: number;
  lastError?: string | null;
  caStatus: LocalCaStatus;
}

interface LocalDomainsRoute {
  hostname: string;
  containerId: string;
  containerName: string;
  composeProject?: string | null;
  composeService?: string | null;
  upstreamAddr: string;
  upstreamPort: number;
  httpUrl: string;
  httpsUrl?: string | null;
  active: boolean;
}

function makeStatus(over: Partial<LocalDomainsStatus> = {}): LocalDomainsStatus {
  return {
    running: true,
    tlsEnabled: true,
    httpPort: 8080,
    httpsPort: 8443,
    steppedAside: false,
    conflictPort: null,
    conflictContainer: null,
    conflictReason: null,
    routeCount: 2,
    lastError: null,
    caStatus: {
      initialized: true,
      certPath: "/Users/dev/.colima-ui/local-ca/ca.crt.pem",
      fingerprintSha256: "AA:BB:CC:DD",
      trustedByOs: false,
      permittedSuffix: ".colima.localhost",
      excludedIps: ["0.0.0.0/0", "::/0"],
      trustInstructions:
        'security add-trusted-cert -r trustRoot -k ~/Library/Keychains/login.keychain-db "/Users/dev/.colima-ui/local-ca/ca.crt.pem"',
    },
    ...over,
  };
}

function makeRoutes(): LocalDomainsRoute[] {
  return [
    {
      hostname: "api.colima.localhost",
      containerId: "cid-1",
      containerName: "api",
      composeProject: "shop",
      composeService: "api",
      upstreamAddr: "127.0.0.1:4000",
      upstreamPort: 4000,
      httpUrl: "http://api.colima.localhost:8080",
      httpsUrl: "https://api.colima.localhost:8443",
      active: true,
    },
    {
      hostname: "web.colima.localhost",
      containerId: "cid-2",
      containerName: "web",
      composeProject: null,
      composeService: null,
      upstreamAddr: "127.0.0.1:3000",
      upstreamPort: 3000,
      httpUrl: "http://web.colima.localhost:8080",
      httpsUrl: null,
      active: true,
    },
  ];
}

afterEach(cleanup);

describe("LocalDomainsCard", () => {
  it("renders active *.colima.localhost routes with copy buttons and CA NameConstraints badge", () => {
    const onCopyUrl = vi.fn();
    render(LocalDomainsCard, {
      status: makeStatus(),
      routes: makeRoutes(),
      onCopyUrl,
    });

    expect(screen.getByTestId("proxy-running-pill")).toHaveTextContent("Listening on :8080");
    expect(screen.getByText("http://api.colima.localhost:8080")).toBeInTheDocument();
    expect(screen.getByText("https://api.colima.localhost:8443")).toBeInTheDocument();
    expect(screen.getByText("127.0.0.1:4000")).toBeInTheDocument();
    expect(screen.getByText("shop/api")).toBeInTheDocument();
    expect(screen.getByTestId("ca-name-constraints-badge")).toHaveTextContent(
      "NameConstraints: .colima.localhost only, IPs excluded",
    );
    expect(screen.getByText("Trust CA")).toBeInTheDocument();
  });

  it("displays step_aside banner and pill when a container claims the proxy port", () => {
    render(LocalDomainsCard, {
      status: makeStatus({
        running: false,
        steppedAside: true,
        conflictPort: 8080,
        conflictContainer: "traefik-edge",
      }),
      routes: [],
    });

    expect(screen.getByTestId("step-aside-pill")).toHaveTextContent("Stepped Aside (port 8080)");
    const banner = screen.getByTestId("step-aside-banner");
    expect(banner).toHaveTextContent("yielded port 8080");
    expect(banner).toHaveTextContent("traefik-edge");
  });

  it("triggers copy, proxy toggle, and CA initialization callbacks", async () => {
    const onCopyUrl = vi.fn();
    const onToggleProxy = vi.fn();
    const onInitCa = vi.fn();

    render(LocalDomainsCard, {
      status: makeStatus({
        running: false,
        tlsEnabled: false,
        caStatus: {
          initialized: false,
          certPath: "/Users/dev/.colima-ui/local-ca/ca.crt.pem",
          fingerprintSha256: "",
          trustedByOs: false,
          permittedSuffix: ".colima.localhost",
          excludedIps: ["0.0.0.0/0", "::/0"],
        },
      }),
      routes: makeRoutes(),
      onCopyUrl,
      onToggleProxy,
      onInitCa,
    });

    await fireEvent.click(screen.getByLabelText("Copy http://api.colima.localhost:8080"));
    expect(onCopyUrl).toHaveBeenCalledWith("http://api.colima.localhost:8080");

    await fireEvent.click(screen.getByRole("button", { name: "Start Proxy" }));
    expect(onToggleProxy).toHaveBeenCalledWith(true, {
      httpPort: 8080,
      httpsPort: 8443,
      tlsEnabled: false,
    });

    await fireEvent.click(screen.getByRole("button", { name: "Initialize CA" }));
    expect(onInitCa).toHaveBeenCalledTimes(1);
  });
});
