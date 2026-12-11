import { randomUUID } from "node:crypto";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import type { MarfaClient } from "../../client/api.js";
import type { ApiResponse } from "../../client/types.js";
import {
  type ConnectorPlugin,
  type MintedKey,
  fresh,
  hostMinted,
  installed,
  local,
  mint,
} from "../../utils/connector-plugin.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";

// `plugins/trash-own-source`, `plugins/purge-*`. Boots a server of its own: a
// plugin's connector key is minted only by a connector host the instance links.
let server: FreshServer;
let owner: MarfaClient;
let plugin: ConnectorPlugin;
let key: MintedKey;
let own: MarfaClient;

beforeAll(async () => {
  server = await bootFreshServer("connector-purge");
  owner = (
    await mint(
      server,
      `purge-owner-${fresh()}`,
      [
        "schema.write",
        "connectors.manage",
        "items.purge",
        "keys.manage",
        "audit.read",
      ],
      { "*": "write" },
    )
  ).client;
  plugin = await installed(owner);
  key = await hostMinted(server, plugin);
  own = key.client;
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server?.stop();
}, FRESH_SERVER_TIMEOUT_MS);

async function issue(
  by: MarfaClient,
  properties: Record<string, unknown> = {},
): Promise<{ id: string; version: number }> {
  const made = await by.createItem({
    type: plugin.issue,
    properties: { title: "an issue", ...properties },
  });
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  return made.data.item;
}

async function stateOf(id: string): Promise<string | null> {
  const read = await owner.getItem(id, "any");
  if (read.status === 404) return null;
  expect(read.status, JSON.stringify(read.error)).toBe(200);
  return read.data.item.state;
}

function refusedWithoutPurge(answer: ApiResponse<unknown>) {
  expect(answer.status, JSON.stringify(answer.data)).toBe(403);
  expect(answer.error?.error.code).toBe("forbidden");
  expect(answer.error?.error.details?.required_scope).toBe("items.purge");
}

describe("a plugin's connector key removing its own items", () => {
  it("holds no permission, trashes its own items through every trash door, and purges them from the bin", async () => {
    const keys = await owner.listKeys();
    expect(keys.status, JSON.stringify(keys.error)).toBe(200);
    expect(keys.data.data.find((k) => k.id === key.id)?.permissions).toEqual(
      [],
    );

    const deleted = await issue(own);
    const trashed = await issue(own);
    const named = await issue(own);
    expect((await own.deleteItem(deleted.id)).status).toBe(200);
    const trash = await own.trashItems([trashed.id]);
    expect(trash.status, JSON.stringify(trash.error)).toBe(200);
    const trashNamed = await own.trashNamedItems([{ id: named.id }]);
    expect(trashNamed.status, JSON.stringify(trashNamed.error)).toBe(200);

    for (const { id } of [deleted, trashed, named]) {
      expect(await stateOf(id), id).toBe("trashed");
      const purged = await own.purgeItem(id);
      expect(purged.status, JSON.stringify(purged.error)).toBe(200);
      expect(await stateOf(id), id).toBeNull();
    }
  });

  it("removes the text its earlier versions held when it purges the item", async () => {
    const withdrawn = `withdrawn text ${fresh()}`;
    const made = await issue(own, { body: withdrawn });
    const cleared = await own.updateItem(made.id, {
      properties: { body: "locked" },
      version: made.version,
    });
    expect(cleared.status, JSON.stringify(cleared.error)).toBe(200);

    // Witness: the cleared text is still readable in the item's history.
    const before = await owner.getVersions(made.id);
    expect(before.status, JSON.stringify(before.error)).toBe(200);
    expect(JSON.stringify(before.data.data)).toContain(withdrawn);

    expect((await own.deleteItem(made.id)).status).toBe(200);
    const purged = await own.purgeItem(made.id);
    expect(purged.status, JSON.stringify(purged.error)).toBe(200);

    for (const by of [owner, own]) {
      const after = await by.getVersions(made.id);
      expect(after.status).toBe(404);
      expect(JSON.stringify(after.data)).not.toContain(withdrawn);
    }
    expect((await owner.getItem(made.id, "any")).status).toBe(404);
  });

  it("refuses a purge of an item under another source, of one it cannot read and of an ID no item holds, 403 forbidden naming items.purge", async () => {
    const theirs = await issue(owner);
    const theirNote = await owner.createItem({
      type: "core.note",
      properties: { title: "the owner's note" },
    });
    expect(theirNote.status, JSON.stringify(theirNote.error)).toBe(201);
    const mine = await issue(own);
    for (const id of [theirs.id, theirNote.data.item.id]) {
      expect((await owner.deleteItem(id)).status).toBe(200);
    }
    expect((await own.deleteItem(mine.id)).status).toBe(200);

    refusedWithoutPurge(await own.purgeItem(theirs.id));
    refusedWithoutPurge(await own.purgeItem(theirNote.data.item.id));
    expect(await stateOf(theirs.id)).toBe("trashed");
    expect(await stateOf(theirNote.data.item.id)).toBe("trashed");

    // Witness: the same key purges its own item, and then that ID holds none.
    expect((await own.purgeItem(mine.id)).status).toBe(200);
    refusedWithoutPurge(await own.purgeItem(mine.id));
  });

  it("refuses a purge of its own item of a type it may only read 403 type_not_permitted, and purges it once it may write the type", async () => {
    const mine = await issue(own);
    expect((await own.deleteItem(mine.id)).status).toBe(200);
    const reads = await local(server).updateKey(key.id, {
      type_permissions: { [plugin.issue]: "read", [plugin.comment]: "write" },
    });
    expect(reads.status, JSON.stringify(reads.error)).toBe(200);
    try {
      const refused = await own.purgeItem(mine.id);
      expect(refused.status, JSON.stringify(refused.data)).toBe(403);
      expect(refused.error?.error.code).toBe("type_not_permitted");
      expect(await stateOf(mine.id)).toBe("trashed");
    } finally {
      const writes = await local(server).updateKey(key.id, {
        type_permissions: {
          [plugin.issue]: "write",
          [plugin.comment]: "write",
        },
      });
      expect(writes.status, JSON.stringify(writes.error)).toBe(200);
    }
    expect((await own.purgeItem(mine.id)).status).toBe(200);
    expect(await stateOf(mine.id)).toBeNull();
  });

  it("refuses a purge of its own item outside the bin 400 invalid_transition, and purges it from the bin", async () => {
    const mine = await issue(own);
    const refused = await own.purgeItem(mine.id);
    expect(refused.status, JSON.stringify(refused.data)).toBe(400);
    expect(refused.error?.error.code).toBe("invalid_transition");
    expect(await stateOf(mine.id)).toBe("active");

    expect((await own.deleteItem(mine.id)).status).toBe(200);
    expect((await own.purgeItem(mine.id)).status).toBe(200);
    expect(await stateOf(mine.id)).toBeNull();
  });

  it("leaves the owner's part of its item in the bin when it purges the item, where it takes the part while it holds items.purge", async () => {
    const hostWithPart = async () => {
      const host = await issue(own);
      const part = await owner.createItem({
        type: plugin.comment,
        properties: { title: "the owner's comment" },
      });
      expect(part.status, JSON.stringify(part.error)).toBe(201);
      const edge = await owner.createEdge({
        from_id: part.data.item.id,
        to_id: host.id,
        edge_type: "comments-on",
      });
      expect(edge.status, JSON.stringify(edge.error)).toBe(201);
      expect((await own.deleteItem(host.id)).status).toBe(200);
      expect(await stateOf(part.data.item.id)).toBe("trashed");
      return { host: host.id, part: part.data.item.id };
    };

    // Witness: the key writes the part's type, so while it holds items.purge
    // its purge takes the part (`plugins/reach-cascade`).
    const witness = await hostWithPart();
    const grant = await local(server).updateKey(key.id, {
      permissions: ["items.purge"],
    });
    expect(grant.status, JSON.stringify(grant.error)).toBe(200);
    try {
      expect((await own.purgeItem(witness.host)).status).toBe(200);
    } finally {
      const ungrant = await local(server).updateKey(key.id, {
        permissions: [],
      });
      expect(ungrant.status, JSON.stringify(ungrant.error)).toBe(200);
    }
    expect(await stateOf(witness.part)).toBeNull();

    const held = await hostWithPart();
    expect((await own.purgeItem(held.host)).status).toBe(200);
    expect(await stateOf(held.host)).toBeNull();
    expect(await stateOf(held.part)).toBe("trashed");
  });

  it("records its purge as an item.purge audit entry naming its key", async () => {
    const mine = await issue(own);
    expect((await own.deleteItem(mine.id)).status).toBe(200);
    expect((await own.purgeItem(mine.id)).status).toBe(200);
    const page = await owner.listAudit({
      action: "item.purge",
      resource_id: mine.id,
    });
    expect(page.status, JSON.stringify(page.error)).toBe(200);
    expect(page.data.data).toHaveLength(1);
    expect(page.data.data[0]).toMatchObject({
      action: "item.purge",
      resource_type: "item",
      resource_id: mine.id,
      key_id: key.id,
    });
  });

  it("answers its purge sent again under one Idempotency-Key from the record", async () => {
    const mine = await issue(own);
    expect((await own.deleteItem(mine.id)).status).toBe(200);
    const idempotencyKey = `purge-${randomUUID()}`;
    const first = await own.purgeItem(mine.id, { idempotencyKey });
    expect(first.status, JSON.stringify(first.error)).toBe(200);
    expect(first.headers.get("idempotency-replayed")).toBeNull();
    const again = await own.purgeItem(mine.id, { idempotencyKey });
    expect(again.status, JSON.stringify(again.error)).toBe(200);
    expect(again.headers.get("idempotency-replayed")).toBe("true");
    expect(again.data).toEqual(first.data);
  });
});
