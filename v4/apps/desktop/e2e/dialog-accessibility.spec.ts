import { test, expect } from "./fixtures";

import { disableGrouping, gotoApp, openSettingsModal } from "./helpers";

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
      await openSettingsModal(page);
      await page.keyboard.press("Backspace");
      await expect(page.getByRole("alertdialog")).toHaveCount(0);
      await expect(page.getByRole("dialog", { name: /Settings/i })).toBeVisible();

      const dimensions = await page.evaluate(() => {
        const panel = document.querySelector<HTMLElement>(".ui-modal-panel");
        const rect = panel?.getBoundingClientRect();
        return {
          viewportWidth: window.innerWidth,
          documentWidth: document.documentElement.scrollWidth,
          panelLeft: rect?.left ?? 0,
          panelRight: rect?.right ?? 0,
        };
      });
      expect(dimensions.documentWidth).toBeLessThanOrEqual(dimensions.viewportWidth);
      expect(dimensions.panelLeft).toBeGreaterThanOrEqual(0);
      expect(dimensions.panelRight).toBeLessThanOrEqual(dimensions.viewportWidth);
      await page.keyboard.press("Escape");
      await expect(page.getByRole("dialog", { name: /Settings/i })).toHaveCount(0);
    }
  });
});
