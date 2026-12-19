// The narrated explainer at /how: public like the front page, self-contained
// (its fonts and narration travel with the frontend), and alive in a real
// browser — the poster is the end of chapter one, play runs the audio clock,
// the transcript seeks, and the scenes render with the bundled WenKai face.
import { test, expect } from "@playwright/test";
import path from "node:path";

const OUT = path.resolve(__dirname, "../../.playwright-mcp/visual");

test("the explainer is public, self-contained and playable", async ({
  page,
}) => {
  const failures: string[] = [];
  page.on("requestfailed", (req) => {
    // The player swaps the narration to a seekable blob when a server answers
    // without ranges; that cancels the original request harmlessly.
    if (req.failure()?.errorText !== "net::ERR_ABORTED")
      failures.push(`${req.method()} ${req.url()}: ${req.failure()?.errorText}`);
  });
  page.on("response", (res) => {
    if (res.status() >= 400) failures.push(`${res.status()} ${res.url()}`);
  });
  const pageErrors: string[] = [];
  page.on("pageerror", (err) => pageErrors.push(err.message));

  await page.goto("/how");
  await expect(
    page.getByRole("heading", { name: "How the station remembers" }),
  ).toBeVisible();
  await expect(page.locator(".explainer-player")).toBeVisible();
  await expect(page.locator(".explainer-start")).toContainText("3:10");

  // The poster is the end of chapter one: its title and card have arrived.
  const current = page.frameLocator(".explainer-scene.is-current");
  await expect(current.locator(".headline")).toContainText(
    "How the station remembers",
  );

  // Start: the audio clock replaces the overlay and the page advances.
  await page.locator(".explainer-start").click();
  await expect(page.locator(".explainer")).toHaveClass(/is-started/);
  await expect(page.locator(".explainer-start")).toHaveCount(0);
  await expect
    .poll(async () => page.locator(".explainer-time").textContent(), {
      timeout: 15_000,
    })
    .not.toBe("0:00 / 3:10");
  await expect(page.locator(".explainer-cue.is-current")).toHaveCount(1);

  // Jumping by chapter title moves the stage to chapter five, where the
  // decomposition plays, and the bundled WenKai subset is the face in use.
  await page
    .locator(".explainer-chapter-title a", { hasText: "How 好 is built" })
    .click();
  await expect(page.locator(".explainer-now")).toHaveText("How 好 is built");
  const built = page.frameLocator(".explainer-scene.is-current");
  await expect(built.locator(".headline")).toContainText("How 好 is built");
  await expect
    .poll(async () =>
      built.locator("html").evaluate(() => document.fonts.ready.then(() => true)),
    )
    .toBe(true);
  const wenkai = await built
    .locator("html")
    .evaluate(() => document.fonts.check('100px "LXGW WenKai"', "好女子"));
  expect(wenkai).toBe(true);

  // Jumping by a sentence in the transcript lands in chapter three.
  await page
    .locator(".explainer-cue", { hasText: "Forgetting never pays." })
    .click();
  await expect(page.locator(".explainer-now")).toHaveText("The wait stretches");
  // The sentence sits at 1:04 in the joined narration and keeps playing.
  await expect
    .poll(async () => page.locator(".explainer-time").textContent())
    .toMatch(/^1:0[4-9] \/ 3:10$/);

  expect(failures).toEqual([]);
  expect(pageErrors).toEqual([]);
});

test("the explainer at phone and desktop sizes", async ({ page }) => {
  for (const [name, size] of [
    ["phone", { width: 390, height: 844 }],
    ["desktop", { width: 1440, height: 900 }],
  ] as const) {
    await page.setViewportSize(size);
    await page.goto("/how/");
    await expect(page.locator(".explainer-player")).toBeVisible();
    await expect(page.locator(".explainer-start")).toBeVisible();
    const current = page.frameLocator(".explainer-scene.is-current");
    await expect(current.locator(".headline")).toContainText(
      "How the station remembers",
    );
    // No sideways scroll at either size.
    const overflow = await page.evaluate(
      () =>
        document.documentElement.scrollWidth -
        document.documentElement.clientWidth,
    );
    expect(overflow).toBeLessThanOrEqual(1);
    await page.screenshot({
      path: `${OUT}/how-${name}.png`,
      fullPage: true,
    });
  }
});
