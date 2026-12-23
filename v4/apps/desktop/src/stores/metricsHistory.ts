import { writable } from "svelte/store";
import type { SystemStats } from "../lib/types";

export interface MetricPoint {
  time: number; // epoch seconds
  value: number;
}

export interface MetricsSnapshot {
  time: number;
  cpuAvg: number;
  ramPct: number;
  netRx: number;
  netTx: number;
  swapMb: number;
  processCount: number;
}

const MAX_HISTORY = 300; // 5 min at 1s intervals, 10 min at 2s

/** Rolling buffer of system metric snapshots. */
export const metricsHistory = writable<MetricsSnapshot[]>([]);

/**
 * Incremental series stores — appended to in pushMetrics() instead of
 * re-deriving the entire array on every update. This avoids creating
 * 5 new arrays (5 x 300 items = 1500 objects) every polling cycle.
 */
export const cpuSeries = writable<MetricPoint[]>([]);
export const ramSeries = writable<MetricPoint[]>([]);
export const netRxSeries = writable<MetricPoint[]>([]);
export const netTxSeries = writable<MetricPoint[]>([]);
export const swapSeries = writable<MetricPoint[]>([]);

/** Push a new stats snapshot into the rolling history buffer. */
export function pushMetrics(stats: SystemStats, cpuAvg: number): void {
  const snap: MetricsSnapshot = {
    time: Math.floor(Date.now() / 1000),
    cpuAvg,
    ramPct: stats.ram_used_pct,
    netRx: stats.net_rx_bytes_per_sec,
    netTx: stats.net_tx_bytes_per_sec,
    swapMb: stats.swap_used_mb,
    processCount: stats.total_processes,
  };

  // Dedupe by epoch second (#166): polls faster than 1s would otherwise
  // append duplicate timestamps that charts then have to drop. A second
  // snapshot within the same second replaces the latest sample instead.
  const pushOrReplace = <T extends { time: number }>(series: T[], item: T): T[] => {
    const last = series[series.length - 1];
    if (last && last.time === item.time) {
      series[series.length - 1] = item;
    } else {
      series.push(item);
      if (series.length > MAX_HISTORY) series.splice(0, series.length - MAX_HISTORY);
    }
    return series;
  };

  metricsHistory.update((history) => pushOrReplace(history, snap));

  // Append the new point to each series and trim to MAX_HISTORY
  const point = (value: number): MetricPoint => ({ time: snap.time, value });

  cpuSeries.update((s) => pushOrReplace(s, point(cpuAvg)));
  ramSeries.update((s) => pushOrReplace(s, point(stats.ram_used_pct)));
  netRxSeries.update((s) => pushOrReplace(s, point(stats.net_rx_bytes_per_sec)));
  netTxSeries.update((s) => pushOrReplace(s, point(stats.net_tx_bytes_per_sec)));
  swapSeries.update((s) => pushOrReplace(s, point(stats.swap_used_mb)));
}

export function _resetMetricsHistory(): void {
  metricsHistory.set([]);
  cpuSeries.set([]);
  ramSeries.set([]);
  netRxSeries.set([]);
  netTxSeries.set([]);
  swapSeries.set([]);
}
