import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { v7 as uuidv7 } from "uuid";
import { MarfaClient } from "../../client/api.js";
import type { ApiResponse, TestContext } from "../../client/types.js";
import {
  createTestContext,
  trackItem,
  trackKey,
  cleanup,
} from "../../utils/setup.js";

let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;

beforeAll(async () => {
  ({ ctx, client, apiUrl } = await createTestContext(
    "compliance",
    "table-rows-columns",
  ));
});

afterAll(async () => {
  await cleanup(ctx);
});

let counter = 0;

async function ledger(): Promise<{ type: string; item: string }> {
  counter += 1;
  const type = `user.rows-columns-${counter}-${ctx.runId}`;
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
    properties: { title: "Ledger" },
  } as never);
  expect(item.status, JSON.stringify(item.error)).toBe(201);
  trackItem(ctx, item.data.item.id);
  return { type, item: item.data.item.id };
}

async function put(
  item: string,
  rows: Record<string, unknown>[],
): Promise<string[]> {
  const res = await client.writeRows(item, "lines", {
    operations: rows.map((values) => ({ op: "put", values })),
  });
  expect(res.status, JSON.stringify(res.error)).toBe(200);
  return res.data.results.map((r) => r.id);
}

async function reader(types: Record<string, "read">): Promise<MarfaClient> {
  counter += 1;
  const made = await client.createKey({
    label: `rows-columns-narrow-${counter}`,
    source: `${ctx.source}-narrow-${counter}`,
    type_permissions: types,
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  trackKey(ctx, made.data.id);
  return new MarfaClient({ baseUrl: apiUrl, apiKey: made.data.key });
}

function expectRefusedAt(res: ApiResponse<unknown>, label: string): void {
  expect(res.status, label).toBe(400);
  expect(res.error?.error.code, label).toBe("validation_error");
  expect(res.error?.error.details, label).toMatchObject({ field: "columns" });
}

describe("choosing the columns of a row read", () => {
  it("answers only the columns named, a row's id, updated_at and version always, and every column when none is named", async () => {
    const { item } = await ledger();
    const [both, onlyAmount] = await put(item, [
      { amount: 3, memo: "tea" },
      { amount: 4 },
    ]);

    const whole = (await client.getRow(item, "lines", both!)).data;
    expect(whole.values).toEqual({ amount: 3, memo: "tea" });

    const page = await client.listRows(item, "lines", { columns: "memo" });
    expect(page.status, JSON.stringify(page.error)).toBe(200);
    const byId = new Map(page.data.data.map((row) => [row.id, row]));
    expect(byId.get(both!)?.values).toEqual({ memo: "tea" });
    expect(byId.get(onlyAmount!)?.values).toEqual({});
    for (const row of page.data.data) {
      expect(Object.keys(row).sort()).toEqual([
        "fingerprint",
        "id",
        "updated_at",
        "values",
        "version",
      ]);
    }
    expect(byId.get(both!)?.updated_at).toBe(whole.updated_at);
    expect(byId.get(both!)?.version).toBe(whole.version);

    const row = await client.getRow(item, "lines", both!, "amount");
    expect(row.status, JSON.stringify(row.error)).toBe(200);
    expect(row.data.values).toEqual({ amount: 3 });
    expect(row.data.id).toBe(both);
    expect(row.data.updated_at).toBe(whole.updated_at);
    expect(row.data.version).toBe(whole.version);

    const all = await client.listRows(item, "lines", {
      columns: "amount,memo,about",
    });
    expect(all.data.data).toEqual(
      (await client.listRows(item, "lines")).data.data,
    );
  });

  it("takes a column named more than once as named once", async () => {
    const { item } = await ledger();
    const [id] = await put(item, [{ amount: 1, memo: "a" }]);
    const once = await client.listRows(item, "lines", { columns: "memo" });
    const repeated = await client.listRows(item, "lines", {
      columns: "memo,memo,memo",
    });
    expect(repeated.status, JSON.stringify(repeated.error)).toBe(200);
    expect(repeated.data).toEqual(once.data);
    const row = await client.getRow(item, "lines", id!, "memo,memo");
    expect(row.data.values).toEqual({ memo: "a" });
  });

  it("names a withheld column in withheld only when it is named, and never in values", async () => {
    const hiddenType = `user.rows-columns-private-${++counter}-${ctx.runId}`;
    expect(
      (
        await client.registerType({
          id: hiddenType,
          fields: { title: { type: "string" } },
        } as never)
      ).status,
    ).toBe(201);
    const hidden = await client.createItem({
      type: hiddenType,
      properties: { title: "Hidden" },
    } as never);
    trackItem(ctx, hidden.data.item.id);
    const { type, item } = await ledger();
    const [secret] = await put(item, [
      { amount: 1, memo: "m", about: hidden.data.item.id },
    ]);
    const narrow = await reader({ [type]: "read" });

    const unchosen = await narrow.listRows(item, "lines", {
      columns: "amount",
    });
    expect(unchosen.status, JSON.stringify(unchosen.error)).toBe(200);
    expect(unchosen.data.data[0]).toMatchObject({
      id: secret,
      values: { amount: 1 },
    });
    expect(unchosen.data.data[0]).not.toHaveProperty("withheld");
    const unchosenRow = await narrow.getRow(item, "lines", secret!, "amount");
    expect(unchosenRow.data.values).toEqual({ amount: 1 });
    expect(unchosenRow.data).not.toHaveProperty("withheld");

    const chosen = await narrow.listRows(item, "lines", {
      columns: "about,amount",
    });
    expect(chosen.data.data[0]?.values).toEqual({ amount: 1 });
    expect(chosen.data.data[0]?.withheld).toEqual(["about"]);
    const chosenRow = await narrow.getRow(item, "lines", secret!, "about");
    expect(chosenRow.data.values).toEqual({});
    expect(chosenRow.data.withheld).toEqual(["about"]);

    const uncut = await narrow.listRows(item, "lines");
    expect(uncut.data.data[0]?.values).toEqual({ amount: 1, memo: "m" });
    expect(uncut.data.data[0]?.withheld).toEqual(["about"]);
    const owner = await client.listRows(item, "lines", { columns: "about" });
    expect(owner.data.data[0]?.values).toEqual({ about: hidden.data.item.id });
    expect(owner.data.data[0]).not.toHaveProperty("withheld");
  });

  it("selects, orders and pages the rows as without columns, a filter or sort naming a column left out", async () => {
    const { item } = await ledger();
    await put(
      item,
      Array.from({ length: 12 }, (_, n) => ({
        amount: (n * 7) % 12,
        memo: `m${n}`,
      })),
    );
    const asked = {
      filter: 'values.amount gt 2 AND values.memo contains "m"',
      sort: "values.amount",
      direction: "desc" as const,
      limit: 5,
    };
    const without = await client.listRows(item, "lines", asked);
    expect(without.status, JSON.stringify(without.error)).toBe(200);
    expect(without.data.data.length).toBeGreaterThan(0);
    const narrowed = await client.listRows(item, "lines", {
      ...asked,
      columns: "memo",
    });
    expect(narrowed.status, JSON.stringify(narrowed.error)).toBe(200);
    expect(narrowed.data.data.map((row) => row.id)).toEqual(
      without.data.data.map((row) => row.id),
    );
    expect(narrowed.data.data.map((row) => row.values)).toEqual(
      without.data.data.map((row) => ({ memo: row.values.memo })),
    );
    expect(narrowed.data.next_cursor).not.toBeNull();
    expect(narrowed.data.next_cursor).toBe(without.data.next_cursor);
  });

  it("continues a cursor whether or not the page that answered it or the read that continues it names columns", async () => {
    const { item } = await ledger();
    await put(
      item,
      Array.from({ length: 9 }, (_, n) => ({ amount: n, memo: `m${n}` })),
    );
    const sort = { sort: "values.amount", limit: 3 };
    const walk = async (
      first: string | undefined,
      then: string | undefined,
    ): Promise<unknown[]> => {
      const seen: unknown[] = [];
      let cursor: string | undefined;
      for (let page = 0; page < 5; page++) {
        const read = await client.listRows(item, "lines", {
          ...sort,
          ...(cursor ? { cursor } : {}),
          ...((page === 0 ? first : then) === undefined
            ? {}
            : { columns: (page === 0 ? first : then)! }),
        });
        expect(read.status, JSON.stringify(read.error)).toBe(200);
        seen.push(...read.data.data.map((row) => row.id));
        if (read.data.next_cursor === null) break;
        cursor = read.data.next_cursor;
      }
      return seen;
    };
    const baseline = await walk(undefined, undefined);
    expect(baseline).toHaveLength(9);
    expect(await walk("memo", undefined)).toEqual(baseline);
    expect(await walk(undefined, "amount")).toEqual(baseline);
    expect(await walk("memo", "amount,memo")).toEqual(baseline);
  });

  it("refuses columns that name a column the table does not declare, hold an empty entry or are empty, naming columns", async () => {
    const { item } = await ledger();
    const [id] = await put(item, [{ amount: 1 }]);
    for (const columns of [
      "colour",
      "amount,colour",
      "amount,,memo",
      ",",
      "",
      "values.amount",
      "id",
      "updated_at",
    ]) {
      expectRefusedAt(
        await client.listRows(item, "lines", { columns }),
        `list ${JSON.stringify(columns)}`,
      );
      expectRefusedAt(
        await client.getRow(item, "lines", id!, columns),
        `row ${JSON.stringify(columns)}`,
      );
    }
    const missing = await client.getRow(item, "lines", uuidv7(), "amount");
    expect(missing.status).toBe(404);
    expect(missing.error?.error.code).toBe("row_not_found");
  });

  it("refuses a list of more than 64 columns and takes one of 64", async () => {
    const { item } = await ledger();
    const [id] = await put(item, [{ amount: 1 }]);
    const entries = (count: number) => Array(count).fill("amount").join(",");
    const at = await client.listRows(item, "lines", { columns: entries(64) });
    expect(at.status, JSON.stringify(at.error)).toBe(200);
    expect(at.data.data[0]?.values).toEqual({ amount: 1 });
    const row = await client.getRow(item, "lines", id!, entries(64));
    expect(row.status, JSON.stringify(row.error)).toBe(200);
    expectRefusedAt(
      await client.listRows(item, "lines", { columns: entries(65) }),
      "list of 65",
    );
    expectRefusedAt(
      await client.getRow(item, "lines", id!, entries(65)),
      "row of 65",
    );
  });
});
