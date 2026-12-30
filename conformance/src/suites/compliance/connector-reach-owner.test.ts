import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest";
import { v7 as uuidv7 } from "uuid";
import { MarfaClient } from "../../client/api.js";
import type { ApiResponse } from "../../client/types.js";
import {
  type ArchiveItem,
  archiveLines,
  editLineFile,
  itemsArchive,
} from "../../utils/archive.js";
import {
  type ConnectorPlugin,
  type MintedKey,
  connectorBundle,
  connectorKey,
  fresh,
  installed,
  local,
  mint,
  onTickets,
  paths,
  ticketType,
} from "../../utils/connector-plugin.js";
import {
  approvedApp,
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { collectUntil, withStreamAtCursor } from "../../utils/stream.js";

// `plugins/reach-owner-*`, `plugins/reach-cells`, `plugins/mapping-owner-items-*`
let server: FreshServer;
let destination: FreshServer;
let owner: MarfaClient;
let ownerSource: string;

beforeAll(async () => {
  server = await bootFreshServer("connector-reach-owner");
  destination = await bootFreshServer("connector-reach-owner-restore");
  ownerSource = `owner-${fresh()}`;
  owner = (
    await mint(
      server,
      ownerSource,
      [
        "schema.write",
        "connectors.manage",
        "items.purge",
        "keys.manage",
        "backups.manage",
      ],
      { "*": "write" },
    )
  ).client;
}, FRESH_SERVER_TIMEOUT_MS);

afterEach(async () => {
  await server.clearFault();
});

afterAll(async () => {
  await server?.stop();
  await destination?.stop();
}, FRESH_SERVER_TIMEOUT_MS);

interface Synced {
  plugin: ConnectorPlugin;
  key: MintedKey;
  /** Saves the issue kind onto `target`, at the mapping's next version. */
  choose: (entry: Record<string, unknown>) => Promise<void>;
}

async function synced(
  target?: string,
  shape: (bundle: Record<string, any>) => void = () => {},
): Promise<Synced> {
  const plugin = await installed(owner, (bundle) => {
    bundle.connector.kinds[0].direction = "both";
    shape(bundle);
  });
  const key = await connectorKey(server, plugin);
  let version = 0;
  const choose = async (entry: Record<string, unknown>) => {
    const saved = await owner.saveConnectorMapping(
      plugin.name,
      onTickets(plugin, version, {
        ...(target !== undefined && { target_type: target }),
        ...entry,
      }),
    );
    expect(saved.status, JSON.stringify(saved.error)).toBe(200);
    version += 1;
  };
  await choose({});
  return { plugin, key, choose };
}

async function made(
  by: MarfaClient,
  type: string,
  fields: Record<string, unknown> = {},
) {
  const created = await by.createItem({
    type,
    properties: { title: "a ticket", reporter: "someone" },
    ...fields,
  });
  expect(created.status, JSON.stringify(created.error)).toBe(201);
  return created.data.item;
}

async function version(id: string): Promise<number> {
  return (await owner.getItem(id, "any")).data.item.version;
}

async function patch(by: MarfaClient, id: string, title = "patched") {
  return by.updateItem(id, {
    version: await version(id),
    properties: { title },
  });
}

function unreached(answer: ApiResponse<unknown>, door: string) {
  expect(answer.ok, `${door}: ${JSON.stringify(answer.data)}`).toBe(false);
  expect([403, 404], `${door}: ${String(answer.status)}`).toContain(
    answer.status,
  );
}

async function closedTo(by: MarfaClient, id: string) {
  unreached(await by.getItem(id), "read");
  unreached(await patch(by, id), "patch");
  unreached(await by.addTags(id, ["reached"]), "tag");
  unreached(await by.deleteItem(id), "trash");
}

async function listed(by: MarfaClient, type: string): Promise<string[]> {
  const page = await by.listItems({ type, limit: 100 });
  expect(page.status, JSON.stringify(page.error)).toBe(200);
  return page.data.data.map((item) => item.id).sort();
}

async function app(type: string): Promise<MarfaClient> {
  const approved = await approvedApp(server, [`${type}:read`, `${type}:write`]);
  return new MarfaClient({ baseUrl: server.apiUrl, apiKey: approved.token });
}

describe("the choice that the owner's own items sync with a two-way connector", () => {
  it("reaches none of the owner's items until the owner turns the choice on", async () => {
    const { plugin, key, choose } = await synced();
    const mapping = await owner.getConnectorMapping(plugin.name);
    expect(mapping.data.kinds.issue?.owner_items).toBe(false);
    const theirs = await made(owner, plugin.ticket);
    const mine = await made(key.client, plugin.ticket);

    await closedTo(key.client, theirs.id);
    expect(await listed(key.client, plugin.ticket)).toEqual([mine.id]);

    await choose({ owner_items: true });
    expect((await key.client.getItem(theirs.id)).status).toBe(200);
    expect(await listed(key.client, plugin.ticket)).toEqual(
      [mine.id, theirs.id].sort(),
    );
  });

  it("reads, lists, streams, writes and purges the owner's items once the choice is on, whatever key, app or import wrote them", async (context) => {
    const { plugin, key, choose } = await synced();
    const own = key.client;
    const byKey = await made(owner, plugin.ticket);
    const byApp = await made(await app(plugin.ticket), plugin.ticket);
    expect(byApp.source).toMatch(/^oauth:/);
    const byImport = await made(owner, plugin.ticket, {
      source: `import:${plugin.ticket}/old`,
      source_id: fresh(),
    });
    const sourceless = uuidv7();
    const restored = await local(server).restoreArchive(
      itemsArchive([
        {
          id: sourceless,
          type: plugin.ticket,
          properties: { title: "no source", reporter: "someone" },
        },
      ] as unknown as ArchiveItem[]),
    );
    expect(restored.status, JSON.stringify(restored.error)).toBe(200);
    const unnamed = (await owner.getItem(sourceless)).data.item;
    expect(unnamed.source).toBe("unknown");
    const theirs = [byKey, byApp, byImport, unnamed];
    await choose({ owner_items: true });

    expect(await listed(own, plugin.ticket)).toEqual(
      theirs.map((item) => item.id).sort(),
    );
    const looked = await own.lookupItems({
      type: plugin.ticket,
      ids: theirs.map((item) => item.id),
    });
    expect(looked.data.data).toHaveLength(theirs.length);
    const registered = await own.registerConnector({ name: `own ${fresh()}` });
    expect(registered.status, JSON.stringify(registered.error)).toBe(201);
    const process = `run-${fresh()}`;
    await own.takeConnectorHold(registered.data.id, process);
    const agreed = await own.writeConnectorAgreements(registered.data.id, {
      process,
      set: theirs.map((item) => ({
        item_id: item.id,
        waiting: false,
        record: {},
      })),
    });
    expect(agreed.data, JSON.stringify(agreed.error)).toMatchObject({
      written: theirs.length,
    });

    await withStreamAtCursor(
      server.apiUrl,
      key.key,
      { signal: context.signal },
      async (stream) => {
        expect((await patch(owner, byApp.id, "by the owner")).status).toBe(200);
        const seen = await collectUntil(
          stream,
          (events) =>
            events.some(
              (event) =>
                event.event === "item.updated" &&
                (event.data as { item: { id: string } }).item.id === byApp.id,
            ),
          "the owner's update",
          context.signal,
        );
        expect(seen.events.length).toBeGreaterThan(0);
      },
    );

    for (const item of theirs) {
      const patched = await patch(own, item.id);
      expect(patched.status, JSON.stringify(patched.error)).toBe(200);
      const tagged = await own.addTags(item.id, ["synced"]);
      expect(tagged.status, JSON.stringify(tagged.error)).toBe(200);
      const rows = await own.writeRows(item.id, "log", {
        operations: [{ op: "put", values: { line: "synced" } }],
      });
      expect(rows.status, JSON.stringify(rows.error)).toBe(200);
      const trashed = await own.deleteItem(item.id);
      expect(trashed.status, JSON.stringify(trashed.error)).toBe(200);
      const restored = await own.restoreItem(item.id);
      expect(restored.status, JSON.stringify(restored.error)).toBe(200);
      expect((await own.deleteItem(item.id)).status).toBe(200);
      const purged = await own.purgeItem(item.id);
      expect(purged.status, JSON.stringify(purged.error)).toBe(200);
      expect((await owner.getItem(item.id, "any")).status).toBe(404);
    }
  });

  it("looks up none of the tombstones the owner's items leave with the choice on, where the lookup found the items", async () => {
    const { plugin, key, choose } = await synced();
    await choose({ owner_items: true });
    const theirs = await made(owner, plugin.ticket, { source_id: fresh() });
    const named = {
      type: plugin.ticket,
      source: theirs.source!,
      source_ids: [theirs.source_id!],
    };
    const before = await key.client.lookupItems(named);
    expect(before.data.data.map((item) => item.id)).toEqual([theirs.id]);
    expect((await owner.deleteItem(theirs.id)).status).toBe(200);
    expect((await owner.purgeItem(theirs.id)).status).toBe(200);

    // The witness: the owner is answered the tombstone.
    expect((await owner.lookupItems(named)).data.tombstones).toHaveLength(1);
    const looked = await key.client.lookupItems(named);
    expect(looked.status, JSON.stringify(looked.error)).toBe(200);
    expect(looked.data).toEqual({ data: [], tombstones: [] });
  });

  it("never counts as the owner's an item another connector holds, by its source, a claim or what it keeps", async () => {
    const first = await synced();
    const type = first.plugin.ticket;
    const second = await synced(type);
    const theirs = await made(owner, type);
    const others = await made(second.key.client, type);
    expect(others.source).toBe(second.plugin.source);
    const scriptSource = `script-${fresh()}`;
    const script = await mint(server, scriptSource, [], { [type]: "write" });
    const claimed = await made(script.client, type);
    await first.choose({ owner_items: true });
    const reader = first.key.client;

    // The witness: the owner's item, and one under a source nothing holds yet.
    expect((await reader.getItem(theirs.id)).status).toBe(200);
    expect((await reader.getItem(claimed.id)).status).toBe(200);
    await closedTo(reader, others.id);

    const claim = await local(server).updateKey(second.key.id, {
      sources: [scriptSource],
    });
    expect(claim.status, JSON.stringify(claim.error)).toBe(200);
    await closedTo(reader, claimed.id);
    expect(await listed(reader, type)).toEqual([theirs.id]);

    const third = await synced(type);
    const beside = await made(third.key.client, type);
    const purged = await made(third.key.client, type);
    for (const [by, item_id, link] of [
      [second, others.id, null],
      [third, purged.id, "record-1"],
    ] as const) {
      const registered = await by.key.client.registerConnector({
        name: `${by.plugin.name} ${fresh()}`,
      });
      expect(registered.status, JSON.stringify(registered.error)).toBe(201);
      const process = `run-${fresh()}`;
      await by.key.client.takeConnectorHold(registered.data.id, process);
      const agreed = await by.key.client.writeConnectorAgreements(
        registered.data.id,
        { process, set: [{ item_id, waiting: false, record: {}, link }] },
      );
      expect(agreed.data, JSON.stringify(agreed.error)).toMatchObject({
        written: 1,
      });
    }
    // The third keeps a purged link alone, the second an agreement.
    expect((await owner.deleteItem(purged.id)).status).toBe(200);
    expect((await owner.purgeItem(purged.id)).status).toBe(200);
    for (const { plugin } of [second, third]) {
      const removed = await owner.removePlugin(plugin.name);
      expect(removed.status, JSON.stringify(removed.error)).toBe(200);
      expect((await owner.getPlugin(plugin.name)).status).toBe(404);
    }

    for (const { id } of [others, beside]) {
      await closedTo(reader, id);
      expect(await listed(reader, type)).not.toContain(id);
    }
    expect((await owner.getItem(others.id)).data.item.state).toBe("active");
  });

  it("counts as the owner's the items of a removed plugin once what its source keeps is cleared", async () => {
    const first = await synced();
    const type = first.plugin.ticket;
    const second = await synced(type);
    const left = await made(second.key.client, type);
    const { client } = second.key;
    const registered = await client.registerConnector({ name: "left" });
    expect(registered.status, JSON.stringify(registered.error)).toBe(201);
    const { id } = registered.data;
    await client.takeConnectorHold(id, "left");
    const put = await client.replaceConnectorState(id, {
      process: "left",
      state: { cursor: "1" },
    });
    expect(put.status, JSON.stringify(put.error)).toBe(200);
    expect((await owner.removePlugin(second.plugin.name)).status).toBe(200);
    await first.choose({ owner_items: true });
    await closedTo(first.key.client, left.id);

    const cleared = await owner.clearKeptConnectorSource(second.plugin.source);
    expect(cleared.status, JSON.stringify(cleared.error)).toBe(200);
    expect((await first.key.client.getItem(left.id)).status).toBe(200);
    expect((await patch(first.key.client, left.id)).status).toBe(200);
  });

  it("creates no item under a source that is not its own, and moves an owner's item only where the choice opens it", async () => {
    const { plugin, key, choose } = await synced();
    const own = key.client;
    const theirs = await made(owner, plugin.ticket);
    const mine = await made(own, plugin.ticket);
    await choose({ owner_items: true });

    const source = `import:${plugin.ticket}/mine`;
    const imported = await own.createItem({
      type: plugin.ticket,
      source,
      source_id: fresh(),
      properties: { title: "not its own", reporter: "x" },
    });
    expect(imported.status).toBe(403);
    expect(imported.error?.error.code).toBe("type_not_permitted");
    const bulk = await own.bulkItems({
      atomic: false,
      items: [
        {
          type: plugin.ticket,
          source,
          source_id: fresh(),
          properties: { title: "not its own", reporter: "x" },
        },
      ],
    });
    expect(bulk.data.results[0]?.error?.code).toBe("type_not_permitted");

    const move = async (id: string) =>
      own.updateItem(id, {
        version: await version(id),
        type: plugin.issue,
        retype: true,
      });
    const refused = await move(theirs.id);
    expect(refused.status).toBe(403);
    expect(refused.error?.error.code).toBe("type_not_permitted");
    const bulkMove = await own.bulkItems({
      atomic: false,
      retype: true,
      items: [{ id: theirs.id, type: plugin.issue, properties: {} }],
    });
    expect(bulkMove.data.results[0]?.error?.code).toBe("type_not_permitted");
    expect((await owner.getItem(theirs.id)).data.item.type).toBe(plugin.ticket);
    // The witness: its own item moves the same way.
    const moved = await move(mine.id);
    expect(moved.status, JSON.stringify(moved.error)).toBe(200);
  });

  it("gives each of two connectors mapped onto one type the owner's items only by its own mapping", async () => {
    const first = await synced();
    const type = first.plugin.ticket;
    const second = await synced(type);
    const theirs = await made(owner, type);
    await first.choose({ owner_items: true });

    expect((await first.key.client.getItem(theirs.id)).status).toBe(200);
    await closedTo(second.key.client, theirs.id);

    await second.choose({ owner_items: true });
    expect((await second.key.client.getItem(theirs.id)).status).toBe(200);
    const mine = await made(first.key.client, type);
    await closedTo(second.key.client, mine.id);
  });

  it("ends the reach at once when the choice is turned off, and when the owner moves the item to another type", async () => {
    const { plugin, key, choose } = await synced();
    const own = key.client;
    const theirs = await made(owner, plugin.ticket);
    const mine = await made(own, plugin.ticket);
    await choose({ owner_items: true });
    expect((await patch(own, theirs.id)).status).toBe(200);

    await choose({ owner_items: false });
    await closedTo(own, theirs.id);
    expect(await listed(own, plugin.ticket)).toEqual([mine.id]);
    expect((await patch(own, mine.id)).status).toBe(200);

    await choose({ owner_items: true });
    expect((await own.getItem(theirs.id)).status).toBe(200);
    const moved = await owner.updateItem(theirs.id, {
      version: await version(theirs.id),
      type: "core.task",
      retype: true,
    });
    expect(moved.status, JSON.stringify(moved.error)).toBe(200);
    await closedTo(own, theirs.id);
    expect(await listed(own, plugin.ticket)).toEqual([mine.id]);
  });

  it("opens none of the owner's items on a former target type to an open rewrite, their agreements included, though the choice was on there and is on for another kind", async () => {
    const { plugin, key, choose } = await synced(undefined, (bundle) => {
      bundle.connector.kinds[1].direction = "both";
    });
    const own = key.client;
    const theirs = await made(owner, plugin.ticket);
    const mine = await made(own, plugin.ticket);
    await choose({ owner_items: true });
    const other = `user.other${fresh()}`;
    const registeredType = await owner.registerType(ticketType(other) as never);
    expect(registeredType.status).toBe(201);
    const theirsThere = await made(owner, other);

    const registered = await own.registerConnector({ name: `own ${fresh()}` });
    expect(registered.status, JSON.stringify(registered.error)).toBe(201);
    const { id } = registered.data;
    const process = `run-${fresh()}`;
    await own.takeConnectorHold(id, process);
    const all = [theirs.id, mine.id, theirsThere.id];
    const agree = async (body: Record<string, unknown>) => {
      const answer = await own.writeConnectorAgreements(id, {
        process,
        ...body,
      });
      expect(answer.status, JSON.stringify(answer.error)).toBe(200);
      return answer.data;
    };
    const set = all.map((item_id) => ({ item_id, waiting: true, record: {} }));
    const answered = async () => {
      const looked = await own.lookupConnectorAgreements(id, all);
      const listed = await own.listConnectorAgreements(id);
      return [looked, listed].map((answer) => {
        expect(answer.status, JSON.stringify(answer.error)).toBe(200);
        return answer.data.data.map((row) => row.item_id).sort();
      });
    };
    // The witness: while the choice is on for tickets, the owner's ticket has an agreement.
    expect(await agree({ set })).toMatchObject({
      written: 2,
      skipped: [theirsThere.id],
    });
    const onTicketsNow = [theirs.id, mine.id].sort();
    expect(await answered()).toEqual([onTicketsNow, onTicketsNow]);

    const comments = async (version: number, target_type: string) => {
      const saved = await owner.saveConnectorMapping(plugin.name, {
        version,
        kinds: {
          issue: { target_type: plugin.issue },
          comment: {
            target_type,
            owner_items: true,
            fields: {
              title: { from: "title" },
              reporter: { fixed: "tracker" },
            },
          },
        },
      });
      expect(saved.status, JSON.stringify(saved.error)).toBe(200);
    };
    await comments(2, other);
    const asked = await owner.rewriteConnectorItems(plugin.name, {
      kinds: ["issue"],
    });
    expect(asked.status, JSON.stringify(asked.error)).toBe(200);
    await closedTo(own, theirs.id);
    expect(await listed(own, plugin.ticket)).toEqual([mine.id]);
    expect((await own.getItem(theirsThere.id)).status).toBe(200);
    expect(await agree({ set })).toMatchObject({
      written: 2,
      skipped: [theirs.id],
    });
    expect(await agree({ clear: [theirs.id] })).toMatchObject({
      cleared: 0,
      skipped: [theirs.id],
    });
    const open = [mine.id, theirsThere.id].sort();
    expect(await answered()).toEqual([open, open]);

    // The witness: a kind that lands on tickets with the choice on opens the one it kept.
    await comments(3, plugin.ticket);
    expect(await answered()).toEqual([onTicketsNow, onTicketsNow]);
  });

  it("decides a write held on the writer by the choice saved while it waited", async ({
    signal,
  }) => {
    const first = await synced();
    const type = first.plugin.ticket;
    const second = await synced(type);
    const scriptSource = `held-${fresh()}`;
    const script = await mint(server, scriptSource, [], { [type]: "write" });
    const theirs = await made(script.client, type);
    await first.choose({ owner_items: true });
    const held = async (meanwhile: () => Promise<void>) => {
      const at = await version(theirs.id);
      await server.setFault("hold:write=item.update@1");
      const pending = first.key.client.updateItem(theirs.id, {
        version: at,
        properties: { title: `held ${fresh()}` },
      });
      await server.waitForHold("hold:write", signal);
      await meanwhile();
      await server.clearFault("hold:write");
      return pending;
    };

    // The witness: a save that keeps the choice lets the held write through.
    const kept = await held(() => first.choose({ owner_items: true }));
    expect(kept.status, JSON.stringify(kept.error)).toBe(200);
    unreached(
      await held(() => first.choose({ owner_items: false })),
      "turned off",
    );
    await first.choose({ owner_items: true });
    unreached(
      await held(async () => {
        const claim = await local(server).updateKey(second.key.id, {
          sources: [scriptSource],
        });
        expect(claim.status, JSON.stringify(claim.error)).toBe(200);
      }),
      "claimed",
    );
  });

  it("refuses the choice on a one-way kind and on a kind's own type, and answers it only for a two-way kind", async () => {
    for (const direction of ["in", "out"]) {
      const plugin = await installed(owner, (bundle) => {
        bundle.connector.kinds[0].direction = "both";
        bundle.connector.kinds[1].direction = direction;
      });
      const mapping = await owner.getConnectorMapping(plugin.name);
      expect(mapping.data.kinds.issue?.owner_items).toBe(false);
      expect(mapping.data.kinds.comment).not.toHaveProperty("owner_items");
      const save = (kinds: Record<string, unknown>) =>
        owner.saveConnectorMapping(plugin.name, { version: 0, kinds });
      const oneWay = await save({ comment: { owner_items: false } });
      expect(oneWay.status).toBe(400);
      expect(paths(oneWay.error)).toEqual(["/kinds/comment/owner_items"]);
      for (const target of [plugin.issue, plugin.comment]) {
        const onOwn = await save({
          issue: { target_type: target, owner_items: true },
        });
        expect(onOwn.status).toBe(400);
        expect(paths(onOwn.error)).toEqual(["/kinds/issue/owner_items"]);
      }
      const worded = await save({ issue: { owner_items: "yes" } });
      expect(paths(worded.error)).toEqual(["/kinds/issue/owner_items"]);
    }

    // A newer version that makes the kind one-way leaves the stored choice giving nothing.
    const { plugin, key, choose } = await synced();
    const theirs = await made(owner, plugin.ticket);
    await choose({ owner_items: true });
    expect((await key.client.getItem(theirs.id)).status).toBe(200);
    const newer = connectorBundle(plugin) as Record<string, any>;
    newer.version = "1.1.0";
    const updated = await owner.installPlugin(newer);
    expect(updated.status, JSON.stringify(updated.error)).toBe(200);
    const read = await owner.getConnectorMapping(plugin.name);
    expect(read.data.kinds.issue).not.toHaveProperty("owner_items");
    await closedTo(key.client, theirs.id);
  });

  it("stores the choice off for a save that leaves it out", async () => {
    const { plugin, key, choose } = await synced();
    const theirs = await made(owner, plugin.ticket);
    await choose({ owner_items: true });
    expect((await key.client.getItem(theirs.id)).status).toBe(200);

    await choose({});
    const mapping = await owner.getConnectorMapping(plugin.name);
    expect(mapping.data.kinds.issue?.owner_items).toBe(false);
    await closedTo(key.client, theirs.id);
  });

  it(
    "keeps the choice through an export and a restore, refusing a line the save would refuse and leaving it out of a kind no longer two-way",
    async () => {
      const kept = await synced();
      await kept.choose({ owner_items: true });
      const theirs = await made(owner, kept.plugin.ticket);
      const narrowed = await synced();
      await narrowed.choose({ owner_items: true });
      const newer = connectorBundle(narrowed.plugin) as Record<string, any>;
      newer.version = "1.1.0";
      expect((await owner.installPlugin(newer)).status).toBe(200);
      const archive = await owner.exportArchive({ state: "any" });
      expect(archive.status).toBe(200);
      const line = (plugin: ConnectorPlugin) =>
        archiveLines(archive.data, "instance").find(
          (entry) =>
            (entry as { connector_mapping?: { plugin: string } })
              .connector_mapping?.plugin === plugin.name,
        ) as {
          connector_mapping: {
            kinds: Record<string, Record<string, unknown>>;
          };
        };
      expect(line(kept.plugin).connector_mapping.kinds.issue).toMatchObject({
        owner_items: true,
      });
      expect(line(narrowed.plugin).connector_mapping.kinds.issue).toMatchObject(
        { owner_items: true },
      );

      const onOwnType = editLineFile(archive.data, "instance", (text) =>
        text
          .split("\n")
          .map((raw) =>
            raw.startsWith('{"connector_mapping"') &&
            raw.includes(kept.plugin.name)
              ? raw.replace(
                  `"target_type":"${kept.plugin.ticket}"`,
                  `"target_type":"${kept.plugin.issue}"`,
                )
              : raw,
          )
          .join("\n"),
      );
      const refused = await local(destination).restoreArchive(onOwnType);
      expect(refused.status, JSON.stringify(refused.data)).toBe(400);
      expect(paths(refused.error)).toContain("/kinds/issue/owner_items");

      const restored = await local(destination).restoreArchive(archive.data);
      expect(restored.status, JSON.stringify(restored.error)).toBe(200);
      const there = local(destination);
      const read = await there.getConnectorMapping(kept.plugin.name);
      expect(read.data.kinds.issue?.owner_items).toBe(true);
      const gone = await there.getConnectorMapping(narrowed.plugin.name);
      expect(gone.data.kinds.issue).not.toHaveProperty("owner_items");
      const key = await connectorKey(destination, kept.plugin);
      const reached = await key.client.getItem(theirs.id);
      expect(reached.status, JSON.stringify(reached.error)).toBe(200);
    },
    FRESH_SERVER_TIMEOUT_MS,
  );
});

/** A target type whose `links` table names other items. */
async function linking(): Promise<string> {
  const id = `user.linked${fresh()}`;
  const shape = ticketType(id);
  const registered = await owner.registerType({
    ...shape,
    tables: {
      links: {
        columns: { line: { type: "string" }, about: { type: "item" } },
      },
    },
  } as never);
  expect(registered.status, JSON.stringify(registered.error)).toBe(201);
  return id;
}

async function cells(
  key: MintedKey,
  signal: AbortSignal,
  host: string,
  named: string,
  reached: boolean,
) {
  const own = key.client;
  const row = uuidv7();
  await withStreamAtCursor(
    server.apiUrl,
    key.key,
    { signal },
    async (stream) => {
      const written = await owner.writeRows(host, "links", {
        operations: [{ op: "put", id: row, values: { about: named } }],
      });
      expect(written.status, JSON.stringify(written.error)).toBe(200);
      const seen = await collectUntil(
        stream,
        (events) => events.some((event) => event.event === "rows.changed"),
        "the rows.changed frame",
        signal,
      );
      const frame = seen.events.find((event) => event.event === "rows.changed")!
        .data as {
        rows: { values: Record<string, unknown>; withheld?: string[] }[];
      };
      expect(frame.rows[0]?.values.about).toBe(reached ? named : undefined);
      expect(frame.rows[0]?.withheld).toEqual(reached ? undefined : ["about"]);
      expect(JSON.stringify(frame)).not.toContain("item_sources");
    },
  );

  const read = await own.getRow(host, "links", row);
  expect(read.status, JSON.stringify(read.error)).toBe(200);
  expect(read.data.values.about).toBe(reached ? named : undefined);
  expect(read.data.withheld).toEqual(reached ? undefined : ["about"]);
  const filtered = await own.listRows(host, "links", {
    filter: `values.about eq "${named}"`,
  });
  expect(filtered.status, JSON.stringify(filtered.error)).toBe(200);
  expect(filtered.data.data.some((held) => held.id === row)).toBe(reached);

  const write = await own.writeRows(host, "links", {
    operations: [{ op: "put", values: { about: named } }],
  });
  if (reached) {
    expect(write.status, JSON.stringify(write.error)).toBe(200);
  } else {
    expect(write.status).toBe(400);
    expect(write.error?.error.code).toBe("validation_error");
  }
  const over = await own.writeRows(host, "links", {
    operations: [{ op: "put", id: row, values: { about: host } }],
  });
  expect(over.status, JSON.stringify(over.error)).toBe(reached ? 200 : 403);
}

describe("a table cell naming a mapped item", () => {
  it("judges a cell naming a mapped item as the key reads that item, on the write, the read and the event", async (context) => {
    const type = await linking();
    const { key } = await synced(type);
    const host = await made(key.client, type);
    const mine = await made(key.client, type);
    const theirs = await made(owner, type);

    await cells(key, context.signal, host.id, mine.id, true);
    // The witness for the other half: a cell naming the owner's item stays withheld.
    await cells(key, context.signal, host.id, theirs.id, false);
  });

  it("judges a cell naming an owner's item by the choice, on the write, the read and the event", async (context) => {
    const type = await linking();
    const { key, choose } = await synced(type);
    const host = await made(owner, type);
    const theirs = await made(owner, type);
    await choose({ owner_items: true });

    await cells(key, context.signal, host.id, theirs.id, true);

    await choose({ owner_items: false });
    const mine = await made(key.client, type);
    await cells(key, context.signal, mine.id, theirs.id, false);
  });
});
