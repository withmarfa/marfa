import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import {
  cleanup,
  createTestContext,
  trackItem,
  trackKey,
} from "../../utils/setup.js";

let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;
let types = 0;
let keys = 0;

beforeAll(async () => {
  ({ ctx, client, apiUrl } = await createTestContext(
    "compliance",
    "table-own-order",
  ));
});

afterAll(async () => {
  await cleanup(ctx);
});

const COLUMNS = {
  name: { type: "string" },
  rank: { type: "string" },
  at: { type: "datetime" },
  n: { type: "number" },
  i: { type: "integer" },
  done: { type: "boolean" },
  due: { type: "date" },
};

async function subtype(fields: Record<string, unknown>, parent?: string) {
  types += 1;
  const id = `user.own-order-${types}-${ctx.runId}`;
  const made = await client.registerType({
    id,
    ...(parent === undefined ? {} : { parent }),
    fields,
  } as never);
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  return id;
}

async function create(
  properties: Record<string, unknown>,
  type = "core.table",
  on = client,
) {
  const made = await on.createItem({
    type,
    source: ctx.source,
    properties: { title: "Ordered", columns: COLUMNS, ...properties },
  });
  if (made.ok && on === client) trackItem(ctx, made.data.item.id);
  return made;
}

async function table(
  properties: Record<string, unknown> = {},
  type = "core.table",
) {
  const made = await create(properties, type);
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  return made.data.item.id;
}

async function change(
  id: string,
  properties: Record<string, unknown>,
  on = client,
) {
  const held = await client.getItem(id);
  return on.updateItem(id, { properties, version: held.data.item.version });
}

async function clearOrder(
  id: string,
  properties: Record<string, unknown> = {},
  on = client,
) {
  const held = await client.getItem(id);
  return on.updateItem(id, {
    properties,
    clear_properties: ["order"],
    version: held.data.item.version,
  });
}

async function put(id: string, values: Record<string, unknown>[]) {
  const written = await client.writeRows(id, "table", {
    operations: values.map((one) => ({ op: "put", values: one })),
  });
  expect(written.status, JSON.stringify(written.error)).toBe(200);
  return written.data.results.map((result) => result.id);
}

async function rows(
  id: string,
  query: { sort?: string; direction?: "asc" | "desc" } = {},
) {
  const listed = await client.listRows(id, "table", query);
  expect(listed.status, JSON.stringify(listed.error)).toBe(200);
  return listed.data.data;
}

async function names(id: string) {
  return (await rows(id)).map((row) => row.values.name);
}

function errorFields(error: unknown): string[] {
  const details = (error as { error: { details?: unknown } }).error.details as
    { errors?: { path: string }[] } | undefined;
  return (details?.errors ?? []).map((e) => e.path).sort();
}

const ROWS = [
  { name: "second", rank: "b", n: 2 },
  { name: "third", rank: "c", n: 1 },
  { name: "first", rank: "a", n: 3 },
];

describe("the order of an item's own table", () => {
  it("reads the rows of an item's own table in the order of the column it names, on a create, an update and a subtype", async () => {
    const plain = await table();
    await put(plain, ROWS);
    expect(await names(plain)).toEqual(["second", "third", "first"]);

    const named = await change(plain, { order: "rank" });
    expect(named.status, JSON.stringify(named.error)).toBe(200);
    expect(await names(plain)).toEqual(["first", "second", "third"]);
    expect(
      (await rows(plain, { direction: "desc" })).map((row) => row.values.name),
    ).toEqual(["third", "second", "first"]);
    expect(
      (await rows(plain, { sort: "id" })).map((row) => row.values.name),
    ).toEqual(["second", "third", "first"]);

    const other = await change(plain, { order: "n" });
    expect(other.status, JSON.stringify(other.error)).toBe(200);
    expect(await names(plain)).toEqual(["third", "second", "first"]);

    const cleared = await clearOrder(plain);
    expect(cleared.status, JSON.stringify(cleared.error)).toBe(200);
    expect(await names(plain)).toEqual(["second", "third", "first"]);

    for (const type of [
      "core.table",
      await subtype({ owner: { type: "string" } }, "core.table"),
    ]) {
      const made = await table({ order: "rank" }, type);
      await put(made, ROWS);
      expect(await names(made), type).toEqual(["first", "second", "third"]);
    }
    for (const order of ["at", "n", "i", "name"]) {
      expect((await create({ order })).status, order).toBe(201);
    }
  });

  it("moves one row between two others by writing its sort key alone", async () => {
    const id = await table({ order: "rank" });
    const [first, second, last] = await put(id, [
      { name: "first", rank: "a0" },
      { name: "second", rank: "a1" },
      { name: "last", rank: "a2" },
    ]);
    await put(id, [{ name: "capital", rank: "Zz" }]);
    expect(await names(id)).toEqual(["capital", "first", "second", "last"]);
    const before = new Map(
      (await rows(id)).map((row) => [row.id, row.updated_at]),
    );

    const moved = await client.writeRows(id, "table", {
      operations: [{ op: "patch", id: last!, values: { rank: "a0V" } }],
    });
    expect(moved.status, JSON.stringify(moved.error)).toBe(200);
    const after = await rows(id);
    expect(after.map((row) => row.values.name)).toEqual([
      "capital",
      "first",
      "last",
      "second",
    ]);
    expect(
      after.find((row) => row.id === last)!.updated_at,
      "the moved row",
    ).not.toBe(before.get(last!));
    for (const unmoved of [first!, second!]) {
      expect(after.find((row) => row.id === unmoved)!.updated_at).toBe(
        before.get(unmoved),
      );
    }
  });

  it("refuses an order that names no column of the item, or a column of another type", async () => {
    const count = async () =>
      (await client.listItems({ type: "core.table", source: ctx.source })).data
        .data.length;
    const held = await count();
    for (const order of ["gone", "done", "due", 3, ""]) {
      const refused = await create({ order });
      expect(refused.status, JSON.stringify(order)).toBe(400);
      expect(refused.error?.error.code).toBe("invalid_properties");
      expect(errorFields(refused.error)).toEqual(["/properties/order"]);
    }
    expect(await count(), "a refused create left an item").toBe(held);

    const id = await table({ order: "rank" });
    const before = (await client.getItem(id)).data.item;
    const updated = await change(id, { order: "gone" });
    expect(updated.status, JSON.stringify(updated.data)).toBe(400);
    expect(errorFields(updated.error)).toEqual(["/properties/order"]);
    const after = (await client.getItem(id)).data.item;
    expect(after.properties).toEqual(before.properties);
    expect(after.version).toBe(before.version);
  });

  it("refuses removing or retyping the column that is the order, unless the same write names another or none", async () => {
    const id = await table({ order: "rank" });
    const { rank: _rank, ...without } = COLUMNS;
    const retyped = { ...COLUMNS, rank: { type: "boolean" } };
    for (const columns of [without, retyped]) {
      const refused = await change(id, { columns });
      expect(refused.status, JSON.stringify(refused.data)).toBe(400);
      expect(refused.error?.error.code).toBe("invalid_properties");
      expect(errorFields(refused.error)).toEqual(["/properties/order"]);
    }
    const renamed = await change(id, { title: "Still ordered" });
    expect(renamed.status, JSON.stringify(renamed.error)).toBe(200);

    const moved = await change(id, { columns: without, order: "n" });
    expect(moved.status, JSON.stringify(moved.error)).toBe(200);
    const { n: _n, ...neither } = without;
    const cleared = await clearOrder(id, { columns: neither });
    expect(cleared.status, JSON.stringify(cleared.error)).toBe(200);
  });

  it("leaves the order property of a type that declares it as a field to that type", async () => {
    const own = await subtype({ order: { type: "string" } }, "core.table");
    const named = await table({ order: "rank" }, own);
    await put(named, ROWS);
    expect(await names(named)).toEqual(["second", "third", "first"]);

    const free = await create({ order: "gone" }, own);
    expect(free.status, JSON.stringify(free.error)).toBe(201);
  });

  it("lets a key without schema.write name, change and clear the order", async () => {
    keys += 1;
    const minted = await client.createKey({
      label: "own-order-writer",
      source: `${ctx.source}-writer-${keys}`,
      permissions: [],
      type_permissions: { "core.table": "write" },
    });
    expect(minted.ok, JSON.stringify(minted.error)).toBe(true);
    trackKey(ctx, minted.data.id);
    const writer = new MarfaClient({
      baseUrl: apiUrl,
      apiKey: minted.data.key,
    });
    const id = await table();
    for (const order of ["rank", "n"]) {
      const res = await change(id, { order }, writer);
      expect(res.status, JSON.stringify(res.error)).toBe(200);
    }
    const cleared = await clearOrder(id, {}, writer);
    expect(cleared.status, JSON.stringify(cleared.error)).toBe(200);
    expect(cleared.data.item.properties).not.toHaveProperty("order");
  });

  it("takes an order from a key in strict mode, which refuses another undeclared property", async () => {
    keys += 1;
    const source = `${ctx.source}-strict-${keys}`;
    const minted = await client.createKey({
      label: "own-order-strict",
      source,
      permissions: [],
      type_permissions: { "core.table": "write" },
      enforcement_override: { strict_mode: { types: ["core.table"] } },
    });
    expect(minted.ok, JSON.stringify(minted.error)).toBe(true);
    trackKey(ctx, minted.data.id);
    const strict = new MarfaClient({
      baseUrl: apiUrl,
      apiKey: minted.data.key,
    });
    const refused = await strict.createItem({
      type: "core.table",
      properties: { title: "Strict", columns: COLUMNS, colour: "red" },
    });
    expect(refused.status, JSON.stringify(refused.data)).toBe(400);

    const made = await strict.createItem({
      type: "core.table",
      properties: { title: "Strict", columns: COLUMNS, order: "rank" },
    });
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    trackItem(ctx, made.data.item.id);
    const updated = await change(made.data.item.id, { order: "n" }, strict);
    expect(updated.status, JSON.stringify(updated.error)).toBe(200);
  });

  it("refuses placing a type under core.table while an item's order names none of its columns", async () => {
    const top = await subtype({ title: { type: "string" } });
    const held = await create({ order: "gone" }, top);
    expect(held.status, JSON.stringify(held.error)).toBe(201);
    const moved = {
      id: top,
      parent: "core.table",
      fields: { owner: { type: "string" } },
    };
    const refused = await client.replaceType(top, moved);
    expect(refused.status, JSON.stringify(refused.data)).toBe(400);
    expect(refused.error?.error.code).toBe("invalid_schema");
    expect(errorFields(refused.error)).toEqual(["/parent"]);

    const fixed = await change(held.data.item.id, { order: "rank" });
    expect(fixed.status, JSON.stringify(fixed.error)).toBe(200);
    const taken = await client.replaceType(top, moved);
    expect(taken.status, JSON.stringify(taken.error)).toBe(200);
  });

  it("refuses placing a type under core.table while an item holds an order and no columns", async () => {
    const top = await subtype({ title: { type: "string" } });
    const held = await client.createItem({
      type: top,
      source: ctx.source,
      properties: { title: "Numbered", order: 3 },
    });
    expect(held.status, JSON.stringify(held.error)).toBe(201);
    trackItem(ctx, held.data.item.id);
    const moved = {
      id: top,
      parent: "core.table",
      fields: { owner: { type: "string" } },
    };
    for (const force of [false, true]) {
      const refused = await client.replaceType(top, moved, force);
      expect(refused.status, JSON.stringify(refused.data)).toBe(400);
      expect(errorFields(refused.error)).toEqual(["/parent"]);
    }
    expect((await client.getType(top)).data.parent).not.toBe("core.table");
    expect(
      (await client.getItem(held.data.item.id)).data.item.properties.order,
    ).toBe(3);

    const cleared = await clearOrder(held.data.item.id);
    expect(cleared.status, JSON.stringify(cleared.error)).toBe(200);
    const taken = await client.replaceType(top, moved);
    expect(taken.status, JSON.stringify(taken.error)).toBe(200);
  });

  it("refuses dropping an order field while an item below holds an order that names none of its columns", async () => {
    const parent = await subtype({ order: { type: "integer" } }, "core.table");
    const child = await subtype({ owner: { type: "string" } }, parent);
    const numbered = await table({ order: 3 }, child);
    const dropped = { id: parent, parent: "core.table", fields: {} };
    for (const force of [false, true]) {
      const refused = await client.replaceType(parent, dropped, force);
      expect(refused.status, JSON.stringify(refused.data)).toBe(400);
      expect(refused.error?.error.code).toBe("invalid_schema");
      expect(errorFields(refused.error)).toEqual(["/fields/order"]);
    }
    expect((await client.getType(parent)).data.fields).toHaveProperty("order");

    const cleared = await clearOrder(numbered);
    expect(cleared.status, JSON.stringify(cleared.error)).toBe(200);
    const taken = await client.replaceType(parent, dropped);
    expect(taken.status, JSON.stringify(taken.error)).toBe(200);

    // The witness: an order that names a column does not hold the field.
    const named = await subtype({ order: { type: "string" } }, "core.table");
    const ranked = await table({ order: "rank" }, named);
    await put(ranked, ROWS);
    expect(await names(ranked)).toEqual(["second", "third", "first"]);
    const read = await client.replaceType(named, {
      id: named,
      parent: "core.table",
      fields: {},
    });
    expect(read.status, JSON.stringify(read.error)).toBe(200);
    expect(await names(ranked)).toEqual(["first", "second", "third"]);
  });
});
