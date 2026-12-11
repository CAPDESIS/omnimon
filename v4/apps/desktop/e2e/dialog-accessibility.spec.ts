import { test, expect } from "./fixtures";

import { disableGrouping, gotoApp, openProcessModal } from "./helpers";

test.describe("diálogos y atajos de teclado", () => {
  test("confirma con el botón enfocado, cancela con No y restaura el foco", async ({ page }) => {
    await gotoApp(page);
    await disableGrouping(page);

    const processCheckbox = page.getByRole("checkbox", { name: /Chrome Helper/i });
    await processCheckbox.check();
    const tableButton = page.locator('.table-wrap .sort-button').first();
    await tableButton.focus();
    await page.keyboard.press("Delete");

    const dialog = page.getByRole("alertdialog");
    await expect(dialog).toBeVisible();
    const noButton = dialog.getByRole("button", { name: "No", exact: true });
    const yesButton = dialog.getByRole("button", { name: "Yes", exact: true });
    await expect(noButton).toBeFocused();

    await page.keyboard.press("Delete");
    await expect(dialog).toHaveCount(1);
    await page.keyboard.press("Tab");
    await expect(yesButton).toBeFocused();
    await page.keyboard.press("Shift+Tab");
    await expect(noButton).toBeFocused();
    await page.keyboard.press("Escape");
    await expect(dialog).toHaveCount(0);
    await expect(tableButton).toBeFocused();

    await page.keyboard.press("Delete");
    await expect(dialog).toBeVisible();
    await page.keyboard.press("Enter");
    await expect(dialog).toHaveCount(0);
    await expect(tableButton).toBeFocused();

    await page.keyboard.press("Delete");
    await expect(dialog).toBeVisible();
    await yesButton.focus();
    await page.keyboard.press("Enter");
    await expect(dialog).toHaveCount(0);
  });

  test("Delete/Backspace no abre confirmación sobre Settings y el modal cabe en varios anchos", async ({ page }) => {
    await gotoApp(page);
    await disableGrouping(page);
    const processCheckbox = page.getByRole("checkbox", { name: /Chrome Helper/i });
    await processCheckbox.check();

    for (const width of [360, 390, 768, 1280, 1440]) {
      await page.setViewportSize({ width, height: 740 });
      // The toolbar button ignores clicks for its 500 ms action cooldown, so a
      // reopen right after Escape can be swallowed: retry the click until the
      // dialog is actually there instead of sleeping.
      await expect(async () => {
        await page.locator('button[title="AI Settings"], button[title="Ajustes de IA"]').first().click();
        await expect(page.getByRole("dialog", { name: /Settings|Ajustes/i })).toBeVisible({ timeout: 1_000 });
      }).toPass({ timeout: 10_000 });
      await page.keyboard.press("Backspace");
      await expect(page.getByRole("alertdialog")).toHaveCount(0);
      const settings = page.getByRole("dialog", { name: /Settings/i });
      await expect(settings).toBeVisible();

      const dimensions = await settings.evaluate((panel) => {
        const rect = panel.getBoundingClientRect();
        return {
          viewportWidth: window.innerWidth,
          documentWidth: document.documentElement.scrollWidth,
          panelLeft: rect.left,
          panelRight: rect.right,
        };
      });
      expect(dimensions.documentWidth).toBeLessThanOrEqual(dimensions.viewportWidth);
      expect(dimensions.panelLeft).toBeGreaterThanOrEqual(0);
      expect(dimensions.panelRight).toBeLessThanOrEqual(dimensions.viewportWidth);
      await page.keyboard.press("Escape");
      await expect(page.getByRole("dialog", { name: /Settings/i })).toHaveCount(0);
    }
  });

  test("Ctrl/Cmd+I sobre un modal de métricas deja un solo diálogo y Tab sigue funcionando", async ({ page }) => {
    await gotoApp(page);
    await disableGrouping(page);
    // Load the details module once, then focus the process row.
    await openProcessModal(page, "Chrome Helper");
    await page.keyboard.press("Escape");
    await expect(page.getByRole("dialog")).toHaveCount(0);
    await page.locator("tbody tr").filter({ hasText: "Chrome Helper" }).first().click();

    await page.locator(".metric-card", { has: page.locator(".metric-label", { hasText: /^CPU$/ }) }).first().click();
    await expect(page.getByRole("dialog")).toHaveCount(1);
    await page.keyboard.press("ControlOrMeta+i");

    const details = page.getByRole("dialog", { name: /Chrome Helper/i });
    await expect(details).toBeVisible();
    await expect(page.getByRole("dialog")).toHaveCount(1);

    const focusedLabels: string[] = [];
    for (let i = 0; i < 3; i++) {
      await page.keyboard.press("Tab");
      focusedLabels.push(
        await page.evaluate(() => {
          const active = document.activeElement as HTMLElement | null;
          return active ? active.outerHTML.slice(0, 80) : "";
        }),
      );
    }
    expect(new Set(focusedLabels).size).toBeGreaterThan(1);
  });
});
