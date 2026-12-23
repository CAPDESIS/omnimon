import { get } from "svelte/store";

import { resolvedLocale, trackLocale } from "./i18n";

/**
 * Central formatting helpers (#166). One implementation for byte sizes,
 * rates, percents, clocks and duration ordering, used by every surface
 * instead of per-component copies with divergent precision or units.
 */
const BYTE_UNITS = ["B", "KB", "MB", "GB", "TB"] as const;

function unitIndex(value: number): number {
  let idx = 0;
  let rest = value;
  while (rest >= 1024 && idx < BYTE_UNITS.length - 1) {
    rest /= 1024;
    idx += 1;
  }
  return idx;
}

/** Formats a byte count (not a rate): 1024 -> "1.0 KB", 1 GiB -> "1.0 GB". */
export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return "0 B";
  const idx = unitIndex(bytes);
  const scaled = bytes / 1024 ** idx;
  return idx === 0 ? `${Math.round(scaled)} B` : `${formatNumber(scaled)} ${BYTE_UNITS[idx]}`;
}

/** Formats a bytes-per-second rate: B/s .. TB/s. */
export function formatRate(bytesPerSec: number, fractionDigits = 1): string {
  if (!Number.isFinite(bytesPerSec) || bytesPerSec < 0) return "0 B/s";
  const idx = unitIndex(bytesPerSec);
  const scaled = bytesPerSec / 1024 ** idx;
  return idx === 0 ? `${scaled.toFixed(0)} B/s` : `${formatNumber(scaled, fractionDigits)} ${BYTE_UNITS[idx]}/s`;
}

/** Compat alias for pre-existing imports; the original stopped at MB/s. */
export function formatNetworkRate(bytesPerSec: number): string {
  return formatRate(bytesPerSec, 1);
}

// Building an Intl.NumberFormat is expensive and process tables format
// hundreds of cells per tick, so keep one per locale and precision.
const numberFormats = new Map<string, Intl.NumberFormat>();

/**
 * Locale-aware number (decimal comma in es) with fixed fraction digits and no
 * thousands separator. Like t(), it re-runs templates on a locale switch.
 */
export function formatNumber(value: number, fractionDigits = 1): string {
  trackLocale();
  const lang = get(resolvedLocale);
  const key = `${lang}:${fractionDigits}`;
  let format = numberFormats.get(key);
  if (!format) {
    format = new Intl.NumberFormat(lang, {
      minimumFractionDigits: fractionDigits,
      maximumFractionDigits: fractionDigits,
      useGrouping: false,
    });
    numberFormats.set(key, format);
  }
  return format.format(value);
}

/** Locale-aware percent text, e.g. "12,3%" in es. */
export function formatPercent(value: number, fractionDigits = 1): string {
  return `${formatNumber(value, fractionDigits)}%`;
}

/** Clock time in the UI locale instead of the OS locale. */
export function formatClock(date: Date, options: { seconds?: boolean } = {}): string {
  trackLocale();
  return new Intl.DateTimeFormat(get(resolvedLocale), {
    hour: "2-digit",
    minute: "2-digit",
    ...(options.seconds ? { second: "2-digit" as const } : {}),
  }).format(date);
}

const DURATION_TOKEN = /(\d+)\s*(d|h|m|s)/gi;
const UNIT_SECONDS: Record<string, number> = { d: 86_400, h: 3_600, m: 60, s: 1 };

/**
 * Parses a duration label into seconds: "90s", "3h 15m", "1:30:00".
 * Returns null when the text is not a well-formed duration.
 */
export function parseDurationSeconds(text: string): number | null {
  const trimmed = text.trim();
  if (!trimmed) return null;
  if (/^\d+:\d{2}(:\d{2})?$/.test(trimmed)) {
    const parts = trimmed.split(":").map(Number);
    return parts.length === 3 ? parts[0] * 3_600 + parts[1] * 60 + parts[2] : parts[0] * 60 + parts[1];
  }
  let total = 0;
  let matched = false;
  let consumed = "";
  for (const m of trimmed.matchAll(DURATION_TOKEN)) {
    total += Number(m[1]) * (UNIT_SECONDS[m[2].toLowerCase()] ?? 0);
    consumed += m[0];
    matched = true;
  }
  if (!matched) return null;
  if (consumed.replace(/\s+/g, "") !== trimmed.replace(/\s+/g, "")) return null;
  return total;
}

const numericCollator = new Intl.Collator(undefined, { numeric: true });

/** Collator with numeric segments: "10.0.0.2" < "10.0.0.10", "9m" < "10m". */
export function compareStringsNumeric(a: string, b: string): number {
  return numericCollator.compare(a, b);
}

/**
 * Orders duration labels by their real length ("59m" < "1h" < "3h 15m");
 * falls back to the numeric collator for text that is not a duration.
 */
export function compareDurations(a: string, b: string): number {
  const sa = parseDurationSeconds(a);
  const sb = parseDurationSeconds(b);
  if (sa !== null && sb !== null) return sa - sb;
  return numericCollator.compare(a, b);
}
