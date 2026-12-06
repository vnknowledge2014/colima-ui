import { describe, it, expect, vi, afterEach } from "vitest";
import { render, cleanup, screen, fireEvent } from "@testing-library/svelte";
import type { ComponentProps } from "svelte";
import WhyStoppedCard from "./WhyStoppedCard.svelte";
import ImageNeedsFields from "./ImageNeedsFields.svelte";

type StoppedDiagnosis = NonNullable<ComponentProps<typeof WhyStoppedCard>["diagnosis"]>;
type ImageNeedsReport = NonNullable<ComponentProps<typeof ImageNeedsFields>["report"]>;

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

describe("WhyStoppedCard", () => {
  it("renders nothing when diagnosis is null and not loading", () => {
    const { container } = render(WhyStoppedCard, {
      props: { diagnosis: null, loading: false },
    });
    expect(container.querySelector(".why-stopped-card")).toBeNull();
  });

  it("renders loading indicator while analyzing", () => {
    render(WhyStoppedCard, {
      props: { diagnosis: null, loading: true },
    });
    expect(screen.getByText(/Analyzing why container stopped/i)).toBeInTheDocument();
  });

  it("renders MissingEnvVar diagnosis and invokes 1-click CSPRNG secret generation", async () => {
    const onApplyFix = vi.fn();
    const onAskAi = vi.fn();

    const diagnosis: StoppedDiagnosis = {
      containerId: "pg-1",
      image: "postgres:16",
      cause: "missingEnvVar",
      confidence: "high",
      title: "Missing required environment variable POSTGRES_PASSWORD",
      summary: "The image requires POSTGRES_PASSWORD to initialize.",
      evidenceLine: "Error: Database is uninitialized and POSTGRES_PASSWORD=<redacted>",
      exitCode: 1,
      quickFixes: [
        {
          kind: "addEnvVar",
          key: "POSTGRES_PASSWORD",
          generateSecret: true,
          suggestedValue: null,
        },
        { kind: "viewFullLogs" },
        { kind: "askAiAgent" },
      ],
    };

    render(WhyStoppedCard, {
      props: { diagnosis, onApplyFix, onAskAi },
    });

    expect(screen.getByText("Missing Env Var")).toBeInTheDocument();
    expect(screen.getByText("Exit 1")).toBeInTheDocument();
    expect(screen.getByText("High confidence")).toBeInTheDocument();
    expect(
      screen.getByText("Missing required environment variable POSTGRES_PASSWORD"),
    ).toBeInTheDocument();
    expect(
      screen.getByText("Error: Database is uninitialized and POSTGRES_PASSWORD=<redacted>"),
    ).toBeInTheDocument();

    const genBtn = screen.getByRole("button", { name: /Generate Secret & Re-run/i });
    await fireEvent.click(genBtn);

    expect(onApplyFix).toHaveBeenCalledTimes(1);
    const [fixArg, secretArg] = onApplyFix.mock.calls[0] as [
      { kind: string; key: string; generateSecret: boolean },
      string,
    ];
    expect(fixArg.kind).toBe("addEnvVar");
    expect(fixArg.key).toBe("POSTGRES_PASSWORD");
    expect(typeof secretArg).toBe("string");
    expect(secretArg).toMatch(/^[A-Za-z0-9]{24}$/);

    await fireEvent.click(screen.getByRole("button", { name: /Ask AI Agent/i }));
    expect(onAskAi).toHaveBeenCalledWith(diagnosis);
  });

  it("renders PortConflict diagnosis and dispatches RemapPort fix", async () => {
    const onApplyFix = vi.fn();
    const diagnosis: StoppedDiagnosis = {
      containerId: "web-1",
      image: "nginx:latest",
      cause: "portConflict",
      confidence: "high",
      title: "Port conflict on host port 5432",
      summary: "Port 5432 is already in use.",
      evidenceLine: "Bind for 0.0.0.0:5432 failed: port is already allocated",
      exitCode: 128,
      quickFixes: [
        { kind: "remapPort", containerPort: 5432, suggestedHostPort: 5433 },
        { kind: "askAiAgent" },
      ],
    };

    render(WhyStoppedCard, {
      props: { diagnosis, onApplyFix },
    });

    expect(screen.getByText("Port Conflict")).toBeInTheDocument();
    expect(screen.getByText("Port conflict on host port 5432")).toBeInTheDocument();

    await fireEvent.click(screen.getByRole("button", { name: /Remap Port to 5433/i }));
    expect(onApplyFix).toHaveBeenCalledWith({
      kind: "remapPort",
      containerPort: 5432,
      suggestedHostPort: 5433,
    });
  });

  it("renders OomKilled diagnosis with critical badge and IncreaseMemory fix", async () => {
    const onApplyFix = vi.fn();
    const diagnosis: StoppedDiagnosis = {
      containerId: "jvm-1",
      image: "openjdk:21",
      cause: "oomKilled",
      confidence: "high",
      title: "Container killed due to out-of-memory (OOM)",
      summary: "The container exceeded its memory limit.",
      evidenceLine: "Memory cgroup out of memory: Killed process 12 (java)",
      exitCode: 137,
      quickFixes: [
        { kind: "increaseMemory", currentHint: "Exited 137 (SIGKILL / OOM)" },
        { kind: "viewFullLogs" },
      ],
    };

    render(WhyStoppedCard, {
      props: { diagnosis, onApplyFix },
    });

    expect(screen.getByText("Out of Memory")).toBeInTheDocument();
    expect(screen.getByText("Exit 137")).toBeInTheDocument();
    expect(screen.getByText("Container killed due to out-of-memory (OOM)")).toBeInTheDocument();

    await fireEvent.click(screen.getByRole("button", { name: /Increase Memory/i }));
    expect(onApplyFix).toHaveBeenCalledWith({
      kind: "increaseMemory",
      currentHint: "Exited 137 (SIGKILL / OOM)",
    });
  });
});

describe("ImageNeedsFields", () => {
  it("renders required secret input with mask toggle, 1-click generate, and port pills", async () => {
    const onEnvChange = vi.fn();
    const onAddPort = vi.fn();

    const report: ImageNeedsReport = {
      image: "postgres:16",
      requiredEnv: [
        {
          key: "POSTGRES_PASSWORD",
          required: true,
          isSecret: true,
          defaultValue: null,
          description: "Superuser password required to initialize PostgreSQL",
        },
      ],
      recommendedEnv: [
        {
          key: "POSTGRES_USER",
          required: false,
          isSecret: false,
          defaultValue: "postgres",
          description: "Default superuser username",
        },
      ],
      exposedPorts: ["5432"],
      volumes: ["/var/lib/postgresql/data"],
      source: "heuristics",
    };

    render(ImageNeedsFields, {
      props: { report, onEnvChange, onAddPort },
    });

    expect(screen.getByText("Detected Image Requirements")).toBeInTheDocument();
    expect(screen.getByText("POSTGRES_PASSWORD")).toBeInTheDocument();

    const input = screen.getByLabelText("POSTGRES_PASSWORD") as HTMLInputElement;
    expect(input.type).toBe("password");

    await fireEvent.click(screen.getByRole("button", { name: /Show secret/i }));
    expect(input.type).toBe("text");

    await fireEvent.click(screen.getByRole("button", { name: /Generate Secret/i }));
    expect(onEnvChange).toHaveBeenCalledTimes(1);
    const [keyArg, secretVal] = onEnvChange.mock.calls[0] as [string, string];
    expect(keyArg).toBe("POSTGRES_PASSWORD");
    expect(secretVal).toMatch(/^[A-Za-z0-9]{24}$/);

    await fireEvent.click(screen.getByRole("button", { name: "+ 5432:5432" }));
    expect(onAddPort).toHaveBeenCalledWith("5432:5432");
  });
});
