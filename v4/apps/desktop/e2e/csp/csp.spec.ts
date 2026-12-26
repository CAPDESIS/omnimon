import { readFileSync } from "node:fs";

import type { Locator, Page } from "@playwright/test";

import { expect, MOCK_METRICS, test } from "../fixtures";
import { gotoApp, openProcessModal, openTopTab } from "../helpers";

const CSP: string = JSON.parse(
  readFileSync(new URL("../../src-tauri/tauri.conf.json", import.meta.url), "utf-8"),
).app.security.csp;

test.beforeEach(async ({ page }) => {
  await page.route("**/*", async (route) => {
    if (route.request().resourceType() !== "document") return route.fallback();
    const response = await route.fetch();
    await route.fulfill({
      response,
      headers: { ...response.headers(), "content-security-policy": CSP },
    });
  });
  await page.addInitScript(() => {
    const seen: string[] = [];
    Object.defineProperty(window, "__CSP_VIOLATIONS__", { value: seen });
    document.addEventListener("securitypolicyviolation", (event) => {
      // lightweight-charts creates one <style> element for its attribution
      // link; TvChart.svelte ships those rules and the test checks the result.
      if (event.violatedDirective === "style-src-elem" && event.sourceFile.includes("/assets/charts-")) return;
      seen.push(`${event.violatedDirective} ${event.sourceFile}:${event.lineNumber}:${event.columnNumber}`);
    });
  });
});

/** No violation so far, and every style attribute on screen took effect. */
async function expectStylesAllowed(page: Page) {
  const result = await page.evaluate(() => ({
    violations: (window as unknown as { __CSP_VIOLATIONS__: string[] }).__CSP_VIOLATIONS__,
    rejected: Array.from(document.querySelectorAll<HTMLElement>("[style]"))
      .filter((el) => el.getAttribute("style")?.trim() && el.style.length === 0)
      .map((el) => `<${el.tagName.toLowerCase()}> ${el.getAttribute("style")}`),
  }));
  expect(result).toEqual({ violations: [], rejected: [] });
}

async function expectCss(locator: Locator, css: Record<string, string>) {
  for (const [property, value] of Object.entries(css)) {
    await expect(locator).toHaveCSS(property, value);
  }
}

test("the policy under test is the one Tauri ships", async ({ page }) => {
  const response = await page.goto("/");
  expect(response?.headers()["content-security-policy"]).toBe(CSP);
  expect(CSP).toContain("style-src 'self';");
  expect(CSP).not.toContain("unsafe-inline");
});

test("processes view and process details", async ({ page }) => {
  await gotoApp(page);
  await expectCss(page.locator("body"), { "margin-top": "0px", "overflow-y": "hidden" });
  // Interpolated styles go through the CSSOM and must keep working.
  await expect(page.locator(".bar-fill").first()).toHaveAttribute("style", /width:/);
  await expectStylesAllowed(page);

  await openProcessModal(page, "Chrome");
  await expectCss(page.locator(".tab-row-title").first(), { "white-space": "nowrap", cursor: "pointer" });
  await expectCss(page.locator(".tab-row-check").first(), { width: "13px", height: "13px" });
  await expectCss(page.locator(".tab-row-domain").first(), { "max-width": "120px" });
  await expectCss(page.locator(".tab-row-close").first(), { width: "20px", "border-top-width": "0px" });
  await expectStylesAllowed(page);
});

test("metric chart keeps the attribution link in place", async ({ page }) => {
  await gotoApp(page);
  // A chart needs two samples; the backend pushes them as events.
  await expect(async () => {
    await page.evaluate((metrics) => {
      (window as unknown as { __OMNIMON_MOCK_EMIT__: (event: string, payload: unknown) => void })
        .__OMNIMON_MOCK_EMIT__("metrics-update", metrics);
    }, MOCK_METRICS);
    await expect(page.locator(".tv-chart--sparkline").first()).toBeAttached({ timeout: 500 });
  }).toPass({ timeout: 15_000 });
  await page.locator("button.metric-button").first().click();
  await expectCss(page.locator("a#tv-attr-logo").first(), { position: "absolute", width: "35px", height: "19px" });
  await expectStylesAllowed(page);
});

test("network, browser, AI and settings tabs", async ({ page }) => {
  await gotoApp(page);
  await openTopTab(page, /Network Map/i);
  await expectCss(page.locator(".network-alerts-toggle"), { display: "flex", "column-gap": "8px" });
  await expectCss(page.locator(".context-chat-input").first(), { resize: "none" });
  await expectStylesAllowed(page);

  for (const name of [/Browser Tabs/i, /AI/i, /Settings/i]) {
    await openTopTab(page, name);
    await expect(page.getByRole("tabpanel")).toBeVisible();
    await expect(page.locator(".lazy-panel-fallback")).toHaveCount(0);
    await expectStylesAllowed(page);
  }
});

test.describe("basic user mode", () => {
  test.use({ mockOverrides: { initialStore: { userMode: "basic" } } });

  test("the network hint card is styled", async ({ page }) => {
    await gotoApp(page);
    await openTopTab(page, /Network Map/i);
    await expectCss(page.locator(".mode-hint-card"), { display: "flex", "border-top-width": "1px", "padding-top": "14px" });
    await expectCss(page.locator(".mode-hint-label"), { "text-transform": "uppercase" });
    await expectStylesAllowed(page);
  });
});
