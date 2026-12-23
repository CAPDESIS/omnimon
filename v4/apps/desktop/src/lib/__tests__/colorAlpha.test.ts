import { describe, it, expect } from "vitest";
import { withAlpha } from "../colorAlpha";

describe("withAlpha (#132)", () => {
  it("hex 6-digit becomes rgba", () => {
    expect(withAlpha("#3b82f6", 0.25)).toBe("rgba(59, 130, 246, 0.250)");
  });

  it("hex 3-digit expands", () => {
    expect(withAlpha("#fff", 0.5)).toBe("rgba(255, 255, 255, 0.500)");
  });

  it("hex 8-digit drops the baked alpha", () => {
    expect(withAlpha("#3b82f680", 0.25)).toBe("rgba(59, 130, 246, 0.250)");
  });

  it("rgb() from getComputedStyle becomes rgba (old concat broke this)", () => {
    expect(withAlpha("rgb(59, 130, 246)", 0.188)).toBe("rgba(59, 130, 246, 0.188)");
  });

  it("rgba() alpha is replaced, not concatenated", () => {
    expect(withAlpha("rgba(59, 130, 246, 0.9)", 0.5)).toBe("rgba(59, 130, 246, 0.500)");
  });

  it("hsl() converts to rgba", () => {
    // hsl(217, 91%, 60%) = rgb(60, 131, 246) under the CSS Color 4 formula.
    expect(withAlpha("hsl(217, 91%, 60%)", 1)).toBe("rgba(60, 131, 246, 1.000)");
  });

  it("oklch() and var() fall back to color-mix", () => {
    expect(withAlpha("oklch(0.6 0.15 230)", 0.25)).toBe(
      "color-mix(in srgb, oklch(0.6 0.15 230) 25.0%, transparent)",
    );
    expect(withAlpha("var(--accent)", 0.02)).toBe(
      "color-mix(in srgb, var(--accent) 2.0%, transparent)",
    );
  });

  it("alpha is clamped to 0..1", () => {
    expect(withAlpha("#000000", 7)).toBe("rgba(0, 0, 0, 1.000)");
    expect(withAlpha("#000000", -3)).toBe("rgba(0, 0, 0, 0.000)");
  });
});
