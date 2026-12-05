import { v7 as uuidv7 } from "uuid";
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import {
  connectorKey,
  fresh,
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

// `versions/copy-asked-connector`, `-authorized` and `-atomic`. A server of its
// own: a source allow-list and a failed commit reach every writer on an instance.
let server: FreshServer;
let owner: MarfaClient;
let ownerSource: string;

beforeAll(async () => {
  server = await bootFreshServer("conflicted-copy-asked-reach");
  ownerSource = `owner-${fresh()}`;
  owner = (
    await mint(
      server,
      ownerSource,
      ["schema.write", "connectors.manage", "keys.manage"],
      { "*": "write" },
    )
  ).client;
}, FRESH_SERVER_TIMEOUT_MS);

afterEach(async () => {
  await server.clearFault();
});

afterAll(async () => {
  await server?.stop();
}, FRESH_SERVER_TIMEOUT_MS);

interface Answer {
  status: number;
  body: Record<string, any>;
}

async function ask(
  as: MarfaClient,
  original: string,
  type: string,
  properties: Record<string, unknown>,
  id = uuidv7(),
): Promise<Answer> {
  const answer = await as.rawRequest<Record<string, any>>("/items", {
    method: "POST",
    body: { type, id, conflicted_copy_of: original, properties },
  });
  return {
    status: answer.status,
    body: (answer.ok ? answer.data : answer.error) as Record<string, any>,
  };
}

async function made(
  by: MarfaClient,
  type: string,
  properties: Record<string, unknown>,
) {
  const created = await by.createItem({ type, properties });
  expect(created.status, JSON.stringify(created.error)).toBe(201);
  return created.data.item;
}

describe("the right to write a conflicted copy a client asks for", () => {
  it("refuses a connector key a copy under the owner's source of a type its type map does not grant write on, whatever the mapping opens, and writes one where its type map grants it", async () => {
    const plugin = await installed(owner, (bundle) => {
      bundle.connector.kinds[0].direction = "both";
    });
    const key = await connectorKey(server, plugin);
    const theirs = await made(owner, plugin.ticket, {
      title: "the owner's ticket",
      reporter: "someone",
    });
    const properties = { title: "kept", reporter: "device" };

    const unread = await ask(key.client, theirs.id, plugin.ticket, properties);
    expect(unread.status).toBe(404);
    expect(unread.body.error.code).toBe("item_not_found");

    const saved = await owner.saveConnectorMapping(
      plugin.name,
      onTickets(plugin, 0, { owner_items: true }),
    );
    expect(saved.status, JSON.stringify(saved.error)).toBe(200);
    // The witness: the mapping lets the key edit the owner's ticket.
    const edited = await key.client.updateItem(theirs.id, {
      version: theirs.version,
      properties: { title: "edited by the connector" },
    });
    expect(edited.status, JSON.stringify(edited.error)).toBe(200);

    const refused = await ask(key.client, theirs.id, plugin.ticket, properties);
    expect(refused.status).toBe(403);
    expect(refused.body.error.code).toBe("type_not_permitted");

    const granted = await local(server).updateKey(key.id, {
      permissions: ["items.purge"],
      type_permissions: {
        [`${plugin.source}.*`]: "write",
        [plugin.ticket]: "write",
      },
      edge_permissions: { "*": "write" },
      metadata_permissions: { "*": "write" },
    });
    expect(granted.status, JSON.stringify(granted.error)).toBe(200);
    const written = await ask(key.client, theirs.id, plugin.ticket, properties);
    expect(written.status, JSON.stringify(written.body)).toBe(201);
    expect(written.body.item.source).toBe(ownerSource);

    const byOwner = await ask(owner, theirs.id, plugin.ticket, properties);
    expect(byOwner.status, JSON.stringify(byOwner.body)).toBe(201);
  });

  it("refuses a copy of a type whose source allow-list does not name the original's source 403 forbidden, as an update of the original into that type is", async () => {
    const type = `user.allowed${fresh()}`;
    const registered = await owner.registerType({
      id: type,
      fields: { title: { type: "string" } },
    } as never);
    expect(registered.status, JSON.stringify(registered.error)).toBe(201);
    const original = await made(owner, "core.note", { title: "a note" });
    const configured = await local(server).updateConfig({
      enforcement: {
        source_allowlist: { types: [type], sources: ["somewhere-else"] },
      },
    });
    expect(configured.status, JSON.stringify(configured.error)).toBe(200);
    try {
      const moved = await owner.updateItem(original.id, {
        version: original.version,
        type,
        retype: true,
      });
      expect(moved.status).toBe(403);
      const refused = await ask(owner, original.id, type, { title: "kept" });
      expect(refused.status).toBe(403);
      expect(refused.body.error.code).toBe("forbidden");
      expect(refused.body.error.details).toMatchObject({
        type,
        source: ownerSource,
        allowed: ["somewhere-else"],
      });
      expect(refused.body.error.details).toEqual(moved.error?.error.details);
      // The witness: a type the list does not name is written.
      const written = await ask(owner, original.id, "core.note", {
        title: "kept",
      });
      expect(written.status, JSON.stringify(written.body)).toBe(201);
    } finally {
      await local(server).updateConfig({ enforcement: {} });
    }
  });

  it("writes none of the copy, its tags, its edges or its link when the write fails, and all of them when the same request does not", async () => {
    const original = await made(owner, "core.note", { title: "linked" });
    const target = await made(owner, "core.note", { title: "target" });
    const edge = await owner.createEdge({
      from_id: original.id,
      to_id: target.id,
      edge_type: "references",
    });
    expect(edge.ok, JSON.stringify(edge.error)).toBe(true);
    const id = uuidv7();
    await server.setFault("fail:commit=item.create");
    const failed = await ask(
      owner,
      original.id,
      "core.note",
      { title: "x" },
      id,
    );
    expect(failed.status).toBeGreaterThanOrEqual(500);
    await server.clearFault();
    expect((await owner.getItem(id, "any")).status).toBe(404);
    const back = await owner.listItemBackrefs(original.id, {
      edge_type: "derived-from",
    });
    expect(back.data.data).toEqual([]);
    const into = await owner.listItemBackrefs(target.id, {
      edge_type: "references",
    });
    expect(into.data.data.map((held) => held.from_id)).toEqual([original.id]);

    const written = await ask(
      owner,
      original.id,
      "core.note",
      { title: "x" },
      id,
    );
    expect(written.status, JSON.stringify(written.body)).toBe(201);
    expect(written.body.metadata.tags).toEqual(["conflicted-copy"]);
    const linked = await owner.listItemBackrefs(original.id, {
      edge_type: "derived-from",
    });
    expect(linked.data.data.map((held) => held.from_id)).toEqual([id]);
    const copied = await owner.listItemBackrefs(target.id, {
      edge_type: "references",
    });
    expect(copied.data.data.map((held) => held.from_id).sort()).toEqual(
      [original.id, id].sort(),
    );
  });
});
