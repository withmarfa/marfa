import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type {
  BulkActionJob,
  RowOperation,
  TestContext,
} from "../../client/types.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  stopFreshServers,
} from "../../utils/fresh-server.js";
import { v7 as uuidv7 } from "uuid";
import { archiveLines, itemsArchive } from "../../utils/archive.js";
import { callTool, connectMcp, toolError } from "../../utils/mcp.js";
import {
  operatorOf,
  QUIET_SCHEDULE,
  quiet,
  runJob,
} from "../../utils/moved-clock.js";
import { everythingClient } from "../../utils/own-blob-server.js";
import {
  createTestContext,
  getManagementClient,
  getOwnerClient,
  trackItem,
  trackKey,
  cleanup,
} from "../../utils/setup.js";

let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;
let apiKey: string;

beforeAll(async () => {
  ({ ctx, client, apiUrl, apiKey } = await createTestContext(
    "compliance",
    "table-rows-lifecycle",
  ));
});

afterAll(async () => {
  await cleanup(ctx);
});

afterAll(stopFreshServers, 2 * FRESH_SERVER_TIMEOUT_MS);

let counter = 0;

function typeId(label: string): string {
  counter += 1;
  return `user.rows-life-${label}-${counter}-${ctx.runId}`;
}

const LINES = {
  lines: { columns: { amount: { type: "number" }, memo: { type: "string" } } },
};

async function register(
  id: string,
  tables: Record<string, unknown> = LINES,
): Promise<string> {
  const made = await client.registerType({
    id,
    fields: { title: { type: "string" } },
    tables,
  } as never);
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  return id;
}

async function itemOf(type: string, title = "Ledger") {
  const made = await client.createItem({
    type,
    properties: { title },
  } as never);
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  trackItem(ctx, made.data.item.id);
  return made.data.item;
}

async function put(
  item: string,
  values: Record<string, unknown>[],
  table = "lines",
) {
  const res = await client.writeRows(item, table, {
    operations: values.map((v) => ({ op: "put", values: v }) as RowOperation),
  });
  expect(res.status, JSON.stringify(res.error)).toBe(200);
  return res.data;
}

async function narrowReader(
  types: Record<string, string>,
): Promise<MarfaClient> {
  counter += 1;
  const made = await client.createKey({
    label: `table-rows-life-${counter}`,
    source: `${ctx.source}-life-${counter}`,
    type_permissions: types,
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  trackKey(ctx, made.data.id);
  return new MarfaClient({ baseUrl: apiUrl, apiKey: made.data.key });
}

describe("activity", () => {
  it("moves last_activity_at, and not updated_at or version, when a row changes", async () => {
    const made = await itemOf(await register(typeId("activity")));
    expect(made.last_activity_at).toBe(made.updated_at);
    await new Promise((r) => setTimeout(r, 5));
    const written = await put(made.id, [{ amount: 1 }]);
    const read = (await client.getItem(made.id)).data.item;
    expect(read.version).toBe(made.version);
    expect(read.updated_at).toBe(made.updated_at);
    expect(read.last_activity_at).toBe(written.last_activity_at);
    expect(read.last_activity_at! > made.updated_at!).toBe(true);

    await new Promise((r) => setTimeout(r, 5));
    const updated = await client.updateItem(made.id, {
      properties: { title: "Renamed" },
      version: read.version,
    });
    expect(updated.status, JSON.stringify(updated.error)).toBe(200);
    expect(updated.data.item.last_activity_at).toBe(
      updated.data.item.updated_at,
    );
  });

  it("lists items by last_activity_at", async () => {
    const type = await register(typeId("listing"));
    const older = await itemOf(type, "older");
    const newer = await itemOf(type, "newer");
    await new Promise((r) => setTimeout(r, 5));
    await put(older.id, [{ amount: 1 }]);
    const listed = async (direction: "asc" | "desc") =>
      (
        await client.listItems({ type, sort: "last_activity_at", direction })
      ).data.data.map((i) => i.id);
    expect(await listed("desc")).toEqual([older.id, newer.id]);
    expect(await listed("asc")).toEqual([newer.id, older.id]);
    const byCreation = (
      await client.listItems({ type, sort: "created_at", direction: "desc" })
    ).data.data.map((i) => i.id);
    expect(byCreation).toEqual([newer.id, older.id]);
  });
});

describe("rows and the life of an item", () => {
  it(
    "removes a purged item's rows in pages, answering other requests meanwhile",
    async () => {
      // On a server of its own, only this purge can bring the job forward, so
      // a run started after `purgedAt` sees the purge whole.
      const server = await bootFreshServer("rows-purge-pages", QUIET_SCHEDULE);
      const own = await everythingClient(server);
      await quiet(server, ["table-row-cleanup"]);
      const type = `user.rows-life-purge-${ctx.runId}`;
      const made = await own.registerType({
        id: type,
        fields: { title: { type: "string" } },
        tables: LINES,
      } as never);
      expect(made.status, JSON.stringify(made.error)).toBe(201);
      const itemOn = async (title: string) => {
        const created = await own.createItem({
          type,
          properties: { title },
        } as never);
        expect(created.status, JSON.stringify(created.error)).toBe(201);
        return created.data.item;
      };
      const putOn = async (item: string, values: Record<string, unknown>[]) => {
        const res = await own.writeRows(item, "lines", {
          operations: values.map(
            (v) => ({ op: "put", values: v }) as RowOperation,
          ),
        });
        expect(res.status, JSON.stringify(res.error)).toBe(200);
      };
      const big = await itemOn("big");
      const other = await itemOn("other");
      await putOn(other.id, [{ amount: 1 }]);
      for (let batch = 0; batch < 30; batch++) {
        await putOn(
          big.id,
          Array.from({ length: 1000 }, (_, n) => ({
            amount: n,
            memo: `row ${batch}-${n}`,
          })),
        );
      }
      expect((await own.listTables(big.id)).data.data[0]?.row_count).toBe(
        30_000,
      );
      expect((await own.deleteItem(big.id)).status).toBe(200);
      const purgedAt = new Date().toISOString();
      expect((await own.purgeItem(big.id)).status).toBe(200);
      expect((await own.getItem(big.id)).status).toBe(404);

      const slowest = { ms: 0 };
      let running = true;
      const reads = (async () => {
        while (running) {
          const started = Date.now();
          const res = await own.listRows(other.id, "lines");
          expect(res.status).toBe(200);
          slowest.ms = Math.max(slowest.ms, Date.now() - started);
        }
      })();
      // The purge brings the job forward, so the scheduler may run it before this fixture asks.
      const operator = operatorOf(server);
      let result: { removed: number; pages: number } | undefined;
      const deadline = Date.now() + 60_000;
      let asked = false;
      try {
        while (!result && Date.now() < deadline) {
          const job = (await operator.listHousekeeping()).data.data.find(
            (row) => row.name === "table-row-cleanup",
          );
          if (
            job?.last_started_at &&
            job.last_started_at > purgedAt &&
            job.last_finished_at &&
            !job.running_since
          ) {
            expect(job.last_outcome).toBe("succeeded");
            result = job.last_result as { removed: number; pages: number };
          } else if (!asked && !job?.running_since) {
            asked = true;
            await operator.runHousekeeping("table-row-cleanup");
          } else {
            await new Promise((r) => setTimeout(r, 100));
          }
        }
      } finally {
        running = false;
        await reads;
      }
      expect(result).toBeDefined();
      expect(result!.removed).toBeGreaterThanOrEqual(30_000);
      expect(result!.pages).toBeGreaterThan(1);
      expect(slowest.ms).toBeLessThan(1_000);

      const again = await runJob(server, "table-row-cleanup");
      expect((again.result as { removed: number }).removed).toBe(0);
      expect((await own.listRows(other.id, "lines")).data.data).toHaveLength(1);
    },
    3 * FRESH_SERVER_TIMEOUT_MS,
  );

  it("refuses a type move and a retype whose target does not declare the tables an item holds", async () => {
    const from = await register(typeId("from"), {
      ...LINES,
      extra: { columns: { note: { type: "string" } } },
    });
    const to = await register(typeId("to"));
    const empty = await itemOf(from, "no rows");
    const holding = await itemOf(from, "holding");
    await put(holding.id, [{ note: "kept" }], "extra");

    const moved = await client.moveType(from, { to });
    expect(moved.status).toBe(409);
    expect(moved.error?.error).toMatchObject({
      code: "type_move_blocked",
      details: { tables: ["extra"] },
    });
    const retyped = await client.updateItem(holding.id, {
      type: to,
      retype: true,
      version: holding.version,
    });
    expect(retyped.status).toBe(409);
    expect(retyped.error?.error).toMatchObject({
      code: "type_move_blocked",
      details: { tables: ["extra"] },
    });
    expect((await client.getItem(holding.id)).data.item.type).toBe(from);

    const fine = await client.updateItem(empty.id, {
      type: to,
      retype: true,
      version: empty.version,
    });
    expect(fine.status, JSON.stringify(fine.error)).toBe(200);
    const wide = await register(typeId("wide"), {
      ...LINES,
      extra: { columns: { note: { type: "string" } } },
    });
    const job = await client.moveType(from, { to: wide });
    expect(job.status, JSON.stringify(job.error)).toBe(202);
    const id = (job.data as BulkActionJob).id;
    for (let tries = 0; tries < 100; tries++) {
      const state = await client.rawRequest<BulkActionJob>(
        `/items/bulk-actions/jobs/${id}`,
      );
      if (state.data.status === "completed") break;
      await new Promise((r) => setTimeout(r, 100));
    }
    expect((await client.getItem(holding.id)).data.item.type).toBe(wide);
    expect(
      (await client.listRows(holding.id, "extra")).data.data[0]?.values,
    ).toEqual({ note: "kept" });
  });

  it("refuses to remove a table or a column that holds rows unless forced, and keeps the rows when forced", async () => {
    const id = typeId("change");
    await register(id, {
      lines: {
        columns: {
          amount: { type: "number" },
          memo: { type: "string" },
          spare: { type: "string" },
        },
      },
      notes: { columns: { text: { type: "string" } } },
      unused: { columns: { text: { type: "string" } } },
    });
    const item = await itemOf(id);
    const row = (await put(item.id, [{ amount: 1, memo: "kept" }])).results[0]!
      .id;
    await put(item.id, [{ text: "a note" }], "notes");

    const narrowed = {
      id,
      fields: { title: { type: "string" } },
      tables: {
        lines: {
          columns: { amount: { type: "string" }, spare: { type: "string" } },
        },
      },
    };
    const refused = await client.replaceType(id, narrowed);
    expect(refused.status).toBe(409);
    expect(refused.error?.error).toMatchObject({
      code: "type_in_use",
      details: { tables: ["lines.amount", "lines.memo", "notes"] },
    });
    const free = await client.replaceType(id, {
      ...narrowed,
      tables: {
        lines: {
          columns: { amount: { type: "number" }, memo: { type: "string" } },
        },
        notes: { columns: { text: { type: "string" } } },
      },
    });
    expect(free.status, JSON.stringify(free.error)).toBe(200);

    const forced = await client.replaceType(id, narrowed, true);
    expect(forced.status, JSON.stringify(forced.error)).toBe(200);
    expect((await client.getRow(item.id, "lines", row)).data.values).toEqual({
      amount: 1,
      memo: "kept",
    });
    expect((await client.listRows(item.id, "notes")).status).toBe(404);
    const back = await client.replaceType(id, {
      ...narrowed,
      tables: {
        ...narrowed.tables,
        notes: { columns: { text: { type: "string" } } },
      },
    });
    expect(back.status, JSON.stringify(back.error)).toBe(200);
    expect(
      (await client.listRows(item.id, "notes")).data.data[0]?.values,
    ).toEqual({ text: "a note" });
  });

  it("refuses a marfa_save_type change that removes what rows hold", async () => {
    const id = typeId("tool-change");
    await register(id, {
      lines: {
        columns: { amount: { type: "number" }, memo: { type: "string" } },
      },
      notes: { columns: { text: { type: "string" } } },
    });
    const item = await itemOf(id);
    await put(item.id, [{ amount: 1 }]);
    await put(item.id, [{ text: "a note" }], "notes");
    const schema = await connectMcp(
      apiUrl,
      apiKey,
      "2026-07-28",
      "/mcp/schema",
    );
    try {
      const refused = toolError(
        await callTool(schema, "marfa_save_type", {
          action: "change",
          id,
          tables: {
            lines: { columns: { amount: { type: "string" } } },
            notes: null,
          },
        }),
      );
      expect(refused).toMatchObject({
        code: "type_in_use",
        details: { tables: ["lines.amount", "notes"] },
      });
      const kept = await client.getType(id);
      expect(Object.keys(kept.data.tables ?? {}).sort()).toEqual([
        "lines",
        "notes",
      ]);
      expect(kept.data.tables?.lines.columns.amount.type).toBe("number");
    } finally {
      await schema.close();
    }
  });

  it("withholds an item id a row holds after its column is removed or retyped, or its item is retyped", async () => {
    const hiddenType = typeId("hidden");
    expect(
      (
        await client.registerType({
          id: hiddenType,
          fields: { title: { type: "string" } },
        } as never)
      ).status,
    ).toBe(201);
    const hidden = (await itemOf(hiddenType, "hidden")).id;
    const withItem = {
      lines: {
        columns: { amount: { type: "number" }, about: { type: "item" } },
      },
    };
    const removed = await register(typeId("removed"), withItem);
    const retyped = await register(typeId("retyped"), withItem);
    const moving = await register(typeId("moving"), withItem);
    const plain = await register(typeId("plain"), {
      lines: {
        columns: { amount: { type: "number" }, about: { type: "string" } },
      },
    });
    const reader = await narrowReader({
      [removed]: "read",
      [retyped]: "read",
      [moving]: "read",
      [plain]: "read",
    });
    const holding = async (type: string) => {
      const item = await itemOf(type);
      const row = (await put(item.id, [{ amount: 1, about: hidden }]))
        .results[0]!.id;
      const before = await reader.getRow(item.id, "lines", row);
      expect(before.data.withheld).toEqual(["about"]);
      return { item, row };
    };
    const a = await holding(removed);
    const b = await holding(retyped);
    const c = await holding(moving);

    const replaced = (type: string, columns: Record<string, unknown>) =>
      client.replaceType(
        type,
        {
          id: type,
          fields: { title: { type: "string" } },
          tables: { lines: { columns } },
        },
        true,
      );
    expect(
      (await replaced(removed, { amount: { type: "number" } })).status,
    ).toBe(200);
    expect(
      (
        await replaced(retyped, {
          amount: { type: "number" },
          about: { type: "string" },
        })
      ).status,
    ).toBe(200);
    const moved = await client.updateItem(c.item.id, {
      type: plain,
      retype: true,
      version: c.item.version,
    });
    expect(moved.status, JSON.stringify(moved.error)).toBe(200);

    for (const { item, row } of [a, b, c]) {
      const one = (await reader.getRow(item.id, "lines", row)).data;
      expect(one.values).toEqual({ amount: 1 });
      expect(one.withheld).toEqual(["about"]);
      const listed = (await reader.listRows(item.id, "lines")).data.data;
      expect(listed[0]?.values).toEqual({ amount: 1 });
      expect(JSON.stringify(listed)).not.toContain(hidden);
      expect((await client.getRow(item.id, "lines", row)).data.values).toEqual({
        amount: 1,
        about: hidden,
      });
    }
  });

  it("refuses a write naming an item id the key may not read after its column is retyped, whatever value it sends", async () => {
    const hiddenType = typeId("hidden-write");
    expect(
      (
        await client.registerType({
          id: hiddenType,
          fields: { title: { type: "string" } },
        } as never)
      ).status,
    ).toBe(201);
    const hidden = (await itemOf(hiddenType, "hidden")).id;
    const type = await register(typeId("retyped-write"), {
      lines: {
        columns: { amount: { type: "number" }, about: { type: "item" } },
      },
    });
    const item = await itemOf(type);
    const row = (await put(item.id, [{ amount: 1, about: hidden }])).results[0]!
      .id;
    const retyped = await client.replaceType(
      type,
      {
        id: type,
        fields: { title: { type: "string" } },
        tables: {
          lines: {
            columns: { amount: { type: "number" }, about: { type: "string" } },
          },
        },
      },
      true,
    );
    expect(retyped.status, JSON.stringify(retyped.error)).toBe(200);
    const writer = await narrowReader({ [type]: "write" });
    for (const about of [hidden, "a guess"]) {
      for (const op of [
        { op: "patch", id: row, values: { about } },
        { op: "put", id: row, values: { amount: 1, about } },
      ] as RowOperation[]) {
        const res = await writer.writeRows(item.id, "lines", {
          operations: [op],
        });
        expect(res.status, JSON.stringify(op)).toBe(403);
        expect(res.error?.error).toMatchObject({
          code: "forbidden",
          details: { operation: 0, column: "about" },
        });
      }
    }
    expect((await client.getRow(item.id, "lines", row)).data.values).toEqual({
      amount: 1,
      about: hidden,
    });
    const owner = await client.writeRows(item.id, "lines", {
      operations: [{ op: "patch", id: row, values: { about: hidden } }],
    });
    expect(owner.data.results[0]?.outcome).toBe("unchanged");
  });

  it("shows the id of a purged item to a key that reads every type, and withholds it from any other", async () => {
    const type = await register(typeId("purged-ref"), {
      lines: {
        columns: { amount: { type: "number" }, about: { type: "item" } },
      },
    });
    const item = await itemOf(type);
    const note = await client.createItem({
      type: "core.note",
      properties: { title: "to purge" },
    } as never);
    expect(note.status, JSON.stringify(note.error)).toBe(201);
    const gone = note.data.item.id;
    const row = (await put(item.id, [{ amount: 1, about: gone }])).results[0]!
      .id;
    const reader = await narrowReader({ [type]: "read", "core.note": "read" });
    expect((await reader.getRow(item.id, "lines", row)).data.values).toEqual({
      amount: 1,
      about: gone,
    });
    expect((await client.deleteItem(gone)).status).toBe(200);
    expect((await client.purgeItem(gone)).status).toBe(200);

    const filter = `values.about eq "${gone}"`;
    const owned = await client.getRow(item.id, "lines", row);
    expect(owned.data.values).toEqual({ amount: 1, about: gone });
    expect(owned.data).not.toHaveProperty("withheld");
    expect(
      (await client.listRows(item.id, "lines", { filter })).data.data.map(
        (r) => r.id,
      ),
    ).toEqual([row]);
    const read = await reader.getRow(item.id, "lines", row);
    expect(read.data.values).toEqual({ amount: 1 });
    expect(read.data.withheld).toEqual(["about"]);
    expect(
      (await reader.listRows(item.id, "lines", { filter })).data.data,
    ).toEqual([]);
  });

  it("shows a purged item's id to a key that reads every type after its column is removed or retyped, and withholds it from any other", async () => {
    const withItem = {
      lines: {
        columns: { amount: { type: "number" }, about: { type: "item" } },
      },
    };
    const removed = await register(typeId("purged-removed"), withItem);
    const retyped = await register(typeId("purged-retyped"), withItem);
    const reader = await narrowReader({
      [removed]: "read",
      [retyped]: "read",
      "core.note": "read",
    });
    const holding = async (type: string) => {
      const item = await itemOf(type);
      const note = await client.createItem({
        type: "core.note",
        properties: { title: "to purge" },
      } as never);
      expect(note.status, JSON.stringify(note.error)).toBe(201);
      const gone = note.data.item.id;
      const row = (await put(item.id, [{ amount: 1, about: gone }])).results[0]!
        .id;
      expect((await client.deleteItem(gone)).status).toBe(200);
      expect((await client.purgeItem(gone)).status).toBe(200);
      return { item, row, gone };
    };
    const a = await holding(removed);
    const b = await holding(retyped);
    const replaced = (type: string, columns: Record<string, unknown>) =>
      client.replaceType(
        type,
        {
          id: type,
          fields: { title: { type: "string" } },
          tables: { lines: { columns } },
        },
        true,
      );
    expect(
      (await replaced(removed, { amount: { type: "number" } })).status,
    ).toBe(200);
    expect(
      (
        await replaced(retyped, {
          amount: { type: "number" },
          about: { type: "string" },
        })
      ).status,
    ).toBe(200);

    for (const { item, row, gone } of [a, b]) {
      const owned = (await client.getRow(item.id, "lines", row)).data;
      expect(owned.values).toEqual({ amount: 1, about: gone });
      expect(owned).not.toHaveProperty("withheld");
      const read = (await reader.getRow(item.id, "lines", row)).data;
      expect(read.values).toEqual({ amount: 1 });
      expect(read.withheld).toEqual(["about"]);
    }
  });

  describe("a column forced from string to item", () => {
    const columns = (about: string) => ({
      lines: {
        columns: { amount: { type: "number" }, about: { type: about } },
      },
    });

    async function toItem(type: string) {
      const res = await client.replaceType(
        type,
        {
          id: type,
          fields: { title: { type: "string" } },
          tables: columns("item"),
        },
        true,
      );
      expect(res.status, JSON.stringify(res.error)).toBe(200);
    }

    async function plain(label: string) {
      const type = await register(typeId(label), {});
      return { type, item: (await itemOf(type, label)).id };
    }

    /** Runs table-row-cleanup until `settled` holds, checking that each run since `since` succeeded. */
    async function cleanedUntil(
      since: string,
      settled: () => Promise<boolean>,
    ): Promise<void> {
      const management = getManagementClient();
      for (;;) {
        const job = (await management.listHousekeeping()).data.data.find(
          (row) => row.name === "table-row-cleanup",
        );
        if (
          job?.last_started_at &&
          job.last_started_at > since &&
          !job.running_since
        ) {
          expect(job.last_outcome).toBe("succeeded");
        }
        if (!job?.running_since && (await settled())) return;
        if (!job?.running_since) {
          await management.runHousekeeping("table-row-cleanup");
        }
        await new Promise((r) => setTimeout(r, 50));
      }
    }

    const cleanupJob = async () =>
      (await getManagementClient().listHousekeeping()).data.data.find(
        (found) => found.name === "table-row-cleanup",
      )!;

    /** Runs table-row-cleanup until it waits a whole interval for its next run, and answers its listing then. */
    async function cleanupWaiting() {
      for (;;) {
        const found = await cleanupJob();
        if (
          !found.running_since &&
          found.last_finished_at &&
          Date.parse(found.next_run_at) > Date.now() + 60_000
        ) {
          return found;
        }
        if (!found.running_since) {
          await getManagementClient().runHousekeeping("table-row-cleanup");
        }
        await new Promise((r) => setTimeout(r, 50));
      }
    }

    /** The listing fields a write that brings table-row-cleanup forward, or a run of it, changes. */
    const schedule = (job: Awaited<ReturnType<typeof cleanupJob>>) => [
      job.next_run_at,
      job.last_started_at,
    ];

    it("withholds an item id written while the column was a string from a key that may not read the item, before and after the server records it, and shows it to a key that reads every type", async () => {
      const hidden = (await plain("unrecorded-hidden")).item;
      const shared = await plain("unrecorded-shared");
      const type = await register(typeId("unrecorded"), columns("string"));
      const item = (await itemOf(type)).id;
      const [a, b, c] = (
        await put(item, [
          { amount: 1, about: hidden },
          { amount: 2, about: shared.item },
          { amount: 3, about: "plain text" },
        ])
      ).results.map((result) => result.id);
      const reader = await narrowReader({
        [type]: "read",
        [shared.type]: "read",
      });
      const writer = await narrowReader({
        [type]: "write",
        [shared.type]: "read",
      });

      // The witness: while the column is a string, every key reads every value.
      expect((await reader.getRow(item, "lines", a!)).data.values).toEqual({
        amount: 1,
        about: hidden,
      });

      const changedAt = new Date().toISOString();
      await toItem(type);

      const rowOf = async (who: MarfaClient, id: string) =>
        (await who.getRow(item, "lines", id)).data;
      const filtered = async (who: MarfaClient, about: string) =>
        (
          await who.listRows(item, "lines", {
            filter: `values.about eq "${about}"`,
          })
        ).data.data.map((row) => row.id);
      const groups = async (who: MarfaClient) => {
        const res = await who.rowGroups(item, "lines", {
          group: [{ by: "values.about" }],
        });
        expect(res.status, JSON.stringify(res.error)).toBe(200);
        return res.data;
      };
      const never = async () => {
        for (const [id, amount] of [
          [a!, 1],
          [c!, 3],
        ] as const) {
          const read = await rowOf(reader, id);
          expect(read.values).toEqual({ amount });
          expect(read.withheld).toEqual(["about"]);
        }
        expect(
          JSON.stringify((await reader.listRows(item, "lines")).data),
        ).not.toContain(hidden);
        expect(await filtered(reader, hidden)).toEqual([]);
        expect(await filtered(reader, "plain text")).toEqual([]);
        const matched = await reader.rowTotals(
          item,
          "lines",
          `values.about eq "${hidden}"`,
        );
        expect(matched.status, JSON.stringify(matched.error)).toBe(200);
        expect(matched.data.row_count).toBe(0);
        expect(JSON.stringify(await groups(reader))).not.toContain(hidden);
        const refused = await writer.writeRows(item, "lines", {
          operations: [{ op: "patch", id: a!, values: { about: shared.item } }],
        });
        expect(refused.status, JSON.stringify(refused.error)).toBe(403);
        expect(refused.error?.error).toMatchObject({
          code: "forbidden",
          details: { operation: 0, column: "about" },
        });
        const owned = await rowOf(client, a!);
        expect(owned.values).toEqual({ amount: 1, about: hidden });
        expect(owned).not.toHaveProperty("withheld");
        expect(await filtered(client, hidden)).toEqual([a]);
        expect(await filtered(client, "plain text")).toEqual([c]);
      };
      // Whether table-row-cleanup has recorded the values yet or not, the key never sees them.
      await never();
      await cleanedUntil(changedAt, async () => {
        await never();
        return (await rowOf(reader, b!)).values?.about === shared.item;
      });
      await never();
      expect((await rowOf(reader, b!)).values).toEqual({
        amount: 2,
        about: shared.item,
      });
      const exported = async (who: MarfaClient) => {
        const res = await who.exportArchive({});
        expect(res.status).toBe(200);
        return archiveLines<{ item_id: string; id: string; refs?: string[] }>(
          res.data,
          "rows",
        ).filter((line) => line.item_id === item);
      };
      const carried = await exported(reader);
      expect(carried.map((line) => line.id).sort()).toEqual([a, b, c].sort());
      expect(JSON.stringify(carried)).not.toContain(hidden);
      expect(JSON.stringify(carried)).not.toContain("plain text");
      expect(JSON.stringify(await exported(client))).toContain("plain text");
      const counted = (seen: { key: unknown; row_count: number }[]) =>
        Object.fromEntries(seen.map((g) => [String(g.key), g.row_count]));
      expect(counted((await groups(reader)).groups)).toEqual({
        [shared.item]: 1,
        null: 2,
      });
      expect(counted((await groups(client)).groups)).toEqual({
        [hidden]: 1,
        [shared.item]: 1,
        null: 1,
      });
    });

    it("records the id an undo puts back into a column forced to item, so a key that reads the item sees it", async () => {
      const first = await plain("undone-first");
      const second = await plain("undone-second");
      const type = await register(typeId("undone"), columns("string"));
      const item = (await itemOf(type)).id;
      const [row] = (
        await put(item, [{ amount: 1, about: first.item }])
      ).results.map((result) => result.id);
      const patched = await client.writeRows(item, "lines", {
        operations: [{ op: "patch", id: row!, values: { about: second.item } }],
      });
      expect(patched.status, JSON.stringify(patched.error)).toBe(200);
      const reader = await narrowReader({
        [type]: "read",
        [first.type]: "read",
        [second.type]: "read",
      });
      const aboutFor = async (who: MarfaClient) =>
        (await who.getRow(item, "lines", row!)).data.values?.about;

      const changedAt = new Date().toISOString();
      await toItem(type);
      await cleanedUntil(changedAt, async () => {
        return (await aboutFor(reader)) === second.item;
      });

      const waiting = await cleanupWaiting();
      const undone = await client.undoBatch(item, "lines", patched.data.batch!);
      expect(undone.status, JSON.stringify(undone.error)).toBe(200);
      expect(await aboutFor(client)).toBe(first.item);
      // The undo recorded the reference as it put the text back, and left table-row-cleanup nothing to do.
      expect(await aboutFor(reader)).toBe(first.item);
      expect(schedule(await cleanupJob())).toEqual(schedule(waiting));
      const groups = await reader.rowGroups(item, "lines", {
        group: [{ by: "values.about" }],
      });
      expect(groups.status, JSON.stringify(groups.error)).toBe(200);
      expect(groups.data.groups.map((g) => [g.key, g.row_count])).toEqual([
        [first.item, 1],
      ]);
    });

    it("queues no recording for a write that leaves text with no recorded reference alone", async () => {
      const type = await register(
        typeId("unrecorded-quiet"),
        columns("string"),
      );
      const item = (await itemOf(type)).id;
      const [row] = (
        await put(item, [
          { amount: 1, about: "plain text" },
          { amount: 2, about: "more plain text" },
        ])
      ).results.map((result) => result.id);

      // The witness: the change that leaves the text brings the job forward, and the listing shows it.
      const before = await cleanupWaiting();
      await toItem(type);
      expect(schedule(await cleanupJob())).not.toEqual(schedule(before));

      // Once the job has walked the column and found nothing to record, it waits for its interval.
      const waiting = await cleanupWaiting();
      const patched = await client.writeRows(item, "lines", {
        operations: [{ op: "patch", id: row!, values: { amount: 10 } }],
      });
      expect(patched.status, JSON.stringify(patched.error)).toBe(200);
      expect(schedule(await cleanupJob())).toEqual(schedule(waiting));
    });

    it(
      "records the ids of a large table a page at a time in table-row-cleanup, withholding them from a key that may not read the item meanwhile",
      async () => {
        // On a server of its own, holding table-row-cleanup delays no other test,
        // and what a key reads while the job is held is what the type change recorded.
        const HELD = "hold:housekeeping:table-row-cleanup";
        const server = await bootFreshServer("rows-recording-bound");
        try {
          const own = await everythingClient(server);
          const operator = operatorOf(server);
          await server.setFault(HELD);
          const madeOn = async (
            label: string,
            tables: Record<string, unknown>,
          ) => {
            const type = `user.rows-life-${label}-${ctx.runId}`;
            const made = await own.registerType({
              id: type,
              fields: { title: { type: "string" } },
              tables,
            } as never);
            expect(made.status, JSON.stringify(made.error)).toBe(201);
            const created = await own.createItem({
              type,
              properties: { title: label },
            } as never);
            expect(created.status, JSON.stringify(created.error)).toBe(201);
            return { type, item: created.data.item.id as string };
          };
          const keyOn = async (types: Record<string, string>) => {
            counter += 1;
            const made = await own.createKey({
              label: `table-rows-life-${counter}`,
              source: `${ctx.source}-life-${counter}`,
              type_permissions: types,
            });
            expect(made.ok, JSON.stringify(made.error)).toBe(true);
            return new MarfaClient({
              baseUrl: server.apiUrl,
              apiKey: made.data.key,
            });
          };
          const hidden = await madeOn("big-hidden", {});
          const { type, item } = await madeOn("big", columns("string"));
          const rows = 2_500;
          const ids: string[] = [];
          for (let from = 0; from < rows; from += 1_000) {
            const written = await own.writeRows(item, "lines", {
              operations: Array.from(
                { length: Math.min(1_000, rows - from) },
                (_, n) =>
                  ({
                    op: "put",
                    values: { amount: from + n, about: hidden.item },
                  }) as RowOperation,
              ),
            });
            expect(written.status, JSON.stringify(written.error)).toBe(200);
            ids.push(...written.data.results.map((result) => result.id));
          }
          // The reader may not read the hidden item; the seer may, so it sees exactly the recorded rows.
          const reader = await keyOn({ [type]: "read" });
          const seer = await keyOn({ [type]: "read", [hidden.type]: "read" });
          expect(
            (await seer.getRow(item, "lines", ids[0]!)).data.values?.about,
          ).toBe(hidden.item);

          const changed = await own.replaceType(
            type,
            {
              id: type,
              fields: { title: { type: "string" } },
              tables: columns("item"),
            },
            true,
          );
          expect(changed.status, JSON.stringify(changed.error)).toBe(200);

          const never = async () => {
            for (const id of [ids[0]!, ids[rows - 1]!]) {
              const read = (await reader.getRow(item, "lines", id)).data;
              expect(read.values).not.toHaveProperty("about");
              expect(read.withheld).toEqual(["about"]);
            }
            const listed = await reader.listRows(item, "lines", {
              filter: `values.about eq "${hidden.item}"`,
            });
            expect(listed.data.data).toEqual([]);
          };
          const seen = async () => {
            const res = await seer.rowGroups(item, "lines", {
              group: [{ by: "values.about" }],
            });
            expect(res.status, JSON.stringify(res.error)).toBe(200);
            return (
              res.data.groups.find((g) => g.key === hidden.item)?.row_count ?? 0
            );
          };
          // The change brought the job forward, and it waits at the hold.
          await server.waitForHold(HELD);
          await never();
          expect(await seen()).toBeLessThanOrEqual(1_000);

          await server.clearFault(HELD);
          for (;;) {
            const job = (await operator.listHousekeeping()).data.data.find(
              (row) => row.name === "table-row-cleanup",
            )!;
            await never();
            if (!job.running_since && (await seen()) === rows) {
              expect(job.last_outcome).toBe("succeeded");
              break;
            }
            if (!job.running_since) {
              await operator.runHousekeeping("table-row-cleanup");
            }
            await new Promise((r) => setTimeout(r, 50));
          }
          const owned = await own.rowGroups(item, "lines", {
            group: [{ by: "values.about" }],
          });
          expect(owned.data.groups.map((g) => [g.key, g.row_count])).toEqual([
            [hidden.item, rows],
          ]);
        } finally {
          await server.stop();
        }
      },
      3 * FRESH_SERVER_TIMEOUT_MS,
    );
  });

  it("refuses to delete a type a column constrains to unless forced", async () => {
    const target = typeId("target");
    expect(
      (
        await client.registerType({
          id: target,
          fields: { title: { type: "string" } },
        } as never)
      ).status,
    ).toBe(201);
    const holder = await register(typeId("holder"), {
      links: { columns: { to: { type: "item", type_constraints: [target] } } },
    });
    const refused = await client.deleteType(target);
    expect(refused.status).toBe(409);
    expect(refused.error?.error).toMatchObject({
      code: "type_in_use",
      details: { columns: [`${holder}.links.to`] },
    });
    const forced = await client.deleteType(target, true);
    expect(forced.status, JSON.stringify(forced.error)).toBe(200);
    expect((await client.getType(target)).status).toBe(404);
  });

  it("takes a replacement that tightens a column without force, keeps the values rows hold, and judges a later patch by the columns it names and a later put by the whole row", async () => {
    const id = typeId("tighten");
    await register(id, {
      lines: {
        columns: {
          amount: { type: "number" },
          memo: { type: "string" },
          size: { type: "enum", enum_values: ["s", "m", "l"] },
          mail: { type: "string" },
          floor: { type: "integer" },
          price: { type: "string" },
        },
      },
    });
    const item = await itemOf(id);
    const [full, bare] = (
      await put(item.id, [
        {
          amount: 150,
          memo: "long memo",
          size: "l",
          mail: "xyz",
          floor: 1,
          price: "lots",
        },
        { amount: 2 },
      ])
    ).results.map((result) => result.id);
    const held = {
      amount: 150,
      memo: "long memo",
      size: "l",
      mail: "xyz",
      floor: 1,
      price: "lots",
    };

    const tightened = {
      id,
      fields: { title: { type: "string" } },
      tables: {
        lines: {
          columns: {
            amount: { type: "number", maximum: 100 },
            memo: { type: "string", max_length: 3, required: true },
            size: { type: "enum", enum_values: ["s", "m"] },
            mail: { type: "string", max_length: 2 },
            floor: { type: "integer", minimum: 5 },
            price: { type: "string", format: "currency" },
          },
        },
      },
    };
    const replaced = await client.replaceType(id, tightened);
    expect(replaced.status, JSON.stringify(replaced.error)).toBe(200);
    expect((await client.getRow(item.id, "lines", full!)).data.values).toEqual(
      held,
    );

    // A patch is judged on the columns it names: one that sends a column
    // within its rule lands beside held values that break theirs.
    const patched = await client.writeRows(item.id, "lines", {
      operations: [{ op: "patch", id: full!, values: { memo: "ok" } }],
    });
    expect(patched.status, JSON.stringify(patched.error)).toBe(200);
    expect((await client.getRow(item.id, "lines", full!)).data.values).toEqual({
      ...held,
      memo: "ok",
    });
    const unrequired = await client.writeRows(item.id, "lines", {
      operations: [{ op: "patch", id: bare!, values: { amount: 3 } }],
    });
    expect(unrequired.status, JSON.stringify(unrequired.error)).toBe(200);

    // The witness: a patch that sends a value breaking its own column is
    // refused, so the two patches above were judged and passed.
    const refused = await client.writeRows(item.id, "lines", {
      operations: [{ op: "patch", id: full!, values: { memo: "too long" } }],
    });
    expect(refused.status).toBe(400);
    expect(refused.error?.error.code).toBe("validation_error");
    expect(refused.error?.error.details).toMatchObject({
      errors: [{ path: "operations.0.values.memo" }],
    });

    // A format added to a column is a tightening like the others: the held
    // value stays, and a patch that names the column is judged by it.
    const priced = await client.writeRows(item.id, "lines", {
      operations: [{ op: "patch", id: full!, values: { price: "plenty" } }],
    });
    expect(priced.status).toBe(400);
    expect(priced.error?.error.details).toMatchObject({
      errors: [{ path: "operations.0.values.price" }],
    });
    const coded = await client.writeRows(item.id, "lines", {
      operations: [{ op: "patch", id: full!, values: { price: "GBP" } }],
    });
    expect(coded.status, JSON.stringify(coded.error)).toBe(200);
    expect((await client.getRow(item.id, "lines", full!)).data.values).toEqual({
      ...held,
      memo: "ok",
      price: "GBP",
    });

    // A put is the whole row: the values it sends again are judged too.
    const again = await client.writeRows(item.id, "lines", {
      operations: [
        { op: "put", id: full!, values: { memo: "ok", amount: 150 } },
      ],
    });
    expect(again.status).toBe(400);
    expect(again.error?.error.code).toBe("validation_error");
    expect(again.error?.error.details).toMatchObject({
      errors: [{ path: "operations.0.values.amount" }],
    });
    const missing = await client.writeRows(item.id, "lines", {
      operations: [{ op: "put", id: bare!, values: { amount: 4 } }],
    });
    expect(missing.status).toBe(400);
    expect(missing.error?.error.details).toMatchObject({
      errors: [{ path: "operations.0.values.memo" }],
    });
    const whole = await client.writeRows(item.id, "lines", {
      operations: [
        {
          op: "put",
          id: full!,
          values: { memo: "ok", amount: 50, size: "m", mail: "ab", floor: 1 },
        },
      ],
    });
    expect(whole.status).toBe(400);
    expect(whole.error?.error.details).toMatchObject({
      errors: [{ path: "operations.0.values.floor" }],
    });
    const fine = await client.writeRows(item.id, "lines", {
      operations: [
        {
          op: "put",
          id: full!,
          values: {
            memo: "ok",
            amount: 50,
            size: "m",
            mail: "ab",
            floor: 5,
          },
        },
      ],
    });
    expect(fine.status, JSON.stringify(fine.error)).toBe(200);
  });

  it("answers the batch's time as last_activity_at, and the item's own where the batch changes no row", async () => {
    const type = await register(typeId("batch-time"));
    const later = "2099-01-01T00:00:00.000Z";
    const id = uuidv7();
    const restored = await getOwnerClient().restoreArchive(
      itemsArchive([
        {
          id,
          type,
          source: ctx.source,
          properties: { title: "Held ahead" },
          updated_at: later,
          last_activity_at: later,
        },
      ]),
    );
    expect(restored.status, JSON.stringify(restored.error)).toBe(200);
    trackItem(ctx, id);
    expect((await client.getItem(id)).data.item.last_activity_at).toBe(later);

    const written = await put(id, [{ amount: 1 }]);
    const row = (await client.getRow(id, "lines", written.results[0]!.id)).data;
    expect(written.last_activity_at).toBe(row.updated_at);
    expect(written.last_activity_at < later).toBe(true);
    expect((await client.getItem(id)).data.item.last_activity_at).toBe(later);

    const unchanged = await client.writeRows(id, "lines", {
      operations: [
        { op: "put", id: written.results[0]!.id, values: { amount: 1 } },
      ],
    });
    expect(unchanged.status, JSON.stringify(unchanged.error)).toBe(200);
    expect(unchanged.data.batch).toBeNull();
    expect(unchanged.data.last_activity_at).toBe(later);
  });

  it("keeps the rows of an item whose type a forced delete removed, answering no table until the type is registered again", async () => {
    const id = typeId("orphan");
    await register(id);
    const item = await itemOf(id);
    const row = (await put(item.id, [{ amount: 1, memo: "kept" }])).results[0]!
      .id;
    // The witness: before the delete every door answers.
    expect((await client.listTables(item.id)).data.data).toHaveLength(1);
    expect((await client.listRows(item.id, "lines")).status).toBe(200);

    const forced = await client.deleteType(id, true);
    expect(forced.status, JSON.stringify(forced.error)).toBe(200);
    const listed = await client.listTables(item.id);
    expect(listed.status, JSON.stringify(listed.error)).toBe(200);
    expect(listed.data.data).toEqual([]);
    const doors = [
      await client.listRows(item.id, "lines"),
      await client.getRow(item.id, "lines", row),
      await client.writeRows(item.id, "lines", {
        operations: [{ op: "put", values: { amount: 2 } }],
      }),
      await client.rawRequest(`/items/${item.id}/tables/lines/totals`),
      await client.listBatches(item.id, "lines"),
    ];
    for (const door of doors) {
      expect(door.status, JSON.stringify(door.error)).toBe(404);
      expect(door.error?.error.code).toBe("table_not_found");
    }

    const archive = (
      await client.exportArchive({ source: ctx.source, state: "any" })
    ).data;
    expect(
      archiveLines<{ item_id: string; id: string; values: unknown }>(
        archive,
        "rows",
      ).filter((line) => line.item_id === item.id),
    ).toEqual([
      expect.objectContaining({
        item_id: item.id,
        id: row,
        values: { amount: 1, memo: "kept" },
      }),
    ]);

    const again = await client.registerType({
      id,
      fields: { title: { type: "string" } },
      tables: LINES,
    } as never);
    expect(again.status, JSON.stringify(again.error)).toBe(201);
    expect(
      (await client.listRows(item.id, "lines")).data.data.map(
        (held) => held.values,
      ),
    ).toEqual([{ amount: 1, memo: "kept" }]);
  });
});
