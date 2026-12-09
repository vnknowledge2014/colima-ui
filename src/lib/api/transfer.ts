import { invokeThinShell, isTauri } from "./client";
import { gapOp } from "./gapClient";

// ===== Background transfers =====
//
// These four operations return a job id immediately and run in the background.
// Progress arrives as `transfer.progress` events and finishes with either
// `transfer.done` or `transfer.failed` — see `subscribeTransfer`.

/** Which of the four transfers a dialog is performing. */
export type TransferMode = "export" | "import" | "copy-in" | "copy-out";

export interface TransferStarted {
  jobId: string;
  /**
   * Approximate byte total, when one is knowable. Docker reports no total for
   * these operations, so this is derived from image metadata; treat it as an
   * estimate and never as a completion contract.
   */
  totalEstimate: number | null;
}

export interface TransferProgress {
  jobId: string;
  bytes: number;
  totalEstimate: number | null;
  /** A line the runtime printed, for operations that report text instead of size. */
  message: string | null;
}

export interface TransferDone {
  jobId: string;
  bytes: number;
  cancelled: boolean;
}

export interface TransferFailed {
  jobId: string;
  error: string;
}

/** What a cancel request actually did. See `transferApi.cancel`. */
export type CancelOutcome = "cancelled" | "alreadyFinished" | "unknownJob";

export type TransferStatus = "starting" | "running" | "success" | "failed" | "cancelled";

/**
 * A transfer as the backend currently sees it.
 *
 * `targetLabel` is a name — an image reference, a path inside a container — never a
 * host path: the destination is something the user chose and already knows, and
 * keeping it out of this payload means the list needs no redaction pass.
 */
export interface TransferSnapshot {
  jobId: string;
  /** `save` | `load` | `cp-in` | `cp-out`. */
  kind: string;
  status: TransferStatus;
  bytes: number;
  totalEstimate: number | null;
  startedAt: number;
  finishedAt: number | null;
  targetLabel: string;
  /** Redacted failure text, when the job failed. */
  error: string | null;
}

export const transferApi = {
  /**
   * Export images to a TAR archive.
   *
   * `destDir` and `fileName` stay separate all the way to the backend: the write
   * is confined to the folder the user chose, which a single joined path could not
   * express.
   */
  saveImages: (images: string[], destDir: string, fileName: string, overwrite = false) =>
    invokeThinShell<TransferStarted>("image_save", {
      images,
      destDir,
      fileName,
      overwrite,
    }),

  loadImages: (tarPath: string) =>
    invokeThinShell<TransferStarted>("image_load", { tarPath }),

  copyToContainer: (containerId: string, hostPath: string, containerPath: string) =>
    invokeThinShell<TransferStarted>("copy_to_container", {
      containerId,
      hostPath,
      containerPath,
    }),

  copyFromContainer: (
    containerId: string,
    containerPath: string,
    destDir: string,
    fileName: string,
    overwrite = false,
  ) =>
    invokeThinShell<TransferStarted>("copy_from_container", {
      containerId,
      containerPath,
      destDir,
      fileName,
      overwrite,
    }),

  cancel: (jobId: string) =>
    invokeThinShell<CancelOutcome>("cancel_transfer", { jobId }),

  list: () =>
    isTauri()
      ? invokeThinShell<TransferSnapshot[]>("transfer_list")
      : gapOp<TransferSnapshot[]>("query", "transfers"),
};
