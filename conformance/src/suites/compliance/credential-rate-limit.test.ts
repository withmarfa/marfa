import { randomUUID } from "node:crypto";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import {
  approvedApp,
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  stopFreshServers,
  type FreshServer,
} from "../../utils/fresh-server.js";

// A server of its own: the shared one boots with limiting off.
let server: FreshServer;
let unset: FreshServer;

const REQUESTS_LIMIT = 8;
const DEFAULT_REQUESTS_LIMIT = 4000;

beforeAll(async () => {
  server = await bootFreshServer("credential-rate-limit", {
    MARFA_RATE_LIMIT_ENABLED: "true",
    MARFA_RATE_LIMIT_REQUESTS: String(REQUESTS_LIMIT),
  });
  unset = await bootFreshServer("credential-rate-limit-default", {
    MARFA_RATE_LIMIT_ENABLED: "true",
  });
}, 4 * FRESH_SERVER_TIMEOUT_MS);

afterAll(stopFreshServers, 2 * FRESH_SERVER_TIMEOUT_MS);

async function freshKey(on: FreshServer, label: string): Promise<MarfaClient> {
  const minter = new MarfaClient({
    baseUrl: on.apiUrl,
    apiKey: on.workingKey,
  });
  const minted = await minter.createKey({
    label: `rate-cap-${label}`,
    source: `rate-cap-${label}`,
  });
  expect(minted.ok, JSON.stringify(minted.error)).toBe(true);
  return new MarfaClient({ baseUrl: on.apiUrl, apiKey: minted.data.key });
}

describe("a credential's allowance across every operation", () => {
  it("refuses a key past the cap across operations, and counts none of its refused requests against another key", async () => {
    const spent = await freshKey(server, "spent");
    const other = await freshKey(server, "other");

    const operations = [
      () => spent.listItems({ limit: 1 }),
      () => spent.getCurrentKey(),
      () => spent.listTypes(),
      () => spent.listItems({ limit: 1 }),
    ];
    for (let made = 0; made < REQUESTS_LIMIT; made++) {
      const answer = await operations[made % operations.length]!();
      expect(
        answer.status,
        `request ${String(made + 1)} of ${String(REQUESTS_LIMIT)} was refused`,
      ).toBe(200);
    }

    const refused = await spent.listTypes();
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

    // The witness: another key is answered, so the refusal is this key's.
    const answered = await other.listItems({ limit: 1 });
    expect(answered.status).toBe(200);
  }, 120_000);

  it("counts a key an app made apart from the key its source names", async () => {
    const minter = new MarfaClient({
      baseUrl: server.apiUrl,
      controlSocket: server.controlSocket,
    });
    const label = `rate-cap-named-${randomUUID()}`;
    const owners = await minter.createKey({ label, source: label });
    expect(owners.status, JSON.stringify(owners.error)).toBe(201);
    const app = await approvedApp(server, ["core.note:read", "keys.mint"]);
    const made = await new MarfaClient({
      baseUrl: server.apiUrl,
      apiKey: app.token,
    }).createKey({
      label,
      source: owners.data.id,
      type_permissions: { "core.note": "read" },
    });
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    const [named, owner] = [made.data.key, owners.data.key].map(
      (apiKey) => new MarfaClient({ baseUrl: server.apiUrl, apiKey }),
    );
    for (let sent = 0; sent < REQUESTS_LIMIT; sent++) {
      expect((await named!.getCurrentKey()).status).toBe(200);
    }
    expect((await named!.getCurrentKey()).status).toBe(429);
    expect((await owner!.getCurrentKey()).status).toBe(200);
  }, 120_000);

  it("falls back to 4000 when the instance names no number", async () => {
    const client = await freshKey(unset, "default");
    const BATCH = 100;
    for (let made = 0; made < DEFAULT_REQUESTS_LIMIT; made += BATCH) {
      const answers = await Promise.all(
        Array.from({ length: BATCH }, () => client.listItems({ limit: 1 })),
      );
      const refused = answers.filter((answer) => answer.status !== 200);
      expect(
        refused.map((answer) => answer.status),
        `a request under ${String(DEFAULT_REQUESTS_LIMIT)} was refused`,
      ).toEqual([]);
    }
    expect((await client.listItems({ limit: 1 })).status).toBe(429);
  }, 300_000);
});
