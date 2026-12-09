import { isTauri, invokeThinShell, type ThinShellCommand } from "./client";
import { gapOp } from "./gapClient";

/**
 * Fire-and-forget telemetry recording. Local-only Thin Shell IPC (best effort).
 * Consent is enforced backend-side.
 */
async function recordEvent(
  cmd: Extract<
    ThinShellCommand,
    | "telemetry_feature_used"
    | "telemetry_pro_gate_reached"
    | "telemetry_checkout_opened"
  >,
  args?: Record<string, unknown>,
): Promise<void> {
  if (!isTauri()) return;
  try {
    await invokeThinShell<void>(cmd, args);
  } catch {
    /* best effort */
  }
}

export type Consent = "unset" | "declined" | "granted";

export interface TelemetryEvent {
  event: string;
  [field: string]: unknown;
}

export const telemetryApi = {
  consent: () =>
    gapOp<Consent>("query", "telemetryConsent"),
  shouldPrompt: () =>
    gapOp<boolean>("query", "telemetryShouldPrompt"),
  setConsent: (granted: boolean) =>
    gapOp<unknown>("mutation", "telemetrySetConsent", { granted }),
  preview: () =>
    gapOp<TelemetryEvent[]>("query", "telemetryPreview"),

  // Funnel events. Args are validated against closed Rust enums server-side.
  recordFeatureUsed: (feature: string) =>
    recordEvent("telemetry_feature_used", { feature }),
  recordProGateReached: (capability: string) =>
    recordEvent("telemetry_pro_gate_reached", { capability }),
  recordCheckoutOpened: () => recordEvent("telemetry_checkout_opened"),
};
