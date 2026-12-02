import { randomUUID } from "node:crypto";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { withInstanceDatabase } from "../../utils/instance-database.js";
import { connectorOn } from "../../utils/registered-connector.js";

/**
 * A registration made before a connector needed a host's key outlives a
 * plugin's removal, holds its source and has no access token. No door makes
 * one any more, so the file writes the row as an older server left it, into
 * a server of its own.
 */

let server: FreshServer;
let owner: MarfaClient;

beforeAll(async () => {
  server = await bootFreshServer("connector-older-registration");
  owner = new MarfaClient({
    baseUrl: server.apiUrl,
    controlSocket: server.controlSocket,
  });
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server?.stop();
});

/**
 * A key no connector host minted, and the registration it made, as an older
 * server stored it. Where `holdsSource` is named, the registration also holds
 * its source, as the one that registered last did. While its key stands it
 * reports a run, takes its hold and, holding its source, makes an endpoint;
 * then the key is revoked where `revoked` says.
 */
async function olderRegistration(
  source: string,
  options: { revoked: boolean; holdsSource?: boolean; busy?: boolean },
): Promise<{ id: string; client: MarfaClient; endpoint: string | null }> {
  const made = await owner.createKey({
    label: `${source} older`,
    source,
    permissions: [],
  });
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  const id = randomUUID();
  withInstanceDatabase(server.sqlitePath, (db) => {
    db.prepare(
      "INSERT INTO connectors (id, key_id, source, name, read_only_types, registered_at, updated_at) " +
        "VALUES (?, ?, ?, 'older', '[]', '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z')",
    ).run(id, made.data.id, source);
    if (options.holdsSource) {
      db.prepare(
        "INSERT INTO inbound_sources (source, connector_id) VALUES (?, ?) " +
          "ON CONFLICT (source) DO UPDATE SET connector_id = excluded.connector_id",
      ).run(source, id);
    }
  });
  const client = new MarfaClient({
    baseUrl: server.apiUrl,
    apiKey: made.data.key!,
  });
  let endpoint: string | null = null;
  if (options.busy) {
    const run = await client.reportConnectorRun(
      {
        outcome: "succeeded",
        started_at: "2026-01-01T00:00:00.000Z",
        finished_at: "2026-01-01T00:00:01.000Z",
        summary: "older run",
      },
      id,
    );
    expect(run.status, JSON.stringify(run.error)).toBe(201);
    const hold = await client.takeConnectorHold(id, "older-process");
    expect(hold.status, JSON.stringify(hold.error)).toBe(200);
    if (options.holdsSource) {
      const made = await client.createInboundEndpoint(id, { label: "older" });
      expect(made.status, JSON.stringify(made.error)).toBe(201);
      endpoint = made.data.id;
    }
  }
  if (options.revoked) {
    const ended = await owner.revokeKey(made.data.id);
    expect(ended.status, JSON.stringify(ended.error)).toBe(200);
  }
  return { id, client, endpoint };
}

/** What an older registration holds, as the owner reads it. */
async function heldBy(id: string): Promise<{
  runs: (string | null | undefined)[];
  holdExpiresAt: string | null;
  endpoints: (string | null)[];
}> {
  const listed = await owner.listConnectors();
  const row = (listed.data.data ?? []).find((entry) => entry.id === id);
  expect(row, `registration ${id} is listed`).toBeDefined();
  const runs = await owner.listConnectorRuns(id);
  expect(runs.status, JSON.stringify(runs.error)).toBe(200);
  const endpoints = await owner.listInboundEndpoints(id);
  expect(endpoints.status, JSON.stringify(endpoints.error)).toBe(200);
  return {
    runs: (runs.data.data ?? []).map((run) => run.summary),
    holdExpiresAt: row!.hold_expires_at ?? null,
    endpoints: (endpoints.data.data ?? []).map((endpoint) => endpoint.id),
  };
}

const registered = async () =>
  ((await owner.listConnectors()).data.data ?? []).map((row) => row.id);

describe("a registration an older key made", () => {
  it("is kept, with its source, when its source's plugin is removed, which deletes the registrations of keys a host minted", async () => {
    const source = `older-${randomUUID().slice(0, 8)}`;
    const older = await olderRegistration(source, {
      revoked: true,
      holdsSource: true,
      busy: true,
    });
    const hosted = await connectorOn(server, "older-removal", { source });
    expect(await registered()).toEqual(
      expect.arrayContaining([older.id, hosted.id]),
    );
    const before = await heldBy(older.id);
    expect(before.runs).toEqual(["older run"]);
    expect(before.holdExpiresAt).not.toBeNull();
    // The hosted registration took the source, so the older one lists no endpoint.
    expect(before.endpoints).toEqual([]);

    const removed = await owner.removePlugin(hosted.plugin);
    expect(removed.status, JSON.stringify(removed.error)).toBe(200);
    const gone = removed.data as {
      removed: { connector: { registrations: string[] } };
    };
    expect(gone.removed.connector.registrations).toEqual([hosted.id]);
    const left = await registered();
    expect(left).toContain(older.id);
    expect(left).not.toContain(hosted.id);
    expect(await heldBy(older.id)).toEqual(before);
    await owner.removeConnectorHost(hosted.hostId);
  });

  it("keeps its runs, its hold and its endpoints when its source's plugin is removed and the plugin's key holds no registration", async () => {
    const source = `older-${randomUUID().slice(0, 8)}`;
    const older = await olderRegistration(source, {
      revoked: true,
      holdsSource: true,
      busy: true,
    });
    const hosted = await connectorOn(server, "older-unregistered", {
      source,
      register: false,
    });
    const before = await heldBy(older.id);
    // The witness: the older registration holds a run, its hold and an endpoint.
    expect(before.runs).toEqual(["older run"]);
    expect(before.holdExpiresAt).not.toBeNull();
    expect(before.endpoints).toEqual([older.endpoint]);

    const removed = await owner.removePlugin(hosted.plugin);
    expect(removed.status, JSON.stringify(removed.error)).toBe(200);
    expect(await registered()).toContain(older.id);
    expect(await heldBy(older.id)).toEqual(before);
    await owner.removeConnectorHost(hosted.hostId);
  });

  it("answers 404 connector_not_found at the access token door, where a registration a host-minted key made answers 409 for want of a sign-in", async () => {
    const older = await olderRegistration(`older-${randomUUID().slice(0, 8)}`, {
      revoked: false,
    });
    const refused = await older.client.getConnectorAccessToken(older.id);
    expect(refused.status, JSON.stringify(refused.error)).toBe(404);
    expect(refused.error?.error.code).toBe("connector_not_found");

    // The witness: a registration under a host-minted key reaches the sign-in.
    const hosted = await connectorOn(server, "older-door");
    const reached = await hosted.client.getConnectorAccessToken(hosted.id);
    expect(reached.status, JSON.stringify(reached.error)).toBe(409);
    expect(reached.error?.error.code).toBe("connector_sign_in_not_declared");
    await owner.removePlugin(hosted.plugin);
    await owner.removeConnectorHost(hosted.hostId);
  });

  it("leaves its source to keys.manage once its key is revoked, and a source never used to keys.mint", async () => {
    const source = `older-${randomUUID().slice(0, 8)}`;
    await olderRegistration(source, { revoked: true });
    const minter = await owner.createKey({
      label: "mint only",
      source: `minter-${randomUUID().slice(0, 8)}`,
      permissions: ["keys.mint"],
    });
    expect(minter.status, JSON.stringify(minter.error)).toBe(201);
    const minting = new MarfaClient({
      baseUrl: server.apiUrl,
      apiKey: minter.data.key!,
    });
    const named = (name: string) =>
      minting.createKey({
        label: `${name} next`,
        source: name,
        permissions: [],
      });

    const refused = await named(source);
    expect(refused.status, JSON.stringify(refused.error)).toBe(403);
    expect(refused.error?.error.code).toBe("forbidden");
    expect(refused.error?.error.details?.required_scope).toBe("keys.manage");
    expect(refused.error?.error.details?.source).toBe(source);
    const unused = await named(`never-${randomUUID().slice(0, 8)}`);
    expect(unused.status, JSON.stringify(unused.error)).toBe(201);
    const allowed = await owner.createKey({
      label: `${source} next`,
      source,
      permissions: [],
    });
    expect(allowed.status, JSON.stringify(allowed.error)).toBe(201);
  });
});
