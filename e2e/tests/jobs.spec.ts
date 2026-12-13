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
  await expect(page.locator(".project-choice").first()).toBeVisible();
  await page.locator(".project-choice", { hasText: "Main" }).click();
  await page.fill(".paste textarea", TEXT);
  await page.getByRole("button", { name: "Feed it" }).click();
  await expect(page.locator(".log .active")).toBeVisible();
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
    page.locator(".log .active").or(page.getByRole("button", { name: "Done" })),
  ).toBeVisible();

  // And it finishes on its own, with the screen open or not.
  await expect(page.getByRole("button", { name: "Done" })).toBeVisible({
    timeout: 30_000,
  });
  await expect(page.locator(".loads")).toContainText("Indexed");
});

test("a running paste can be cancelled", async ({ page }) => {
  await startPaste(page);
  await page.getByRole("button", { name: "Cancel" }).click();
  await expect(page.locator(".error")).toContainText("Cancelled", {
    timeout: 15_000,
  });
  await expect(page.getByRole("button", { name: "Feed it" })).toBeEnabled();
});

test("a paste lands in the project the picker names, and its words are trainable", async ({
  context,
  page,
}) => {
  const created = await context.request.post(`${BASE}/api/projects`, {
    data: { name: "Second" },
  });
  expect(created.status()).toBe(201);
  const project = (await created.json()) as { id: string };

  await page.goto("/app#paste");
  await expect(page.locator(".project-choice").first()).toBeVisible();
  await page.locator(".project-choice", { hasText: "Second" }).click();
  await page.fill(".paste textarea", TEXT);
  await page.getByRole("button", { name: "Feed it" }).click();
  await expect(page.getByRole("button", { name: "Done" })).toBeVisible({
    timeout: 30_000,
  });

  // The job row names the chosen project…
  const jobs = (await (
    await context.request.get(`${BASE}/api/projects/${project.id}/jobs`)
  ).json()) as { project_id: string; status: string }[];
  expect(jobs.length).toBeGreaterThan(0);
  expect(jobs[0].project_id).toBe(project.id);
  expect(jobs[0].status).toBe("done");

  // …and the words are in that project's queue, not the frontend's.
  const queue = (await (
    await context.request.get(`${BASE}/api/projects/${project.id}/queue`)
  ).json()) as {
    new: unknown[];
    due: unknown[];
    stats: { words: number };
  };
  expect(queue.stats.words).toBeGreaterThan(0);
  expect(queue.new.length + queue.due.length).toBeGreaterThan(0);
});

test("the project is never preselected, and a finished load moves to the history", async ({
  context,
  page,
}) => {
  await context.request.post(`${BASE}/api/projects`, {
    data: { name: "Second" },
  });

  await page.goto("/app#paste");
  await expect(page.locator(".project-choice").first()).toBeVisible();
  await page.locator(".project-choice", { hasText: "Second" }).click();
  await page.fill(".paste textarea", TEXT);
  await page.getByRole("button", { name: "Feed it" }).click();
  await expect(page.getByRole("button", { name: "Done" })).toBeVisible({
    timeout: 30_000,
  });

  // Leave and come back: the finished load is not the active state any more.
  await page.goto("/app#settings");
  await expect(page.locator(".settings")).toBeVisible();
  await page.goto("/app#paste");
  await expect(page.getByRole("button", { name: "Pick a project" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Pick a project" })).toBeDisabled();
  await expect(page.getByRole("button", { name: "Done" })).toHaveCount(0);

  // Nothing is preselected: the last choice was a convenience, not a default,
  // and the load is in the history.
  await expect(page.locator('.project-choice[aria-pressed="true"]')).toHaveCount(0);
  await expect(page.locator(".loads")).toContainText("Indexed");
});

test("dialogue analysis is opt-in, and the agent page shows its hints separately", async ({
  context,
  page,
}) => {
  async function feed(name: string, conversation: boolean) {
    const created = await context.request.post(`${BASE}/api/projects`, {
      data: { name },
    });
    expect(created.status()).toBe(201);
    const project = (await created.json()) as { id: string };

    // Leave and return so the paste screen remounts and fetches the project
    // that was just created; a same-hash goto would keep the stale list.
    await page.goto("/app#settings");
    await expect(page.locator(".settings")).toBeVisible();
    await page.goto("/app#paste");
    await expect(page.locator(".project-choice").first()).toBeAttached();
    await page.locator(".project-choice").filter({ hasText: name }).first().click();
    await page.fill(".paste textarea", TEXT);
    const checkbox = page.locator(".paste .dialogue input[type=checkbox]");
    await expect(checkbox).not.toBeChecked();
    if (conversation) {
      await checkbox.check();
    }
    await page.getByRole("button", { name: "Feed it" }).click();
    await expect(page.getByRole("button", { name: "Done" })).toBeVisible({
      timeout: 30_000,
    });

    // The opt-in is reset for the next paste, whichever way this one went.
    await page.goto("/app#paste");
    await expect(page.locator(".paste .dialogue input[type=checkbox]")).not.toBeChecked();

    const jobs = (await (
      await context.request.get(`${BASE}/api/projects/${project.id}/jobs`)
    ).json()) as { dialogue: boolean; status: string }[];
    expect(jobs[0].status).toBe("done");
    return { project, job: jobs[0] };
  }

  // Without the checkbox: an ordinary paste, no dialogue flag, and no
  // suspected-difficult section on the project's agent page.
  const plain = await feed("Plain", false);
  expect(plain.job.dialogue).toBe(false);
  const plainPage = await context.request.get(`${BASE}/agents/Plain`);
  expect(await plainPage.text()).not.toContain("Suspected difficult");

  // With it: the job says dialogue, and the mock gateway's hint lands on the
  // agent page under its own heading.
  const dialogue = await feed("Dialogue", true);
  expect(dialogue.job.dialogue).toBe(true);
  const dialoguePage = await context.request.get(`${BASE}/agents/Dialogue`);
  expect(dialoguePage.status()).toBe(200);
  const html = await dialoguePage.text();
  expect(html).toContain("Suspected difficult");
  expect(html).toContain("repeated");
});
