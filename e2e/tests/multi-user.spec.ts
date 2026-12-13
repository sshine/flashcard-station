// Two signed-in people, one server: their projects, dictionaries, jobs,
// statistics and agent pages do not meet. The session body carries the
// subject, so each browser context is a different account without a trip
// through Zitadel.
import { test, expect, type BrowserContext } from "@playwright/test";
import { BASE, sessionCookie } from "./session";

const ALICE = "e2e-alice";
const BOB = "e2e-bob";

async function signIn(browser: import("@playwright/test").Browser, subject: string) {
  const context = await browser.newContext();
  await context.addCookies([sessionCookie(subject)]);
  return context;
}

/** Everything this fixture person left behind except the seeded Main. */
async function cleanUp(context: BrowserContext) {
  const response = await context.request.get(`${BASE}/api/projects`);
  expect(response.ok()).toBeTruthy();
  const projects: { id: string; name: string }[] = await response.json();
  for (const project of projects) {
    if (project.name !== "Main") {
      expect(
        (await context.request.delete(`${BASE}/api/projects/${project.id}`)).ok(),
      ).toBeTruthy();
    }
  }
}

interface Project {
  id: string;
  name: string;
}

async function projectsOf(context: BrowserContext): Promise<Project[]> {
  const response = await context.request.get(`${BASE}/api/projects`);
  expect(response.ok()).toBeTruthy();
  return response.json();
}

/** A paste through the mock gateway, polled to its terminal state. */
async function paste(context: BrowserContext, projectId: string, text: string) {
  const queued = await context.request.post(
    `${BASE}/api/projects/${projectId}/ingest`,
    { data: { text } },
  );
  expect(queued.status()).toBe(202);
  const job = (await queued.json()) as { id: string };
  for (let attempt = 0; attempt < 120; attempt += 1) {
    const polled = await context.request.get(`${BASE}/api/jobs/${job.id}`);
    const status = (await polled.json()) as { status: string };
    if (status.status === "done") return;
    if (status.status === "failed") {
      throw new Error(`the paste failed: ${JSON.stringify(status)}`);
    }
    await new Promise((resolve) => setTimeout(resolve, 500));
  }
  throw new Error("the paste did not finish");
}

test("two accounts each own a Main and a dictionary, and cannot reach each other", async ({
  browser,
}) => {
  test.setTimeout(150_000);
  const alice = await signIn(browser, ALICE);
  const bob = await signIn(browser, BOB);
  await cleanUp(alice);
  await cleanUp(bob);

  // First login provisioning: one Main each, the same name, different rows.
  const aliceProjects = await projectsOf(alice);
  const bobProjects = await projectsOf(bob);
  expect(aliceProjects).toHaveLength(1);
  expect(bobProjects).toHaveLength(1);
  expect(aliceProjects[0].name).toBe("Main");
  expect(bobProjects[0].name).toBe("Main");
  expect(aliceProjects[0].id).not.toBe(bobProjects[0].id);

  // The same name is taken within one account, not across accounts.
  const duplicate = await bob.request.post(`${BASE}/api/projects`, {
    data: { name: "Main" },
  });
  expect(duplicate.status()).toBe(400);

  const created = await alice.request.post(`${BASE}/api/projects`, {
    data: { name: "Alice's novel" },
  });
  expect(created.status()).toBe(201);
  const shared = (await created.json()) as Project;

  // Bob's list is his own, and every project-scoped route answers his request
  // for Alice's project as missing, not forbidden.
  expect((await projectsOf(bob)).map((project) => project.id)).not.toContain(
    shared.id,
  );
  for (const [method, path] of [
    ["get", `/api/projects/${shared.id}/queue`],
    ["get", `/api/projects/${shared.id}/dictionary`],
    ["get", `/api/projects/${shared.id}/jobs`],
    ["post", `/api/projects/${shared.id}/ingest`],
  ] as const) {
    const response =
      method === "get"
        ? await bob.request.get(`${BASE}${path}`)
        : await bob.request.post(`${BASE}${path}`, { data: { text: "你好" } });
    expect(response.status(), `${method.toUpperCase()} ${path}`).toBe(404);
  }

  // The same hanzi becomes one dictionary row in each account: the mock
  // gateway slices it for both, and neither page shows the other's project.
  await paste(alice, shared.id, "学习");
  await paste(bob, bobProjects[0].id, "学习");
  const aliceWords = await alice.request.get(
    `${BASE}/api/projects/${shared.id}/dictionary`,
  );
  const bobWords = await bob.request.get(
    `${BASE}/api/projects/${bobProjects[0].id}/dictionary`,
  );
  expect(aliceWords.ok()).toBeTruthy();
  expect(bobWords.ok()).toBeTruthy();
  const aliceDictionary = (await aliceWords.json()) as {
    words: { word_id: string; hanzi: string }[];
  };
  const bobDictionary = (await bobWords.json()) as {
    words: { word_id: string; hanzi: string }[];
  };
  expect(aliceDictionary.words.map((word) => word.hanzi)).toContain("学");
  expect(bobDictionary.words.map((word) => word.hanzi)).toContain("学");

  // Helper cards are behind the same owner: Bob cannot read Alice's word
  // through her project or his own, and Alice's own route answers.
  const aliceWord = aliceDictionary.words.find((word) => word.hanzi === "学")!;
  expect(
    (
      await bob.request.get(
        `${BASE}/api/projects/${shared.id}/words/${aliceWord.word_id}/helpers`,
      )
    ).status(),
  ).toBe(404);
  expect(
    (
      await bob.request.get(
        `${BASE}/api/projects/${bobProjects[0].id}/words/${aliceWord.word_id}/helpers`,
      )
    ).status(),
  ).toBe(404);
  expect(
    (
      await alice.request.get(
        `${BASE}/api/projects/${shared.id}/words/${aliceWord.word_id}/helpers`,
      )
    ).status(),
  ).toBe(200);

  // Statistics count the caller's own material.
  const aliceStats = await (
    await alice.request.get(`${BASE}/api/stats`)
  ).json();
  const bobStats = await (await bob.request.get(`${BASE}/api/stats`)).json();
  expect(JSON.stringify(bobStats)).not.toContain("Alice's novel");
  expect(JSON.stringify(aliceStats)).toContain("Alice's novel");

  // The agent pages are behind a session and list only the caller's work.
  const bobIndex = await bob.request.get(`${BASE}/agents`);
  expect(bobIndex.ok()).toBeTruthy();
  expect(await bobIndex.text()).not.toContain("Alice's novel");
  const bobProjectPage = await bob.request.get(
    `${BASE}/agents/${encodeURIComponent("Alice's novel")}`,
  );
  expect(bobProjectPage.status()).toBe(404);
  const aliceProjectPage = await alice.request.get(
    `${BASE}/agents/${encodeURIComponent("Alice's novel")}`,
  );
  expect(aliceProjectPage.ok()).toBeTruthy();

  // An anonymous visitor gets no data: a redirect for the page, a 401 for the
  // API.
  const anonymous = await browser.newContext();
  const anonymousPage = await anonymous.request.get(`${BASE}/agents`, {
    maxRedirects: 0,
  });
  expect(anonymousPage.status()).toBe(303);
  const anonymousApi = await anonymous.request.get(`${BASE}/api/projects`);
  expect(anonymousApi.status()).toBe(401);

  await alice.request.delete(`${BASE}/api/projects/${shared.id}`);
  await anonymous.close();
  await alice.close();
  await bob.close();
});
