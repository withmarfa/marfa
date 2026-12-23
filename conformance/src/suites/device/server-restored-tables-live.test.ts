import { randomUUID } from "node:crypto";
import { v7 as uuidv7 } from "uuid";
import { describe, expect, it } from "vitest";
import {
  copySteps,
  expired,
  keptBlocked,
  put,
  queue,
  sent,
  serverSteps,
  steps,
  TIMEOUT,
  value,
  world,
  type World,
} from "./server-restored.shared.js";

interface Written {
  type: string;
  item: string;
  image: string;
  before: Record<string, number>;
  after: Record<string, number>;
}

/** Rows the device puts, patches, adds and deletes since the image, each shown to it by the stream. */
async function written(w: World, label: string): Promise<Written> {
  const [kept, changed, patched, removed, added] = Array.from(
    { length: 5 },
    () => uuidv7(),
  ) as [string, string, string, string, string];
  const { type, items } = await steps(w.client(), label, [
    [put(kept, 1), put(changed, 2), put(patched, 3), put(removed, 4)],
  ]);
  const item = items[0] ?? "";
  value(await w.device.hydrate([type], "library"));
  value(await w.device.holdTable(type, "steps"));
  value(await w.device.catchUp());
  const image = await w.image();
  value(
    await w.device.writeRows(item, "steps", [
      put(changed, 20),
      { op: "patch", id: patched, values: { count: 30 } },
      { op: "delete", id: removed },
      put(added, 5),
    ]),
  );
  expect((await sent(w.device)).answered).toBe(1);
  value(await w.device.catchUp());
  const after = { [kept]: 1, [changed]: 20, [patched]: 30, [added]: 5 };
  expect(await copySteps(w.device, item)).toEqual(after);
  return {
    type,
    item,
    image,
    before: { [kept]: 1, [changed]: 2, [patched]: 3, [removed]: 4 },
    after,
  };
}

async function keptAndPutBack(w: World, lost: Written): Promise<void> {
  expect(await keptBlocked(w.device)).toEqual([["write_rows", lost.item]]);
  expect(await copySteps(w.device, lost.item)).toEqual(lost.after);
  expect(await serverSteps(w.client(), lost.item)).toEqual(lost.before);
  value(await w.device.release({ reason: "server_restored" }));
  value(await w.device.drain());
  expect(await serverSteps(w.client(), lost.item)).toEqual(lost.after);
}

describe("a server restored behind table rows the stream had shown this device, after the copy dropped them", () => {
  it(
    "keeps the rows this device wrote since the backup where the copy expired and the server was restored before the table filled again",
    async () => {
      const w = await world("restored-rows-expired");
      const lost = await written(w, "restored-rows-expired");
      // `reach/moves-type-topology`: every key's reach moves.
      const registered = await w.client().registerType({
        id: `user.reach-${randomUUID().slice(0, 8)}`,
        fields: { title: { type: "string" } },
      } as never);
      expect(registered.status, JSON.stringify(registered.error)).toBe(201);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");

      await w.restore(lost.image);
      const filled = value(await w.device.hydrate([lost.type], "library"));
      expect(filled.restarted).toBe("head_past_log");
      value(await w.device.fillTables());
      await keptAndPutBack(w, lost);
    },
    TIMEOUT,
  );

  it(
    "keeps the rows this device wrote since the backup where the server was restored after a hydration ended and the table filled from it before a stream found the restore",
    async () => {
      const w = await world("restored-rows-owed");
      const lost = await written(w, "restored-rows-owed");
      value(await w.device.hydrate([lost.type], "library"));

      await w.restore(lost.image);
      value(await w.device.fillTables());
      expect(await copySteps(w.device, lost.item)).toEqual(lost.before);
      expect(await queue(w.device)).toEqual([]);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate([lost.type], "library"));
      value(await w.device.fillTables());
      await keptAndPutBack(w, lost);
    },
    TIMEOUT,
  );

  it(
    "keeps nothing of a row another client changed or deleted, or whose item it purged, before the table filled again from a server never restored",
    async () => {
      const w = await world("rows-changed-while-owed");
      const [changed, removed, purged] = [uuidv7(), uuidv7(), uuidv7()];
      const { type, items } = await steps(
        w.client(),
        "rows-changed-while-owed",
        [[put(changed, 1), put(removed, 2)], [put(purged, 3)]],
      );
      const [item, gone] = items as [string, string];
      value(await w.device.hydrate([type], "library"));
      value(await w.device.holdTable(type, "steps"));
      for (const [to, rows] of [
        [item, [put(changed, 10), put(removed, 20)]],
        [gone, [put(purged, 30)]],
      ] as const) {
        value(await w.device.writeRows(to, "steps", [...rows]));
        expect((await sent(w.device)).answered).toBe(1);
      }
      value(await w.device.catchUp());

      value(await w.device.hydrate([type], "library"));
      const theirs = await w.client().writeRows(item, "steps", {
        operations: [put(changed, 100), { op: "delete", id: removed }],
      });
      expect(theirs.ok, JSON.stringify(theirs.error)).toBe(true);
      expect((await w.client().deleteItem(gone)).ok).toBe(true);
      expect((await w.client().purgeItem(gone)).ok).toBe(true);
      for (let stream = 0; stream < 3; stream += 1) {
        value(await w.device.catchUp());
        expect(await queue(w.device)).toEqual([]);
        expect(await copySteps(w.device, item)).toEqual({ [changed]: 100 });
      }
    },
    TIMEOUT,
  );
});
