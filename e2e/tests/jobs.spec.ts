// Ingest jobs, against the mock gateway: nothing here calls an LLM, and the
// suite repeats. A job outlives the screen that started it, the screen
// rejoins the running job, and a running job can be cancelled.
import { test, expect } from "@playwright/test";
import { BASE, sessionCookie } from "./session";

const TEXT = "我开始学习中文，并且每天练习阅读。";

test.beforeEach(async ({ context }) => {
  await context.addCookies([sessionCookie()]);
  // Each test starts from the seeded baseline.
  const response = await context.request.get(`${BASE}/api/projects`);
  const projects: { id: string; name: string }[] = await response.json();
  for (const project of projects) {
    if (project.name !== "Main") {
      await context.request.delete(`${BASE}/api/projects/${project.id}`);
    }
  }
});

async function startPaste(page: import("@playwright/test").Page) {
  await page.goto("/app#paste");
  await expect(page.locator(".paste select option").first()).toBeAttached();
  await page.fill(".paste textarea", TEXT);
  await page.getByRole("button", { name: "Feed it" }).click();
  await expect(page.locator(".progress")).toBeVisible();
}

test("a paste keeps running when the screen is left, and the screen rejoins it", async ({
  page,
}) => {
  await startPaste(page);

  // Leave the screen entirely and give the job time to get ahead.
  await page.goto("/app#settings");
  await expect(page.locator(".settings")).toBeVisible();
  await page.waitForTimeout(2500);

  // Come back: the running job is rejoined from the remembered id (or the
  // mock was fast and it is already done — either way, not lost).
  await page.goto("/app#paste");
  await expect(
    page.locator(".progress").or(page.getByRole("button", { name: "Done" })),
  ).toBeVisible();

  // And it finishes on its own, with the screen open or not.
  await expect(page.getByRole("button", { name: "Done" })).toBeVisible({
    timeout: 30_000,
  });
  await expect(page.locator(".log .report")).toContainText("Indexed 1 sentences");
});

test("a running paste can be cancelled", async ({ page }) => {
  await startPaste(page);
  await page.getByRole("button", { name: "Cancel" }).click();
  await expect(page.locator(".error")).toContainText("Cancelled", {
    timeout: 15_000,
  });
  await expect(page.getByRole("button", { name: "Feed it" })).toBeEnabled();
});
