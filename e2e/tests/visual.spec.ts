// The screens at phone and desktop sizes, saved for a human (or a model) to
// look at. A behavior test can pass while the page is visually broken; this
// is the cheap way to notice that the CSS or the browser build is stale.
//
// Files land in `.playwright-mcp/visual/`, which is gitignored.
import { test, expect } from "@playwright/test";
import path from "node:path";
import { BASE, sessionCookie } from "./session";

const OUT = path.resolve(__dirname, "../../.playwright-mcp/visual");

const TEXT = "我开始学习中文，并且每天练习阅读。";

const sizes = [
  ["phone", { width: 390, height: 844 }],
  ["desktop", { width: 1440, height: 900 }],
] as const;

test("the screens at phone and desktop sizes", async ({ page, context }) => {
  for (const [name, size] of sizes) {
    await page.setViewportSize(size);

    // The one entry, both ways round: the login state is in the markup.
    await context.clearCookies();
    await page.goto("/");
    await expect(page.getByRole("link", { name: "Log in" })).toBeVisible();
    await page.screenshot({
      path: `${OUT}/landing-signed-out-${name}.png`,
      fullPage: true,
    });

    await context.addCookies([sessionCookie()]);
    await page.goto("/");
    await expect(page.getByRole("link", { name: "Log out" })).toBeVisible();
    await page.screenshot({
      path: `${OUT}/landing-signed-in-${name}.png`,
      fullPage: true,
    });

    // A bare /app opens the flashcards, and the URL says so.
    await page.goto("/app");
    await expect(page.locator(".picker")).toBeVisible();
    await expect(page).toHaveURL(/#projects$/);
    await page.screenshot({
      path: `${OUT}/flashcards-${name}.png`,
      fullPage: true,
    });
    await page.getByRole("button", { name: "Switch to dark mode" }).click();
    await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
    await page.screenshot({
      path: `${OUT}/flashcards-dark-${name}.png`,
      fullPage: true,
    });
    await page.getByRole("button", { name: "Switch to light mode" }).click();

    // Pasting is the second-most common activity, one tab away.
    await page.goto("/app#paste");
    await expect(page.locator(".project-choice").first()).toBeVisible();
    await expect(page).toHaveURL(/#paste$/);
    await page.screenshot({ path: `${OUT}/paste-${name}.png`, fullPage: true });

    // The pressed state of the picker, which the screenshot above cannot show
    // while nothing is chosen.
    await page.locator(".project-choice").first().click();
    await page.screenshot({
      path: `${OUT}/paste-picked-${name}.png`,
      fullPage: true,
    });

    await page.goto("/app#settings");
    await expect(page.locator(".project-row").first()).toBeVisible();
    await page.screenshot({
      path: `${OUT}/settings-${name}.png`,
      fullPage: true,
    });

    await page.goto("/app#stats");
    await expect(page.locator(".totals .total").first()).toBeVisible();
    await page.screenshot({ path: `${OUT}/stats-${name}.png`, fullPage: true });

    // A fragment two levels deep: a project's training screen.
    const projects = (await (
      await context.request.get(`${BASE}/api/projects`)
    ).json()) as { id: string }[];
    await page.goto(`/app#training/${projects[0].id}`);
    await expect(page.getByRole("heading", { name: "Training" })).toBeVisible();
    await page.screenshot({
      path: `${OUT}/training-${name}.png`,
      fullPage: true,
    });

    // The agent page is where the five-word read-only URL lives.
    await page.goto("/agents");
    await expect(
      page.getByText("Read-only link for a visiting model"),
    ).toBeVisible();
    await page.screenshot({ path: `${OUT}/agents-${name}.png`, fullPage: true });
  }
});

// The device page is what a second screen shows before it is signed in: a QR,
// a code, and a promise that it expires. It is worth looking at at both sizes
// because the QR is a fixed square in a narrow column.
test("the device sign-in page at phone and desktop sizes", async ({ browser }) => {
  const context = await browser.newContext();
  const page = await context.newPage();
  for (const [name, size] of sizes) {
    await page.setViewportSize(size);
    await page.goto("/auth/device");
    await expect(page.locator(".qr svg")).toBeVisible();
    await expect(page.locator(".code")).toHaveText(/^[A-Z2-9]{4}-[A-Z2-9]{4}$/);
    await page.screenshot({
      path: `${OUT}/device-${name}.png`,
      fullPage: true,
    });
  }
  await context.close();
});

// The unload's two screens: the load page that marks and restores it, and the
// loads list that marks the row. A screenshot is the only way to notice a
// badge or a restore that overflows at phone width.
test("an unloaded load and the loads list at phone and desktop sizes", async ({
  page,
  context,
}) => {
  await context.addCookies([sessionCookie()]);
  await page.goto("/app#paste");
  await expect(page.locator(".project-choice").first()).toBeVisible();
  await page.locator(".project-choice").first().click();
  await page.fill(".paste textarea", TEXT);
  await page.getByRole("button", { name: "Feed it" }).click();
  await expect(page.getByRole("button", { name: "Done" })).toBeVisible({
    timeout: 30_000,
  });

  await page.locator(".loads .load-row").first().click();
  await page.getByRole("button", { name: "Unload" }).click();
  await expect(page.locator(".badge.unloaded")).toBeVisible();
  const loadUrl = page.url();

  for (const [name, size] of sizes) {
    await page.setViewportSize(size);

    await page.goto(loadUrl);
    await expect(page.locator(".badge.unloaded")).toBeVisible();
    await page.screenshot({
      path: `${OUT}/load-unloaded-${name}.png`,
      fullPage: true,
    });

    await page.goto("/app#loads");
    await expect(page.locator(".loads .badge.unloaded").first()).toBeVisible();
    await page.screenshot({
      path: `${OUT}/loads-unloaded-${name}.png`,
      fullPage: true,
    });
  }
});
