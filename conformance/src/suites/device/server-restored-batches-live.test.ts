import { v7 as uuidv7 } from "uuid";
import { describe, expect, it } from "vitest";
import {
  copySteps,
  expired,
  type Operation,
  put,
  queue,
  sent,
  serverRows,
  serverSteps,
  steps,
  TIMEOUT,
  value,
  world,
  type World,
} from "./server-restored.shared.js";

interface Table {
  w: World;
  type: string;
  item: string;
  row: string;
  /** Sends one row write of the device, read back by no catch-up. */
  write(operation: Operation): Promise<void>;
  /** Another client's write, which the device hears of only from the server. */
  theirs(operation: Operation): Promise<void>;
}

/** A device that holds one table whole, level with the server's log. */
async function table(label: string): Promise<Table> {
  const w = await world(label);
  const row = uuidv7();
  const { type, items } = await steps(w.client(), label, [[put(row, 1)]], {
    third: { type: "string" },
  });
  const item = items[0] ?? "";
  value(await w.device.hydrate([type, "core.note"], "library"));
  value(await w.device.holdTable(type, "steps"));
  value(await w.device.catchUp());
  return {
    w,
    type,
    item,
    row,
    async write(operation) {
      value(await w.device.writeRows(item, "steps", [operation]));
      expect((await sent(w.device)).answered).toBe(1);
    },
    async theirs(operation) {
      const written = await w
        .client()
        .writeRows(item, "steps", { operations: [operation] });
      expect(written.ok, JSON.stringify(written.error)).toBe(true);
    },
  };
}

const patch = (id: string, values: Record<string, unknown>): Operation => ({
  op: "patch",
  id,
  values,
});

/** The operations kept for the person, after the device has met the server until it is current. */
async function keptAfter({ w, type }: Table): Promise<unknown[]> {
  if (expired(await w.device.catchUp()) !== "caught up") {
    value(await w.device.hydrate([type, "core.note"], "library"));
    value(await w.device.fillTables());
    expect(expired(await w.device.catchUp())).toBe("caught up");
  }
  return (await queue(w.device))
    .filter((write) => write.reason === "server_restored")
    .flatMap((write) => (write.body as { operations: unknown[] }).operations);
}

async function valuesOf({ w, item, row }: Table): Promise<unknown> {
  return (await serverRows(w.client(), item))[row]?.values;
}

describe("a row write the server's change log does not list", () => {
  it(
    "keeps the columns that patches before the restore set, wherever among three patches the restore comes",
    async () => {
      const patches = [{ note: "one" }, { third: "two" }, { count: 3 }];
      const of = (some: Record<string, unknown>[]) =>
        Object.assign({}, ...some) as Record<string, unknown>;
      // The restored server takes a patch only where its log is level with the copy's cursor, which a second drain moves past the first patch.
      for (const [before, taken] of [
        [1, { count: 1, third: "two" }],
        [2, { count: 1 }],
      ] as const) {
        const held = await table(`rows-unlisted-${String(before)}`);
        const { w, item, row } = held;
        const image = await w.image();
        for (const [at, values] of patches.entries()) {
          if (at === before) await w.restore(image);
          value(await w.device.writeRows(item, "steps", [patch(row, values)]));
          await w.device.drain();
        }
        const lost = patches.slice(0, before);
        expect(await keptAfter(held)).toEqual([patch(row, of(lost))]);
        expect(await valuesOf(held)).toEqual(taken);

        value(await w.device.release({ reason: "server_restored" }));
        value(await w.device.drain());
        expect(await valuesOf(held)).toEqual(of(patches));
      }
    },
    TIMEOUT * 2,
  );

  it(
    "keeps a put with the server's later patch laid on it, and nothing a later put replaced",
    async () => {
      const held = await table("rows-unlisted-put");
      const { w, row } = held;
      const image = await w.image();
      const lost = { op: "put", id: row, values: { count: 5, note: "lost" } };
      await held.write(lost);
      await w.restore(image);
      await held.write(patch(row, { count: 7 }));
      expect(await keptAfter(held)).toEqual([
        { ...lost, values: { count: 7, note: "lost" } },
      ]);
      expect(await valuesOf(held)).toEqual({ count: 7 });

      const over = await table("rows-unlisted-over");
      const before = await over.w.image();
      await over.write(patch(over.row, { count: 5, note: "lost" }));
      await over.w.restore(before);
      await over.write(put(over.row, 7));
      expect(await keptAfter(over)).toEqual([]);
      expect(await valuesOf(over)).toEqual({ count: 7 });
    },
    TIMEOUT * 2,
  );

  it(
    "keeps no column that a later patch still to be answered sets",
    async () => {
      const held = await table("rows-unlisted-unanswered");
      const { w, item, row } = held;
      const image = await w.image();
      await held.write(patch(row, { note: "lost", third: "lost" }));
      await w.restore(image);
      const later = patch(row, { note: "later" });
      value(await w.device.writeRows(item, "steps", [later]));
      w.loseAnswers((method) => method !== "GET");
      await w.device.drain();
      w.loseAnswers(() => false);
      expect(await keptAfter(held)).toEqual([patch(row, { third: "lost" })]);
      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      expect(await valuesOf(held)).toEqual({
        count: 1,
        note: "later",
        third: "lost",
      });
    },
    TIMEOUT,
  );

  it(
    "keeps the row a put left where the copy held no rows of its table when the server answered it",
    async () => {
      const held = await table("rows-unlisted-owed");
      const { w, type, item, row } = held;
      value(await w.device.hydrate([type, "core.note"], "library"));
      const image = await w.image();
      // The table is still to be filled, so the write goes over no row.
      await held.write(put(row, 5));
      await w.restore(image);
      const slice = [type, "core.note", "core.task"];
      value(await w.device.hydrate(slice, "library"));
      value(await w.device.fillTables());
      expect(
        (await queue(w.device)).map((write) => [write.reason, write.body]),
      ).toEqual([["server_restored", { operations: [put(row, 5)] }]]);
      expect(await copySteps(w.device, item)).toEqual({ [row]: 5 });
    },
    TIMEOUT,
  );

  it(
    "keeps the rows of a type made since the backup behind the create of their item, once the type is back",
    async () => {
      const w = await world("rows-unlisted-type");
      const image = await w.image();
      const { type } = await steps(w.client(), "rows-unlisted-type", []);
      value(await w.device.hydrate([type], "library"));
      value(await w.device.holdTable(type, "steps"));
      const made = value(
        await w.device.create({ type, properties: { title: "made" } }),
      );
      await sent(w.device);
      const item = made.item_id ?? "";
      const row = uuidv7();
      value(await w.device.writeRows(item, "steps", [put(row, 5)]));
      await sent(w.device);

      await w.restore(image);
      expect(expired(await w.device.catchUp())).toBe("copy_expired");
      await steps(w.client(), "rows-unlisted-type", []);
      value(await w.device.hydrate([type], "library"));
      value(await w.device.fillTables());
      const [create, rows] = (await queue(w.device)).filter(
        (write) => write.reason === "server_restored",
      );
      expect(create?.kind).toBe("create_item");
      expect(rows).toMatchObject({
        body: { operations: [put(row, 5)] },
        depends_on: [create?.id],
      });
      value(await w.device.release({ reason: "server_restored" }));
      value(await w.device.drain());
      expect(await serverSteps(w.client(), item)).toEqual({ [row]: 5 });
    },
    TIMEOUT,
  );
});

describe("a row write the server's change log lists", () => {
  it(
    "keeps nothing where the copy filled again before a catch-up and another client put the row, and goes on sending the table's writes",
    async () => {
      for (const restored of [false, true]) {
        const held = await table(`rows-listed-${String(restored)}`);
        const { w, type, item, row } = held;
        const image = await w.image();
        await held.write(put(row, 5));
        if (restored) await w.restore(image);
        const batches = `GET /items/${item}/tables/steps/batches`;
        const from = w.sent.length;
        const slice = [type, "core.note", "core.task"];
        value(await w.device.hydrate(slice, "library"));
        await held.theirs(put(row, 9));
        value(await w.device.fillTables());
        expect(
          w.sent.slice(from).filter((sent) => sent === batches),
        ).toHaveLength(1);
        // The witness: the restored server lists no batch of the write.
        expect(
          (await queue(w.device)).map((write) => [write.reason, write.body]),
        ).toEqual(
          restored ? [["server_restored", { operations: [put(row, 5)] }]] : [],
        );
        if (restored) continue;
        expect(await copySteps(w.device, item)).toEqual({ [row]: 9 });
        await held.write(patch(row, { note: "later" }));
        expect(await valuesOf(held)).toEqual({ count: 9, note: "later" });
      }
    },
    TIMEOUT * 2,
  );

  it(
    "finds no restore where another client changed the row after a write whose answer came once the copy had filled past its event",
    async () => {
      const held = await table("rows-listed-late");
      const { w, type, item, row } = held;
      value(
        await w.device.writeRows(item, "steps", [patch(row, { count: 5 })]),
      );
      w.loseAnswers((method) => method !== "GET");
      await w.device.drain();
      w.loseAnswers(() => false);
      value(await w.device.catchUp());
      value(
        await w.device.hydrate([type, "core.note", "core.task"], "library"),
      );
      value(await w.device.fillTables());
      await held.theirs(patch(row, { count: 9 }));
      expect((await sent(w.device)).answered).toBe(1);
      expect(expired(await w.device.catchUp())).toBe("caught up");
      expect(await queue(w.device)).toEqual([]);
      expect(await copySteps(w.device, item)).toEqual({ [row]: 9 });
    },
    TIMEOUT,
  );
});
