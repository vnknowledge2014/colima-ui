import { call } from "./client";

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
    call<ShareProviderInfo[]>(
      "detect_share_providers",
      undefined,
      "GET",
      "/api/share-tunnels/providers",
    ),
  list: () =>
    call<ShareTunnelInfo[]>(
      "list_share_tunnels",
      undefined,
      "GET",
      "/api/share-tunnels",
    ),
  start: (payload: StartShareTunnelPayload) =>
    call<ShareTunnelInfo>(
      "start_share_tunnel",
      {
        provider: payload.provider,
        containerId: payload.containerId,
        containerName: payload.containerName,
        targetPort: payload.targetPort,
      },
      "POST",
      "/api/share-tunnels/start",
      undefined,
      payload,
    ),
  stop: (tunnelId: string) =>
    call<ShareTunnelInfo>(
      "stop_share_tunnel",
      { tunnelId },
      "POST",
      "/api/share-tunnels/stop",
      undefined,
      { tunnelId },
    ),
};
