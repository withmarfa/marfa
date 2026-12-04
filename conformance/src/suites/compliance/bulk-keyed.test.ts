import { randomUUID } from "node:crypto";
import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { v7 as uuidv7 } from "uuid";
import { MarfaClient } from "../../client/api.js";
import type { BulkResponse, TestContext } from "../../client/types.js";
import {
  createTestContext,
  trackItem,
  trackKey,
  cleanup,
} from "../../utils/setup.js";

let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;

beforeAll(async () => {
  ({ ctx, client, apiUrl } = await createTestContext(
    "compliance",
    "bulk-keyed",
  ));
});

afterAll(async () => {
  await cleanup(ctx);
});

let minted = 0;

async function writer(
  types: Record<string, "read" | "write">,
): Promise<{ client: MarfaClient; source: string }> {
  minted += 1;
  const source = `${ctx.source}-k${String(minted)}`;
  const made = await client.createKey({
    label: `bulk-keyed-${String(minted)}`,
    source,
    type_permissions: types,
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  trackKey(ctx, made.data.id);
  return {
    source,
    client: new MarfaClient({ baseUrl: apiUrl, apiKey: made.data.key }),
  };
}

function keyed(by: MarfaClient, body: Record<string, unknown>) {
  const headers = { "Idempotency-Key": `bulk-${randomUUID()}` };
  return (sent: Record<string, unknown> = body) =>
    by.rawRequest<BulkResponse>("/items/bulk", {
      method: "POST",
      headers,
      body: sent,
    });
}

type Answer = Awaited<ReturnType<ReturnType<typeof keyed>>>;

function tracked(answer: Answer): Answer {
  for (const entry of answer.data?.results ?? [])
    if (entry.id) trackItem(ctx, entry.id);
  return answer;
}

function expectReplay(answer: Answer, first: Answer): void {
  expect(answer.status, JSON.stringify(answer.error)).toBe(first.status);
  expect(answer.headers.get("Idempotency-Replayed")).toBe("true");
  expect(answer.data).toEqual(first.data);
}

async function note(title: string): Promise<{ id: string; version: number }> {
  const made = await client.createItem({
    type: "core.note",
    properties: { title, body: "kept" },
  });
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  trackItem(ctx, made.data.item.id);
  return made.data.item;
}

async function tagged(tag: string): Promise<number> {
  const listed = await client.listItems({ tags: [tag], limit: 100 });
  expect(listed.status, JSON.stringify(listed.error)).toBe(200);
  return listed.data.data.length;
}

describe("a bulk page under an Idempotency-Key", () => {
  it("answers a page sent again under its key from the record, keeping a change made between the two", async () => {
    for (const atomic of [true, false]) {
      const held = await note(`keyed-${String(atomic)}`);
      const actor = await writer({ "core.note": "write" });
      const send = keyed(actor.client, {
        atomic,
        items: [
          {
            id: held.id,
            type: "core.note",
            properties: { title: "by the page" },
          },
        ],
      });
      const first = await send();
      expect(first.status, JSON.stringify(first.error)).toBe(200);
      expect(first.headers.get("Idempotency-Replayed")).toBeNull();
      expect(first.data.results[0]!.outcome).toBe("updated");
      const between = await client.updateItem(held.id, {
        version: held.version + 1,
        properties: { title: "between" },
      });
      expect(between.status, JSON.stringify(between.error)).toBe(200);

      expectReplay(await send(), first);
      const read = await client.getItem(held.id);
      expect(read.data.item.properties.title).toBe("between");
      expect(read.data.item.version).toBe(held.version + 2);
    }
  });

  it("writes a page once when its first answer was never read and it is sent again", async () => {
    for (const atomic of [true, false]) {
      const tag = `bulk-keyed-${randomUUID()}`;
      const actor = await writer({ "core.note": "write" });
      const send = keyed(actor.client, {
        atomic,
        items: [
          { type: "core.note", properties: { body: "one" }, tags: [tag] },
          { type: "core.note", properties: { body: "two" }, tags: [tag] },
        ],
      });
      await send();
      const again = tracked(await send());
      expect(again.status, JSON.stringify(again.error)).toBe(200);
      expect(again.headers.get("Idempotency-Replayed")).toBe("true");
      expect(again.data.counts.created).toBe(2);
      expect(await tagged(tag)).toBe(2);
    }
  });

  it("refuses a key sent again with another page, writing nothing", async () => {
    const tag = `bulk-keyed-${randomUUID()}`;
    const actor = await writer({ "core.note": "write" });
    const page = (body: string) => ({
      items: [{ type: "core.note", properties: { body }, tags: [tag] }],
    });
    const send = keyed(actor.client, page("first"));
    const first = tracked(await send());
    expect(first.status, JSON.stringify(first.error)).toBe(200);

    const other = await send(page("second"));
    expect(other.status).toBe(422);
    expect(other.error?.error.code).toBe("idempotency_key_reused");
    expect(await tagged(tag)).toBe(1);
  });

  it("answers an empty page sent again under its key from the record", async () => {
    const actor = await writer({ "core.note": "write" });
    const send = keyed(actor.client, { items: [] });
    const first = await send();
    expect(first.status, JSON.stringify(first.error)).toBe(200);
    expectReplay(await send(), first);
  });

  it("replays a page whose refused entry asked for a grant the key never held", async () => {
    const actor = await writer({ "core.note": "write" });
    const send = keyed(actor.client, {
      atomic: false,
      items: [
        { type: "core.note", properties: { body: "taken" } },
        { type: "core.task", id: uuidv7(), properties: { title: "refused" } },
      ],
    });
    const first = tracked(await send());
    expect(first.status, JSON.stringify(first.error)).toBe(200);
    expect(first.data.counts).toMatchObject({ created: 1, errored: 1 });
    expect(first.data.results[1]!.error?.code).toBe("type_not_permitted");

    expectReplay(await send(), first);
  });
});
