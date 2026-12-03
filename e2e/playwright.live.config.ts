// The live suite: the real deployment, the real gateway, a real paste job.
// No webServer — the target is running. Run with `just live-e2e` and
// LIVE_SESSION_KEY_B64 (the 32-byte session key, base64, from the cluster).
import { defineConfig, devices } from "@playwright/test";

const BASE_URL = process.env.LIVE_BASE_URL ?? "https://chinese.shine.town";

export default defineConfig({
  testDir: "./live",
  outputDir: "./test-results-live",
  workers: 1,
  retries: 0,
  reporter: [["list"]],
  use: {
    baseURL: BASE_URL,
    trace: "on-first-retry",
  },
  projects: [
    {
      name: "chromium",
      use: {
        ...devices["Desktop Chrome"],
        channel: "chromium-headless-shell",
      },
    },
  ],
});
