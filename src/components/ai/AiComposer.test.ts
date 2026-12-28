import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { render, cleanup, screen, fireEvent } from "@testing-library/svelte";
import AiComposer from "./AiComposer.svelte";
import type { ColimaInstance, DockerContainer } from "../../lib/api/types";

describe("AiComposer.svelte", () => {
  beforeEach(() => {
    globalThis.ResizeObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    } as unknown as typeof ResizeObserver;
  });

  afterEach(() => {
    cleanup();
  });

  const containers: DockerContainer[] = [
    {
      Id: "abc123456789",
      Names: "/searxng",
      Image: "searxng/searxng:latest",
      Status: "Up 2 hours",
      State: "running",
      Ports: "",
      CreatedAt: "",
      Size: "",
      Command: "",
    },
  ];

  const instances: ColimaInstance[] = [
    {
      name: "default",
      status: "Running",
      arch: "aarch64",
      cpus: 8,
      memory: 32,
      disk: 100,
      runtime: "docker",
      address: "192.168.5.2",
      kubernetes: false,
    },
  ];

  it("renders active context pill, pinned mentions, and 0-token speed badge", async () => {
    const onToggleLiveContext = vi.fn();
    const onRemoveMention = vi.fn();

    render(AiComposer, {
      liveContextEnabled: true,
      activeContextLabel: "Containers · default (8C/32G) · 1 running",
      pinnedMentions: [{ kind: "container", id: "searxng", label: "searxng" }],
      lastRunMeta: { source: "slash", latencyMs: 12, outputTokens: 0 },
      containers,
      instances,
      onToggleLiveContext,
      onRemoveMention,
    });

    expect(screen.getByText(/Containers · default \(8C\/32G\) · 1 running/)).toBeInTheDocument();
    expect(screen.getByText("@container:searxng")).toBeInTheDocument();
    expect(screen.getByText(/0 tokens · 12ms/)).toBeInTheDocument();

    await fireEvent.click(screen.getByRole("button", { name: /remove live context/i }));
    expect(onToggleLiveContext).toHaveBeenCalledWith(false);

    await fireEvent.click(screen.getByRole("button", { name: /remove mention container:searxng/i }));
    expect(onRemoveMention).toHaveBeenCalledWith("container", "searxng");
  });

  it("opens slash command popover on '/' and selects command with Enter", async () => {
    const onSelectSlashCommand = vi.fn();
    render(AiComposer, {
      value: "/",
      containers,
      instances,
      onSelectSlashCommand,
    });

    expect(screen.getByRole("listbox", { name: /slash commands/i })).toBeInTheDocument();
    expect(screen.getByText("/ps")).toBeInTheDocument();

    const textarea = screen.getByPlaceholderText(/type a message/i) as HTMLTextAreaElement;
    // Move down once from /mode to /ps and confirm with Enter
    await fireEvent.keyDown(textarea, { key: "ArrowDown" });
    await fireEvent.keyDown(textarea, { key: "Enter" });

    expect(onSelectSlashCommand).toHaveBeenCalledWith(
      expect.objectContaining({ command: "/ps" }),
    );
    expect(textarea.value).toBe("/ps");
  });

  it("filters live containers and instances on '@' and adds mention chip", async () => {
    const onAddMention = vi.fn();
    render(AiComposer, {
      value: "Check logs for @sea",
      containers,
      instances,
      onAddMention,
    });

    expect(screen.getByRole("listbox", { name: /resource mentions/i })).toBeInTheDocument();
    const option = screen.getByRole("option", { name: /searxng/i });
    await fireEvent.click(option);

    expect(onAddMention).toHaveBeenCalledWith({
      kind: "container",
      id: "searxng",
      label: "searxng",
    });
  });

  it("blocks Enter send during Vietnamese/CJK IME composition", async () => {
    const onSend = vi.fn();
    render(AiComposer, {
      value: "xin chào",
      onSend,
    });

    const textarea = screen.getByPlaceholderText(/type a message/i);
    await fireEvent.keyDown(textarea, { key: "Enter", isComposing: true });
    await fireEvent.keyDown(textarea, { key: "Enter", keyCode: 229 });
    expect(onSend).not.toHaveBeenCalled();

    await fireEvent.keyDown(textarea, { key: "Enter" });
    expect(onSend).toHaveBeenCalledTimes(1);
  });

  it("normalizes byte-encoded VM memory to GiB in '@' instance mentions", () => {
    render(AiComposer, {
      value: "Inspect @def",
      containers,
      instances: [
        {
          ...instances[0],
          cpus: 2,
          memory: 4_294_967_296,
        },
      ],
    });

    const option = screen.getByRole("option", { name: /default/i });
    expect(option.textContent).toContain("2C/4G");
    expect(option.textContent).not.toContain("4294967296");
  });

  it("renders fast-tier LLM and LLM+S1 offload telemetry pills", () => {
    const { rerender } = render(AiComposer, {
      lastRunMeta: { source: "llm", tier: "fast", latencyMs: 1200 },
    });
    expect(screen.getByText(/Fast LLM · 1\.2s/)).toBeInTheDocument();

    rerender({
      lastRunMeta: { source: "llm", tier: "strong", offloadCount: 2, latencyMs: 3100 },
    });
    expect(screen.getByText(/LLM \+ S1 \(×2\) · 3\.1s/)).toBeInTheDocument();
  });
});
