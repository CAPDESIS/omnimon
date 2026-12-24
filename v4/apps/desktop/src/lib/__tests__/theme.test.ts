import { describe, it, expect, beforeEach, afterEach, vi } from "vitest";
import { readFileSync } from "node:fs";
import path from "node:path";
import {
  themes,
  applyThemeTokens,
  detectPlatform,
  resolveCustomTheme,
  setCustomThemeOverrides,
  getCustomThemeOverrides,
  getCurrentThemeTokens,
  type ThemeId,
  type CustomThemeOverrides,
  type ThemeTokens,
} from "../theme";

describe("themes", () => {
  it("has dark, light, and cyberpunk themes", () => {
    expect(themes).toHaveProperty("dark");
    expect(themes).toHaveProperty("light");
    expect(themes).toHaveProperty("cyberpunk");
  });

  it("each theme has all required CSS variables", () => {
    const requiredVars: Array<keyof ThemeTokens> = [
      "--bg", "--bg-alt", "--bg-hover", "--bg-selected", "--bg-surface",
      "--fg", "--fg-dim", "--border", "--border-subtle",
      "--accent", "--accent-hover", "--accent-dim",
      "--danger", "--danger-hover", "--green", "--yellow",
      "--chart-cpu", "--chart-ram", "--chart-net-rx", "--chart-net-tx",
      "--chart-grid", "--chart-bg",
      "--toast-bg", "--toast-border",
      "--shadow-sm", "--shadow-md", "--shadow-lg",
      "--radius-sm", "--radius-md", "--radius-lg",
    ];

    for (const [name, tokens] of Object.entries(themes)) {
      for (const v of requiredVars) {
        expect(tokens).toHaveProperty(v);
        expect(typeof tokens[v]).toBe("string");
        expect(tokens[v].trim().length).toBeGreaterThan(0);
      }
    }
  });

  it("dark theme has dark background", () => {
    expect(themes.dark["--bg"]).toBe("#0a0a0b");
  });

  it("light theme has light background", () => {
    expect(themes.light["--bg"]).toBe("#fafafa");
  });

  it("cyberpunk theme has purple accent", () => {
    expect(themes.cyberpunk["--accent"]).toBe("#cc36e1");
  });
});

describe("applyThemeTokens", () => {
  const originalMatchMedia = window.matchMedia;

  beforeEach(() => {
    // Reset document state
    document.documentElement.removeAttribute("data-theme");
    for (const prop of Object.keys(themes.dark)) {
      document.documentElement.style.removeProperty(prop);
    }
  });

  afterEach(() => {
    window.matchMedia = originalMatchMedia;
    setCustomThemeOverrides(null);
  });

  it("applies dark theme tokens to root element", () => {
    applyThemeTokens("dark");
    expect(document.documentElement.getAttribute("data-theme")).toBe("dark");
    expect(document.documentElement.style.getPropertyValue("--bg")).toBe("#0a0a0b");
  });

  it("applies light theme tokens", () => {
    applyThemeTokens("light");
    expect(document.documentElement.getAttribute("data-theme")).toBe("light");
    expect(document.documentElement.style.getPropertyValue("--bg")).toBe("#fafafa");
  });

  it("applies cyberpunk theme tokens", () => {
    applyThemeTokens("cyberpunk");
    expect(document.documentElement.getAttribute("data-theme")).toBe("cyberpunk");
    expect(document.documentElement.style.getPropertyValue("--accent")).toBe("#cc36e1");
  });

  it("auto mode removes data-theme attribute", () => {
    document.documentElement.setAttribute("data-theme", "dark");
    applyThemeTokens("auto");
    expect(document.documentElement.hasAttribute("data-theme")).toBe(false);
  });

  it("auto mode usa dark cuando el sistema prefiere oscuro", () => {
    window.matchMedia = vi.fn().mockReturnValue({ matches: true }) as typeof window.matchMedia;

    applyThemeTokens("auto");

    expect(document.documentElement.style.getPropertyValue("--bg")).toBe(themes.dark["--bg"]);
    expect(document.documentElement.hasAttribute("data-theme")).toBe(false);
  });

  it("auto mode usa light cuando el sistema no prefiere oscuro", () => {
    window.matchMedia = vi.fn().mockReturnValue({ matches: false }) as typeof window.matchMedia;

    applyThemeTokens("auto");

    expect(document.documentElement.style.getPropertyValue("--bg")).toBe(themes.light["--bg"]);
  });

  it("falls back to dark for unknown theme id", () => {
    applyThemeTokens("unknown" as ThemeId);
    expect(document.documentElement.style.getPropertyValue("--bg")).toBe("#0a0a0b");
  });
});

describe("resolveCustomTheme", () => {
  it("merges overrides onto base theme", () => {
    const custom: CustomThemeOverrides = {
      name: "My Theme",
      base: "dark",
      overrides: { "--accent": "#ff0000", "--bg": "#111111" },
    };
    const resolved = resolveCustomTheme(custom);
    expect(resolved["--accent"]).toBe("#ff0000");
    expect(resolved["--bg"]).toBe("#111111");
    expect(resolved["--fg"]).toBe(themes.dark["--fg"]);
  });

  it("uses light as base when specified", () => {
    const custom: CustomThemeOverrides = {
      name: "Light Custom",
      base: "light",
      overrides: { "--accent": "#00ff00" },
    };
    const resolved = resolveCustomTheme(custom);
    expect(resolved["--accent"]).toBe("#00ff00");
    expect(resolved["--bg"]).toBe(themes.light["--bg"]);
  });
});

describe("custom theme overrides", () => {
  afterEach(() => setCustomThemeOverrides(null));

  it("set and get custom overrides", () => {
    const custom: CustomThemeOverrides = {
      name: "Test",
      base: "cyberpunk",
      overrides: { "--danger": "#ff00ff" },
    };
    setCustomThemeOverrides(custom);
    expect(getCustomThemeOverrides()).toEqual(custom);
  });

  it("can clear custom overrides", () => {
    setCustomThemeOverrides({ name: "Temp", base: "dark", overrides: {} });
    setCustomThemeOverrides(null);
    expect(getCustomThemeOverrides()).toBeNull();
  });

  it("applies custom theme with overrides", () => {
    setCustomThemeOverrides({
      name: "Test",
      base: "dark",
      overrides: { "--accent": "#abcdef" },
    });
    applyThemeTokens("custom");
    expect(document.documentElement.style.getPropertyValue("--accent")).toBe("#abcdef");
    expect(document.documentElement.getAttribute("data-theme")).toBe("custom");
  });

  it("falls back to dark when custom has no overrides set", () => {
    setCustomThemeOverrides(null);
    applyThemeTokens("custom");
    expect(document.documentElement.style.getPropertyValue("--bg")).toBe(themes.dark["--bg"]);
  });

  it("resolveCustomTheme cae a dark si la base no existe", () => {
    const resolved = resolveCustomTheme({
      name: "Broken",
      base: "unknown" as "dark",
      overrides: { "--accent": "#123456" },
    });

    expect(resolved["--bg"]).toBe(themes.dark["--bg"]);
    expect(resolved["--accent"]).toBe("#123456");
  });
});

describe("getCurrentThemeTokens", () => {
  it("returns current theme values from DOM", () => {
    applyThemeTokens("dark");
    const tokens = getCurrentThemeTokens();
    expect(tokens["--bg"]).toBe(themes.dark["--bg"]);
    expect(tokens["--fg"]).toBe(themes.dark["--fg"]);
  });
});

describe("detectPlatform", () => {
  const originalUserAgent = navigator.userAgent;

  afterEach(() => {
    Object.defineProperty(window.navigator, "userAgent", {
      value: originalUserAgent,
      configurable: true,
    });
  });

  it("detecta macos desde userAgent", () => {
    Object.defineProperty(window.navigator, "userAgent", {
      value: "Mozilla/5.0 (Macintosh; Intel Mac OS X 14_0)",
      configurable: true,
    });

    expect(detectPlatform()).toBe("macos");
  });

  it("detecta windows y linux", () => {
    Object.defineProperty(window.navigator, "userAgent", {
      value: "Mozilla/5.0 (Windows NT 10.0; Win64; x64)",
      configurable: true,
    });
    expect(detectPlatform()).toBe("windows");

    Object.defineProperty(window.navigator, "userAgent", {
      value: "Mozilla/5.0 (X11; Linux x86_64)",
      configurable: true,
    });
    expect(detectPlatform()).toBe("linux");
  });
});

// WCAG 2.1 AA contrast contract (#343). Pairs are the real rendered
// combinations: normal/secondary/muted text (incl. placeholders, which use
// --fg-muted) over every theme surface; state/role text over surfaces; and
// white button text over the --button-bg gradient stops shipped in
// Button.svelte. Restoring the pre-#343 values (#71717a, #16a34a, #ca8a04,
// #c026d3 in cyberpunk, or the white-mixed button gradients) fails here.
describe("WCAG AA contrast (#343)", () => {
  function relativeLuminance(hex: string): number {
    const channel = (i: number) => {
      const c = parseInt(hex.slice(i, i + 2), 16) / 255;
      return c <= 0.04045 ? c / 12.92 : Math.pow((c + 0.055) / 1.055, 2.4);
    };
    return 0.2126 * channel(1) + 0.7152 * channel(3) + 0.0722 * channel(5);
  }

  function contrastRatio(a: string, b: string): number {
    const la = relativeLuminance(a);
    const lb = relativeLuminance(b);
    const [hi, lo] = la >= lb ? [la, lb] : [lb, la];
    return (hi + 0.05) / (lo + 0.05);
  }

  // Mirrors color-mix(in srgb, <hex> <pctToken>%, black) from Button.svelte.
  function mixWithBlack(hex: string, pctToken: number): string {
    const src = [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16));
    const mixed = src.map((v) => Math.round((v * pctToken) / 100));
    return `#${mixed.map((v) => v.toString(16).padStart(2, "0")).join("")}`;
  }

  const textTokens = ["--text-primary", "--fg", "--text-secondary", "--fg-dim", "--fg-muted"] as const;
  const stateTokens = ["--accent", "--danger", "--success", "--warning"] as const;
  const allSurfaces = ["--bg", "--bg-secondary", "--bg-alt", "--bg-card", "--bg-surface", "--bg-hover", "--bg-selected"] as const;
  // Alert colors also land on hovered and selected rows, and the accent on
  // its own dim chip.
  const surfaces = [...allSurfaces, "--accent-dim"] as const;

  it("normal text reaches 4.5:1 on every surface in all themes", () => {
    for (const [name, tokens] of Object.entries(themes)) {
      for (const fg of textTokens) {
        for (const bg of allSurfaces) {
          const ratio = contrastRatio(tokens[fg], tokens[bg]);
          expect(ratio, `${name} ${fg} on ${bg}`).toBeGreaterThanOrEqual(4.5);
        }
      }
    }
  });

  it("state/role text reaches 4.5:1 on theme surfaces in all themes", () => {
    for (const [name, tokens] of Object.entries(themes)) {
      for (const fg of stateTokens) {
        for (const bg of surfaces) {
          const ratio = contrastRatio(tokens[fg], tokens[bg]);
          expect(ratio, `${name} ${fg} on ${bg}`).toBeGreaterThanOrEqual(4.5);
        }
      }
    }
  });

  it("white button text reaches 4.5:1 on both gradient stops of primary and danger", () => {
    for (const [name, tokens] of Object.entries(themes)) {
      for (const token of ["--accent", "--accent-hover", "--danger", "--danger-hover"] as const) {
        for (const pct of [86, 76]) {
          const ratio = contrastRatio("#ffffff", mixWithBlack(tokens[token], pct));
          expect(ratio, `${name} white on ${token} ${pct}%`).toBeGreaterThanOrEqual(4.5);
        }
      }
    }
  });

  it("ships black-mixed button gradients in Button.svelte (no white lightening)", () => {
    const source = readFileSync(
      path.resolve(__dirname, "..", "..", "components", "Button.svelte"),
      "utf8",
    );
    expect(source).toContain("var(--accent) 86%, black 14%");
    expect(source).toContain("var(--accent) 76%, black 24%");
    expect(source).toContain("var(--danger) 86%, black 14%");
    expect(source).toContain("var(--danger) 76%, black 24%");
    const primaryBg = source.match(/\.ui-button--primary \{[^}]*--button-bg:\s*([^;]+);/)?.[1] ?? "";
    expect(primaryBg).not.toContain("white");
  });
});
