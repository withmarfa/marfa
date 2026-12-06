import { DatabaseSync } from "node:sqlite";
import { v7 as uuidv7 } from "uuid";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import type { MarfaClient } from "../../client/api.js";
import { CliDevice, newStore } from "../../device/cli-adapter.js";
import type { Outcome, QueuedWrite } from "../../device/protocol.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { QUIET_SCHEDULE, quiet } from "../../utils/moved-clock.js";
import { clientsFor } from "../../utils/own-blob-server.js";
import { asStoreBeforeRestoredAt, requireBinary } from "./harness.js";

let server: FreshServer;
let working: MarfaClient;
let counter = 0;

beforeAll(async () => {
  const signal = AbortSignal.timeout(FRESH_SERVER_TIMEOUT_MS);

  server = await bootFreshServer("device-row-versions", QUIET_SCHEDULE);
  ({ working } = clientsFor(server));
  await quiet(server, ["event-log-cleanup"], signal);
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server.stop();
}, FRESH_SERVER_TIMEOUT_MS);

function value<T>(answer: Outcome<T>): T {
  expect(answer.ok, JSON.stringify(answer)).toBe(true);
  if (!answer.ok) throw new Error(answer.refusal.raw);
  return answer.value;
}

async function tableType(): Promise<string> {
  counter += 1;
  const id = `user.row-versions-${String(counter)}`;
  const made = await working.registerType({
    id,
    fields: { title: { type: "string" } },
    tables: {
      steps: {
        columns: { count: { type: "integer" }, note: { type: "string" } },
      },
    },
  } as never);
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  return id;
}

async function itemOf(type: string): Promise<string> {
  const made = await working.createItem({
    type,
    properties: { title: "Steps" },
  } as never);
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  return made.data.item.id;
}

async function write(
  item: string,
  operations: Record<string, unknown>[],
): Promise<void> {
  const answer = await working.writeRows(item, "steps", { operations });
  expect(answer.status, JSON.stringify(answer.error)).toBe(200);
}

interface Row {
  id: string;
  values: Record<string, unknown>;
  version?: number;
}

async function serverRows(item: string): Promise<Map<string, Row>> {
  const answer = await working.listRows(item, "steps", { limit: 1000 });
  expect(answer.status, JSON.stringify(answer.error)).toBe(200);
  return new Map(answer.data!.data.map((row) => [row.id, row]));
}

async function deviceRows(
  device: CliDevice,
  item: string,
): Promise<Map<string, Row>> {
  const page = value(
    await device.tableRead<{ data: Row[] }>([
      "list",
      item,
      "steps",
      "--limit",
      "1000",
    ]),
  );
  expect(page.held).toBe(true);
  return new Map(page.data.map((row) => [row.id, row]));
}

async function holding(type: string, label: string): Promise<CliDevice> {
  counter += 1;
  const device = new CliDevice({
    binary: requireBinary(),
    store: newStore(`row-versions-${label}-${String(counter)}`),
    url: server.apiUrl,
    key: server.workingKey,
  });
  value(await device.hydrate([type], "library"));
  value(await device.holdTable(type, "steps"));
  return device;
}

async function queued(device: CliDevice, id: string): Promise<QueuedWrite> {
  const found = value(await device.queue()).find((entry) => entry.id === id);
  expect(found, `the write ${id} left the queue`).toBeDefined();
  return found!;
}

async function operationsOf(
  device: CliDevice,
  id: string,
): Promise<Record<string, unknown>[]> {
  return (
    (await queued(device, id)).body as {
      operations: Record<string, unknown>[];
    }
  ).operations;
}

async function queue(
  device: CliDevice,
  item: string,
  operations: Record<string, unknown>[],
): Promise<string> {
  return value(await device.writeRows(item, "steps", operations)).id;
}

async function drained(
  device: CliDevice,
  ids: string[],
): Promise<(string | null | undefined)[]> {
  const report = value(await device.drain());
  return ids.map(
    (id) => report.verdicts.find((entry) => entry.id === id)?.verdict,
  );
}

describe("a device and the version of a row", () => {
  it("answers each held row's version from a fill and an event, and none for a row only a waiting write made", async () => {
    const type = await tableType();
    const item = await itemOf(type);
    const row = uuidv7();
    await write(item, [{ op: "put", id: row, values: { count: 1 } }]);
    const device = await holding(type, "read");
    const filled = (await serverRows(item)).get(row)!.version;
    expect((await deviceRows(device, item)).get(row)!.version).toBe(filled);

    await write(item, [{ op: "patch", id: row, values: { count: 2 } }]);
    value(await device.catchUp());
    const changed = (await serverRows(item)).get(row)!.version;
    expect(changed).toBeGreaterThan(filled!);
    expect((await deviceRows(device, item)).get(row)!.version).toBe(changed);

    const made = uuidv7();
    await queue(device, item, [
      { op: "patch", id: row, values: { count: 3 } },
      { op: "put", id: made, values: { count: 1 } },
    ]);
    const waiting = await deviceRows(device, item);
    expect(waiting.get(row)).toMatchObject({
      values: { count: 3 },
      version: changed,
    });
    expect(waiting.get(made)).not.toHaveProperty("version");
  });

  it("sends a queued delete with the version it read, and keeps a row another writer changed since", async () => {
    const type = await tableType();
    const item = await itemOf(type);
    const [same, moved, other] = [uuidv7(), uuidv7(), uuidv7()];
    await write(
      item,
      [same, moved, other].map((id) => ({
        op: "put",
        id,
        values: { count: 1 },
      })),
    );
    const device = await holding(type, "stale");
    const read = await serverRows(item);
    const first = await queue(device, item, [
      { op: "delete", id: same },
      { op: "delete", id: moved },
    ]);
    const second = await queue(device, item, [{ op: "delete", id: other }]);
    expect(await operationsOf(device, first)).toEqual([
      { op: "delete", id: same, version: read.get(same)!.version },
      { op: "delete", id: moved, version: read.get(moved)!.version },
    ]);
    await write(
      item,
      [moved, other].map((id) => ({
        op: "patch",
        id,
        values: { note: "theirs" },
      })),
    );
    const theirs = await serverRows(item);

    expect(await drained(device, [first, second])).toEqual([
      "refused",
      "refused",
    ]);
    // A refused write is kept whole, and its refusal names its own rows alone.
    const kept = await queued(device, first);
    expect(kept.reason).toBe("row_changed");
    expect(JSON.parse(kept.answer!)).toMatchObject({
      error: {
        code: "row_changed",
        details: {
          operation: 1,
          rows: [
            { operation: 1, id: moved, version: theirs.get(moved)!.version },
          ],
        },
      },
    });
    expect(
      (JSON.parse(kept.answer!) as { error: { details: { rows: unknown[] } } })
        .error.details.rows,
    ).toHaveLength(1);
    expect((await serverRows(item)).size).toBe(3);
    value(await device.catchUp());
    const held = await deviceRows(device, item);
    expect(held.get(moved)!.values).toEqual({ count: 1, note: "theirs" });
    expect(held.get(other)!.values).toEqual({ count: 1, note: "theirs" });
    expect(held.has(same)).toBe(true);
  });

  it("sends the version a caller names, though the copy holds a later one", async () => {
    const type = await tableType();
    const item = await itemOf(type);
    const row = uuidv7();
    await write(item, [{ op: "put", id: row, values: { count: 1 } }]);
    const device = await holding(type, "named");
    const seen = (await deviceRows(device, item)).get(row)!.version!;
    await write(item, [{ op: "patch", id: row, values: { count: 2 } }]);
    value(await device.catchUp());
    const deleted = await queue(device, item, [
      { op: "delete", id: row, version: seen },
    ]);
    expect(await operationsOf(device, deleted)).toEqual([
      { op: "delete", id: row, version: seen },
    ]);
    expect(await drained(device, [deleted])).toEqual(["refused"]);
    expect((await serverRows(item)).get(row)!.values).toEqual({ count: 2 });
  });

  it("sends a delete queued behind this device's own writes with the version they made", async () => {
    const type = await tableType();
    const [item, between] = [await itemOf(type), await itemOf(type)];
    const [patched, replaced] = [uuidv7(), uuidv7()];
    await write(
      item,
      [patched, replaced].map((id) => ({
        op: "put",
        id,
        values: { count: 1 },
      })),
    );
    const device = await holding(type, "own");
    const first = await queue(device, item, [
      { op: "patch", id: patched, values: { count: 2 } },
      { op: "put", id: replaced, values: { count: 2 } },
    ]);
    // A write to another item between them keeps the delete out of the batch.
    const apart = await queue(device, between, [
      { op: "put", id: uuidv7(), values: { count: 1 } },
    ]);
    const deletes = await queue(device, item, [
      { op: "delete", id: patched },
      { op: "delete", id: replaced },
    ]);
    const read = await operationsOf(device, deletes);
    expect(await drained(device, [first, apart, deletes])).toEqual([
      "accepted",
      "accepted",
      "accepted",
    ]);
    const sent = await operationsOf(device, deletes);
    expect(sent[0]!.version).toBeGreaterThan(read[0]!.version as number);
    expect(sent[1]!.version).toBe(sent[0]!.version);
    expect((await serverRows(item)).size).toBe(0);

    // Queued once the answer is in and before the event, a delete names the version the answer gave.
    const row = uuidv7();
    await write(item, [{ op: "put", id: row, values: { count: 1 } }]);
    value(await device.catchUp());
    const edit = await queue(device, item, [
      { op: "patch", id: row, values: { count: 2 } },
    ]);
    expect(await drained(device, [edit])).toEqual(["accepted"]);
    const after = await queue(device, item, [{ op: "delete", id: row }]);
    expect((await operationsOf(device, after))[0]!.version).toBe(
      (await serverRows(item)).get(row)!.version,
    );
    expect(await drained(device, [after])).toEqual(["accepted"]);
  });

  it("names no version in a delete of a row only a waiting write made, until the server takes that write", async () => {
    const type = await tableType();
    const [item, between] = [await itemOf(type), await itemOf(type)];
    const device = await holding(type, "made");
    const row = uuidv7();
    const made = await queue(device, item, [
      { op: "put", id: row, values: { count: 1 } },
    ]);
    const apart = await queue(device, between, [
      { op: "put", id: uuidv7(), values: { count: 1 } },
    ]);
    const deleted = await queue(device, item, [{ op: "delete", id: row }]);
    expect(await operationsOf(device, deleted)).toEqual([
      { op: "delete", id: row },
    ]);
    expect(await drained(device, [made, apart, deleted])).toEqual([
      "accepted",
      "accepted",
      "accepted",
    ]);
    const answer = JSON.parse((await queued(device, made)).answer!) as {
      results: { version: number }[];
    };
    expect(await operationsOf(device, deleted)).toEqual([
      { op: "delete", id: row, version: answer.results[0]!.version },
    ]);
    expect((await serverRows(item)).size).toBe(0);
  });

  it("refuses a delete queued behind its own patch where another writer changed the row first", async () => {
    const type = await tableType();
    const [item, between] = [await itemOf(type), await itemOf(type)];
    const row = uuidv7();
    await write(item, [{ op: "put", id: row, values: { count: 1 } }]);
    const device = await holding(type, "between");
    const edit = await queue(device, item, [
      { op: "patch", id: row, values: { count: 2 } },
    ]);
    const apart = await queue(device, between, [
      { op: "put", id: uuidv7(), values: { count: 1 } },
    ]);
    const deleted = await queue(device, item, [{ op: "delete", id: row }]);
    await write(item, [{ op: "patch", id: row, values: { note: "theirs" } }]);
    expect(await drained(device, [edit, apart, deleted])).toEqual([
      "accepted",
      "accepted",
      "refused",
    ]);
    expect((await serverRows(item)).get(row)!.values).toEqual({
      count: 2,
      note: "theirs",
    });
  });

  it("reads a row again once its delete is refused, so the next delete is taken", async () => {
    const type = await tableType();
    const item = await itemOf(type);
    const row = uuidv7();
    await write(item, [{ op: "put", id: row, values: { count: 1 } }]);
    const device = await holding(type, "again");
    const given = (await serverRows(item)).get(row)!.version;
    // A copy behind the server with no event left to move it on.
    const db = new DatabaseSync(device.store);
    try {
      db.exec("UPDATE table_rows SET version = 1");
    } finally {
      db.close();
    }
    const refused = await queue(device, item, [{ op: "delete", id: row }]);
    expect(await drained(device, [refused])).toEqual(["refused"]);

    expect((await deviceRows(device, item)).get(row)!.version).toBe(given);
    const deleted = await queue(device, item, [{ op: "delete", id: row }]);
    expect(await drained(device, [deleted])).toEqual(["accepted"]);
    expect((await serverRows(item)).size).toBe(0);
  });

  it("fills a held table again after an upgrade from a store without row versions, and its delete is taken", async () => {
    const type = await tableType();
    const item = await itemOf(type);
    const [row, made] = [uuidv7(), uuidv7()];
    await write(item, [{ op: "put", id: row, values: { count: 1 } }]);
    const device = await holding(type, "upgrade");
    const waiting = await queue(device, item, [
      { op: "put", id: made, values: { count: 1 } },
    ]);
    // The store as the schema before row versions had it.
    asStoreBeforeRestoredAt(device.store);
    const db = new DatabaseSync(device.store);
    try {
      db.exec(
        `ALTER TABLE table_rows DROP COLUMN version;
         ALTER TABLE rows_beneath DROP COLUMN version;
         ALTER TABLE rows_laid DROP COLUMN version;
         ALTER TABLE rows_laid DROP COLUMN previous;
         PRAGMA user_version = 16;`,
      );
    } finally {
      db.close();
    }

    // Such a store held no `restored_at` either, so the same upgrade owes a refill.
    expect(value(await device.hydrate([type], "library")).in_place).toBe(true);
    value(await device.catchUp());
    const held = await deviceRows(device, item);
    expect(held.get(row)!.version).toBe(
      (await serverRows(item)).get(row)!.version,
    );
    expect(held.get(made)).toMatchObject({ values: { count: 1 } });
    const deleted = await queue(device, item, [{ op: "delete", id: row }]);
    expect(await drained(device, [waiting, deleted])).toEqual([
      "accepted",
      "accepted",
    ]);
    expect([...(await serverRows(item)).keys()]).toEqual([made]);
  });
});
