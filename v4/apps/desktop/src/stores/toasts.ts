import { writable } from "svelte/store";

export type ToastLevel = "info" | "success" | "warning" | "error";

export interface Toast {
  id: string;
  level: ToastLevel;
  title: string;
  message?: string;
  duration: number; // ms, 0 = sticky
  createdAt: number;
}

let nextId = 0;

export const toasts = writable<Toast[]>([]);

/** Max simultaneous toasts (#132): beyond this the OLDEST is dropped. */
export const MAX_TOASTS = 4;

/** Add a toast notification. Returns the toast id for manual dismissal. */
interface ToastTimer {
  timer: ReturnType<typeof setTimeout>;
  expiresAt: number;
  /** Non-null while paused (hover/focus): ms left before auto-dismiss. */
  remaining: number | null;
}
const dismissTimers = new Map<string, ToastTimer>();

function armTimer(id: string, ms: number): void {
  dismissTimers.set(id, {
    timer: setTimeout(() => dismissToast(id), ms),
    expiresAt: Date.now() + ms,
    remaining: null,
  });
}

/** Freeze auto-dismiss (pointer hover / keyboard focus, #132). */
export function pauseToast(id: string): void {
  const entry = dismissTimers.get(id);
  if (!entry || entry.remaining !== null) return;
  clearTimeout(entry.timer);
  entry.remaining = Math.max(0, entry.expiresAt - Date.now());
}

/** Resume auto-dismiss after [`pauseToast`]. */
export function resumeToast(id: string): void {
  const entry = dismissTimers.get(id);
  if (!entry || entry.remaining === null) return;
  const ms = entry.remaining;
  clearTimeout(entry.timer);
  entry.remaining = null;
  entry.timer = setTimeout(() => dismissToast(id), ms);
  entry.expiresAt = Date.now() + ms;
}

export function addToast(
  level: ToastLevel,
  title: string,
  message?: string,
  duration = 4000,
): string {
  const id = `toast-${++nextId}`;
  const toast: Toast = { id, level, title, message, duration, createdAt: Date.now() };
  toasts.update((t) => {
    const next = [...t, toast];
    if (next.length <= MAX_TOASTS) return next;
    // Cap (#132): drop the oldest beyond MAX_TOASTS and cancel their timers.
    const evicted = next.slice(0, next.length - MAX_TOASTS);
    for (const old of evicted) {
      const entry = dismissTimers.get(old.id);
      if (entry) {
        clearTimeout(entry.timer);
        dismissTimers.delete(old.id);
      }
    }
    return next.slice(next.length - MAX_TOASTS);
  });

  if (duration > 0) {
    armTimer(id, duration);
  }
  return id;
}

/** Remove a toast by id. */
export function dismissToast(id: string): void {
  const entry = dismissTimers.get(id);
  if (entry !== undefined) {
    clearTimeout(entry.timer);
    dismissTimers.delete(id);
  }
  toasts.update((t) => t.filter((x) => x.id !== id));
}

/** Convenience wrappers. */
export const toast = {
  info: (title: string, message?: string, duration?: number) => addToast("info", title, message, duration),
  success: (title: string, message?: string, duration?: number) => addToast("success", title, message, duration),
  warning: (title: string, message?: string, duration?: number) => addToast("warning", title, message, duration),
  error: (title: string, message?: string, duration?: number) => addToast("error", title, message, duration ?? 6000),
};

export function _resetToasts(): void {
  dismissTimers.forEach((entry) => clearTimeout(entry.timer));
  dismissTimers.clear();
  toasts.set([]);
  nextId = 0;
}
