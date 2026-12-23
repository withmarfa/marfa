import { randomUUID } from "node:crypto";
import { v7 as uuidv7 } from "uuid";
import { describe, expect, it } from "vitest";
import {
  batchOf,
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
    "keeps the rows this device wrote since the backup where a catch-up after a hydration did not fill the table and the server was then restored",
    async () => {
      const w = await world("restored-rows-unfilled");
      const lost = await written(w, "restored-rows-unfilled");
      value(await w.device.hydrate([lost.type], "library"));
      w.answerInstead((method, path) =>
        method === "GET" && path === `/items/${lost.item}/tables`
          ? {
              status: 503,
              body: { error: { code: "unavailable", message: "try later" } },
            }
          : undefined,
      );
      value(await w.device.catchUp());
      expect(w.sent).toContain(`GET /items/${lost.item}/tables`);
      w.answerInstead(() => undefined);

      await w.restore(lost.image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate([lost.type], "library"));
      value(await w.device.fillTables());
      await keptAndPutBack(w, lost);
    },
    TIMEOUT,
  );

  it(
    "keeps a row as this device's undos, newest first, left it where the copy had dropped the table and the server was restored to before them",
    async () => {
      const w = await world("restored-rows-undone");
      const row = uuidv7();
      const { type, items } = await steps(w.client(), "restored-rows-undone", [
        [put(row, 1)],
      ]);
      const item = items[0] ?? "";
      value(await w.device.hydrate([type], "library"));
      value(await w.device.holdTable(type, "steps"));
      value(await w.device.catchUp());
      const wrote = async (count: number): Promise<string> => {
        const { id } = value(
          await w.device.writeRows(item, "steps", [put(row, count)]),
        );
        expect(value(await w.device.drain()).answered).toBe(1);
        return batchOf(w.device, id);
      };
      const first = await wrote(20);
      value(await w.device.catchUp());
      const image = await w.image();

      value(await w.device.hydrate([type], "library"));
      const second = await wrote(300);
      for (const batch of [second, first]) {
        value(await w.device.undoRows(item, "steps", batch));
        expect((await sent(w.device)).answered).toBe(1);
      }
      expect(await serverSteps(w.client(), item)).toEqual({ [row]: 1 });

      await w.restore(image);
      expect(await serverSteps(w.client(), item)).toEqual({ [row]: 20 });
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      value(await w.device.hydrate([type], "library"));
      value(await w.device.fillTables());
      expect(await keptBlocked(w.device)).toEqual([["write_rows", item]]);
      expect(await copySteps(w.device, item)).toEqual({ [row]: 1 });
    },
    TIMEOUT,
  );

  it(
    "keeps nothing of a row whose batches this device undid, another client's included, before the copy filled again from a server never restored",
    async () => {
      const w = await world("rows-undone-to-none");
      const [row, other] = [uuidv7(), uuidv7()];
      const { type, items } = await steps(w.client(), "rows-undone-to-none", [
        [put(other, 2)],
      ]);
      const item = items[0] ?? "";
      const theirs = await w.client().writeRows(item, "steps", {
        operations: [put(row, 1)],
      });
      expect(theirs.ok, JSON.stringify(theirs.error)).toBe(true);
      if (!theirs.ok) return;
      value(await w.device.hydrate([type], "library"));
      value(await w.device.holdTable(type, "steps"));
      value(await w.device.catchUp());
      const { id } = value(
        await w.device.writeRows(item, "steps", [put(row, 20)]),
      );
      expect(value(await w.device.drain()).answered).toBe(1);
      const mine = await batchOf(w.device, id);
      value(await w.device.catchUp());

      value(await w.device.hydrate([type], "library"));
      value(await w.device.fillTables());
      for (const batch of [mine, theirs.data.batch ?? ""]) {
        value(await w.device.undoRows(item, "steps", batch));
        expect((await sent(w.device)).answered).toBe(1);
      }
      expect(await serverSteps(w.client(), item)).toEqual({ [other]: 2 });

      value(await w.device.hydrate([type], "library"));
      value(await w.device.fillTables());
      expect(await keptBlocked(w.device)).toEqual([]);
      expect(await copySteps(w.device, item)).toEqual({ [other]: 2 });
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
