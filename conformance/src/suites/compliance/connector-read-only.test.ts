import { randomUUID } from "node:crypto";
import { describe, it, expect, beforeAll, beforeEach, afterAll } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type {
  ApiKeyRequest,
  MarfaItem,
  TestContext,
} from "../../client/types.js";
import {
  createTestContext,
  createSecondClient,
  cleanup,
  getOwnerClient,
  removeTrackedRegistrations,
  trackItem,
  trackWebhook,
} from "../../utils/setup.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { HOUR_MS, movedClock, writerOf } from "../../utils/moved-clock.js";
import { expectMatchesSchema } from "../../utils/openapi.js";
import {
  connectorFor,
  connectorOn,
  type RegisteredConnector,
} from "../../utils/registered-connector.js";
import { openEventStream } from "../../utils/sse.js";
import { collectUntil, withStreamAtCursor } from "../../utils/stream.js";
import { startReceiver, type Receiver } from "../../utils/webhook-receiver.js";

let client: MarfaClient;
let connector: RegisteredConnector;
let conn: MarfaClient;
let ctx: TestContext;
let apiUrl: string;
let apiKey: string;
let receiver: Receiver;

beforeAll(async () => {
  ({ ctx, client, apiUrl, apiKey } = await createTestContext(
    "compliance",
    "connector-read-only",
  ));
  receiver = await startReceiver();
  connector = await connectorFor(ctx, "connector", {
    register: false,
    keyChanges: {
      type_permissions: { "core.note": "write", "core.task": "write" },
    },
  });
  conn = connector.client;
});

beforeEach(async () => {
  await removeTrackedRegistrations(ctx);
});

afterAll(async () => {
  await cleanup(ctx);
  await receiver.close();
});

const COPY_QUERY: Array<[string, string]> = [
  ["edges", "all"],
  ["copy", "true"],
];

function declare(by: MarfaClient, readOnlyTypes?: string[]) {
  return by.registerConnector({
    name: `${ctx.runId} read only`,
    ...(readOnlyTypes && { read_only_types: readOnlyTypes }),
  });
}

async function write(
  by: MarfaClient,
  type: "core.note" | "core.task",
  tag: string,
): Promise<MarfaItem> {
  const result = await by.createItem({
    type,
    properties:
      type === "core.task"
        ? { title: `${ctx.runId} ${tag}` }
        : { body: `${ctx.runId} ${tag}` },
    tags: [tag],
  });
  expect(result.ok, JSON.stringify(result.error)).toBe(true);
  trackItem(ctx, result.data.item.id);
  return result.data.item;
}

async function connectorKey(
  label: string,
  keyChanges: Partial<ApiKeyRequest> = {},
): Promise<{ id: string; client: MarfaClient; source: string }> {
  const held = await connectorFor(ctx, label, {
    register: false,
    keyChanges: {
      type_permissions: { "core.note": "write", "core.task": "write" },
      ...keyChanges,
    },
  });
  return { id: held.keyId, client: held.client, source: held.source };
}

async function readOnlyOf(id: string): Promise<boolean | undefined> {
  const read = await client.getItem(id);
  expect(read.status).toBe(200);
  return read.data.item.read_only;
}

describe("declaring read_only_types", () => {
  it("stores the declared types, replaces them on a repeat and clears them when left out", async () => {
    const created = await declare(conn, [
      "core.note",
      "acme.never.written",
      "core.note",
    ]);
    expect(created.status).toBe(201);
    await expectMatchesSchema("POST", "/connectors", 201, created.data);
    expect(created.data.read_only_types).toEqual([
      "core.note",
      "acme.never.written",
    ]);

    const replaced = await declare(conn, ["core.task"]);
    expect(replaced.status).toBe(200);
    expect(replaced.data.read_only_types).toEqual(["core.task"]);

    const cleared = await declare(conn);
    expect(cleared.status).toBe(200);
    expect(cleared.data.read_only_types).toEqual([]);
    const read = await conn.getConnector(created.data.id);
    expect(read.data.read_only_types).toEqual([]);
  });

  it("refuses a malformed type identifier and registers nothing", async () => {
    const refused = await conn.rawRequest<unknown>("/connectors", {
      method: "POST",
      body: { name: `${ctx.runId} malformed`, read_only_types: ["Not a type"] },
    });
    expect(refused.status).toBe(400);
    expect(refused.error?.error.code).toBe("validation_error");
    expect((await conn.listConnectors()).data.data).toEqual([]);
  });
});

describe("the number of read_only_types", () => {
  it("refuses more than 1,000 read_only_types and registers nothing", async () => {
    const types = (n: number): string[] =>
      Array.from({ length: n }, (_, i) => `acme.many.n${String(i)}`);
    const refused = await conn.rawRequest<unknown>("/connectors", {
      method: "POST",
      body: { name: `${ctx.runId} too many`, read_only_types: types(1001) },
    });
    expect(
      refused.status,
      "a registration declaring 1,001 types was taken, so the list grows without bound",
    ).toBe(400);
    expect(refused.error?.error.code).toBe("validation_error");
    expect((await conn.listConnectors()).data.data).toEqual([]);

    // The witness: exactly the cap is taken, so the refusal is the count.
    const atCap = await declare(conn, types(1000));
    expect(atCap.status).toBe(201);
    expect(atCap.data.read_only_types).toHaveLength(1000);
  });
});

describe("read_only on items", () => {
  it("reads an item read only while its connector declares the type, and editable once the declaration is gone", async ({
    signal,
  }) => {
    const tag = `read-only-${ctx.runId}`;
    const note = await write(conn, "core.note", tag);
    const task = await write(conn, "core.task", tag);
    const elsewhere = await write(
      await createSecondClient(ctx, "unregistered"),
      "core.note",
      tag,
    );
    expect(note.read_only).toBe(false);
    expect((await declare(conn, ["core.note"])).status).toBe(201);

    const shown = async (): Promise<Record<string, boolean>> => {
      const page = await client.listItems({ tags: [tag], limit: 10 });
      expect(page.status).toBe(200);
      await expectMatchesSchema("GET", "/items", 200, page.data);
      return Object.fromEntries(
        page.data.data.map((item) => [item.id, item.read_only]),
      );
    };
    expect(await shown()).toEqual({
      [note.id]: true,
      [task.id]: false,
      [elsewhere.id]: false,
    });
    const one = await client.getItem(note.id);
    await expectMatchesSchema("GET", "/items/{id}", 200, one.data);
    expect(one.data.item.read_only).toBe(true);
    const found = await client.search(`${ctx.runId} ${tag}`, {
      type: "core.note",
      source: connector.source,
    });
    expect(found.status).toBe(200);
    expect(found.data.data.map((r) => [r.item.id, r.item.read_only])).toEqual([
      [note.id, true],
    ]);

    const hook = await client.createWebhook({
      url: receiver.hookUrl(`read-only-${ctx.runId}`),
      events: ["item.updated"],
      type_filter: "core.note",
    });
    expect(hook.status).toBe(201);
    trackWebhook(ctx, hook.data.id, client);
    const delivered = async (body: string): Promise<unknown> => {
      const received = await receiver.waitFor((r) => {
        if (!r.path.endsWith(`read-only-${ctx.runId}`)) return false;
        const sent = JSON.parse(r.body) as {
          item?: { id?: string; properties?: { body?: string } };
        };
        return sent.item?.id === note.id && sent.item.properties?.body === body;
      }, signal);
      return JSON.parse(received.body);
    };
    let version = note.version;
    const updatedFrame = async (
      body: string,
      query?: Array<[string, string]>,
    ): Promise<unknown> => {
      const stream = await openEventStream(
        apiUrl,
        apiKey,
        query ? { query } : {},
      );
      try {
        const edited = await client.updateItem(note.id, {
          properties: { body },
          version,
        });
        expect(edited.status).toBe(200);
        version = edited.data.item.version;
        expect(edited.data.item.read_only).toBe(body.startsWith("held"));
        const { events } = await collectUntil(
          stream,
          (seen) =>
            seen.some(
              (e) =>
                e.event === "item.updated" &&
                (e.data as { item: MarfaItem }).item.id === note.id,
            ),
          "the note's item.updated frame",
        );
        return events.find(
          (e) =>
            e.event === "item.updated" &&
            (e.data as { item: MarfaItem }).item.id === note.id,
        )?.data;
      } finally {
        await stream.close();
      }
    };
    expect(await updatedFrame("held")).toMatchObject({
      item: { read_only: true },
    });
    expect(await updatedFrame("held on copy", COPY_QUERY)).toMatchObject({
      item: { read_only: true },
    });
    expect(await delivered("held")).toMatchObject({
      item: { read_only: true },
    });

    expect((await declare(conn)).status).toBe(200);
    expect(await shown()).toEqual({
      [note.id]: false,
      [task.id]: false,
      [elsewhere.id]: false,
    });
    expect((await client.getItem(note.id)).data.item.read_only).toBe(false);
    expect(await updatedFrame("released")).toMatchObject({
      item: { read_only: false },
    });
    expect(await updatedFrame("released on copy", COPY_QUERY)).toMatchObject({
      item: { read_only: false },
    });
    expect(await delivered("released")).toMatchObject({
      item: { read_only: false },
    });
  });

  it("keeps an item editable while another connector that claims its source does not declare its type", async () => {
    const tag = `read-only-claimed-${ctx.runId}`;
    // A connector's own source is its plugin's alone, so the item carries the
    // source of the ordinary key that wrote it, which two connectors claim.
    const held = await client.getCurrentKey();
    expect(held.status).toBe(200);
    const shared = held.data.source as string;
    expect(shared).toBeTruthy();
    const note = await write(client, "core.note", tag);
    expect(note.source).toBe(shared);
    const first = (await connectorKey("claim-first", { sources: [shared] }))
      .client;
    const claimant = (await connectorKey("claimant", { sources: [shared] }))
      .client;
    const readOnly = async () =>
      (await client.getItem(note.id)).data.item.read_only;

    expect((await declare(first, ["core.note"])).status).toBe(201);
    expect(await readOnly()).toBe(true);
    expect((await declare(claimant, ["core.task"])).status).toBe(201);
    expect(await readOnly()).toBe(false);
    expect((await declare(claimant, ["core.note"])).status).toBe(200);
    expect(await readOnly()).toBe(true);
  });

  it("reads an item editable once the key of the connector that held it is revoked", async () => {
    const connector = await connectorKey("revoked");
    const note = await write(
      connector.client,
      "core.note",
      `read-only-revoked-${ctx.runId}`,
    );
    expect((await declare(connector.client, ["core.note"])).status).toBe(201);
    expect(await readOnlyOf(note.id)).toBe(true);

    expect((await getOwnerClient().revokeKey(connector.id)).ok).toBe(true);
    expect(await readOnlyOf(note.id)).toBe(false);
  });

  it("reads an item editable once the key of the connector that held it may no longer write its type", async () => {
    const connector = await connectorKey("narrowed");
    const note = await write(
      connector.client,
      "core.note",
      `read-only-narrowed-${ctx.runId}`,
    );
    expect((await declare(connector.client, ["core.note"])).status).toBe(201);
    expect(await readOnlyOf(note.id)).toBe(true);

    const narrowed = await getOwnerClient().updateKey(connector.id, {
      type_permissions: { "core.note": "read" },
    });
    expect(narrowed.ok, JSON.stringify(narrowed.error)).toBe(true);
    expect(await readOnlyOf(note.id)).toBe(false);
  });

  it("answers read_only on a replayed write as registrations stand at the replay", async () => {
    const idempotencyKey = `read-only-replay-${ctx.runId}-${randomUUID()}`;
    const create = () =>
      conn.rawRequest<{ item: MarfaItem }>("/items", {
        method: "POST",
        headers: { "Idempotency-Key": idempotencyKey },
        body: {
          type: "core.note",
          properties: { body: `${ctx.runId} replayed` },
        },
      });
    expect((await declare(conn, ["core.note"])).status).toBe(201);
    const first = await create();
    expect(first.status).toBe(201);
    trackItem(ctx, first.data.item.id);
    expect(first.data.item.read_only).toBe(true);

    expect((await declare(conn)).status).toBe(200);
    const replayed = await create();
    expect(replayed.status).toBe(201);
    expect(replayed.headers.get("Idempotency-Replayed")).toBe("true");
    expect(replayed.data.item.id).toBe(first.data.item.id);
    expect(replayed.data.item.read_only).toBe(false);
  });
});

const REASON = "The calendar is shared with you to view only.";

async function mark(
  by: MarfaClient,
  item: MarfaItem,
  reason: string | null,
): Promise<MarfaItem> {
  const marked = await by.updateItem(item.id, {
    read_only_reason: reason,
    version: item.version,
  });
  expect(marked.status, JSON.stringify(marked.error)).toBe(200);
  return marked.data.item;
}

async function itemOf(id: string): Promise<MarfaItem> {
  const read = await client.getItem(id);
  expect(read.status).toBe(200);
  return read.data.item;
}

describe("read_only_reason on one item", () => {
  it("marks one item read only with a reason under the key that holds its source, and clears it with null", async () => {
    const tag = `marked-${ctx.runId}`;
    const connector = await connectorKey("marking");
    expect((await declare(connector.client)).status).toBe(201);
    const note = await write(connector.client, "core.note", tag);
    const other = await write(connector.client, "core.note", tag);
    expect(note.read_only).toBe(false);
    expect(note.read_only_reason).toBeNull();

    const marked = await mark(connector.client, note, REASON);
    expect(marked).toMatchObject({ read_only: true, read_only_reason: REASON });
    const read = await client.getItem(note.id);
    await expectMatchesSchema("GET", "/items/{id}", 200, read.data);
    expect(read.data.item).toMatchObject({
      read_only: true,
      read_only_reason: REASON,
    });
    const page = await client.listItems({ tags: [tag], limit: 10 });
    expect(page.status).toBe(200);
    await expectMatchesSchema("GET", "/items", 200, page.data);
    expect(
      Object.fromEntries(
        page.data.data.map((item) => [
          item.id,
          [item.read_only, item.read_only_reason],
        ]),
      ),
      "the mark holds one item, not its type",
    ).toEqual({ [note.id]: [true, REASON], [other.id]: [false, null] });
    const fetched = await client.bulkGet([note.id]);
    expect(fetched.data.data[0]).toMatchObject({
      read_only: true,
      read_only_reason: REASON,
    });

    const cleared = await mark(connector.client, marked, null);
    expect(cleared).toMatchObject({ read_only: false, read_only_reason: null });
    expect(await itemOf(note.id)).toMatchObject({
      read_only: false,
      read_only_reason: null,
    });

    const created = await connector.client.createItem({
      type: "core.task",
      properties: { title: `${ctx.runId} created marked` },
      read_only_reason: REASON,
    });
    expect(created.status, JSON.stringify(created.error)).toBe(201);
    trackItem(ctx, created.data.item.id);
    await expectMatchesSchema("POST", "/items", 201, created.data);
    expect(created.data.item).toMatchObject({
      read_only: true,
      read_only_reason: REASON,
    });
  });

  it("answers read_only_reason in an event frame and an outbound webhook delivery", async ({
    signal,
  }) => {
    const connector = await connectorKey("framed");
    expect((await declare(connector.client)).status).toBe(201);
    const note = await write(
      connector.client,
      "core.note",
      `framed-${ctx.runId}`,
    );
    const hook = await client.createWebhook({
      url: receiver.hookUrl(`marked-${ctx.runId}`),
      events: ["item.updated"],
      type_filter: "core.note",
    });
    expect(hook.status).toBe(201);
    trackWebhook(ctx, hook.data.id, client);

    const frame = await withStreamAtCursor(
      apiUrl,
      apiKey,
      { signal },
      async (stream) => {
        await mark(connector.client, note, REASON);
        const isMark = (e: { event?: string; data: unknown }) =>
          e.event === "item.updated" &&
          (e.data as { item: MarfaItem }).item.id === note.id;
        const { events } = await collectUntil(
          stream,
          (seen) => seen.some(isMark),
          "the marked note's item.updated frame",
          signal,
        );
        return events.find(isMark)?.data;
      },
    );
    expect(frame).toMatchObject({
      item: { read_only: true, read_only_reason: REASON },
    });
    const received = await receiver.waitFor((r) => {
      if (!r.path.endsWith(`marked-${ctx.runId}`)) return false;
      const sent = JSON.parse(r.body) as { item?: { id?: string } };
      return sent.item?.id === note.id;
    }, signal);
    expect(JSON.parse(received.body)).toMatchObject({
      item: { read_only: true, read_only_reason: REASON },
    });
  });

  it("refuses read_only_reason from a key that does not hold the item's source, and changes nothing", async () => {
    const connector = await connectorKey("held");
    expect((await declare(connector.client)).status).toBe(201);
    const note = await write(
      connector.client,
      "core.note",
      `held-${ctx.runId}`,
    );
    const marked = await mark(connector.client, note, REASON);
    const stranger = await connectorKey("stranger");

    for (const [by, reason] of [
      [client, "Another reason"],
      [client, null],
      [stranger.client, "Another reason"],
      [stranger.client, null],
    ] as const) {
      const refused = await by.updateItem(note.id, {
        read_only_reason: reason,
        version: marked.version,
      });
      expect(refused.status, JSON.stringify(refused.data)).toBe(403);
      expect(refused.error?.error.code).toBe("forbidden");
      expect(refused.error?.error.details?.source).toBe(connector.source);
    }
    expect(await itemOf(note.id)).toMatchObject({
      version: marked.version,
      read_only: true,
      read_only_reason: REASON,
    });

    // The witness: the same write that names no mark is taken.
    const edited = await client.updateItem(note.id, {
      properties: { body: `${ctx.runId} edited by another key` },
      version: marked.version,
    });
    expect(edited.status, JSON.stringify(edited.error)).toBe(200);
    expect(edited.data.item.read_only_reason).toBe(REASON);
  });

  it("refuses a read_only_reason that is empty, only spaces, longer than 500 characters or not text", async () => {
    const connector = await connectorKey("invalid");
    const note = await write(
      connector.client,
      "core.note",
      `invalid-${ctx.runId}`,
    );
    for (const reason of ["", "   \t", "x".repeat(501), 7, true, ["x"]]) {
      const refused = await connector.client.rawRequest<unknown>(
        `/items/${note.id}`,
        {
          method: "PATCH",
          body: { read_only_reason: reason, version: note.version },
        },
      );
      expect(refused.status, JSON.stringify(reason)).toBe(400);
      expect(refused.error?.error.code).toBe("validation_error");
      expect(refused.error?.error.details?.field).toBe("read_only_reason");
    }
    expect((await itemOf(note.id)).version).toBe(note.version);

    // The witness: 500 characters, counted as characters and not bytes, are taken.
    const longest = "é".repeat(500);
    expect((await mark(connector.client, note, longest)).read_only_reason).toBe(
      longest,
    );
  });

  it("reads a marked item read only only while a registration that holds its source may write its type", async () => {
    const connector = await connectorKey("marked-key");
    const note = await write(
      connector.client,
      "core.note",
      `marked-key-${ctx.runId}`,
    );
    await mark(connector.client, note, REASON);
    expect(
      await itemOf(note.id),
      "a key with no registration holds nothing read only",
    ).toMatchObject({ read_only: false, read_only_reason: REASON });

    expect((await declare(connector.client)).status).toBe(201);
    expect(await readOnlyOf(note.id)).toBe(true);

    const owner = getOwnerClient();
    const narrowed = await owner.updateKey(connector.id, {
      type_permissions: { "core.note": "read", "core.task": "write" },
    });
    expect(narrowed.ok, JSON.stringify(narrowed.error)).toBe(true);
    expect(await readOnlyOf(note.id)).toBe(false);

    const widened = await owner.updateKey(connector.id, {
      type_permissions: { "core.note": "write", "core.task": "write" },
    });
    expect(widened.ok, JSON.stringify(widened.error)).toBe(true);
    expect(await readOnlyOf(note.id)).toBe(true);

    expect((await owner.revokeKey(connector.id)).ok).toBe(true);
    expect(await itemOf(note.id)).toMatchObject({
      read_only: false,
      read_only_reason: REASON,
    });
  });

  it("keeps the mark through a write that leaves it out, and a move to the bin and back", async () => {
    const connector = await connectorKey("kept");
    expect((await declare(connector.client)).status).toBe(201);
    const note = await write(
      connector.client,
      "core.note",
      `kept-${ctx.runId}`,
    );
    const marked = await mark(connector.client, note, REASON);

    const edited = await client.updateItem(note.id, {
      properties: { body: `${ctx.runId} edited in Marfa` },
      version: marked.version,
    });
    expect(edited.status, JSON.stringify(edited.error)).toBe(200);
    expect(edited.data.item).toMatchObject({
      read_only: true,
      read_only_reason: REASON,
    });
    const tagged = await client.rawRequest<unknown>(`/items/${note.id}/tags`, {
      method: "POST",
      body: { tags: [`kept-tag-${ctx.runId}`] },
    });
    expect(tagged.ok, JSON.stringify(tagged.error)).toBe(true);

    expect((await client.deleteItem(note.id)).ok).toBe(true);
    const back = await client.restoreItem(note.id);
    expect(back.status, JSON.stringify(back.error)).toBe(200);
    expect(back.data.item).toMatchObject({
      read_only: true,
      read_only_reason: REASON,
    });
  });

  it("advances the version on a change to the mark alone and leaves the fingerprint and last_activity_at as they were", async () => {
    const connector = await connectorKey("versioned");
    expect((await declare(connector.client)).status).toBe(201);
    const note = await write(
      connector.client,
      "core.note",
      `versioned-${ctx.runId}`,
    );

    const marked = await mark(connector.client, note, REASON);
    expect(marked.version).toBe(note.version + 1);
    expect(marked.fingerprint).toBe(note.fingerprint);
    expect(marked.last_activity_at).toBe(note.last_activity_at);

    const same = await connector.client.updateItem(note.id, {
      read_only_reason: REASON,
      version: marked.version,
    });
    expect(same.status).toBe(200);
    expect(same.data.acknowledged).toBe(true);
    expect(same.data.item.version).toBe(marked.version);

    const cleared = await mark(connector.client, marked, null);
    expect(cleared.version).toBe(marked.version + 1);
    expect(cleared.fingerprint).toBe(note.fingerprint);
    expect(cleared.last_activity_at).toBe(note.last_activity_at);

    // The witness: a change to the content moves the fingerprint and last_activity_at.
    const edited = await connector.client.updateItem(note.id, {
      properties: { body: `${ctx.runId} versioned edit` },
      version: cleared.version,
    });
    expect(edited.status).toBe(200);
    expect(edited.data.item.fingerprint).not.toBe(note.fingerprint);
    expect(edited.data.item.last_activity_at).not.toBe(note.last_activity_at);
  });

  it("merges a stale conflict=auto write over a version only the mark moved, with no conflicted copy", async () => {
    const connector = await connectorKey("merged");
    expect((await declare(connector.client)).status).toBe(201);
    const stale = async (
      item: MarfaItem,
      body: string,
    ): Promise<{
      item: MarfaItem;
      conflict_resolution?: { conflicted_copy_id?: string };
    }> => {
      const written = await client.rawRequest<{
        item: MarfaItem;
        conflict_resolution?: { conflicted_copy_id?: string };
      }>(`/items/${item.id}?conflict=auto`, {
        method: "PATCH",
        body: { properties: { body }, version: item.version },
      });
      expect(written.status, JSON.stringify(written.error)).toBe(200);
      return written.data;
    };

    // The witness: over a version a change to the body moved, the same write makes a copy.
    const edited = await write(
      connector.client,
      "core.note",
      `merged-${ctx.runId}`,
    );
    const moved = await connector.client.updateItem(edited.id, {
      properties: { body: `${ctx.runId} changed by the service` },
      version: edited.version,
    });
    expect(moved.status).toBe(200);
    const collided = await stale(edited, `${ctx.runId} changed in Marfa`);
    const copy = collided.conflict_resolution?.conflicted_copy_id;
    expect(copy, "a colliding write made no conflicted copy").toBeTruthy();
    trackItem(ctx, copy!);

    const note = await write(
      connector.client,
      "core.note",
      `merged-${ctx.runId}`,
    );
    const marked = await mark(connector.client, note, REASON);
    const merged = await stale(note, `${ctx.runId} edited in Marfa`);
    expect(merged.conflict_resolution).toBeUndefined();
    expect(merged.item).toMatchObject({
      version: marked.version + 1,
      properties: { body: `${ctx.runId} edited in Marfa` },
      read_only: true,
      read_only_reason: REASON,
    });
  });

  it("answers a replayed write with the reason it stored and read_only as registrations stand at the replay", async () => {
    const connector = await connectorKey("replayed");
    const registered = await declare(connector.client);
    expect(registered.status).toBe(201);
    const idempotencyKey = `marked-replay-${ctx.runId}-${randomUUID()}`;
    const create = () =>
      connector.client.rawRequest<{ item: MarfaItem }>("/items", {
        method: "POST",
        headers: { "Idempotency-Key": idempotencyKey },
        body: {
          type: "core.note",
          properties: { body: `${ctx.runId} marked replay` },
          read_only_reason: REASON,
        },
      });
    const first = await create();
    expect(first.status).toBe(201);
    trackItem(ctx, first.data.item.id);
    expect(first.data.item).toMatchObject({
      read_only: true,
      read_only_reason: REASON,
    });

    await mark(connector.client, first.data.item, null);
    const replayed = await create();
    expect(replayed.headers.get("Idempotency-Replayed")).toBe("true");
    expect(replayed.data.item).toMatchObject({
      read_only: true,
      read_only_reason: REASON,
    });

    expect(
      (await connector.client.deleteConnector(registered.data.id)).ok,
    ).toBe(true);
    const unheld = await create();
    expect(unheld.headers.get("Idempotency-Replayed")).toBe("true");
    expect(unheld.data.item).toMatchObject({
      read_only: false,
      read_only_reason: REASON,
    });
  });

  it("sets and refuses read_only_reason in a POST /items/bulk entry as in a single write", async () => {
    const connector = await connectorKey("bulk");
    expect((await declare(connector.client)).status).toBe(201);
    const note = await write(
      connector.client,
      "core.note",
      `bulk-${ctx.runId}`,
    );

    const refused = await client.bulkItems({
      items: [
        {
          id: note.id,
          type: "core.note",
          version: note.version,
          read_only_reason: REASON,
        },
      ],
      atomic: false,
    });
    expect(refused.status, JSON.stringify(refused.error)).toBe(200);
    expect(refused.data.results[0]).toMatchObject({
      outcome: "errored",
      error: { code: "forbidden", details: { source: connector.source } },
    });
    expect((await itemOf(note.id)).read_only_reason).toBeNull();

    const marked = await connector.client.bulkItems([
      {
        id: note.id,
        type: "core.note",
        version: note.version,
        read_only_reason: REASON,
      },
    ]);
    expect(marked.status, JSON.stringify(marked.error)).toBe(200);
    expect(marked.data.results[0]?.outcome).toBe("updated");
    const read = await itemOf(note.id);
    expect(read).toMatchObject({ read_only: true, read_only_reason: REASON });

    const cleared = await connector.client.bulkItems([
      {
        id: note.id,
        type: "core.note",
        version: read.version,
        read_only_reason: null,
      },
    ]);
    expect(cleared.data.results[0]?.outcome).toBe("updated");
    expect(await itemOf(note.id)).toMatchObject({
      read_only: false,
      read_only_reason: null,
    });
  });
});

describe("a connector whose key has expired", () => {
  let moving: FreshServer;

  beforeAll(async () => {
    moving = await bootFreshServer("connector-read-only-clock");
  }, FRESH_SERVER_TIMEOUT_MS);

  afterAll(async () => {
    await moving.stop();
  }, FRESH_SERVER_TIMEOUT_MS);

  it("reads an item editable once the key of the connector that held it expires", async () => {
    const clock = movedClock(moving);
    const held = await connectorOn(moving, "read-only-expiring", {
      register: false,
      source: "read-only-expiring",
      keyChanges: {
        type_permissions: { "core.note": "write" },
        expires_at: new Date(clock.now() + HOUR_MS).toISOString(),
      },
    });
    const connector = held.client;
    const created = await connector.createItem({
      type: "core.note",
      properties: { body: "read only until the key expires" },
    });
    expect(created.status, JSON.stringify(created.error)).toBe(201);
    const id = created.data.item.id;
    expect(
      (
        await connector.registerConnector({
          name: "read only expiring",
          read_only_types: ["core.note"],
        })
      ).status,
    ).toBe(201);

    const reader = writerOf(moving);
    const readOnly = async (): Promise<boolean | undefined> => {
      const read = await reader.getItem(id);
      expect(read.status).toBe(200);
      return read.data.item.read_only;
    };
    // The witness: before its expiry the key is not revoked and holds the item.
    expect(await readOnly()).toBe(true);

    await clock.advance(2 * HOUR_MS);

    expect((await connector.getCurrentKey()).status).toBe(401);
    expect(await readOnly()).toBe(false);
  });
});
