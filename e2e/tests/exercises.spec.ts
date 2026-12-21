// The Exercises tab: hard words ordered by failure rate with their recent
// ratings as coloured squares, generated sets with an auxiliary word complex,
// and a shuffle-and-rebuild sentence. Everything runs against the mock
// gateway; a sentence is stored before the screen shows it.
import { mkdirSync } from "node:fs";
import path from "node:path";
import { test, expect, type BrowserContext } from "@playwright/test";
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

async function paste(context: BrowserContext, projectId: string, text: string) {
  const queued = await context.request.post(
    `${BASE}/api/projects/${projectId}/ingest`,
    { data: { text } },
  );
  expect(queued.status()).toBe(202);
  const job = (await queued.json()) as { id: string };
  for (let attempt = 0; attempt < 120; attempt += 1) {
    const polled = await context.request.get(`${BASE}/api/jobs/${job.id}`);
    const status = (await polled.json()) as { status: string };
    if (status.status === "done") return;
    if (status.status === "failed") {
      throw new Error(`the paste failed: ${JSON.stringify(status)}`);
    }
    await new Promise((resolve) => setTimeout(resolve, 500));
  }
  throw new Error("the paste did not finish");
}

async function review(
  context: BrowserContext,
  projectId: string,
  wordId: string,
  rating: string,
) {
  const response = await context.request.post(
    `${BASE}/api/projects/${projectId}/review`,
    { data: { word_id: wordId, rating } },
  );
  expect(response.ok()).toBeTruthy();
}

test("hard words order by failure, show rating squares, and build a set", async ({
  page,
  context,
}) => {
  test.setTimeout(150_000);
  await page.setViewportSize({ width: 390, height: 844 });
  const project = await newProject(context, "Practice");
  await paste(context, project.id, "我买牙膏和牙刷。");

  const dictionary = (await (
    await context.request.get(`${BASE}/api/projects/${project.id}/dictionary`)
  ).json()) as { words: { word_id: string; hanzi: string }[] };
  const toothpaste = dictionary.words.find((word) => word.hanzi === "牙膏")!;
  const toothbrush = dictionary.words.find((word) => word.hanzi === "牙刷")!;

  // Toothpaste fails four times: three Again, one Hard. Toothbrush is easy.
  await review(context, project.id, toothpaste.word_id, "again");
  await review(context, project.id, toothpaste.word_id, "again");
  await review(context, project.id, toothpaste.word_id, "again");
  await review(context, project.id, toothpaste.word_id, "hard");
  await review(context, project.id, toothbrush.word_id, "good");
  await review(context, project.id, toothbrush.word_id, "good");

  // The API orders by failure rate, newest rating first in the window.
  const wordsResponse = await context.request.get(
    `${BASE}/api/projects/${project.id}/exercise-words`,
  );
  expect(wordsResponse.ok()).toBeTruthy();
  const words = (await wordsResponse.json()) as {
    hanzi: string;
    failure_rate: number;
    recent_ratings: number[];
  }[];
  expect(words[0].hanzi).toBe("牙膏");
  expect(words[0].failure_rate).toBe(1);
  expect(words[0].recent_ratings).toEqual([2, 1, 1, 1]);
  expect(words[1].hanzi).toBe("牙刷");
  expect(words[1].failure_rate).toBe(0);
  expect(words[1].recent_ratings).toEqual([3, 3]);

  // The tab exists, the project page reaches the picker, and the squares are
  // drawn in the rating colours.
  await page.goto("/app#exercises");
  await expect(
    page.getByRole("button", { name: "Exercises", exact: true }),
  ).toBeVisible();
  await expect(page.locator(".picker .project").first()).toBeVisible();
  await page.locator(".picker .project", { hasText: "Practice" }).click();
  await page.getByRole("button", { name: "Generate more exercises" }).click();
  await expect(page.locator(".exercise-word-choice").first()).toBeVisible();

  const first = page.locator(".exercise-word-choice").first();
  await expect(first).toContainText("牙膏");
  await expect(first.locator(".rating-square.again")).toHaveCount(3);
  await expect(first.locator(".rating-square.hard")).toHaveCount(1);
  await page.screenshot({
    path: `${OUT}/exercises-picker-phone.png`,
    fullPage: true,
  });

  // Phone stays one word per line; the desktop picker uses more than one column.
  const picks = () =>
    page.locator(".exercise-word-choice").evaluateAll((nodes) =>
      nodes.slice(0, 2).map((node) => {
        const box = node.getBoundingClientRect();
        return { x: box.x, y: box.y };
      }),
    );
  const phoneBoxes = await picks();
  expect(phoneBoxes[1].y).toBeGreaterThan(phoneBoxes[0].y + 10);
  await page.setViewportSize({ width: 1440, height: 900 });
  const desktopBoxes = await picks();
  expect(desktopBoxes[1].x).toBeGreaterThan(desktopBoxes[0].x);
  expect(Math.abs(desktopBoxes[1].y - desktopBoxes[0].y)).toBeLessThan(20);
  await page.screenshot({
    path: `${OUT}/exercises-picker-desktop.png`,
    fullPage: true,
  });
  await page.setViewportSize({ width: 390, height: 844 });

  // The top checkboxes select every word with that rating among the recent
  // squares. Toothpaste has both Again and Hard; deselecting Again must keep
  // it while Hard is still selected.
  const failed = page.getByRole("checkbox", { name: "Failed" });
  const hard = page.getByRole("checkbox", { name: "Hard" });
  const okay = page.getByRole("checkbox", { name: "Okay" });
  const easy = page.getByRole("checkbox", { name: "Easy" });
  const toothpasteBox = page.locator(".exercise-word-choice").nth(0).locator("input");
  const toothbrushBox = page.locator(".exercise-word-choice").nth(1).locator("input");
  await expect(easy).toBeDisabled();
  await failed.check();
  await expect(toothpasteBox).toBeChecked();
  await expect(toothbrushBox).not.toBeChecked();
  await expect(
    page.getByRole("button", { name: /Generate exercises \(1 words?\)/ }),
  ).toBeEnabled();
  await hard.check();
  await failed.uncheck();
  await expect(toothpasteBox).toBeChecked();
  await expect(hard).toBeChecked();
  await hard.uncheck();
  await expect(toothpasteBox).not.toBeChecked();
  await expect(page.getByRole("button", { name: "Generate exercises" })).toBeDisabled();
  await okay.check();
  await expect(toothbrushBox).toBeChecked();
  await expect(toothpasteBox).not.toBeChecked();
  await failed.check();
  await expect(toothpasteBox).toBeChecked();
  await expect(toothbrushBox).toBeChecked();

  // A refused request shows the server's own explanation, not just its status.
  const setPattern = "**/api/projects/*/exercise-sets";
  await page.route(setPattern, async (route) => {
    if (route.request().method() !== "POST") {
      await route.continue();
      return;
    }
    await route.fulfill({
      status: 400,
      contentType: "application/json",
      body: JSON.stringify({ error: "the test refused this exercise set" }),
    });
  });
  await page.getByRole("button", { name: /Generate exercises/ }).click();
  await expect(page.locator(".error")).toContainText(
    "the server answered 400: the test refused this exercise set",
  );
  await page.unroute(setPattern);

  // Select both and generate; the screen follows the set until it is ready.
  for (const choice of await page.locator(".exercise-word-choice input").all()) {
    await choice.check();
  }
  await page.getByRole("button", { name: /Generate exercises/ }).click();
  await expect(page).toHaveURL(/#exercises\/set\//);
  await expect(page.locator(".exercise-card").first()).toBeVisible({
    timeout: 60_000,
  });

  const card = page.locator(".exercise-card").first();
  await expect(card).toContainText("牙膏");
  await expect(card.locator(".complex-list")).toContainText("牙刷");
  await expect(card.locator(".complex-word").first()).toBeVisible();
  // The breakdown splits the word into its characters, each with an entry,
  // a memory aid and any curated components.
  await expect(card.locator(".char-breakdown")).toContainText("How it is built");
  await expect(card.locator(".character-card")).toHaveCount(2);
  await expect(card.locator(".character-big").first()).toHaveText("牙");
  await expect(card.locator(".memory-aid").first()).not.toBeEmpty();
  await page.screenshot({
    path: `${OUT}/exercises-set-phone.png`,
    fullPage: true,
  });

  // The sentence is shown, Shuffle hides it, and the tiles rebuild it.
  await expect(card.locator(".sentence-text")).toBeVisible();
  await card.getByRole("button", { name: "Shuffle" }).click();
  await expect(card.locator(".sentence-text")).toHaveCount(0);
  for (const part of ["我", "今天", "买了", "牙膏", "。"]) {
    await card
      .locator(".sentence-tray button")
      .filter({ hasText: new RegExp(`^${part}$`) })
      .click();
  }
  await expect(card.locator(".message.correct")).toHaveText("Correct!");

  // The end-of-set summary links here, and the desktop layout stays tidy.
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.screenshot({
    path: `${OUT}/exercises-set-desktop.png`,
    fullPage: true,
  });
  const overflow = await page.evaluate(
    () => document.documentElement.scrollWidth - window.innerWidth,
  );
  expect(overflow).toBeLessThanOrEqual(0);
});
