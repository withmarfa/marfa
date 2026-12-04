import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { v7 as uuidv7 } from "uuid";
import { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import {
  createTestContext,
  trackEdge,
  trackEdgeType,
  trackItem,
  trackKey,
  cleanup,
} from "../../utils/setup.js";
import { createNote } from "../../generators/items.js";
import { withStreamAtCursor } from "../../utils/stream.js";
import { collectToSentinel, writeSentinel } from "../../utils/sentinel.js";
import type { SseEvent } from "../../utils/sse.js";

let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;
let apiKey: string;
let other: MarfaClient;
let edgeType: string;
let typeCount = 0;

interface Held {
  id: string;
  version: number;
}

beforeAll(async () => {
  ({ ctx, client, apiUrl, apiKey } = await createTestContext(
    "compliance",
    "edge-inline-read",
  ));
  const minted = await client.createKey({
    label: "second writer",
    source: `${ctx.source}-second`,
    permissions: [],
    type_permissions: { "core.note": "write" },
    edge_permissions: { "*": "write" },
  });
  expect(minted.ok, JSON.stringify(minted.error)).toBe(true);
  trackKey(ctx, minted.data.id);
  other = new MarfaClient({ baseUrl: apiUrl, apiKey: minted.data.key });
  edgeType = await edgeTypeOf("many-to-many");
});

afterAll(async () => {
  await cleanup(ctx);
});

async function edgeTypeOf(
  cardinality: "one-to-one" | "many-to-one" | "many-to-many",
): Promise<string> {
  typeCount += 1;
  const id = `mock.inline-read-${String(typeCount)}.${ctx.runId}`;
  const registered = await client.registerEdgeType({
    label: "Test edge type",
    id,
    cardinality,
  });
  expect(registered.status, JSON.stringify(registered.error)).toBe(201);
  trackEdgeType(ctx, id);
  return id;
}

async function note(edges?: Record<string, string[]>): Promise<string> {
  const r = await client.createItem(createNote({ source: ctx.source, edges }));
  expect(r.status, JSON.stringify(r.error)).toBe(201);
  trackItem(ctx, r.data.item.id);
  return r.data.item.id;
}

async function heldOf(id: string, kind = edgeType): Promise<Held[]> {
  const r = await client.listItemEdges(id, { edge_type: kind });
  expect(r.status).toBe(200);
  for (const edge of r.data.data) trackEdge(ctx, edge.id);
  return r.data.data.map((edge) => ({ id: edge.id, version: edge.version }));
}

async function edgeTo(
  id: string,
  to: string,
  kind = edgeType,
): Promise<string> {
  const r = await client.listItemEdges(id, { edge_type: kind });
  expect(r.status).toBe(200);
  const edge = r.data.data.find((held) => held.to_id === to);
  expect(edge, `no edge to ${to}`).toBeDefined();
  return edge?.id ?? "";
}

async function targetsOf(id: string, kind = edgeType): Promise<string[]> {
  const r = await client.listItemEdges(id, { edge_type: kind });
  expect(r.status).toBe(200);
  for (const edge of r.data.data) trackEdge(ctx, edge.id);
  return r.data.data.map((edge) => edge.to_id).sort();
}

async function versionOf(id: string): Promise<number> {
  const r = await client.getItem(id);
  expect(r.status).toBe(200);
  return r.data.item.version;
}

async function refusedStale(
  id: string,
  read: Held[],
  edges: string[],
  kind = edgeType,
): Promise<void> {
  const before = {
    targets: await targetsOf(id, kind),
    version: await versionOf(id),
  };
  const stale = await client.updateItem(id, {
    version: before.version,
    edges: { [kind]: edges },
    read_edges: { [kind]: read },
  });
  expect(stale.status, JSON.stringify(stale.error)).toBe(409);
  expect(stale.error?.error.code).toBe("version_conflict");
  const current = (stale.error as unknown as { current?: { id?: string } })
    .current;
  expect(current?.id).toBe(id);
  expect(await targetsOf(id, kind)).toEqual(before.targets);
  expect(await versionOf(id)).toBe(before.version);

  // The witness: the same write naming the edges the item holds now lands.
  const fresh = await client.updateItem(id, {
    version: before.version,
    edges: { [kind]: edges },
    read_edges: { [kind]: await heldOf(id, kind) },
  });
  expect(fresh.status, JSON.stringify(fresh.error)).toBe(200);
  expect(await targetsOf(id, kind)).toEqual([...new Set(edges)].sort());
}

async function readWithFingerprints(
  id: string,
): Promise<{ id: string; version: number; fingerprint: string }[]> {
  const r = await client.listItemEdges(id, { edge_type: edgeType });
  expect(r.status).toBe(200);
  return r.data.data.map((edge) => {
    trackEdge(ctx, edge.id);
    expect(edge.fingerprint).toMatch(/^1:[0-9a-f]{64}$/);
    return {
      id: edge.id,
      version: edge.version,
      fingerprint: edge.fingerprint as string,
    };
  });
}

describe("an edges list that names the edges it read", () => {
  it("refuses a write naming an edge under read_edges at the version it holds with another fingerprint as a set that differs, and takes one naming each edge's own", async () => {
    const [a, b, c] = [await note(), await note(), await note()];
    const id = await note({ [edgeType]: [a, b] });
    const read = await readWithFingerprints(id);
    expect(read).toHaveLength(2);
    const other = read.map((edge, at) =>
      at === 0 ? { ...edge, fingerprint: `1:${"0".repeat(64)}` } : edge,
    );
    await refusedStale(id, other, [a]);

    const sourceId = `read-edges-${uuidv7()}`;
    const keyed = await client.createItem(
      createNote({ source: ctx.source, edges: { [edgeType]: [a] } }) as never,
    );
    expect(keyed.status).toBe(201);
    trackItem(ctx, keyed.data.item.id);
    const named = await client.updateItem(keyed.data.item.id, {
      version: 1,
      source_id: sourceId,
    } as never);
    expect(named.status, JSON.stringify(named.error)).toBe(200);
    const [held] = await readWithFingerprints(keyed.data.item.id);
    const upsert = (fingerprint: string) =>
      client.createItem({
        type: "core.note",
        source: ctx.source,
        source_id: sourceId,
        properties: {},
        edges: { [edgeType]: [b] },
        read_edges: {
          [edgeType]: [{ id: held?.id, version: held?.version, fingerprint }],
        },
      } as never);
    const refused = await upsert(`1:${"0".repeat(64)}`);
    expect(refused.status).toBe(409);
    expect(refused.error?.error.code).toBe("version_conflict");
    expect(await targetsOf(keyed.data.item.id)).toEqual([a]);
    // The witness: the same writes naming each edge's own fingerprint land.
    const upserted = await upsert(held?.fingerprint ?? "");
    expect(upserted.status, JSON.stringify(upserted.error)).toBe(200);
    expect(await targetsOf(keyed.data.item.id)).toEqual([b]);
    const fresh = await readWithFingerprints(id);
    const patched = await client.updateItem(id, {
      version: await versionOf(id),
      edges: { [edgeType]: [c] },
      read_edges: { [edgeType]: fresh },
    } as never);
    expect(patched.status, JSON.stringify(patched.error)).toBe(200);
    expect(await targetsOf(id)).toEqual([c]);
  });

  it("replaces the edges when the edges named as read are the item's, in any order", async () => {
    const [a, b, c] = [await note(), await note(), await note()];
    const id = await note({ [edgeType]: [a, b] });
    const read = (await heldOf(id)).reverse();
    expect(read).toHaveLength(2);

    const patched = await client.updateItem(id, {
      version: 1,
      edges: { [edgeType]: [b, c] },
      read_edges: { [edgeType]: read },
    });
    expect(patched.status, JSON.stringify(patched.error)).toBe(200);
    expect(await targetsOf(id)).toEqual([b, c].sort());
  });

  it("refuses the write when another writer added an edge since the read, and changes nothing", async () => {
    const [a, b, added] = [await note(), await note(), await note()];
    const id = await note({ [edgeType]: [a, b] });
    const read = await heldOf(id);
    const second = await other.createEdge({
      from_id: id,
      to_id: added,
      edge_type: edgeType,
    });
    expect(second.status, JSON.stringify(second.error)).toBe(201);
    trackEdge(ctx, second.data.edge.id);

    await refusedStale(id, read, [a]);
  });

  it("refuses the write when another writer removed an edge since the read, and changes nothing", async () => {
    const [a, b] = [await note(), await note()];
    const id = await note({ [edgeType]: [a, b] });
    const read = await heldOf(id);
    const removed = await other.deleteEdge(await edgeTo(id, b));
    expect(removed.status, JSON.stringify(removed.error)).toBe(200);

    await refusedStale(id, read, [a, b]);
  });

  it("refuses the write when another writer moved an edge since the read, and changes nothing", async () => {
    // A many-to-one edge can move its to item; a many-to-many one cannot.
    const manyToOne = await edgeTypeOf("many-to-one");
    const [b, c] = [await note(), await note()];
    const id = await note({ [manyToOne]: [b] });
    const read = await heldOf(id, manyToOne);
    const edge = await edgeTo(id, b, manyToOne);
    const moved = await other.updateEdge(edge, {
      to_id: c,
      version: read[0]?.version ?? 0,
    });
    expect(moved.status, JSON.stringify(moved.error)).toBe(200);

    await refusedStale(id, read, [b], manyToOne);
  });

  it("refuses the write when another writer changed an edge's properties since the read, and changes nothing", async () => {
    const [a, b] = [await note(), await note()];
    const id = await note({ [edgeType]: [a, b] });
    const read = await heldOf(id);
    const edge = await edgeTo(id, a);
    const changed = await other.updateEdge(edge, {
      properties: { note: "changed" },
      version: read.find((held) => held.id === edge)?.version ?? 0,
    });
    expect(changed.status, JSON.stringify(changed.error)).toBe(200);

    await refusedStale(id, read, [a]);
  });

  it("lands an empty list named as read against an item with no edges of the type, and refuses it once the item holds one", async () => {
    const a = await note();
    const id = await note();

    const first = await client.updateItem(id, {
      version: 1,
      edges: { [edgeType]: [a] },
      read_edges: { [edgeType]: [] },
    });
    expect(first.status, JSON.stringify(first.error)).toBe(200);
    expect(await targetsOf(id)).toEqual([a]);

    await refusedStale(id, [], []);
  });

  it("refuses a stale read where the write would otherwise change nothing", async () => {
    const a = await note();
    const id = await note({ [edgeType]: [a] });
    const read = await heldOf(id);
    const edge = await edgeTo(id, a);
    const changed = await other.updateEdge(edge, {
      properties: { note: "changed" },
      version: read[0]?.version ?? 0,
    });
    expect(changed.status, JSON.stringify(changed.error)).toBe(200);

    const stale = await client.updateItem(id, {
      version: 1,
      edges: { [edgeType]: [a] },
      read_edges: { [edgeType]: read },
    });
    expect(stale.status, JSON.stringify(stale.error)).toBe(409);
    expect(stale.error?.error.code).toBe("version_conflict");

    // The witness: the same write naming the edge as it stands changes nothing.
    const fresh = await client.updateItem(id, {
      version: 1,
      edges: { [edgeType]: [a] },
      read_edges: { [edgeType]: await heldOf(id) },
    });
    expect(fresh.status, JSON.stringify(fresh.error)).toBe(200);
    expect(fresh.data.acknowledged).toBe(true);
  });

  it("refuses an edge named at two versions as read, and lands one named twice at its version", async () => {
    const [a, b, c] = [await note(), await note(), await note()];
    const id = await note({ [edgeType]: [a, b] });
    const read = await heldOf(id);
    const [first] = read;
    expect(first).toBeDefined();
    const held = first ?? { id: "", version: 0 };

    // The same edge named twice at its version is the set the item holds.
    const patched = await client.updateItem(id, {
      version: 1,
      edges: { [edgeType]: [b, c] },
      read_edges: { [edgeType]: [...read, held, held] },
    });
    expect(patched.status, JSON.stringify(patched.error)).toBe(200);
    expect(await targetsOf(id)).toEqual([b, c].sort());

    // One edge named at two versions is not: the item holds it at one.
    const split = await note({ [edgeType]: [a, b] });
    const twice = await heldOf(split);
    const [one] = twice;
    expect(one).toBeDefined();
    await refusedStale(
      split,
      [...twice, { id: one?.id ?? "", version: (one?.version ?? 0) + 1 }],
      [a],
    );
  });

  it("refuses an edge type named as read that the write does not replace, with 400 validation_error naming it", async () => {
    const [a, b] = [await note(), await note()];
    const otherType = await edgeTypeOf("many-to-many");
    const id = await note({ [edgeType]: [a] });

    const refused = await client.updateItem(id, {
      version: 1,
      edges: { [edgeType]: [b] },
      read_edges: { [edgeType]: await heldOf(id), [otherType]: [] },
    });
    expect(refused.status, JSON.stringify(refused.error)).toBe(400);
    expect(refused.error?.error.code).toBe("validation_error");
    expect(refused.error?.error.details?.field).toBe(`read_edges.${otherType}`);
    expect(await targetsOf(id)).toEqual([a]);

    // The witness: without the type the write does not replace, it lands.
    const landed = await client.updateItem(id, {
      version: 1,
      edges: { [edgeType]: [b] },
      read_edges: { [edgeType]: await heldOf(id) },
    });
    expect(landed.status, JSON.stringify(landed.error)).toBe(200);
    expect(await targetsOf(id)).toEqual([b]);
  });

  it("refuses read_edges that is not an object of lists of edges named by id and version, with 400 validation_error", async () => {
    const [a, b] = [await note(), await note()];
    const id = await note({ [edgeType]: [a] });
    const [held] = await heldOf(id);
    expect(held).toBeDefined();
    const edge = held?.id ?? "";
    const malformed: unknown[] = [
      [],
      "edges",
      { [edgeType]: "edges" },
      { [edgeType]: [edge] },
      { [edgeType]: [{ id: edge }] },
      { [edgeType]: [{ version: 1 }] },
      { [edgeType]: [{ id: 7, version: 1 }] },
      { [edgeType]: [{ id: edge, version: "1" }] },
      { [edgeType]: [{ id: edge, version: 0 }] },
      { [edgeType]: [{ id: edge, version: 1.5 }] },
      { [edgeType]: [{ id: edge, version: 1, edge_type: edgeType }] },
      { [edgeType]: [{ id: edge, version: 1, fingerprint: 7 }] },
      {
        [edgeType]: [
          { id: edge, version: 1, fingerprint: `2:${"0".repeat(64)}` },
        ],
      },
      { [edgeType]: [{ id: edge, version: 1, fingerprint: "1:ABC" }] },
    ];
    for (const read of malformed) {
      const refused = await client.updateItem(id, {
        version: 1,
        edges: { [edgeType]: [b] },
        read_edges: read as Record<string, Held[]>,
      });
      expect(refused.status, JSON.stringify(read)).toBe(400);
      expect(refused.error?.error.code, JSON.stringify(read)).toBe(
        "validation_error",
      );
      expect(
        String(refused.error?.error.details?.field),
        JSON.stringify(read),
      ).toMatch(/^read_edges/);
    }
    expect(await targetsOf(id)).toEqual([a]);
  });
});

function framesOf(events: SseEvent[], id: string): string[] {
  return events
    .filter((event) => {
      const data = event.data as {
        item?: { id?: string };
        edge?: { from_id?: string };
      };
      return data.item?.id === id || data.edge?.from_id === id;
    })
    .map((event) => event.event);
}

describe("a write refused for the edges it read", () => {
  it("announces nothing for the refused write, and announces the same write once its read is current", async (context) => {
    const [a, b, added] = [await note(), await note(), await note()];
    const id = await note({ [edgeType]: [a] });
    const read = await heldOf(id);
    const second = await other.createEdge({
      from_id: id,
      to_id: added,
      edge_type: edgeType,
    });
    expect(second.status).toBe(201);
    trackEdge(ctx, second.data.edge.id);

    const refused = await withStreamAtCursor(
      apiUrl,
      apiKey,
      { signal: context.signal },
      async (stream) => {
        const stale = await client.updateItem(id, {
          version: 1,
          edges: { [edgeType]: [b] },
          read_edges: { [edgeType]: read },
        });
        expect(stale.status, JSON.stringify(stale.error)).toBe(409);
        // The sentinel's frame comes after any frame the refused write announced.
        const sentinel = await writeSentinel(apiUrl, apiKey);
        trackItem(ctx, sentinel);
        return collectToSentinel(stream, sentinel, context.signal);
      },
    );
    expect(framesOf(refused.events, id)).toEqual([]);

    // The witness: the same stream announces the write once it names the edges the item holds.
    const landed = await withStreamAtCursor(
      apiUrl,
      apiKey,
      { signal: context.signal },
      async (stream) => {
        const fresh = await client.updateItem(id, {
          version: 1,
          edges: { [edgeType]: [b] },
          read_edges: { [edgeType]: await heldOf(id) },
        });
        expect(fresh.status, JSON.stringify(fresh.error)).toBe(200);
        const sentinel = await writeSentinel(apiUrl, apiKey);
        trackItem(ctx, sentinel);
        return collectToSentinel(stream, sentinel, context.signal);
      },
    );
    expect(framesOf(landed.events, id)).toEqual(
      expect.arrayContaining(["item.updated", "edge.created", "edge.deleted"]),
    );
  });
});

describe("where the edges named as read stand in the order PATCH /items/{id} answers in", () => {
  it("answers a self-loop before a stale edge set named as read", async () => {
    const id = await note();
    const stale = [{ id: uuidv7(), version: 1 }];

    const loop = await client.updateItem(id, {
      version: 1,
      edges: { [edgeType]: [id] },
      read_edges: { [edgeType]: stale },
    });
    expect(loop.status, JSON.stringify(loop.error)).toBe(400);
    expect(loop.error?.error.code).toBe("edge_cycle");

    // The witness: a to item that is not the item meets the stale read.
    const refused = await client.updateItem(id, {
      version: 1,
      edges: { [edgeType]: [await note()] },
      read_edges: { [edgeType]: stale },
    });
    expect(refused.status).toBe(409);
    expect(refused.error?.error.code).toBe("version_conflict");
  });

  it("answers a stale edge set named as read before a cardinality the write breaks", async () => {
    const oneToOne = await edgeTypeOf("one-to-one");
    const id = await note();
    const edges = { [oneToOne]: [await note(), await note()] };

    const stale = await client.updateItem(id, {
      version: 1,
      edges,
      read_edges: { [oneToOne]: [{ id: uuidv7(), version: 1 }] },
    });
    expect(stale.status, JSON.stringify(stale.error)).toBe(409);
    expect(stale.error?.error.code).toBe("version_conflict");

    // The witness: naming the set the item holds, the same write is the cardinality's refusal.
    const current = await client.updateItem(id, {
      version: 1,
      edges,
      read_edges: { [oneToOne]: [] },
    });
    expect(current.status).toBe(400);
    expect(current.error?.error.code).toBe("edge_constraint_violation");
    expect(current.error?.error.details?.constraint).toBe("cardinality");
  });

  it("answers a stale edge set named as read before a collision, and under conflict=auto", async () => {
    const a = await note();
    const id = await note();
    const moved = await client.updateItem(id, {
      version: 1,
      properties: { title: "moved on" },
    });
    expect(moved.status).toBe(200);
    const body = (read: Held[]) => ({
      version: 1,
      properties: { title: "collides" },
      edges: { [edgeType]: [a] },
      read_edges: { [edgeType]: read },
    });
    const stale = [{ id: uuidv7(), version: 1 }];

    const refused = await client.updateItem(id, body(stale));
    expect(refused.status, JSON.stringify(refused.error)).toBe(409);
    expect(refused.error?.error.code).toBe("version_conflict");
    expect(refused.error).not.toHaveProperty("conflicting_fields");

    // The witness: naming the set the item holds, the same write is the collision's refusal.
    const collided = await client.updateItem(id, body([]));
    expect(collided.status).toBe(409);
    expect(collided.error).toHaveProperty("conflicting_fields");

    const auto = async (read: Held[]) =>
      fetch(`${apiUrl}/items/${id}?conflict=auto`, {
        method: "PATCH",
        headers: {
          authorization: `Bearer ${apiKey}`,
          "content-type": "application/json",
        },
        body: JSON.stringify(body(read)),
      });
    const autoStale = await auto(stale);
    expect(autoStale.status).toBe(409);
    expect(
      ((await autoStale.json()) as { error: { code: string } }).error.code,
    ).toBe("version_conflict");
    expect(await targetsOf(id)).toEqual([]);

    // The witness: under conflict=auto, naming the set the item holds, the write lands.
    const autoFresh = await auto([]);
    expect(autoFresh.status).toBe(200);
    expect(await targetsOf(id)).toEqual([a]);
  });
});
