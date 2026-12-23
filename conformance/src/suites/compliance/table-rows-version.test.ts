import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { v7 as uuidv7 } from "uuid";
import { MarfaClient } from "../../client/api.js";
import type {
  ApiResponse,
  RowBatchAnswer,
  RowOperation,
  TestContext,
} from "../../client/types.js";
import { createTestContext, trackItem, cleanup } from "../../utils/setup.js";

let client: MarfaClient;
let ctx: TestContext;

beforeAll(async () => {
  ({ ctx, client } = await createTestContext(
    "compliance",
    "table-rows-version",
  ));
});

afterAll(async () => {
  await cleanup(ctx);
});

let counter = 0;

async function ledger(): Promise<string> {
  counter += 1;
  const type = `user.rows-version-${counter}-${ctx.runId}`;
  const made = await client.registerType({
    id: type,
    fields: { title: { type: "string" } },
    tables: {
      lines: {
        columns: { amount: { type: "number" }, memo: { type: "string" } },
      },
    },
  } as never);
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  const item = await client.createItem({
    type,
    properties: { title: "Ledger" },
  } as never);
  expect(item.status, JSON.stringify(item.error)).toBe(201);
  trackItem(ctx, item.data.item.id);
  return item.data.item.id;
}

async function write(
  item: string,
  operations: RowOperation[],
): Promise<RowBatchAnswer> {
  const answered = await client.writeRows(item, "lines", { operations });
  expect(answered.status, JSON.stringify(answered.error)).toBe(200);
  return answered.data;
}

async function put(
  item: string,
  id: string,
  values: Record<string, unknown>,
): Promise<number> {
  const answered = await write(item, [{ op: "put", id, values }]);
  return answered.results[0]!.version!;
}

async function held(item: string, id: string) {
  const read = await client.getRow(item, "lines", id);
  expect(read.status, JSON.stringify(read.error)).toBe(200);
  return read.data;
}

function refusal(answered: ApiResponse<unknown>) {
  return {
    status: answered.status,
    code: answered.error?.error.code,
    details: answered.error?.error.details,
  };
}

describe("a row's version", () => {
  it("answers a row's version on a read and a page, with or without columns, and in a batch's results", async () => {
    const item = await ledger();
    const row = uuidv7();
    const made = await write(item, [
      { op: "put", id: row, values: { amount: 1, memo: "a" } },
    ]);
    const version = made.results[0]!.version!;
    expect(Number.isSafeInteger(version)).toBe(true);
    expect(made.results[0]).not.toHaveProperty("previous_version");

    expect((await held(item, row)).version).toBe(version);
    const chosen = await client.getRow(item, "lines", row, "amount");
    expect(chosen.ok && chosen.data.version).toBe(version);
    const page = await client.listRows(item, "lines", { columns: "memo" });
    expect(page.ok && page.data.data[0]!.version).toBe(version);

    const patched = await write(item, [
      { op: "patch", id: row, values: { amount: 2 } },
    ]);
    expect(patched.results[0]).toMatchObject({
      outcome: "patched",
      previous_version: version,
    });
    expect(patched.results[0]!.version).toBeGreaterThan(version);
    expect((await held(item, row)).version).toBe(patched.results[0]!.version);

    const deleted = await write(item, [{ op: "delete", id: row }]);
    expect(deleted.results).toEqual([{ id: row, outcome: "deleted" }]);
  });

  it("raises a row's version on each write that changes it, an undo included", async () => {
    const item = await ledger();
    const row = uuidv7();
    const before = Date.now();
    const made = await put(item, row, { amount: 1 });
    // The server runs on this machine and reads the same clock.
    expect(made).toBeGreaterThanOrEqual(before);

    const second = await write(item, [
      { op: "patch", id: row, values: { amount: 2 } },
    ]);
    const patched = second.results[0]!.version!;
    expect(patched).toBeGreaterThan(made);

    const replaced = await put(item, row, { amount: 3 });
    expect(replaced).toBeGreaterThan(patched);

    const batches = await client.listBatches(item, "lines");
    expect(batches.status, JSON.stringify(batches.error)).toBe(200);
    const last = await client.undoBatch(
      item,
      "lines",
      batches.data.data[0]!.id,
    );
    expect(last.status, JSON.stringify(last.error)).toBe(200);
    const after = await held(item, row);
    expect(after.values).toEqual({ amount: 2 });
    expect(after.version).toBeGreaterThan(replaced);
  });

  it("keeps a row's version through a write that leaves it as it is", async () => {
    const item = await ledger();
    const row = uuidv7();
    const made = await put(item, row, { amount: 1 });
    const same = await write(item, [
      { op: "put", id: row, values: { amount: 1 } },
      { op: "patch", id: row, values: { amount: 1 } },
    ]);
    const print = (await held(item, row)).fingerprint;
    const kept = {
      id: row,
      outcome: "unchanged",
      version: made,
      fingerprint: print,
      previous_version: made,
      previous_fingerprint: print,
    };
    expect(same.results).toEqual([kept, kept]);
    expect((await held(item, row)).version).toBe(made);
  });

  it("gives a row deleted and put again under its id a greater version", async () => {
    const item = await ledger();
    const row = uuidv7();
    const made = await put(item, row, { amount: 1 });
    await write(item, [{ op: "delete", id: row }]);
    const again = await put(item, row, { amount: 1 });
    expect(again).toBeGreaterThan(made);
    const stale = await client.writeRows(item, "lines", {
      operations: [{ op: "delete", id: row, version: made }],
    });
    expect(refusal(stale)).toMatchObject({ status: 409, code: "row_changed" });
    expect((await held(item, row)).version).toBe(again);
  });
});

describe("a delete that names the row's version", () => {
  it("applies a delete that names the row's version, and one that names none whatever the version", async () => {
    const item = await ledger();
    const [named, unnamed] = [uuidv7(), uuidv7()];
    const version = await put(item, named, { amount: 1 });
    await put(item, unnamed, { amount: 1 });
    await write(item, [{ op: "patch", id: unnamed, values: { amount: 2 } }]);
    const deleted = await write(item, [
      { op: "delete", id: named, version },
      { op: "delete", id: unnamed },
    ]);
    expect(deleted.results).toEqual([
      { id: named, outcome: "deleted" },
      { id: unnamed, outcome: "deleted" },
    ]);
    expect((await client.getRow(item, "lines", named)).status).toBe(404);
  });

  it("refuses a delete naming a version the row has left, naming each such row, and writes none of the batch", async () => {
    const item = await ledger();
    const [first, second, kept, added] = [
      uuidv7(),
      uuidv7(),
      uuidv7(),
      uuidv7(),
    ];
    const read = new Map<string, number>();
    for (const row of [first, second, kept]) {
      read.set(row, await put(item, row, { amount: 1 }));
    }
    const moved = [
      await put(item, first, { amount: 2 }),
      await put(item, second, { amount: 2 }),
    ];
    const refused = await client.writeRows(item, "lines", {
      operations: [
        { op: "put", id: added, values: { amount: 9 } },
        { op: "delete", id: kept, version: read.get(kept)! },
        { op: "delete", id: first, version: read.get(first)! },
        { op: "delete", id: second, version: read.get(second)! },
      ],
    });
    expect(refusal(refused)).toEqual({
      status: 409,
      code: "row_changed",
      details: {
        operation: 2,
        rows: [
          {
            operation: 2,
            id: first,
            version: moved[0],
            fingerprint: (await held(item, first)).fingerprint,
          },
          {
            operation: 3,
            id: second,
            version: moved[1],
            fingerprint: (await held(item, second)).fingerprint,
          },
        ],
      },
    });
    expect((await client.getRow(item, "lines", added)).status).toBe(404);
    expect((await held(item, kept)).version).toBe(read.get(kept));
    expect((await held(item, first)).values).toEqual({ amount: 2 });
    // The same batch without the stale deletes applies.
    await write(item, [
      { op: "put", id: added, values: { amount: 9 } },
      { op: "delete", id: kept, version: read.get(kept)! },
    ]);
  });

  it("compares a delete's version with the row as it stood before the batch", async () => {
    const item = await ledger();
    const row = uuidv7();
    const version = await put(item, row, { amount: 1 });
    const answered = await write(item, [
      { op: "patch", id: row, values: { amount: 2 } },
      { op: "delete", id: row, version },
    ]);
    expect(answered.results.map((result) => result.outcome)).toEqual([
      "patched",
      "deleted",
    ]);
    // A row the table did not hold before the batch has no version to differ.
    const made = uuidv7();
    const fresh = await write(item, [
      { op: "put", id: made, values: { amount: 1 } },
      { op: "delete", id: made, version },
    ]);
    expect(fresh.results.map((result) => result.outcome)).toEqual([
      "created",
      "deleted",
    ]);
  });

  it("answers a delete with a version of a row the table does not hold absent", async () => {
    const item = await ledger();
    const row = uuidv7();
    const never = await write(item, [{ op: "delete", id: row, version: 1 }]);
    expect(never.results).toEqual([{ id: row, outcome: "absent" }]);
    const version = await put(item, row, { amount: 1 });
    await write(item, [{ op: "delete", id: row, version }]);
    const again = await write(item, [{ op: "delete", id: row, version }]);
    expect(again.results).toEqual([{ id: row, outcome: "absent" }]);
  });

  it("lands only one of a patch and a delete that race on one version without losing the patch", async () => {
    const item = await ledger();
    const rows = Array.from({ length: 8 }, () => uuidv7());
    for (const row of rows) {
      const version = await put(item, row, { amount: 1 });
      const [patched, deleted] = await Promise.all([
        client.writeRows(item, "lines", {
          operations: [{ op: "patch", id: row, values: { amount: 2 } }],
        }),
        client.writeRows(item, "lines", {
          operations: [{ op: "delete", id: row, version }],
        }),
      ]);
      const read = await client.getRow(item, "lines", row);
      if (patched.status === 200) {
        // The patch came first, so the delete is refused and its value stands.
        expect(refusal(deleted)).toMatchObject({ code: "row_changed" });
        expect(read.ok && read.data.values).toEqual({ amount: 2 });
      } else {
        expect(refusal(patched)).toMatchObject({ code: "row_not_found" });
        expect(deleted.status).toBe(200);
        expect(read.status).toBe(404);
      }
    }
  });

  it("refuses a version that is not a whole number from 1, naming it", async () => {
    const item = await ledger();
    const row = uuidv7();
    await put(item, row, { amount: 1 });
    for (const operation of [
      ...[0, -1, 1.5, "3", null, 2 ** 53].map((version) => ({
        op: "delete",
        id: row,
        version,
      })),
      { op: "patch", id: row, values: { amount: 2 }, version: 0 },
      { op: "put", id: row, values: { amount: 2 }, version: -1 },
      { op: "put", id: row, values: { amount: 2 }, version: 1.5 },
    ]) {
      const refused = await client.writeRows(item, "lines", {
        operations: [operation],
      } as never);
      expect(refusal(refused), JSON.stringify(operation)).toMatchObject({
        status: 400,
        code: "validation_error",
        details: { operation: 0, errors: [{ path: "/operations/0/version" }] },
      });
    }
    expect((await held(item, row)).values).toEqual({ amount: 1 });
  });
});
