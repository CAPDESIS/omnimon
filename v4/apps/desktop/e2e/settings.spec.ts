import { test, expect } from "./fixtures";

import { gotoApp, openSettingsModal, rootCssVar } from "./helpers";

test.describe("ajustes", () => {
  test("abre settings y cambia tema", async ({ page }) => {
    await gotoApp(page);
    await openSettingsModal(page);

    expect(await rootCssVar(page, "--bg-primary")).toBe("#0a0a0b");

    await page.getByRole("button", { name: /Select Theme/i }).click();
    await page.getByRole("button", { name: "Light", exact: true }).click();
    expect(await rootCssVar(page, "--bg-primary")).toBe("#fafafa");

    await page.getByRole("button", { name: /Select Theme/i }).click();
    await page.getByRole("button", { name: "Cyberpunk", exact: true }).click();
    expect(await rootCssVar(page, "--bg-primary")).toBe("#0b0014");
  });

  test("cambia el idioma de EN a ES", async ({ page }) => {
    await gotoApp(page);
    await openSettingsModal(page);

    const languageLabel = page.locator('label[for="locale-select"]');
    await expect(languageLabel).toHaveText("Language");
    await page.locator("#locale-select").selectOption("es");
    await expect(page.locator("#locale-select")).toHaveValue("es");
    await expect(page.locator("html")).toHaveAttribute("lang", "es");
    // Mounted text must follow <html lang>, not wait for a remount.
    await expect(languageLabel).toHaveText("Idioma");

    await page.locator("#locale-select").selectOption("en");
    await expect(page.locator("html")).toHaveAttribute("lang", "en");
    await expect(languageLabel).toHaveText("Language");

    const autoLocale = await page.evaluate(() => {
      const language = navigator.language.slice(0, 2);
      return language === "en" || language === "es" ? language : "en";
    });
    await page.locator("#locale-select").selectOption("auto");
    await expect(page.locator("html")).toHaveAttribute("lang", autoLocale);
  });
});
