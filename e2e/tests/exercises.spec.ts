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

function makeSet(
  projectId: string,
  overrides: Partial<{
    id: string;
    status: string;
    phase: string;
    phase_done: number;
    note: string | null;
    error: string | null;
    created_at: string;
    started_at: string | null;
    complex_at: string | null;
    breakdown_at: string | null;
    sentences_at: string | null;
    updated_at: string;
    finished_at: string | null;
    word_count: number;
  }> = {},
) {
  const now = new Date().toISOString();
  return {
    id: "00000000-0000-0000-0000-000000000001",
    project_id: projectId,
    status: "queued",
    phase: "queued",
    phase_done: 0,
    note: null,
    error: null,
    created_at: now,
    started_at: null,
    complex_at: null,
    breakdown_at: null,
    sentences_at: null,
    updated_at: now,
    finished_at: null,
    word_count: 20,
    ...overrides,
  };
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
  // The whole card is the label: clicking its meta line toggles the word.
  await first.locator(".exercise-word-meta").click();
  await expect(first.locator("input")).toBeChecked();
  await first.locator(".exercise-word-meta").click();
  await expect(first.locator("input")).not.toBeChecked();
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

  // The top checkboxes classify each word by its most recent assessment.
  // Toothpaste's latest is Hard despite earlier Again squares, so Failed is
  // empty; Hard selects toothpaste and Okay selects toothbrush.
  const failed = page.getByRole("checkbox", { name: "Failed" });
  const hard = page.getByRole("checkbox", { name: "Hard" });
  const okay = page.getByRole("checkbox", { name: "Okay" });
  const easy = page.getByRole("checkbox", { name: "Easy" });
  const toothpasteBox = page.locator(".exercise-word-choice").nth(0).locator("input");
  const toothbrushBox = page.locator(".exercise-word-choice").nth(1).locator("input");
  await expect(easy).toBeDisabled();
  await expect(failed).toBeDisabled();
  await hard.check();
  await expect(toothpasteBox).toBeChecked();
  await expect(toothbrushBox).not.toBeChecked();
  await expect(
    page.getByRole("button", { name: /Generate exercises \(1 words?\)/ }),
  ).toBeEnabled();
  await hard.uncheck();
  await expect(toothpasteBox).not.toBeChecked();
  await expect(page.getByRole("button", { name: "Generate exercises" })).toBeDisabled();
  await okay.check();
  await expect(toothbrushBox).toBeChecked();
  await expect(toothpasteBox).not.toBeChecked();
  await hard.check();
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
  await expect(page.locator(".log .active .spinner")).toBeVisible();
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

  // The sentence is shown, Shuffle hides it, and the tiles rebuild it at
  // three granularities. Punctuation is always fixed, never in a tile.
  const tray = () => card.locator(".sentence-tray");
  const trayButton = (text: string) =>
    tray()
      .locator("button.sentence-tile")
      .filter({ hasText: new RegExp(`^${text}$`) });
  const trayTexts = () =>
    tray()
      .locator("button.sentence-tile")
      .evaluateAll((nodes) =>
        nodes.map((node) => (node.textContent ?? "").trim()),
      );
  const expectTiles = async (expected: string[]) => {
    await expect(tray().locator("button.sentence-tile")).toHaveCount(
      expected.length,
    );
    await expect
      .poll(async () => (await trayTexts()).sort())
      .toEqual([...expected].sort());
  };
  const expectPunctuationFixed = async () => {
    for (const text of await trayTexts()) {
      expect(text).not.toMatch(/[。，！？；：、,.!?;:]/);
    }
    await expect(tray().locator(".sentence-fixed")).toHaveCount(0);
    await expect(card.locator(".sentence-built .sentence-fixed")).toHaveText(
      "。",
    );
  };
  const tooltipFor = (text: string) =>
    trayButton(text)
      .locator("xpath=..")
      .locator(".sentence-tile-tooltip");
  const expectTooltipAbove = async (text: string, pinyin: string) => {
    const button = trayButton(text);
    await button.hover();
    const tooltip = tooltipFor(text);
    await expect(tooltip).toBeVisible();
    await expect(tooltip).toHaveText(pinyin);
    const tip = await tooltip.boundingBox();
    const tile = await button.boundingBox();
    expect(tip).not.toBeNull();
    expect(tile).not.toBeNull();
    if (tip && tile) {
      expect(tip.y + tip.height).toBeLessThanOrEqual(tile.y + 1);
      const width = page.viewportSize()!.width;
      expect(tip.x).toBeGreaterThanOrEqual(0);
      expect(tip.x + tip.width).toBeLessThanOrEqual(width + 0.5);
    }
  };
  const chooseGranularity = async (label: string) => {
    const button = card
      .getByRole("group", { name: "Tile granularity" })
      .getByRole("button", { name: label, exact: true });
    await button.click();
    await expect(button).toHaveAttribute("aria-pressed", "true");
  };

  await expect(card.locator(".sentence-text")).toBeVisible();
  const granularity = card.getByRole("group", { name: "Tile granularity" });
  await expect(granularity.getByRole("button")).toHaveCount(3);
  await expect(
    granularity.getByRole("button", { name: "Phrases", exact: true }),
  ).toHaveAttribute("aria-pressed", "true");

  await card.getByRole("button", { name: "Shuffle" }).click();
  await expect(card.locator(".sentence-text")).toHaveCount(0);
  await expectTiles(["我", "今天买了", "牙膏"]);
  await expectPunctuationFixed();
  await expectTooltipAbove("今天买了", "jīntiān mǎi le");
  await page.mouse.move(0, 0);
  for (const part of ["我", "今天买了", "牙膏"]) {
    await trayButton(part).click();
  }
  await expect(card.locator(".message.correct")).toHaveText("Correct!");
  // Tooltips live inside the placed tiles, so read the buttons and fixed
  // punctuation rather than the container's text content.
  await expect
    .poll(async () =>
      card.locator(".sentence-built").evaluate((node) =>
        Array.from(
          node.querySelectorAll("button.sentence-tile, .sentence-fixed"),
        )
          .map((child) => (child.textContent ?? "").trim())
          .join(""),
      ),
    )
    .toBe("我今天买了牙膏。");

  // Switch granularity on the same sentence: medium compounds.
  await chooseGranularity("Compounds");
  await expect(card.locator(".message")).toHaveText("");
  await expectTiles(["我", "今天", "买了", "牙膏"]);
  await expectPunctuationFixed();
  await expectTooltipAbove("买了", "mǎi le");
  await page.mouse.move(0, 0);
  for (const part of ["我", "今天", "买了", "牙膏"]) {
    await trayButton(part).click();
  }
  await expect(card.locator(".message.correct")).toHaveText("Correct!");

  // Finest granularity: one word per tile, with pinyin tooltip on hover and
  // keyboard focus, wrong feedback, shuffle again and undo.
  await chooseGranularity("Words");
  await expectTiles(["我", "今天", "买", "了", "牙膏"]);
  await expectPunctuationFixed();
  for (const part of ["牙膏", "我", "今天", "买", "了"]) {
    await trayButton(part).click();
  }
  await expect(card.locator(".message.wrong")).toContainText("Not quite");
  await card.getByRole("button", { name: "Shuffle again" }).click();
  await expect(card.locator(".message")).toHaveText("");
  await expectTiles(["我", "今天", "买", "了", "牙膏"]);

  await trayButton("我").click();
  await expect(card.locator(".sentence-slot.empty")).toHaveCount(4);
  await card.getByRole("button", { name: "Undo" }).click();
  await expect(card.locator(".sentence-slot.empty")).toHaveCount(5);

  const today = trayButton("今天");
  await today.focus();
  await expect(tooltipFor("今天")).toBeVisible();
  await expect(tooltipFor("今天")).toHaveText("jīntiān");
  await expectTooltipAbove("今天", "jīntiān");
  await page.screenshot({
    path: `${OUT}/exercises-sentence-phone.png`,
    fullPage: true,
  });
  const phoneOverflow = await page.evaluate(
    () => document.documentElement.scrollWidth - window.innerWidth,
  );
  expect(phoneOverflow).toBeLessThanOrEqual(0);
  await page.mouse.move(0, 0);
  for (const part of ["我", "今天", "买", "了", "牙膏"]) {
    await trayButton(part).click();
  }
  await expect(card.locator(".message.correct")).toHaveText("Correct!");

  // Desktop: tooltip stays above a tile and the layout has no overflow.
  await page.setViewportSize({ width: 1440, height: 900 });
  await chooseGranularity("Compounds");
  await expectTiles(["我", "今天", "买了", "牙膏"]);
  await expectPunctuationFixed();
  await expectTooltipAbove("买了", "mǎi le");
  await page.screenshot({
    path: `${OUT}/exercises-sentence-desktop.png`,
    fullPage: true,
  });
  const desktopTooltipOverflow = await page.evaluate(
    () => document.documentElement.scrollWidth - window.innerWidth,
  );
  expect(desktopTooltipOverflow).toBeLessThanOrEqual(0);
  await page.mouse.move(0, 0);
  for (const part of ["我", "今天", "买了", "牙膏"]) {
    await trayButton(part).click();
  }
  await expect(card.locator(".message.correct")).toHaveText("Correct!");
  await page.screenshot({
    path: `${OUT}/exercises-set-desktop.png`,
    fullPage: true,
  });
  const overflow = await page.evaluate(
    () => document.documentElement.scrollWidth - window.innerWidth,
  );
  expect(overflow).toBeLessThanOrEqual(0);
});

test("rebuild sentence: placed tooltips, take-down undo, restore order and drag-and-drop", async ({
  page,
  context,
}) => {
  test.setTimeout(150_000);
  await page.setViewportSize({ width: 390, height: 844 });
  const project = await newProject(context, "Rebuild");
  await paste(context, project.id, "我买牙膏和牙刷。");
  const dictionary = (await (
    await context.request.get(`${BASE}/api/projects/${project.id}/dictionary`)
  ).json()) as { words: { word_id: string; hanzi: string }[] };
  const toothpaste = dictionary.words.find((word) => word.hanzi === "牙膏")!;
  await review(context, project.id, toothpaste.word_id, "again");

  await page.goto("/app#exercises");
  await page.locator(".picker .project", { hasText: "Rebuild" }).click();
  await page.getByRole("button", { name: "Generate more exercises" }).click();
  const choice = page
    .locator(".exercise-word-choice")
    .filter({ has: page.locator(".exercise-hanzi", { hasText: /^牙膏$/ }) });
  await choice.locator("input").check();
  await page.getByRole("button", { name: /Generate exercises/ }).click();
  await expect(page.locator(".exercise-card").first()).toBeVisible({
    timeout: 60_000,
  });

  const card = page.locator(".exercise-card").first();
  const built = () => card.locator(".sentence-built");
  const tray = () => card.locator(".sentence-tray");
  const trayButton = (text: string) =>
    tray()
      .locator("button.sentence-tile")
      .filter({ hasText: new RegExp(`^${text}$`) });
  const builtButton = (text: string) =>
    built()
      .locator("button.sentence-tile")
      .filter({ hasText: new RegExp(`^${text}$`) });
  const slot = (index: number) =>
    built().locator(`.sentence-slot-wrap[data-slot="${index}"]`);
  const tooltipOf = (button: ReturnType<typeof trayButton>) =>
    button.locator("xpath=..").locator(".sentence-tile-tooltip");
  const expectTooltipAbove = async (button: ReturnType<typeof trayButton>) => {
    const tip = tooltipOf(button);
    await expect(tip).toBeVisible();
    const tipBox = await tip.boundingBox();
    const tileBox = await button.boundingBox();
    expect(tipBox).not.toBeNull();
    expect(tileBox).not.toBeNull();
    if (tipBox && tileBox) {
      expect(tipBox.y + tipBox.height).toBeLessThanOrEqual(tileBox.y + 1);
      const width = page.viewportSize()!.width;
      expect(tipBox.x).toBeGreaterThanOrEqual(0);
      expect(tipBox.x + tipBox.width).toBeLessThanOrEqual(width + 0.5);
    }
  };
  const chooseGranularity = async (label: string) => {
    const button = card
      .getByRole("group", { name: "Tile granularity" })
      .getByRole("button", { name: label, exact: true });
    await button.click();
    await expect(button).toHaveAttribute("aria-pressed", "true");
  };

  await chooseGranularity("Words");
  await card.getByRole("button", { name: "Shuffle" }).click();
  await expect(tray().locator("button.sentence-tile")).toHaveCount(5);

  // Placed words keep the pinyin tooltip on hover and on keyboard focus,
  // with unique ids shared with aria-describedby.
  await trayButton("我").click();
  await trayButton("今天").click();
  const placedMe = builtButton("我");
  const placedToday = builtButton("今天");
  await placedMe.hover();
  const meTooltip = tooltipOf(placedMe);
  await expect(meTooltip).toHaveText("wǒ");
  await expect(placedMe).toHaveAttribute("aria-describedby", await meTooltip.getAttribute("id") ?? "");
  await expectTooltipAbove(placedMe);
  await placedToday.focus();
  const todayTooltip = tooltipOf(placedToday);
  await expect(todayTooltip).toHaveText("jīntiān");
  await expectTooltipAbove(placedToday);
  const tooltipIds = await card
    .locator('[role="tooltip"]')
    .evaluateAll((nodes) => nodes.map((node) => node.id));
  expect(tooltipIds.length).toBeGreaterThan(0);
  expect(new Set(tooltipIds).size).toBe(tooltipIds.length);
  await page.screenshot({
    path: `${OUT}/exercises-rebuild-placed-tooltip-phone.png`,
    fullPage: true,
  });
  await page.mouse.move(0, 0);
  await page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());

  // Complete it correctly, then take a middle word down: it returns to the
  // tray, leaves its slot empty and clears the solved message. Undo puts it
  // back in the same middle slot and restores the solved state.
  for (const part of ["买", "了", "牙膏"]) {
    await trayButton(part).click();
  }
  await expect(card.locator(".message.correct")).toHaveText("Correct!");
  await builtButton("今天").click();
  await expect(card.locator(".message.correct")).toHaveCount(0);
  await expect(card.locator(".message")).toHaveText("");
  await expect(trayButton("今天")).toBeVisible();
  await expect(slot(0)).toContainText("我");
  await expect(slot(1).locator(".sentence-slot.empty")).toBeVisible();
  await expect(slot(2)).toContainText("买");
  await expect(slot(3)).toContainText("了");
  await expect(slot(4)).toContainText("牙膏");
  await expect(built().locator(".sentence-fixed")).toHaveText("。");
  await card.getByRole("button", { name: "Undo" }).click();
  await expect(slot(1)).toContainText("今天");
  await expect(slot(2)).toContainText("买");
  await expect(slot(4)).toContainText("牙膏");
  await expect(card.locator(".message.correct")).toHaveText("Correct!");
  await expect(tray().locator("button.sentence-tile")).toHaveCount(0);

  // Shuffle again starts fresh with Undo disabled. The restore-order button
  // arranges the movable words canonically, keeps punctuation fixed, says it
  // is a reveal rather than a solve, and can itself be undone.
  await card.getByRole("button", { name: "Shuffle again" }).click();
  await expect(card.getByRole("button", { name: "Undo" })).toBeDisabled();
  await expect(tray().locator("button.sentence-tile")).toHaveCount(5);
  await trayButton("牙膏").click();
  await expect(slot(0)).toContainText("牙膏");
  const restore = card.getByRole("button", { name: "Put words in order" });
  await expect(restore).toHaveAttribute("title", /reveals the answer/i);
  await restore.click();
  await expect(built().locator("button.sentence-tile")).toHaveCount(5);
  for (const [index, part] of ["我", "今天", "买", "了", "牙膏"].entries()) {
    await expect(slot(index)).toContainText(part);
  }
  await expect(built().locator(".sentence-fixed")).toHaveText("。");
  await expect(tray().locator("button.sentence-tile")).toHaveCount(0);
  await expect(card.locator(".message.correct")).toHaveCount(0);
  await expect(card.locator(".message.reveal")).toContainText(
    "does not count as solved",
  );
  await card.getByRole("button", { name: "Undo" }).click();
  await expect(slot(0)).toContainText("牙膏");
  await expect(slot(1).locator(".sentence-slot.empty")).toBeVisible();
  await expect(card.locator(".message.reveal")).toHaveCount(0);
  await expect(card.locator(".message")).toHaveText("");
  await expect(card.getByRole("button", { name: "Undo" })).toBeEnabled();

  // Switching granularity resets the history as well.
  await chooseGranularity("Compounds");
  await expect(card.getByRole("button", { name: "Undo" })).toBeDisabled();
  await expect(tray().locator("button.sentence-tile")).toHaveCount(4);
  await chooseGranularity("Words");
  await expect(card.getByRole("button", { name: "Undo" })).toBeDisabled();
  await card.getByRole("button", { name: "Shuffle again" }).click();
  await expect(card.getByRole("button", { name: "Undo" })).toBeDisabled();

  // Drag a tray word into a chosen middle slot (not the next empty one),
  // then drag a placed word to swap with another placed word.
  await trayButton("我").click();
  await trayButton("牙膏").click();
  await expect(slot(2).locator(".sentence-slot.empty")).toBeVisible();
  await trayButton("今天").dragTo(slot(3));
  await expect(slot(3)).toContainText("今天");
  await expect(slot(2).locator(".sentence-slot.empty")).toBeVisible();
  await expect(trayButton("今天")).toHaveCount(0);
  await builtButton("牙膏").dragTo(slot(0));
  await expect(slot(0)).toContainText("牙膏");
  await expect(slot(1)).toContainText("我");
  await expect(slot(3)).toContainText("今天");
  await card.getByRole("button", { name: "Undo" }).click();
  await expect(slot(0)).toContainText("我");
  await expect(slot(1)).toContainText("牙膏");
  await expect(slot(3)).toContainText("今天");

  // Drag a placed word back to the tray, then undo that removal.
  await builtButton("今天").dragTo(tray());
  await expect(slot(3).locator(".sentence-slot.empty")).toBeVisible();
  await expect(trayButton("今天")).toHaveCount(1);
  await card.getByRole("button", { name: "Undo" }).click();
  await expect(slot(3)).toContainText("今天");
  await expect(trayButton("今天")).toHaveCount(0);

  // Drop affordances: a synthetic dragover highlights the target slot
  // without needing to drop. Then clear the drag state.
  const dragIndicator = async (screenshot?: string) => {
    const source = trayButton("买");
    await source.evaluate((node) => {
      const target = document.querySelector(
        ".exercise-card .sentence-built .sentence-slot-wrap[data-slot='2']",
      ) as HTMLElement | null;
      if (!target) throw new Error("missing drop target");
      const data = new DataTransfer();
      node.dispatchEvent(
        new DragEvent("dragstart", { bubbles: true, cancelable: true, dataTransfer: data }),
      );
      target.dispatchEvent(
        new DragEvent("dragover", { bubbles: true, cancelable: true, dataTransfer: data }),
      );
    });
    await expect(slot(2)).toHaveClass(/drop-target/);
    if (screenshot) {
      await page.screenshot({ path: `${OUT}/${screenshot}`, fullPage: true });
    }
    await source.evaluate((node) => {
      node.dispatchEvent(new DragEvent("dragend", { bubbles: true, cancelable: true }));
    });
    await expect(slot(2)).not.toHaveClass(/drop-target/);
  };
  await dragIndicator("exercises-rebuild-drop-target-phone.png");
  const phoneOverflow = await page.evaluate(
    () => document.documentElement.scrollWidth - window.innerWidth,
  );
  expect(phoneOverflow).toBeLessThanOrEqual(0);

  // Desktop: placed-word tooltip stays above the tile and inside the
  // viewport, the drop indicator is visible, and nothing overflows.
  await page.setViewportSize({ width: 1440, height: 900 });
  await builtButton("牙膏").hover();
  await expectTooltipAbove(builtButton("牙膏"));
  await page.screenshot({
    path: `${OUT}/exercises-rebuild-placed-tooltip-desktop.png`,
    fullPage: true,
  });
  await page.mouse.move(0, 0);
  await dragIndicator("exercises-rebuild-drop-target-desktop.png");
  const desktopOverflow = await page.evaluate(
    () => document.documentElement.scrollWidth - window.innerWidth,
  );
  expect(desktopOverflow).toBeLessThanOrEqual(0);
  await page.screenshot({
    path: `${OUT}/exercises-rebuild-desktop.png`,
    fullPage: true,
  });
});

test("exercise generation shows the shared timeline, live progress and final cards", async ({
  page,
  context,
}) => {
  test.setTimeout(120_000);
  await page.setViewportSize({ width: 390, height: 844 });
  const project = await newProject(context, "Timeline");
  await paste(context, project.id, "我买牙膏和牙刷。");

  const dictionary = (await (
    await context.request.get(`${BASE}/api/projects/${project.id}/dictionary`)
  ).json()) as { words: { word_id: string; hanzi: string }[] };
  const toothpaste = dictionary.words.find((word) => word.hanzi === "牙膏")!;
  const toothbrush = dictionary.words.find((word) => word.hanzi === "牙刷")!;
  await review(context, project.id, toothpaste.word_id, "again");
  await review(context, project.id, toothbrush.word_id, "good");

  const base = Date.now();
  const running = (phaseDone: number) =>
    makeSet(project.id, {
      status: "running",
      phase: "sentences",
      phase_done: phaseDone,
      word_count: 20,
      created_at: new Date(base - 25_000).toISOString(),
      started_at: new Date(base - 20_000).toISOString(),
      complex_at: new Date(base - 12_000).toISOString(),
      breakdown_at: new Date(base - 4_000).toISOString(),
      updated_at: new Date(base).toISOString(),
    });

  let stage: "running" | "done" = "running";
  let phaseDone = 7;
  let firstGet = true;
  let releaseGet!: () => void;
  const getGate = new Promise<void>((resolve) => {
    releaseGet = resolve;
  });

  await page.route("**/api/exercise-sets/*", async (route) => {
    if (route.request().method() !== "GET") {
      await route.continue();
      return;
    }
    const id = route.request().url().split("/").pop()!;
    if (firstGet) {
      firstGet = false;
      await getGate;
    }
    if (stage === "running") {
      await route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({ ...running(phaseDone), id, exercises: [] }),
      });
      return;
    }
    const done = makeSet(project.id, {
      id,
      status: "done",
      phase: "done",
      phase_done: 20,
      word_count: 20,
      note: "Exercises for 20 words: 20 new word complexes, 20 sentences, 20 character breakdowns, 40 auxiliary words.",
      created_at: new Date(base - 25_000).toISOString(),
      started_at: new Date(base - 20_000).toISOString(),
      complex_at: new Date(base - 12_000).toISOString(),
      breakdown_at: new Date(base - 4_000).toISOString(),
      sentences_at: new Date(base - 1_000).toISOString(),
      updated_at: new Date(base).toISOString(),
      finished_at: new Date(base).toISOString(),
    });
    await route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({
        ...done,
        exercises: [
          {
            word_id: toothpaste.word_id,
            hanzi: "牙膏",
            pinyin: "yágāo",
            gloss: "toothpaste",
            char_class: "noun",
            hsk_level: 1,
            complex: [],
            characters: [],
            sentence: null,
          },
        ],
      }),
    });
  });

  await page.goto("/app#exercises");
  await expect(page.locator(".picker .project").first()).toBeVisible();
  await page.locator(".picker .project", { hasText: "Timeline" }).click();
  await page.getByRole("button", { name: "Generate more exercises" }).click();
  await expect(page.locator(".exercise-word-choice").first()).toBeVisible();
  for (const box of await page.locator(".exercise-word-choice input").all()) {
    await box.check();
  }
  await expect(
    page.getByRole("button", { name: /Generate exercises \(2 words\)/ }),
  ).toBeEnabled();
  await page.getByRole("button", { name: /Generate exercises/ }).click();
  await expect(page).toHaveURL(/#exercises\/set\//);

  // The POST response seeds the page before the first GET answers.
  const active = page.locator(".log .active");
  await expect(active).toBeVisible();
  await expect(active.locator(".spinner")).toBeVisible();
  await expect(active).toContainText("Waiting in queue — 0 of 2 words…");
  releaseGet();

  await expect(active).toContainText("Writing sentences — 7 of 20 words…");
  await expect(active.locator(".spinner")).toBeVisible();
  const completed = page.locator(".log li.phase");
  await expect(completed).toHaveCount(2);
  await expect(completed.nth(0)).toContainText("Finding word complexes");
  await expect(completed.nth(1)).toContainText("Breaking down characters");
  for (let index = 0; index < 2; index += 1) {
    await expect(completed.nth(index).locator(".took")).not.toBeEmpty();
  }
  const timer = active.locator(".took");
  const firstTick = await timer.textContent();
  await expect(timer).not.toHaveText(firstTick ?? "", { timeout: 5_000 });
  await page.screenshot({
    path: `${OUT}/exercises-generation-running-phone.png`,
    fullPage: true,
  });
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.screenshot({
    path: `${OUT}/exercises-generation-running-desktop.png`,
    fullPage: true,
  });
  const runningOverflow = await page.evaluate(
    () => document.documentElement.scrollWidth - window.innerWidth,
  );
  expect(runningOverflow).toBeLessThanOrEqual(0);
  await page.setViewportSize({ width: 390, height: 844 });

  // A reload rejoins the same set by id and picks up the newer snapshot.
  phaseDone = 12;
  await page.reload();
  await expect(page.locator(".log .active")).toContainText(
    "Writing sentences — 12 of 20 words…",
  );
  await expect(page.locator(".log .active .spinner")).toBeVisible();
  await expect(page.locator(".log li.phase")).toHaveCount(2);

  // When the set finishes, the timeline keeps its steps, adds the total, and
  // the existing exercise cards appear.
  stage = "done";
  await expect(page.locator(".log .active")).toHaveCount(0, { timeout: 5_000 });
  await expect(page.locator(".log li.phase")).toHaveCount(3);
  for (let index = 0; index < 3; index += 1) {
    await expect(page.locator(".log li.phase").nth(index).locator(".took")).not.toBeEmpty();
  }
  await expect(page.locator(".report")).toContainText("Finished in");
  await expect(page.getByText("Exercises for 20 words:")).toBeVisible();
  const card = page.locator(".exercise-card").first();
  await expect(card).toBeVisible();
  await expect(card).toContainText("牙膏");
  await page.screenshot({
    path: `${OUT}/exercises-generation-done-phone.png`,
    fullPage: true,
  });
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.screenshot({
    path: `${OUT}/exercises-generation-done-desktop.png`,
    fullPage: true,
  });
  const doneOverflow = await page.evaluate(
    () => document.documentElement.scrollWidth - window.innerWidth,
  );
  expect(doneOverflow).toBeLessThanOrEqual(0);
});

test("the project exercise list refreshes a running set's phase and count", async ({
  page,
  context,
}) => {
  const project = await newProject(context, "Status");
  const base = Date.now();
  let current = makeSet(project.id, {
    status: "running",
    phase: "complex",
    phase_done: 3,
    word_count: 20,
    created_at: new Date(base - 10_000).toISOString(),
    started_at: new Date(base - 5_000).toISOString(),
  });
  await page.route(`**/api/projects/${project.id}/exercise-sets`, async (route) => {
    if (route.request().method() !== "GET") {
      await route.continue();
      return;
    }
    await route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify([current]),
    });
  });
  await page.goto(`/app#exercises/${project.id}`);
  const status = page.locator(".exercise-set-status");
  await expect(status).toContainText("Finding word complexes — 3 of 20 words…");

  current = { ...current, phase: "sentences", phase_done: 7 };
  await expect(status).toContainText("Writing sentences — 7 of 20 words…", {
    timeout: 5_000,
  });

  current = {
    ...current,
    status: "done",
    phase: "done",
    phase_done: 20,
    note: "Exercises are ready.",
  };
  await expect(status).toContainText("Ready", { timeout: 5_000 });
});
