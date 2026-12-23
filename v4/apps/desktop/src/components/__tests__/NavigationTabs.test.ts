import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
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
    // APG roving tabindex (#132): only the active tab is in the tab order.
    for (const tab of tabs) {
      const expected = tab.getAttribute("aria-selected") === "true" ? "0" : "-1";
      expect(tab.getAttribute("tabindex")).toBe(expected);
      expect(tab.getAttribute("aria-controls")).toMatch(/^nav-panel-/);
      expect(tab.id).toMatch(/^nav-tab-/);
    }
    (tabs[0] as HTMLElement).focus();
    expect(document.activeElement).toBe(tabs[0]);
  });

  it("arrow keys move and activate tabs; Home/End jump to the ends (#132)", async () => {
    const ontabchange = vi.fn();
    render(NavigationTabs, {
      props: { activeTab: "processes", ontabchange },
    });
    const tabs = screen.getAllByRole("tab");
    (tabs[0] as HTMLElement).focus();

    await fireEvent.keyDown(tabs[0], { key: "ArrowRight" });
    expect(ontabchange).toHaveBeenCalledWith("network");
    expect(document.activeElement?.id).toBe("nav-tab-network");

    await fireEvent.keyDown(document.activeElement as Element, { key: "End" });
    expect(ontabchange).toHaveBeenCalledWith("settings");

    await fireEvent.keyDown(document.activeElement as Element, { key: "Home" });
    expect(ontabchange).toHaveBeenCalledWith("processes");

    await fireEvent.keyDown(document.activeElement as Element, { key: "ArrowLeft" });
    expect(ontabchange).toHaveBeenCalledWith("settings");
  });

  it("arrow navigation skips hidden tabs", async () => {
    const ontabchange = vi.fn();
    render(NavigationTabs, {
      props: { activeTab: "processes", ontabchange, showNetwork: false, showBrowser: false },
    });
    const tabs = screen.getAllByRole("tab");
    (tabs[0] as HTMLElement).focus();
    await fireEvent.keyDown(tabs[0], { key: "ArrowRight" });
    expect(ontabchange).toHaveBeenCalledWith("aichat");
  });

  it("defines a visible :focus-visible indicator for .tab (WCAG 2.4.7)", () => {
    // happy-dom does not cascade component <style> into getComputedStyle,
    // so the indicator is asserted on the shipped stylesheet: removing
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
