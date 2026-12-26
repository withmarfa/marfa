import { request, type IncomingMessage } from "node:http";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import type { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import {
  cleanup,
  createTestContext,
  getClientFromEnv,
  getManagementClient,
  trackEdge,
  trackItem,
  trackKey,
} from "../../utils/setup.js";

/** Thirty of these come to more than the sockets and the server hold between them for a reader that has stopped. */
const LARGE = 950_000;
const COUNT = 30;

let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;
let apiKey: string;
const notes: string[] = [];

beforeAll(async () => {
  ({ ctx, client, apiUrl, apiKey } = await createTestContext(
    "compliance",
    "large-answers",
  ));
  for (let at = 0; at < COUNT; at++) {
    const made = await client.createItem({
      type: "core.note",
      source: ctx.source,
      source_id: `large-${String(at)}`,
      properties: { title: `n${String(at)}`, body: "a".repeat(LARGE) },
      tags: [`tag-${String(at)}`],
    });
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    trackItem(ctx, made.data.item.id);
    notes.push(made.data.item.id);
  }
}, 120_000);

afterAll(async () => {
  await cleanup(ctx);
}, 120_000);

function asked(
  method: string,
  path: string,
  key: string,
  body?: unknown,
): Promise<IncomingMessage> {
  const text = body === undefined ? undefined : JSON.stringify(body);
  return new Promise((resolve, reject) => {
    const req = request(
      `${apiUrl}${path}`,
      {
        method,
        agent: false,
        headers: {
          authorization: `Bearer ${key}`,
          ...(text === undefined ? {} : { "content-type": "application/json" }),
        },
      },
      resolve,
    );
    req.once("error", reject);
    req.end(text);
  });
}

/** What came of the answer, and whether it came whole. */
async function read(
  answer: IncomingMessage,
): Promise<{ text: string; whole: boolean }> {
  let text = "";
  answer.setEncoding("utf8");
  try {
    for await (const chunk of answer) text += String(chunk);
  } catch {
    return { text, whole: false };
  }
  return { text, whole: answer.complete };
}

describe("an answer larger than the server holds at once", () => {
  it("to a read by id holds every item named, in order, each with its metadata at its place", async () => {
    const named = [...notes].reverse();
    const answer = await asked("POST", "/items/bulk-get", apiKey, {
      ids: named,
      include: ["metadata"],
    });
    expect(answer.statusCode).toBe(200);
    const { text, whole } = await read(answer);
    expect(whole).toBe(true);
    const body = JSON.parse(text) as {
      data: { id: string; properties: { body: string } }[];
      metadata: { item_id: string; tags: string[] }[];
    };
    expect(Object.keys(body)).toEqual(["data", "metadata"]);
    expect(body.data.map((item) => item.id)).toEqual(named);
    expect(
      body.data.every((item) => item.properties.body.length === LARGE),
    ).toBe(true);
    expect(body.metadata.map((held) => held.item_id)).toEqual(named);
    expect(body.metadata.map((held) => held.tags)).toEqual(
      named.map((id) => [`tag-${String(notes.indexOf(id))}`]),
    );
  }, 60_000);

  it("to a lookup holds every item found, in order, and the tombstones", async () => {
    const gone = `large-gone-${ctx.runId}`;
    const made = await client.createItem({
      type: "core.note",
      source: ctx.source,
      source_id: gone,
      properties: { title: "gone" },
    });
    expect(made.status).toBe(201);
    expect((await client.deleteItem(made.data.item.id)).status).toBe(200);
    const purged = await client.purgeItem(made.data.item.id);
    expect(purged.status, JSON.stringify(purged.error)).toBe(200);

    const answer = await asked("POST", "/items/lookup", apiKey, {
      type: "core.note",
      source: ctx.source,
      source_ids: [gone, ...notes.map((_, at) => `large-${String(at)}`)],
    });
    expect(answer.statusCode).toBe(200);
    const { text, whole } = await read(answer);
    expect(whole).toBe(true);
    const body = JSON.parse(text) as {
      data: { id: string }[];
      tombstones: { source_id?: string }[];
    };
    expect(body.data.map((item) => item.id)).toEqual(notes);
    expect(body.tombstones).toHaveLength(1);
  }, 60_000);

  it("to an item read holds every neighbor", async () => {
    const hub = await client.createItem({
      type: "core.note",
      source: ctx.source,
      properties: { title: "hub" },
    });
    expect(hub.status).toBe(201);
    trackItem(ctx, hub.data.item.id);
    for (const to of notes) {
      const made = await client.createEdge({
        edge_type: "references",
        from_id: hub.data.item.id,
        to_id: to,
      });
      expect(made.status, JSON.stringify(made.error)).toBe(201);
      trackEdge(ctx, made.data.edge.id);
    }
    const answer = await asked(
      "GET",
      `/items/${hub.data.item.id}?include=neighbors`,
      apiKey,
    );
    const { text, whole } = await read(answer);
    expect(whole).toBe(true);
    const body = JSON.parse(text) as {
      neighbors: { item: { id: string } }[];
      neighbors_omitted: number;
      neighbors_truncated: boolean;
    };
    expect(new Set(body.neighbors.map((held) => held.item.id))).toEqual(
      new Set(notes),
    );
    expect(body.neighbors).toHaveLength(COUNT);
    expect(body.neighbors_omitted).toBe(0);
    expect(body.neighbors_truncated).toBe(false);
  }, 60_000);

  it("to a window of occurrences holds each with its item", async () => {
    const made = await client.createItem({
      type: "core.event",
      source: ctx.source,
      properties: {
        title: "Daily",
        starts_at: "2031-01-01T09:00:00Z",
        ends_at: "2031-01-01T10:00:00Z",
        timezone: "UTC",
        recurrence: ["RRULE:FREQ=DAILY;COUNT=20"],
        body: "a".repeat(LARGE),
      },
    } as never);
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    trackItem(ctx, made.data.item.id);
    const answer = await asked(
      "GET",
      "/occurrences?from=2031-01-01T00:00:00Z&to=2031-02-01T00:00:00Z&type=core.event",
      apiKey,
    );
    const { text, whole } = await read(answer);
    expect(whole).toBe(true);
    const body = JSON.parse(text) as {
      data: { starts_at: string; item: { id: string } }[];
      next_cursor: null;
    };
    const mine = body.data.filter((held) => held.item.id === made.data.item.id);
    expect(mine.map((held) => held.starts_at)).toEqual(
      Array.from(
        { length: 20 },
        (_, day) => `2031-01-${String(day + 1).padStart(2, "0")}T09:00:00.000Z`,
      ),
    );
    expect(body.next_cursor).toBeNull();
  }, 60_000);

  it("ends with its connection, unfinished, when its key is revoked while it is sent", async () => {
    const minted = await getClientFromEnv().client.createKey({
      label: "large-answers-revoked",
      source: `${ctx.source}-revoked`,
      type_permissions: { "core.note": "read" },
    });
    expect(minted.status, JSON.stringify(minted.error)).toBe(201);
    trackKey(ctx, minted.data.id);
    const { id: keyId, key } = minted.data;
    // The witness: the same request under the same key, read without a stop.
    const before = await asked("POST", "/items/bulk-get", key, { ids: notes });
    expect((await read(before)).whole).toBe(true);

    const answer = await asked("POST", "/items/bulk-get", key, { ids: notes });
    expect(answer.statusCode).toBe(200);
    answer.pause();
    const revoked = await getManagementClient().revokeKey(keyId);
    expect(revoked.status, JSON.stringify(revoked.error)).toBe(200);
    const { text, whole } = await read(answer);
    expect(whole).toBe(false);
    expect(text.length).toBeLessThan(COUNT * LARGE);
    expect(() => JSON.parse(text) as unknown).toThrow();
  }, 60_000);
});
