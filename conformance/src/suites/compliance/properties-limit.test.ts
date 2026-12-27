import { randomUUID } from "node:crypto";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import type { MarfaClient } from "../../client/api.js";
import type { MarfaEdge } from "../../client/types.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  stopFreshServers,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { callTool, connectMcp, toolError } from "../../utils/mcp.js";
import { expectMatchesSchema } from "../../utils/openapi.js";
import { clientsFor, DISK_ONLY, runJob } from "../../utils/own-blob-server.js";
import { ENDED, settled, sourceOf, start } from "../../utils/transfers.js";

// Servers of their own: the limit follows a setting that every other fixture's writes meet too.
const LIMIT = 20_000;
const GROWS = 2_000;
const TYPE = "user.grown";
const OTHER = "user.moved";

let server: FreshServer;
let small: FreshServer;
let client: MarfaClient;
let operator: MarfaClient;

const capped = (bytes: number): Record<string, string> => ({
  ...DISK_ONLY,
  MARFA_MAX_BULK_REQUEST_BYTES: String(bytes),
});

beforeAll(async () => {
  [server, small] = await Promise.all([
    bootFreshServer("properties-limit", {
      ...capped(LIMIT),
      MARFA_ENRICHMENT_ENABLED: "true",
    }),
    bootFreshServer("properties-limit-target", capped(LIMIT)),
  ]);
  ({ working: client, operator } = clientsFor(server));
  const fields = {
    title: { type: "string" },
    body: { type: "string" },
    more: { type: "string" },
  };
  for (const id of [TYPE, OTHER]) {
    const made = await client.registerType({ id, fields } as never);
    expect(made.status, JSON.stringify(made.error)).toBe(201);
  }
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(stopFreshServers, FRESH_SERVER_TIMEOUT_MS);

type Properties = Record<string, unknown>;

const freshly = (name: string): string => `${name}-${randomUUID().slice(0, 8)}`;

const sizeOf = (properties: Properties): number =>
  Buffer.byteLength(JSON.stringify(properties));

/** Text whose letters and escapes take another number of bytes than they have characters. */
function filled(bytes: number, beside: Properties = {}): Properties {
  const start = 'é"\n ';
  const empty = sizeOf({ ...beside, body: start });
  return { ...beside, body: start + "x".repeat(bytes - empty) };
}

async function made(
  properties: Properties,
  fields: Record<string, unknown> = {},
): Promise<{ id: string; version: number }> {
  const r = await client.createItem({ type: TYPE, properties, ...fields });
  expect(r.status, JSON.stringify(r.error)).toBe(201);
  return r.data.item;
}

async function held(id: string): Promise<{
  version: number;
  properties: Properties;
  type: string;
}> {
  const r = await client.getItem(id);
  expect(r.status, JSON.stringify(r.error)).toBe(200);
  return r.data.item as never;
}

async function underTwiceTheLimit<T>(write: () => Promise<T>): Promise<T> {
  const limited = async (bytes: number) => {
    const set = await operator.patchConfig({ max_bulk_request_bytes: bytes });
    expect(set.status, JSON.stringify(set.error)).toBe(200);
  };
  await limited(2 * LIMIT);
  try {
    return await write();
  } finally {
    await limited(LIMIT);
  }
}

const REFUSED = {
  code: "request_too_large",
  details: { field: "properties", limit_bytes: LIMIT },
};

describe("the properties of one item", () => {
  it("take a write that brings them to exactly the limit, and refuse a byte more with 413 request_too_large, leaving the item as it stood", async () => {
    const item = await made({ body: "x" });
    const exact = filled(LIMIT, { more: "m" });
    const grown = await client.updateItem(item.id, {
      version: item.version,
      properties: exact,
    });
    expect(grown.status, JSON.stringify(grown.error)).toBe(200);
    const now = await held(item.id);
    expect(sizeOf(now.properties)).toBe(LIMIT);

    const over = await client.updateItem(item.id, {
      version: now.version,
      properties: { more: "mm" },
    });
    expect(over.status).toBe(413);
    expect(over.error?.error).toMatchObject(REFUSED);
    expect(await held(item.id)).toEqual(now);

    const created = await client.createItem({
      type: TYPE,
      properties: filled(LIMIT + 1),
    });
    expect(created.status).toBe(413);
    expect(created.error?.error).toMatchObject(REFUSED);
  });

  it("that come to the limit are exported, and restored whole onto another instance", async () => {
    const type = freshly("user.exported");
    const registered = await client.registerType({
      id: type,
      fields: { body: { type: "string" } },
    } as never);
    expect(registered.status, JSON.stringify(registered.error)).toBe(201);
    // Numbers that take another count of digits stored than sent.
    const exact = filled(LIMIT, { numbers: [1e20, 1e21, 1.5e-7, 1.0] });
    const item = await client.createItem({ type, properties: exact });
    expect(item.status, JSON.stringify(item.error)).toBe(201);
    const archive = await client.exportArchive({ type });
    expect(archive.status).toBe(200);
    const target = clientsFor(small);
    const restored = await target.local.restoreArchive(archive.data);
    expect(restored.status, JSON.stringify(restored.error)).toBe(200);
    const kept = await target.working.getItem(item.data.item.id);
    expect(kept.data.item.properties).toEqual(exact);
  });

  const grow: [string, (id: string, version: number) => Promise<unknown>][] = [
    [
      "PATCH /items/{id}",
      async (id, version) => {
        const r = await client.updateItem(id, {
          version,
          properties: { more: "m".repeat(GROWS) },
        });
        expect(r.status).toBe(413);
        return r.error?.error;
      },
    ],
    [
      "PATCH /items/{id} that replaces every property",
      async (id, version) => {
        const r = await client.updateItem(id, {
          version,
          properties: filled(LIMIT + 1),
          properties_mode: "replace",
        });
        expect(r.status).toBe(413);
        return r.error?.error;
      },
    ],
    [
      "PATCH /items/{id} from an earlier version, merged",
      async (id, version) => {
        const later = await client.updateItem(id, {
          version,
          properties: { title: "later" },
        });
        expect(later.status, JSON.stringify(later.error)).toBe(200);
        const r = await client.updateItem(id, {
          version,
          properties: { more: "m".repeat(GROWS) },
        });
        expect(r.status).toBe(413);
        return r.error?.error;
      },
    ],
    [
      "PATCH /items/{id} that moves the item to another type",
      async (id, version) => {
        const r = await client.updateItem(id, {
          version,
          type: OTHER,
          retype: true,
          properties: { more: "m".repeat(GROWS) },
        });
        expect(r.status).toBe(413);
        return r.error?.error;
      },
    ],
    [
      "POST /items onto the item's natural key",
      async (id) => {
        const r = await client.createItem({
          type: TYPE,
          source_id: `key-${id}`,
          properties: { more: "m".repeat(GROWS) },
        });
        expect(r.status).toBe(413);
        return r.error?.error;
      },
    ],
    [
      "an entry of POST /items/bulk",
      async (id) => {
        const r = await client.bulkItems({
          atomic: false,
          items: [
            {
              type: TYPE,
              source_id: `key-${id}`,
              properties: { more: "m".repeat(GROWS) },
            },
            { type: TYPE, properties: { title: "the next entry" } },
          ],
        } as never);
        expect(r.status, JSON.stringify(r.error)).toBe(200);
        expect(r.data.results.map((entry) => entry.outcome)).toEqual([
          "errored",
          "created",
        ]);
        return r.data.results[0]!.error;
      },
    ],
    [
      "an atomic page of POST /items/bulk that moves the item to another type",
      async (id) => {
        const r = await client.bulkItems({
          retype: true,
          items: [
            {
              type: OTHER,
              source_id: `key-${id}`,
              properties: { more: "m".repeat(GROWS) },
            },
          ],
        } as never);
        expect(r.status).toBe(413);
        const rolledBack = r.error?.error;
        expect(rolledBack?.code).toBe("bulk_atomic_rollback");
        return rolledBack?.details;
      },
    ],
    [
      "marfa_update",
      async (id, version) => {
        const on = await connectMcp(server.apiUrl, server.workingKey);
        try {
          return toolError(
            await callTool(on, "marfa_update", {
              id,
              version,
              properties: { more: "m".repeat(GROWS) },
            }),
          );
        } finally {
          await on.close();
        }
      },
    ],
  ];

  it.each(grow)(
    "are refused past the limit by %s, which leaves the item as it stood",
    async (_what, attempt) => {
      const item = await made(filled(LIMIT - 1_000, { title: "grown" }));
      const keyed = await client.updateItem(item.id, {
        version: item.version,
        source_id: `key-${item.id}`,
      });
      expect(keyed.status, JSON.stringify(keyed.error)).toBe(200);
      const before = await held(item.id);
      const refused = await attempt(item.id, before.version);
      expect(refused).toMatchObject(REFUSED);
      const after = await held(item.id);
      expect(after.type).toBe(TYPE);
      expect(after.properties).toEqual({
        ...before.properties,
        title: after.properties.title,
      });
      expect(after.properties.more).toBeUndefined();
    },
  );

  it("are refused past the limit for one item of a bulk action or a type move, which changes the others", async ({
    signal,
  }) => {
    const from = freshly("user.leaving");
    const registered = await client.registerType({
      id: from,
      fields: { body: { type: "string" }, more: { type: "string" } },
    } as never);
    expect(registered.status, JSON.stringify(registered.error)).toBe(201);
    const ids: string[] = [];
    for (const properties of [{}, filled(LIMIT - 1_000), {}]) {
      ids.push((await made(properties, { type: from })).id);
    }
    const more = "m".repeat(GROWS);
    const refusedOne = async (asked: { status: number; data: unknown }) => {
      expect(asked.status, JSON.stringify(asked)).toBe(202);
      const { id } = asked.data as { id: string };
      const done = await client.pollBulkActionToTerminal(id, signal);
      expect(done).toMatchObject({
        status: "completed",
        result: {
          succeeded: 2,
          errored: 1,
          errors: [{ id: ids[1], ...REFUSED }],
        },
      });
    };
    const added = await client.bulkAction({
      action: "update_properties",
      filter: { type: from },
      patch: { more },
    });
    await refusedOne(added);
    const now = await Promise.all(ids.map((id) => held(id)));
    expect(now.map((item) => item.properties.more)).toEqual([
      more,
      undefined,
      more,
    ]);

    const move = { to: OTHER, properties: { title: more } };
    await refusedOne(await client.moveType(from, move));
    const moved = await Promise.all(ids.map((id) => held(id)));
    expect(moved.map((item) => item.type)).toEqual([OTHER, from, OTHER]);
  });

  it("are refused past the limit for one record of an import, which writes the others", async ({
    signal,
  }) => {
    const name = freshly("books");
    const source = sourceOf(TYPE, name);
    const near = await client.createItem({
      type: TYPE,
      source,
      source_id: "a",
      properties: filled(LIMIT - 1_000),
    } as never);
    expect(near.status, JSON.stringify(near.error)).toBe(201);
    const more = "m".repeat(GROWS);
    const transfer = await start(client, {
      content: `key,more\na,${more}\nb,${more}\n`,
      format: "csv",
      type: TYPE,
      name,
      match_key: "key",
      confirm: true,
    });
    const ended = await settled(client, transfer.id, ENDED, signal);
    expect(ended.phase, JSON.stringify(ended)).toBe("completed");
    expect(ended.report).toMatchObject({
      created: 1,
      failed: [{ key: "a", note: expect.stringContaining(String(LIMIT)) }],
    });
    const kept = await held(near.data.item.id);
    expect(kept.properties).toEqual(filled(LIMIT - 1_000));
    const listed = await client.listItems({ type: TYPE, source, limit: 10 });
    expect(listed.data.data.map((item) => item.source_id).sort()).toEqual([
      "a",
      "b",
    ]);
  });

  it("have no room for a longer text of a file, which is left unread and holds up no other file", async ({
    signal,
  }) => {
    const file = async (text: string) => {
      const stored = await client.uploadBlob(Buffer.from(text), "text/plain");
      expect(stored.status, JSON.stringify(stored.error)).toBe(201);
      const properties = {
        blob_ref: stored.data.hash,
        mime_type: "text/plain",
      };
      return made(properties, { type: "core.file" });
    };
    const long = await file("a word ".repeat(LIMIT / 7 + 1));
    const short = await file("a few words");
    await runJob(operator, "enrichment-sweep", signal);
    const read = async (id: string) => {
      const r = await fetch(`${server.apiUrl}/items/${id}?include=reading`, {
        headers: { authorization: `Bearer ${server.workingKey}` },
      });
      expect(r.status).toBe(200);
      return (await r.json()) as {
        item: { properties: Properties };
        reading: unknown;
      };
    };
    const left = await read(long.id);
    expect(left.reading).toEqual({
      state: "not_read",
      reason: "over_limit",
      limit: "fixed",
    });
    expect(left.item.properties.extracted_text).toBeUndefined();
    const filledIn = await read(short.id);
    expect(filledIn.reading).toEqual({ state: "read" });
    expect(filledIn.item.properties.extracted_text).toBe("a few words");
  });

  it("already past the limit are read whole, and take a write that shortens them or leaves them as they are and none that adds to them", async () => {
    const past = filled(2 * LIMIT - 10, { more: "m".repeat(100) });
    const item = await underTwiceTheLimit(() => made(past));
    expect((await held(item.id)).properties).toEqual(past);

    const longer = await client.updateItem(item.id, {
      version: item.version,
      properties: { more: "m".repeat(101) },
    });
    expect(longer.status).toBe(413);
    expect(longer.error?.error).toMatchObject(REFUSED);

    const moved = await client.updateItem(item.id, {
      version: item.version,
      tier: "feed",
    });
    expect(moved.status, JSON.stringify(moved.error)).toBe(200);
    expect((await held(item.id)).properties).toEqual(past);

    const shorter = await client.updateItem(item.id, {
      version: moved.data.item.version,
      properties: { more: "m".repeat(99) },
    });
    expect(shorter.status, JSON.stringify(shorter.error)).toBe(200);
    const now = await held(item.id);
    expect(sizeOf(now.properties)).toBe(sizeOf(past) - 1);
  });
});

describe("the properties of one edge", () => {
  async function drawn(
    properties: Properties,
    { type = TYPE, edge_type = "about" } = {},
  ): Promise<MarfaEdge> {
    const [from, to] = [await made({}, { type }), await made({}, { type })];
    const r = await client.createEdge({
      from_id: from.id,
      to_id: to.id,
      edge_type,
      properties,
    });
    expect(r.status, JSON.stringify(r.error)).toBe(201);
    return r.data.edge;
  }

  async function stored(id: string): Promise<MarfaEdge> {
    const r = await client.getEdge(id);
    expect(r.status, JSON.stringify(r.error)).toBe(200);
    return r.data.edge;
  }

  it("take a write that brings them to exactly the limit, and refuse a byte more with 413 request_too_large, leaving the edge as it stood", async () => {
    const edge = await drawn({ body: "x" });
    const grown = await client.updateEdge(edge.id, {
      version: edge.version,
      properties: filled(LIMIT, { more: "m" }),
    });
    expect(grown.status, JSON.stringify(grown.error)).toBe(200);
    const now = await stored(edge.id);
    expect(sizeOf(now.properties)).toBe(LIMIT);

    const over = await client.updateEdge(edge.id, {
      version: now.version,
      properties: { more: "mm" },
    });
    expect(over.status).toBe(413);
    expect(over.error?.error).toMatchObject(REFUSED);
    await expectMatchesSchema("PATCH", "/edges/{id}", 413, over.error);
    expect(await stored(edge.id)).toEqual(now);
  });

  it("that come to the limit are exported, and restored whole onto another instance", async () => {
    const type = freshly("user.joined");
    const registered = await client.registerType({
      id: type,
      fields: { body: { type: "string" } },
    } as never);
    expect(registered.status, JSON.stringify(registered.error)).toBe(201);
    // Numbers that take another count of digits stored than sent.
    const exact = filled(LIMIT, { numbers: [1e20, 1e21, 1.5e-7, 1.0] });
    const edge = await drawn(exact, { type });
    const archive = await client.exportArchive({ type });
    expect(archive.status).toBe(200);
    const target = clientsFor(small);
    const restored = await target.local.restoreArchive(archive.data);
    expect(restored.status, JSON.stringify(restored.error)).toBe(200);
    const kept = await target.working.getEdge(edge.id);
    expect(kept.data.edge.properties).toEqual(exact);
  });

  const more = { more: "m".repeat(GROWS) };
  const grow: [string, (edge: MarfaEdge) => Promise<unknown>][] = [
    [
      "PATCH /edges/{id}",
      async ({ id, version }) => {
        const r = await client.updateEdge(id, { version, properties: more });
        expect(r.status).toBe(413);
        return r.error?.error;
      },
    ],
    [
      "PATCH /edges/{id} that moves an end",
      async ({ id, version }) => {
        const r = await client.updateEdge(id, {
          version,
          from_id: (await made({})).id,
          properties: more,
        });
        expect(r.status).toBe(413);
        return r.error?.error;
      },
    ],
    [
      "an entry of POST /edges/bulk",
      async ({ from_id, to_id, edge_type }) => {
        const next = { from_id: to_id, to_id: from_id, edge_type: "about" };
        const r = await client.bulkEdges({
          atomic: false,
          edges: [{ from_id, to_id, edge_type, properties: more }, next],
        });
        expect(r.status, JSON.stringify(r.error)).toBe(200);
        expect(r.data.results.map((entry) => entry.outcome)).toEqual([
          "errored",
          "created",
        ]);
        return r.data.results[0]!.error;
      },
    ],
    [
      "an atomic page of POST /edges/bulk",
      async ({ from_id, to_id, edge_type }) => {
        const r = await client.bulkEdges({
          edges: [{ from_id, to_id, edge_type, properties: more }],
        });
        expect(r.status).toBe(413);
        await expectMatchesSchema("POST", "/edges/bulk", 413, r.error);
        const rolledBack = r.error?.error;
        expect(rolledBack?.code).toBe("bulk_atomic_rollback");
        return rolledBack?.details;
      },
    ],
  ];

  it.each(grow)(
    "are refused past the limit by %s, which leaves the edge as it stood",
    async (_what, attempt) => {
      const edge = await drawn(filled(LIMIT - 1_000), {
        edge_type: "parent-of",
      });
      expect(await attempt(edge)).toMatchObject(REFUSED);
      expect(await stored(edge.id)).toEqual(edge);
    },
  );

  it("are refused past the limit by POST /edges, after a duplicate triple, and no edge is made", async () => {
    const [from, to] = [await made({}), await made({})];
    const asked = {
      from_id: from.id,
      to_id: to.id,
      edge_type: "about",
      properties: filled(LIMIT + 1),
    };
    const refused = await client.createEdge(asked);
    expect(refused.status).toBe(413);
    expect(refused.error?.error).toMatchObject(REFUSED);
    await expectMatchesSchema("POST", "/edges", 413, refused.error);
    const listed = await client.listItemEdges(from.id);
    expect(listed.data.data).toEqual([]);

    const fits = await client.createEdge({ ...asked, properties: {} });
    expect(fits.status, JSON.stringify(fits.error)).toBe(201);
    const again = await client.createEdge(asked);
    expect(again.error?.error).toMatchObject({
      code: "edge_constraint_violation",
      details: { constraint: "duplicate" },
    });
  });

  it("already past the limit are read whole, and take a write that shortens them or leaves them as they are and none that adds to them", async () => {
    const past = filled(2 * LIMIT - 10, { more: "m".repeat(100) });
    const edge = await underTwiceTheLimit(() =>
      drawn(past, { edge_type: "parent-of" }),
    );
    expect((await stored(edge.id)).properties).toEqual(past);

    const longer = await client.updateEdge(edge.id, {
      version: edge.version,
      properties: { more: "m".repeat(101) },
    });
    expect(longer.status).toBe(413);
    expect(longer.error?.error).toMatchObject(REFUSED);

    const moved = await client.updateEdge(edge.id, {
      version: edge.version,
      from_id: (await made({})).id,
    });
    expect(moved.status, JSON.stringify(moved.error)).toBe(200);
    expect(moved.data.edge.properties).toEqual(past);

    const shorter = await client.updateEdge(edge.id, {
      version: moved.data.edge.version,
      properties: { more: "m".repeat(99) },
    });
    expect(shorter.status, JSON.stringify(shorter.error)).toBe(200);
    expect(sizeOf((await stored(edge.id)).properties)).toBe(sizeOf(past) - 1);
  });
});
