// The training, timeline, loads and statistics features, against the mock
// gateway: repeatable, no LLM.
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

async function paste(page: Page, text = TEXT, project = "Main") {
  await page.goto("/app#paste");
  await expect(page.locator(".project-choice").first()).toBeVisible();
  await page.locator(".project-choice", { hasText: project }).click();
  await page.fill(".paste textarea", text);
  await page.getByRole("button", { name: "Feed it" }).click();
  await expect(page.getByRole("button", { name: "Done" })).toBeVisible({
    timeout: 30_000,
  });
}

test("the paste timeline keeps each step's time and finishes with a total", async ({
  page,
}) => {
  await paste(page);
  const steps = page.locator(".log li");
  await expect(steps).toHaveCount(3);
  await expect(steps.nth(0)).toContainText("Separating words");
  await expect(steps.nth(1)).toContainText("Indexing");
  await expect(steps.nth(2)).toContainText("Looking up");
  for (let index = 0; index < 3; index += 1) {
    await expect(steps.nth(index).locator(".took")).not.toBeEmpty();
  }
  await expect(page.locator(".report")).toContainText("Finished in");
});

test("a traditional paste indexes, enriches and trains", async ({
  page,
  context,
}) => {
  // The same sentence the fixtures use, in a project of its own: the training
  // test below assumes Main's queue is exactly one paste deep.
  const created = await context.request.post(`${BASE}/api/projects`, {
    data: { name: "Traditional" },
  });
  const project = (await created.json()) as { id: string };
  const traditional = "這個學生說，他學習中國的語言和詞彙。";
  await paste(page, traditional, "Traditional");

  await expect(page.locator(".loads .load-row").first()).toBeEnabled();
  await page.locator(".loads .load-row").first().click();
  await expect(page).toHaveURL(/#load\//);

  const rows = page.locator(".words tbody tr");
  await expect(rows.first()).toBeVisible();
  // Every word the mock dictionary saw comes back with its entry; a row's
  // pinyin is the mock's "mó", so the phase really ran on these words.
  await expect(page.locator(".words tbody tr", { hasText: "mó" }).first()).toBeVisible();
  await expect(page.locator(".words tbody tr", { hasText: "這" }).first()).toBeVisible();

  // And the words are trainable in the project the paste went to.
  await page.getByRole("button", { name: "Project dictionary" }).click();
  await page.getByRole("button", { name: "Train" }).click();
  await expect(page.locator(".card3d")).toBeVisible();
});

test("the settings choose a set size, and the queue honours it", async ({
  page,
  context,
}) => {
  await page.goto("/app#settings");
  const select = page.locator(".settings select");
  await expect(select).toBeVisible();
  await select.selectOption("5");

  await paste(page);
  const projects = (await (
    await context.request.get(`${BASE}/api/projects`)
  ).json()) as { id: string; name: string }[];
  const main = projects.find((project) => project.name === "Main")!;
  const queue = (await (
    await context.request.get(`${BASE}/api/projects/${main.id}/queue?size=5`)
  ).json()) as { due: unknown[]; new: unknown[] };
  expect(queue.due.length + queue.new.length).toBeLessThanOrEqual(5);
});

test("the conversion setting travels with the paste", async ({ page }) => {
  await page.goto("/app#settings");
  await page.getByRole("radio", { name: "Prefer Simplified" }).check();

  const ingest = page.waitForRequest(
    (request) =>
      request.url().endsWith("/ingest") && request.method() === "POST",
  );
  await paste(page);
  const body = JSON.parse((await ingest).postData() ?? "{}");
  expect(body.conversion).toBe("simplified");
});

test("a training set draws its histogram, and Keep going starts another", async ({
  page,
}) => {
  await paste(page);
  await page.goto("/app#projects");
  await page.getByRole("button", { name: /Main/ }).click();
  await expect(page.locator(".card3d")).toBeVisible();

  for (let index = 0; index < 60; index += 1) {
    if (await page.locator(".summary").isVisible()) break;
    await page.getByRole("button", { name: "Good" }).click();
    await page.waitForTimeout(150);
  }
  await expect(page.locator(".summary")).toBeVisible({ timeout: 10_000 });
  await expect(page.locator(".histogram-row")).toHaveCount(4);
  await expect(page.locator(".histogram-row", { hasText: "Good" })).toContainText(
    /[1-9]/,
  );

  await page.getByRole("button", { name: "Keep going!" }).click();
  // A set with nothing left ends at once and says so.
  await expect(page.locator(".summary")).toContainText("No incoming words", {
    timeout: 10_000,
  });
});

test("Keep going! shows no card from the finished set while the next one loads", async ({
  page,
  context,
}) => {
  const created = await context.request.post(`${BASE}/api/projects`, {
    data: { name: "Keep going" },
  });
  const project = (await created.json()) as { id: string };
  await paste(page, "好女。", project.name);
  await page.goto(`/app#training/${project.id}`);
  await expect(page.locator(".card3d")).toBeVisible();

  for (let index = 0; index < 20; index += 1) {
    if (await page.locator(".summary").isVisible()) break;
    await page.getByRole("button", { name: "Good" }).click();
    await page.waitForTimeout(100);
  }
  await expect(page.locator(".summary")).toBeVisible({ timeout: 10_000 });

  let release!: () => void;
  const held = new Promise<void>((resolve) => {
    release = resolve;
  });
  let intercepted!: () => void;
  const arrived = new Promise<void>((resolve) => {
    intercepted = resolve;
  });
  await page.route(`**/api/projects/${project.id}/queue*`, async (route) => {
    intercepted();
    await held;
    await route.continue();
  });

  await page.getByRole("button", { name: "Keep going!" }).click();
  await arrived;
  // The old set's words are gone: a loading note stands in until the next
  // queue answers.
  await expect(page.locator(".loading")).toBeVisible();
  await expect(page.locator(".card3d")).toHaveCount(0);

  release();
  await expect(page.locator(".summary")).toContainText("No incoming words", {
    timeout: 10_000,
  });
});

test("the agent page builds the conversation around words rated Again", async ({
  page,
  context,
}) => {
  await paste(page);
  await page.goto("/app#projects");
  await page.getByRole("button", { name: /Main/ }).click();
  await expect(page.locator(".card3d")).toBeVisible();

  // One real self-assessment, waited for so the page reads it afterwards.
  const reviewed = page.waitForResponse(
    (response) =>
      response.url().includes("/api/projects/") &&
      response.url().endsWith("/review") &&
      response.request().method() === "POST",
  );
  await page.getByRole("button", { name: "Again", exact: true }).click();
  expect((await reviewed).status()).toBe(200);

  const agentPage = await context.request.get(`${BASE}/agents/Main`);
  expect(agentPage.status()).toBe(200);
  const html = await agentPage.text();
  expect(html).toContain("Words to emphasise in this conversation");
  expect(html).toContain("Build two or three new sentences");
  expect(html).toContain("Again 1 in the last 30 days");
  // Still the material it was before; the section is additive.
  expect(html).toContain("This project's vocabulary");

  // A project with no reviews renders without the section.
  await context.request.post(`${BASE}/api/projects`, { data: { name: "Calm" } });
  const calm = await context.request.get(`${BASE}/agents/Calm`);
  expect(calm.status()).toBe(200);
  expect(await calm.text()).not.toContain("Words to emphasise");
});

test("an empty project says there are no incoming words, with a paste button", async ({
  page,
  context,
}) => {
  const created = await context.request.post(`${BASE}/api/projects`, {
    data: { name: "Empty" },
  });
  const project = (await created.json()) as { id: string };
  await page.goto(`/app#training/${project.id}`);
  await expect(page.locator(".summary")).toContainText("No incoming words");
  await page.getByRole("button", { name: "Paste something new" }).click();
  await expect(page.locator(".paste")).toBeVisible();
});

test("the loads widget opens a load's dictionary page", async ({ page }) => {
  await paste(page);
  await expect(page.locator(".loads .load-row").first()).toBeEnabled();
  await page.locator(".loads .load-row").first().click();
  await expect(page).toHaveURL(/#load\//);

  const rows = page.locator(".words tbody tr");
  await expect(rows.first()).toBeVisible();
  const count = await rows.count();
  expect(count).toBeGreaterThan(0);

  await page.getByRole("button", { name: "Project dictionary" }).click();
  await expect(page).toHaveURL(/#dictionary\//);
  await expect(page.locator(".words tbody tr").first()).toBeVisible();

  await page.getByRole("button", { name: "All loads" }).click();
  await expect(page).toHaveURL(/#loads\//);
  await expect(page.locator(".loads .load-row").first()).toBeVisible();
});

test("the statistics page draws its totals, projects and calendar", async ({
  page,
}) => {
  await page.goto("/app#stats");
  await expect(page.locator(".totals .total")).toHaveCount(5);
  await expect(page.locator(".words tbody tr", { hasText: "Main" })).toBeVisible();
  await expect(page.locator(".calendar .cell")).toHaveCount(14);
});

test("the statistics page reports the holdout, and says when it has no data", async ({
  page,
  context,
}) => {
  // A subject of its own: the shared fixture account may have accumulated
  // words from the tests above, and this test is about the empty state.
  await context.addCookies([sessionCookie("holdout-e2e")]);
  // A fresh account has nowhere near 50 untrained words, so the endpoint
  // answers a pool-less report instead of drawing a thin one. The six fixed
  // intervals are still present, and the guard says why they are empty.
  const response = await context.request.get(`${BASE}/api/holdout`);
  expect(response.ok()).toBeTruthy();
  const report = (await response.json()) as {
    pool_size: number;
    intervals: { day: number }[];
    enough: boolean;
    note: string;
  };
  expect(report.pool_size).toBe(0);
  expect(report.intervals.map((interval) => interval.day)).toEqual([
    1, 3, 7, 14, 30, 60,
  ]);
  expect(report.enough).toBe(false);
  expect(report.note).toContain("not enough data");

  const probes = await context.request.get(`${BASE}/api/holdout/probes`);
  expect(probes.ok()).toBeTruthy();
  expect(await probes.json()).toEqual([]);

  await page.goto("/app#stats");
  await expect(
    page.getByRole("heading", { name: "Holdout evaluation" }),
  ).toBeVisible();
  const rows = page.locator(".holdout tbody tr");
  await expect(rows).toHaveCount(6);
  await expect(rows.first()).toContainText("day 1");
  await expect(page.locator(".holdout-section")).toContainText(
    "not enough data",
  );
});
