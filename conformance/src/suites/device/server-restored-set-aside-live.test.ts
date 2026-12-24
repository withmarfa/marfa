import { DatabaseSync } from "node:sqlite";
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

function change(store: string, sql: string): void {
  const db = new DatabaseSync(store);
  try {
    expect(db.prepare(sql).run().changes).toBe(1);
  } finally {
    db.close();
  }
}

const CUT_SHORT = "UPDATE recoveries SET copy = substr(copy, 1, 20)";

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

  it(
    "holds a carried edit whose record of what it was compared with is cut short, and sends it once released",
    async () => {
      const { w, id } = await keptEdit("aside-edit-cut");
      change(w.device.store, CUT_SHORT);
      const aside = await setAsideDamaged(w, "table_rows");
      expect([aside.carried, aside.whole, aside.record_unread]).toEqual([
        1,
        false,
        1,
      ]);
      value(await w.device.hydrate(["core.note"], "library"));
      value(await w.device.release({ reason: "record_unread" }));
      expect((await sent(w.device)).answered).toBe(1);
      expect(await title(w.client(), id)).toBe("mine");
    },
    TIMEOUT,
  );

  it(
    "holds a released edit again where the record of what it was compared with does not read at a drain",
    async () => {
      const { w, id } = await keptEdit("drain-edit-cut");
      change(w.device.store, CUT_SHORT);
      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      const [held] = await queue(w.device);
      expect([held?.item_id, held?.verdict, held?.reason]).toEqual([
        id,
        "blocked",
        "record_unread",
      ]);
      expect(await title(w.client(), id)).toBe("first");

      const write = held?.id ?? "";
      expect(value(await w.device.withdraw(write))).toEqual([write]);
      expect(await queue(w.device)).toEqual([]);
    },
    TIMEOUT,
  );

  it(
    "sends without its base only the row whose base did not read when a carried row write is released",
    async () => {
      const w = await world("aside-rows-one-base");
      const [read, lost] = [uuidv7(), uuidv7()];
      const { type, items } = await steps(w.client(), "aside-rows-one-base", [
        [put(read, 1), put(lost, 1)],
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
      value(
        await w.device.writeRows(item, "steps", [put(read, 2), put(lost, 2)]),
      );
      expect((await sent(w.device)).answered).toBe(1);
      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      await hold();
      expect(await keptBlocked(w.device)).toEqual([["write_rows", item]]);
      const compared = (await serverRows(w.client(), item))[read];

      change(w.device.store, `DELETE FROM row_bases WHERE id = '${lost}'`);
      const aside = await setAsideDamaged(w, "table_rows");
      expect([aside.carried, aside.whole, aside.record_unread]).toEqual([
        1,
        false,
        1,
      ]);
      await hold();
      const from = w.rowWrites.length;
      value(await w.device.release({ reason: "record_unread" }));
      expect((await sent(w.device)).answered).toBe(1);

      const [operations] = rowWritesTo(w, item, from);
      expect(operations).toHaveLength(2);
      expect(operations).toEqual(
        expect.arrayContaining([
          { ...put(read, 2), ...named(compared) },
          put(lost, 2),
        ]),
      );
      const rows = await serverRows(w.client(), item);
      expect([rows[read]?.values.count, rows[lost]?.values.count]).toEqual([
        2, 2,
      ]);
    },
    TIMEOUT,
  );

  it(
    "puts back whole on the next release a row patched without a base that another writer deleted, with the row sent beside it",
    async () => {
      const w = await world("aside-rows-gone");
      const [read, lost] = [uuidv7(), uuidv7()];
      const { type, items } = await steps(w.client(), "aside-rows-gone", [
        [put(read, 1), put(lost, 1)],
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
      const patch = {
        op: "patch",
        id: lost,
        values: { note: "mine" },
      } as const;
      value(await w.device.writeRows(item, "steps", [put(read, 2), patch]));
      expect((await sent(w.device)).answered).toBe(1);
      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      await hold();
      const compared = (await serverRows(w.client(), item))[read];

      change(w.device.store, `DELETE FROM row_bases WHERE id = '${lost}'`);
      await setAsideDamaged(w, "table_rows");
      await hold();
      const removed = await w.client().writeRows(item, "steps", {
        operations: [{ op: "delete", id: lost }],
      });
      expect(removed.status, JSON.stringify(removed.error)).toBe(200);
      const from = w.rowWrites.length;
      value(await w.device.release({ reason: "record_unread" }));
      value(await w.device.drain());
      expect(await keptBlocked(w.device)).toEqual([["write_rows", item]]);
      expect(value(await w.device.release({ reason: "server_restored" }))).toBe(
        1,
      );
      expect((await sent(w.device)).answered).toBe(1);

      const guarded = { ...put(read, 2), ...named(compared) };
      const whole = { count: 1, note: "mine" };
      const sends = rowWritesTo(w, item, from);
      expect(sends).toHaveLength(2);
      expect(sends[0]).toHaveLength(2);
      expect(sends[0]).toEqual(expect.arrayContaining([guarded, patch]));
      expect(sends[1]).toHaveLength(2);
      expect(sends[1]).toEqual(
        expect.arrayContaining([
          guarded,
          { op: "put", id: lost, values: whole, version: 0 },
        ]),
      );
      const rows = await serverRows(w.client(), item);
      expect([rows[read]?.values.count, rows[lost]?.values]).toEqual([
        2,
        whole,
      ]);
    },
    TIMEOUT,
  );
});
