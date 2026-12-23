import { cleanup, render, screen } from "@testing-library/svelte";
import { readFileSync } from "node:fs";
import path from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import NavigationTabs from "../layout/NavigationTabs.svelte";

describe("NavigationTabs (#349)", () => {
  afterEach(cleanup);

  it("renders focusable tab buttons reachable by keyboard", () => {
    render(NavigationTabs, {
      props: { activeTab: "processes", ontabchange: vi.fn() },
    });
    const tabs = screen.getAllByRole("tab");
    expect(tabs.length).toBeGreaterThanOrEqual(5);
    for (const tab of tabs) {
      expect(tab.getAttribute("tabindex")).not.toBe("-1");
    }
    tabs[1].focus();
    expect(document.activeElement).toBe(tabs[1]);
  });

  it("defines a visible :focus-visible indicator for .tab (WCAG 2.4.7)", () => {
    // happy-dom does not cascade component <style> into getComputedStyle,
    // so the indicator is asserted on the shipped stylesheet — removing
    // the :focus-visible rule fails this test (anti-mutation, per issue).
    const source = readFileSync(
      path.resolve(__dirname, "..", "layout", "NavigationTabs.svelte"),
      "utf8",
    );
    const focusRule = source.match(/\.tab:focus-visible\s*\{([^}]*)\}/)?.[1] ?? "";
    expect(focusRule).toContain("outline");
    expect(focusRule).not.toContain("outline: none");
  });
});
