/**
 * Central logging (#164). Debug output only reaches the console in dev
 * builds; warn/error always do. The global-error reporter additionally
 * surfaces a rate-limited toast so window-level failures are visible to
 * the user instead of dying silently in the console.
 */
export interface Logger {
  debug: (...args: unknown[]) => void;
  warn: (...args: unknown[]) => void;
  error: (...args: unknown[]) => void;
}

export function createLogger(isDev: () => boolean): Logger {
  return {
    debug: (...args: unknown[]) => {
      if (isDev()) console.debug(...args);
    },
    warn: (...args: unknown[]) => console.warn(...args),
    error: (...args: unknown[]) => console.error(...args),
  };
}

export const logger: Logger = createLogger(() => import.meta.env?.DEV ?? false);

const SECRET_PATTERN =
  /\b(?:sk-[\w-]{8,}|AIza[\w-]{10,}|cn_(?:live|test)_\w+)|\bBearer\s+\S+|([?&](?:api_?)?key=)[^&\s"]+/gi;

/**
 * One-line summary for release builds: no object dump (validation errors carry
 * the rejected payload, such as tabs or processes) and no credentials.
 */
export function describeError(detail: unknown): string {
  // IPC validation messages can embed the rejected value: name the field only.
  const field = detail instanceof Error && "field" in detail ? detail.field : undefined;
  const text =
    detail instanceof Error
      ? `${detail.name}: ${typeof field === "string" ? field : detail.message}`
      : typeof detail === "string"
        ? detail
        : Object.prototype.toString.call(detail);
  return text
    .replace(SECRET_PATTERN, (_match, prefix?: string) => `${prefix ?? ""}[redacted]`)
    .slice(0, 300);
}

/** Browsers report this through window.onerror although nothing failed. */
export function isBenignWindowError(message: string): boolean {
  return message.startsWith("ResizeObserver loop");
}

export interface GlobalErrorReporterDeps {
  /** Shows the user-visible toast. */
  showToast: (message: string) => void;
  /** Logs the raw detail to the console (defaults to console.error). */
  log?: (...args: unknown[]) => void;
  /** Clock, injectable for tests. */
  now?: () => number;
  /** Minimum gap between toasts, in ms. Defaults to 5000. */
  cooldownMs?: number;
}

export type GlobalErrorReporter = (message: string, detail?: unknown) => void;

/**
 * Builds a handler for window error/unhandledrejection events: always
 * logs, and shows a toast at most once per cooldown window so an error
 * loop cannot spam toasts.
 */
export function createGlobalErrorReporter(deps: GlobalErrorReporterDeps): GlobalErrorReporter {
  const cooldownMs = deps.cooldownMs ?? 5000;
  const now = deps.now ?? Date.now;
  const log = deps.log ?? ((...args: unknown[]) => console.error(...args));
  let lastShownAt: number | null = null;
  return (message, detail) => {
    log("[GLOBAL ERROR]", detail ?? message);
    const current = now();
    if (lastShownAt === null || current - lastShownAt >= cooldownMs) {
      lastShownAt = current;
      deps.showToast(message);
    }
  };
}
