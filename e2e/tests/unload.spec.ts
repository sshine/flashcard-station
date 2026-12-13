// Unloading a load: a paste that went into the wrong project leaves that
// project's queue, dictionary and word count, stays readable as history, and
// comes back with its words when restored. Nothing is deleted either way.
import { test, expect, type Page } from "@playwright/test";
import { BASE, sessionCookie } from "./session";

const TEXT = "我开始学习中文，并且每天练习阅读。";

test.beforeEach(async ({ context }) => {
  await context.addCookies([sessionCookie()]);
  const response = await context.request.get(`${BASE}/api/projects`);
  const projects: { id: string; name: string }[] = await response.json();
  for (const project of projects) {
    if (project.name !== "Main") {
      await context.request.delete(`${BASE}/api/projects/${project.id}`);
    }
  }
});

async function paste(page: Page) {
  await page.goto("/app#paste");
  await expect(page.locator(".project-choice").first()).toBeVisible();
  await page.locator(".project-choice", { hasText: "Main" }).click();
  await page.fill(".paste textarea", TEXT);
  await page.getByRole("button", { name: "Feed it" }).click();
  await expect(page.getByRole("button", { name: "Done" })).toBeVisible({
    timeout: 30_000,
  });
}

test("a load can be unloaded and restored", async ({ page }) => {
  await paste(page);

  // Open the load from the paste screen's widget.
  await expect(page.locator(".loads .load-row").first()).toBeEnabled();
  await page.locator(".loads .load-row").first().click();
  await expect(page).toHaveURL(/#load\//);
  await expect(page.locator(".words tbody tr").first()).toBeVisible();
  await expect(page.locator(".badge.unloaded")).toHaveCount(0);

  // Unload it: the page marks the load, keeps its words readable, and offers
  // the restore.
  await page.getByRole("button", { name: "Unload" }).click();
  await expect(page.locator(".badge.unloaded")).toBeVisible({ timeout: 10_000 });
  await expect(page.getByRole("button", { name: "Restore" })).toBeVisible();
  expect(await page.locator(".words tbody tr").count()).toBeGreaterThan(0);

  // The project's dictionary and picker count no longer hold its words.
  await page.getByRole("button", { name: "Project dictionary" }).click();
  await expect(page).toHaveURL(/#dictionary\//);
  await expect(page.locator(".words tbody tr")).toHaveCount(0);

  await page.goto("/app#paste");
  await expect(
    page.locator(".project-choice", { hasText: "Main" }).locator(".project-count"),
  ).toHaveText("0 words");

  // The loads list marks it unloaded and restores it from its own row.
  await page.goto("/app#loads");
  const row = page.locator(".loads li").first();
  await expect(row.locator(".badge.unloaded")).toHaveText("unloaded");
  await row.getByRole("button", { name: "Restore" }).click();
  await expect(row.locator(".badge.unloaded")).toHaveCount(0, {
    timeout: 10_000,
  });

  // Restored: the dictionary and the picker's count hold the words again.
  await page.locator(".loads .load-row").first().click();
  await expect(page).toHaveURL(/#load\//);
  await expect(page.locator(".badge.unloaded")).toHaveCount(0);
  await page.getByRole("button", { name: "Project dictionary" }).click();
  await expect(page.locator(".words tbody tr").first()).toBeVisible();

  await page.goto("/app#paste");
  await expect(
    page.locator(".project-choice", { hasText: "Main" }).locator(".project-count"),
  ).not.toHaveText("0 words");
});
