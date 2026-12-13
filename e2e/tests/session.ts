// A session cookie minted with the fixture key `just serve-e2e` writes.
//
// Logging in through Zitadel belongs to the identity provider's own suite;
// these browser tests are about what the app does once a session exists. The
// body carries the provider's subject, so a test can mint one session per
// person — `sessionCookie("alice")` — and prove their workspaces do not meet.
import { createHmac, randomBytes } from "node:crypto";
import { readFileSync } from "node:fs";
import path from "node:path";

export const BASE = "http://127.0.0.1:8081";

/// The subject every test that does not care about identity signs in as.
export const FIXTURE_SUBJECT = "e2e-user";

export function sessionCookie(subject: string = FIXTURE_SUBJECT) {
  const key = readFileSync(path.resolve(__dirname, "../../.e2e/session-key"));
  const expiry = Math.floor(Date.now() / 1000) + 60 * 60;
  const id = randomBytes(16).toString("base64url");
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

/// The same cookie as a `Cookie` header, for an APIRequestContext that is not
/// a browser page.
export function cookieHeader(subject: string = FIXTURE_SUBJECT): string {
  return `station_session=${sessionCookie(subject).value}`;
}
