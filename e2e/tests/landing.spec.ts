// The landing page: the one entry, server-rendered, carrying the navigation
// and the login state for a human and for a visiting agent alike.
//
// The session is minted rather than logged in: the OIDC round trip belongs to
// Zitadel's own suite, and this file is about what the page says with and
// without one.
import { test, expect } from "@playwright/test";
import { BASE, sessionCookie } from "./session";

test("the landing page is plain HTML, with the login and the agent link", async ({
  request,
}) => {
  const response = await request.get(`${BASE}/`);
  expect(response.status()).toBe(200);
  const html = await response.text();
  expect(html).toContain("flashcard-station");
  expect(html).toContain(`href="${BASE}/auth/login"`);
  expect(html).toContain(`${BASE}/agents`);
  // Readable without executing anything: no wasm bundle, no script at all.
  expect(html).not.toContain("<script");
});

test("signed out, the page explains the station and offers the login", async ({
  page,
}) => {
  await page.goto("/");
  await expect(page.getByRole("link", { name: "Log in" })).toBeVisible();
  await expect(
    page.getByRole("link", { name: "Agent instructions" }),
  ).toBeVisible();
  await expect(
    page.getByRole("link", { name: "Sign in with another device" }),
  ).toHaveAttribute("href", "/auth/device");
  await expect(page.getByRole("link", { name: "Log out" })).toHaveCount(0);
  await expect(page.getByRole("link", { name: "Open the app" })).toHaveCount(0);
});

test("signed in, the page is the workspace's entry", async ({
  page,
  context,
}) => {
  await context.addCookies([sessionCookie()]);
  await page.goto("/");
  await expect(page.getByText("Signed in.")).toBeVisible();
  await expect(page.getByRole("link", { name: "Open the app" })).toHaveAttribute(
    "href",
    `${BASE}/app#paste`,
  );
  await expect(page.getByRole("link", { name: "Flashcards" })).toHaveAttribute(
    "href",
    `${BASE}/app#projects`,
  );
  await expect(page.getByRole("link", { name: "Statistics" })).toHaveAttribute(
    "href",
    `${BASE}/app#stats`,
  );
  await expect(page.getByRole("link", { name: "Settings" })).toHaveAttribute(
    "href",
    `${BASE}/app#settings`,
  );
  await expect(page.getByRole("link", { name: "Log out" })).toHaveAttribute(
    "href",
    `${BASE}/auth/logout`,
  );
  await expect(
    page.getByRole("link", { name: "Agent instructions" }),
  ).toHaveAttribute("href", "/agents");
});

test("the landing page opens the app, and a deep fragment opens its screen", async ({
  page,
  context,
}) => {
  await context.addCookies([sessionCookie()]);
  await page.goto("/");
  await page.getByRole("link", { name: "Open the app" }).click();
  await expect(page).toHaveURL(/\/app#paste$/);
  await expect(page.locator(".paste select option").first()).toBeAttached();

  // Two levels deep: the fragment carries the project id, and the app
  // resolves the project behind it like any other cold link.
  const projects = (await (
    await context.request.get(`${BASE}/api/projects`)
  ).json()) as { id: string }[];
  await page.goto(`/app#training/${projects[0].id}`);
  await expect(page).toHaveURL(new RegExp(`/app#training/${projects[0].id}$`));
  await expect(page.getByRole("heading", { name: "Training" })).toBeVisible();
});
