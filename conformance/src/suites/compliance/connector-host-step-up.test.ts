import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { ApiResponse } from "../../client/types.js";
import {
  approvedAppToken,
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { expectMatchesSchema } from "../../utils/openapi.js";
import { fresh, linkedHost, ownerKey } from "../../utils/plugin-connector.js";

// The clock moves here, and hosts are the instance's, so this file owns its server.
let server: FreshServer;
let owner: MarfaClient;
const MINUTE = 60 * 1000;
const CHALLENGE =
  'Bearer error="insufficient_user_authentication", max_age="900"';

beforeAll(async () => {
  server = await bootFreshServer("connector-host-step-up");
  // Schema checks read the served document. A file that boots its own server has no shared one.
  if (!process.env.MARFA_API_URL) {
    process.env.MARFA_API_URL = server.apiUrl;
  }
  owner = (await ownerKey(server, ["connectors.manage"])).client;
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server?.stop();
}, FRESH_SERVER_TIMEOUT_MS);

async function hostNames(): Promise<string[]> {
  const listed = await owner.listConnectorHosts();
  expect(listed.status, JSON.stringify(listed.error)).toBe(200);
  return listed.data.data.map((host) => host.name as string);
}

async function linkExpiry(id: string): Promise<string | null> {
  const read = await owner.getConnectorHost(id);
  expect(read.status, JSON.stringify(read.error)).toBe(200);
  return read.data.link_expires_at as string | null;
}

function expectKeyRefused(answer: ApiResponse<unknown>, what: string): void {
  expect(answer.status, `${what} ${JSON.stringify(answer.error)}`).toBe(403);
  expect(answer.headers.get("www-authenticate"), what).toBeNull();
  expect(answer.error?.error.code, what).toBe("app_sign_in_required");
}

function expectChallenged(answer: ApiResponse<unknown>, what: string): void {
  expect(answer.status, `${what} ${JSON.stringify(answer.error)}`).toBe(401);
  expect(answer.headers.get("www-authenticate"), what).toBe(CHALLENGE);
  expect(answer.error?.error.code, what).toBe(
    "insufficient_user_authentication",
  );
  expect(answer.error?.error.details, what).toEqual({ max_age: 900 });
}

describe("a key holding connectors.manage", () => {
  it("is refused making a host or a fresh link with 403 app_sign_in_required, and makes neither, so it never holds a host's key", async () => {
    const name = `keyed ${fresh()}`;
    const made = await owner.createConnectorHost(name);
    expectKeyRefused(made, "a host");
    await expectMatchesSchema("POST", "/connector-hosts", 403, made.error);
    expect(await hostNames()).not.toContain(name);

    const host = await linkedHost(server, `linked ${fresh()}`);
    const pending = await new MarfaClient({
      baseUrl: server.apiUrl,
      controlSocket: server.controlSocket,
    }).linkConnectorHost(host.id);
    expect(pending.status, JSON.stringify(pending.error)).toBe(200);
    const relink = await owner.linkConnectorHost(host.id);
    expectKeyRefused(relink, "a fresh link");
    await expectMatchesSchema(
      "POST",
      "/connector-hosts/{id}/link",
      403,
      relink.error,
    );
    expect(await linkExpiry(host.id)).toBe(pending.data.expires_at);
    expect((await host.client.connectorHostSelf()).status).toBe(200);

    // The witness: the same key reads and removes the host, so only the two acts are refused.
    expect((await owner.getConnectorHost(host.id)).status).toBe(200);
    expect((await owner.removeConnectorHost(host.id)).status).toBe(200);
    expect((await host.client.connectorHostSelf()).status).toBe(401);
  });
});

describe("an app's token holding connectors.manage", () => {
  it("makes a host and a fresh link when its owner signed in within fifteen minutes, and is challenged with 401 insufficient_user_authentication and max_age once that was longer ago, making neither", async () => {
    const token = await approvedAppToken(server, ["connectors.manage"]);
    const app = new MarfaClient({ baseUrl: server.apiUrl, apiKey: token });

    const made = await app.createConnectorHost(`recent ${fresh()}`);
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    const redeemed = await app.redeemConnectorLink({ code: made.data.code });
    expect(redeemed.status, JSON.stringify(redeemed.error)).toBe(201);
    const host = {
      id: made.data.host.id as string,
      client: new MarfaClient({
        baseUrl: server.apiUrl,
        apiKey: redeemed.data.key,
      }),
    };
    const linked = await app.linkConnectorHost(host.id);
    expect(linked.status, JSON.stringify(linked.error)).toBe(200);
    expect(await linkExpiry(host.id)).toBe(linked.data.expires_at);

    // A link lives fifteen minutes, as a recent sign-in does, so the one above has ended by the time the token is stale.
    await server.advanceClock(16 * MINUTE);
    expect(await linkExpiry(host.id)).toBeNull();

    const stale = `stale ${fresh()}`;
    const refused = await app.createConnectorHost(stale);
    expectChallenged(refused, "a host");
    await expectMatchesSchema("POST", "/connector-hosts", 401, refused.error);
    expect(await hostNames()).not.toContain(stale);

    const relink = await app.linkConnectorHost(host.id);
    expectChallenged(relink, "a fresh link");
    await expectMatchesSchema(
      "POST",
      "/connector-hosts/{id}/link",
      401,
      relink.error,
    );
    expect(await linkExpiry(host.id)).toBeNull();
    expect((await host.client.connectorHostSelf()).status).toBe(200);

    // The witness: the same token still reads the host.
    expect((await app.getConnectorHost(host.id)).status).toBe(200);
  });
});

describe("the private socket", () => {
  it("makes a host and a fresh link with no sign-in", async () => {
    const local = new MarfaClient({
      baseUrl: server.apiUrl,
      controlSocket: server.controlSocket,
    });
    await server.advanceClock(16 * MINUTE);
    const made = await local.createConnectorHost(`socket ${fresh()}`);
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    const linked = await local.linkConnectorHost(made.data.host.id);
    expect(linked.status, JSON.stringify(linked.error)).toBe(200);
  });
});
