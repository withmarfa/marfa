import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import {
  connect,
  issuerOrigin,
  registerApp,
  signIn,
  token,
} from "../../utils/signed-in.js";

// A server of its own: an app's token needs the owner's approval.
let server: FreshServer;
let origin: string;
let cookie: string;

const SCOPE = "core.note:write offline_access";

beforeAll(async () => {
  server = await bootFreshServer("audit-app-id");
  origin = await issuerOrigin(server);
  cookie = await signIn(server, origin);
}, 2 * FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server.stop();
}, FRESH_SERVER_TIMEOUT_MS);

async function written(accessToken: string): Promise<string> {
  const created = await new MarfaClient({
    baseUrl: server.apiUrl,
    apiKey: accessToken,
  }).createItem({ type: "core.note", properties: { body: "from an app" } });
  expect(created.ok, JSON.stringify(created.error)).toBe(true);
  return created.data.item.id;
}

describe("events/audit-records-write", () => {
  it("records an app's writes under its sign-in ID across a refresh", async () => {
    const app = await registerApp(server, SCOPE);
    const issued = await connect(server, origin, cookie, app, SCOPE);
    const first = await written(issued.access_token!);
    const refreshed = await token(server, {
      grant_type: "refresh_token",
      refresh_token: issued.refresh_token!,
      client_id: app.clientId,
    });
    expect(refreshed.status, JSON.stringify(refreshed.body)).toBe(200);
    const second = await written(refreshed.body.access_token!);

    const owner = new MarfaClient({
      baseUrl: server.apiUrl,
      apiKey: server.managementKey,
    });
    const listed = await fetch(`${server.apiUrl}/grants`, {
      headers: { authorization: `Bearer ${server.managementKey}` },
    });
    expect(listed.status).toBe(200);
    const grants = (await listed.json()) as {
      data: { id: string; client_id: string }[];
    };
    const signInId = grants.data.find(
      (row) => row.client_id === app.clientId,
    )?.id;
    expect(signInId, "the approved app is not listed").toBeDefined();

    const found = await owner.listAudit({
      q: signInId!,
      action: "item.create",
    });
    expect(found.ok, JSON.stringify(found.error)).toBe(true);
    // The approval's own item.create has the sign-in ID as its resource_id.
    const entries = found.data.data.filter(
      (entry) => entry.actor?.kind === "app",
    );
    expect(entries.map((entry) => entry.resource_id).sort()).toEqual(
      [first, second].sort(),
    );
    for (const entry of entries) {
      expect(entry.key_id).toBe(signInId);
      expect(entry.actor?.id).toBe(signInId);
    }
  });
});
