import { gapOp, gapSubscribe } from "./gapClient";

/**
 * Live metrics, and the history behind them.
 *
 * Sampling happens once on the backend, for everyone. This module is the two
 * ways to read it: `subscribeMetrics` for what is happening now, and
 * `metricsApi.history` for what happened before the page was open.
 *
 * **The live stream is lossy on purpose.** A client that falls behind gets a
 * `stream-lagged` frame and a gap, rather than a buffer that grows without
 * limit. Anything that must not lose samples reads the durable store instead —
 * which is exactly why history is written from the collector and not from here.
 */

/** One container, one instant. Mirrors `MetricSample` in the collector. */
export interface MetricSample {
  /** Unix milliseconds. */
  ts: number;
  instance: string;
  containerId: string;
  name: string;
  cpuPct: number;
  memBytes: number;
  memLimitBytes: number;
  memPct: number;
  netRxBytes: number;
  netTxBytes: number;
  blockReadBytes: number;
  blockWriteBytes: number;
  pids: number;
}

/** One tick's worth of samples, or the reason there are none. */
export interface MetricsBatch {
  samples?: MetricSample[];
  intervalMs?: number;
  /** Present when sampling itself failed — the daemon is unreachable. */
  error?: string;
}

export interface MetricsHandlers {
  onBatch?: (batch: MetricsBatch) => void;
  /**
   * The server dropped frames for this client. Record the hole; do not
   * interpolate across it, or the chart claims load that was never observed.
   */
  onLagged?: (dropped: number) => void;
  onError?: () => void;
}

const TOPIC = "metrics.sample";
const LAGGED_EVENT = "stream-lagged";

/**
 * Subscribe to the live sample stream until the returned function is called.
 *
 * The subscription is also what starts sampling: the collector counts
 * subscribers to this topic and does nothing while there are none. Closing the
 * page therefore stops the daemon calls, with no stop button to forget.
 */
export function subscribeMetrics(handlers: MetricsHandlers): () => void {
  return gapSubscribe<{ topic?: string; data?: unknown }>({
    query: `subscription MetricsStream($topics: [String!]) {
  metricsAndAlerts(topics: $topics) {
    topic
    data
  }
}`,
    operationName: "MetricsStream",
    variables: { topics: [TOPIC] },
    field: "metricsAndAlerts",
    onEvent: (ev) => {
      if (ev?.topic === TOPIC) {
        handlers.onBatch?.(ev.data as MetricsBatch);
      } else if (ev?.topic === LAGGED_EVENT) {
        const dropped = Number((ev.data as { dropped?: unknown } | undefined)?.dropped ?? 0);
        handlers.onLagged?.(dropped);
      }
    },
    onError: () => {
      handlers.onError?.();
    },
  });
}

// ===== History (Pro) =====

export interface HistoryPoint {
  ts: number;
  containerId: string;
  cpuPct: number;
  memBytes: number;
  memPct: number;
  netRxBytes: number;
  netTxBytes: number;
  blockReadBytes: number;
  blockWriteBytes: number;
}

export interface HistorySeries {
  /**
   * `raw` (the collector's tick) or `1m` (per-minute averages). Say which: a
   * one-minute average is a different claim from a two-second sample.
   */
  resolution: "raw" | "1m";
  /**
   * Break the line when two points are further apart than this. Interpolating
   * across a gap draws data nobody collected — usually while the machine slept.
   */
  expectedStepMs: number;
  points: HistoryPoint[];
  /** Names for every container id, including ones since deleted. */
  names: Record<string, string>;
}

/** Why history might have holes. */
export interface WriterHealth {
  acceptedBatches: number;
  /** Lost because the disk could not keep up — a real hole in the data. */
  droppedBatches: number;
  /** Not written because Pro had lapsed. A different sentence entirely. */
  skippedBatches: number;
  dbBytes: number;
  /** False when this build is not recording history at all. */
  writing: boolean;
}

export const metricsApi = {
  /** Sampling period, in milliseconds. Clamped by the backend. */
  setInterval: (ms: number) =>
    gapOp<number>("mutation", "metricsSetInterval", { ms }),

  /**
   * Processes inside one container, on demand.
   */
  containerTop: (containerId: string) =>
    gapOp<string>("query", "containerTop", { containerId }),

  history: (fromMs: number, toMs: number, containerIds: string[] = []) =>
    gapOp<HistorySeries>("query", "metricsHistory", {
      from: fromMs,
      to: toMs,
      ...(containerIds.length ? { containers: containerIds } : {}),
    }),

  health: () =>
    gapOp<WriterHealth>("query", "metricsHealth"),
};

// ===== Alerts (Pro) =====

export type AlertMetric = "cpu_pct" | "mem_pct" | "mem_bytes";

export interface AlertRule {
  /** 0 for a rule that has not been saved yet. */
  id: number;
  name: string;
  metric: AlertMetric;
  threshold: number;
  /** The threshold must hold this long before the rule fires. */
  durationSecs: number;
  /** Silence after firing, so one incident is one notification. */
  cooldownSecs: number;
  /** Absent means every container. */
  containerId?: string;
  enabled: boolean;
}

export interface AlertEvent {
  id: number;
  ruleId: number;
  ruleName: string;
  containerId: string;
  containerName: string;
  ts: number;
  value: number;
  threshold: number;
  metric: AlertMetric;
}

export interface BacktestResult {
  /** How many times this rule would have fired over the stored window. */
  wouldFire: number;
  fromMs: number;
  toMs: number;
  sampleCount: number;
}

export const alertsApi = {
  listRules: () =>
    gapOp<AlertRule[]>("query", "alertsRules"),

  saveRule: (rule: AlertRule) =>
    gapOp<number>(
      "mutation",
      "alertsSaveRule",
      rule as unknown as Record<string, unknown>,
    ),

  deleteRule: (id: number) =>
    gapOp<void>("mutation", "alertsDeleteRule", { id }),

  recentEvents: (limit = 50) =>
    gapOp<AlertEvent[]>("query", "alertsEvents", { limit }),

  /**
   * Replay a rule over stored history before saving it.
   */
  backtest: (rule: AlertRule, fromMs: number, toMs: number) =>
    gapOp<BacktestResult>("mutation", "alertsBacktest", {
      rule,
      fromMs,
      toMs,
    }),
};
