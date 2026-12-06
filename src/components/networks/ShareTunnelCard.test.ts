import { describe, it, expect, afterEach, vi } from "vitest";
import { render, cleanup, screen, fireEvent } from "@testing-library/svelte";
import type { ComponentProps } from "svelte";

import ShareTunnelCard from "./ShareTunnelCard.svelte";
import { dockerState } from "../../store.svelte";

type ShareProviderInfo = NonNullable<ComponentProps<typeof ShareTunnelCard>["providers"]>[number];
type ShareTunnelInfo = NonNullable<ComponentProps<typeof ShareTunnelCard>["tunnels"]>[number];
type ShareContainerOption = NonNullable<ComponentProps<typeof ShareTunnelCard>["containers"]>[number];

function makeProviders(
  over: Partial<Record<"cf" | "ts", Partial<ShareProviderInfo>>> = {},
): ShareProviderInfo[] {
  return [
    {
      kind: "cloudflared",
      name: "Cloudflare Tunnel (cloudflared)",
      installed: true,
      version: "cloudflared version 2025.11.1",
      installHint: "brew install cloudflared",
      ...over.cf,
    },
    {
      kind: "tailscaleFunnel",
      name: "Tailscale Funnel",
      installed: false,
      version: null,
      installHint: "brew install tailscale && tailscale up",
      ...over.ts,
    },
  ];
}

function makeContainers(): ShareContainerOption[] {
  return [
    {
      containerId: "cid-web-001",
      containerName: "web-frontend",
      ports: [3000, 8080],
    },
    {
      containerId: "cid-api-002",
      containerName: "api-server",
      ports: [4000],
    },
  ];
}

function makeTunnels(): ShareTunnelInfo[] {
  return [
    {
      id: "tun-active-1",
      provider: "cloudflared",
      containerId: "cid-web-001",
      containerName: "web-frontend",
      targetPort: 3000,
      meterPort: 54123,
      publicUrl: "https://bright-river-42.trycloudflare.com",
      status: "active",
      error: null,
      startedAt: "2026-12-07T00:00:00Z",
      requestsCount: 42,
      bytesIn: 1536,
      bytesOut: 20480,
    },
  ];
}

afterEach(() => {
  cleanup();
  dockerState.containers = [];
});

describe("ShareTunnelCard", () => {
  it("renders installed provider version and missing-tool install hint with copy callback", async () => {
    const onCopyUrl = vi.fn();
    render(ShareTunnelCard, {
      providers: makeProviders(),
      tunnels: [],
      containers: makeContainers(),
      onCopyUrl,
    });

    const cfCard = screen.getByTestId("provider-cloudflared");
    expect(cfCard).toHaveTextContent("Installed");
    expect(cfCard).toHaveTextContent("cloudflared version 2025.11.1");

    const tsCard = screen.getByTestId("provider-tailscaleFunnel");
    expect(tsCard).toHaveTextContent("Not Installed");
    expect(screen.getByTestId("install-hint-tailscaleFunnel")).toHaveTextContent(
      "brew install tailscale && tailscale up",
    );

    await fireEvent.click(screen.getByLabelText("Copy brew install tailscale && tailscale up"));
    expect(onCopyUrl).toHaveBeenCalledWith("brew install tailscale && tailscale up");
  });

  it("renders active tunnel public HTTPS URL, copy button, and live traffic stats", async () => {
    const onCopyUrl = vi.fn();
    render(ShareTunnelCard, {
      providers: makeProviders(),
      tunnels: makeTunnels(),
      containers: makeContainers(),
      onCopyUrl,
    });

    expect(screen.getByTestId("share-active-count")).toHaveTextContent("1 active");

    const link = screen.getByRole("link", { name: "https://bright-river-42.trycloudflare.com" });
    expect(link).toHaveAttribute("href", "https://bright-river-42.trycloudflare.com");

    const metrics = screen.getByTestId("tunnel-metrics-tun-active-1");
    expect(metrics).toHaveTextContent("42 reqs");
    expect(metrics).toHaveTextContent("In: 1.50 KB");
    expect(metrics).toHaveTextContent("Out: 20.0 KB");

    await fireEvent.click(
      screen.getByLabelText("Copy https://bright-river-42.trycloudflare.com"),
    );
    expect(onCopyUrl).toHaveBeenCalledWith("https://bright-river-42.trycloudflare.com");
  });

  it("invokes onStartTunnel with selected container, port, and provider, and onStopTunnel on Stop click", async () => {
    const onStartTunnel = vi.fn();
    const onStopTunnel = vi.fn();

    render(ShareTunnelCard, {
      providers: makeProviders({ ts: { installed: true, version: "1.78.1" } }),
      tunnels: makeTunnels(),
      containers: makeContainers(),
      onStartTunnel,
      onStopTunnel,
    });

    const containerSelect = screen.getByLabelText("Container") as HTMLSelectElement;
    await fireEvent.change(containerSelect, { target: { value: "cid-api-002" } });

    const providerSelect = screen.getByLabelText("Provider") as HTMLSelectElement;
    await fireEvent.change(providerSelect, { target: { value: "tailscaleFunnel" } });

    await fireEvent.click(screen.getByTestId("start-tunnel-btn"));
    expect(onStartTunnel).toHaveBeenCalledWith({
      provider: "tailscaleFunnel",
      containerId: "cid-api-002",
      containerName: "api-server",
      targetPort: 4000,
    });

    await fireEvent.click(screen.getByLabelText("Stop web-frontend"));
    expect(onStopTunnel).toHaveBeenCalledWith("tun-active-1");
  });

  it("refuses to render non-HTTPS or control-char URLs as links and parses dockerState container ports", () => {
    dockerState.containers = [
      {
        Id: "cid-store-9",
        Names: "/nginx-edge",
        Image: "nginx:alpine",
        Status: "Up 2 minutes",
        State: "running",
        Ports: "0.0.0.0:8088->80/tcp, [::]:8088->80/tcp, 443/tcp",
        CreatedAt: "",
        Size: "",
        Command: "",
      },
    ];

    render(ShareTunnelCard, {
      providers: makeProviders(),
      tunnels: [
        {
          ...makeTunnels()[0],
          id: "tun-unsafe-http",
          publicUrl: "http://insecure.example.com",
          bytesIn: 0,
          bytesOut: 512,
        },
        {
          ...makeTunnels()[0],
          id: "tun-unsafe-js",
          publicUrl: "javascript:alert(1)",
        },
      ],
    });

    expect(screen.queryByRole("link")).toBeNull();
    const metrics = screen.getByTestId("tunnel-metrics-tun-unsafe-http");
    expect(metrics).toHaveTextContent("In: 0 B");
    expect(metrics).toHaveTextContent("Out: 512 B");

    const portInput = screen.getByLabelText("Port") as HTMLInputElement;
    expect(portInput.value).toBe("8088");
  });
});
