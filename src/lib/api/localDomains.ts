import { gapOp } from "./gapClient";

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
    gapOp<LocalDomainsStatus>("query", "localDomainsStatus"),
  list: () =>
    gapOp<LocalDomainsRoute[]>("query", "localDomainsList"),
  start: (opts: Partial<ToggleProxyOptions> = {}) =>
    gapOp<LocalDomainsStatus>("mutation", "localDomainsStart", {
      ...(opts.httpPort !== undefined ? { httpPort: opts.httpPort } : {}),
      ...(opts.httpsPort !== undefined ? { httpsPort: opts.httpsPort } : {}),
      ...(opts.tlsEnabled !== undefined ? { tlsEnabled: opts.tlsEnabled } : {}),
    }),
  stop: () =>
    gapOp<LocalDomainsStatus>("mutation", "localDomainsStop"),
  refresh: () =>
    gapOp<LocalDomainsRoute[]>("mutation", "localDomainsRefresh"),
  getCaStatus: () =>
    gapOp<LocalCaStatus>("query", "localCaStatus"),
  initCa: () =>
    gapOp<LocalCaStatus>("mutation", "localCaInit"),
  installCa: () =>
    gapOp<LocalCaStatus>("mutation", "localCaInstall"),
  uninstallCa: () =>
    gapOp<LocalCaStatus>("mutation", "localCaUninstall"),
};
