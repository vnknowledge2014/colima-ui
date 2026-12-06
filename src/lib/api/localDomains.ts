import { call } from "./client";

export interface LocalDomainsRoute {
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

export interface LocalCaStatus {
  initialized: boolean;
  certPath: string;
  fingerprintSha256: string;
  trustedByOs: boolean;
  permittedSuffix: string;
  excludedIps: string[];
  trustInstructions?: string;
}

export interface LocalDomainsStatus {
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

export interface ToggleProxyOptions {
  httpPort: number;
  httpsPort: number;
  tlsEnabled: boolean;
}

export const localDomainsApi = {
  getStatus: () =>
    call<LocalDomainsStatus>("get_local_domains_status", undefined, "GET", "/api/local-domains/status"),
  list: () =>
    call<LocalDomainsRoute[]>("list_local_domains", undefined, "GET", "/api/local-domains"),
  start: (opts: Partial<ToggleProxyOptions> = {}) =>
    call<LocalDomainsStatus>(
      "start_local_domains_proxy",
      { httpPort: opts.httpPort, httpsPort: opts.httpsPort, tlsEnabled: opts.tlsEnabled },
      "POST",
      "/api/local-domains/start",
      undefined,
      opts,
    ),
  stop: () =>
    call<LocalDomainsStatus>("stop_local_domains_proxy", undefined, "POST", "/api/local-domains/stop"),
  refresh: () =>
    call<LocalDomainsRoute[]>("refresh_local_domains", undefined, "POST", "/api/local-domains/refresh"),
  getCaStatus: () =>
    call<LocalCaStatus>("get_local_ca_status", undefined, "GET", "/api/local-domains/ca/status"),
  initCa: () =>
    call<LocalCaStatus>("init_local_ca", undefined, "POST", "/api/local-domains/ca/init"),
  installCa: () =>
    call<LocalCaStatus>("install_local_ca", undefined, "POST", "/api/local-domains/ca/install"),
  uninstallCa: () =>
    call<LocalCaStatus>("uninstall_local_ca", undefined, "POST", "/api/local-domains/ca/uninstall"),
};
