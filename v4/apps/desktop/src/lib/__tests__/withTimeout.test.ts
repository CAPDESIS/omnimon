import { describe, it, expect, vi, afterEach } from "vitest";
import { withTimeout, RequestCancelledError } from "../withTimeout";

afterEach(() => vi.useRealTimers());

describe("withTimeout", () => {
  it("resolves and clears the pending timer", async () => {
    vi.useFakeTimers();
    await expect(withTimeout(Promise.resolve(7), 1000, "late")).resolves.toBe(7);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("clears the timer when the work rejects", async () => {
    vi.useFakeTimers();
    await expect(withTimeout(Promise.reject(new Error("boom")), 1000, "late")).rejects.toThrow("boom");
    expect(vi.getTimerCount()).toBe(0);
  });

  it("rejects with the timeout message", async () => {
    vi.useFakeTimers();
    const p = withTimeout(new Promise(() => {}), 1000, "too slow");
    const assertion = expect(p).rejects.toThrow("too slow");
    await vi.advanceTimersByTimeAsync(1000);
    await assertion;
  });

  it("rejects with RequestCancelledError on abort and drops the timer", async () => {
    vi.useFakeTimers();
    const ctrl = new AbortController();
    const p = withTimeout(new Promise(() => {}), 1000, "late", ctrl.signal);
    ctrl.abort();
    await expect(p).rejects.toBeInstanceOf(RequestCancelledError);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("rejects immediately when already aborted", async () => {
    const ctrl = new AbortController();
    ctrl.abort();
    await expect(withTimeout(Promise.resolve(1), 1000, "late", ctrl.signal)).rejects.toBeInstanceOf(
      RequestCancelledError,
    );
  });
});
