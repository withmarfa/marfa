import { randomUUID } from "node:crypto";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import {
  connectorKey,
  installed,
  mint,
  onTickets,
  type ConnectorPlugin,
  type MintedKey,
} from "../../utils/connector-plugin.js";
import type { MarfaItem } from "../../client/types.js";
import { itemsArchive, type ArchiveItem } from "../../utils/archive.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  stopFreshServers,
  type FreshServer,
} from "../../utils/fresh-server.js";
import {
  callTool,
  connectMcp,
  toolError,
  toolResult,
  type McpConnection,
} from "../../utils/mcp.js";

// A server of its own: an item is purged and restored under its id at the same version with other content, which only a restore makes, and a restore reaches the whole instance.

let server: FreshServer;
let admin: McpConnection;

beforeAll(async () => {
  server = await bootFreshServer("fingerprint-confirmations");
  admin = await connectMcp(
    server.apiUrl,
    server.workingKey,
    "2026-07-28",
    "/mcp/admin",
  );
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await admin?.close();
  await stopFreshServers();
}, 2 * FRESH_SERVER_TIMEOUT_MS);

function key(): MarfaClient {
  return new MarfaClient({ baseUrl: server.apiUrl, apiKey: server.workingKey });
}

function owner(): MarfaClient {
  return new MarfaClient({
    baseUrl: server.apiUrl,
    controlSocket: server.controlSocket,
  });
}

async function read(id: string, by = key()): Promise<MarfaItem> {
  let found = await by.rawRequest<{ item: MarfaItem }>(`/items/${id}`);
  if (found.status === 404) {
    found = await by.rawRequest<{ item: MarfaItem }>(
      `/items/${id}?state=trashed`,
    );
  }
  expect(found.status, JSON.stringify(found.error)).toBe(200);
  return found.data.item;
}

// A note at version 2, so a version number alone names it once it holds other content.
async function edited(body: string): Promise<MarfaItem> {
  const made = await key().createItem({
    type: "core.note",
    properties: { body },
  });
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  const changed = await key().updateItem(made.data.item.id, {
    version: 1,
    properties: { body: `${body}, edited` },
  });
  expect(changed.status, JSON.stringify(changed.error)).toBe(200);
  return changed.data.item;
}

async function trash(id: string, by = key()): Promise<void> {
  const done = await by.deleteItem(id);
  expect(done.status, JSON.stringify(done.error)).toBe(200);
}

// Purges the item and restores it under its id and version, in the state it was in, holding `body`.
async function swapped(
  item: MarfaItem,
  body: string,
  by = key(),
  field = "body",
): Promise<MarfaItem> {
  const state = (await read(item.id, by)).state;
  if (state !== "trashed") await trash(item.id, by);
  const purged = await by.purgeItem(item.id);
  expect(purged.status, JSON.stringify(purged.error)).toBe(200);
  const line = {
    id: item.id,
    type: item.type,
    source: item.source,
    source_id: item.source_id ?? undefined,
    properties: { ...item.properties, [field]: body },
    version: item.version,
    state,
    occurred_at: item.occurred_at,
    tier: item.tier,
  } as ArchiveItem;
  const restored = await owner().restoreArchive(itemsArchive([line]));
  expect(restored.status, JSON.stringify(restored.error)).toBe(200);
  const back = await read(item.id, by);
  expect(back.version).toBe(item.version);
  return back;
}

async function preview(id: string, by = key()): Promise<string> {
  const shown = await by.rawRequest<{ digest: string }>(
    "/items/trash-preview",
    { method: "POST", body: { ids: [id] } },
  );
  expect(shown.status, JSON.stringify(shown.error)).toBe(200);
  return shown.data.digest;
}

describe("a confirmation binds the content of each version it counts", () => {
  it("refuses a trash naming a preview's digest once an item it counts holds other content at the version the preview read, and takes one whose item holds what the preview read", async () => {
    const changed = await edited(`changed ${randomUUID()}`);
    const kept = await edited(`kept ${randomUUID()}`);
    const changedDigest = await preview(changed.id);
    const keptDigest = await preview(kept.id);

    const other = await swapped(changed, "other content at the same version");
    expect(other.fingerprint).not.toBe(changed.fingerprint);
    // The witness: an item put back with the content the preview read keeps its fingerprint, and its digest still holds.
    const same = await swapped(kept, String(kept.properties.body));
    expect(same.fingerprint).toBe(kept.fingerprint);
    const taken = await key().rawRequest("/items/trash", {
      method: "POST",
      body: { ids: [kept.id], digest: keptDigest },
    });
    expect(taken.status, JSON.stringify(taken.error)).toBe(200);

    const refused = await key().rawRequest<unknown>("/items/trash", {
      method: "POST",
      body: { ids: [changed.id], digest: changedDigest },
    });
    expect(refused.status).toBe(409);
    expect(JSON.stringify(refused.error)).toContain("trash_plan_changed");
    expect((await read(changed.id)).state).toBe("active");
  });

  it("refuses a marfa_delete confirmation once an item it would trash holds other content at the version the preview read", async () => {
    const changed = await edited(`changed ${randomUUID()}`);
    const kept = await edited(`kept ${randomUUID()}`);
    const changedPreview = toolResult(
      await callTool(admin, "marfa_delete", { ids: [changed.id] }),
    );
    const keptPreview = toolResult(
      await callTool(admin, "marfa_delete", { ids: [kept.id] }),
    );

    await swapped(changed, "other content at the same version");
    await swapped(kept, String(kept.properties.body));
    // The witness: the same confirmation over an item that holds what the preview read trashes it.
    const done = toolResult(
      await callTool(admin, "marfa_delete", {
        ids: [kept.id],
        confirm: keptPreview.confirm,
      }),
    );
    expect(done.total).toBe(1);
    expect((await read(kept.id)).state).toBe("trashed");

    const stale = toolError(
      await callTool(admin, "marfa_delete", {
        ids: [changed.id],
        confirm: changedPreview.confirm,
      }),
    );
    expect(stale.code).toBe("confirmation_stale");
    expect((await read(changed.id)).state).toBe("active");
  });

  it("refuses a marfa_purge confirmation once an item it would purge holds other content at the version the preview read", async () => {
    const changed = await edited(`changed ${randomUUID()}`);
    const kept = await edited(`kept ${randomUUID()}`);
    await trash(changed.id);
    await trash(kept.id);
    const changedPreview = toolResult(
      await callTool(admin, "marfa_purge", { ids: [changed.id] }),
    );
    const keptPreview = toolResult(
      await callTool(admin, "marfa_purge", { ids: [kept.id] }),
    );

    await swapped(changed, "other content at the same version");
    await swapped(kept, String(kept.properties.body));
    // The witness: the same confirmation over an item that holds what the preview read purges it.
    const done = toolResult(
      await callTool(admin, "marfa_purge", {
        ids: [kept.id],
        confirm: keptPreview.confirm,
      }),
    );
    expect(done.purged).toBe(1);

    const stale = toolError(
      await callTool(admin, "marfa_purge", {
        ids: [changed.id],
        confirm: changedPreview.confirm,
      }),
    );
    expect(stale.code).toBe("confirmation_stale");
    expect((await read(changed.id)).state).toBe("trashed");
  });
});

describe("a confirmation binds an item a key reaches only through its source map", () => {
  let plugin: ConnectorPlugin;
  let reach: MintedKey;

  beforeAll(async () => {
    const admin = await mint(
      server,
      `fingerprint-owner-${randomUUID()}`,
      ["schema.write", "connectors.manage", "items.purge", "keys.manage"],
      { "*": "write" },
    );
    plugin = await installed(admin.client);
    reach = await connectorKey(server, plugin);
    const saved = await admin.client.saveConnectorMapping(
      plugin.name,
      onTickets(plugin, 0),
    );
    expect(saved.status, JSON.stringify(saved.error)).toBe(200);
  }, FRESH_SERVER_TIMEOUT_MS);

  // A ticket at version 2 under the connector's source, which its key reads and writes by the mapping alone.
  async function ticket(body: string): Promise<MarfaItem> {
    const made = await reach.client.createItem({
      type: plugin.ticket,
      source_id: `t-${randomUUID()}`,
      properties: { title: body, reporter: "someone" },
    });
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    const changed = await reach.client.updateItem(made.data.item.id, {
      version: 1,
      properties: { title: `${body}, edited` },
    });
    expect(changed.status, JSON.stringify(changed.error)).toBe(200);
    return changed.data.item;
  }

  it("refuses a trash naming a preview's digest once such an item holds other content at the version the preview read, and counts it", async () => {
    const changed = await ticket(`changed ${randomUUID()}`);
    const kept = await ticket(`kept ${randomUUID()}`);
    // The witness: the key's type map does not read the type, and the preview counts the item.
    const unread = await reach.client.rawRequest<{ count: number }>(
      "/items/trash-preview",
      { method: "POST", body: { ids: [kept.id] } },
    );
    expect(unread.status, JSON.stringify(unread.error)).toBe(200);
    expect(unread.data.count).toBe(1);
    const changedDigest = await preview(changed.id, reach.client);
    const keptDigest = await preview(kept.id, reach.client);

    const other = await swapped(changed, "other", reach.client, "title");
    expect(other.fingerprint).not.toBe(changed.fingerprint);
    await swapped(kept, String(kept.properties.title), reach.client, "title");
    const taken = await reach.client.rawRequest("/items/trash", {
      method: "POST",
      body: { ids: [kept.id], digest: keptDigest },
    });
    expect(taken.status, JSON.stringify(taken.error)).toBe(200);

    const refused = await reach.client.rawRequest<unknown>("/items/trash", {
      method: "POST",
      body: { ids: [changed.id], digest: changedDigest },
    });
    expect(refused.status).toBe(409);
    expect(JSON.stringify(refused.error)).toContain("trash_plan_changed");
    expect((await read(changed.id, reach.client)).state).toBe("active");
  });

  it("refuses a marfa_delete confirmation once such an item holds other content at the version the preview read", async () => {
    const mcp = await connectMcp(server.apiUrl, reach.key);
    try {
      const changed = await ticket(`changed ${randomUUID()}`);
      const kept = await ticket(`kept ${randomUUID()}`);
      const changedPreview = toolResult(
        await callTool(mcp, "marfa_delete", { ids: [changed.id] }),
      );
      const keptPreview = toolResult(
        await callTool(mcp, "marfa_delete", { ids: [kept.id] }),
      );
      await swapped(changed, "other", reach.client, "title");
      await swapped(kept, String(kept.properties.title), reach.client, "title");
      const done = toolResult(
        await callTool(mcp, "marfa_delete", {
          ids: [kept.id],
          confirm: keptPreview.confirm,
        }),
      );
      expect(done.total).toBe(1);
      const stale = toolError(
        await callTool(mcp, "marfa_delete", {
          ids: [changed.id],
          confirm: changedPreview.confirm,
        }),
      );
      expect(stale.code).toBe("confirmation_stale");
      expect((await read(changed.id, reach.client)).state).toBe("active");
    } finally {
      await mcp.close();
    }
  });
});
