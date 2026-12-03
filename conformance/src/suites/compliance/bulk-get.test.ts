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
  createBookmark,
  createNote,
  generateId,
} from "../../generators/items.js";
import { expectMatchesSchema } from "../../utils/openapi.js";

let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;

beforeAll(async () => {
  ({ ctx, client, apiUrl } = await createTestContext("compliance", "bulk-get"));
});

afterAll(async () => {
  await cleanup(ctx);
});

async function createTrackedNote(): Promise<string> {
  const r = await client.createItem(createNote({ source: ctx.source }));
  expect(r.status).toBe(201);
  trackItem(ctx, r.data.item.id);
  return r.data.item.id;
}

describe("POST /items/bulk-get", () => {
  it("returns the requested items by id", async () => {
    const a = await createTrackedNote();
    const b = await createTrackedNote();

    const res = await client.bulkGet([b, a, b]);
    expect(res.status).toBe(200);
    await expectMatchesSchema("POST", "/items/bulk-get", 200, res.data);
    expect(Object.keys(res.data)).toEqual(["data"]);
    expect(res.data.data.map((i) => i.id)).toEqual([b, a]);
  });

  it("omits ids that do not resolve rather than erroring", async () => {
    const present = await createTrackedNote();
    const gone = await createTrackedNote();
    const del = await client.deleteItem(gone);
    expect(del.status).toBe(200);

    const res = await client.bulkGet([present, gone]);
    expect(res.status).toBe(200);
    const ids = res.data.data.map((i) => i.id);
    expect(ids).toContain(present);
    expect(ids).not.toContain(gone);
  });

  it("omits an id whose type the key cannot read, and an id naming nothing", async () => {
    const note = await createTrackedNote();
    const bookmark = await client.createItem(
      createBookmark({ source: ctx.source }),
    );
    expect(bookmark.status).toBe(201);
    trackItem(ctx, bookmark.data.item.id);
    const unused = generateId();

    const minted = await client.createKey({
      label: "note-reader",
      source: `${ctx.source}-note-reader`,
      type_permissions: { "core.note": "read" },
    });
    expect(minted.ok).toBe(true);
    trackKey(ctx, minted.data.id);
    const noteReader = new MarfaClient({
      baseUrl: apiUrl,
      apiKey: minted.data.key,
    });

    const ids = [note, bookmark.data.item.id, unused];
    const narrow = await noteReader.bulkGet(ids);
    expect(narrow.status).toBe(200);
    expect(narrow.data.data.map((i) => i.id)).toEqual([note]);

    // The witness: a key that reads all three types is handed the bookmark,
    // so its absence above is the key's reach and not the item.
    const full = await client.bulkGet(ids);
    expect(full.status).toBe(200);
    expect(full.data.data.map((i) => i.id)).toEqual([
      note,
      bookmark.data.item.id,
    ]);
  });

  it("rejects a request with more than 100 ids", async () => {
    const tooMany = Array.from({ length: 101 }, (_, i) => `id-${String(i)}`);
    const res = await client.bulkGet(tooMany);
    expect(res.status).toBe(400);
    expect(res.error?.error.code).toBe("validation_error");
    expect(res.error?.error.details?.cap).toBe(100);
    expect(res.error?.error.details?.provided).toBe(101);
  });

  it("hydrates metadata when include carries metadata", async () => {
    const a = await createTrackedNote();
    const res = await client.bulkGet([a], ["metadata"]);
    expect(res.status).toBe(200);
    await expectMatchesSchema("POST", "/items/bulk-get", 200, res.data);
    expect(Object.keys(res.data).sort()).toEqual(["data", "metadata"]);
    expect(Array.isArray(res.data.metadata)).toBe(true);
    expect(res.data.metadata?.some((m) => m.item_id === a)).toBe(true);
  });

  it("refuses a body whose ids is not a list", async () => {
    const r = await client.rawRequest("/items/bulk-get", {
      method: "POST",
      body: { ids: "not-a-list" },
    });
    expect(r.status).toBe(400);
    expect(r.error?.error.code).toBe("validation_error");
  });
});
