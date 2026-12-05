import { randomUUID } from "node:crypto";
import { v7 as uuidv7 } from "uuid";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type {
  MarfaEdge,
  MarfaItem,
  MarfaVersion,
  RowBatchAnswer,
  TableRow,
  TestContext,
} from "../../client/types.js";
import {
  cleanup,
  createTestContext,
  trackItem,
  trackKey,
} from "../../utils/setup.js";
import {
  edgeFingerprint,
  FINGERPRINT_FORM,
  itemFingerprint,
  rowFingerprint,
} from "../../utils/fingerprint.js";
import { expectMatchesSchema } from "../../utils/openapi.js";
import type { SseEvent } from "../../utils/sse.js";
import {
  baselineEventId,
  collectUntil,
  withStream,
  withStreamAtCursor,
} from "../../utils/stream.js";

let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;
let counter = 0;

beforeAll(async () => {
  const setup = await createTestContext("compliance", "version-fingerprints");
  ({ ctx, client, apiUrl } = setup);
});

afterAll(async () => {
  await cleanup(ctx);
});

function expectFingerprint(
  answered: string | null | undefined,
  expected: string,
): void {
  expect(answered).toMatch(FINGERPRINT_FORM);
  expect(answered).toBe(expected);
}

async function note(
  properties: Record<string, unknown>,
  extra: { occurred_at?: string; source_id?: string; type?: string } = {},
): Promise<MarfaItem> {
  const made = await client.createItem({
    type: "core.note",
    source: ctx.source,
    properties,
    ...extra,
  });
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  trackItem(ctx, made.data.item.id);
  return made.data.item;
}

async function keyWith(
  types: Record<string, "read" | "write">,
  edges?: Record<string, "read" | "write">,
): Promise<{ id: string; key: string; client: MarfaClient }> {
  counter += 1;
  const minted = await client.createKey({
    label: `${ctx.source}-${counter}`,
    source: `${ctx.source}-${counter}`,
    sources: [ctx.source],
    type_permissions: types,
    ...(edges ? { edge_permissions: edges } : {}),
  });
  expect(minted.ok, JSON.stringify(minted.error)).toBe(true);
  trackKey(ctx, minted.data.id);
  return {
    id: minted.data.id,
    key: minted.data.key,
    client: new MarfaClient({ baseUrl: apiUrl, apiKey: minted.data.key }),
  };
}

async function ledger(): Promise<{ type: string; item: string }> {
  counter += 1;
  const type = `user.fingerprint-rows-${counter}-${ctx.runId}`;
  const made = await client.registerType({
    id: type,
    fields: { title: { type: "string" } },
    tables: {
      lines: {
        columns: {
          name: { type: "string" },
          score: { type: "number" },
          ok: { type: "boolean" },
          about: { type: "item" },
        },
      },
    },
  } as never);
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  const item = await client.createItem({
    type,
    source: ctx.source,
    properties: { title: "Ledger" },
  } as never);
  expect(item.status, JSON.stringify(item.error)).toBe(201);
  trackItem(ctx, item.data.item.id);
  return { type, item: item.data.item.id };
}

async function hiddenItem(): Promise<string> {
  counter += 1;
  const type = `user.fingerprint-hidden-${counter}-${ctx.runId}`;
  const made = await client.registerType({
    id: type,
    fields: { title: { type: "string" } },
  } as never);
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  const item = await client.createItem({
    type,
    source: ctx.source,
    properties: { title: "Hidden" },
  } as never);
  expect(item.status, JSON.stringify(item.error)).toBe(201);
  trackItem(ctx, item.data.item.id);
  return item.data.item.id;
}

describe("the fingerprint of an item", () => {
  it("answers an item's fingerprint, the digest of its type, tier, occurred_at, source_id and properties, on its create, read, listing and hydration", async () => {
    const made = await client.createItem({
      type: "core.note",
      source: ctx.source,
      source_id: `fingerprint-${randomUUID()}`,
      properties: {
        title: "Fingerprinted",
        body: "Café 😀",
        rating: 2.5,
        done: false,
        parts: [1, "x", { k: null }],
        unset_mark: null,
      },
    });
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    await expectMatchesSchema("POST", "/items", 201, made.data);
    const item = made.data.item;
    trackItem(ctx, item.id);
    const expected = itemFingerprint(item);
    expectFingerprint(item.fingerprint, expected);

    const read = await client.getItem(item.id);
    expect(read.status, JSON.stringify(read.error)).toBe(200);
    await expectMatchesSchema("GET", "/items/{id}", 200, read.data);
    expectFingerprint(read.data.item.fingerprint, expected);

    const listed = await client.listItems({ source: ctx.source });
    expect(listed.status, JSON.stringify(listed.error)).toBe(200);
    const row = listed.data.data.find((found) => found.id === item.id);
    expectFingerprint(row?.fingerprint, expected);

    const hydrated = await client.rawRequest<{ data: { item: MarfaItem }[] }>(
      `/items?source=${encodeURIComponent(ctx.source)}&state=any&include=edges,metadata&limit=500`,
    );
    expect(hydrated.status, JSON.stringify(hydrated.error)).toBe(200);
    expectFingerprint(
      hydrated.data.data.find((found) => found.item.id === item.id)?.item
        .fingerprint,
      expected,
    );
  });

  it("gives version 3 of an item written A, then B, then A again the fingerprint of version 1, and each snapshot the fingerprint its version had", async () => {
    const a = { title: "A", body: "first" };
    const b = { title: "B", body: "second" };
    const first = await note(a);
    const second = await client.updateItem(first.id, {
      properties: b,
      properties_mode: "replace",
      version: 1,
    });
    expect(second.status, JSON.stringify(second.error)).toBe(200);
    const third = await client.updateItem(first.id, {
      properties: a,
      properties_mode: "replace",
      version: 2,
    });
    expect(third.status, JSON.stringify(third.error)).toBe(200);

    expect(third.data.item.version).toBe(3);
    expectFingerprint(third.data.item.fingerprint, first.fingerprint!);
    // The witness: B's content gives another fingerprint, so equal ones are not one fixed value.
    expect(second.data.item.fingerprint).not.toBe(first.fingerprint);
    expectFingerprint(
      second.data.item.fingerprint,
      itemFingerprint(second.data.item),
    );

    const history = await client.getVersions(first.id);
    expect(history.status, JSON.stringify(history.error)).toBe(200);
    await expectMatchesSchema("GET", "/items/{id}/versions", 200, history.data);
    const snapshots = history.data.data;
    expect(snapshots.map((snapshot) => snapshot.version)).toEqual([1, 2]);
    expectFingerprint(snapshots[0]!.fingerprint, first.fingerprint!);
    expectFingerprint(snapshots[1]!.fingerprint, second.data.item.fingerprint!);
    for (const snapshot of snapshots) {
      expectFingerprint(snapshot.fingerprint, itemFingerprint(snapshot));
    }
  });

  it("keeps an item's fingerprint when only its tags or its state change, and moves it with a property", async () => {
    const item = await note({ title: "Kept", body: "unchanged" });
    expect(
      (await client.addTags(item.id, [`fingerprint-${ctx.runId}`])).status,
    ).toBe(200);
    const tagged = await client.getItem(item.id);
    expect(tagged.data.item.version).toBe(1);
    expectFingerprint(tagged.data.item.fingerprint, item.fingerprint!);

    const archived = await client.transitionItem(item.id, "archived");
    expect(archived.status, JSON.stringify(archived.error)).toBe(200);
    expect(archived.data.item.version).toBe(1);
    expectFingerprint(archived.data.item.fingerprint, item.fingerprint!);

    const changed = await client.updateItem(item.id, {
      properties: { body: "changed" },
      version: 1,
    });
    expect(changed.status, JSON.stringify(changed.error)).toBe(200);
    expect(changed.data.item.fingerprint).not.toBe(item.fingerprint);
    expectFingerprint(
      changed.data.item.fingerprint,
      itemFingerprint(changed.data.item),
    );
  });

  it("tells a property holding null from an absent one, and not keys sent in another order or a time sent with an offset", async () => {
    const at = "2026-03-04T05:06:07.008Z";
    const absent = await note(
      { title: "t", body: "same" },
      { occurred_at: at },
    );
    const held = await note(
      { title: "t", body: "same", unset_mark: null },
      { occurred_at: at },
    );
    const reordered = await note(
      { unset_mark: null, body: "same", title: "t" },
      { occurred_at: at },
    );
    const offset = await note(
      { title: "t", body: "same" },
      { occurred_at: "2026-03-04T06:06:07.008+01:00" },
    );
    expect(held.properties).toHaveProperty("unset_mark", null);
    expect(held.fingerprint).not.toBe(absent.fingerprint);
    expectFingerprint(reordered.fingerprint, held.fingerprint!);
    expect(offset.occurred_at).toBe(at);
    expectFingerprint(offset.fingerprint, absent.fingerprint!);
    for (const item of [absent, held]) {
      expectFingerprint(item.fingerprint, itemFingerprint(item));
    }
  });

  it("answers no fingerprint of a snapshot whose type the key may not read, in any answer", async () => {
    const reader = await keyWith({ "core.note": "read" });
    const mark = `written-as-a-task-${randomUUID()}`;
    const task = await note({ title: mark }, { type: "core.task" });
    for (const change of [
      { properties: { title: `${mark}, edited` }, version: 1 },
      {
        type: "core.note",
        retype: true,
        properties: { title: "now a note", body: "a note body" },
        version: 2,
      },
      { properties: { title: "a note, edited" }, version: 3 },
    ]) {
      const moved = await client.updateItem(task.id, change);
      expect(moved.status, JSON.stringify(moved.error)).toBe(200);
    }
    const full = await client.getVersions(task.id);
    expect(
      full.data.data.map((v: MarfaVersion) => [v.version, v.type]),
    ).toEqual([
      [1, "core.task"],
      [2, "core.task"],
      [3, "core.note"],
    ]);
    const taskPrints = full.data.data
      .filter((v) => v.type === "core.task")
      .map((v) => v.fingerprint!);
    for (const [index, print] of taskPrints.entries()) {
      expectFingerprint(print, itemFingerprint(full.data.data[index]!));
    }

    const answers = [
      await reader.client.getVersions(task.id),
      await reader.client.getItemWithVersions(task.id),
      await reader.client.getItem(task.id),
      await reader.client.listItems({ source: ctx.source }),
    ];
    for (const answer of answers) {
      expect(answer.status, JSON.stringify(answer.error)).toBe(200);
      const text = JSON.stringify(answer.data);
      for (const print of taskPrints) expect(text).not.toContain(print);
    }
    // The witness: the key is answered the note snapshot's fingerprint, and the key that reads both types the task ones.
    expect(JSON.stringify(full.data)).toContain(taskPrints[0]);
    const readable = await reader.client.getVersions(task.id);
    expect(readable.data.data.map((v) => v.fingerprint)).toEqual([
      full.data.data[2]!.fingerprint,
    ]);
  });

  it("replays a create under its Idempotency-Key with the fingerprint the first answer carried, after the item has moved on", async () => {
    const headers = { "Idempotency-Key": `fingerprint-${randomUUID()}` };
    const body = {
      type: "core.note",
      source: ctx.source,
      properties: { title: "Kept answer", body: "first" },
    };
    const send = () =>
      client.rawRequest<{ item: MarfaItem }>("/items", {
        method: "POST",
        headers,
        body,
      });
    const first = await send();
    expect(first.status, JSON.stringify(first.error)).toBe(201);
    trackItem(ctx, first.data.item.id);
    const moved = await client.updateItem(first.data.item.id, {
      properties: { body: "moved on" },
      version: 1,
    });
    expect(moved.status, JSON.stringify(moved.error)).toBe(200);
    expect(moved.data.item.fingerprint).not.toBe(first.data.item.fingerprint);

    const replayed = await send();
    expect(replayed.status, JSON.stringify(replayed.error)).toBe(201);
    expect(replayed.data.item.version).toBe(1);
    expectFingerprint(
      replayed.data.item.fingerprint,
      first.data.item.fingerprint!,
    );
  });
});

describe("the fingerprint of an edge", () => {
  it("answers an edge's fingerprint, the digest of its edge_type, from_id, to_id and properties, on its create, read, inline read and move", async () => {
    const parent = await note({ title: "Parent" });
    const other = await note({ title: "Other parent" });
    const child = await note({ title: "Child" });
    const made = await client.createEdge({
      from_id: parent.id,
      to_id: child.id,
      edge_type: "parent-of",
    });
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    await expectMatchesSchema("POST", "/edges", 201, made.data);
    const edge = made.data.edge;
    const expected = edgeFingerprint(edge);
    expectFingerprint(edge.fingerprint, expected);

    const read = await client.getEdge(edge.id);
    expect(read.status, JSON.stringify(read.error)).toBe(200);
    await expectMatchesSchema("GET", "/edges/{id}", 200, read.data);
    expectFingerprint(read.data.edge.fingerprint, expected);

    const inline = await client.rawRequest<{
      item: { edges: Record<string, { data: MarfaEdge[] }> };
    }>(`/items/${parent.id}?include=edges`);
    expect(inline.status, JSON.stringify(inline.error)).toBe(200);
    expectFingerprint(
      inline.data.item.edges["parent-of"]?.data.find((e) => e.id === edge.id)
        ?.fingerprint,
      expected,
    );

    const moved = await client.updateEdge(edge.id, {
      from_id: other.id,
      version: edge.version,
    });
    expect(moved.status, JSON.stringify(moved.error)).toBe(200);
    expect(moved.data.edge.fingerprint).not.toBe(expected);
    expectFingerprint(
      moved.data.edge.fingerprint,
      edgeFingerprint(moved.data.edge),
    );
  });
});

describe("the fingerprint on an NDJSON export line", () => {
  it("carries the fingerprint on each item line and each edge line of an NDJSON export", async () => {
    const parent = await note({ title: "Exported parent" });
    const child = await note({ title: "Exported child" });
    const made = await client.createEdge({
      from_id: parent.id,
      to_id: child.id,
      edge_type: "parent-of",
    });
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    // The witness: the two items' fingerprints differ, so a line carrying either one is told apart.
    expect(parent.fingerprint).not.toBe(child.fingerprint);

    const exported = await client.exportItems({ source: ctx.source });
    expect(exported.status, JSON.stringify(exported.error)).toBe(200);
    const lines = exported.data
      .split("\n")
      .filter((line) => line.length > 0)
      .map(
        (line) =>
          JSON.parse(line) as {
            item?: MarfaItem;
            edge?: MarfaEdge;
          },
      );
    for (const made of [parent, child]) {
      const line = lines.find((entry) => entry.item?.id === made.id);
      expect(line?.item, made.id).toBeDefined();
      expectFingerprint(line!.item!.fingerprint, itemFingerprint(made));
    }
    const edgeLine = lines.find(
      (entry) => entry.edge?.id === made.data.edge.id,
    );
    expect(edgeLine?.edge).toBeDefined();
    expectFingerprint(
      edgeLine!.edge!.fingerprint,
      edgeFingerprint(made.data.edge),
    );
  });
});

describe("the fingerprint of a row", () => {
  it("answers a row's fingerprint, the digest of every value it holds, on a batch, a read and a page, whatever columns a read names", async () => {
    const { item } = await ledger();
    const values = { name: "Ada", score: 1e21, ok: true };
    const put = await client.writeRows(item, "lines", {
      operations: [{ op: "put", values }],
    });
    expect(put.status, JSON.stringify(put.error)).toBe(200);
    await expectMatchesSchema(
      "POST",
      "/items/{id}/tables/{table}/rows",
      200,
      put.data,
    );
    const id = put.data.results[0]!.id;
    // The row of the contract's table of fingerprints.
    const expected =
      "1:576129bc5d8db19c1c3ab8a712e5588b056930f485324f05ca1093aabff9ed42";
    expect(rowFingerprint(values)).toBe(expected);
    expectFingerprint(put.data.results[0]!.fingerprint, expected);

    const read = await client.getRow(item, "lines", id);
    expect(read.status, JSON.stringify(read.error)).toBe(200);
    await expectMatchesSchema(
      "GET",
      "/items/{id}/tables/{table}/rows/{row}",
      200,
      read.data,
    );
    expectFingerprint(read.data.fingerprint, expected);
    const narrowed = await client.getRow(item, "lines", id, "name");
    expect(narrowed.data.values).toEqual({ name: "Ada" });
    expectFingerprint(narrowed.data.fingerprint, expected);
    const page = await client.listRows(item, "lines", { columns: "ok" });
    expectFingerprint(
      page.data.data.find((row: TableRow) => row.id === id)?.fingerprint,
      expected,
    );

    const patched = await client.writeRows(item, "lines", {
      operations: [{ op: "patch", id, values: { score: 2 } }],
    });
    expect(patched.status, JSON.stringify(patched.error)).toBe(200);
    const result = patched.data.results[0]!;
    expect(result.previous_version).toBe(read.data.version);
    expectFingerprint(result.previous_fingerprint, expected);
    expectFingerprint(
      result.fingerprint,
      rowFingerprint({ name: "Ada", score: 2, ok: true }),
    );
  });

  it("answers a null fingerprint for a row holding a value the key may not read, whatever columns it names, in a read, a page and a batch", async () => {
    const hidden = await hiddenItem();
    const { type, item } = await ledger();
    const written = await client.writeRows(item, "lines", {
      operations: [
        { op: "put", values: { name: "secret", about: hidden } },
        { op: "put", values: { name: "plain" } },
      ],
    });
    expect(written.status, JSON.stringify(written.error)).toBe(200);
    const [secret, plain] = written.data.results.map((r) => r.id);
    // The witness: a key that may read the item the row names is answered the row's fingerprint.
    expectFingerprint(
      written.data.results[0]!.fingerprint,
      rowFingerprint({ name: "secret", about: hidden }),
    );

    const narrow = await keyWith({ [type]: "write" });
    for (const columns of [undefined, "name", "about"]) {
      const read = await narrow.client.getRow(item, "lines", secret!, columns);
      expect(read.status, JSON.stringify(read.error)).toBe(200);
      expect(read.data.fingerprint, String(columns)).toBeNull();
      const page = await narrow.client.listRows(item, "lines", {
        ...(columns === undefined ? {} : { columns }),
      });
      const rows = new Map(page.data.data.map((row) => [row.id, row]));
      expect(rows.get(secret!)?.fingerprint, String(columns)).toBeNull();
      expectFingerprint(
        rows.get(plain!)?.fingerprint,
        rowFingerprint({ name: "plain" }),
      );
    }

    const patched = await narrow.client.writeRows(item, "lines", {
      operations: [{ op: "patch", id: secret!, values: { name: "renamed" } }],
    });
    expect(patched.status, JSON.stringify(patched.error)).toBe(200);
    expect(patched.data.results[0]).toMatchObject({
      fingerprint: null,
      previous_fingerprint: null,
    });
    const kept = await narrow.client.writeRows(item, "lines", {
      operations: [{ op: "put", id: secret!, values: { name: "put back" } }],
    });
    expect(kept.status, JSON.stringify(kept.error)).toBe(200);
    expect(kept.data.results[0]?.fingerprint).toBeNull();
    const full = await client.getRow(item, "lines", secret!);
    expectFingerprint(
      full.data.fingerprint,
      rowFingerprint({ name: "put back", about: hidden }),
    );
  });

  it("replays a row batch under its Idempotency-Key with the fingerprints the first answer carried", async () => {
    const { item } = await ledger();
    const headers = { "Idempotency-Key": `fingerprint-rows-${randomUUID()}` };
    const send = () =>
      client.rawRequest<RowBatchAnswer>(`/items/${item}/tables/lines/rows`, {
        method: "POST",
        headers,
        body: { operations: [{ op: "put", values: { name: "first" } }] },
      });
    const first = await send();
    expect(first.status, JSON.stringify(first.error)).toBe(200);
    const id = first.data.results[0]!.id;
    const moved = await client.writeRows(item, "lines", {
      operations: [{ op: "patch", id, values: { name: "moved on" } }],
    });
    expect(moved.status, JSON.stringify(moved.error)).toBe(200);

    const replayed = await send();
    expect(replayed.status, JSON.stringify(replayed.error)).toBe(200);
    expectFingerprint(
      replayed.data.results[0]!.fingerprint,
      rowFingerprint({ name: "first" }),
    );
  });

  it("replays a row batch with a null fingerprint for each row the key may no longer read whole, and the rest as first answered", async () => {
    const hidden = await hiddenItem();
    const hiddenType = (await client.getItem(hidden)).data!.item.type;
    const { type, item } = await ledger();
    const writer = await keyWith({ [type]: "write", [hiddenType]: "read" });
    const pointing = await client.writeRows(item, "lines", {
      operations: [
        { op: "put", values: { name: "pointing", about: hidden } },
        { op: "put", values: { name: "stale", about: hidden } },
      ],
    });
    expect(pointing.status, JSON.stringify(pointing.error)).toBe(200);
    const [held, stale] = pointing.data.results;
    const moved = await client.writeRows(item, "lines", {
      operations: [{ op: "patch", id: stale!.id, values: { name: "moved" } }],
    });
    expect(moved.status, JSON.stringify(moved.error)).toBe(200);

    const batchKey = { "Idempotency-Key": `fingerprint-lost-${randomUUID()}` };
    const send = () =>
      writer.client.rawRequest<RowBatchAnswer>(
        `/items/${item}/tables/lines/rows`,
        {
          method: "POST",
          headers: batchKey,
          body: {
            operations: [
              { op: "put", values: { name: "plain" } },
              { op: "patch", id: held!.id, values: { name: "changed" } },
            ],
          },
        },
      );
    const staleKey = { "Idempotency-Key": `fingerprint-stale-${randomUUID()}` };
    const sendStale = () =>
      writer.client.rawRequest<unknown>(`/items/${item}/tables/lines/rows`, {
        method: "POST",
        headers: staleKey,
        body: {
          operations: [
            { op: "delete", id: stale!.id, version: stale!.version },
          ],
        },
      });
    const first = await send();
    expect(first.status, JSON.stringify(first.error)).toBe(200);
    const refused = await sendStale();
    expect(refused.status, JSON.stringify(refused.error)).toBe(409);
    const staleRows = refused.error!.error.details!.rows as {
      fingerprint: string | null;
    }[];
    // The witness: while the key reads the item the rows name, each fingerprint is answered.
    const [plain, changed] = first.data.results;
    expectFingerprint(plain!.fingerprint, rowFingerprint({ name: "plain" }));
    expectFingerprint(
      changed!.fingerprint,
      rowFingerprint({ name: "changed", about: hidden }),
    );
    expectFingerprint(
      changed!.previous_fingerprint,
      rowFingerprint({ name: "pointing", about: hidden }),
    );
    expectFingerprint(
      staleRows[0]!.fingerprint,
      rowFingerprint({ name: "moved", about: hidden }),
    );

    const narrowed = await client.updateKey(writer.id, {
      type_permissions: { [type]: "write" },
    });
    expect(narrowed.status, JSON.stringify(narrowed.error)).toBe(200);

    const replayed = await send();
    expect(replayed.status, JSON.stringify(replayed.error)).toBe(200);
    expect(replayed.data).toEqual({
      ...first.data,
      results: [
        plain,
        { ...changed, fingerprint: null, previous_fingerprint: null },
      ],
    });
    const replayedStale = await sendStale();
    expect(replayedStale.status, JSON.stringify(replayedStale.error)).toBe(409);
    expect(replayedStale.error).toEqual({
      error: {
        ...refused.error!.error,
        details: {
          ...refused.error!.error.details,
          rows: [{ ...staleRows[0], fingerprint: null }],
        },
      },
    });
  });

  it("replays a refused row batch as the kept refusal after the key loses the read a landed operation disclosed", async () => {
    const hidden = await hiddenItem();
    const hiddenType = (await client.getItem(hidden)).data!.item.type;
    const { type, item } = await ledger();
    const writer = await keyWith({ [type]: "write", [hiddenType]: "read" });
    const pointing = await client.writeRows(item, "lines", {
      operations: [{ op: "put", values: { name: "pointing", about: hidden } }],
    });
    expect(pointing.status, JSON.stringify(pointing.error)).toBe(200);
    const row = pointing.data.results[0]!.id;

    const headers = {
      "Idempotency-Key": `fingerprint-refused-${randomUUID()}`,
    };
    const absent = uuidv7();
    const send = () =>
      writer.client.rawRequest<unknown>(`/items/${item}/tables/lines/rows`, {
        method: "POST",
        headers,
        body: {
          operations: [
            { op: "patch", id: row, values: { name: "changed" } },
            { op: "patch", id: absent, values: { name: "absent" } },
          ],
        },
      });
    const first = await send();
    expect(first.status, JSON.stringify(first.error)).toBe(404);
    expect(first.error?.error.code).toBe("row_not_found");
    // The witness: while the key reads what the row names, the refusal replays as first answered.
    const replayed = await send();
    expect(replayed.status, JSON.stringify(replayed.error)).toBe(404);
    expect(replayed.error).toEqual(first.error);

    const narrowed = await client.updateKey(writer.id, {
      type_permissions: { [type]: "write" },
    });
    expect(narrowed.status, JSON.stringify(narrowed.error)).toBe(200);
    const kept = await send();
    expect(kept.status, JSON.stringify(kept.error)).toBe(404);
    expect(kept.error).toEqual(first.error);
  });
});

describe("the fingerprint on an event", () => {
  it("carries the fingerprint on an item, an edge and a rows event, and null for a row the stream's key may not read whole", async ({
    signal,
  }) => {
    const hidden = await hiddenItem();
    const { type, item: host } = await ledger();
    const narrow = await keyWith(
      { "core.note": "read", [type]: "read" },
      { "parent-of": "read" },
    );
    const items = (events: SseEvent[], id: string) =>
      events.filter(
        (e) =>
          e.event.startsWith("item.") &&
          (e.data as { item?: { id?: string } }).item?.id === id,
      );
    const rowsFrame = (events: SseEvent[]) =>
      events.find(
        (e) =>
          e.event === "rows.changed" &&
          (e.data as { item?: { id?: string } }).item?.id === host,
      );

    await withStreamAtCursor(apiUrl, narrow.key, { signal }, async (stream) => {
      const parent = await note({ title: "Event parent" });
      const updated = await client.updateItem(parent.id, {
        properties: { body: "updated" },
        version: 1,
      });
      expect(updated.status, JSON.stringify(updated.error)).toBe(200);
      const child = await note({ title: "Event child" });
      const edge = await client.createEdge({
        from_id: parent.id,
        to_id: child.id,
        edge_type: "parent-of",
      });
      expect(edge.status, JSON.stringify(edge.error)).toBe(201);
      const rows = await client.writeRows(host, "lines", {
        operations: [
          { op: "put", values: { name: "secret", about: hidden } },
          { op: "put", values: { name: "plain" } },
        ],
      });
      expect(rows.status, JSON.stringify(rows.error)).toBe(200);
      const [secret, plain] = rows.data.results.map((r) => r.id);

      const { events } = await collectUntil(
        stream,
        (seen) => rowsFrame(seen) !== undefined,
        "the rows.changed frame",
        signal,
      );
      const frames = items(events, parent.id).map(
        (e) => (e.data as { item: MarfaItem }).item,
      );
      expect(frames.map((frame) => frame.fingerprint)).toEqual([
        itemFingerprint(frames[0]!),
        updated.data.item.fingerprint,
      ]);
      const edgeFrame = events.find(
        (e) =>
          e.event === "edge.created" &&
          (e.data as { edge?: { id?: string } }).edge?.id === edge.data.edge.id,
      );
      expectFingerprint(
        (edgeFrame?.data as { edge: MarfaEdge }).edge.fingerprint,
        edgeFingerprint(edge.data.edge),
      );
      const announced = (
        rowsFrame(events)!.data as {
          rows: { id: string; fingerprint?: string | null }[];
        }
      ).rows;
      const byId = new Map(announced.map((row) => [row.id, row]));
      // The witness: the row the key may read whole carries its fingerprint in the same frame.
      expectFingerprint(
        byId.get(plain!)?.fingerprint,
        rowFingerprint({ name: "plain" }),
      );
      expect(byId.get(secret!)).toHaveProperty("fingerprint", null);
    });
  });

  it("carries on a resumed stream the fingerprint each kept event carried when it was first sent, after the item has moved on", async ({
    signal,
  }) => {
    const reader = await keyWith({ "core.note": "read" });
    const from = await baselineEventId(apiUrl, reader.key, signal);
    const item = await note({ title: "Kept events", body: "one" });
    const prints = [item.fingerprint];
    for (const [version, body] of [
      [1, "two"],
      [2, "three"],
    ] as const) {
      const moved = await client.updateItem(item.id, {
        properties: { body },
        version,
      });
      expect(moved.status, JSON.stringify(moved.error)).toBe(200);
      prints.push(moved.data.item.fingerprint);
    }
    // The witness: each version has its own fingerprint, so a frame that carried the item's current one would differ.
    expect(new Set(prints).size).toBe(3);

    await withStream(
      apiUrl,
      reader.key,
      { lastEventId: from },
      async (stream) => {
        const ours = (events: SseEvent[]) =>
          events.filter(
            (e) =>
              e.event.startsWith("item.") &&
              (e.data as { item?: { id?: string } }).item?.id === item.id,
          );
        const { events } = await collectUntil(
          stream,
          (seen) => ours(seen).length >= 3,
          "the three kept item frames",
          signal,
        );
        expect(
          ours(events).map(
            (e) => (e.data as { item: MarfaItem }).item.fingerprint,
          ),
        ).toEqual(prints);
      },
    );
  });
});
