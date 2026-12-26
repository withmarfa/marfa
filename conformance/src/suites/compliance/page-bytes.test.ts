import { afterAll, beforeAll, describe, expect, it } from "vitest";
import type { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import {
  cleanup,
  createTestContext,
  trackEdge,
  trackItem,
  trackView,
} from "../../utils/setup.js";

/** A page of records ends once they come to this. */
const PAGE_BYTES = 4 * 1024 * 1024;
const LARGE = 950_000;
const COUNT = 7;
/** Five of `LARGE` come to more than a page's bytes, and four to less. */
const FITS = Math.ceil(PAGE_BYTES / LARGE);

let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;
let apiKey: string;
let word: string;
const notes: string[] = [];

interface Page {
  data: Record<string, unknown>[];
  next_cursor: string | null;
}

async function send(
  method: string,
  path: string,
  body?: unknown,
): Promise<Response> {
  return fetch(`${apiUrl}${path}`, {
    method,
    headers: {
      authorization: `Bearer ${apiKey}`,
      ...(body === undefined ? {} : { "content-type": "application/json" }),
    },
    ...(body === undefined ? {} : { body: JSON.stringify(body) }),
  });
}

async function walked(path: string, most = 100): Promise<Page[]> {
  const pages: Page[] = [];
  let cursor: string | null = null;
  do {
    const query: string = cursor === null ? "" : `&cursor=${cursor}`;
    const answered = await send("GET", `${path}${query}`);
    const text = await answered.text();
    expect(answered.status, text.slice(0, 500)).toBe(200);
    pages.push(JSON.parse(text) as Page);
    cursor = pages.at(-1)!.next_cursor;
  } while (cursor !== null && pages.length < most);
  return pages;
}

const text = (at: number) => `${word} ${String(at)} ${"a".repeat(LARGE)}`;

beforeAll(async () => {
  ({ ctx, client, apiUrl, apiKey } = await createTestContext(
    "compliance",
    "page-bytes",
  ));
  word = `large${ctx.runId.slice(1)}`;
  for (let at = 0; at < COUNT; at++) {
    const made = await client.createItem({
      type: "core.note",
      source: ctx.source,
      // Out of the order they are made in, so an order by title is its own.
      properties: { title: `n${String((at * 3) % COUNT)}`, body: text(at) },
    });
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    trackItem(ctx, made.data.item.id);
    notes.push(made.data.item.id);
  }
}, 60_000);

afterAll(async () => {
  await cleanup(ctx);
}, 60_000);

/** The records of the first page, then every record once in the order that pages of one give. */
async function endsBySize(
  path: string,
  idOf: (record: Record<string, unknown>) => unknown,
): Promise<void> {
  const pages = await walked(`${path}&limit=100`);
  expect(pages.map((page) => page.data.length)).toEqual([FITS, COUNT - FITS]);
  const single = await walked(`${path}&limit=1`);
  expect(single).toHaveLength(COUNT);
  const ids = pages.flatMap((page) => page.data.map(idOf));
  expect(new Set(ids).size).toBe(COUNT);
  expect(ids).toEqual(single.flatMap((page) => page.data.map(idOf)));
}

describe("a page of large records", () => {
  it("of the item listing ends before its limit and the next one continues after its last item, in every order", async () => {
    const mine = `/items?source=${ctx.source}`;
    const id = (item: Record<string, unknown>) => item.id;
    await endsBySize(mine, id);
    await endsBySize(`${mine}&sort=properties.title&direction=asc`, id);
    await endsBySize(
      `/items?type=core.note&source=${ctx.source}&sort=properties.title&direction=desc`,
      id,
    );
    await endsBySize(
      `${mine}&include=metadata`,
      (row) => (row.item as { id: string }).id,
    );
  }, 60_000);

  it("of a search ends before its limit and the next one continues the ranking and a sort", async () => {
    const id = (hit: Record<string, unknown>) =>
      (hit.item as { id: string }).id;
    await endsBySize(`/search?q=${word}`, id);
    await endsBySize(`/search?q=${word}&sort=properties.title`, id);
  }, 60_000);

  it("of a view ends before its limit and the next one continues in the view's order", async () => {
    const view = await client.createView({
      title: "Large",
      query: { filter: `source eq "${ctx.source}"` },
      sort: [{ by: "title", direction: "desc" }],
    } as never);
    expect(view.status, JSON.stringify(view.error)).toBe(201);
    const { id } = (view.data as { item: { id: string } }).item;
    trackView(ctx, id);
    await endsBySize(`/views/${id}/items?`, (item) => item.id);
  }, 60_000);

  it("of an item's history ends before its limit, and so does the history an item read carries", async () => {
    const made = await client.createItem({
      type: "core.note",
      source: ctx.source,
      properties: { title: "history", body: text(0) },
      state: "archived",
    } as never);
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    const { id } = made.data.item;
    trackItem(ctx, id);
    // A snapshot is of a version that an edit replaced.
    for (let version = 1; version <= COUNT; version++) {
      const changed = await send("PATCH", `/items/${id}`, {
        version,
        properties: { body: text(version) },
      });
      expect(changed.status, await changed.text()).toBe(200);
    }
    await endsBySize(`/items/${id}/versions?`, (snapshot) => snapshot.version);

    const read = await send("GET", `/items/${id}?include=versions`);
    const carried = ((await read.json()) as { versions: Page }).versions;
    expect(carried.data).toHaveLength(FITS);
    const rest = await send(
      "GET",
      `/items/${id}/versions?cursor=${carried.next_cursor!}`,
    );
    const continued = (await rest.json()) as Page;
    expect(continued.data.map((snapshot) => snapshot.version)).toEqual(
      Array.from({ length: COUNT - FITS }, (_, at) => FITS + at + 1),
    );
    expect(continued.next_cursor).toBeNull();
  }, 60_000);

  it("of edges ends before its limit on every edge listing, and so does a block an item read carries", async () => {
    const [from] = notes;
    for (const to of [...notes.slice(1), notes[0]!]) {
      const target =
        to === from
          ? (
              await client.createItem({
                type: "core.note",
                source: ctx.source,
                properties: { title: "last", body: "small" },
                state: "archived",
              } as never)
            ).data.item.id
          : to;
      if (to === from) trackItem(ctx, target);
      const made = await client.createEdge({
        edge_type: "references",
        from_id: from!,
        to_id: target,
        properties: { why: "e".repeat(LARGE) },
      });
      expect(made.status, JSON.stringify(made.error)).toBe(201);
      trackEdge(ctx, made.data.edge.id);
    }
    const id = (edge: Record<string, unknown>) => edge.id;
    await endsBySize(`/items/${from!}/edges?edge_type=references`, id);

    const read = await send("GET", `/items/${from!}`);
    const { references } = (
      (await read.json()) as { item: { edges: Record<string, Page> } }
    ).item.edges;
    expect(references!.data).toHaveLength(FITS);
    const rest = await walked(
      `/items/${from!}/edges?edge_type=references&cursor=${references!.next_cursor!}`,
    );
    expect(rest).toHaveLength(1);
    const delivered = [...references!.data, ...rest[0]!.data].map(id);
    expect(new Set(delivered).size).toBe(COUNT);
  }, 60_000);

  it("of table rows ends before its limit, by id and by a column", async () => {
    const type = `user.page-bytes-${ctx.runId}`;
    const registered = await client.registerType({
      id: type,
      fields: { title: { type: "string" } },
      tables: {
        log: { columns: { at: { type: "integer" }, text: { type: "string" } } },
      },
    } as never);
    expect(registered.status, JSON.stringify(registered.error)).toBe(201);
    const host = await client.createItem({
      type,
      properties: { title: "Log" },
    } as never);
    expect(host.status, JSON.stringify(host.error)).toBe(201);
    trackItem(ctx, host.data.item.id);
    const row = 60_000;
    const count = Math.ceil(PAGE_BYTES / row) + 5;
    for (let from = 0; from < count; from += 15) {
      const operations = Array.from(
        { length: Math.min(15, count - from) },
        (_, at) => ({
          op: "put" as const,
          values: { at: (from + at) % 9, text: "r".repeat(row) },
        }),
      );
      const written = await client.writeRows(host.data.item.id, "log", {
        operations,
      });
      expect(written.status, JSON.stringify(written.error)).toBe(200);
    }
    for (const order of [
      "",
      "&sort=values.at",
      "&sort=values.at&direction=desc",
    ]) {
      const pages = await walked(
        `/items/${host.data.item.id}/tables/log/rows?limit=1000${order}`,
      );
      expect(pages, order).toHaveLength(2);
      expect(pages[0]!.data.length, order).toBeLessThan(count);
      const ids = pages.flatMap((page) => page.data.map((held) => held.id));
      expect(new Set(ids).size, order).toBe(count);
      const small = await walked(
        `/items/${host.data.item.id}/tables/log/rows?limit=20${order}`,
      );
      expect(ids, order).toEqual(
        small.flatMap((page) => page.data.map((held) => held.id)),
      );
    }
  }, 60_000);

  it("holds a record larger than a page's bytes alone, and never holds none", async () => {
    const [large] = notes;
    for (let at = 0; at < 12; at++) {
      const set = await send(
        "PUT",
        `/items/${large!}/extensions/page-bytes-${String(at)}`,
        { text: "あ".repeat(100_000) },
      );
      expect(set.status, await set.text()).toBeLessThan(300);
    }
    const pages = await walked(
      `/items?source=${ctx.source}&sort=created_at&direction=asc&include=metadata&limit=100`,
    );
    const first = pages[0]!;
    expect(JSON.stringify(first).length).toBeGreaterThan(LARGE);
    expect(first.data).toHaveLength(1);
    expect((first.data[0]!.item as { id: string }).id).toBe(large);
    expect(first.next_cursor).not.toBeNull();
  }, 60_000);
});
