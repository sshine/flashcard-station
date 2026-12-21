// Session and throwaway-project helpers for the live suite. The cookie names
// a fresh subject, so the deployment provisions an empty workspace for the
// probe rather than touching the operator's projects.
import { expect, type BrowserContext } from "@playwright/test";
import { createHmac, randomBytes } from "node:crypto";

export const BASE = process.env.LIVE_BASE_URL ?? "https://chinese.shine.town";

export function sessionCookie() {
  const key = Buffer.from(process.env.LIVE_SESSION_KEY_B64 ?? "", "base64");
  if (key.length !== 32) {
    throw new Error("LIVE_SESSION_KEY_B64 must decode to the 32-byte session key");
  }
  const expiry = Math.floor(Date.now() / 1000) + 60 * 60;
  const id = randomBytes(16).toString("base64url");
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

export async function createProject(context: BrowserContext) {
  const name = `Live probe ${Date.now()}-${randomBytes(3).toString("hex")}`;
  const response = await context.request.post(`${BASE}/api/projects`, {
    data: { name },
  });
  expect(response.status()).toBe(201);
  return (await response.json()) as { id: string; name: string };
}

export async function deleteProject(context: BrowserContext, projectId: string) {
  await context.request.delete(`${BASE}/api/projects/${projectId}`);
}
