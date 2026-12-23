import { test, expect } from "./fixtures";

import { gotoApp } from "./helpers";

// #132: no horizontal scrolling at narrow widths, and the top tab bar is
// fully keyboard-operable (APG pattern: arrows move + activate, roving
// tabindex keeps a single tab stop).
test.describe("responsive y teclado (#132)", () => {
  for (const width of [360, 768, 1100]) {
    test(`sin scroll horizontal a ${width}px`, async ({ page }) => {
      await page.setViewportSize({ width, height: 800 });
      await gotoApp(page);

      const overflow = await page.evaluate(() => {
        const el = document.documentElement;
        return el.scrollWidth - el.clientWidth;
      });
      expect(overflow, `document overflows by ${overflow}px at ${width}px`).toBeLessThanOrEqual(1);
    });
  }

  test("las flechas cambian de tab con activacion automatica", async ({ page }) => {
    await gotoApp(page);

    const processesTab = page.getByRole("tab", { name: /Processes/i }).first();
    await processesTab.focus();
    await expect(processesTab).toHaveAttribute("aria-selected", "true");
    await expect(processesTab).toHaveAttribute("tabindex", "0");

    await page.keyboard.press("ArrowRight");
    const networkTab = page.getByRole("tab", { name: /Network Map/i });
    await expect(networkTab).toHaveAttribute("aria-selected", "true");
    await expect(networkTab).toBeFocused();
    await expect(page.locator("#nav-panel-network")).toBeVisible();

    await page.keyboard.press("End");
    const settingsTab = page.getByRole("tab", { name: /Settings/i }).first();
    await expect(settingsTab).toHaveAttribute("aria-selected", "true");
    await expect(page.locator("#nav-panel-settings")).toBeVisible();

    await page.keyboard.press("Home");
    await expect(processesTab).toHaveAttribute("aria-selected", "true");
    await expect(page.locator("#nav-panel-processes")).toBeVisible();
  });
});
