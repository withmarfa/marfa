import { randomUUID } from "node:crypto";
import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { v7 as uuidv7 } from "uuid";
import { MarfaClient } from "../../client/api.js";
import type {
  ApiResponse,
  RowOperation,
  TestContext,
} from "../../client/types.js";
import {
  createTestContext,
  trackItem,
  trackKey,
  cleanup,
} from "../../utils/setup.js";
import { expectMatchesSchema } from "../../utils/openapi.js";

let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;

beforeAll(async () => {
  ({ ctx, client, apiUrl } = await createTestContext(
    "compliance",
    "table-rows-expect",
  ));
});

afterAll(async () => {
  await cleanup(ctx);
});

let counter = 0;

async function ledgerType(
  extra: Record<string, unknown> = {},
): Promise<string> {
  counter += 1;
  const id = `user.rows-expect-${counter}-${ctx.runId}`;
  const made = await client.registerType({
    id,
    fields: { title: { type: "string" } },
    tables: {
      lines: {
        columns: {
          amount: { type: "number" },
          memo: { type: "string" },
          ...extra,
        },
      },
    },
  } as never);
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  return id;
}

async function itemOf(type: string): Promise<string> {
  const made = await client.createItem({
    type,
    properties: { title: "Ledger" },
  } as never);
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  trackItem(ctx, made.data.item.id);
  return made.data.item.id;
}

async function ledgerWithRow(
  values: Record<string, unknown>,
): Promise<{ item: string; row: string }> {
  const item = await itemOf(await ledgerType());
  const row = uuidv7();
  const made = await client.writeRows(item, "lines", {
    operations: [{ op: "put", id: row, values }],
  });
  expect(made.status, JSON.stringify(made.error)).toBe(200);
  return { item, row };
}

async function valuesOf(item: string, row: string) {
  const read = await client.getRow(item, "lines", row);
  expect(read.status, JSON.stringify(read.error)).toBe(200);
  return read.data.values;
}

function refusedPaths(res: ApiResponse<unknown>): {
  code?: string;
  operation?: number;
  paths: string[];
} {
  const details = res.error?.error.details as
    { operation?: number; errors?: { path: string }[] } | undefined;
  return {
    code: res.error?.error.code,
    operation: details?.operation,
    paths: (details?.errors ?? []).map((e) => e.path),
  };
}

describe("a row operation that names what its writer last read", () => {
  it("applies a patch and a delete whose expect still holds", async () => {
    const { item, row } = await ledgerWithRow({ amount: 1, memo: "one" });
    const patched = await client.writeRows(item, "lines", {
      operations: [
        { op: "patch", id: row, values: { amount: 2 }, expect: { amount: 1 } },
      ],
    });
    expect(patched.status, JSON.stringify(patched.error)).toBe(200);
    expect(patched.data.results).toMatchObject([
      { id: row, outcome: "patched" },
    ]);
    expect(await valuesOf(item, row)).toEqual({ amount: 2, memo: "one" });

    const deleted = await client.writeRows(item, "lines", {
      operations: [
        { op: "delete", id: row, expect: { amount: 2, memo: "one" } },
      ],
    });
    expect(deleted.status, JSON.stringify(deleted.error)).toBe(200);
    expect(deleted.data.results).toMatchObject([
      { id: row, outcome: "deleted" },
    ]);
    expect((await client.getRow(item, "lines", row)).status).toBe(404);
  });

  it("refuses a patch whose expect names a value the row no longer holds, answering row_changed with the row's values now", async () => {
    const { item, row } = await ledgerWithRow({ amount: 1, memo: "one" });
    const other = await client.writeRows(item, "lines", {
      operations: [{ op: "patch", id: row, values: { amount: 5 } }],
    });
    expect(other.status).toBe(200);

    const stale = await client.writeRows(item, "lines", {
      operations: [
        {
          op: "patch",
          id: row,
          values: { amount: 2, memo: "two" },
          expect: { amount: 1, memo: "one" },
        },
      ],
    });
    expect(stale.status).toBe(409);
    expect(stale.error?.error).toMatchObject({
      code: "row_changed",
      details: {
        operation: 0,
        row: { id: row, values: { amount: 5, memo: "one" } },
      },
    });
    await expectMatchesSchema(
      "POST",
      "/items/{id}/tables/{table}/rows",
      409,
      stale.error,
    );
    expect(await valuesOf(item, row)).toEqual({ amount: 5, memo: "one" });
  });

  it("compares only the columns expect names", async () => {
    const { item, row } = await ledgerWithRow({ amount: 1, memo: "one" });
    await client.writeRows(item, "lines", {
      operations: [{ op: "patch", id: row, values: { memo: "other" } }],
    });
    const res = await client.writeRows(item, "lines", {
      operations: [
        { op: "patch", id: row, values: { amount: 2 }, expect: { amount: 1 } },
      ],
    });
    expect(res.status, JSON.stringify(res.error)).toBe(200);
    expect(await valuesOf(item, row)).toEqual({ amount: 2, memo: "other" });
  });

  it("takes null in expect as no value, and a value as not matching none", async () => {
    const { item, row } = await ledgerWithRow({ amount: 1 });
    const empty = await client.writeRows(item, "lines", {
      operations: [
        {
          op: "patch",
          id: row,
          values: { memo: "set" },
          expect: { memo: null },
        },
      ],
    });
    expect(empty.status, JSON.stringify(empty.error)).toBe(200);
    expect(empty.data.results[0]?.outcome).toBe("patched");

    const nowSet = await client.writeRows(item, "lines", {
      operations: [
        {
          op: "patch",
          id: row,
          values: { memo: "again" },
          expect: { memo: null },
        },
      ],
    });
    expect(nowSet.status).toBe(409);
    expect(nowSet.error?.error).toMatchObject({
      code: "row_changed",
      details: { operation: 0, row: { id: row, values: { memo: "set" } } },
    });

    await client.writeRows(item, "lines", {
      operations: [{ op: "patch", id: row, values: { memo: null } }],
    });
    const expectedValue = await client.writeRows(item, "lines", {
      operations: [
        {
          op: "patch",
          id: row,
          values: { amount: 3 },
          expect: { memo: "set" },
        },
      ],
    });
    expect(expectedValue.status).toBe(409);
    expect(expectedValue.error?.error).toMatchObject({
      code: "row_changed",
      details: { operation: 0, row: { id: row, values: { memo: null } } },
    });
    expect(await valuesOf(item, row)).toEqual({ amount: 1 });
  });

  it("refuses a delete whose expect no longer holds, and keeps the row", async () => {
    const { item, row } = await ledgerWithRow({ amount: 1 });
    await client.writeRows(item, "lines", {
      operations: [{ op: "patch", id: row, values: { amount: 9 } }],
    });
    const res = await client.writeRows(item, "lines", {
      operations: [{ op: "delete", id: row, expect: { amount: 1 } }],
    });
    expect(res.status).toBe(409);
    expect(res.error?.error).toMatchObject({
      code: "row_changed",
      details: { operation: 0, row: { id: row, values: { amount: 9 } } },
    });
    expect(await valuesOf(item, row)).toEqual({ amount: 9 });
  });

  it("answers a patch with expect of a row deleted since it was read row_not_found, and a delete absent", async () => {
    const { item, row } = await ledgerWithRow({ amount: 1 });
    const read = await valuesOf(item, row);
    const gone = await client.writeRows(item, "lines", {
      operations: [{ op: "delete", id: row }],
    });
    expect(gone.data.results[0]?.outcome).toBe("deleted");

    const patch = await client.writeRows(item, "lines", {
      operations: [
        { op: "patch", id: row, values: { amount: 2 }, expect: read },
      ],
    });
    expect(patch.status).toBe(404);
    expect(patch.error?.error.code).toBe("row_not_found");

    const remove = await client.writeRows(item, "lines", {
      operations: [{ op: "delete", id: row, expect: read }],
    });
    expect(remove.status, JSON.stringify(remove.error)).toBe(200);
    expect(remove.data.results).toMatchObject([{ id: row, outcome: "absent" }]);
    expect(remove.data.batch).toBeNull();
  });

  it("refuses a whole batch for one operation whose expect no longer holds, and writes none of it", async () => {
    const { item, row } = await ledgerWithRow({ amount: 1 });
    const other = uuidv7();
    const fresh = uuidv7();
    await client.writeRows(item, "lines", {
      operations: [
        { op: "put", id: other, values: { amount: 10 } },
        { op: "patch", id: row, values: { amount: 4 } },
      ],
    });
    const res = await client.writeRows(item, "lines", {
      operations: [
        { op: "put", id: fresh, values: { amount: 3 } },
        {
          op: "patch",
          id: other,
          values: { amount: 11 },
          expect: { amount: 10 },
        },
        { op: "patch", id: row, values: { amount: 2 }, expect: { amount: 1 } },
        { op: "delete", id: other },
      ],
    });
    expect(res.status).toBe(409);
    expect(res.error?.error).toMatchObject({
      code: "row_changed",
      details: { operation: 2, row: { id: row, values: { amount: 4 } } },
    });
    expect((await client.getRow(item, "lines", fresh)).status).toBe(404);
    expect(await valuesOf(item, other)).toEqual({ amount: 10 });
    expect(await valuesOf(item, row)).toEqual({ amount: 4 });
  });

  it("compares expect with the row as the operations before it in the batch leave it", async () => {
    const { item, row } = await ledgerWithRow({ amount: 1 });
    const res = await client.writeRows(item, "lines", {
      operations: [
        { op: "patch", id: row, values: { amount: 2 }, expect: { amount: 1 } },
        { op: "patch", id: row, values: { amount: 3 }, expect: { amount: 2 } },
      ],
    });
    expect(res.status, JSON.stringify(res.error)).toBe(200);
    expect(await valuesOf(item, row)).toEqual({ amount: 3 });

    const stale = await client.writeRows(item, "lines", {
      operations: [
        { op: "patch", id: row, values: { amount: 4 }, expect: { amount: 3 } },
        { op: "patch", id: row, values: { amount: 5 }, expect: { amount: 3 } },
      ],
    });
    expect(stale.status).toBe(409);
    expect(stale.error?.error).toMatchObject({
      code: "row_changed",
      details: { operation: 1, row: { id: row, values: { amount: 4 } } },
    });
    expect(await valuesOf(item, row)).toEqual({ amount: 3 });
  });

  it("lands one of two writers that race with the same expect, and refuses the other row_changed", async () => {
    const { item, row } = await ledgerWithRow({ amount: 1 });
    const writer = (amount: number) =>
      client.writeRows(item, "lines", {
        operations: [
          { op: "patch", id: row, values: { amount }, expect: { amount: 1 } },
        ],
      });
    const answers = await Promise.all([writer(2), writer(3)]);
    const statuses = answers.map((a) => a.status).sort();
    expect(statuses).toEqual([200, 409]);
    const landed = answers.findIndex((a) => a.status === 200);
    const refused = answers[1 - landed]!;
    expect(refused.error?.error).toMatchObject({
      code: "row_changed",
      details: { row: { id: row, values: { amount: landed === 0 ? 2 : 3 } } },
    });
    expect(await valuesOf(item, row)).toEqual({
      amount: landed === 0 ? 2 : 3,
    });
  });

  it("does not count expect toward the size of the row", async () => {
    const item = await itemOf(await ledgerType());
    const row = uuidv7();
    const long = "x".repeat(40_000);
    const made = await client.writeRows(item, "lines", {
      operations: [{ op: "put", id: row, values: { memo: long } }],
    });
    expect(made.status, JSON.stringify(made.error)).toBe(200);
    const res = await client.writeRows(item, "lines", {
      operations: [
        {
          op: "patch",
          id: row,
          values: { memo: "y".repeat(40_000) },
          expect: { memo: long },
        },
      ],
    });
    expect(res.status, JSON.stringify(res.error)).toBe(200);
    expect(res.data.results[0]?.outcome).toBe("patched");
  });
  it("takes an expect of 1 as holding for a stored 1.0", async () => {
    const item = await itemOf(await ledgerType());
    const row = uuidv7();
    // As text, because `JSON.stringify` writes 1.0 as 1.
    const put = await client.rawRequest<unknown>(
      `/items/${item}/tables/lines/rows`,
      {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: `{"operations":[{"op":"put","id":"${row}","values":{"amount":1.0}}]}`,
      },
    );
    expect(put.status, JSON.stringify(put.error)).toBe(200);
    expect(await valuesOf(item, row)).toEqual({ amount: 1 });

    const patched = await client.writeRows(item, "lines", {
      operations: [
        { op: "patch", id: row, values: { amount: 2 }, expect: { amount: 1 } },
      ],
    });
    expect(patched.status, JSON.stringify(patched.error)).toBe(200);
    expect(patched.data.results).toMatchObject([
      { id: row, outcome: "patched" },
    ]);
    expect(await valuesOf(item, row)).toEqual({ amount: 2 });

    // The witness: a number the row does not hold still refuses.
    const refused = await client.writeRows(item, "lines", {
      operations: [
        { op: "patch", id: row, values: { amount: 3 }, expect: { amount: 1 } },
      ],
    });
    expect(refused.status).toBe(409);
    expect(refused.error?.error.code).toBe("row_changed");
  });
});

describe("refusing an expect", () => {
  it("refuses a whole number in expect that a float does not keep, naming the value", async () => {
    const { item, row } = await ledgerWithRow({ amount: 1 });
    for (const [expectText, path] of [
      ['{"amount":9223372036854775807}', "/operations/1/expect/amount"],
      [
        '{"memo":{"a":[1,1152921504606846976]}}',
        "/operations/1/expect/memo/a/1",
      ],
    ] as const) {
      const res = await client.rawRequest<unknown>(
        `/items/${item}/tables/lines/rows`,
        {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: `{"operations":[{"op":"put","values":{"amount":5}},{"op":"delete","id":"${row}","expect":${expectText}}]}`,
        },
      );
      expect(res.status, expectText).toBe(400);
      expect(refusedPaths(res)).toEqual({
        code: "validation_error",
        operation: 1,
        paths: [path],
      });
    }
    expect(await valuesOf(item, row)).toEqual({ amount: 1 });

    // The witness: digits a float keeps are taken.
    const kept = await client.rawRequest<unknown>(
      `/items/${item}/tables/lines/rows`,
      {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: `{"operations":[{"op":"patch","id":"${row}","values":{"amount":2},"expect":{"amount":1}}]}`,
      },
    );
    expect(kept.status, JSON.stringify(kept.error)).toBe(200);
  });

  it("refuses expect on a put, naming it", async () => {
    const { item, row } = await ledgerWithRow({ amount: 1 });
    for (const id of [row, undefined]) {
      const res = await client.writeRows(item, "lines", {
        operations: [
          {
            op: "put",
            ...(id ? { id } : {}),
            values: { amount: 2 },
            expect: { amount: 1 },
          },
        ],
      } as never);
      expect(res.status).toBe(400);
      expect(refusedPaths(res)).toMatchObject({
        code: "validation_error",
        operation: 0,
        paths: ["/operations/0/expect"],
      });
    }
    expect(await valuesOf(item, row)).toEqual({ amount: 1 });
  });

  it("refuses an expect that is not an object, naming it", async () => {
    const { item, row } = await ledgerWithRow({ amount: 1 });
    for (const sent of [null, [], "amount", 1]) {
      const res = await client.writeRows(item, "lines", {
        operations: [
          { op: "patch", id: row, values: { amount: 2 }, expect: sent },
        ],
      } as never);
      expect(res.status, JSON.stringify(sent)).toBe(400);
      expect(refusedPaths(res)).toMatchObject({
        code: "validation_error",
        operation: 0,
        paths: ["/operations/0/expect"],
      });
    }
    expect(await valuesOf(item, row)).toEqual({ amount: 1 });
  });

  it("refuses an expect naming a column the table does not declare, naming the column", async () => {
    const { item, row } = await ledgerWithRow({ amount: 1 });
    for (const op of [
      {
        op: "patch",
        id: row,
        values: { amount: 2 },
        expect: { colour: "red" },
      },
      { op: "delete", id: row, expect: { amount: 1, colour: null } },
    ] as RowOperation[]) {
      const res = await client.writeRows(item, "lines", {
        operations: [{ op: "put", values: { amount: 7 } }, op],
      });
      expect(res.status, op.op).toBe(400);
      expect(refusedPaths(res)).toMatchObject({
        code: "validation_error",
        operation: 1,
        paths: ["/operations/1/expect/colour"],
      });
    }
    const rows = await client.listRows(item, "lines");
    expect(rows.data.data.map((r) => r.id)).toEqual([row]);
  });

  it("refuses an expect naming a column whose value the key may not read, and writes nothing of its batch", async () => {
    counter += 1;
    const hiddenType = `user.rows-expect-private-${counter}-${ctx.runId}`;
    expect(
      (
        await client.registerType({
          id: hiddenType,
          fields: { title: { type: "string" } },
        } as never)
      ).status,
    ).toBe(201);
    const hidden = await itemOf(hiddenType);
    const type = await ledgerType({ about: { type: "item" } });
    const item = await itemOf(type);
    const row = uuidv7();
    await client.writeRows(item, "lines", {
      operations: [
        { op: "put", id: row, values: { amount: 1, about: hidden } },
      ],
    });
    const made = await client.createKey({
      label: "rows-expect-narrow",
      source: `${ctx.source}-narrow-${counter}`,
      type_permissions: { [type]: "write" },
    });
    expect(made.ok, JSON.stringify(made.error)).toBe(true);
    trackKey(ctx, made.data.id);
    const writer = new MarfaClient({ baseUrl: apiUrl, apiKey: made.data.key });
    const fresh = uuidv7();
    for (const op of [
      { op: "patch", id: row, values: { amount: 2 }, expect: { about: null } },
      {
        op: "patch",
        id: row,
        values: { amount: 2 },
        expect: { about: hidden },
      },
      { op: "delete", id: row, expect: { about: null } },
    ] as RowOperation[]) {
      const res = await writer.writeRows(item, "lines", {
        operations: [{ op: "put", id: fresh, values: { amount: 2 } }, op],
      });
      expect(res.status, JSON.stringify(op)).toBe(403);
      expect(res.error?.error).toMatchObject({
        code: "forbidden",
        details: { operation: 1, column: "about" },
      });
      expect(JSON.stringify(res.error)).not.toContain(hidden);
    }
    expect(await valuesOf(item, row)).toEqual({ amount: 1, about: hidden });
    expect((await client.getRow(item, "lines", fresh)).status).toBe(404);

    const unnamed = await writer.writeRows(item, "lines", {
      operations: [
        { op: "patch", id: row, values: { amount: 2 }, expect: { amount: 1 } },
      ],
    });
    expect(unnamed.status, JSON.stringify(unnamed.error)).toBe(200);
  });
});

describe("replaying a refused expect", () => {
  it("replays a refused expect with null values for a key that may no longer read an item a column it named holds", async () => {
    counter += 1;
    const hiddenType = `user.rows-expect-replayed-${counter}-${ctx.runId}`;
    const registered = await client.registerType({
      id: hiddenType,
      fields: { title: { type: "string" } },
    } as never);
    expect(registered.status, JSON.stringify(registered.error)).toBe(201);
    const hidden = await itemOf(hiddenType);
    const type = await ledgerType({ about: { type: "item" } });
    const item = await itemOf(type);
    const row = uuidv7();
    const seeded = await client.writeRows(item, "lines", {
      operations: [
        {
          op: "put",
          id: row,
          values: { amount: 1, memo: "one", about: hidden },
        },
      ],
    });
    expect(seeded.status, JSON.stringify(seeded.error)).toBe(200);
    const made = await client.createKey({
      label: "rows-expect-replayed",
      source: `${ctx.source}-replayed-${counter}`,
      sources: [ctx.source],
      type_permissions: { [type]: "write", [hiddenType]: "read" },
    });
    expect(made.ok, JSON.stringify(made.error)).toBe(true);
    trackKey(ctx, made.data.id);
    const writer = new MarfaClient({ baseUrl: apiUrl, apiKey: made.data.key });
    const keys = new Map<RowOperation, string>();
    const send = (operation: RowOperation) =>
      writer.rawRequest<unknown>(`/items/${item}/tables/lines/rows`, {
        method: "POST",
        body: { operations: [operation] },
        headers: { "Idempotency-Key": keys.get(operation) as string },
      });
    const named: RowOperation = {
      op: "patch",
      id: row,
      values: { memo: "two" },
      expect: { about: uuidv7() },
    };
    const plain: RowOperation = {
      op: "patch",
      id: row,
      values: { memo: "two" },
      expect: { memo: "zero" },
    };
    keys.set(named, `expect-replay-${randomUUID()}`);
    keys.set(plain, `expect-replay-${randomUUID()}`);
    const first = await send(named);
    const firstPlain = await send(plain);
    expect(first.status, JSON.stringify(first.error)).toBe(409);
    expect(first.error?.error.details?.row).toEqual({
      id: row,
      values: { about: hidden },
    });
    // The witness: while the key reads the item, a replay carries the values as first answered.
    const same = await send(named);
    expect(same.error).toEqual(first.error);

    const narrowed = await client.updateKey(made.data.id, {
      type_permissions: { [type]: "write" },
    });
    expect(narrowed.status, JSON.stringify(narrowed.error)).toBe(200);

    const replayed = await send(named);
    expect(replayed.status, JSON.stringify(replayed.error)).toBe(409);
    expect(replayed.error).toEqual({
      error: {
        ...first.error!.error,
        details: {
          ...first.error!.error.details,
          row: { id: row, values: null },
          rows: [
            {
              ...(first.error!.error.details!.rows as object[])[0],
              fingerprint: null,
            },
          ],
        },
      },
    });
    // A column that names no item keeps its values, whatever the row holds beside it.
    const replayedPlain = await send(plain);
    expect(replayedPlain.status).toBe(409);
    expect(replayedPlain.error?.error.details?.row).toEqual(
      firstPlain.error?.error.details?.row,
    );
    expect(replayedPlain.error?.error.details?.row).toEqual({
      id: row,
      values: { memo: "one" },
    });
  });
});
