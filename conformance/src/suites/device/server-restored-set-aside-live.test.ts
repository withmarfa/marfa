import { v7 as uuidv7 } from "uuid";
import { describe, expect, it } from "vitest";
import { damageTable } from "./harness.js";
import {
  expired,
  keptBlocked,
  named,
  note,
  put,
  queue,
  rowWritesTo,
  sent,
  serverRows,
  steps,
  TIMEOUT,
  title,
  value,
  world,
  type World,
} from "./server-restored.shared.js";

/** Sets aside the store, damaged outside its queue, and answers what the device said of it. */
async function setAsideDamaged(w: World, table: string) {
  damageTable(w.device.store, table);
  return value(await w.device.setAside());
}

async function keptEdit(label: string): Promise<{ w: World; id: string }> {
  const w = await world(label);
  const { id } = await note(w.client(), "first");
  value(await w.device.catchUp());
  const image = await w.original.image();
  value(
    await w.device.update(id, { properties: { title: "mine" }, version: 1 }),
  );
  expect((await sent(w.device)).answered).toBe(1);
  await w.restore(image);
  expect(expired(await w.device.catchUp())).toBe("copy_expired");
  value(await w.device.hydrate(["core.note"], "library"));
  expect(await keptBlocked(w.device)).toEqual([["update_item", id]]);
  return { w, id };
}

describe("a store set aside while it holds writes a restored server lost", () => {
  it(
    "sends a carried row write on the row it was compared with, and leaves the row another writer changed since",
    async () => {
      const w = await world("aside-kept-rows");
      const row = uuidv7();
      const { type, items } = await steps(w.client(), "aside-kept-rows", [
        [put(row, 1)],
      ]);
      const item = items[0] ?? "";
      const hold = async () => {
        value(await w.device.hydrate([type], "library"));
        value(await w.device.holdTable(type, "steps"));
        value(await w.device.fillTables());
      };
      await hold();
      value(await w.device.catchUp());
      const image = await w.original.image();
      value(await w.device.writeRows(item, "steps", [put(row, 2)]));
      expect((await sent(w.device)).answered).toBe(1);
      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      await hold();
      expect(await keptBlocked(w.device)).toEqual([["write_rows", item]]);
      const compared = (await serverRows(w.client(), item))[row];

      const aside = await setAsideDamaged(w, "table_rows");
      expect([aside.carried, aside.whole, aside.record_unread]).toEqual([
        1,
        true,
        0,
      ]);
      await hold();
      expect(await keptBlocked(w.device)).toEqual([["write_rows", item]]);
      const theirs = await w.client().writeRows(item, "steps", {
        operations: [{ op: "patch", id: row, values: { count: 5 } }],
      });
      expect(theirs.status, JSON.stringify(theirs.error)).toBe(200);
      const from = w.rowWrites.length;

      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());

      expect(rowWritesTo(w, item, from)).toEqual([
        [{ ...put(row, 2), ...named(compared) }],
      ]);
      expect(
        (await serverRows(w.client(), item))[row]?.values.count,
        "the released write replaced the row another writer changed since",
      ).toBe(5);
      expect(await keptBlocked(w.device)).toEqual([["write_rows", item]]);
    },
    TIMEOUT,
  );

  it(
    "leaves a field another writer changed since where a carried edit is released, keeping the person's value on a copy",
    async () => {
      const { w, id } = await keptEdit("aside-kept-edit");
      const aside = await setAsideDamaged(w, "table_rows");
      expect([aside.carried, aside.whole, aside.record_unread]).toEqual([
        1,
        true,
        0,
      ]);
      value(await w.device.hydrate(["core.note"], "library"));
      const theirs = await w
        .client()
        .updateItem(id, { version: 1, properties: { title: "theirs" } });
      expect(theirs.ok, JSON.stringify(theirs.error)).toBe(true);

      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());

      expect(
        await title(w.client(), id),
        "the released edit replaced the title another writer set since",
      ).toBe("theirs");
      value(await w.device.catchUp());
      const titles = value(await w.device.list()).map(
        (item) => item.properties.title,
      );
      expect(titles.sort()).toEqual(["mine", "theirs"]);
    },
    TIMEOUT,
  );

  it(
    "holds a carried edit whose record of what it was compared with does not read",
    async () => {
      const { w, id } = await keptEdit("aside-edit-unread");
      const aside = await setAsideDamaged(w, "recoveries");
      expect([aside.carried, aside.whole, aside.record_unread]).toEqual([
        1,
        false,
        1,
      ]);
      value(await w.device.hydrate(["core.note"], "library"));
      expect(value(await w.device.release({ reason: "server_restored" }))).toBe(
        0,
      );
      value(await w.device.drain());
      expect(
        (await queue(w.device)).map((write) => [write.item_id, write.reason]),
      ).toEqual([[id, "record_unread"]]);
      expect(await title(w.client(), id)).toBe("first");
    },
    TIMEOUT,
  );
});
