import { describe, it, expect, vi, afterEach } from "vitest";
import { render, cleanup, screen, waitFor, fireEvent } from "@testing-library/svelte";
import EngineMigrationModal from "./EngineMigrationModal.svelte";

type ExternalEngineKind =
  | "docker_desktop"
  | "orb_stack"
  | "podman"
  | "rancher_desktop";

interface DetectedEngine {
  kind: ExternalEngineKind;
  name: string;
  socket_path: string;
  available: boolean;
  image_count: number;
  volume_count: number;
  container_count: number;
}

interface MigrationImage {
  id: string;
  repository: string;
  tag: string;
  reference: string;
  size: string;
  created_at: string;
}

interface MigrationVolume {
  name: string;
  driver: string;
  mountpoint: string;
  scope: string;
}

interface MigrationInventory {
  engine: DetectedEngine;
  images: MigrationImage[];
  volumes: MigrationVolume[];
}

interface MigrationReport {
  migrated_images: string[];
  migrated_volumes: string[];
  skipped: string[];
  errors: string[];
  dry_run: boolean;
  planned_steps?: string[];
}

const ENGINES: DetectedEngine[] = [
  {
    kind: "docker_desktop",
    name: "Docker Desktop",
    socket_path: "/Users/test/.docker/run/docker.sock",
    available: false,
    image_count: 0,
    volume_count: 0,
    container_count: 0,
  },
  {
    kind: "orb_stack",
    name: "OrbStack",
    socket_path: "/Users/test/.orbstack/run/docker.sock",
    available: true,
    image_count: 2,
    volume_count: 2,
    container_count: 3,
  },
];

const INVENTORY: MigrationInventory = {
  engine: ENGINES[1],
  images: [
    {
      id: "sha256:aaa111",
      repository: "postgres",
      tag: "16-alpine",
      reference: "postgres:16-alpine",
      size: "240.0 MB",
      created_at: "2026-10-01T00:00:00Z",
    },
    {
      id: "sha256:bbb222",
      repository: "redis",
      tag: "7-alpine",
      reference: "redis:7-alpine",
      size: "42.0 MB",
      created_at: "2026-10-01T00:00:00Z",
    },
  ],
  volumes: [
    {
      name: "pgdata",
      driver: "local",
      mountpoint: "/var/lib/docker/volumes/pgdata/_data",
      scope: "local",
    },
    {
      name: "redis_cache",
      driver: "local",
      mountpoint: "/var/lib/docker/volumes/redis_cache/_data",
      scope: "local",
    },
  ],
};

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

describe("EngineMigrationModal", () => {
  it("displays detected engines with availability and counts", async () => {
    const onDetectEngines = vi.fn().mockResolvedValue(ENGINES);

    render(EngineMigrationModal, {
      props: {
        onClose: () => {},
        onDetectEngines,
      },
    });

    await waitFor(() => expect(screen.getByText("OrbStack")).toBeInTheDocument());
    expect(screen.getByText("Docker Desktop")).toBeInTheDocument();
    expect(screen.getByText("/Users/test/.orbstack/run/docker.sock")).toBeInTheDocument();
    expect(screen.getByText(/2 images/i)).toBeInTheDocument();
    expect(screen.getByText(/3 containers/i)).toBeInTheDocument();

    const radios = screen.getAllByRole("radio");
    expect(radios[0]).toBeDisabled();
    expect(radios[1]).toBeEnabled();
    expect(radios[1]).toHaveAttribute("aria-checked", "true");
    expect(screen.getByRole("button", { name: /^next$/i })).toBeEnabled();
  });

  it("shows empty state and disables Next when no external engines are found", async () => {
    const onDetectEngines = vi.fn().mockResolvedValue([]);

    render(EngineMigrationModal, {
      props: {
        onClose: () => {},
        onDetectEngines,
      },
    });

    await waitFor(() =>
      expect(screen.getByText(/no external container engine sockets found/i)).toBeInTheDocument()
    );
    expect(screen.getByRole("button", { name: /^next$/i })).toBeDisabled();
  });

  it("supports image and volume checkbox selection and dry-run preview", async () => {
    const onDetectEngines = vi.fn().mockResolvedValue(ENGINES);
    const onInspectSource = vi.fn().mockResolvedValue(INVENTORY);
    const dryReport: MigrationReport = {
      migrated_images: ["postgres:16-alpine"],
      migrated_volumes: ["pgdata", "redis_cache"],
      skipped: [],
      errors: [],
      dry_run: true,
      planned_steps: [
        "docker -H unix:///Users/test/.orbstack/run/docker.sock save -- postgres:16-alpine | docker -H unix:///Users/test/.colima/default/docker.sock load",
      ],
    };
    const onExecuteMigration = vi.fn().mockResolvedValue(dryReport);

    render(EngineMigrationModal, {
      props: {
        targetProfile: "dev",
        availableProfiles: ["default", "dev"],
        onClose: () => {},
        onDetectEngines,
        onInspectSource,
        onExecuteMigration,
      },
    });

    await waitFor(() => expect(screen.getByRole("button", { name: /^next$/i })).toBeEnabled());
    await fireEvent.click(screen.getByRole("button", { name: /^next$/i }));

    await waitFor(() =>
      expect(onInspectSource).toHaveBeenCalledWith("/Users/test/.orbstack/run/docker.sock")
    );
    expect(screen.getByText("postgres:16-alpine")).toBeInTheDocument();
    expect(screen.getByText("redis:7-alpine")).toBeInTheDocument();
    expect(screen.getByText("pgdata")).toBeInTheDocument();

    // Uncheck redis:7-alpine so only postgres:16-alpine remains selected.
    const redisBox = screen.getByLabelText(/redis:7-alpine/i) as HTMLInputElement;
    expect(redisBox.checked).toBe(true);
    await fireEvent.click(redisBox);
    expect(redisBox.checked).toBe(false);

    await fireEvent.click(screen.getByRole("button", { name: /preview dry run/i }));

    await waitFor(() =>
      expect(onExecuteMigration).toHaveBeenCalledWith({
        source_engine: "orb_stack",
        target_profile: "dev",
        selected_images: ["postgres:16-alpine"],
        selected_volumes: ["pgdata", "redis_cache"],
        dry_run: true,
      })
    );
    expect(screen.getByTestId("dry-run-preview")).toBeInTheDocument();
    expect(screen.getByText(/DRY RUN PREVIEW/i)).toBeInTheDocument();
  });

  it("executes migration, renders summary with uid/gid note, and calls onMigrated", async () => {
    const onDetectEngines = vi.fn().mockResolvedValue(ENGINES);
    const onInspectSource = vi.fn().mockResolvedValue(INVENTORY);
    const finalReport: MigrationReport = {
      migrated_images: ["postgres:16-alpine", "redis:7-alpine"],
      migrated_volumes: ["pgdata", "redis_cache"],
      skipped: [],
      errors: [],
      dry_run: false,
    };
    const onExecuteMigration = vi.fn().mockResolvedValue(finalReport);
    const onMigrated = vi.fn();

    render(EngineMigrationModal, {
      props: {
        onClose: () => {},
        onMigrated,
        onDetectEngines,
        onInspectSource,
        onExecuteMigration,
      },
    });

    await waitFor(() => expect(screen.getByRole("button", { name: /^next$/i })).toBeEnabled());
    await fireEvent.click(screen.getByRole("button", { name: /^next$/i }));
    await waitFor(() => expect(screen.getByText("pgdata")).toBeInTheDocument());

    await fireEvent.click(screen.getByRole("button", { name: /start migration/i }));

    await waitFor(() =>
      expect(onExecuteMigration).toHaveBeenCalledWith({
        source_engine: "orb_stack",
        target_profile: "default",
        selected_images: ["postgres:16-alpine", "redis:7-alpine"],
        selected_volumes: ["pgdata", "redis_cache"],
        dry_run: false,
      })
    );
    await waitFor(() => expect(onMigrated).toHaveBeenCalledWith(finalReport));
    expect(screen.getByText(/migration completed successfully/i)).toBeInTheDocument();
    expect(screen.getByTestId("uid-gid-note")).toHaveTextContent(/--numeric-owner/);
    expect(screen.getByTestId("uid-gid-note")).toHaveTextContent(/:ro/);
  });

  it("disables migration controls when all items are deselected", async () => {
    const onDetectEngines = vi.fn().mockResolvedValue(ENGINES);
    const onInspectSource = vi.fn().mockResolvedValue(INVENTORY);

    render(EngineMigrationModal, {
      props: {
        onClose: () => {},
        onDetectEngines,
        onInspectSource,
      },
    });

    await waitFor(() => expect(screen.getByRole("button", { name: /^next$/i })).toBeEnabled());
    await fireEvent.click(screen.getByRole("button", { name: /^next$/i }));
    await waitFor(() => expect(screen.getByText("pgdata")).toBeInTheDocument());

    const deselectButtons = screen.getAllByRole("button", { name: /deselect all/i });
    expect(deselectButtons).toHaveLength(2);
    await fireEvent.click(deselectButtons[0]);
    await fireEvent.click(deselectButtons[1]);

    expect(screen.getByRole("button", { name: /preview dry run/i })).toBeDisabled();
    expect(screen.getByRole("button", { name: /start migration/i })).toBeDisabled();
  });
});
