import { expect, MOCK_METRICS, test } from "./fixtures";
import { disableGrouping, gotoApp, openSettingsModal } from "./helpers";

function metricsWithStartTime() {
  return {
    ...MOCK_METRICS,
    processes: MOCK_METRICS.processes.map((proc) => ({
      ...proc,
      start_time: 1_700_000_000,
    })),
  };
}

test.describe("empty metrics state (#163)", () => {
  test.use({
    mockOverrides: {
      metrics: {
        ...MOCK_METRICS,
        stats: { ...MOCK_METRICS.stats, total_processes: 0 },
        processes: [],
      },
    },
  });

  test("shows empty state and keeps table headers visible", async ({ page }) => {
    await page.goto("/");
    await expect(page).toHaveTitle(/OmniMon/);
    await expect(page.getByRole("textbox", { name: /Search processes/i })).toBeVisible({
      timeout: 15_000,
    });
    await expect(page.getByRole("table", { name: /Process list/i })).toBeVisible();
    await expect(page.getByText("Name")).toBeVisible();
    await expect(page.getByText("No processes to show")).toBeVisible();
  });
});

test.describe("kill confirmation cancel vs accept (#163)", () => {
  test.use({
    mockOverrides: {
      metrics: metricsWithStartTime(),
    },
  });

  test("cancel does not invoke kill_processes; accept invokes it and removes row", async ({ page }) => {
    await gotoApp(page);
    await disableGrouping(page);

    const checkbox = page.getByRole("checkbox", { name: /Chrome Helper/i });
    await checkbox.check();
    await page.locator(".table-wrap .sort-button").first().focus();
    await page.keyboard.press("Delete");

    const dialog = page.getByRole("alertdialog");
    await expect(dialog).toBeVisible();
    await dialog.getByRole("button", { name: "No", exact: true }).click();
    await expect(dialog).toHaveCount(0);
    await expect(page.getByText("Chrome Helper")).toBeVisible();

    const callsAfterCancel = await page.evaluate(() =>
      ((window as unknown as { __OMNIMON_MOCK_INVOCATIONS__?: Array<{ cmd: string }> })
        .__OMNIMON_MOCK_INVOCATIONS__ ?? [])
        .filter((c) => c.cmd === "kill_processes").length,
    );
    expect(callsAfterCancel).toBe(0);

    await page.locator(".table-wrap .sort-button").first().focus();
    await page.keyboard.press("Delete");
    await expect(dialog).toBeVisible();
    await dialog.getByRole("button", { name: "Yes", exact: true }).click();
    await expect(dialog).toHaveCount(0);

    await expect
      .poll(async () =>
        page.evaluate(() =>
          ((window as unknown as { __OMNIMON_MOCK_INVOCATIONS__?: Array<{ cmd: string }> })
            .__OMNIMON_MOCK_INVOCATIONS__ ?? [])
            .filter((c) => c.cmd === "kill_processes").length,
        ),
      )
      .toBe(1);
    await expect(page.getByText("Chrome Helper")).toHaveCount(0);
  });
});

test.describe("kill error path (#163)", () => {
  test.use({
    mockOverrides: {
      metrics: metricsWithStartTime(),
      killProcessesError: "Permission denied",
    },
  });

  test("surfaces error toast without uncaught pageerror when kill_processes fails", async ({ page }) => {
    const errors: string[] = [];
    page.on("pageerror", (err) => errors.push(err.message));

    await gotoApp(page);
    await disableGrouping(page);

    await page.getByRole("checkbox", { name: /Chrome Helper/i }).check();
    await page.locator(".table-wrap .sort-button").first().focus();
    await page.keyboard.press("Delete");

    const dialog = page.getByRole("alertdialog");
    await expect(dialog).toBeVisible();
    await dialog.getByRole("button", { name: "Yes", exact: true }).click();

    await expect(page.getByText("Kill failed")).toBeVisible();
    await expect(page.getByText(/Permission denied/i)).toBeVisible();
    expect(errors).toEqual([]);
  });
});

test.describe("stored cloud key (#163)", () => {
  test("without a stored key the field asks for one", async ({ page }) => {
    await gotoApp(page);
    await openSettingsModal(page);
    await expect(page.getByLabel("API Key:")).toHaveAttribute("placeholder", "Enter your CrabNebula API key");
  });

  test.describe("with a stored key", () => {
    test.use({ mockOverrides: { hasCloudKey: true } });

    test("the field says a key is saved and stays empty", async ({ page }) => {
      await gotoApp(page);
      await openSettingsModal(page);
      const field = page.getByLabel("API Key:");
      await expect(field).toHaveAttribute("placeholder", "Key saved. Enter a new one to replace it");
      await expect(field).toHaveValue("");
    });
  });
});
