// Helper cards on the project dictionary page: a hard word expands to the
// footholds the learner already has, with the keyboard as well as the mouse,
// and a word with no foothold says so. Helpers are never cards.
import { mkdirSync } from "node:fs";
import path from "node:path";
import { test, expect, type BrowserContext, type Page } from "@playwright/test";
import { BASE, sessionCookie } from "./session";

const OUT = path.resolve(__dirname, "../../.playwright-mcp/visual");
mkdirSync(OUT, { recursive: true });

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

async function newProject(context: BrowserContext, name: string) {
  const created = await context.request.post(`${BASE}/api/projects`, {
    data: { name },
  });
  expect(created.status()).toBe(201);
  return (await created.json()) as { id: string; name: string };
}

/** A paste through the mock gateway, waited to its terminal state. */
async function paste(page: Page, projectId: string, text: string) {
  await page.goto("/app#paste");
  await expect(page.locator(".paste select option").first()).toBeAttached();
  await page.selectOption(".paste select", projectId);
  await page.fill(".paste textarea", text);
  await page.getByRole("button", { name: "Feed it" }).click();
  await expect(page.getByRole("button", { name: "Done" })).toBeVisible({
    timeout: 30_000,
  });
}

test("a dictionary word expands to its helper cards, by mouse and keyboard", async ({
  page,
  context,
}) => {
  await page.setViewportSize({ width: 390, height: 844 });
  const project = await newProject(context, "Helpers");
  await paste(page, project.id, "我买牙膏和牙刷。");

  // The API names the target and its footholds with a kind and a reason.
  const dictionary = (await (
    await context.request.get(`${BASE}/api/projects/${project.id}/dictionary`)
  ).json()) as { words: { word_id: string; hanzi: string }[] };
  const target = dictionary.words.find((word) => word.hanzi === "牙膏")!;
  const response = await context.request.get(
    `${BASE}/api/projects/${project.id}/words/${target.word_id}/helpers`,
  );
  expect(response.ok()).toBeTruthy();
  const helpers = (await response.json()) as {
    target: { hanzi: string };
    helpers: { hanzi: string; kind: string; reason: string }[];
  };
  expect(helpers.target.hanzi).toBe("牙膏");
  expect(helpers.helpers.length).toBeGreaterThan(0);
  expect(helpers.helpers.length).toBeLessThanOrEqual(2);
  expect(helpers.helpers[0].kind).toBe("shared-character");
  expect(helpers.helpers[0].reason).toBeTruthy();
  expect(helpers.helpers.map((helper) => helper.hanzi)).toContain("牙刷");

  // The project dictionary, at phone width.
  await page.goto(`/app#dictionary/${project.id}`);
  await expect(page.locator(".words tbody tr").first()).toBeVisible();

  // The word is the control: focus it and press Enter, no mouse.
  const toggle = page.getByRole("button", { name: "Helpers for 牙膏" });
  await expect(toggle).toHaveAttribute("aria-expanded", "false");
  await toggle.focus();
  await page.keyboard.press("Enter");
  await expect(toggle).toHaveAttribute("aria-expanded", "true");

  const panel = page.locator(".helpers");
  await expect(panel).toBeVisible();
  await expect(panel).toContainText("Helper, not a card");
  await expect(panel).toContainText("牙刷");
  await expect(panel.locator(".helper-kind").first()).toHaveText(
    "shared character",
  );
  await expect(panel.locator(".helper")).toHaveCount(2);

  // The page itself does not scroll sideways at 390 px; the table owns any
  // horizontal overflow it needs.
  const overflow = await page.evaluate(
    () => document.documentElement.scrollWidth - window.innerWidth,
  );
  expect(overflow).toBeLessThanOrEqual(0);

  await page.screenshot({
    path: `${OUT}/helpers-phone.png`,
    fullPage: true,
  });

  // Opening and closing is a toggle, not an append.
  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-expanded", "false");
  await expect(page.locator(".helpers")).toHaveCount(0);
  await toggle.click();
  await expect(page.locator(".helpers")).toBeVisible();

  await page.setViewportSize({ width: 1440, height: 900 });
  await page.screenshot({
    path: `${OUT}/helpers-desktop.png`,
    fullPage: true,
  });

  // Reading helpers does not make cards: the target is still new and untrained.
  const queue = (await (
    await context.request.get(`${BASE}/api/projects/${project.id}/queue`)
  ).json()) as { stats: { cards: number } };
  expect(queue.stats.cards).toBe(0);
});

test("a word with no foothold stands alone", async ({ page, context }) => {
  const project = await newProject(context, "Alone");
  await paste(page, project.id, "龙");

  await page.goto(`/app#dictionary/${project.id}`);
  const toggle = page.getByRole("button", { name: "Helpers for 龙" });
  await toggle.click();

  const panel = page.locator(".helpers");
  await expect(panel).toBeVisible();
  await expect(panel).toContainText("No helper for this word yet");
  await expect(panel.locator(".helper")).toHaveCount(0);

  const dictionary = (await (
    await context.request.get(`${BASE}/api/projects/${project.id}/dictionary`)
  ).json()) as { words: { word_id: string; hanzi: string }[] };
  const target = dictionary.words.find((word) => word.hanzi === "龙")!;
  const helpers = (await (
    await context.request.get(
      `${BASE}/api/projects/${project.id}/words/${target.word_id}/helpers`,
    )
  ).json()) as { helpers: unknown[] };
  expect(helpers.helpers).toEqual([]);
});
