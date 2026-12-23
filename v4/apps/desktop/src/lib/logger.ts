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
