// The live exercise generator: a real paste, real reviews, the real gateway
// and the real deployment. The project is throwaway — created for the test
// and deleted afterwards — so the operator's own projects are never touched.
// `just live-e2e` is the only door in; no ordinary test run starts it.
import { test, expect, type BrowserContext } from "@playwright/test";
import { BASE, createProject, deleteProject, sessionCookie } from "./session";

async function paste(context: BrowserContext, projectId: string, text: string) {
  const queued = await context.request.post(
    `${BASE}/api/projects/${projectId}/ingest`,
    { data: { text } },
  );
  expect(queued.status()).toBe(202);
  const job = (await queued.json()) as { id: string };
  for (let attempt = 0; attempt < 240; attempt += 1) {
    const polled = await context.request.get(`${BASE}/api/jobs/${job.id}`);
    const status = (await polled.json()) as { status: string; error?: string | null };
    if (status.status === "done") return;
    if (status.status === "failed") {
      throw new Error(`the paste failed: ${JSON.stringify(status)}`);
    }
    await new Promise((resolve) => setTimeout(resolve, 500));
  }
  throw new Error("the paste did not finish");
}

async function dictionaryWords(context: BrowserContext, projectId: string) {
  const response = await context.request.get(
    `${BASE}/api/projects/${projectId}/dictionary`,
  );
  expect(response.ok()).toBeTruthy();
  const body = (await response.json()) as {
    words: { word_id: string; hanzi: string }[];
  };
  return body.words;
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

test("the real generator builds an exercise page for hard words", async ({
  context,
  page,
}) => {
  test.setTimeout(300_000);
  await context.addCookies([sessionCookie()]);
  const project = await createProject(context);
  try {
    await paste(context, project.id, "我买牙膏和牙刷。");
    const words = await dictionaryWords(context, project.id);
    const shown = words.map((word) => word.hanzi).join(" ");
    const toothpaste = words.find((word) => word.hanzi === "牙膏");
    const toothbrush = words.find((word) => word.hanzi === "牙刷");
    expect(toothpaste, `the real slice should hold 牙膏: ${shown}`).toBeTruthy();
    expect(toothbrush, `the real slice should hold 牙刷: ${shown}`).toBeTruthy();

    await review(context, project.id, toothpaste!.word_id, "again");
    await review(context, project.id, toothpaste!.word_id, "hard");
    await review(context, project.id, toothbrush!.word_id, "good");

    await page.goto("/app#exercises");
    await expect(page.locator(".picker .project").first()).toBeVisible();
    await page
      .locator(".picker .project", { hasText: project.name })
      .click();
    await page.getByRole("button", { name: "Generate more exercises" }).click();
    await expect(page.locator(".exercise-word-choice").first()).toBeVisible();

    // The mass selectors are additive: 牙膏 is both Failed and Hard, so
    // deselecting Failed while Hard remains selected keeps it checked.
    const failed = page.getByRole("checkbox", { name: "Failed" });
    const hard = page.getByRole("checkbox", { name: "Hard" });
    const okay = page.getByRole("checkbox", { name: "Okay" });
    const toothpasteRow = page
      .locator(".exercise-word-choice")
      .filter({ hasText: "牙膏" });
    const toothbrushRow = page
      .locator(".exercise-word-choice")
      .filter({ hasText: "牙刷" });
    await failed.check();
    await expect(toothpasteRow.locator("input")).toBeChecked();
    await expect(toothbrushRow.locator("input")).not.toBeChecked();
    await hard.check();
    await failed.uncheck();
    await expect(toothpasteRow.locator("input")).toBeChecked();
    await expect(hard).toBeChecked();
    await okay.check();
    await expect(toothbrushRow.locator("input")).toBeChecked();

    await page.getByRole("button", { name: /Generate exercises/ }).click();
    await expect(page).toHaveURL(/#exercises\/set\//);
    await expect(page.locator(".exercise-card").first()).toBeVisible({
      timeout: 240_000,
    });
    const card = page.locator(".exercise-card").filter({ hasText: "牙膏" }).first();
    await expect(card).toBeVisible();
    await expect(card.locator(".complex-list")).toBeVisible();
    await expect(card.locator(".char-breakdown")).toContainText("How it is built");
    await expect(card.locator(".sentence-text")).toBeVisible();
  } finally {
    await deleteProject(context, project.id);
  }
});

test("a set may hold more than twenty words", async ({ context }) => {
  test.setTimeout(240_000);
  await context.addCookies([sessionCookie()]);
  const project = await createProject(context);
  try {
    // Single-character words separated by punctuation keep the segmentation
    // unambiguous, so the set has enough words to cross the old cap.
    const pieces = [
      "我", "你", "他", "她", "它", "的", "了", "在", "是", "有",
      "和", "人", "不", "这", "中", "大", "来", "上", "国", "个",
      "到", "说", "们", "为", "子", "小", "多", "天", "心", "手",
      "日", "月", "水", "火", "山", "石", "田", "口", "目", "耳",
    ];
    await paste(context, project.id, `${pieces.join("，")}。`);
    const words = await dictionaryWords(context, project.id);
    expect(
      words.length,
      `the real slice should yield more than twenty words: ${words
        .map((word) => word.hanzi)
        .join(" ")}`,
    ).toBeGreaterThan(20);
    const ids = words.slice(0, 21).map((word) => word.word_id);
    for (const id of ids) {
      await review(context, project.id, id, "again");
    }

    const response = await context.request.post(
      `${BASE}/api/projects/${project.id}/exercise-sets`,
      { data: { word_ids: ids } },
    );
    expect(response.status(), await response.text()).toBe(201);
    const set = (await response.json()) as { word_count: number };
    expect(set.word_count).toBe(21);
  } finally {
    await deleteProject(context, project.id);
  }
});
