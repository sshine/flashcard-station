import { test, expect } from "@playwright/test";
import { sessionCookie } from "./session";

test.beforeEach(async ({ context }) => {
  await context.addCookies([sessionCookie()]);
});

test("the switcher toggles dark mode and remembers the choice", async ({
  page,
}) => {
  await page.emulateMedia({ colorScheme: "light" });
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto("/app");
  await expect(page.locator(".picker")).toBeVisible();

  const root = page.locator("html");
  const dark = page.getByRole("button", { name: "Switch to dark mode" });
  await expect(dark).toBeVisible();
  const box = await dark.boundingBox();
  expect(box).toBeTruthy();
  expect(box!.y).toBeLessThan(50);
  expect(box!.x + box!.width).toBeGreaterThan(390 - 40);

  await dark.click();
  await expect(root).toHaveAttribute("data-theme", "dark");
  await expect(
    page.getByRole("button", { name: "Switch to light mode" }),
  ).toBeVisible();
  const darkBg = await page.evaluate(
    () => getComputedStyle(document.body).backgroundColor,
  );
  expect(darkBg).toBe("rgb(17, 24, 39)");

  await page.reload();
  await expect(page.locator(".picker")).toBeVisible();
  await expect(root).toHaveAttribute("data-theme", "dark");

  await page.getByRole("button", { name: "Switch to light mode" }).click();
  await expect(root).toHaveAttribute("data-theme", "light");
  const lightBg = await page.evaluate(
    () => getComputedStyle(document.body).backgroundColor,
  );
  expect(lightBg).toBe("rgb(249, 250, 251)");
});

test("the app follows the system preference until the user chooses", async ({
  page,
}) => {
  await page.emulateMedia({ colorScheme: "dark" });
  await page.goto("/app");
  await expect(page.locator(".picker")).toBeVisible();
  await expect(page.locator("html")).not.toHaveAttribute("data-theme", /.*/);
  await expect(
    page.getByRole("button", { name: "Switch to light mode" }),
  ).toBeVisible();
  const background = await page.evaluate(
    () => getComputedStyle(document.body).backgroundColor,
  );
  expect(background).toBe("rgb(17, 24, 39)");
});
