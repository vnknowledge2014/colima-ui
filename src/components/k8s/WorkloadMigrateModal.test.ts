import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { render, cleanup, screen, fireEvent, waitFor } from "@testing-library/svelte";

const { mockExport, mockMigrate, mockToast } = vi.hoisted(() => ({
  mockExport: vi.fn(),
  mockMigrate: vi.fn(),
  mockToast: vi.fn(),
}));

vi.mock("../../lib/api/k8s", () => ({
  k8sApi: {
    workloadExport: mockExport,
    workloadMigrate: mockMigrate,
  },
}));

vi.mock("../../lib/globalToast", () => ({
  globalToast: mockToast,
}));

import WorkloadMigrateModal from "./WorkloadMigrateModal.svelte";

describe("WorkloadMigrateModal", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mockExport.mockResolvedValue({
      kind: "Deployment",
      sourceName: "api",
      sourceNamespace: "staging",
      targetName: "api",
      targetNamespace: "prod",
      strippedFields: ["status", "metadata.uid", "spec.template.spec.nodeName"],
      warnings: ["References PersistentVolumeClaim 'api-pvc'"],
      cleanYaml: "apiVersion: apps/v1\nkind: Deployment\nmetadata:\n  name: api\n",
    });
    mockMigrate.mockResolvedValue({
      plan: {
        kind: "Deployment",
        sourceName: "api",
        sourceNamespace: "staging",
        targetName: "api",
        targetNamespace: "prod",
        strippedFields: ["status"],
        warnings: [],
        cleanYaml: "apiVersion: apps/v1\n",
      },
      dryRun: true,
      applied: false,
      output: "deployment.apps/api configured (dry run)",
    });
  });

  afterEach(() => {
    cleanup();
  });

  it("exports sanitized YAML with dependency warnings and executes dry-run migration", async () => {
    const onClose = vi.fn();
    render(WorkloadMigrateModal, {
      props: {
        kind: "deployment",
        sourceNamespace: "staging",
        name: "api",
        contexts: ["colima", "kind-prod"],
        namespaces: ["staging", "prod"],
        onClose,
      },
    });

    expect(await screen.findByText(/References PersistentVolumeClaim 'api-pvc'/)).toBeInTheDocument();
    expect(screen.getByText(/metadata\.uid/)).toBeInTheDocument();

    await fireEvent.click(screen.getByRole("button", { name: "Dry-Run Apply" }));
    await waitFor(() => {
      expect(mockMigrate).toHaveBeenCalledWith(
        expect.objectContaining({
          kind: "deployment",
          sourceNamespace: "staging",
          name: "api",
          dryRun: true,
        }),
      );
      expect(screen.getByText(/configured \(dry run\)/)).toBeInTheDocument();
    });
  });
});
