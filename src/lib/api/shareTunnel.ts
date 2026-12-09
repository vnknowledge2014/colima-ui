import { gapOp } from "./gapClient";

export type ShareProviderKind = "cloudflared" | "tailscaleFunnel";

export interface ShareProviderInfo {
  kind: ShareProviderKind;
  name: string;
  installed: boolean;
  version?: string | null;
  installHint: string;
}

export interface ShareTunnelInfo {
  id: string;
  provider: ShareProviderKind;
  containerId: string;
  containerName: string;
  targetPort: number;
  meterPort: number;
  publicUrl?: string | null;
  status: "starting" | "active" | "stopped" | "error" | string;
  error?: string | null;
  startedAt: string;
  requestsCount: number;
  bytesIn: number;
  bytesOut: number;
}

export interface StartShareTunnelPayload {
  provider: ShareProviderKind;
  containerId: string;
  containerName: string;
  targetPort: number;
}

export const shareTunnelApi = {
  detectProviders: () =>
    gapOp<ShareProviderInfo[]>("query", "shareProviders"),
  list: () =>
    gapOp<ShareTunnelInfo[]>("query", "shareList"),
  start: (payload: StartShareTunnelPayload) =>
    gapOp<ShareTunnelInfo>("mutation", "shareStart", {
      provider: payload.provider,
      containerId: payload.containerId,
      containerName: payload.containerName,
      targetPort: payload.targetPort,
    }),
  stop: (tunnelId: string) =>
    gapOp<ShareTunnelInfo>("mutation", "shareStop", { tunnelId }),
};
