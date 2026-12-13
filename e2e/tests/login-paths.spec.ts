// The two login paths that do not go through Zitadel's redirect: a browser
// another browser approves, and a recited phrase a model opens read-only.
//
// Both are exercised over HTTP against the throwaway server, with sessions
// minted from the fixture key: the provider's own round trip is its suite's
// business, and this file is about what the station does with the identity it
// was given.
import { test, expect } from "@playwright/test";
import { BASE, sessionCookie } from "./session";

test("a signed-out browser is signed in by an approved device code", async ({
  browser,
}) => {
  // The browser that wants in: no cookies, so /auth/device mints a pending
  // login and shows the QR and the words.
  const waiting = await browser.newContext();
  const waitingPage = await waiting.newPage();
  await waitingPage.goto("/auth/device");
  await expect(waitingPage.locator(".qr svg")).toBeVisible();
  const shown = (await waitingPage.locator(".code").innerText()).trim();
  expect(shown).toMatch(/^[A-Z2-9]{4}-[A-Z2-9]{4}$/);
  const code = shown.replace("-", "");
  // The QR encodes the approval URL, and the code is the same capability.
  await expect(waitingPage.locator(".qr svg")).toHaveAttribute(
    "aria-label",
    "Sign-in QR code",
  );

  // The approver: a separate browser, signed in as itself.
  const approver = await browser.newContext();
  await approver.addCookies([sessionCookie("e2e-approver")]);
  const approverPage = await approver.newPage();
  await approverPage.goto(`/auth/device?code=${code}`);
  await expect(
    approverPage.getByRole("button", { name: "Approve sign-in" }),
  ).toBeVisible();
  await approverPage.getByRole("button", { name: "Approve sign-in" }).click();
  await expect(
    approverPage.getByText("The other browser is signing in now"),
  ).toBeVisible();

  // The waiter polls, receives the session, and lands in the app. A bare /app
  // is redirected to the paste screen by the app itself, fragment included.
  await expect(waitingPage).toHaveURL(/\/app(#paste)?$/, { timeout: 20_000 });
  const cookies = await waiting.cookies();
  expect(cookies.some((cookie) => cookie.name === "station_session")).toBe(true);
  const api = await waitingPage.evaluate(async () => {
    const response = await fetch("/api/projects");
    return response.status;
  });
  expect(api).toBe(200);

  // The approver keeps its own session: approving signed in the other browser,
  // not this one as somebody else.
  const approverAgain = await approverPage.goto("/agents");
  expect(approverAgain?.status()).toBe(200);
  await expect(
    approverPage.getByText("Read-only link for a visiting model"),
  ).toBeVisible();

  await waiting.close();
  await approver.close();
});

test("a device code can be approved by hand from a signed-in browser", async ({
  page,
  context,
  browser,
}) => {
  // Create a code in a browser that is signed out.
  const waiting = await browser.newContext();
  const waitingPage = await waiting.newPage();
  await waitingPage.goto("/auth/device");
  const code = (await waitingPage.locator(".code").innerText())
    .trim()
    .replace("-", "");

  // Type it on the signed-in page, which is the phone-free path.
  await context.addCookies([sessionCookie()]);
  await page.goto("/auth/device");
  await page.getByLabel("Code on the other screen").fill(code);
  await page.getByRole("button", { name: "Continue" }).click();
  await expect(
    page.getByRole("button", { name: "Approve sign-in" }),
  ).toBeVisible();
  await page.getByRole("button", { name: "Approve sign-in" }).click();
  await expect(page.getByText("Approved", { exact: false })).toBeVisible();

  await expect(waitingPage).toHaveURL(/\/app(#paste)?$/, { timeout: 20_000 });
  await waiting.close();
});

test("a recited phrase opens read-only pages, and rotation ends it", async ({
  context,
  browser,
}) => {
  await context.addCookies([sessionCookie("e2e-phrase")]);

  // The signed-in owner sees the five words and the URL a model opens.
  const agents = await context.request.get(`${BASE}/agents`);
  expect(agents.status()).toBe(200);
  const page = await agents.text();
  expect(page).toContain("Recite these five words");
  const found = page.match(/\/a\/([a-z]+(?:-[a-z]+){4})/);
  expect(found, "the agent page carries a five-word URL").not.toBeNull();
  const path = `/a/${found![1]}`;

  // The model's side: a browser with no cookies at all.
  const anonymous = await browser.newContext();
  const model = await anonymous.newPage();
  const recited = await model.goto(path);
  expect(recited?.status()).toBe(200);
  expect(recited?.headers()["set-cookie"]).toBeUndefined();
  expect(recited?.headers()["cache-control"]).toBe("no-store");
  const recitedHtml = await model.content();
  expect(recitedHtml).toContain("read-only view");
  expect(recitedHtml).toContain("Main");

  // No session, no API, no writes.
  const api = await model.evaluate(async () => {
    const response = await fetch("/api/projects");
    return response.status;
  });
  expect(api).toBe(401);
  const posted = await anonymous.request.post(`${BASE}${path}`);
  expect(posted.status()).toBe(405);

  // The project manual, and a project that is not the owner's.
  const manual = await model.goto(`${path}/Main`);
  expect(manual?.status()).toBe(200);
  expect(await model.content()).toContain("your operating manual");
  const missing = await model.goto(`${path}/not-a-project`);
  expect(missing?.status()).toBe(404);

  // Rotation is immediate: the old URL is gone, the new one works.
  const rotated = await context.request.post(`${BASE}/agents/rotate`, {
    maxRedirects: 0,
  });
  expect(rotated.status()).toBe(303);
  const old = await model.goto(path);
  expect(old?.status()).toBe(410);

  const after = await (await context.request.get(`${BASE}/agents`)).text();
  const next = after.match(/\/a\/([a-z]+(?:-[a-z]+){4})/);
  expect(next, "rotation makes a new phrase").not.toBeNull();
  expect(`/a/${next![1]}`).not.toBe(path);
  const fresh = await model.goto(`/a/${next![1]}`);
  expect(fresh?.status()).toBe(200);

  await anonymous.close();
});
