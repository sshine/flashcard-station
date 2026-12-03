// The Playwright runner, from the flake: no package.json, no npm script.
//
// The suite talks to a throwaway server that `just serve-e2e` starts
// (Playwright does it through webServer) — a database of its own, a fixture
// session key, and plain HTTP so the browser may hold the session cookie.
import { defineConfig, devices } from "@playwright/test";

const PORT = 8081;
const BASE_URL = `http://127.0.0.1:${PORT}`;

export default defineConfig({
  testDir: "./tests",
  outputDir: "./test-results",
  // One database, one server: parallel workers would race each other's
  // projects. The suite is small; the wall clock does not suffer.
  fullyParallel: false,
  workers: 1,
  forbidOnly: !!process.env.CI,
  retries: process.env.CI ? 1 : 0,
  reporter: [
    ["list"],
    ["html", { outputFolder: "playwright-report", open: "never" }],
  ],
  use: {
    baseURL: BASE_URL,
    trace: "on-first-retry",
  },
  projects: [
    {
      name: "chromium",
      use: {
        ...devices["Desktop Chrome"],
        channel: process.env.PW_HEADED ? undefined : "chromium-headless-shell",
      },
    },
  ],
  webServer: {
    command: "just serve-e2e",
    cwd: "..",
    // The health listener is up as soon as the database is migrated; the app
    // itself may still be seeding.
    url: "http://127.0.0.1:8082/healthz",
    reuseExistingServer: !process.env.CI,
    timeout: 300_000,
    stdout: "pipe",
    stderr: "pipe",
  },
});
