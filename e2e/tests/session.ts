// A session cookie minted with the fixture key `just serve-e2e` writes.
//
// Logging in through Zitadel belongs to the identity provider's own suite;
// these browser tests are about what the app does once a session exists. The
// guard resolves the cookie's subject to an account, so the body is
// `expiry:id:subject`: the multi-user schema made the subject an identity.
//
// Each call mints a fresh subject by default, so one test never inherits
// another's workspace. A test that needs two accounts passes two subjects,
// and the stable FIXTURE_SUBJECT is there when one test must return as the
// same person.
import { createHmac, randomBytes } from "node:crypto";
import { readFileSync } from "node:fs";
import path from "node:path";

// The default matches `just serve-e2e`; a worktree running beside another can
// put its throwaway server on another port and point the suite at it.
export const BASE = process.env.STATION_E2E_BASE_URL ?? "http://127.0.0.1:8081";

/// A stable subject for a test that must sign in as the same person twice.
export const FIXTURE_SUBJECT = "e2e-user";

export function sessionCookie(subject = `e2e-${randomBytes(8).toString("hex")}`) {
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
