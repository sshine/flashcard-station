// The live job queue: a real paste through the real gateway, on the real
// deployment. The project is throwaway — created for the test and deleted
// after it — so the operator's own projects are never touched.
import { test, expect } from "@playwright/test";
import { createHmac, randomBytes } from "node:crypto";

const BASE = process.env.LIVE_BASE_URL ?? "https://chinese.shine.town";
const TEXT =
  "我正在尝试各种方法，将对话以及我想要阅读但目前难度过高的文本转化为学习卡片。";

function sessionCookie() {
  const key = Buffer.from(process.env.LIVE_SESSION_KEY_B64 ?? "", "base64");
  if (key.length !== 32) {
    throw new Error("LIVE_SESSION_KEY_B64 must decode to the 32-byte session key");
  }
  const expiry = Math.floor(Date.now() / 1000) + 60 * 60;
  const id = randomBytes(16).toString("base64url");
  // The live probe is its own account, not the operator's: the cookie names
  // a subject the deployment has not seen, and the first request provisions
  // an empty workspace for it. The project it creates is deleted afterwards.
  const subject = process.env.LIVE_SUBJECT ?? "live-probe";
  const body = `${expiry}:${id}:${subject}`;
  const signature = createHmac("sha256", key).update(body).digest("hex");
  return {
    name: "station_session",
    value: `${body}.${signature}`,
    url: BASE,
    httpOnly: true,
    sameSite: "Lax" as const,
  };
}

async function createProject(context: import("@playwright/test").BrowserContext) {
  const name = `Live probe ${Date.now()}`;
  const response = await context.request.post(`${BASE}/api/projects`, {
    data: { name },
  });
  expect(response.status()).toBe(201);
  return (await response.json()) as { id: string; name: string };
}

test("a paste job survives leaving the screen and finishes", async ({ context, page }) => {
  await context.addCookies([sessionCookie()]);
  const project = await createProject(context);
  try {
    await page.goto("/app#paste");
    await expect(page.locator(".paste select option").first()).toBeAttached();
    await page.selectOption(".paste select", project.id);
    await page.fill(".paste textarea", TEXT);

    const started = Date.now();
    await page.getByRole("button", { name: "Feed it" }).click();
    await expect(page.locator(".log .active")).toBeVisible();

    // Leave: the job must not need this page.
    await page.goto("/app#settings");
    await expect(page.locator(".settings")).toBeVisible();
    await page.waitForTimeout(3000);

    // Return: the screen rejoins a running job, or — if it finished while the
    // screen was away — resets and lists the load in the history.
    await page.goto("/app#paste");
    // A running job and the history list can both be on screen; either is a
    // valid place to rejoin, so do not let Playwright's strict mode require
    // exactly one of them.
    await expect(
      page.locator(".log .active").or(page.locator(".loads")).first(),
    ).toBeVisible({ timeout: 15_000 });
    if (await page.locator(".log .active").first().isVisible()) {
      await expect(page.getByRole("button", { name: "Done" })).toBeVisible({
        timeout: 120_000,
      });
    }
    await expect(page.locator(".loads")).toContainText("Indexed");
    expect(Date.now() - started).toBeLessThan(120_000);

    // The background job did the load: the row names this project, and its
    // words are in this project's queue — no frontend step required.
    const jobs = (await (
      await context.request.get(`${BASE}/api/projects/${project.id}/jobs`)
    ).json()) as { project_id: string; status: string }[];
    expect(jobs[0].project_id).toBe(project.id);
    expect(jobs[0].status).toBe("done");
    const queue = (await (
      await context.request.get(`${BASE}/api/projects/${project.id}/queue`)
    ).json()) as {
      new: unknown[];
      due: unknown[];
      stats: { words: number };
    };
    expect(queue.stats.words).toBeGreaterThan(0);
    expect(queue.new.length + queue.due.length).toBeGreaterThan(0);
  } finally {
    await context.request.delete(`${BASE}/api/projects/${project.id}`);
  }
});

test("a live paste can be cancelled", async ({ context, page }) => {
  await context.addCookies([sessionCookie()]);
  const project = await createProject(context);
  try {
    await page.goto("/app#paste");
    await expect(page.locator(".paste select option").first()).toBeAttached();
    await page.selectOption(".paste select", project.id);
    await page.fill(".paste textarea", TEXT);
    await page.getByRole("button", { name: "Feed it" }).click();
    await expect(page.locator(".log .active")).toBeVisible();

    await page.getByRole("button", { name: "Cancel" }).click();
    await expect(page.locator(".error")).toContainText("Cancelled", {
      timeout: 30_000,
    });
    await expect(page.getByRole("button", { name: "Feed it" })).toBeEnabled();
  } finally {
    await context.request.delete(`${BASE}/api/projects/${project.id}`);
  }
});
