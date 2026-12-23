import { createLogger, createGlobalErrorReporter } from "../logger";

describe("logger (#164)", () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("debug is a no-op outside dev but warn/error always log", () => {
    const debugSpy = vi.spyOn(console, "debug").mockImplementation(() => {});
    const warnSpy = vi.spyOn(console, "warn").mockImplementation(() => {});
    const errorSpy = vi.spyOn(console, "error").mockImplementation(() => {});

    const prodLogger = createLogger(() => false);
    prodLogger.debug("hidden");
    prodLogger.warn("shown-warn");
    prodLogger.error("shown-error");

    expect(debugSpy).not.toHaveBeenCalled();
    expect(warnSpy).toHaveBeenCalledWith("shown-warn");
    expect(errorSpy).toHaveBeenCalledWith("shown-error");
  });

  it("debug logs in dev mode", () => {
    const debugSpy = vi.spyOn(console, "debug").mockImplementation(() => {});
    const devLogger = createLogger(() => true);
    devLogger.debug("visible");
    expect(debugSpy).toHaveBeenCalledWith("visible");
  });
});

describe("createGlobalErrorReporter (#164)", () => {
  it("shows the first toast, rate-limits repeats, and allows again after cooldown", () => {
    let current = 0;
    const shown: string[] = [];
    const logged: unknown[][] = [];
    const report = createGlobalErrorReporter({
      showToast: (message) => shown.push(message),
      log: (...args: unknown[]) => logged.push(args),
      now: () => current,
      cooldownMs: 5000,
    });

    report("boom-1", new Error("boom-1"));
    expect(shown).toEqual(["boom-1"]);
    expect(logged).toHaveLength(1);

    current = 3000;
    report("boom-2");
    // Still logged, but toast is rate-limited.
    expect(logged).toHaveLength(2);
    expect(shown).toEqual(["boom-1"]);

    current = 5000;
    report("boom-3");
    expect(shown).toEqual(["boom-1", "boom-3"]);

    current = 9000;
    report("boom-4");
    expect(shown).toEqual(["boom-1", "boom-3"]);
  });

  it("logs the message when no detail is provided", () => {
    const logged: unknown[][] = [];
    const report = createGlobalErrorReporter({
      showToast: () => {},
      log: (...args: unknown[]) => logged.push(args),
      now: () => 0,
    });
    report("plain failure");
    expect(logged).toEqual([["[GLOBAL ERROR]", "plain failure"]]);
  });
});
