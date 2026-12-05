import { randomUUID } from "node:crypto";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { MarfaItem, TestContext } from "../../client/types.js";
import { createBookmark, createNote } from "../../generators/items.js";
import { expectMatchesSchema } from "../../utils/openapi.js";
import {
  cleanup,
  createTestContext,
  trackEdge,
  trackEdgeType,
  trackItem,
  trackKey,
} from "../../utils/setup.js";
import { collectUntil, withStreamAtCursor } from "../../utils/stream.js";

let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;
let apiKey: string;
let blocks: string;

beforeAll(async () => {
  ({ ctx, client, apiUrl, apiKey } = await createTestContext(
    "compliance",
    "trash-named",
  ));
  blocks = `mock.named-block.${ctx.runId}`;
  const registered = await client.registerEdgeType({
    id: blocks,
    label: "Named block",
    cardinality: "many-to-many",
    cascade_on_delete: "block",
  });
  expect(registered.ok, JSON.stringify(registered.error)).toBe(true);
  trackEdgeType(ctx, blocks);
});

afterAll(async () => {
  await cleanup(ctx);
});

async function note(): Promise<string> {
  const made = await client.createItem(createNote({ source: ctx.source }));
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  trackItem(ctx, made.data.item.id);
  return made.data.item.id;
}

async function link(
  from: string,
  to: string,
  edgeType = "parent-of",
): Promise<string> {
  const made = await client.createEdge({
    from_id: from,
    to_id: to,
    edge_type: edgeType,
  });
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  trackEdge(ctx, made.data.edge.id);
  return made.data.edge.id;
}

async function read(id: string): Promise<MarfaItem> {
  const got = await client.getItem(id, "any");
  expect(got.status, JSON.stringify(got.error)).toBe(200);
  return got.data.item;
}

async function states(ids: string[]): Promise<string[]> {
  return Promise.all(ids.map(async (id) => (await read(id)).state));
}

const named = (...ids: string[]) => ids.map((id) => ({ id }));

describe("POST /items/trash-named", () => {
  it("bins exactly the named items, leaving cascade children and parts as they were", async () => {
    const first = await note();
    const second = await note();
    const child = await note();
    const part = await note();
    const parentEdge = await link(first, child);
    const firstHost = await link(part, first, "attached-to");
    const secondHost = await link(part, second, "attached-to");
    const before = await read(child);

    const trashed = await client.trashNamedItems(named(first, second));
    expect(trashed.status, JSON.stringify(trashed.error)).toBe(200);
    await expectMatchesSchema("POST", "/items/trash-named", 200, trashed.data);

    expect(await states([first, second, child, part])).toEqual([
      "trashed",
      "trashed",
      "active",
      "active",
    ]);
    expect(await read(child)).toEqual(before);
    for (const id of [first, second]) {
      const item = await read(id);
      expect(item.trashed_at).not.toBeNull();
      expect(item.trashed_by_cascade).toBeUndefined();
      expect(item.trashed_with).toBeUndefined();
    }
    const kept = await client.listItemEdges(part);
    expect(kept.data.data.map((edge) => edge.id).sort()).toEqual(
      [firstHost, secondHost].sort(),
    );
    const parent = await client.getEdge(parentEdge);
    expect(parent.status, JSON.stringify(parent.error)).toBe(200);
  });

  it("bins a named item once however often it is named", async () => {
    const id = await note();
    const version = (await read(id)).version;
    const trashed = await client.trashNamedItems([
      { id, version },
      { id, version },
    ]);
    expect(trashed.status, JSON.stringify(trashed.error)).toBe(200);
    expect((await read(id)).state).toBe("trashed");
  });

  it("refuses a stale version and leaves every named item as it was", async () => {
    const first = await note();
    const second = await note();
    const stale = (await read(second)).version;
    const edited = await client.updateItem(second, {
      version: stale,
      properties: { title: "Edited since it was read" },
    });
    expect(edited.status, JSON.stringify(edited.error)).toBe(200);

    const refused = await client.trashNamedItems([
      { id: first, version: (await read(first)).version },
      { id: second, version: stale },
    ]);
    expect(refused.status).toBe(409);
    expect(refused.error?.error.code).toBe("version_conflict");
    expect(
      (refused.error as { current?: { version: number } }).current?.version,
    ).toBe(edited.data.item.version);
    expect(await states([first, second])).toEqual(["active", "active"]);

    // The witness: the versions the items hold are taken.
    const taken = await client.trashNamedItems([
      { id: first, version: (await read(first)).version },
      { id: second, version: edited.data.item.version },
    ]);
    expect(taken.status, JSON.stringify(taken.error)).toBe(200);
  });

  it("refuses a named item the key may not write, read or find out of the bin, as a delete does", async () => {
    const minted = await client.createKey({
      label: "trash-named-reader",
      source: `${ctx.source}-reader`,
      permissions: [],
      type_permissions: { "core.note": "read" },
    });
    expect(minted.ok, JSON.stringify(minted.error)).toBe(true);
    trackKey(ctx, minted.data.id);
    const reader = new MarfaClient({
      baseUrl: apiUrl,
      apiKey: minted.data.key,
    });
    const plain = await note();
    const bookmark = await client.createItem(
      createBookmark({ source: ctx.source }),
    );
    expect(bookmark.status).toBe(201);
    trackItem(ctx, bookmark.data.item.id);
    const gone = await note();
    expect((await client.deleteItem(gone)).status).toBe(200);
    const kept = await note();

    for (const [by, id, status] of [
      [reader, plain, 403],
      [reader, bookmark.data.item.id, 404],
      [client, gone, 404],
    ] as const) {
      const one = await by.deleteItem(id);
      const refused = await by.trashNamedItems(named(id));
      expect(refused.status).toBe(status);
      expect(refused.error?.error).toEqual(one.error?.error);
    }
    const together = await client.trashNamedItems(named(kept, gone));
    expect(together.status).toBe(404);
    expect((await read(kept)).state).toBe("active");
  });

  it("refuses the whole request for a block edge on either end, and between two named items", async () => {
    const free = await note();
    const from = await note();
    const to = await note();
    const edge = await link(from, to, blocks);

    for (const ids of [
      [free, from],
      [free, to],
      [from, to],
    ]) {
      const refused = await client.trashNamedItems(named(...ids));
      expect(refused.status).toBe(400);
      expect(refused.error?.error.code).toBe("edge_constraint_violation");
      expect(
        (refused.error?.error.details?.blocking_edges as { id: string }[]).map(
          (blocking) => blocking.id,
        ),
      ).toEqual([edge]);
      await expectMatchesSchema(
        "POST",
        "/items/trash-named",
        400,
        refused.error,
      );
      expect(await states([free, from, to])).toEqual([
        "active",
        "active",
        "active",
      ]);
    }
    // The witness: the item no block edge holds is binned alone.
    expect((await client.trashNamedItems(named(free))).status).toBe(200);
  });

  it("is not refused for a block edge on a child it leaves in place", async () => {
    const parent = await note();
    const child = await note();
    await link(parent, child);
    await link(child, await note(), blocks);
    // The witness: the edge does hold the cascade an ordinary delete takes.
    const ordinary = await client.deleteItem(parent);
    expect(ordinary.error?.error.code).toBe("edge_constraint_violation");

    const trashed = await client.trashNamedItems(named(parent));
    expect(trashed.status, JSON.stringify(trashed.error)).toBe(200);
    expect(await states([parent, child])).toEqual(["trashed", "active"]);
  });

  it("names no blocking edge the key may not read", async () => {
    const held = await note();
    const bookmark = await client.createItem(
      createBookmark({ source: ctx.source }),
    );
    expect(bookmark.status).toBe(201);
    trackItem(ctx, bookmark.data.item.id);
    const edge = await link(held, bookmark.data.item.id, blocks);
    const minted = await client.createKey({
      label: "trash-named-notes",
      source: `${ctx.source}-notes`,
      sources: [ctx.source],
      permissions: [],
      type_permissions: { "core.note": "write" },
      edge_permissions: { "*": "read" },
    });
    expect(minted.ok, JSON.stringify(minted.error)).toBe(true);
    trackKey(ctx, minted.data.id);
    const writer = new MarfaClient({
      baseUrl: apiUrl,
      apiKey: minted.data.key,
    });

    // The witness: a key that reads both ends is told of the edge.
    const seen = await client.trashNamedItems(named(held));
    expect(JSON.stringify(seen.error)).toContain(edge);

    const refused = await writer.trashNamedItems(named(held));
    expect(refused.status).toBe(400);
    expect(refused.error?.error.details?.blocking_edges).toEqual([]);
    expect(JSON.stringify(refused.error)).not.toContain(edge);
    expect(JSON.stringify(refused.error)).not.toContain(bookmark.data.item.id);
  });

  it("refuses one item named with two versions or two states, or with a version or a state and without", async () => {
    const id = await note();
    const version = (await read(id)).version;
    for (const items of [
      [
        { id, version },
        { id, version: version + 1 },
      ],
      [{ id, version }, { id }],
      [
        { id, from: "active" },
        { id, from: "archived" },
      ],
      [{ id, from: "active" }, { id }],
    ]) {
      const refused = await client.trashNamedItems(items as never);
      expect(refused.status).toBe(400);
      expect(refused.error?.error.code).toBe("validation_error");
      expect(refused.error?.error.details?.field).toBe("items");
    }
    expect((await read(id)).state).toBe("active");
  });

  it("takes 1 to 20 entries and refuses none or 21", async () => {
    const ids: string[] = [];
    for (let at = 0; at < 21; at += 1) ids.push(await note());
    for (const items of [[], named(...ids)]) {
      const refused = await client.trashNamedItems(items);
      expect(refused.status).toBe(400);
      expect(refused.error?.error.code).toBe("validation_error");
      expect(refused.error?.error.details?.field).toBe("items");
    }
    expect(await states(ids)).toEqual(ids.map(() => "active"));

    const twenty = await client.trashNamedItems(named(...ids.slice(0, 20)));
    expect(twenty.status, JSON.stringify(twenty.error)).toBe(200);
    expect(await states(ids.slice(19))).toEqual(["trashed", "active"]);
  });

  it("refuses an entry that does not read, binning nothing", async () => {
    const id = await note();
    const bad: unknown[] = [
      { items: [{}] },
      { items: [id] },
      { items: [{ id, digest: "x" }] },
      { items: [{ id, version: 0 }] },
      { items: [{ id, version: 1.5 }] },
      { items: [{ id, version: 1, fingerprint: `2:${"0".repeat(64)}` }] },
      { items: [{ id, fingerprint: `1:${"0".repeat(64)}` }] },
      { items: [{ id: "not-an-id" }] },
      { items: [{ id, from: "trashed" }] },
      { items: [{ id, from: "Active" }] },
      { items: [{ id, from: 1 }] },
      { items: named(id), cascade: false },
      {},
    ];
    for (const body of bad) {
      const refused = await client.rawRequest("/items/trash-named", {
        method: "POST",
        body: body as Record<string, unknown>,
      });
      expect(refused.status, JSON.stringify(body)).toBe(400);
    }
    expect((await read(id)).state).toBe("active");
  });

  it("refuses an entry naming a from its item has left 409 state_conflict naming both states and the item, binning none of the named items, and bins entries whose from is their item's state", async () => {
    const archived = await note();
    const active = await note();
    const moved = await client.transitionItem(archived, "archived");
    expect(moved.status, JSON.stringify(moved.error)).toBe(200);
    const refused = await client.trashNamedItems([
      { id: active, from: "active" },
      { id: archived, from: "active" },
    ] as never);
    expect(refused.status).toBe(409);
    expect(refused.error?.error.code).toBe("state_conflict");
    expect(refused.error?.error.details).toMatchObject({
      expected: "active",
      actual: "archived",
      id: archived,
    });
    expect(await states([active, archived])).toEqual(["active", "archived"]);

    const taken = await client.trashNamedItems([
      { id: active, from: "active" },
      { id: archived, from: "archived" },
    ] as never);
    expect(taken.status, JSON.stringify(taken.error)).toBe(200);
    expect(await states([active, archived])).toEqual(["trashed", "trashed"]);
  });

  it("answers an entry naming a stale version, or its item's version with another fingerprint, and a from its item has left version_conflict, not state_conflict", async () => {
    const id = await note();
    const moved = await client.transitionItem(id, "archived");
    expect(moved.status, JSON.stringify(moved.error)).toBe(200);
    const held = await read(id);
    for (const entry of [
      { id, version: held.version + 1, from: "active" },
      {
        id,
        version: held.version,
        fingerprint: `1:${"0".repeat(64)}`,
        from: "active",
      },
    ]) {
      const refused = await client.trashNamedItems([entry] as never);
      expect(refused.status, JSON.stringify(entry)).toBe(409);
      expect(refused.error?.error.code).toBe("version_conflict");
    }
    // The witness: the item's own version and fingerprint reach the state.
    const state = await client.trashNamedItems([
      {
        id,
        version: held.version,
        fingerprint: held.fingerprint,
        from: "active",
      },
    ] as never);
    expect(state.status).toBe(409);
    expect(state.error?.error.code).toBe("state_conflict");
    expect((await read(id)).state).toBe("archived");
  });

  it("announces item.trashed for each named item and for no other", async ({
    signal,
  }) => {
    const parent = await note();
    const other = await note();
    const child = await note();
    await link(parent, child);

    const seen = await withStreamAtCursor(
      apiUrl,
      apiKey,
      { signal },
      async (stream) => {
        expect(
          (await client.trashNamedItems(named(parent, other))).status,
        ).toBe(200);
        const sentinel = await note();
        const collected = await collectUntil(
          stream,
          (events) =>
            events.some(
              (event) =>
                (event.data as { item?: { id: string } }).item?.id === sentinel,
            ),
          "the sentinel's own event",
          signal,
        );
        return collected.events
          .filter((event) => event.event === "item.trashed")
          .map((event) => (event.data as { item: { id: string } }).item.id)
          .filter((id) => [parent, other, child].includes(id));
      },
    );
    expect(seen.sort()).toEqual([parent, other].sort());
  });

  it("brings back one named item at a time, and leaves what an earlier trash took where it is", async () => {
    const parent = await note();
    const child = await note();
    const earlier = await note();
    await link(parent, child);
    await link(parent, earlier);
    expect((await client.deleteItem(earlier)).status).toBe(200);

    const trashed = await client.trashNamedItems(named(parent, child));
    expect(trashed.status, JSON.stringify(trashed.error)).toBe(200);

    expect((await client.restoreItem(parent)).status).toBe(200);
    expect(await states([parent, child, earlier])).toEqual([
      "active",
      "trashed",
      "trashed",
    ]);
    expect((await client.restoreItem(child)).status).toBe(200);
    expect((await read(earlier)).state).toBe("trashed");
  });

  it("replays a repeated key without trashing again, and refuses the key for another body", async () => {
    const first = await note();
    const second = await note();
    const idempotencyKey = `trash-named-${randomUUID()}`;
    const sent = await client.trashNamedItems(named(first), { idempotencyKey });
    expect(sent.status, JSON.stringify(sent.error)).toBe(200);
    expect((await client.restoreItem(first)).status).toBe(200);

    const again = await client.trashNamedItems(named(first), {
      idempotencyKey,
    });
    expect(again.status).toBe(200);
    expect((await read(first)).state).toBe("active");

    const reused = await client.trashNamedItems(named(second), {
      idempotencyKey,
    });
    expect(reused.status).toBe(422);
    expect(reused.error?.error.code).toBe("idempotency_key_reused");
    expect((await read(second)).state).toBe("active");
  });
});
