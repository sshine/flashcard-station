// The screens at phone and desktop sizes, saved for a human (or a model) to
// look at. A behavior test can pass while the page is visually broken; this
// is the cheap way to notice that the CSS or the browser build is stale.
//
// Files land in `.playwright-mcp/visual/`, which is gitignored.
import { test, expect } from "@playwright/test";
import path from "node:path";
import { sessionCookie } from "./session";

const OUT = path.resolve(__dirname, "../../.playwright-mcp/visual");

const sizes = [
  ["phone", { width: 390, height: 844 }],
  ["desktop", { width: 1440, height: 900 }],
] as const;

test("the screens at phone and desktop sizes", async ({ page, context }) => {
  await context.addCookies([sessionCookie()]);
  for (const [name, size] of sizes) {
    await page.setViewportSize(size);

    await page.goto("/app");
    await expect(page.locator(".home")).toBeVisible();
    await page.screenshot({ path: `${OUT}/home-${name}.png`, fullPage: true });

    await page.goto("/app#paste");
    await expect(page.locator(".paste select option").first()).toBeAttached();
    await page.screenshot({ path: `${OUT}/paste-${name}.png`, fullPage: true });

    await page.goto("/app#settings");
    await expect(page.locator(".project-row").first()).toBeVisible();
    await page.screenshot({ path: `${OUT}/settings-${name}.png`, fullPage: true });

    await page.goto("/app#stats");
    await expect(page.locator(".totals .total").first()).toBeVisible();
    await page.screenshot({ path: `${OUT}/stats-${name}.png`, fullPage: true });
  }
});
