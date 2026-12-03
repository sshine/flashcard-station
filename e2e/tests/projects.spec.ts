// The project list, the paste picker, and the screens as URLs.
//
// The session is minted here, not logged in: the OIDC round trip belongs to
// Zitadel's own suite, and these tests are about what the app does once a
// session exists. `just serve-e2e` writes the fixture key the cookie is
// signed with.
import { test, expect, type Page } from "@playwright/test";
import { BASE, sessionCookie } from "./session";

test.beforeEach(async ({ context }) => {
  await context.addCookies([sessionCookie()]);
  // One database serves the whole run, so each test starts from the seeded
  // baseline: the project it creates is the only one it leaves behind.
  const response = await context.request.get(`${BASE}/api/projects`);
  const projects: { id: string; name: string }[] = await response.json();
  for (const project of projects) {
    if (project.name !== "Main") {
      await context.request.delete(`${BASE}/api/projects/${project.id}`);
    }
  }
});

async function home(page: Page) {
  await page.goto("/app");
  await expect(page.locator(".home")).toBeVisible();
}

async function settings(page: Page) {
  await home(page);
  await page.getByRole("button", { name: "Settings" }).click();
  await expect(page.locator(".settings")).toBeVisible();
}

test("settings lists the seeded project", async ({ page }) => {
  await settings(page);
  await expect(page.locator(".project-row")).toHaveCount(1);
  await expect(page.locator(".project-row").first()).toContainText("Main");
});

test("creating a project shows it at once", async ({ page }) => {
  await settings(page);
  await page.getByPlaceholder("new project name").fill("E2E project");
  await page.getByRole("button", { name: "add" }).click();
  await expect(page.locator(".project-row")).toHaveCount(2);
  await expect(page.locator(".project-row").last()).toContainText("E2E project");
});

test("the paste screen offers the projects", async ({ page }) => {
  await home(page);
  await page.getByRole("button", { name: "Paste text" }).click();
  await expect(page.locator(".paste select option")).toHaveCount(1);
  await expect(page.locator(".paste select option").first()).toContainText("Main");
});

test("every screen has a URL that follows it", async ({ page }) => {
  await home(page);
  await page.getByRole("button", { name: "Paste text" }).click();
  await expect(page).toHaveURL(/#paste$/);
  await page.getByRole("button", { name: "back" }).click();
  await page.getByRole("button", { name: "Settings" }).click();
  await expect(page).toHaveURL(/#settings$/);
});

test("a URL opens the screen it names", async ({ page }) => {
  await page.goto("/app#settings");
  await expect(page.locator(".settings")).toBeVisible();
  await expect(page.locator(".project-row")).toHaveCount(1);
});
