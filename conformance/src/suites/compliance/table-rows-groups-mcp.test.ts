import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import {
  createTestContext,
  trackItem,
  trackKey,
  cleanup,
} from "../../utils/setup.js";
import {
  callTool,
  connectMcp,
  toolError,
  toolResult,
  type McpConnection,
} from "../../utils/mcp.js";

let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;
let apiKey: string;
let mcp: McpConnection;

beforeAll(async () => {
  ({ ctx, client, apiUrl, apiKey } = await createTestContext(
    "compliance",
    "table-rows-groups-mcp",
  ));
  mcp = await connectMcp(apiUrl, apiKey);
});

afterAll(async () => {
  await mcp?.close();
  await cleanup(ctx);
});

const BUDGET = 40_000;

let counter = 0;

async function readingLog(): Promise<{ type: string; item: string }> {
  counter += 1;
  const type = `user.rows-groups-mcp-${counter}-${ctx.runId}`;
  const made = await client.registerType({
    id: type,
    fields: { title: { type: "string" } },
    tables: {
      sessions: {
        columns: {
          book: { type: "string", adds_up: "count" },
          pages: { type: "integer", adds_up: "sum" },
          read_at: { type: "datetime", adds_up: "min" },
        },
      },
    },
  } as never);
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  const item = await client.createItem({
    type,
    properties: { title: "Reading log" },
  } as never);
  expect(item.status, JSON.stringify(item.error)).toBe(201);
  trackItem(ctx, item.data.item.id);
  return { type, item: item.data.item.id };
}

async function put(item: string, rows: Record<string, unknown>[]) {
  for (let at = 0; at < rows.length; at += 1000) {
    const operations = rows
      .slice(at, at + 1000)
      .map((values) => ({ op: "put", values }));
    const res = await client.writeRows(item, "sessions", { operations });
    expect(res.status, JSON.stringify(res.error)).toBe(200);
  }
}

function read(args: Record<string, unknown>) {
  return callTool(mcp, "marfa_read_rows", { table: "sessions", ...args });
}

describe("marfa_read_rows with group", () => {
  it("answers groups as the groups door does, only when asked", async () => {
    const { item } = await readingLog();
    await put(item, [
      {
        book: "A Field Guide to Moss",
        pages: 30,
        read_at: "2026-10-31T23:30:00Z",
      },
      {
        book: "A Field Guide to Moss",
        pages: 12,
        read_at: "2026-11-02T08:00:00Z",
      },
      {
        book: "The Lighthouse Year",
        pages: 40,
        read_at: "2026-11-20T21:00:00Z",
      },
      { pages: 5, read_at: "2026-11-21T07:00:00Z" },
    ]);
    const group = [
      { by: "values.book" },
      { by: "values.read_at", bucket: "month" },
    ];
    for (const zone of [
      {},
      { time_zone: "Europe/London" },
      { time_zone: "Pacific/Auckland" },
    ]) {
      const asked = toolResult(
        await read({ id: item, group, filter: "values.pages gt 1", ...zone }),
      );
      const door = await client.rowGroups(item, "sessions", {
        group,
        filter: "values.pages gt 1",
        ...zone,
      });
      expect(door.status, JSON.stringify(door.error)).toBe(200);
      expect(asked.groups, JSON.stringify(zone)).toEqual(door.data.groups);
      expect(asked.rows).toHaveLength(4);
    }
    const auckland = toolResult(
      await read({
        id: item,
        group: [{ by: "values.read_at", bucket: "month" }],
        time_zone: "Pacific/Auckland",
      }),
    );
    expect((auckland.groups as { key: string }[]).map((g) => g.key)).toEqual([
      "2026-11-01",
    ]);

    const both = toolResult(
      await read({ id: item, group: [{ by: "values.book" }], totals: true }),
    );
    const totals = (await client.rowTotals(item, "sessions")).data;
    expect(both.totals).toEqual(totals.totals);
    expect(both.row_count).toBe(totals.row_count);
    expect(both).toHaveProperty("groups");

    for (const args of [{ id: item }, { id: item, totals: true }]) {
      const unasked = toolResult(await read(args));
      expect(unasked.rows).toHaveLength(4);
      expect(unasked).not.toHaveProperty("groups");
    }
  });

  it("refuses groups as the groups door does", async () => {
    const { item } = await readingLog();
    await put(item, [{ book: "The Lighthouse Year", pages: 4 }]);
    const cases: [string, Record<string, unknown>][] = [
      ["an undeclared column", { group: [{ by: "values.author" }] }],
      ["a field that is not a column", { group: [{ by: "title" }] }],
      [
        "a bucket on a text column",
        { group: [{ by: "values.book", bucket: "week" }] },
      ],
      [
        "three groupings",
        {
          group: [
            { by: "values.book" },
            { by: "values.pages" },
            { by: "values.book" },
          ],
        },
      ],
      [
        "a time zone that is not one",
        { group: [{ by: "values.book" }], time_zone: "Atlantis/Central" },
      ],
      [
        "a filter on an unknown column",
        { group: [{ by: "values.book" }], filter: "values.author eq 1" },
      ],
    ];
    for (const [label, args] of cases) {
      const door = await client.rowGroups(item, "sessions", args);
      expect(door.status, label).toBe(400);
      const refused = toolError(await read({ id: item, ...args }));
      expect(refused.code, label).toBe(door.error?.error.code);
    }
    const missing = await client.rowGroups(item, "nothing", {
      group: [{ by: "values.book" }],
    });
    expect(missing.status).toBe(404);
    expect(
      toolError(
        await read({
          id: item,
          table: "nothing",
          group: [{ by: "values.book" }],
        }),
      ).code,
    ).toBe(missing.error?.error.code);
    expect(
      toolError(await read({ id: item, time_zone: "Europe/London" })).code,
    ).toBe("validation_error");

    counter += 1;
    const made = await client.createKey({
      label: `rows-groups-mcp-narrow-${counter}`,
      source: `${ctx.source}-narrow-${counter}`,
      type_permissions: { "core.note": "read" },
    });
    expect(made.ok, JSON.stringify(made.error)).toBe(true);
    trackKey(ctx, made.data.id);
    const narrow = new MarfaClient({ baseUrl: apiUrl, apiKey: made.data.key });
    const door = await narrow.rowGroups(item, "sessions", {
      group: [{ by: "values.book" }],
    });
    expect(door.status).toBe(404);
    const unreadable = await connectMcp(apiUrl, made.data.key);
    try {
      const refused = toolError(
        await callTool(unreadable, "marfa_read_rows", {
          id: item,
          table: "sessions",
          group: [{ by: "values.book" }],
        }),
      );
      expect(refused.code).toBe(door.error?.error.code);
    } finally {
      await unreadable.close();
    }
  });

  it("refuses groups too large for one answer, with a hint", async () => {
    const { item } = await readingLog();
    const title = (n: number) =>
      `A long and winding title for a book in the reading log, volume ${String(n).padStart(4, "0")}`;
    await put(
      item,
      Array.from({ length: 150 }, (_, n) => ({ book: title(n), pages: n })),
    );
    const group = [{ by: "values.book" }];
    const fits = await read({ id: item, group, limit: 1 });
    const answer = toolResult(fits);
    expect(answer.groups).toHaveLength(150);
    expect(JSON.stringify(answer).length).toBeLessThan(BUDGET);

    await put(
      item,
      Array.from({ length: 850 }, (_, n) => ({
        book: title(n + 150),
        pages: n,
      })),
    );
    const door = await client.rowGroups(item, "sessions", { group });
    expect(door.status).toBe(200);
    expect(JSON.stringify(door.data).length).toBeGreaterThan(BUDGET);
    const refused = toolError(await read({ id: item, group, limit: 1 }));
    expect(refused.code).toBe("validation_error");
    expect(refused.hint).toEqual(expect.stringContaining("filter"));
    expect(
      toolResult(
        await read({ id: item, group, filter: "values.pages lt 50", limit: 1 }),
      ).groups,
    ).toHaveLength(100);
  });

  it("answers no row beside groups that leave no room for one, and refuses groups that leave no room for that", async () => {
    counter += 1;
    const type = `user.rows-groups-mcp-${counter}-${ctx.runId}`;
    const texts = Array.from({ length: 10 }, (_, n) => `t${n}`);
    const made = await client.registerType({
      id: type,
      fields: { title: { type: "string" } },
      tables: {
        sessions: {
          columns: {
            book: { type: "string", adds_up: "count" },
            ...Object.fromEntries(texts.map((t) => [t, { type: "string" }])),
          },
        },
      },
    } as never);
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    const created = await client.createItem({
      type,
      properties: { title: "Reading log" },
    } as never);
    expect(created.status, JSON.stringify(created.error)).toBe(201);
    const item = created.data.item.id;
    trackItem(ctx, item);
    const long = Object.fromEntries(texts.map((t) => [t, "x".repeat(1000)]));
    await put(item, [{ book: "Aardvark" }, { book: "Badger", ...long }]);
    const title = (n: number) =>
      `Volume ${String(n).padStart(4, "0")} ${"of a long series ".repeat(15)}`;
    await put(
      item,
      Array.from({ length: 100 }, (_, n) => ({ book: title(n) })),
    );
    const group = [{ by: "values.book" }];
    const groups = async () => {
      const door = await client.rowGroups(item, "sessions", { group });
      expect(door.status, JSON.stringify(door.error)).toBe(200);
      return door.data.groups;
    };
    const entry =
      JSON.stringify({ key: "", row_count: 1, totals: { book: { count: 1 } } })
        .length + 1;
    let pads = 0;
    const padTo = async (target: number) => {
      pads += 1;
      const now = JSON.stringify(await groups()).length;
      const name = `Zebra ${pads} `;
      await put(item, [
        { book: name + "z".repeat(target - now - entry - name.length) },
      ]);
      expect(JSON.stringify(await groups()).length).toBe(target);
    };

    const first = toolResult(await read({ id: item, limit: 1 }));
    expect(first.rows).toEqual([
      expect.objectContaining({ values: { book: "Aardvark" } }),
    ]);
    const cursor = first.next_cursor as string;
    const next = toolResult(await read({ id: item, cursor, limit: 1 }));
    expect(next.rows).toEqual([
      expect.objectContaining({
        values: expect.objectContaining({ book: "Badger" }),
      }),
    ]);

    await padTo(39_300);
    const crowded = await read({ id: item, group, cursor, limit: 1 });
    expect(crowded.text.length).toBeLessThanOrEqual(BUDGET);
    const answer = toolResult(crowded);
    expect(answer.rows).toEqual([]);
    expect(answer.next_cursor).toBe(cursor);
    expect(answer.groups).toEqual(await groups());
    expect(answer.hint).toEqual(expect.stringContaining("without group"));
    expect(answer).not.toHaveProperty("cut");

    const frame =
      JSON.stringify({
        id: item,
        table: "sessions",
        rows: [],
        next_cursor: null,
        groups: [],
      }).length - 2;
    await padTo(BUDGET - frame - 20);
    const full = await read({ id: item, group, cursor, limit: 1 });
    const refused = toolError(full);
    expect(refused.code).toBe("validation_error");
    expect(refused.hint).toEqual(expect.stringContaining("filter"));
  });
});
