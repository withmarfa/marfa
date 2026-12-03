import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { MarfaClient } from "../../client/api.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  stopFreshServers,
  type FreshServer,
} from "../../utils/fresh-server.js";

// A server of its own: the shared server boots with limiting off, and `KEYS_LIMIT` is low so a server that ignored the setting would answer every request alike.
let server: FreshServer | undefined;
let unset: FreshServer | undefined;

const KEYS_LIMIT = 5;

// Written here, not read from the server's constant: the number is the chapter's, and if the two part company this file shows it.
const DEFAULT_KEYS_LIMIT = 200;

beforeAll(async () => {
  server = await bootFreshServer("keys-rate-limit", {
    MARFA_RATE_LIMIT_ENABLED: "true",
    MARFA_RATE_LIMIT_KEYS_REQUESTS: String(KEYS_LIMIT),
  });
  unset = await bootFreshServer("keys-rate-limit-default", {
    MARFA_RATE_LIMIT_ENABLED: "true",
  });
}, 4 * FRESH_SERVER_TIMEOUT_MS);

afterAll(stopFreshServers, 2 * FRESH_SERVER_TIMEOUT_MS);

// A credential with a window of its own, minted by the working key: the limiter keys on the credential, and the boot spent one of the operator's `/keys` requests.
async function freshKey(label: string): Promise<MarfaClient> {
  const minter = new MarfaClient({
    baseUrl: server!.apiUrl,
    apiKey: server!.workingKey,
  });
  const minted = await minter.createKey({
    label: `keys-rate-limit-${label}`,
    source: `keys-rate-limit-${label}`,
  });
  expect(
    minted.ok,
    `could not mint the case's own key: ${JSON.stringify(minted.error)}`,
  ).toBe(true);
  return new MarfaClient({ baseUrl: server!.apiUrl, apiKey: minted.data.key });
}

describe("the key doors' rate limit", () => {
  it("refuses past the limit the instance set, and the key doors share one window", async () => {
    const client = await freshKey("limit");

    // One. The cap is low on purpose: a server that ignored
    // `MARFA_RATE_LIMIT_KEYS_REQUESTS` would answer every request below.
    const first = await client.listKeys();
    expect(first.status).toBe(200);

    // `/keys` and `/keys/{id}` share one budget, so the allowance is spent on both doors.
    const minted = await client.createKey({
      label: "spends the window",
      source: "keys-rate-limit-spent",
    });
    expect(minted.status).toBe(201);
    const revoked = await client.revokeKey(minted.data.id);
    expect(revoked.status).toBe(200);

    const fourth = await client.listKeys();
    expect(
      fourth.status,
      `request 4 of ${String(KEYS_LIMIT)} was refused`,
    ).toBe(200);
    const fifth = await client.getCurrentKey();
    expect(fifth.status, `request 5 of ${String(KEYS_LIMIT)} was refused`).toBe(
      200,
    );

    const refused = await client.listKeys();
    expect(refused.status).toBe(429);
    expect(refused.error?.error.code).toBe("rate_limited");
    const retryAfter = refused.headers.get("Retry-After");
    expect(retryAfter).toMatch(/^\d+$/);
    expect(Number(retryAfter)).toBeGreaterThanOrEqual(1);
    expect(Number(retryAfter)).toBeLessThanOrEqual(60);
    expect(
      (refused.error?.error as { details?: { retry_after_seconds?: number } })
        .details?.retry_after_seconds,
    ).toBe(Number(retryAfter));
  }, 120_000);

  it("closes the key doors while a data-plane read on the same credential is answered", async () => {
    // The witness for the case above. Without it, a limiter that had
    // simply stopped answering this credential would satisfy every
    // assertion there, and what the statement claims — that the cap
    // belongs to the key doors rather than to the credential — would be
    // asserted against nothing. One other door, not every other door:
    // the credential's allowance across every operation still bounds what it
    // spends, so "refused at `/keys`, answered elsewhere" holds while the
    // caller stops asking and not while it keeps hammering.
    const client = await freshKey("scope");

    for (let spent = 1; spent <= KEYS_LIMIT; spent++) {
      const answer = await client.listKeys();
      expect(
        answer.status,
        `request ${String(spent)} of ${String(KEYS_LIMIT)} was refused`,
      ).toBe(200);
    }
    const refused = await client.listKeys();
    expect(refused.status).toBe(429);

    const items = await client.listItems({ limit: 1 });
    expect(
      items.status,
      `a data-plane read was refused too: ${JSON.stringify(items.error)}`,
    ).toBe(200);
  }, 120_000);

  it("falls back to 200 when the instance names no number", async () => {
    // Asserted, since the case above sets a cap no default names and would stay green through a change to the default.
    const client = new MarfaClient({
      baseUrl: unset!.apiUrl,
      apiKey: unset!.workingKey,
    });
    for (let spent = 1; spent <= DEFAULT_KEYS_LIMIT; spent++) {
      const answer = await client.listKeys();
      expect(
        answer.status,
        `request ${String(spent)} of ${String(DEFAULT_KEYS_LIMIT)} was refused`,
      ).toBe(200);
    }
    expect((await client.listKeys()).status).toBe(429);
  }, 120_000);
});
