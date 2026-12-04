import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { BulkItemInput, TestContext } from "../../client/types.js";
import {
  createTestContext,
  trackEdge,
  trackEdgeType,
  trackItem,
  trackKey,
  cleanup,
} from "../../utils/setup.js";
import { createNote } from "../../generators/items.js";

let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;
let other: MarfaClient;
let edgeType: string;
let counter = 0;

interface Held {
  id: string;
  version: number;
}

beforeAll(async () => {
  ({ ctx, client, apiUrl } = await createTestContext(
    "compliance",
    "edge-inline-read-upsert",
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
  const id = `mock.inline-read-upsert.${ctx.runId}`;
  const registered = await client.registerEdgeType({
    label: "Test edge type",
    id,
    cardinality: "many-to-many",
  });
  expect(registered.status, JSON.stringify(registered.error)).toBe(201);
  trackEdgeType(ctx, id);
  edgeType = id;
});

afterAll(async () => {
  await cleanup(ctx);
});

const keyed = (): string =>
  `upsert-read-${ctx.runId}-${String((counter += 1))}`;

async function note(
  edges?: Record<string, string[]>,
  sourceId?: string,
): Promise<string> {
  const r = await client.createItem(
    createNote({ source: ctx.source, source_id: sourceId, edges }),
  );
  expect(r.status, JSON.stringify(r.error)).toBe(201);
  trackItem(ctx, r.data.item.id);
  return r.data.item.id;
}

async function heldOf(id: string): Promise<Held[]> {
  const r = await client.listItemEdges(id, { edge_type: edgeType });
  expect(r.status).toBe(200);
  for (const edge of r.data.data) trackEdge(ctx, edge.id);
  return r.data.data.map((edge) => ({ id: edge.id, version: edge.version }));
}

async function targetsOf(id: string): Promise<string[]> {
  const r = await client.listItemEdges(id, { edge_type: edgeType });
  expect(r.status).toBe(200);
  for (const edge of r.data.data) trackEdge(ctx, edge.id);
  return r.data.data.map((edge) => edge.to_id).sort();
}

async function versionOf(id: string): Promise<number> {
  const r = await client.getItem(id);
  expect(r.status).toBe(200);
  return r.data.item.version;
}

async function edgeTo(id: string, to: string): Promise<string> {
  const r = await client.listItemEdges(id, { edge_type: edgeType });
  const edge = r.data.data.find((held) => held.to_id === to);
  expect(edge, `no edge to ${to}`).toBeDefined();
  return edge?.id ?? "";
}

async function addedByAnother(id: string, to: string): Promise<void> {
  const r = await other.createEdge({
    from_id: id,
    to_id: to,
    edge_type: edgeType,
  });
  expect(r.status, JSON.stringify(r.error)).toBe(201);
  trackEdge(ctx, r.data.edge.id);
}

async function changedByAnother(id: string, to: string): Promise<void> {
  const edge = await edgeTo(id, to);
  const read = await heldOf(id);
  const r = await other.updateEdge(edge, {
    properties: { note: "changed" },
    version: read.find((held) => held.id === edge)?.version ?? 0,
  });
  expect(r.status, JSON.stringify(r.error)).toBe(200);
}

const upsert = (
  sourceId: string,
  edges: string[],
  read: Record<string, Held[]> | undefined,
  mode?: "create_only",
) =>
  client.createItem({
    ...createNote({
      source: ctx.source,
      source_id: sourceId,
      edges: { [edgeType]: edges },
      read_edges: read,
    }),
    mode,
  });

async function binned(id: string): Promise<void> {
  const r = await client.deleteItem(id);
  expect(r.ok, JSON.stringify(r.error)).toBe(true);
}

const entry = (
  sourceId: string,
  edges: string[],
  read: Record<string, Held[]> | undefined,
): BulkItemInput => ({
  type: "core.note",
  source: ctx.source,
  source_id: sourceId,
  properties: { title: "Test Note" },
  edges: { [edgeType]: edges },
  read_edges: read,
});

describe("a write by natural key that names the edges it read", () => {
  it("refuses an upsert by natural key whose read edges are stale, and lands it once they are current", async () => {
    const [a, b, added] = [await note(), await note(), await note()];
    const sourceId = keyed();
    const id = await note({ [edgeType]: [a, b] }, sourceId);
    const read = await heldOf(id);
    await addedByAnother(id, added);
    const before = {
      targets: await targetsOf(id),
      version: await versionOf(id),
    };

    const stale = await upsert(sourceId, [a], { [edgeType]: read });
    expect(stale.status, JSON.stringify(stale.error)).toBe(409);
    expect(stale.error?.error.code).toBe("version_conflict");
    const current = (stale.error as unknown as { current?: { id?: string } })
      .current;
    expect(current?.id).toBe(id);
    expect(await targetsOf(id)).toEqual(before.targets);
    expect(await versionOf(id)).toBe(before.version);

    // The witness: the edges the item holds now, in any order and one of them twice, land.
    const now = await heldOf(id);
    const fresh = await upsert(sourceId, [a], {
      [edgeType]: [...now].reverse().concat(now.slice(0, 1)),
    });
    expect(fresh.status, JSON.stringify(fresh.error)).toBe(200);
    expect(await targetsOf(id)).toEqual([a]);
    expect(await versionOf(id)).toBe(before.version);
  });

  it("refuses a stale read where the upsert would otherwise change nothing", async () => {
    const a = await note();
    const sourceId = keyed();
    const id = await note({ [edgeType]: [a] }, sourceId);
    const read = await heldOf(id);
    await changedByAnother(id, a);

    const stale = await upsert(sourceId, [a], { [edgeType]: read });
    expect(stale.status, JSON.stringify(stale.error)).toBe(409);
    expect(stale.error?.error.code).toBe("version_conflict");

    // The witness: the same write naming the edge as it stands changes nothing.
    const fresh = await upsert(sourceId, [a], {
      [edgeType]: await heldOf(id),
    });
    expect(fresh.status, JSON.stringify(fresh.error)).toBe(200);
    expect(fresh.data.acknowledged).toBe(true);
  });

  it("refuses only the bulk entries whose read edges are stale, and writes the others", async () => {
    const [a, b, added] = [await note(), await note(), await note()];
    const [staleKey, freshKey, newKey] = [keyed(), keyed(), keyed()];
    const staleId = await note({ [edgeType]: [a, b] }, staleKey);
    const freshId = await note({ [edgeType]: [a, b] }, freshKey);
    const staleRead = await heldOf(staleId);
    const freshRead = await heldOf(freshId);
    await addedByAnother(staleId, added);
    const kept = await targetsOf(staleId);

    const sent = await client.bulkItems({
      items: [
        entry(staleKey, [a], { [edgeType]: staleRead }),
        entry(freshKey, [a], {
          [edgeType]: [...freshRead].reverse().concat(freshRead.slice(0, 1)),
        }),
        entry(newKey, [a], { [edgeType]: [] }),
      ],
      atomic: false,
    });
    expect(sent.status, JSON.stringify(sent.error)).toBe(200);
    const [refused, updated, created] = sent.data.results;
    expect(refused?.outcome).toBe("errored");
    expect(refused?.error?.code).toBe("version_conflict");
    expect(updated?.outcome, JSON.stringify(updated)).toBe("updated");
    expect(created?.outcome, JSON.stringify(created)).toBe("created");
    trackItem(ctx, created?.id ?? "");
    expect(await targetsOf(staleId)).toEqual(kept);
    expect(await targetsOf(freshId)).toEqual([a]);
    expect(await targetsOf(created?.id ?? "")).toEqual([a]);

    // The witness: the refused entry lands once it names the edges the item holds now.
    const again = await client.bulkItems({
      items: [entry(staleKey, [a], { [edgeType]: await heldOf(staleId) })],
      atomic: false,
    });
    expect(again.data.results[0]?.outcome, JSON.stringify(again.data)).toBe(
      "updated",
    );
    expect(await targetsOf(staleId)).toEqual([a]);
  });

  it("rolls an atomic bulk page back for one entry whose read edges are stale", async () => {
    const [a, b, added] = [await note(), await note(), await note()];
    const [goodKey, staleKey] = [keyed(), keyed()];
    const goodId = await note({ [edgeType]: [a, b] }, goodKey);
    const staleId = await note({ [edgeType]: [a, b] }, staleKey);
    const goodRead = await heldOf(goodId);
    const staleRead = await heldOf(staleId);
    await addedByAnother(staleId, added);

    const rolled = await client.bulkItems({
      items: [
        entry(goodKey, [a], { [edgeType]: goodRead }),
        entry(staleKey, [a], { [edgeType]: staleRead }),
      ],
    });
    expect(rolled.status, JSON.stringify(rolled.error)).toBe(409);
    expect(rolled.error?.error.code).toBe("bulk_atomic_rollback");
    expect(rolled.error?.error.details?.code).toBe("version_conflict");
    expect(rolled.error?.error.details?.index).toBe(1);
    expect(await targetsOf(goodId)).toEqual([a, b].sort());
    expect(await targetsOf(staleId)).toEqual([a, b, added].sort());
  });
});

describe("a write that resolves an item it writes nothing to", () => {
  it("acknowledges an upsert by natural key that resolves an item in the bin, whatever its read edges name", async () => {
    const [a, b, added] = [await note(), await note(), await note()];
    const [liveKey, binKey] = [keyed(), keyed()];
    const liveId = await note({ [edgeType]: [a, b] }, liveKey);
    const binId = await note({ [edgeType]: [a, b] }, binKey);
    const liveRead = await heldOf(liveId);
    const binRead = await heldOf(binId);
    await addedByAnother(liveId, added);
    await addedByAnother(binId, added);
    await binned(binId);
    const kept = await targetsOf(binId);

    // The witness: the same stale read, against the same write on an item out of the bin, is refused.
    const live = await upsert(liveKey, [a], { [edgeType]: liveRead });
    expect(live.status, JSON.stringify(live.error)).toBe(409);
    expect(live.error?.error.code).toBe("version_conflict");

    const answered = await upsert(binKey, [a], { [edgeType]: binRead });
    expect(answered.status, JSON.stringify(answered.error)).toBe(200);
    expect(answered.data.acknowledged).toBe(true);
    expect(answered.data.item.id).toBe(binId);
    expect(answered.data.item.state).toBe("trashed");
    expect(await targetsOf(binId)).toEqual(kept);
  });

  it("answers an upsert naming create_only that resolves an item item_exists, whatever its read edges name", async () => {
    const [a, b, added] = [await note(), await note(), await note()];
    const sourceId = keyed();
    const id = await note({ [edgeType]: [a, b] }, sourceId);
    const read = await heldOf(id);
    await addedByAnother(id, added);
    const before = {
      targets: await targetsOf(id),
      version: await versionOf(id),
    };

    // The witness: without create_only the same stale read is refused as version_conflict.
    const upserted = await upsert(sourceId, [a], { [edgeType]: read });
    expect(upserted.status, JSON.stringify(upserted.error)).toBe(409);
    expect(upserted.error?.error.code).toBe("version_conflict");

    const once = await upsert(
      sourceId,
      [a],
      { [edgeType]: read },
      "create_only",
    );
    expect(once.status, JSON.stringify(once.error)).toBe(409);
    expect(once.error?.error.code).toBe("item_exists");
    expect(once.error?.error.details?.existing_id).toBe(id);
    expect(once.error?.error.details?.matched_by).toBe("source_id");
    expect(await targetsOf(id)).toEqual(before.targets);
    expect(await versionOf(id)).toBe(before.version);
  });

  it("skips a bulk entry that resolves an item in the bin as trashed, whatever its read edges name", async () => {
    const [a, b, added] = [await note(), await note(), await note()];
    const [liveKey, binKey] = [keyed(), keyed()];
    const liveId = await note({ [edgeType]: [a, b] }, liveKey);
    const binId = await note({ [edgeType]: [a, b] }, binKey);
    const liveRead = await heldOf(liveId);
    const binRead = await heldOf(binId);
    await addedByAnother(liveId, added);
    await addedByAnother(binId, added);
    await binned(binId);
    const kept = await targetsOf(binId);

    const sent = await client.bulkItems({
      items: [
        // The witness: the same stale read on an item out of the bin is refused.
        entry(liveKey, [a], { [edgeType]: liveRead }),
        entry(binKey, [a], { [edgeType]: binRead }),
      ],
      atomic: false,
    });
    expect(sent.status, JSON.stringify(sent.error)).toBe(200);
    const [refused, skipped] = sent.data.results;
    expect(refused?.outcome, JSON.stringify(refused)).toBe("errored");
    expect(refused?.error?.code).toBe("version_conflict");
    expect(skipped?.outcome, JSON.stringify(skipped)).toBe("skipped");
    expect(skipped?.reason).toBe("trashed");
    expect(skipped?.id).toBe(binId);
    expect(await targetsOf(binId)).toEqual(kept);
  });

  it("skips a bulk entry naming create_only that resolves an item as duplicate_source, whatever its read edges name", async () => {
    const [a, b, added] = [await note(), await note(), await note()];
    const sourceId = keyed();
    const id = await note({ [edgeType]: [a, b] }, sourceId);
    const read = await heldOf(id);
    await addedByAnother(id, added);
    const before = {
      targets: await targetsOf(id),
      version: await versionOf(id),
    };

    // The witness: under mode upsert the same entry is refused as version_conflict.
    const upserted = await client.bulkItems({
      items: [entry(sourceId, [a], { [edgeType]: read })],
      atomic: false,
    });
    expect(upserted.data.results[0]?.outcome).toBe("errored");
    expect(upserted.data.results[0]?.error?.code).toBe("version_conflict");

    const once = await client.bulkItems({
      items: [entry(sourceId, [a], { [edgeType]: read })],
      mode: "create_only",
      atomic: false,
    });
    expect(once.status, JSON.stringify(once.error)).toBe(200);
    expect(once.data.results[0]?.outcome, JSON.stringify(once.data)).toBe(
      "skipped",
    );
    expect(once.data.results[0]?.reason).toBe("duplicate_source");
    expect(once.data.results[0]?.id).toBe(id);
    expect(await targetsOf(id)).toEqual(before.targets);
    expect(await versionOf(id)).toBe(before.version);
  });

  it("acknowledges a create naming the id of an item, and answers one naming create_only item_exists, whatever its read edges name", async () => {
    const [a, b, added] = [await note(), await note(), await note()];
    const sourceId = keyed();
    const id = await note({ [edgeType]: [a, b] }, sourceId);
    const read = await heldOf(id);
    await addedByAnother(id, added);
    const before = {
      targets: await targetsOf(id),
      version: await versionOf(id),
    };
    const named = (mode?: "create_only") =>
      client.createItem({
        ...createNote({
          source: ctx.source,
          edges: { [edgeType]: [a] },
          read_edges: { [edgeType]: read },
        }),
        id,
        mode,
      });

    // The witness: the same stale read, named with the item's natural key, is refused.
    const upserted = await upsert(sourceId, [a], { [edgeType]: read });
    expect(upserted.status, JSON.stringify(upserted.error)).toBe(409);
    expect(upserted.error?.error.code).toBe("version_conflict");

    const repeated = await named();
    expect(repeated.status, JSON.stringify(repeated.error)).toBe(200);
    expect(repeated.data.acknowledged).toBe(true);
    expect(repeated.data.item.id).toBe(id);

    const once = await named("create_only");
    expect(once.status, JSON.stringify(once.error)).toBe(409);
    expect(once.error?.error.code).toBe("item_exists");
    expect(once.error?.error.details?.existing_id).toBe(id);
    expect(once.error?.error.details?.matched_by).toBe("id");
    expect(await targetsOf(id)).toEqual(before.targets);
    expect(await versionOf(id)).toBe(before.version);
  });

  it("skips a bulk entry naming create_only that names the id of an item as duplicate_id, whatever its read edges name", async () => {
    const [a, b, added] = [await note(), await note(), await note()];
    const id = await note({ [edgeType]: [a, b] });
    const read = await heldOf(id);
    await addedByAnother(id, added);
    const before = {
      targets: await targetsOf(id),
      version: await versionOf(id),
    };
    const named: BulkItemInput = {
      type: "core.note",
      id,
      source: ctx.source,
      properties: { title: "Test Note" },
      edges: { [edgeType]: [a] },
      read_edges: { [edgeType]: read },
    };

    // The witness: under mode upsert the same entry is refused as version_conflict.
    const upserted = await client.bulkItems({
      items: [named],
      atomic: false,
    });
    expect(
      upserted.data.results[0]?.outcome,
      JSON.stringify(upserted.data),
    ).toBe("errored");
    expect(upserted.data.results[0]?.error?.code).toBe("version_conflict");

    const once = await client.bulkItems({
      items: [named],
      mode: "create_only",
      atomic: false,
    });
    expect(once.status, JSON.stringify(once.error)).toBe(200);
    expect(once.data.results[0]?.outcome, JSON.stringify(once.data)).toBe(
      "skipped",
    );
    expect(once.data.results[0]?.reason).toBe("duplicate_id");
    expect(once.data.results[0]?.id).toBe(id);
    expect(await targetsOf(id)).toEqual(before.targets);
    expect(await versionOf(id)).toBe(before.version);
  });
});

describe("a write that creates the item and names the edges it read", () => {
  it("refuses read edges on a write that creates the item, and creates it when each list is empty", async () => {
    const a = await note();
    const held = await note({ [edgeType]: [a] });
    const sourceId = keyed();
    const read = await heldOf(held);
    expect(read).toHaveLength(1);

    const refused = await upsert(sourceId, [a], { [edgeType]: read });
    expect(refused.status, JSON.stringify(refused.error)).toBe(409);
    expect(refused.error?.error.code).toBe("version_conflict");
    expect(
      refused.error as unknown as Record<string, unknown>,
    ).not.toHaveProperty("current");

    // The witness: the item was not created, so the same key now creates it.
    const made = await upsert(sourceId, [a], { [edgeType]: [] });
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    trackItem(ctx, made.data.item.id);
    expect(await targetsOf(made.data.item.id)).toEqual([a]);
  });

  it("refuses read edges on a bulk entry that creates the item, and creates it when each list is empty", async () => {
    const a = await note();
    const held = await note({ [edgeType]: [a] });
    const sourceId = keyed();
    const read = await heldOf(held);

    const refused = await client.bulkItems({
      items: [entry(sourceId, [a], { [edgeType]: read })],
      atomic: false,
    });
    expect(refused.status, JSON.stringify(refused.error)).toBe(200);
    expect(refused.data.results[0]?.outcome).toBe("errored");
    expect(refused.data.results[0]?.error?.code).toBe("version_conflict");
    const rolled = await client.bulkItems({
      items: [entry(sourceId, [a], { [edgeType]: read })],
    });
    expect(rolled.status).toBe(409);
    expect(rolled.error?.error.details?.code).toBe("version_conflict");

    const made = await client.bulkItems({
      items: [entry(sourceId, [a], { [edgeType]: [] })],
    });
    expect(made.status, JSON.stringify(made.error)).toBe(200);
    expect(made.data.results[0]?.outcome).toBe("created");
    const id = made.data.results[0]?.id ?? "";
    trackItem(ctx, id);
    expect(await targetsOf(id)).toEqual([a]);
  });
});

describe("a write whose read_edges is not valid", () => {
  it("refuses read_edges on POST /items that is malformed or names an edge type it does not replace, with 400 validation_error", async () => {
    const a = await note();
    const sourceId = keyed();
    const malformed: unknown[] = [
      "held",
      { [edgeType]: "held" },
      { [edgeType]: [{ id: "x" }] },
      { [edgeType]: [{ id: "x", version: 0 }] },
    ];
    for (const read of malformed) {
      const sent = await client.createItem({
        ...createNote({ source: ctx.source, source_id: sourceId }),
        edges: { [edgeType]: [a] },
        read_edges: read as Record<string, Held[]>,
      });
      expect(sent.status, JSON.stringify(read)).toBe(400);
      expect(sent.error?.error.code).toBe("validation_error");
      expect(String(sent.error?.error.details?.field)).toMatch(/^read_edges/);
    }

    const unreplaced = await client.createItem({
      ...createNote({ source: ctx.source, source_id: sourceId }),
      read_edges: { [edgeType]: [] },
    });
    expect(unreplaced.status).toBe(400);
    expect(unreplaced.error?.error.code).toBe("validation_error");
    expect(unreplaced.error?.error.details?.field).toBe(
      `read_edges.${edgeType}`,
    );

    // The witness: the same body without read_edges creates the item.
    const made = await upsert(sourceId, [a], undefined);
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    trackItem(ctx, made.data.item.id);
  });

  it("refuses a bulk entry whose read_edges is malformed or names an edge type it does not replace, and writes the others", async () => {
    const a = await note();
    const [badKey, unreplacedKey, goodKey] = [keyed(), keyed(), keyed()];
    const sent = await client.bulkItems({
      items: [
        {
          ...entry(badKey, [a], undefined),
          read_edges: "held" as unknown as Record<string, Held[]>,
        },
        {
          ...entry(unreplacedKey, [a], { [edgeType]: [] }),
          edges: undefined,
        },
        entry(goodKey, [a], { [edgeType]: [] }),
      ],
      atomic: false,
    });
    expect(sent.status, JSON.stringify(sent.error)).toBe(200);
    const [bad, unreplaced, good] = sent.data.results;
    for (const refused of [bad, unreplaced]) {
      expect(refused?.outcome, JSON.stringify(refused)).toBe("errored");
      expect(refused?.error?.code).toBe("validation_error");
      expect(String(refused?.error?.details?.field)).toMatch(/^read_edges/);
    }
    expect(good?.outcome, JSON.stringify(good)).toBe("created");
    trackItem(ctx, good?.id ?? "");
  });
});
