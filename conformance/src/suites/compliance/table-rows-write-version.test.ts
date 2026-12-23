import { randomUUID } from "node:crypto";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { v7 as uuidv7 } from "uuid";
import { MarfaClient } from "../../client/api.js";
import type {
  ApiResponse,
  RowBatchAnswer,
  TestContext,
} from "../../client/types.js";
import {
  cleanup,
  createTestContext,
  trackItem,
  trackKey,
} from "../../utils/setup.js";

let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;
let counter = 0;

const BOGUS = `1:${"0".repeat(64)}`;

beforeAll(async () => {
  ({ ctx, client, apiUrl } = await createTestContext(
    "compliance",
    "table-rows-write-version",
  ));
});

afterAll(async () => {
  await cleanup(ctx);
});

async function ledger(): Promise<{ type: string; item: string }> {
  counter += 1;
  const type = `user.rows-write-version-${counter}-${ctx.runId}`;
  const made = await client.registerType({
    id: type,
    fields: { title: { type: "string" } },
    tables: {
      lines: {
        columns: {
          amount: { type: "number" },
          memo: { type: "string" },
          about: { type: "item" },
        },
      },
    },
  } as never);
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  const item = await client.createItem({
    type,
    source: ctx.source,
    properties: { title: "Ledger" },
  } as never);
  expect(item.status, JSON.stringify(item.error)).toBe(201);
  trackItem(ctx, item.data.item.id);
  return { type, item: item.data.item.id };
}

type Op = Record<string, unknown>;

function send(item: string, operations: Op[], as: MarfaClient = client) {
  return as.writeRows(item, "lines", { operations } as never);
}

async function write(item: string, operations: Op[]): Promise<RowBatchAnswer> {
  const answered = await send(item, operations);
  expect(answered.status, JSON.stringify(answered.error)).toBe(200);
  return answered.data;
}

interface Stamp {
  version: number;
  fingerprint: string;
}

async function stamp(item: string, id: string): Promise<Stamp> {
  const read = await client.getRow(item, "lines", id);
  expect(read.status, JSON.stringify(read.error)).toBe(200);
  expect(read.data.fingerprint).toMatch(/^1:[0-9a-f]{64}$/);
  return {
    version: read.data.version,
    fingerprint: read.data.fingerprint as string,
  };
}

async function values(item: string, id: string) {
  const read = await client.getRow(item, "lines", id);
  return read.ok ? read.data.values : null;
}

async function seeded(
  item: string,
  held: Record<string, unknown>,
): Promise<{ id: string; was: Stamp }> {
  const id = uuidv7();
  await write(item, [{ op: "put", id, values: held }]);
  return { id, was: await stamp(item, id) };
}

function refused(answered: ApiResponse<unknown>, operation: number) {
  expect(answered.status, JSON.stringify(answered.error)).toBe(409);
  expect(answered.error?.error.code).toBe("row_changed");
  expect(answered.error?.error.details?.operation).toBe(operation);
}

describe("a row written by the version its writer read", () => {
  it("applies a put and a patch naming the version their row had before the batch, version 0 for an absent row, and the row's fingerprint", async () => {
    const { item } = await ledger();
    const { id, was } = await seeded(item, { amount: 1 });
    const fresh = uuidv7();
    const done = await write(item, [
      { op: "patch", id, values: { amount: 2 }, ...was },
      { op: "put", id: fresh, values: { amount: 9 }, version: 0 },
    ]);
    expect(done.results.map((result) => result.outcome)).toEqual([
      "patched",
      "created",
    ]);
    const now = await stamp(item, id);
    const replaced = await write(item, [
      { op: "put", id, values: { amount: 3 }, version: now.version },
    ]);
    expect(replaced.results[0]!.outcome).toBe("replaced");
    expect(await values(item, id)).toEqual({ amount: 3 });
  });

  it("refuses a put or a patch naming another version or fingerprint row_changed, and writes nothing of the batch", async () => {
    const { item } = await ledger();
    const { id, was } = await seeded(item, { amount: 1 });
    const other = uuidv7();
    for (const [operation, named] of [
      [
        { op: "patch", id, values: { amount: 2 } },
        { version: was.version + 1 },
      ],
      [
        { op: "patch", id, values: { amount: 2 } },
        { version: was.version, fingerprint: BOGUS },
      ],
      [
        { op: "put", id, values: { amount: 2 } },
        { version: was.version, fingerprint: BOGUS },
      ],
    ] as const) {
      const answered = await send(item, [
        { op: "put", id: other, values: { amount: 5 } },
        { ...operation, ...named },
      ]);
      refused(answered, 1);
      const rows = answered.error?.error.details?.rows as Record<
        string,
        unknown
      >[];
      expect(rows[0]).toMatchObject({ operation: 1, id, version: was.version });
    }
    expect(await values(item, id)).toEqual({ amount: 1 });
    expect(await values(item, other)).toBeNull();
    // The witness: the same batch naming the row's own version and fingerprint is written.
    await write(item, [
      { op: "put", id: other, values: { amount: 5 } },
      { op: "patch", id, values: { amount: 2 }, ...was },
    ]);
    expect(await values(item, id)).toEqual({ amount: 2 });
  });

  it("refuses a put naming a version of 1 or more for a row the table did not hold, and one naming version 0 for a row it held", async () => {
    const { item } = await ledger();
    const { id, was } = await seeded(item, { amount: 1 });
    const absent = uuidv7();
    refused(
      await send(item, [
        { op: "put", id: absent, values: { amount: 1 }, version: was.version },
      ]),
      0,
    );
    refused(
      await send(item, [{ op: "put", values: { amount: 1 }, version: 1 }]),
      0,
    );
    refused(
      await send(item, [{ op: "put", id, values: { amount: 4 }, version: 0 }]),
      0,
    );
    expect(await values(item, absent)).toBeNull();
    expect(await values(item, id)).toEqual({ amount: 1 });
  });

  it("takes a put or a patch naming a stale version or fingerprint that leaves the row as the batch found it, answered unchanged", async () => {
    const { item } = await ledger();
    const { id, was } = await seeded(item, { amount: 1, memo: "a" });
    const done = await write(item, [
      { op: "put", id, values: { amount: 1, memo: "a" }, version: 0 },
      {
        op: "patch",
        id,
        values: { memo: "a" },
        version: was.version,
        fingerprint: BOGUS,
      },
      { op: "patch", id, values: { amount: 1 }, version: was.version + 7 },
    ]);
    expect(done.results.map((result) => result.outcome)).toEqual([
      "unchanged",
      "unchanged",
      "unchanged",
    ]);
    // The witness: a patch on the same stale version that would change the row is refused.
    refused(
      await send(item, [
        { op: "patch", id, values: { amount: 2 }, version: was.version + 7 },
      ]),
      0,
    );
  });

  it("still refuses an exempt operation for its expect or its input, or for a fingerprint named for a row the key may not read whole", async () => {
    const { type, item } = await ledger();
    const { id, was } = await seeded(item, { amount: 1, memo: "a" });
    refused(
      await send(item, [
        {
          op: "patch",
          id,
          values: { amount: 1 },
          expect: { memo: "b" },
          version: was.version + 1,
        },
      ]),
      0,
    );
    const input = await send(item, [
      { op: "patch", id, values: { amount: "one" }, version: was.version + 1 },
    ]);
    expect(input.status).toBe(400);
    const hidden = await client.createItem({
      type: "core.task",
      source: ctx.source,
      properties: { title: "Hidden" },
    });
    expect(hidden.status).toBe(201);
    trackItem(ctx, hidden.data.item.id);
    const secret = await seeded(item, {
      amount: 1,
      about: hidden.data.item.id,
    });
    counter += 1;
    const minted = await client.createKey({
      label: `${ctx.source}-narrow-${counter}`,
      source: `${ctx.source}-narrow-${counter}`,
      sources: [ctx.source],
      type_permissions: { [type]: "write" },
    });
    expect(minted.ok, JSON.stringify(minted.error)).toBe(true);
    trackKey(ctx, minted.data.id);
    const narrow = new MarfaClient({
      baseUrl: apiUrl,
      apiKey: minted.data.key,
    });
    refused(
      await send(
        item,
        [{ op: "patch", id: secret.id, values: { amount: 1 }, ...secret.was }],
        narrow,
      ),
      0,
    );
  });

  it("refuses an operation naming a fingerprint for a row holding a value the key may not read row_changed whatever it names, and judges one naming the version alone", async () => {
    const { type, item } = await ledger();
    const hidden = await client.createItem({
      type: "core.task",
      source: ctx.source,
      properties: { title: "Hidden" },
    });
    expect(hidden.status).toBe(201);
    trackItem(ctx, hidden.data.item.id);
    const { id, was } = await seeded(item, {
      amount: 1,
      about: hidden.data.item.id,
    });
    counter += 1;
    const minted = await client.createKey({
      label: `${ctx.source}-narrow-${counter}`,
      source: `${ctx.source}-narrow-${counter}`,
      sources: [ctx.source],
      type_permissions: { [type]: "write" },
    });
    expect(minted.ok, JSON.stringify(minted.error)).toBe(true);
    trackKey(ctx, minted.data.id);
    const narrow = new MarfaClient({
      baseUrl: apiUrl,
      apiKey: minted.data.key,
    });
    for (const fingerprint of [was.fingerprint, BOGUS]) {
      for (const operation of [
        { op: "patch", id, values: { amount: 2 } },
        { op: "delete", id },
      ]) {
        const answered = await send(
          item,
          [{ ...operation, version: was.version, fingerprint }],
          narrow,
        );
        refused(answered, 0);
        expect(JSON.stringify(answered.error)).not.toContain(was.fingerprint);
      }
    }
    expect(await values(item, id)).toEqual({
      amount: 1,
      about: hidden.data.item.id,
    });
    // The witness: the same patch naming the version alone is judged on it and written.
    const done = await send(
      item,
      [{ op: "patch", id, values: { amount: 2 }, version: was.version }],
      narrow,
    );
    expect(done.status, JSON.stringify(done.error)).toBe(200);
  });

  it("judges each named version against the row before the batch, not a state an earlier operation made", async () => {
    const { item } = await ledger();
    const { id, was } = await seeded(item, { amount: 1 });
    const done = await write(item, [
      { op: "patch", id, values: { amount: 2 }, ...was },
      { op: "patch", id, values: { memo: "b" }, ...was },
    ]);
    expect(done.results.map((result) => result.outcome)).toEqual([
      "patched",
      "patched",
    ]);
    expect(await values(item, id)).toEqual({ amount: 2, memo: "b" });
    // The witness: the version the batch found is now gone, so a batch naming it is refused.
    refused(
      await send(item, [{ op: "patch", id, values: { amount: 3 }, ...was }]),
      0,
    );
  });

  it("refuses a fingerprint named alone, beside version 0 or out of its form, naming operations.N.fingerprint", async () => {
    const { item } = await ledger();
    const { id, was } = await seeded(item, { amount: 1 });
    for (const operation of [
      { op: "patch", id, values: { amount: 2 }, fingerprint: was.fingerprint },
      {
        op: "put",
        id: uuidv7(),
        values: { amount: 2 },
        version: 0,
        fingerprint: was.fingerprint,
      },
      {
        op: "delete",
        id,
        version: was.version,
        fingerprint: was.fingerprint.toUpperCase(),
      },
      {
        op: "delete",
        id,
        version: was.version,
        fingerprint: `2:${was.fingerprint.slice(2)}`,
      },
    ]) {
      const answered = await send(item, [operation]);
      expect(answered.status, JSON.stringify(operation)).toBe(400);
      expect(answered.error?.error.code).toBe("validation_error");
      expect(
        (answered.error?.error.details?.errors as { path: string }[])[0]!.path,
      ).toBe("/operations/0/fingerprint");
    }
    expect(await values(item, id)).toEqual({ amount: 1 });
  });

  it("refuses a delete naming its row's version and another fingerprint row_changed, and removes the row that names its own", async () => {
    const { item } = await ledger();
    const { id, was } = await seeded(item, { amount: 1 });
    refused(
      await send(item, [
        { op: "delete", id, version: was.version, fingerprint: BOGUS },
      ]),
      0,
    );
    expect(await values(item, id)).toEqual({ amount: 1 });
    const done = await write(item, [{ op: "delete", id, ...was }]);
    expect(done.results[0]!.outcome).toBe("deleted");
  });
});

describe("the rows a row_changed names", () => {
  function rowsOf(answered: ApiResponse<unknown>): Record<string, unknown>[] {
    return answered.error?.error.details?.rows as Record<string, unknown>[];
  }

  it("names each refused operation in details.rows with its index, its row's id, and the version and fingerprint the row held before the batch, null for a row the table did not hold, an expect refusal included", async () => {
    const { item } = await ledger();
    const { id, was } = await seeded(item, { amount: 1, memo: "a" });
    const held = { id, version: was.version, fingerprint: was.fingerprint };
    const absent = uuidv7();
    const cases: [Op[], number, Record<string, unknown>][] = [
      [
        [{ op: "patch", id, values: { amount: 2 }, version: was.version + 1 }],
        0,
        held,
      ],
      [[{ op: "put", id, values: { amount: 2 }, version: 0 }], 0, held],
      [
        [{ op: "delete", id, version: was.version, fingerprint: BOGUS }],
        0,
        held,
      ],
      [
        [{ op: "put", id: absent, values: { amount: 2 }, version: 1 }],
        0,
        { id: absent, version: null, fingerprint: null },
      ],
      [
        [
          { op: "patch", id, values: { memo: "b" } },
          { op: "patch", id, values: { amount: 3 }, expect: { memo: "a" } },
        ],
        1,
        held,
      ],
    ];
    for (const [operations, operation, row] of cases) {
      const answered = await send(item, operations);
      refused(answered, operation);
      expect(rowsOf(answered), JSON.stringify(operations)).toEqual([
        { operation, ...row },
      ]);
    }
    const expected = await send(item, [
      { op: "patch", id, values: { memo: "b" } },
      { op: "patch", id, values: { amount: 3 }, expect: { memo: "a" } },
    ]);
    expect(expected.error?.error.details?.row).toEqual({
      id,
      values: { memo: "b" },
    });
    expect(await values(item, id)).toEqual({ amount: 1, memo: "a" });
  });

  it("names every refused operation in one pass and in order, the first in details.operation: a delete naming its row's version with another fingerprint and a stale delete, a stale patch and a stale delete, and two stale patches", async () => {
    const { item } = await ledger();
    const a = await seeded(item, { amount: 1 });
    const b = await seeded(item, { amount: 2 });
    const rowA = {
      id: a.id,
      version: a.was.version,
      fingerprint: a.was.fingerprint,
    };
    const rowB = {
      id: b.id,
      version: b.was.version,
      fingerprint: b.was.fingerprint,
    };
    const staleA = { version: a.was.version + 1 };
    const staleB = { version: b.was.version + 1 };
    for (const operations of [
      [
        { op: "delete", id: a.id, version: a.was.version, fingerprint: BOGUS },
        { op: "delete", id: b.id, ...staleB },
      ],
      [
        { op: "patch", id: a.id, values: { amount: 5 }, ...staleA },
        { op: "delete", id: b.id, ...staleB },
      ],
      [
        { op: "patch", id: a.id, values: { amount: 5 }, ...staleA },
        { op: "patch", id: b.id, values: { amount: 6 }, ...staleB },
      ],
    ] as Op[][]) {
      const answered = await send(item, operations);
      refused(answered, 0);
      expect(rowsOf(answered), JSON.stringify(operations)).toEqual([
        { operation: 0, ...rowA },
        { operation: 1, ...rowB },
      ]);
    }
    expect(await values(item, a.id)).toEqual({ amount: 1 });
    expect(await values(item, b.id)).toEqual({ amount: 2 });
    // The witness: an operation before them that names no version does not hide them.
    const after = await send(item, [
      { op: "patch", id: a.id, values: { amount: 7 } },
      { op: "patch", id: b.id, values: { amount: 6 }, ...staleB },
    ]);
    refused(after, 1);
    expect(rowsOf(after)).toEqual([{ operation: 1, ...rowB }]);
  });

  it("carries details.row only when the first operation the server refuses is the one whose expect failed", async () => {
    const { item } = await ledger();
    const { id, was } = await seeded(item, { amount: 1, memo: "a" });
    const stale = {
      op: "put",
      id,
      values: { amount: 2 },
      version: was.version + 1,
    };
    const failed = {
      op: "patch",
      id,
      values: { amount: 3 },
      expect: { memo: "b" },
    };
    // The witness: an expect that fails first carries the row beside its operation.
    const alone = await send(item, [failed]);
    refused(alone, 0);
    expect(alone.error?.error.details?.row).toEqual({
      id,
      values: { memo: "a" },
    });
    for (const operations of [
      [stale, failed],
      [failed, stale],
    ] as Op[][]) {
      const answered = await send(item, operations);
      refused(answered, 0);
      expect(rowsOf(answered)).toHaveLength(2);
      if (operations[0] === stale) {
        expect(answered.error?.error.details?.row).toBeUndefined();
      } else {
        expect(answered.error?.error.details?.row).toEqual({
          id,
          values: { memo: "a" },
        });
      }
    }
    expect(await values(item, id)).toEqual({ amount: 1, memo: "a" });
  });

  it("answers the first refusal in order: a stale delete before an invalid operation is row_changed naming the stale delete, and an invalid operation before it is its own validation_error", async () => {
    const { item } = await ledger();
    const { id, was } = await seeded(item, { amount: 1 });
    const staleDelete = { op: "delete", id, version: was.version + 1 };
    const invalid = { op: "put", id: uuidv7(), values: { amount: "many" } };
    const before = await send(item, [staleDelete, invalid] as Op[]);
    refused(before, 0);
    expect(rowsOf(before)).toEqual([
      { operation: 0, id, version: was.version, fingerprint: was.fingerprint },
    ]);
    const after = await send(item, [invalid, staleDelete] as Op[]);
    expect(after.status, JSON.stringify(after.error)).toBe(400);
    expect(after.error?.error.code).toBe("validation_error");
    expect(after.error?.error.details?.operation).toBe(0);
    expect(await values(item, id)).toEqual({ amount: 1 });
  });

  it("answers a null fingerprint in details.rows for a row holding a value the key may not read, whether the operation named a fingerprint, a version alone or an expect, and replays the refusal as first answered", async () => {
    const { type, item } = await ledger();
    const hidden = await client.createItem({
      type: "core.task",
      source: ctx.source,
      properties: { title: "Hidden" },
    });
    expect(hidden.status).toBe(201);
    trackItem(ctx, hidden.data.item.id);
    const { id, was } = await seeded(item, {
      amount: 1,
      memo: "a",
      about: hidden.data.item.id,
    });
    counter += 1;
    const minted = await client.createKey({
      label: `${ctx.source}-rows-${counter}`,
      source: `${ctx.source}-rows-${counter}`,
      sources: [ctx.source],
      type_permissions: { [type]: "write" },
    });
    expect(minted.ok, JSON.stringify(minted.error)).toBe(true);
    trackKey(ctx, minted.data.id);
    const narrow = new MarfaClient({
      baseUrl: apiUrl,
      apiKey: minted.data.key,
    });
    const cases: Op[] = [
      { op: "patch", id, values: { amount: 2 }, ...was },
      { op: "patch", id, values: { amount: 2 }, version: was.version + 1 },
      { op: "patch", id, values: { amount: 2 }, expect: { memo: "b" } },
    ];
    for (const operation of cases) {
      const answered = await send(item, [operation], narrow);
      refused(answered, 0);
      expect(rowsOf(answered), JSON.stringify(operation)).toEqual([
        { operation: 0, id, version: was.version, fingerprint: null },
      ]);
      // The witness: a key that reads the whole row is told its fingerprint.
      if (operation.fingerprint === undefined) {
        const whole = await send(item, [operation]);
        expect(rowsOf(whole)[0]!.fingerprint).toBe(was.fingerprint);
      }
    }
    const key = `rows-changed-${randomUUID()}`;
    const sent = () =>
      narrow.rawRequest<unknown>(`/items/${item}/tables/lines/rows`, {
        method: "POST",
        body: { operations: [cases[2]] },
        headers: { "Idempotency-Key": key },
      });
    const first = await sent();
    const again = await sent();
    expect(again.status).toBe(409);
    expect(again.error).toEqual(first.error);
  });
});
