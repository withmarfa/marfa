import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import { editLineFile, readLineFile } from "../../utils/archive.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";

let origin: FreshServer;
let destination: FreshServer;
beforeEach(async () => {
  [origin, destination] = await Promise.all([
    bootFreshServer("own-restore-origin"),
    bootFreshServer("own-restore-destination"),
  ]);
}, 2 * FRESH_SERVER_TIMEOUT_MS);
afterEach(async () => {
  await Promise.all([origin?.stop(), destination?.stop()]);
}, FRESH_SERVER_TIMEOUT_MS);

const working = (server: FreshServer) =>
  new MarfaClient({ baseUrl: server.apiUrl, apiKey: server.workingKey });
const owner = (server: FreshServer) =>
  new MarfaClient({
    baseUrl: server.apiUrl,
    controlSocket: server.controlSocket,
  });

async function archiveOf(client: MarfaClient) {
  const exported = await client.exportArchive({ state: "any" });
  expect(
    exported.status,
    Buffer.from(exported.data).toString().slice(0, 500),
  ).toBe(200);
  return exported.data;
}

async function rowNames(client: MarfaClient, id: string) {
  const listed = await client.listRows(id, "table");
  expect(listed.status, JSON.stringify(listed.error)).toBe(200);
  return listed.data.data.map((row) => row.values.name);
}

describe("a restore of an item that keeps a table", () => {
  it(
    "refuses an item of a type below core.table whose columns a table cannot take, naming the column",
    async () => {
      const source = working(origin);
      const sheet = "user.sheet";
      expect(
        (
          await source.registerType({
            id: sheet,
            parent: "core.table",
            fields: { owner: { type: "string" } },
          })
        ).status,
      ).toBe(201);
      const made = await source.createItem({
        type: sheet,
        properties: { title: "Sheet", columns: { a: { type: "string" } } },
      });
      expect(made.status, JSON.stringify(made.error)).toBe(201);
      const id = made.data.item.id;
      const exported = await archiveOf(source);
      expect(readLineFile(exported, "items")).toContain(id);

      const restoredWhole = await owner(destination).restoreArchive(exported);
      expect(restoredWhole.status, JSON.stringify(restoredWhole.error)).toBe(
        200,
      );
      const reset = await bootFreshServer("own-restore-refusing");
      try {
        const broken = editLineFile(exported, "items", (text) =>
          text.replace('"a":{"type":"string"}', '"a":{"type":"money"}'),
        );
        expect(readLineFile(broken, "items")).toContain('"money"');
        const refused = await owner(reset).restoreArchive(broken);
        expect(refused.status, JSON.stringify(refused.data)).toBe(400);
        expect(refused.error?.error.code).toBe("invalid_properties");
        expect(refused.error?.error.details).toMatchObject({
          field: "properties.columns.a.type",
          item_id: id,
        });
        expect((await working(reset).getItem(id)).status).toBe(404);
      } finally {
        await reset.stop();
      }
    },
    3 * FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "restores an item whose column names enum_values on a column that is not an enum as the archive holds it",
    async () => {
      const source = working(origin);
      const sheet = "user.sheet";
      expect(
        (
          await source.registerType({
            id: sheet,
            parent: "core.table",
            fields: { owner: { type: "string" } },
          })
        ).status,
      ).toBe(201);
      const made = await source.createItem({
        type: sheet,
        properties: { title: "Sheet", columns: { a: { type: "string" } } },
      });
      expect(made.status, JSON.stringify(made.error)).toBe(201);
      const id = made.data.item.id;
      const listed = { type: "string", enum_values: ["x"] };
      // The witness: a write of the same column is refused.
      const refused = await source.createItem({
        type: sheet,
        properties: { title: "Sheet", columns: { a: listed } },
      });
      expect(refused.status).toBe(400);

      const stray = editLineFile(await archiveOf(source), "items", (text) =>
        text.replace(
          '"a":{"type":"string"}',
          '"a":{"type":"string","enum_values":["x"]}',
        ),
      );
      expect(readLineFile(stray, "items")).toContain('"enum_values":["x"]');
      const restored = await owner(destination).restoreArchive(stray);
      expect(restored.status, JSON.stringify(restored.error)).toBe(200);
      const read = await working(destination).getItem(id);
      expect(read.data.item.properties.columns).toEqual({ a: listed });
    },
    3 * FRESH_SERVER_TIMEOUT_MS,
  );

  it("exports and restores the rows of an item of core.table, as unlogged rows that a later write can undo", async () => {
    const source = working(origin);
    const columns = {
      name: { type: "string" },
      amount: { type: "number", adds_up: "sum" },
    };
    const made = await source.createItem({
      type: "core.table",
      properties: { title: "Ledger", columns },
    });
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    const id = made.data.item.id;
    const written = await source.writeRows(id, "table", {
      operations: [
        { op: "put", values: { name: "rent", amount: 900 } },
        { op: "put", values: { name: "tea", amount: 4 } },
      ],
    });
    expect(written.status, JSON.stringify(written.error)).toBe(200);
    const rowsOf = async (on: MarfaClient) => {
      const listed = await on.listRows(id, "table", { limit: 1000 });
      expect(listed.status, JSON.stringify(listed.error)).toBe(200);
      return listed.data.data;
    };
    const sent = await rowsOf(source);
    expect(sent).toHaveLength(2);

    const exported = await archiveOf(source);
    expect(readLineFile(exported, "rows")).toContain(id);
    const restored = await owner(destination).restoreArchive(exported);
    expect(restored.status, JSON.stringify(restored.error)).toBe(200);
    expect(restored.data).toMatchObject({ rows_imported: 2, rows_skipped: 0 });

    const target = working(destination);
    expect(await rowsOf(target)).toEqual(sent);
    const summary = (await target.listTables(id)).data.data;
    expect(summary).toMatchObject([
      { name: "table", row_count: 2, changed_at: expect.any(String) },
    ]);
    expect((await target.rowTotals(id, "table")).data.totals).toEqual({
      amount: { sum: 904 },
    });

    const unlogged = summary[0]!.last_batch!;
    const refused = await target.undoBatch(id, "table", unlogged);
    expect(refused.status, JSON.stringify(refused.data)).toBe(404);
    expect(refused.error?.error.code).toBe("batch_not_found");

    const changed = await target.writeRows(id, "table", {
      operations: [{ op: "patch", id: sent[0]!.id, values: { amount: 1 } }],
    });
    expect(changed.status, JSON.stringify(changed.error)).toBe(200);
    const undone = await target.undoBatch(id, "table", changed.data.batch!);
    expect(undone.status, JSON.stringify(undone.error)).toBe(200);
    const values = (rows: { id: string; values: unknown }[]) =>
      rows.map(({ id, values }) => ({ id, values }));
    expect(values(await rowsOf(target))).toEqual(values(sent));
  });

  it("finds the rows a restore writes to an item of core.table by the columns the item marks searchable", async () => {
    const source = working(origin);
    const made = await source.createItem({
      type: "core.table",
      properties: {
        title: "Notes",
        columns: {
          said: { type: "string", searchable: true },
          aside: { type: "string" },
        },
      },
    });
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    const id = made.data.item.id;
    const written = await source.writeRows(id, "table", {
      operations: [{ op: "put", values: { said: "heron", aside: "osprey" } }],
    });
    expect(written.status, JSON.stringify(written.error)).toBe(200);
    const restored = await owner(destination).restoreArchive(
      await archiveOf(source),
    );
    expect(restored.status, JSON.stringify(restored.error)).toBe(200);

    const target = working(destination);
    const found = async (q: string) => {
      const res = await target.search(q);
      expect(res.status, JSON.stringify(res.error)).toBe(200);
      return res.data.data.flatMap((hit) => (hit.row ? [hit.row] : []));
    };
    expect(await found("heron")).toEqual([
      { table: "table", id: written.data.results[0]!.id, column: "said" },
    ]);
    expect(await found("osprey")).toEqual([]);
  });

  it("exports and restores an item of core.table whose column names a type deleted with force", async () => {
    const source = working(origin);
    const target = "user.gone";
    expect(
      (
        await source.registerType({
          id: target,
          fields: { title: { type: "string" } },
        })
      ).status,
    ).toBe(201);
    const columns = {
      link: { type: "item", type_constraints: [target] },
      name: { type: "string" },
    };
    const made = await source.createItem({
      type: "core.table",
      properties: { title: "Links", columns },
    });
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    const id = made.data.item.id;
    expect((await source.deleteType(target, true)).status).toBe(200);
    expect((await source.getType(target)).status).toBe(404);

    const exported = await archiveOf(source);
    const restored = await owner(destination).restoreArchive(exported);
    expect(restored.status, JSON.stringify(restored.error)).toBe(200);
    const held = await working(destination).getItem(id);
    expect(held.status, JSON.stringify(held.error)).toBe(200);
    expect(held.data.item.properties.columns).toEqual(columns);
  });

  it("refuses a restored item of core.table whose column has an empty type_constraints, naming it", async () => {
    const source = working(origin);
    const target = "user.gone";
    expect(
      (
        await source.registerType({
          id: target,
          fields: { title: { type: "string" } },
        })
      ).status,
    ).toBe(201);
    const made = await source.createItem({
      type: "core.table",
      properties: {
        title: "Links",
        columns: { link: { type: "item", type_constraints: [target] } },
      },
    });
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    const id = made.data.item.id;
    expect((await source.deleteType(target, true)).status).toBe(200);
    const exported = await archiveOf(source);

    const emptied = editLineFile(exported, "items", (text) =>
      text.replace(/"type_constraints":\["[^"]*"\]/, '"type_constraints":[]'),
    );
    expect(readLineFile(emptied, "items")).toContain('"type_constraints":[]');
    const refused = await owner(destination).restoreArchive(emptied);
    expect(refused.status, JSON.stringify(refused.data)).toBe(400);
    expect(refused.error?.error.code).toBe("invalid_properties");
    expect(refused.error?.error.details).toMatchObject({
      field: "properties.columns.link.type_constraints",
      item_id: id,
    });
    expect((await working(destination).getItem(id)).status).toBe(404);
  });
});

describe("a restore of an item whose table has an order", () => {
  it(
    "restores an item's order with its table, and an order of core.table that names no column as the archive holds it",
    async () => {
      const source = working(origin);
      const made = await source.createItem({
        type: "core.table",
        properties: {
          title: "Ranked",
          columns: { name: { type: "string" }, rank: { type: "string" } },
          order: "rank",
        },
      });
      expect(made.status, JSON.stringify(made.error)).toBe(201);
      const id = made.data.item.id;
      const written = await source.writeRows(id, "table", {
        operations: [
          { op: "put", values: { name: "second", rank: "b" } },
          { op: "put", values: { name: "first", rank: "a" } },
        ],
      });
      expect(written.status, JSON.stringify(written.error)).toBe(200);
      const exported = await archiveOf(source);

      const restored = await owner(destination).restoreArchive(exported);
      expect(restored.status, JSON.stringify(restored.error)).toBe(200);
      expect(await rowNames(working(destination), id)).toEqual([
        "first",
        "second",
      ]);

      const stray = editLineFile(exported, "items", (text) =>
        text.replace('"order":"rank"', '"order":"gone"'),
      );
      expect(readLineFile(stray, "items")).toContain('"order":"gone"');
      const other = await bootFreshServer("own-restore-stray-order");
      try {
        const taken = await owner(other).restoreArchive(stray);
        expect(taken.status, JSON.stringify(taken.error)).toBe(200);
        const target = working(other);
        const held = await target.getItem(id);
        expect(held.data.item.properties.order).toBe("gone");
        expect(await rowNames(target, id)).toEqual(["second", "first"]);
        expect(readLineFile(await archiveOf(target), "items")).toContain(
          '"order":"gone"',
        );
      } finally {
        await other.stop();
      }
    },
    3 * FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "keeps a stored order that names no column through export and restore, reading rows as they were made",
    async () => {
      const source = working(origin);
      const sheet = "user.sheet";
      const columns = {
        name: { type: "string" },
        rank: { type: "string" },
        done: { type: "boolean" },
      };
      expect(
        (
          await source.registerType({
            id: sheet,
            fields: { title: { type: "string" } },
          })
        ).status,
      ).toBe(201);
      const stored: { id: string; order: unknown }[] = [];
      for (const [order, table] of [
        ["gone", columns],
        ["done", columns],
        [3, columns],
        ["gone", undefined],
      ] as const) {
        const made = await source.createItem({
          type: sheet,
          properties: {
            title: "Stray",
            order,
            ...(table === undefined ? {} : { columns: table }),
          },
        });
        expect(made.status, JSON.stringify(made.error)).toBe(201);
        stored.push({ id: made.data.item.id, order });
      }
      // A forced delete keeps the items, and the type comes back under `core.table`.
      expect((await source.deleteType(sheet, true)).status).toBe(200);
      const placed = await source.registerType({
        id: sheet,
        parent: "core.table",
        fields: { owner: { type: "string" } },
      });
      expect(placed.status, JSON.stringify(placed.error)).toBe(201);

      const id = stored[0]!.id;
      const written = await source.writeRows(id, "table", {
        operations: [
          { op: "put", values: { name: "second", rank: "b" } },
          { op: "put", values: { name: "first", rank: "a" } },
        ],
      });
      expect(written.status, JSON.stringify(written.error)).toBe(200);
      // The witness: by `rank` the rows read the other way.
      const ranked = await source.listRows(id, "table", {
        sort: "values.rank",
      });
      expect(ranked.data.data.map((row) => row.values.name)).toEqual([
        "first",
        "second",
      ]);
      const asMade = ["second", "first"];
      expect(await rowNames(source, id)).toEqual(asMade);

      const restored = await owner(destination).restoreArchive(
        await archiveOf(source),
      );
      expect(restored.status, JSON.stringify(restored.error)).toBe(200);
      const target = working(destination);
      for (const one of stored) {
        const held = await target.getItem(one.id);
        expect(held.data.item.properties.order, String(one.order)).toBe(
          one.order,
        );
      }
      expect(await rowNames(target, id)).toEqual(asMade);

      const change = async (
        changes: { properties: Record<string, unknown> } & {
          clear_properties?: string[];
        },
      ) =>
        target.updateItem(id, {
          ...changes,
          version: (await target.getItem(id)).data.item.version,
        });
      const wider = { ...columns, note: { type: "string" } };
      for (const properties of [{ order: "missing" }, { columns: wider }]) {
        const refused = await change({ properties });
        expect(refused.status, JSON.stringify(refused.data)).toBe(400);
        expect(refused.error?.error.code).toBe("invalid_properties");
        expect(refused.error?.error.details).toMatchObject({
          errors: [{ path: "/properties/order" }],
        });
      }
      const renamed = await change({ properties: { title: "Renamed" } });
      expect(renamed.status, JSON.stringify(renamed.error)).toBe(200);
      expect(renamed.data.item.properties.order).toBe("gone");
      const cleared = await change({
        properties: { columns: wider },
        clear_properties: ["order"],
      });
      expect(cleared.status, JSON.stringify(cleared.error)).toBe(200);
    },
    3 * FRESH_SERVER_TIMEOUT_MS,
  );
});
