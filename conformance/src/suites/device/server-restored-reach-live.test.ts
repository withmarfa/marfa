import { randomUUID } from "node:crypto";
import { v7 as uuidv7 } from "uuid";
import { describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { CliDevice } from "../../device/cli-adapter.js";
import { withoutLastEventFingerprint } from "./harness.js";
import {
  ageLogPast,
  expired,
  keptBlocked,
  made,
  note,
  put,
  queue,
  sent,
  serverSteps,
  steps,
  TIMEOUT,
  title,
  value,
  world,
  writesTo,
  type World,
} from "./server-restored.shared.js";

// `reach/moves-type-topology`: every key's reach moves.
async function reachMoved(client: MarfaClient): Promise<void> {
  const registered = await client.registerType({
    id: `user.reach-${randomUUID().slice(0, 8)}`,
    fields: { title: { type: "string" } },
  } as never);
  expect(registered.status, JSON.stringify(registered.error)).toBe(201);
}

async function expiredByReach(device: CliDevice): Promise<void> {
  const caught = await device.catchUp();
  expect(caught.ok ? "caught up" : caught.refusal.raw).toContain(
    "reach_changed",
  );
}

async function released(device: CliDevice): Promise<void> {
  value(await device.release({ reason: "server_restored" }));
  value(await device.drain());
  expect(
    (await queue(device)).filter((write) => write.verdict === "blocked"),
  ).toEqual([]);
}

describe("a server restored behind work this device sent it, where the reach changed since", () => {
  it(
    "keeps an item made since the backup where a write after the backup changed the reach",
    async () => {
      const w = await world("restored-reach-moved");
      const a = await note(w.client(), "a");
      const b = await note(w.client(), "b");
      const c = await note(w.client(), "c");
      const linked = await w.client().createEdge({
        from_id: a.id,
        to_id: b.id,
        edge_type: "supersedes",
      });
      expect(linked.ok, JSON.stringify(linked.error)).toBe(true);
      value(await w.device.catchUp());
      const image = await w.original.image();

      // `reach/moves-edge-from`.
      const moved = await w.client().updateEdge(linked.data.edge.id, {
        from_id: c.id,
        version: linked.data.edge.version,
      });
      expect(moved.ok, JSON.stringify(moved.error)).toBe(true);
      await expiredByReach(w.device);
      value(await w.device.hydrate(["core.note"], "library"));

      const id = await made(w.device, "made since the backup");
      expect((await sent(w.device)).answered).toBe(1);
      value(await w.device.catchUp());
      await reachMoved(w.client());
      await expiredByReach(w.device);

      await w.restore(image);
      expect(
        (await w.client().getItem(id)).status,
        "the restored server holds the item, so it lost nothing",
      ).toBe(404);
      const filled = value(await w.device.hydrate(["core.note"], "library"));
      expect(filled.restarted).toBe("head_past_log");

      // The copy also held the edge at its moved from item, which the restored server lacks.
      expect(await keptBlocked(w.device)).toEqual([
        ["create_item", id],
        ["update_edge", linked.data.edge.id],
      ]);
      const move = (await queue(w.device)).find(
        (write) => write.kind === "update_edge",
      );
      value(await w.device.withdraw(move?.id ?? ""));
      await released(w.device);
      expect(await title(w.client(), id)).toBe("made since the backup");
    },
    TIMEOUT,
  );

  it(
    "keeps an edit, a removal and an edge made since the backup where a write after the backup changed the reach",
    async () => {
      const w = await world("restored-reach-moved-kinds");
      const edited = await note(w.client(), "before the backup");
      const removed = await note(w.client(), "removed after the backup");
      const to = await note(w.client(), "linked after the backup");
      value(await w.device.catchUp());
      const image = await w.original.image();

      await reachMoved(w.client());
      await expiredByReach(w.device);
      value(await w.device.hydrate(["core.note"], "library"));

      value(
        await w.device.update(edited.id, {
          properties: { title: "after the backup" },
          version: edited.version,
        }),
      );
      value(await w.device.deleteItem(removed.id));
      const edge = value(
        await w.device.createEdge({
          source: edited.id,
          target: to.id,
          type: "references",
        }),
      );
      expect((await sent(w.device)).answered).toBe(3);
      value(await w.device.catchUp());
      await reachMoved(w.client());
      await expiredByReach(w.device);

      await w.restore(image);
      value(await w.device.hydrate(["core.note"], "library"));

      expect(await keptBlocked(w.device)).toEqual([
        ["create_edge", edge.edge_id ?? ""],
        ["transition_item", removed.id],
        ["update_item", edited.id],
      ]);
      await released(w.device);
      expect(await title(w.client(), edited.id)).toBe("after the backup");
      expect((await w.client().getItem(removed.id)).status).toBe(404);
      const edges = await w.client().getEdge(edge.edge_id ?? "");
      expect(edges.ok, JSON.stringify(edges.error)).toBe(true);
    },
    TIMEOUT,
  );

  it(
    "keeps each link a page made behind a move that changed the reach, in a drain no hydration followed before the restore",
    async () => {
      const w = await world("restored-reach-page");
      const [from, onto, hub] = [
        await note(w.client(), "from"),
        await note(w.client(), "onto"),
        await note(w.client(), "hub"),
      ];
      const ends: string[] = [];
      // The fewest edge creates a drain sends in a page (`queue-and-verdicts/page-edge-floor`).
      for (let at = 0; at < 50; at += 1)
        ends.push((await note(w.client(), `end ${String(at)}`)).id);
      const linked = await w.client().createEdge({
        from_id: from.id,
        to_id: hub.id,
        edge_type: "supersedes",
      });
      expect(linked.ok, JSON.stringify(linked.error)).toBe(true);
      value(await w.device.catchUp());
      const image = await w.original.image();
      const links = async (): Promise<string[]> => {
        const read = await w.client().listItemEdges(hub.id, {
          edge_type: "references",
          limit: 100,
        });
        expect(read.ok, JSON.stringify(read.error)).toBe(true);
        return read.data.data.map((edge) => edge.to_id).sort();
      };

      value(
        await w.device.updateEdge(linked.data.edge.id, {
          from_id: onto.id,
          properties: {},
          version: linked.data.edge.version,
        }),
      );
      value(
        await w.device.create({
          type: "core.note",
          sourceId: `row-${randomUUID()}`,
          properties: { title: "saved" },
          edges: { references: [hub.id] },
        }),
      );
      for (const target of ends)
        value(
          await w.device.createEdge({
            source: hub.id,
            target,
            type: "references",
          }),
        );
      expect(expired(await w.device.drain())).toBe("copy_expired");
      expect(writesTo(w, "POST /edges/bulk")).toHaveLength(1);
      expect(await links()).toEqual([...ends].sort());

      await w.restore(image);
      expect(await links()).toEqual([]);
      value(await w.device.hydrate(["core.note"], "library"));
      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      expect(await links()).toEqual([...ends].sort());
    },
    TIMEOUT,
  );

  it(
    "keeps an item made since the backup where the restored server changed the reach before the device returned",
    async () => {
      const w = await world("restored-reach-moved-there");
      value(await w.device.catchUp());
      const image = await w.original.image();
      const id = await made(w.device, "made since the backup");
      expect((await sent(w.device)).answered).toBe(1);
      value(await w.device.catchUp());

      await w.restore(image);
      await reachMoved(w.client());
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate(["core.note"], "library"));

      expect(await keptBlocked(w.device)).toEqual([["create_item", id]]);
      await released(w.device);
      expect(await title(w.client(), id)).toBe("made since the backup");
    },
    TIMEOUT,
  );

  it(
    "keeps an item the narrow key's device made since the backup where a write after the backup changed the reach",
    async () => {
      const w = await world("restored-reach-narrow");
      const device = w.deviceWith(
        await w.keyFor({ "core.note": "write" }),
        "restored-reach-narrow-device",
      );
      value(await device.hydrate(["core.note"], "library"));
      const image = await w.original.image();
      const id = await made(device, "made since the backup");
      expect((await sent(device)).answered).toBe(1);
      value(await device.catchUp());
      await reachMoved(w.client());
      await expiredByReach(device);

      await w.restore(image);
      for (let n = 0; n < 3; n++) {
        const bookmark = await w.client().createItem({
          type: "core.bookmark",
          tier: "library",
          properties: {
            title: `written where the narrow key reads nothing ${String(n)}`,
            url: `https://example.com/narrow-${String(n)}`,
          },
        });
        expect(bookmark.ok, JSON.stringify(bookmark.error)).toBe(true);
      }
      value(await device.hydrate(["core.note"], "library"));

      expect(await keptBlocked(device)).toEqual([["create_item", id]]);
      await released(device);
      expect(await title(w.client(), id)).toBe("made since the backup");
    },
    TIMEOUT,
  );

  it(
    "keeps, blocked server_restored, an item no event showed where the restored server's log still holds the copy's cursor and its reach changed",
    async () => {
      const w = await world("restored-reach-offline");
      value(await w.device.catchUp());
      const image = await w.original.image();
      const id = await made(w.device, "made since the backup");
      expect((await sent(w.device)).answered).toBe(1);

      await w.restore(image);
      await reachMoved(w.client());
      await expiredByReach(w.device);
      const filled = value(await w.device.hydrate(["core.note"], "library"));
      expect(
        filled.restarted,
        "the log holds the copy's cursor, so nothing shows a restore",
      ).toBeUndefined();

      expect(await keptBlocked(w.device)).toEqual([["create_item", id]]);
      await released(w.device);
      expect(await title(w.client(), id)).toBe("made since the backup");
    },
    TIMEOUT,
  );

  it(
    "keeps an item made since the backup where the copy's cursor holds no fingerprint, the reach changed and the restored server has written past the cursor",
    async () => {
      const w = await world("restored-reach-unprinted");
      value(await w.device.catchUp());
      const image = await w.original.image();
      const lost = await note(w.client(), "taken by the copy, then lost");
      value(await w.device.catchUp());
      withoutLastEventFingerprint(w.device.store);
      const id = await made(w.device, "made since the backup");
      expect((await sent(w.device)).answered).toBe(1);
      await reachMoved(w.client());
      await expiredByReach(w.device);

      await w.restore(image);
      await note(w.client(), "written after the restore");
      const filled = value(await w.device.hydrate(["core.note"], "library"));
      expect(
        filled.restarted,
        "a cursor kept with no fingerprint read a log that numbers another event there as the one the copy read",
      ).toBe("head_past_log");
      expect(await keptBlocked(w.device)).toEqual(
        [
          ["create_item", id],
          ["create_item", lost.id],
        ].sort((left, right) => left.join(" ").localeCompare(right.join(" "))),
      );
    },
    TIMEOUT,
  );

  it(
    "ends the hydration and keeps the copy where something on the way strips the fingerprint header from the log check",
    async () => {
      const w = await world("restored-reach-unchecked");
      value(await w.device.catchUp());
      const image = await w.original.image();
      const id = await made(w.device, "made since the backup");
      expect((await sent(w.device)).answered).toBe(1);
      value(await w.device.catchUp());
      await reachMoved(w.client());
      await expiredByReach(w.device);
      await w.restore(image);

      w.dropHeader("X-Marfa-Cursor-Fingerprint");
      const refused = await w.device.hydrate(["core.note"], "library");
      expect(
        refused.ok ? "filled" : refused.refusal.code,
        "a hydration took a log the server did not compare as the one the copy last read",
      ).toBe("stream_incomplete");

      // The refused hydration left the copy's cursor and receipts, so the same hydration with the header finds the restore.
      w.dropHeader(undefined);
      const filled = value(await w.device.hydrate(["core.note"], "library"));
      expect(filled.restarted).toBe("head_past_log");
      expect(await keptBlocked(w.device)).toEqual([["create_item", id]]);
    },
    TIMEOUT,
  );
});

describe("a server not restored, where the reach changed", () => {
  it(
    "queues nothing and keeps no item of a type the key no longer reads",
    async () => {
      const w = await world("reach-narrowed");
      const key = await w.keyFor({
        "core.note": "write",
        "core.bookmark": "write",
      });
      const device = w.deviceWith(key, "reach-narrowed-device");
      value(await device.hydrate(["core.note", "core.bookmark"], "library"));
      const mine = await made(device, "a note this device made");
      const bookmark = value(
        await device.create({
          type: "core.bookmark",
          properties: {
            title: "a bookmark this device made",
            url: "https://example.com/narrowed",
          },
        }),
      ).item_id;
      expect((await sent(device)).answered).toBe(2);
      // The witness: the copy holds the bookmark the narrowed key will not read.
      expect(value(await device.get(bookmark ?? "")).properties.title).toBe(
        "a bookmark this device made",
      );

      const current = await new MarfaClient({
        baseUrl: w.upstream(),
        apiKey: key,
      }).getCurrentKey();
      expect(current.ok, JSON.stringify(current.error)).toBe(true);
      const narrowed = await new MarfaClient({
        baseUrl: w.upstream(),
        controlSocket: w.original.controlSocket,
      }).updateKey(current.data.id, {
        type_permissions: { "core.note": "write" },
      });
      expect(narrowed.ok, JSON.stringify(narrowed.error)).toBe(true);
      await expiredByReach(device);
      const filled = value(await device.hydrate(["core.note"], "library"));
      expect(filled.restarted).toBeUndefined();

      expect(await queue(device)).toEqual([]);
      expect((await device.get(bookmark ?? "")).ok).toBe(false);
      expect(await title(w.client(), mine)).toBe("a note this device made");
    },
    TIMEOUT,
  );

  it(
    "keeps nothing of an item, an edit and an edge this device sent before the reach changed, where no stream showed them",
    async () => {
      const w = await world("reach-moved-sent");
      const edited = await note(w.client(), "before the edit");
      value(await w.device.catchUp());
      const id = await made(w.device, "made before the reach changed");
      value(
        await w.device.update(edited.id, {
          properties: { title: "edited before the reach changed" },
          version: edited.version,
        }),
      );
      const edge = value(
        await w.device.createEdge({
          source: edited.id,
          target: id,
          type: "references",
        }),
      );
      expect((await sent(w.device)).answered).toBe(3);
      await reachMoved(w.client());
      await expiredByReach(w.device);

      const filled = value(await w.device.hydrate(["core.note"], "library"));
      expect(filled.restarted).toBeUndefined();
      expect(await queue(w.device)).toEqual([]);
      expect(await title(w.client(), id)).toBe("made before the reach changed");
      expect(await title(w.client(), edited.id)).toBe(
        "edited before the reach changed",
      );
      expect((await w.client().getEdge(edge.edge_id ?? "")).ok).toBe(true);
    },
    TIMEOUT,
  );

  async function rowsSent(label: string): Promise<{
    w: World;
    type: string;
    item: string;
    row: string;
  }> {
    const w = await world(label);
    const { type, items } = await steps(w.client(), label, [
      [put(uuidv7(), 1)],
    ]);
    const item = items[0] ?? "";
    value(await w.device.hydrate([type], "library"));
    value(await w.device.holdTable(type, "steps"));
    value(await w.device.catchUp());
    const row = uuidv7();
    value(await w.device.writeRows(item, "steps", [put(row, 2)]));
    expect((await sent(w.device)).answered).toBe(1);
    return { w, type, item, row };
  }

  it(
    "keeps nothing of a row this device wrote before the reach changed, where no stream showed it",
    async () => {
      const { w, type, item, row } = await rowsSent("reach-moved-rows");
      await reachMoved(w.client());
      await expiredByReach(w.device);

      value(await w.device.hydrate([type], "library"));
      value(await w.device.fillTables());
      expect(await queue(w.device)).toEqual([]);
      expect((await serverSteps(w.client(), item))[row]).toBe(2);
    },
    TIMEOUT,
  );

  it(
    "keeps nothing of a row this device wrote that another client deleted before the reach changed",
    async () => {
      const { w, type, item, row } = await rowsSent("reach-moved-row-deleted");
      const deleted = await w.client().writeRows(item, "steps", {
        operations: [{ op: "delete", id: row }],
      });
      expect(deleted.status, JSON.stringify(deleted.error)).toBe(200);
      await reachMoved(w.client());
      await expiredByReach(w.device);

      value(await w.device.hydrate([type], "library"));
      value(await w.device.fillTables());
      expect(
        await queue(w.device),
        "a row another client deleted was kept as one the server lost",
      ).toEqual([]);
      expect((await serverSteps(w.client(), item))[row]).toBeUndefined();
    },
    TIMEOUT,
  );

  it(
    "keeps nothing of an item this device edited that another client moved to a type the key does not read",
    async () => {
      const w = await world("reach-moved-retyped");
      const edited = await note(w.client(), "before the edit");
      const device = w.deviceWith(
        await w.keyFor({ "core.note": "write" }),
        "reach-moved-retyped-device",
      );
      value(await device.hydrate(["core.note"], "library"));
      value(
        await device.update(edited.id, {
          properties: { title: "edited before the retype" },
          version: edited.version,
        }),
      );
      expect((await sent(device)).answered).toBe(1);
      const current = await w.client().getItem(edited.id);
      expect(current.ok, JSON.stringify(current.error)).toBe(true);
      // `reach/moves-retype`.
      const retyped = await w.client().updateItem(edited.id, {
        type: "core.task",
        retype: true,
        version: current.data.item.version,
      });
      expect(retyped.ok, JSON.stringify(retyped.error)).toBe(true);
      await expiredByReach(device);

      value(await device.hydrate(["core.note"], "library"));
      expect(
        await queue(device),
        "an item another client retyped was kept as one the server lost",
      ).toEqual([]);
      expect(await title(w.client(), edited.id)).toBe(
        "edited before the retype",
      );
    },
    TIMEOUT,
  );

  it(
    "keeps nothing of an edge this device made that another client moved to a from item the key does not read",
    async () => {
      const w = await world("reach-moved-edge-from");
      const from = await note(w.client(), "from");
      const to = await note(w.client(), "to");
      const minted = await new MarfaClient({
        baseUrl: w.upstream(),
        controlSocket: w.original.controlSocket,
      }).createKey({
        label: "reach-moved-edge-from narrow",
        source: `reach-moved-edge-from-${randomUUID()}`,
        type_permissions: { "core.note": "write" },
        edge_permissions: { supersedes: "write" },
      });
      expect(minted.status, JSON.stringify(minted.error)).toBe(201);
      const device = w.deviceWith(
        minted.data.key,
        "reach-moved-edge-from-device",
      );
      value(await device.hydrate(["core.note"], "library"));
      const edge = value(
        await device.createEdge({
          source: from.id,
          target: to.id,
          type: "supersedes",
        }),
      );
      expect((await sent(device)).answered).toBe(1);
      const bookmark = await w.client().createItem({
        type: "core.bookmark",
        tier: "library",
        properties: {
          title: "a bookmark the narrow key does not read",
          url: "https://example.com/moved-edge",
        },
      });
      expect(bookmark.ok, JSON.stringify(bookmark.error)).toBe(true);
      const held = await w.client().getEdge(edge.edge_id ?? "");
      expect(held.ok, JSON.stringify(held.error)).toBe(true);
      // `reach/moves-edge-from`.
      const moved = await w.client().updateEdge(edge.edge_id ?? "", {
        from_id: bookmark.data.item.id,
        version: held.data.edge.version,
      });
      expect(moved.ok, JSON.stringify(moved.error)).toBe(true);
      await expiredByReach(device);

      value(await device.hydrate(["core.note"], "library"));
      expect(
        await queue(device),
        "an edge another client moved was kept as one the server lost",
      ).toEqual([]);
    },
    TIMEOUT,
  );

  it(
    "keeps nothing of an item this device edited that another client purged before the reach changed",
    async () => {
      const w = await world("reach-moved-purged");
      const edited = await note(w.client(), "before the edit");
      value(await w.device.catchUp());
      value(
        await w.device.update(edited.id, {
          properties: { title: "edited, then purged elsewhere" },
          version: edited.version,
        }),
      );
      expect((await sent(w.device)).answered).toBe(1);
      expect((await w.client().trashItems([edited.id])).ok).toBe(true);
      expect((await w.client().purgeItem(edited.id)).ok).toBe(true);
      await reachMoved(w.client());
      await expiredByReach(w.device);

      value(await w.device.hydrate(["core.note"], "library"));
      expect(
        await queue(w.device),
        "an item another client purged was kept as one the server lost",
      ).toEqual([]);
      expect((await w.client().getItem(edited.id)).status).toBe(404);
    },
    TIMEOUT,
  );

  // The server's clock moves on and its log loses events, which a second run
  // against the same state could not undo.
  it(
    "reads no restore where the log has aged past the cursor the copy kept when the reach changed",
    { retry: 0, timeout: TIMEOUT },
    async ({ signal }) => {
      const w = await world("reach-moved-aged");
      const id = await made(w.device, "made and shown");
      expect((await sent(w.device)).answered).toBe(1);
      const cursor = value(await w.device.catchUp()).cursor;
      await reachMoved(w.client());
      await expiredByReach(w.device);

      await ageLogPast(w, w.original.stateDir, cursor, signal);
      const filled = value(await w.device.hydrate(["core.note"], "library"));
      expect(
        filled.restarted,
        "a log that let go of the copy's cursor was read as one restored to before it",
      ).toBeUndefined();
      expect(await queue(w.device)).toEqual([]);
      expect(await title(w.client(), id)).toBe("made and shown");
    },
  );
});
