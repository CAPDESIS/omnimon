import { defineConfig } from "@playwright/test";

// The production build under the CSP that Tauri enforces. It needs its own
// server: the dev server of playwright.config.ts injects <style> elements, so
// it cannot run under `style-src 'self'`.
const PORT = 1431;

export default defineConfig({
  testDir: "./e2e/csp",
  testMatch: ["*.spec.ts"],
  timeout: 60_000,
  expect: {
    timeout: 10_000,
  },
  forbidOnly: !!process.env.CI,
  retries: process.env.CI ? 1 : 0,
  workers: 1,
  reporter: [["list"]],
  use: {
    baseURL: `http://localhost:${PORT}`,
    trace: "on-first-retry",
  },
  projects: [
    {
      name: "chromium",
      use: {
        browserName: "chromium",
      },
    },
  ],
  webServer: {
    command: `bun run build && bun run preview --host 127.0.0.1 --port ${PORT} --strictPort`,
    port: PORT,
    reuseExistingServer: false,
    timeout: 240_000,
  },
});
