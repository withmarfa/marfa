import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { MarfaClient } from "../../../client/api.js";
import type { TestContext } from "../../../client/types.js";
import {
  createTestContext,
  trackItem,
  trackEdge,
  cleanup,
} from "../../../utils/setup.js";
import { createHighlight, createNote } from "../../../generators/items.js";

let client: MarfaClient;
let ctx: TestContext;

beforeAll(async () => {
  ({ ctx, client } = await createTestContext(
    "correctness",
    "edges-excerpt-of",
  ));
});

afterAll(async () => {
  await cleanup(ctx);
});

async function makeNote(label: string): Promise<string> {
  const r = await client.createItem(
    createNote({
      source: ctx.source,
      properties: { body: `excerpt-${label}` },
    }),
  );
  expect(r.ok).toBe(true);
  trackItem(ctx, r.data.item.id);
  return r.data.item.id;
}

async function makeHighlight(label: string): Promise<string> {
  const r = await client.createItem(
    createHighlight({
      source: ctx.source,
      properties: { text: `excerpt-${label}` },
    }),
  );
  expect(r.ok).toBe(true);
  trackItem(ctx, r.data.item.id);
  return r.data.item.id;
}

async function link(from_id: string, to_id: string) {
  const r = await client.createEdge({
    from_id,
    to_id,
    edge_type: "excerpt-of",
  });
  if (r.ok) trackEdge(ctx, r.data.edge.id);
  return r;
}

async function statesOf(ids: string[]): Promise<(string | number)[]> {
  const read = await Promise.all(ids.map((id) => client.getItem(id, "any")));
  return read.map((r) => (r.ok ? r.data.item.state : r.status));
}

describe("excerpt-of", () => {
  it("is many-to-one: an item has many excerpts and an excerpt is taken from one item", async () => {
    const book = await makeNote("book");
    const otherBook = await makeNote("other-book");
    const first = await makeHighlight("first");
    const second = await makeHighlight("second");

    expect((await link(first, book)).ok).toBe(true);
    expect((await link(second, book)).ok).toBe(true);

    const again = await link(first, otherBook);
    expect(again.ok).toBe(false);
    expect(again.status).toBe(400);
    expect(again.error?.error.code).toBe("edge_constraint_violation");
    expect(again.error?.error.details?.constraint).toBe("cardinality");
  });

  it("goes to the bin with its source at every depth, comes back with it and is purged with it", async () => {
    const book = await makeNote("whole-book");
    const highlight = await makeHighlight("whole");
    const nested = await makeHighlight("nested");
    expect((await link(highlight, book)).ok).toBe(true);
    expect((await link(nested, highlight)).ok).toBe(true);
    const all = [book, highlight, nested];

    expect((await client.deleteItem(book)).ok).toBe(true);
    expect(await statesOf(all)).toEqual(["trashed", "trashed", "trashed"]);

    expect((await client.restoreItem(book)).ok).toBe(true);
    expect(await statesOf(all)).toEqual(["active", "active", "active"]);

    expect((await client.deleteItem(book)).ok).toBe(true);
    const purged = await client.purgeItem(book);
    expect(purged.status, JSON.stringify(purged.error)).toBe(200);
    expect(await statesOf(all)).toEqual([404, 404, 404]);
  });

  it("stays in the bin when it went there before its source, through the source's restore and purge", async () => {
    const book = await makeNote("own-book");
    const own = await makeHighlight("own");
    const taken = await makeHighlight("taken");
    expect((await link(own, book)).ok).toBe(true);
    expect((await link(taken, book)).ok).toBe(true);
    const all = [book, own, taken];

    expect((await client.deleteItem(own)).ok).toBe(true);
    expect((await client.deleteItem(book)).ok).toBe(true);
    expect((await client.restoreItem(book)).ok).toBe(true);
    expect(await statesOf(all)).toEqual(["active", "trashed", "active"]);

    expect((await client.deleteItem(book)).ok).toBe(true);
    expect((await client.purgeItem(book)).status).toBe(200);
    expect(await statesOf(all)).toEqual([404, "trashed", 404]);
  });

  it("goes to the bin when it is linked to a source already there", async () => {
    const book = await makeNote("late-book");
    const highlight = await makeHighlight("late");
    expect((await client.deleteItem(book)).ok).toBe(true);

    expect((await link(highlight, book)).status).toBe(201);
    expect(await statesOf([highlight])).toEqual(["trashed"]);
    expect((await client.restoreItem(book)).ok).toBe(true);
    expect(await statesOf([highlight])).toEqual(["active"]);
  });
});
