// The project boundary the paste screen is shaped around: an explicit choice,
// and a paste that lands in no other project. The transcript's incident was a
// paste in the wrong project and words turning up in another group; this pins
// both halves at the API the screens read.
import { test, expect, type BrowserContext } from "@playwright/test";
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

async function createProject(context: BrowserContext, name: string) {
  const created = await context.request.post(`${BASE}/api/projects`, {
    data: { name },
  });
  expect(created.status()).toBe(201);
  return (await created.json()) as { id: string; name: string };
}

test("a paste into one project never appears in another", async ({
  context,
  page,
}) => {
  const a = await createProject(context, "Project A");
  const b = await createProject(context, "Project B");

  await page.goto("/app#paste");
  await expect(page.locator(".project-choice")).toHaveCount(3);

  // Nothing is chosen until a card is pressed; choosing A does not press B.
  await expect(page.getByRole("button", { name: "Pick a project" })).toBeDisabled();
  await page.locator(".project-choice", { hasText: "Project A" }).click();
  await expect(
    page.locator(".project-choice", { hasText: "Project A" }),
  ).toHaveAttribute("aria-pressed", "true");
  await expect(
    page.locator(".project-choice", { hasText: "Project B" }),
  ).toHaveAttribute("aria-pressed", "false");

  await page.fill(".paste textarea", TEXT);
  await page.getByRole("button", { name: "Feed it" }).click();
  await expect(page.getByRole("button", { name: "Done" })).toBeVisible({
    timeout: 30_000,
  });

  // A holds the paste; B is empty in every view the screens read.
  const aQueue = (await (
    await context.request.get(`${BASE}/api/projects/${a.id}/queue`)
  ).json()) as { new: unknown[]; due: unknown[]; stats: { words: number } };
  expect(aQueue.stats.words).toBeGreaterThan(0);

  const bQueue = (await (
    await context.request.get(`${BASE}/api/projects/${b.id}/queue`)
  ).json()) as { new: unknown[]; due: unknown[]; stats: { words: number } };
  expect(bQueue.stats.words).toBe(0);
  expect(bQueue.new.length).toBe(0);
  expect(bQueue.due.length).toBe(0);

  const bDictionary = (await (
    await context.request.get(`${BASE}/api/projects/${b.id}/dictionary`)
  ).json()) as { words: unknown[] };
  expect(bDictionary.words.length).toBe(0);

  // The picker's counts say the same: A has words, B has none.
  await page.goto("/app#paste");
  await expect(
    page.locator(".project-choice", { hasText: "Project A" }).locator(".project-count"),
  ).not.toHaveText("0 words");
  await expect(
    page.locator(".project-choice", { hasText: "Project B" }).locator(".project-count"),
  ).toHaveText("0 words");
});
