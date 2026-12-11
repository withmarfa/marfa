import { randomUUID } from "node:crypto";
import { v7 as uuidv7 } from "uuid";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { ApiResponse } from "../../client/types.js";
import {
  type ConnectorPlugin,
  type MintedKey,
  fresh,
  hostMinted,
  installed,
  local,
  mint,
  onTickets,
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

async function updated(
  by: MarfaClient,
  id: string,
  fields: Record<string, unknown>,
): Promise<number> {
  const read = await owner.getItem(id);
  expect(read.status, JSON.stringify(read.error)).toBe(200);
  const written = await by.updateItem(id, {
    ...fields,
    version: read.data.item.version,
  });
  expect(written.status, JSON.stringify(written.error)).toBe(200);
  return written.data.item.version;
}

async function askedCopy(by: MarfaClient, of: string): Promise<string> {
  const id = uuidv7();
  const asked = await by.rawRequest<{ item: { id: string } }>("/items", {
    method: "POST",
    body: {
      id,
      type: plugin.issue,
      conflicted_copy_of: of,
      properties: { title: "a copy", body: `the copy's text ${fresh()}` },
    },
  });
  expect(asked.status, JSON.stringify(asked.error)).toBe(201);
  return asked.data.item.id;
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

  it("refuses a purge of a conflicted copy under its source 403 forbidden naming items.purge, whoever wrote the copy, where the owner purges it", async () => {
    const original = await issue(own, { body: "the connector's text" });
    await updated(own, original.id, { properties: { body: "newer text" } });
    const resolved = await owner.rawRequest<{
      conflict_resolution?: { conflicted_copy_id?: string };
    }>(`/items/${original.id}?conflict=auto`, {
      method: "PATCH",
      body: {
        properties: { body: `the person's text ${fresh()}` },
        version: original.version,
      },
    });
    expect(resolved.status, JSON.stringify(resolved.error)).toBe(200);
    const resolution = resolved.data.conflict_resolution?.conflicted_copy_id;
    expect(resolution).toBeTruthy();
    const untouched = await issue(own, { body: "the connector's text" });
    const copies = [
      resolution!,
      await askedCopy(owner, untouched.id),
      await askedCopy(own, untouched.id),
    ];
    for (const id of copies) {
      const copy = await owner.getItem(id);
      expect(copy.data.item.source).toBe(plugin.source);
      expect((await own.deleteItem(id)).status, id).toBe(200);
      refusedWithoutPurge(await own.purgeItem(id));
      expect(await stateOf(id), id).toBe("trashed");
    }

    // Witness: each copy is in the bin and the owner purges it, as the key
    // purges the original no one else wrote. The original the owner's write
    // reached is the owner's to purge.
    for (const id of copies) {
      expect((await owner.purgeItem(id)).status, id).toBe(200);
      expect(await stateOf(id), id).toBeNull();
    }
    expect((await own.deleteItem(untouched.id)).status).toBe(200);
    expect((await own.purgeItem(untouched.id)).status).toBe(200);
    expect(await stateOf(untouched.id)).toBeNull();
    expect((await own.deleteItem(original.id)).status).toBe(200);
    refusedWithoutPurge(await own.purgeItem(original.id));
    expect((await owner.purgeItem(original.id)).status).toBe(200);
  });

  it("refuses a purge of its own item another writer wrote a version of 403 forbidden naming items.purge, after its own writes too, where the owner purges it", async () => {
    const edited = await issue(own, { body: "the connector's text" });
    await updated(owner, edited.id, {
      tier: "library",
      properties: { body: `the person's text ${fresh()}` },
    });
    await updated(own, edited.id, { properties: { body: "locked" } });
    expect((await own.deleteItem(edited.id)).status).toBe(200);
    refusedWithoutPurge(await own.purgeItem(edited.id));
    expect(await stateOf(edited.id)).toBe("trashed");

    // Witness: an item whose every version the key wrote is purgeable by it.
    const mine = await issue(own, { body: "the connector's text" });
    await updated(own, mine.id, { properties: { body: "locked" } });
    expect((await own.deleteItem(mine.id)).status).toBe(200);
    expect((await own.purgeItem(mine.id)).status).toBe(200);
    expect(await stateOf(mine.id)).toBeNull();

    expect((await owner.purgeItem(edited.id)).status).toBe(200);
    expect(await stateOf(edited.id)).toBeNull();
  });

  it("refuses a purge of its own item a person restored from the bin 403 forbidden naming items.purge, through the restore door and a bulk action, where its own restore leaves it purgeable and the owner purges it", async ({
    signal,
  }) => {
    const restoredByJob = async (by: MarfaClient): Promise<string> => {
      const tag = `restore-job-${fresh()}`;
      const made = await own.createItem({
        type: plugin.issue,
        properties: { title: "an issue a job restores" },
        tags: [tag],
      });
      expect(made.status, JSON.stringify(made.error)).toBe(201);
      const id = made.data.item.id;
      expect((await own.deleteItem(id)).status).toBe(200);
      const job = await by.bulkAction({
        action: "transition",
        state: "active",
        filter: { tags: [tag], state: "trashed" },
      });
      expect(job.status, JSON.stringify(job.error)).toBe(202);
      const done = await by.pollBulkActionToTerminal(
        (job.data as { id: string }).id,
        signal,
      );
      expect(done.status).toBe("completed");
      return id;
    };

    // Witness: the key's own restore, by either door, leaves the item its own.
    const mine = await issue(own);
    expect((await own.deleteItem(mine.id)).status).toBe(200);
    expect((await own.restoreItem(mine.id)).status).toBe(200);
    const mineByJob = await restoredByJob(own);
    for (const id of [mine.id, mineByJob]) {
      expect(await stateOf(id), id).toBe("active");
      expect((await own.deleteItem(id)).status, id).toBe(200);
      expect((await own.purgeItem(id)).status, id).toBe(200);
      expect(await stateOf(id), id).toBeNull();
    }

    const restored = await issue(own);
    expect((await own.deleteItem(restored.id)).status).toBe(200);
    const back = await owner.restoreItem(restored.id);
    expect(back.status, JSON.stringify(back.error)).toBe(200);
    const byJob = await restoredByJob(owner);

    for (const id of [restored.id, byJob]) {
      expect(await stateOf(id), id).toBe("active");
      expect((await own.deleteItem(id)).status, id).toBe(200);
      refusedWithoutPurge(await own.purgeItem(id));
      expect(await stateOf(id), id).toBe("trashed");
      expect((await owner.purgeItem(id)).status, id).toBe(200);
    }
  });

  it("refuses a purge of its own item a person archived and unarchived 403 forbidden naming items.purge, where its own archive and unarchive leave it purgeable and the owner purges it", async () => {
    const archivedAndBack = async (by: MarfaClient) => {
      const item = await issue(own);
      for (const state of ["archived", "active"]) {
        const moved = await by.transitionItem(item.id, state);
        expect(moved.status, JSON.stringify(moved.error)).toBe(200);
      }
      expect((await own.deleteItem(item.id)).status).toBe(200);
      return item.id;
    };

    // Witness: the key's own archive and unarchive leave the item its connector's alone.
    const mine = await archivedAndBack(own);
    expect((await own.purgeItem(mine)).status).toBe(200);
    expect(await stateOf(mine)).toBeNull();

    const theirs = await archivedAndBack(owner);
    refusedWithoutPurge(await own.purgeItem(theirs));
    expect(await stateOf(theirs)).toBe("trashed");
    expect((await owner.purgeItem(theirs)).status).toBe(200);
  });

  it("refuses a purge of its own item a person moved to the bin 403 forbidden naming items.purge, where its own move to the bin leaves it purgeable and the owner purges it", async () => {
    // Witness: the key's own trash, by either door, leaves the item its own.
    const mine = await issue(own);
    const mineTrashed = await issue(own);
    expect((await own.deleteItem(mine.id)).status).toBe(200);
    const ownTrash = await own.trashItems([mineTrashed.id]);
    expect(ownTrash.status, JSON.stringify(ownTrash.error)).toBe(200);
    for (const { id } of [mine, mineTrashed]) {
      expect(await stateOf(id), id).toBe("trashed");
      expect((await own.purgeItem(id)).status, id).toBe(200);
      expect(await stateOf(id), id).toBeNull();
    }

    const deleted = await issue(own);
    const trashed = await issue(own);
    expect((await owner.deleteItem(deleted.id)).status).toBe(200);
    const trash = await owner.trashItems([trashed.id]);
    expect(trash.status, JSON.stringify(trash.error)).toBe(200);
    for (const { id } of [deleted, trashed]) {
      refusedWithoutPurge(await own.purgeItem(id));
      expect(await stateOf(id), id).toBe("trashed");
      expect((await owner.purgeItem(id)).status, id).toBe(200);
    }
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

  it("leaves its own part another writer wrote a version of in the bin when it purges the item, and takes the part only it wrote", async () => {
    const hostWithOwnPart = async (editedByOwner: boolean) => {
      const host = await issue(own);
      const part = await own.createItem({
        type: plugin.comment,
        properties: { title: "the connector's comment" },
      });
      expect(part.status, JSON.stringify(part.error)).toBe(201);
      if (editedByOwner) {
        await updated(owner, part.data.item.id, {
          properties: { title: `the person's comment ${fresh()}` },
        });
      }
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

    // Witness: a part only the key wrote goes with the item.
    const witness = await hostWithOwnPart(false);
    expect((await own.purgeItem(witness.host)).status).toBe(200);
    expect(await stateOf(witness.part)).toBeNull();

    const held = await hostWithOwnPart(true);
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

  it("answers its purge sent again under one Idempotency-Key from the record, on a type it reaches only through its mapping", async () => {
    const mapped = await installed(owner);
    const mappedKey = await hostMinted(server, mapped);
    const saved = await owner.saveConnectorMapping(
      mapped.name,
      onTickets(mapped, 0),
    );
    expect(saved.status, JSON.stringify(saved.error)).toBe(200);
    const ticket = await mappedKey.client.createItem({
      type: mapped.ticket,
      properties: { title: "a ticket", reporter: "tracker" },
    });
    expect(ticket.status, JSON.stringify(ticket.error)).toBe(201);
    const id = ticket.data.item.id;
    expect(ticket.data.item.source).toBe(mapped.source);
    expect((await mappedKey.client.deleteItem(id)).status).toBe(200);

    const idempotencyKey = `purge-mapped-${randomUUID()}`;
    const first = await mappedKey.client.purgeItem(id, { idempotencyKey });
    expect(first.status, JSON.stringify(first.error)).toBe(200);
    expect(first.headers.get("idempotency-replayed")).toBeNull();
    const again = await mappedKey.client.purgeItem(id, { idempotencyKey });
    expect(again.status, JSON.stringify(again.error)).toBe(200);
    expect(again.headers.get("idempotency-replayed")).toBe("true");
    expect(again.data).toEqual(first.data);
  });

  it("refuses a purge of its own item a person tagged 403 forbidden naming items.purge, where its own tag leaves it purgeable and the owner purges it", async () => {
    // Witness: the key's own tag leaves the item its connector's alone.
    const mine = await issue(own);
    const ownTag = await own.addTags(mine.id, ["synced"]);
    expect(ownTag.status, JSON.stringify(ownTag.error)).toBe(200);
    expect((await own.deleteItem(mine.id)).status).toBe(200);
    expect((await own.purgeItem(mine.id)).status).toBe(200);
    expect(await stateOf(mine.id)).toBeNull();

    const tagged = await issue(own);
    const theirTag = await owner.addTags(tagged.id, [`kept-${fresh()}`]);
    expect(theirTag.status, JSON.stringify(theirTag.error)).toBe(200);
    expect((await own.deleteItem(tagged.id)).status).toBe(200);
    refusedWithoutPurge(await own.purgeItem(tagged.id));
    expect(await stateOf(tagged.id)).toBe("trashed");
    expect((await owner.purgeItem(tagged.id)).status).toBe(200);
  });

  it("refuses a purge of its own item another app wrote extension data on 403 forbidden naming items.purge, where its own extension data leaves it purgeable and the owner purges it", async () => {
    const namespace = `purge-${fresh()}.notes`;
    const app = await mint(
      server,
      `purge-app-${fresh()}`,
      [],
      { [plugin.issue]: "write" },
      { extension_permissions: { [namespace]: "write" } },
    );

    // Witness: the key's own extension data leaves the item its connector's alone.
    const mine = await issue(own);
    const grant = await local(server).updateKey(key.id, {
      extension_permissions: { [namespace]: "write" },
    });
    expect(grant.status, JSON.stringify(grant.error)).toBe(200);
    try {
      const ownData = await own.setItemExtension(mine.id, namespace, {
        synced: true,
      });
      expect(ownData.status, JSON.stringify(ownData.error)).toBe(200);
    } finally {
      const ungrant = await local(server).updateKey(key.id, {
        extension_permissions: {},
      });
      expect(ungrant.status, JSON.stringify(ungrant.error)).toBe(200);
    }
    expect((await own.deleteItem(mine.id)).status).toBe(200);
    expect((await own.purgeItem(mine.id)).status).toBe(200);
    expect(await stateOf(mine.id)).toBeNull();

    const annotated = await issue(own);
    const theirData = await app.client.setItemExtension(
      annotated.id,
      namespace,
      { note: `the app's note ${fresh()}` },
    );
    expect(theirData.status, JSON.stringify(theirData.error)).toBe(200);
    expect((await own.deleteItem(annotated.id)).status).toBe(200);
    refusedWithoutPurge(await own.purgeItem(annotated.id));
    expect(await stateOf(annotated.id)).toBe("trashed");
    expect((await owner.purgeItem(annotated.id)).status).toBe(200);
  });

  it("refuses a purge of its own item a person wrote a table row on 403 forbidden naming items.purge, where its own rows leave it purgeable and the owner purges it", async () => {
    const tabled = await installed(owner, (bundle, made) => {
      const issueType = bundle.types.find(
        (type: { id: string }) => type.id === made.issue,
      );
      issueType.tables = { log: { columns: { line: { type: "string" } } } };
    });
    const tracker = (await hostMinted(server, tabled)).client;
    const tabledIssue = async () => {
      const made = await tracker.createItem({
        type: tabled.issue,
        properties: { title: "an issue with a log" },
      });
      expect(made.status, JSON.stringify(made.error)).toBe(201);
      const id = made.data.item.id;
      const ownRow = await tracker.writeRows(id, "log", {
        operations: [{ op: "put", values: { line: "synced" } }],
      });
      expect(ownRow.status, JSON.stringify(ownRow.error)).toBe(200);
      return id;
    };

    // Witness: the key's own rows leave the item its connector's alone.
    const mine = await tabledIssue();
    expect((await tracker.deleteItem(mine)).status).toBe(200);
    expect((await tracker.purgeItem(mine)).status).toBe(200);
    expect(await stateOf(mine)).toBeNull();

    const logged = await tabledIssue();
    const theirRow = await owner.writeRows(logged, "log", {
      operations: [
        { op: "put", values: { line: `the person's line ${fresh()}` } },
      ],
    });
    expect(theirRow.status, JSON.stringify(theirRow.error)).toBe(200);
    expect((await tracker.deleteItem(logged)).status).toBe(200);
    refusedWithoutPurge(await tracker.purgeItem(logged));
    expect(await stateOf(logged)).toBe("trashed");
    expect((await owner.purgeItem(logged)).status).toBe(200);
  });

  // Last: its host mints again, which revokes the key the tests above use.
  it("purges an item only keys holding its source wrote, the key its host minted before included", async () => {
    const mine = await issue(own, { body: `older key's text ${fresh()}` });
    await updated(own, mine.id, { properties: { body: "locked" } });
    const minted = await key.host.mintConnectorKey(plugin.name);
    expect(minted.status, JSON.stringify(minted.error)).toBe(201);
    key = {
      ...key,
      id: minted.data.key_id,
      key: minted.data.key,
      client: new MarfaClient({
        baseUrl: server.apiUrl,
        apiKey: minted.data.key,
      }),
    };
    own = key.client;

    expect((await own.deleteItem(mine.id)).status).toBe(200);
    const purged = await own.purgeItem(mine.id);
    expect(purged.status, JSON.stringify(purged.error)).toBe(200);
    expect(await stateOf(mine.id)).toBeNull();
  });
});
