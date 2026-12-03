// The generator's seed: the smallest proof the server and the page meet.
import { test, expect } from "@playwright/test";

test("the landing page renders", async ({ page }) => {
  await page.goto("/");
  await expect(page.locator("h1")).toContainText("flashcard-station");
});
