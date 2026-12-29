import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { RowGroup, RowGroups, TestContext } from "../../client/types.js";
import {
  createTestContext,
  getManagementClient,
  trackItem,
  trackKey,
  cleanup,
} from "../../utils/setup.js";
import { expectMatchesSchema } from "../../utils/openapi.js";

let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;
let apiKey: string;

beforeAll(async () => {
  ({ ctx, client, apiUrl, apiKey } = await createTestContext(
    "compliance",
    "table-rows-groups",
  ));
});

afterAll(async () => {
  await cleanup(ctx);
});

let counter = 0;

const spending = {
  category: { type: "string", adds_up: "count" },
  payer: { type: "string" },
  amount: { type: "number", adds_up: "sum" },
  mean: { type: "number", adds_up: "average" },
  units: { type: "integer", adds_up: "max" },
  at: { type: "datetime", adds_up: "min" },
  on: { type: "date", adds_up: "max" },
  paid: { type: "boolean" },
};

function typeId(name: string): string {
  counter += 1;
  return `user.rows-groups-${name}-${counter}-${ctx.runId}`;
}

async function registered(
  columns: Record<string, unknown>,
  name = "budget",
): Promise<string> {
  const type = typeId(name);
  const made = await client.registerType({
    id: type,
    fields: { title: { type: "string" } },
    tables: { spend: { columns } },
  } as never);
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  return type;
}

async function itemOf(type: string, title = "Household budget") {
  const item = await client.createItem({
    type,
    properties: { title },
  } as never);
  expect(item.status, JSON.stringify(item.error)).toBe(201);
  trackItem(ctx, item.data.item.id);
  return item.data.item.id;
}

async function budget(columns: Record<string, unknown> = spending) {
  const type = await registered(columns);
  return { type, item: await itemOf(type) };
}

async function put(item: string, rows: Record<string, unknown>[]) {
  for (let start = 0; start < rows.length; start += 1000) {
    const operations = rows
      .slice(start, start + 1000)
      .map((values) => ({ op: "put", values }));
    const res = await client.writeRows(item, "spend", { operations });
    expect(res.status, JSON.stringify(res.error)).toBe(200);
  }
}

async function grouped(
  item: string,
  body: Record<string, unknown>,
  reader: MarfaClient = client,
): Promise<RowGroups> {
  const res = await reader.rowGroups(item, "spend", body);
  expect(res.status, JSON.stringify(res.error)).toBe(200);
  return res.data;
}

const keys = (groups: RowGroup[]) => groups.map((group) => group.key);
const counts = (groups: RowGroup[]) =>
  Object.fromEntries(
    groups.map((group) => [String(group.key), group.row_count]),
  );

async function narrowClient(
  types: Record<string, string>,
): Promise<MarfaClient> {
  counter += 1;
  const made = await client.createKey({
    label: `table-rows-groups-narrow-${counter}`,
    source: `${ctx.source}-narrow-${counter}`,
    type_permissions: types,
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  trackKey(ctx, made.data.id);
  return new MarfaClient({ baseUrl: apiUrl, apiKey: made.data.key });
}

async function refused(item: string, body: unknown) {
  const res = await client.rowGroups(
    item,
    "spend",
    body as Record<string, unknown>,
  );
  expect(res.status, JSON.stringify(res.data)).toBe(400);
  expect(res.error?.error.code).toBe("validation_error");
  return res.error?.error.details as Record<string, unknown> | undefined;
}

describe("totals by group", () => {
  it("groups rows by a column, totaling each group as the totals door totals its rows", async () => {
    const { item } = await budget();
    await put(item, [
      {
        category: "groceries",
        amount: 12.4,
        mean: 1,
        units: 3,
        at: "2026-01-02T09:00:00Z",
        on: "2026-01-02",
      },
      {
        category: "groceries",
        amount: 0.1,
        mean: 2,
        units: 5,
        at: "2026-01-01T09:00:00+01:00",
        on: "2026-01-09",
      },
      { category: "groceries", amount: 0.2, units: 1 },
      {
        category: "rent",
        amount: 950,
        mean: 4,
        at: "2026-01-01T00:00:00Z",
        on: "2026-01-01",
      },
      { category: "books", amount: 18.99 },
      { amount: 3 },
    ]);
    const answer = await grouped(item, {
      group: [{ by: "values.category" }],
    });
    await expectMatchesSchema(
      "POST",
      "/items/{id}/tables/{table}/groups",
      200,
      answer,
    );
    expect(keys(answer.groups)).toEqual(["books", "groceries", "rent", null]);
    const whole = await client.rowTotals(item, "spend");
    expect({ row_count: answer.row_count, totals: answer.totals }).toEqual(
      whole.data,
    );
    for (const group of answer.groups.filter((g) => g.key !== null)) {
      const alone = await client.rowTotals(
        item,
        "spend",
        `values.category eq ${JSON.stringify(group.key)}`,
      );
      expect(group, String(group.key)).toEqual({
        key: group.key,
        ...alone.data,
      });
    }
    expect(answer.groups[3]).toMatchObject({
      key: null,
      row_count: 1,
      totals: {
        amount: { sum: 3 },
        mean: { average: null },
        category: { count: 0 },
      },
    });

    const filtered = await grouped(item, {
      group: [{ by: "values.category" }],
      filter: "values.amount gt 1",
    });
    expect(counts(filtered.groups)).toEqual({
      books: 1,
      groceries: 1,
      rent: 1,
      null: 1,
    });
    const narrowed = await client.rowTotals(
      item,
      "spend",
      "values.amount gt 1",
    );
    expect({ row_count: filtered.row_count, totals: filtered.totals }).toEqual(
      narrowed.data,
    );
  });

  it("nests the second grouping in each group of the first, with exact subtotals", async () => {
    const { item } = await budget();
    await put(item, [
      { category: "groceries", payer: "Ash", amount: 0.1 },
      { category: "groceries", payer: "Ash", amount: 0.2 },
      { category: "groceries", payer: "Bo", amount: 0.7 },
      { category: "groceries", amount: 1.1 },
      { category: "rent", payer: "Bo", amount: 1e-7 },
      { category: "rent", payer: "Bo", amount: 1e16 },
      { category: "rent", payer: "Bo", amount: 1 },
      { payer: "Ash", amount: 5 },
    ]);
    const answer = await grouped(item, {
      group: [{ by: "values.category" }, { by: "values.payer" }],
    });
    expect(keys(answer.groups)).toEqual(["groceries", "rent", null]);
    expect(keys(answer.groups[0].groups!)).toEqual(["Ash", "Bo", null]);
    expect(keys(answer.groups[1].groups!)).toEqual(["Bo"]);
    expect(keys(answer.groups[2].groups!)).toEqual(["Ash"]);
    for (const outer of answer.groups.filter((g) => g.key !== null)) {
      const alone = await client.rowTotals(
        item,
        "spend",
        `values.category eq ${JSON.stringify(outer.key)}`,
      );
      expect({ row_count: outer.row_count, totals: outer.totals }).toEqual(
        alone.data,
      );
      for (const inner of outer.groups!.filter((g) => g.key !== null)) {
        const both = await client.rowTotals(
          item,
          "spend",
          `values.category eq ${JSON.stringify(outer.key)} AND values.payer eq ${JSON.stringify(inner.key)}`,
        );
        expect(inner, `${outer.key} ${inner.key}`).toEqual({
          key: inner.key,
          ...both.data,
        });
      }
    }
    expect(answer.groups[0].groups![2]).toMatchObject({
      key: null,
      row_count: 1,
      totals: { amount: { sum: 1.1 } },
    });
    expect(answer.groups[0].groups![0].groups).toBeUndefined();
  });

  it("orders groups by key with the null group last", async () => {
    const { item } = await budget();
    await put(item, [
      { category: "apple", amount: 10, paid: true },
      { category: "Zed", amount: -2, paid: false },
      { category: "Äpfel", amount: 1.5 },
      { category: "apple pie", amount: 10, paid: true },
      { amount: 1.25, paid: false },
    ]);
    expect(
      keys(
        (await grouped(item, { group: [{ by: "values.category" }] })).groups,
      ),
    ).toEqual(["Zed", "apple", "apple pie", "Äpfel", null]);
    expect(
      keys((await grouped(item, { group: [{ by: "values.amount" }] })).groups),
    ).toEqual([-2, 1.25, 1.5, 10]);
    expect(
      keys((await grouped(item, { group: [{ by: "values.paid" }] })).groups),
    ).toEqual([false, true, null]);
  });

  it("buckets a datetime by its date in the named time zone, and in UTC when none is named", async () => {
    const { item } = await budget();
    await put(item, [
      { category: "late in March", at: "2026-03-28T23:30:00Z" },
      { category: "late in June", at: "2026-06-28T23:30:00Z" },
      { category: "early in March", at: "2026-03-01T02:00:00Z" },
      { category: "New Year, offset", at: "2026-01-01T10:00:00+05:00" },
      { category: "New Year, UTC", at: "2026-01-01T05:00:00Z" },
      { category: "clocks change", at: "2026-03-29T12:00:00Z" },
    ]);
    const day = { by: "values.at", bucket: "day" };
    expect(
      counts(
        (await grouped(item, { group: [day], time_zone: "Europe/London" }))
          .groups,
      ),
    ).toEqual({
      "2026-01-01": 2,
      "2026-03-01": 1,
      "2026-03-28": 1,
      "2026-03-29": 1,
      "2026-06-29": 1,
    });
    expect(
      counts(
        (await grouped(item, { group: [day], time_zone: "America/New_York" }))
          .groups,
      ),
    ).toEqual({
      "2026-01-01": 2,
      "2026-02-28": 1,
      "2026-03-28": 1,
      "2026-03-29": 1,
      "2026-06-28": 1,
    });
    expect(counts((await grouped(item, { group: [day] })).groups)).toEqual({
      "2026-01-01": 2,
      "2026-03-01": 1,
      "2026-03-28": 1,
      "2026-03-29": 1,
      "2026-06-28": 1,
    });
    expect(
      counts(
        (await grouped(item, { group: [{ by: "values.at", bucket: "week" }] }))
          .groups,
      ),
    ).toEqual({
      "2025-12-29": 2,
      "2026-02-23": 1,
      "2026-03-23": 2,
      "2026-06-22": 1,
    });
    const months = await grouped(item, {
      group: [{ by: "values.at", bucket: "month" }],
      time_zone: "America/New_York",
    });
    expect(keys(months.groups)).toEqual([
      "2026-01-01",
      "2026-02-01",
      "2026-03-01",
      "2026-06-01",
    ]);
    expect(counts(months.groups)).toMatchObject({ "2026-03-01": 2 });
    expect(
      counts(
        (
          await grouped(item, {
            group: [{ by: "values.at", bucket: "year" }],
            time_zone: "Europe/London",
          })
        ).groups,
      ),
    ).toEqual({ "2026-01-01": 6 });
    const instants = await grouped(item, {
      group: [{ by: "values.at" }],
      time_zone: "Europe/London",
    });
    expect(counts(instants.groups)).toEqual({
      "2026-01-01T05:00:00.000Z": 2,
      "2026-03-01T02:00:00.000Z": 1,
      "2026-03-28T23:30:00.000Z": 1,
      "2026-03-29T12:00:00.000Z": 1,
      "2026-06-28T23:30:00.000Z": 1,
    });
  });

  it("buckets a date by its own date whatever the time zone", async () => {
    const { item } = await budget();
    await put(item, [
      { category: "first", on: "2026-03-01" },
      { category: "last", on: "2026-03-31" },
      { category: "next", on: "2026-04-01" },
    ]);
    for (const time_zone of [
      undefined,
      "Pacific/Kiritimati",
      "Pacific/Pago_Pago",
    ]) {
      const zone = time_zone === undefined ? {} : { time_zone };
      expect(
        counts(
          (
            await grouped(item, {
              group: [{ by: "values.on", bucket: "month" }],
              ...zone,
            })
          ).groups,
        ),
        time_zone,
      ).toEqual({ "2026-03-01": 2, "2026-04-01": 1 });
      expect(
        keys(
          (
            await grouped(item, {
              group: [{ by: "values.on", bucket: "day" }],
              ...zone,
            })
          ).groups,
        ),
        time_zone,
      ).toEqual(["2026-03-01", "2026-03-31", "2026-04-01"]);
    }
    expect(
      counts(
        (await grouped(item, { group: [{ by: "values.on", bucket: "week" }] }))
          .groups,
      ),
    ).toEqual({ "2026-02-23": 1, "2026-03-30": 2 });
  });

  it("counts a missing value and a value of another type in the null group", async () => {
    const after = { ...spending, contact: { type: "email" } };
    const before = {
      ...spending,
      on: { type: "string" },
      category: { type: "integer" },
      at: { type: "string" },
      contact: { type: "string" },
    };
    const type = await registered(before, "forced");
    const item = await itemOf(type);
    await put(item, [
      {
        on: "2026-01-05",
        category: 3,
        amount: 1,
        at: "2026-04-01T10:00:00Z",
        contact: "ash@example.com",
      },
      {
        on: "2026-02-30",
        category: 4,
        amount: 2,
        at: "2026-04-01T24:00:00Z",
        contact: "plain text",
      },
      { on: "soon", amount: 4 },
      { amount: 8 },
    ]);
    const asText = await grouped(item, {
      group: [{ by: "values.contact" }, { by: "values.at" }],
    });
    expect(keys(asText.groups)).toEqual([
      "ash@example.com",
      "plain text",
      null,
    ]);
    expect(keys(asText.groups[1].groups!)).toEqual(["2026-04-01T24:00:00Z"]);
    const forced = await client.replaceType(
      type,
      {
        id: type,
        fields: { title: { type: "string" } },
        tables: { spend: { columns: after } },
      },
      true,
    );
    expect(forced.status, JSON.stringify(forced.error)).toBe(200);
    expect(
      counts(
        (await grouped(item, { group: [{ by: "values.contact" }] })).groups,
      ),
    ).toEqual({ "ash@example.com": 1, null: 3 });
    for (const bucket of [undefined, "day"]) {
      const at = bucket ? { by: "values.at", bucket } : { by: "values.at" };
      expect(
        counts((await grouped(item, { group: [at] })).groups),
        bucket,
      ).toEqual({
        [bucket ? "2026-04-01" : "2026-04-01T10:00:00.000Z"]: 1,
        null: 3,
      });
    }
    const byDate = await grouped(item, { group: [{ by: "values.on" }] });
    expect(byDate.groups).toEqual([
      expect.objectContaining({ key: "2026-01-05", row_count: 1 }),
      expect.objectContaining({
        key: null,
        row_count: 3,
        totals: expect.objectContaining({ amount: { sum: 14 } }),
      }),
    ]);
    const byMonth = await grouped(item, {
      group: [{ by: "values.on", bucket: "month" }],
    });
    expect(counts(byMonth.groups)).toEqual({ "2026-01-01": 1, null: 3 });
    const byText = await grouped(item, { group: [{ by: "values.category" }] });
    expect(counts(byText.groups)).toEqual({ null: 4 });
  });

  it("counts equal numbers in one group and whole numbers in an integer column", async () => {
    const before = { ...spending, units: { type: "number" } };
    const type = await registered(before, "numbers");
    const item = await itemOf(type);
    const raw = await fetch(`${apiUrl}/items/${item}/tables/spend/rows`, {
      method: "POST",
      headers: {
        authorization: `Bearer ${apiKey}`,
        "content-type": "application/json",
      },
      body: `{"operations":[
        {"op":"put","values":{"amount":1,"units":3}},
        {"op":"put","values":{"amount":1.0,"units":3.0}},
        {"op":"put","values":{"amount":1.50,"units":2.5}},
        {"op":"put","values":{"amount":2,"units":-0.0}},
        {"op":"put","values":{"amount":0.30000000000000004}},
        {"op":"put","values":{"amount":10000000000000000000,"units":9007199254740992}}
      ]}`,
    });
    expect(raw.status, await raw.clone().text()).toBe(200);
    const byAmount = await grouped(item, { group: [{ by: "values.amount" }] });
    expect(byAmount.groups.map((g) => [g.key, g.row_count])).toEqual([
      [0.30000000000000004, 1],
      [1, 2],
      [1.5, 1],
      [2, 1],
      [1e19, 1],
    ]);
    expect(
      (await grouped(item, { group: [{ by: "values.units" }] })).groups.map(
        (g) => g.key,
      ),
    ).toContain(9007199254740992);
    const forced = await client.replaceType(
      type,
      {
        id: type,
        fields: { title: { type: "string" } },
        tables: { spend: { columns: spending } },
      },
      true,
    );
    expect(forced.status, JSON.stringify(forced.error)).toBe(200);
    const byUnits = await grouped(item, { group: [{ by: "values.units" }] });
    expect(byUnits.groups.map((g) => [g.key, g.row_count])).toEqual([
      [0, 1],
      [3, 2],
      [null, 3],
    ]);
  });

  it("counts an item ID withheld from the key in the null group", async () => {
    const hiddenType = typeId("private");
    expect(
      (
        await client.registerType({
          id: hiddenType,
          fields: { title: { type: "string" } },
        } as never)
      ).status,
    ).toBe(201);
    const hidden = await itemOf(hiddenType, "A private letter");
    const shownType = typeId("shared");
    expect(
      (
        await client.registerType({
          id: shownType,
          fields: { title: { type: "string" } },
        } as never)
      ).status,
    ).toBe(201);
    const shown = await itemOf(shownType, "A shared reading list");
    const type = await registered(
      { ...spending, about: { type: "item" } },
      "about",
    );
    const item = await itemOf(type);
    await put(item, [
      { category: "gifts", about: hidden, amount: 1 },
      { category: "gifts", about: shown, amount: 2 },
      { category: "books", amount: 4 },
    ]);
    const owner = await grouped(item, { group: [{ by: "values.about" }] });
    expect(keys(owner.groups)).toContain(hidden);
    expect(counts(owner.groups)).toMatchObject({
      [hidden]: 1,
      [shown]: 1,
      null: 1,
    });

    const reader = await narrowClient({ [type]: "read", [shownType]: "read" });
    const seen = await grouped(
      item,
      { group: [{ by: "values.about" }] },
      reader,
    );
    expect(keys(seen.groups)).toEqual([shown, null]);
    expect(seen.groups[1]).toMatchObject({
      row_count: 2,
      totals: { amount: { sum: 5 } },
    });
    expect(JSON.stringify(seen)).not.toContain(hidden);
    const nested = await grouped(
      item,
      { group: [{ by: "values.category" }, { by: "values.about" }] },
      reader,
    );
    expect(JSON.stringify(nested)).not.toContain(hidden);
    expect(counts(nested.groups[1].groups!)).toEqual({ [shown]: 1, null: 1 });
  });

  async function plainType(name: string, title: string) {
    const type = typeId(name);
    const made = await client.registerType({
      id: type,
      fields: { title: { type: "string" } },
    } as never);
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    return { type, item: await itemOf(type, title) };
  }

  async function forced(type: string, columns: Record<string, unknown>) {
    const res = await client.replaceType(
      type,
      {
        id: type,
        fields: { title: { type: "string" } },
        tables: { spend: { columns } },
      },
      true,
    );
    expect(res.status, JSON.stringify(res.error)).toBe(200);
  }

  it("counts a value with no recorded item reference in the null group after its column is forced to item", async () => {
    const hidden = (await plainType("private", "A private letter")).item;
    const type = await registered(
      { ...spending, about: { type: "string" } },
      "to-item",
    );
    const item = await itemOf(type);
    await put(item, [
      { about: "plain text", amount: 1 },
      { about: hidden, amount: 2 },
    ]);
    const reader = await narrowClient({ [type]: "read" });
    const by = { group: [{ by: "values.about" }] };
    for (const key of [client, reader]) {
      expect(counts((await grouped(item, by, key)).groups)).toEqual({
        "plain text": 1,
        [hidden]: 1,
      });
    }
    await forced(type, { ...spending, about: { type: "item" } });
    // table-row-cleanup records the id of the second row, and only when it has, the key groups by it.
    const management = getManagementClient();
    for (;;) {
      const mine = counts((await grouped(item, by)).groups);
      expect(counts((await grouped(item, by, reader)).groups)).toEqual({
        null: 2,
      });
      if (mine[hidden] === 1) {
        expect(mine).toEqual({ [hidden]: 1, null: 1 });
        break;
      }
      expect(mine).toEqual({ null: 2 });
      const job = (await management.listHousekeeping()).data.data.find(
        (row) => row.name === "table-row-cleanup",
      );
      if (!job?.running_since) {
        await management.runHousekeeping("table-row-cleanup");
      }
      await new Promise((r) => setTimeout(r, 50));
    }
    const finished = (await management.listHousekeeping()).data.data.find(
      (row) => row.name === "table-row-cleanup",
    );
    expect(finished?.last_outcome).toBe("succeeded");
    await put(item, [{ about: hidden, amount: 4 }]);
    expect(counts((await grouped(item, by)).groups)).toEqual({
      [hidden]: 2,
      null: 1,
    });
    const seen = await grouped(item, by, reader);
    expect(counts(seen.groups)).toEqual({ null: 3 });
  });

  it("withholds an item ID left in a column forced from item to string from a key that may not read the item", async () => {
    const hidden = (await plainType("private", "A private letter")).item;
    const shared = await plainType("shared", "A shared reading list");
    const type = await registered(
      { ...spending, about: { type: "item" } },
      "to-string",
    );
    const item = await itemOf(type);
    await put(item, [
      { about: hidden, amount: 1 },
      { about: shared.item, amount: 2 },
    ]);
    await forced(type, { ...spending, about: { type: "string" } });
    const by = { group: [{ by: "values.about" }] };
    expect(counts((await grouped(item, by)).groups)).toEqual({
      [hidden]: 1,
      [shared.item]: 1,
    });
    const reader = await narrowClient({
      [type]: "read",
      [shared.type]: "read",
    });
    const seen = await grouped(item, by, reader);
    expect(counts(seen.groups)).toEqual({ [shared.item]: 1, null: 1 });
    expect(JSON.stringify(seen)).not.toContain(hidden);
  });

  it("withholds a purged item's ID from a key that may not read every type, and keys it for one that does", async () => {
    const type = await registered(
      { ...spending, about: { type: "item" } },
      "purged",
    );
    const item = await itemOf(type);
    const note = await client.createItem({
      type: "core.note",
      properties: { title: "to purge" },
    } as never);
    expect(note.status, JSON.stringify(note.error)).toBe(201);
    const gone = note.data.item.id;
    await put(item, [{ about: gone, amount: 1 }]);
    const reader = await narrowClient({ [type]: "read", "core.note": "read" });
    const by = { group: [{ by: "values.about" }] };
    expect(keys((await grouped(item, by, reader)).groups)).toEqual([gone]);
    expect((await client.deleteItem(gone)).status).toBe(200);
    expect((await client.purgeItem(gone)).status).toBe(200);
    expect(keys((await grouped(item, by)).groups)).toEqual([gone]);
    const seen = await grouped(item, by, reader);
    expect(counts(seen.groups)).toEqual({ null: 1 });
    expect(JSON.stringify(seen)).not.toContain(gone);
  });

  it("keys a calendar date in a datetime column by its own date, with or without a bucket", async () => {
    const { item } = await budget();
    await put(item, [
      { category: "a date alone", at: "2026-03-01" },
      { category: "an instant", at: "2026-03-01T02:00:00Z" },
    ]);
    const zone = { time_zone: "America/New_York" };
    const days = await grouped(item, {
      group: [{ by: "values.at", bucket: "day" }],
      ...zone,
    });
    expect(counts(days.groups)).toEqual({ "2026-02-28": 1, "2026-03-01": 1 });
    const alone = await grouped(item, {
      group: [{ by: "values.at" }, { by: "values.category" }],
      ...zone,
    });
    expect(alone.groups.map((g) => [g.key, keys(g.groups!)])).toEqual([
      ["2026-03-01", ["a date alone"]],
      ["2026-03-01T02:00:00.000Z", ["an instant"]],
    ]);
  });

  it("refuses what the groups door does not take, naming it", async () => {
    const { item } = await budget();
    await put(item, [{ category: "rent", amount: 1 }]);
    const by = { by: "values.category" };
    expect(await refused(item, {})).toMatchObject({ field: "group" });
    expect(await refused(item, { group: [] })).toMatchObject({
      field: "group",
    });
    expect(await refused(item, { group: [by, by, by] })).toMatchObject({
      field: "group",
    });
    expect(await refused(item, { group: by })).toMatchObject({
      field: "group",
    });
    expect(await refused(item, { group: [{ by: "title" }] })).toMatchObject({
      field: "group.0.by",
    });
    expect(
      await refused(item, { group: [by, { by: "values.nope" }] }),
    ).toMatchObject({ field: "group.1.by" });
    expect(
      await refused(item, {
        group: [{ by: "values.amount", bucket: "month" }],
      }),
    ).toMatchObject({ field: "group.0.bucket" });
    expect(
      await refused(item, { group: [{ by: "values.on", bucket: "quarter" }] }),
    ).toMatchObject({ field: "group.0.bucket" });
    expect(
      await refused(item, { group: [by], time_zone: "Mars/Olympus" }),
    ).toMatchObject({ field: "time_zone" });
    expect(
      await refused(item, { group: [by], time_zone: "europe/london" }),
    ).toMatchObject({ field: "time_zone" });
    expect(
      await refused(item, { group: [by], filter: "values.nope eq 1" }),
    ).toMatchObject({ field: "filter" });
    for (const filter of ["values.on eq today", 'values.on gt "today"']) {
      expect(
        await refused(item, {
          group: [by],
          filter,
          time_zone: "Europe/London",
        }),
        filter,
      ).toMatchObject({ field: "filter" });
    }
    await refused(item, { group: [by], order: ["rent"] });
    await refused(item, { group: [by], hidden: [null] });
    expect(
      await grouped(item, { group: [by], time_zone: "Europe/London" }),
    ).toMatchObject({ row_count: 1 });

    for (const [path, table] of [
      ["undeclared table", "nothing"],
      ["unreadable item", "spend"],
    ] as const) {
      const reader =
        path === "unreadable item"
          ? await narrowClient({ "core.note": "read" })
          : client;
      const totals = await reader.rowTotals(item, table);
      const groups = await reader.rowGroups(item, table, { group: [by] });
      expect(totals.status, path).toBeGreaterThanOrEqual(400);
      expect([groups.status, groups.error?.error.code], path).toEqual([
        totals.status,
        totals.error?.error.code,
      ]);
    }
  });

  it(
    "refuses more than 100,000 rows, naming filter",
    { timeout: 300_000 },
    async () => {
      const { item } = await budget({
        n: { type: "integer" },
        category: { type: "string" },
      });
      await put(
        item,
        Array.from({ length: 100_001 }, (_, n) => ({
          n,
          category: n % 2 ? "odd" : "even",
        })),
      );
      const within = await grouped(item, {
        group: [{ by: "values.category" }],
        filter: "values.n lt 100000",
      });
      expect(within.row_count).toBe(100_000);
      expect(counts(within.groups)).toEqual({ even: 50_000, odd: 50_000 });
      const details = await refused(item, {
        group: [{ by: "values.category" }],
      });
      expect(details).toMatchObject({ field: "filter" });
    },
  );

  it(
    "refuses more than 1,000 groups across both groupings, naming group",
    { timeout: 120_000 },
    async () => {
      const { item } = await budget({
        n: { type: "integer" },
        category: { type: "string" },
      });
      await put(
        item,
        Array.from({ length: 999 }, (_, n) => ({ n, category: "books" })),
      );
      const both = { group: [{ by: "values.category" }, { by: "values.n" }] };
      const within = await grouped(item, both);
      expect(within.groups).toHaveLength(1);
      expect(within.groups[0].groups).toHaveLength(999);
      expect(
        (await grouped(item, { group: [{ by: "values.n" }] })).groups,
      ).toHaveLength(999);
      await put(item, [{ n: 999, category: "books" }]);
      expect(await refused(item, both)).toMatchObject({ field: "group" });
      expect(
        (await grouped(item, { group: [{ by: "values.n" }] })).groups,
      ).toHaveLength(1000);
      await put(item, [{ n: 1000, category: "books" }]);
      expect(
        await refused(item, { group: [{ by: "values.n" }] }),
      ).toMatchObject({ field: "group" });
    },
  );

  it(
    "refuses groups whose keys come to more than 4 MiB together across both groupings, naming group, and answers what the filter narrows them to",
    { timeout: 120_000 },
    async () => {
      const { item } = await budget({
        n: { type: "integer" },
        category: { type: "string" },
        payer: { type: "string" },
      });
      const text = (at: number, bytes: number) => {
        const start = `${String(at)}é`;
        return start + "k".repeat(bytes - 2 - Buffer.byteLength(start));
      };
      // As JSON, quotes included, the keys below 100 come to exactly 4 MiB: each payer that
      // both categories hold is answered in both.
      const [books, food] = [text(0, 1_000), text(1, 1_000)];
      const shared = Array.from({ length: 34 }, (_, at) =>
        text(10 + at, 60_000),
      );
      const own = [text(50, 56_152), text(51, 56_152)];
      const rows = [
        ...[...shared, shared[0]!].map((payer) => ({ category: books, payer })),
        ...[...shared, ...own].map((payer) => ({ category: food, payer })),
      ].map((row, n) => ({ n, ...row }));
      rows.push({ n: 100, category: food, payer: "past" });
      for (const row of rows) await put(item, [row]);
      const both = {
        group: [{ by: "values.category" }, { by: "values.payer" }],
      };
      const res = await client.rowGroups(item, "spend", both);
      expect(res.status).toBe(400);
      expect(res.error?.error).toMatchObject({
        code: "validation_error",
        details: { field: "group", limit_bytes: 4 * 1024 * 1024 },
      });
      await expectMatchesSchema(
        "POST",
        "/items/{id}/tables/{table}/groups",
        400,
        res.error,
      );

      const within = await grouped(item, {
        ...both,
        filter: "values.n lt 100",
      });
      expect(keys(within.groups)).toEqual([books, food]);
      expect(within.groups.map((group) => counts(group.groups!))).toEqual([
        Object.fromEntries(
          shared.map((payer, at) => [payer, at === 0 ? 2 : 1]),
        ),
        Object.fromEntries([...shared, ...own].map((payer) => [payer, 1])),
      ]);
    },
  );
});
