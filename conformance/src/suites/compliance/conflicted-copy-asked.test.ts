import { randomUUID } from "node:crypto";
import { v7 as uuidv7 } from "uuid";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { MarfaItem, TestContext } from "../../client/types.js";
import {
  cleanup,
  createTestContext,
  trackEdge,
  trackEdgeType,
  trackItem,
  trackKey,
} from "../../utils/setup.js";

// `versions/copy-asked-*`, `versions/copy-no-key`
let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;
let linked: string;
let other: string;
let noteOnly: string;

beforeAll(async () => {
  ({ ctx, client, apiUrl } = await createTestContext(
    "compliance",
    "conflicted-copy-asked",
  ));
  linked = `user.copy-linked-${ctx.runId}`;
  other = `user.copy-other-${ctx.runId}`;
  for (const [id, link] of [
    [linked, "vendor_id"],
    [other, undefined],
  ] as const) {
    const registered = await client.registerType({
      id,
      fields: {
        vendor_id: { type: "string" },
        title: { type: "string" },
        body: { type: "string" },
      },
      ...(link !== undefined && { link_field: link }),
    });
    expect(registered.ok, JSON.stringify(registered.error)).toBe(true);
  }
  noteOnly = `copy-note-only-${ctx.runId}`;
  const edgeType = await client.registerEdgeType({
    label: "Only from a note",
    id: noteOnly,
    cardinality: "many-to-many",
    from_type_constraints: ["core.note"],
  } as never);
  expect(edgeType.ok, JSON.stringify(edgeType.error)).toBe(true);
  trackEdgeType(ctx, noteOnly);
});

afterAll(async () => {
  await cleanup(ctx);
});

interface Answer {
  status: number;
  body: Record<string, any>;
}

async function send(
  body: Record<string, unknown>,
  as: MarfaClient = client,
  headers: Record<string, string> = {},
): Promise<Answer> {
  const answer = await as.rawRequest<Record<string, any>>("/items", {
    method: "POST",
    body,
    headers,
  });
  const result = {
    status: answer.status,
    body: (answer.ok ? answer.data : answer.error) as Record<string, any>,
  };
  if (answer.ok && answer.data?.item?.id) trackItem(ctx, answer.data.item.id);
  return result;
}

function code(answer: Answer): string | undefined {
  return answer.body?.error?.code;
}

async function made(
  properties: Record<string, unknown>,
  extra: Record<string, unknown> = {},
  as: MarfaClient = client,
): Promise<MarfaItem> {
  const created = await as.createItem({
    type: "core.note",
    properties,
    ...extra,
  } as never);
  expect(created.status, JSON.stringify(created.error)).toBe(201);
  trackItem(ctx, created.data.item.id);
  return created.data.item;
}

async function read(id: string): Promise<MarfaItem | undefined> {
  const found = await client.rawRequest<{ item: MarfaItem }>(
    `/items/${id}?state=any`,
  );
  return found.ok ? found.data.item : undefined;
}

async function linksOf(id: string): Promise<string[]> {
  const out = await client.listItemEdges(id, { edge_type: "derived-from" });
  expect(out.ok, JSON.stringify(out.error)).toBe(true);
  return out.data.data.map((edge) => edge.to_id);
}

async function copiesOf(id: string): Promise<string[]> {
  const back = await client.listItemBackrefs(id, {
    edge_type: "derived-from",
  });
  expect(back.ok, JSON.stringify(back.error)).toBe(true);
  return back.data.data.map((edge) => edge.from_id);
}

async function keyWith(
  label: string,
  types: Record<string, string>,
  source = `${ctx.source}-${label}`,
): Promise<MarfaClient> {
  const minted = await client.createKey({
    label,
    source,
    type_permissions: types,
    edge_permissions: { "*": "write" },
    metadata_permissions: { "*": "write" },
  });
  expect(minted.status, JSON.stringify(minted.error)).toBe(201);
  trackKey(ctx, minted.data.id);
  return new MarfaClient({ baseUrl: apiUrl, apiKey: minted.data.key! });
}

describe("a conflicted copy a client asks for", () => {
  it("writes a copy under the id asked, of the type and with the tier, occurred_at and properties named, under the original's source, at version 1, with no natural key, tagged and linked to its original", async () => {
    const original = await made(
      { title: "Original", body: "the server's text" },
      { source_id: `key-${randomUUID()}`, tags: ["kept"] },
    );
    const id = uuidv7();
    const asked = await send({
      type: "core.note",
      id,
      conflicted_copy_of: original.id,
      tier: "feed",
      occurred_at: "2026-01-02T03:04:05.000Z",
      properties: { title: "Original", body: "the device's text" },
    });
    expect(asked.status, JSON.stringify(asked.body)).toBe(201);
    const copy = asked.body.item;
    expect(copy).toMatchObject({
      id,
      type: "core.note",
      tier: "feed",
      occurred_at: "2026-01-02T03:04:05.000Z",
      source: original.source,
      version: 1,
      state: "active",
      properties: { title: "Original", body: "the device's text" },
    });
    expect(copy.source_id ?? null).toBeNull();
    expect(asked.body.metadata.tags).toEqual(["kept", "conflicted-copy"]);
    expect(await linksOf(id)).toEqual([original.id]);
    expect(await copiesOf(original.id)).toEqual([id]);
    const left = await read(original.id);
    expect(left?.version).toBe(original.version);
    expect(left?.fingerprint).toBe(original.fingerprint);
  });

  it("answers a repeat at the copy's id with the copy as it stands and acknowledged, whatever it names, after the copy was edited and lost its tag and link, and writes no second link", async () => {
    const original = await made({ title: "Kept", body: "server" });
    const id = uuidv7();
    const body = {
      type: "core.note",
      id,
      conflicted_copy_of: original.id,
      properties: { title: "Kept", body: "device" },
    };
    const first = await send(body);
    expect(first.status, JSON.stringify(first.body)).toBe(201);
    const edited = await client.updateItem(id, {
      version: 1,
      properties: { body: "edited since" },
    });
    expect(edited.status, JSON.stringify(edited.error)).toBe(200);
    const untagged = await client.rawRequest(
      `/items/${id}/tags/conflicted-copy`,
      { method: "DELETE" },
    );
    expect(untagged.ok, JSON.stringify(untagged.error)).toBe(true);
    const link = await client.listItemEdges(id, { edge_type: "derived-from" });
    for (const edge of link.data.data) {
      const gone = await client.rawRequest(`/edges/${edge.id}`, {
        method: "DELETE",
      });
      expect(gone.ok, JSON.stringify(gone.error)).toBe(true);
    }

    const again = await send({
      ...body,
      properties: { title: "Other", body: "other" },
    });
    expect(again.status, JSON.stringify(again.body)).toBe(200);
    expect(again.body.acknowledged).toBe(true);
    expect(again.body.item).toMatchObject({
      id,
      version: 2,
      properties: { title: "Kept", body: "edited since" },
    });
    expect(await linksOf(id)).toEqual([]);
    // The witness that a fresh id is a new copy.
    const fresh = await send({ ...body, id: uuidv7() });
    expect(fresh.status, JSON.stringify(fresh.body)).toBe(201);
  });

  it("answers a repeat whose link the copy took with the copy, asking the id before the link", async () => {
    const original = await made({ title: "Linked original" }, {}, client);
    const vendor = `v-${randomUUID()}`;
    const id = uuidv7();
    const body = {
      type: linked,
      id,
      conflicted_copy_of: original.id,
      properties: { title: "Copy", vendor_id: vendor },
    };
    const first = await send(body);
    expect(first.status, JSON.stringify(first.body)).toBe(201);
    expect(first.body.item.properties.vendor_id).toBe(vendor);
    const again = await send(body);
    expect(again.status, JSON.stringify(again.body)).toBe(200);
    expect(again.body.acknowledged).toBe(true);
    // The witness: the link is taken, so another id is refused for it.
    const elsewhere = await send({ ...body, id: uuidv7() });
    expect(elsewhere.status).toBe(409);
    expect(code(elsewhere)).toBe("link_taken");
  });

  it("answers id_reused for an id another item holds, one tagged conflicted-copy with a derived-from edge to the original and a copy asked for of another original included, and names nothing of an item the key may not read", async () => {
    const original = await made({ title: "Original" });
    const posing = await made(
      { title: "Posing" },
      { id: uuidv7(), tags: ["conflicted-copy"] },
    );
    const edge = await client.createEdge({
      from_id: posing.id,
      to_id: original.id,
      edge_type: "derived-from",
    });
    expect(edge.ok, JSON.stringify(edge.error)).toBe(true);
    trackEdge(ctx, edge.data.edge.id);
    const ask = (id: string, as = client) =>
      send(
        {
          type: "core.note",
          id,
          conflicted_copy_of: original.id,
          properties: { title: "Copy" },
        },
        as,
      );
    const posed = await ask(posing.id);
    expect(posed.status).toBe(409);
    expect(code(posed)).toBe("id_reused");
    expect(posed.body.error.details.existing_id).toBe(posing.id);

    const elsewhere = await made({ title: "Another original" });
    const theirs = uuidv7();
    const copied = await send({
      type: "core.note",
      id: theirs,
      conflicted_copy_of: elsewhere.id,
      properties: { title: "A copy of another" },
    });
    expect(copied.status, JSON.stringify(copied.body)).toBe(201);
    const crossed = await ask(theirs);
    expect(crossed.status).toBe(409);
    expect(code(crossed)).toBe("id_reused");

    const hidden = await made(
      { title: "Hidden" },
      { type: other, id: uuidv7() },
    );
    const narrow = await keyWith("narrow", { "core.note": "write" });
    const unread = await ask(hidden.id, narrow);
    expect(unread.status).toBe(409);
    expect(code(unread)).toBe("id_reused");
    expect(JSON.stringify(unread.body)).not.toContain(other);
    expect(JSON.stringify(unread.body)).not.toContain("Hidden");
    // The witness: the same key gets a copy under a free id.
    const free = await ask(uuidv7(), narrow);
    expect(free.status, JSON.stringify(free.body)).toBe(201);
  });

  it("answers item_not_found for an original that is missing or the key may not read, before it judges the type, the right to write it, the id or the properties", async () => {
    const hidden = await made({ title: "Hidden original" }, { type: other });
    const taken = await made({ title: "Holds the id" });
    const narrow = await keyWith("order", { "core.note": "read" });
    for (const original of [uuidv7(), hidden.id]) {
      const asked = await send(
        {
          type: "user.no-such-type",
          id: taken.id,
          conflicted_copy_of: original,
          properties: { undeclared: 1 },
        },
        narrow,
      );
      expect(asked.status, original).toBe(404);
      expect(code(asked)).toBe("item_not_found");
    }
    // The witness: a readable original takes the request on to the type.
    const readable = await made({ title: "Readable" });
    const judged = await send(
      {
        type: "core.note",
        id: taken.id,
        conflicted_copy_of: readable.id,
        properties: { title: "Copy" },
      },
      narrow,
    );
    expect(judged.status).toBe(403);
    expect(code(judged)).toBe("type_not_permitted");
  });

  it("refuses a request naming what a copy takes from its original with 400 validation_error naming the first, and writes nothing", async () => {
    const original = await made({ title: "Original" });
    for (const [field, value] of [
      ["source", ctx.source],
      ["source_id", "key"],
      ["version", 1],
      ["mode", "create_only"],
      ["state", "active"],
      ["edges", {}],
    ] as const) {
      const id = uuidv7();
      const asked = await send({
        type: "core.note",
        id,
        conflicted_copy_of: original.id,
        properties: { title: "Copy" },
        [field]: value,
        ...(field === "source" && { source_id: "also" }),
      });
      expect(asked.status, field).toBe(400);
      expect(code(asked)).toBe("validation_error");
      expect(asked.body.error.details.field).toBe(field);
      expect(await read(id)).toBeUndefined();
    }
  });

  it("keeps a link no item holds, leaves off the link the original holds, and refuses one another item holds link_taken, writing nothing", async () => {
    const vendor = `held-${randomUUID()}`;
    const original = await made(
      { title: "Linked", vendor_id: vendor },
      { type: linked },
    );
    const ask = (vendorId: string) =>
      send({
        type: linked,
        id: uuidv7(),
        conflicted_copy_of: original.id,
        properties: { title: "Copy", vendor_id: vendorId },
      });
    const free = `free-${randomUUID()}`;
    const kept = await ask(free);
    expect(kept.status, JSON.stringify(kept.body)).toBe(201);
    expect(kept.body.item.properties.vendor_id).toBe(free);

    const same = await ask(vendor);
    expect(same.status, JSON.stringify(same.body)).toBe(201);
    expect(same.body.item.properties.vendor_id).toBeUndefined();

    const holder = await made(
      { title: "Holder", vendor_id: `theirs-${randomUUID()}` },
      { type: linked },
    );
    const id = uuidv7();
    const taken = await send({
      type: linked,
      id,
      conflicted_copy_of: original.id,
      properties: { title: "Copy", vendor_id: holder.properties.vendor_id },
    });
    expect(taken.status).toBe(409);
    expect(code(taken)).toBe("link_taken");
    expect(taken.body.error.details.existing_id).toBe(holder.id);
    expect(await read(id)).toBeUndefined();
  });

  it("writes a copy of an original in the bin, linked to it", async () => {
    const original = await made({ title: "Binned" });
    const binned = await client.rawRequest(`/items/${original.id}`, {
      method: "DELETE",
    });
    expect(binned.ok, JSON.stringify(binned.error)).toBe(true);
    const id = uuidv7();
    const asked = await send({
      type: "core.note",
      id,
      conflicted_copy_of: original.id,
      properties: { title: "Copy of a binned note" },
    });
    expect(asked.status, JSON.stringify(asked.body)).toBe(201);
    expect(asked.body.item.state).toBe("active");
    expect(await linksOf(id)).toEqual([original.id]);
    expect((await read(original.id))?.state).toBe("trashed");
  });

  it("gives the copy the tags it names beside the original's and conflicted-copy", async () => {
    const original = await made({ title: "Tagged" }, { tags: ["theirs"] });
    const asked = await send({
      type: "core.note",
      id: uuidv7(),
      conflicted_copy_of: original.id,
      tags: ["mine", "theirs"],
      properties: { title: "Copy" },
    });
    expect(asked.status, JSON.stringify(asked.body)).toBe(201);
    expect(asked.body.metadata.tags).toEqual([
      "theirs",
      "mine",
      "conflicted-copy",
    ]);
    const left = await client.getItem(original.id);
    expect(left.data.metadata.tags).toEqual(["theirs"]);
  });

  it("writes a copy of another type than the original's, leaving off an edge whose type does not take the copy's type at its end", async () => {
    const original = await made({ title: "A note", body: "server" });
    const target = await made({ title: "Target" });
    const parent = await made({ title: "Parent" });
    for (const [edgeType, to] of [
      [noteOnly, target.id],
      ["references", parent.id],
    ] as const) {
      const edge = await client.createEdge({
        from_id: original.id,
        to_id: to,
        edge_type: edgeType,
      });
      expect(edge.ok, JSON.stringify(edge.error)).toBe(true);
      trackEdge(ctx, edge.data.edge.id);
    }
    const id = uuidv7();
    const asked = await send({
      type: other,
      id,
      conflicted_copy_of: original.id,
      properties: { title: "Held as another type", body: "device" },
    });
    expect(asked.status, JSON.stringify(asked.body)).toBe(201);
    expect(asked.body.item.type).toBe(other);
    const out = await client.listItemEdges(id);
    expect(out.ok, JSON.stringify(out.error)).toBe(true);
    const held = out.data.data.map((edge) => [edge.edge_type, edge.to_id]);
    expect(held).toContainEqual(["references", parent.id]);
    expect(held).toContainEqual(["derived-from", original.id]);
    expect(held).not.toContainEqual([noteOnly, target.id]);
    // The witness: a copy of the original's own type takes that edge.
    const same = await send({
      type: "core.note",
      id: uuidv7(),
      conflicted_copy_of: original.id,
      properties: { title: "Held as a note" },
    });
    expect(same.status, JSON.stringify(same.body)).toBe(201);
    const sameOut = await client.listItemEdges(same.body.item.id, {
      edge_type: noteOnly,
    });
    expect(sameOut.data.data.map((edge) => edge.to_id)).toEqual([target.id]);
  });

  it("judges the right to write the copy as giving the original the copy's type under its source: written by a key that may write the type under another source of its own, refused as that update is by a key that may not", async () => {
    const original = await made({ title: "Someone else's" });
    const writer = await keyWith("writer", { "core.note": "write" });
    const asked = await send(
      {
        type: "core.note",
        id: uuidv7(),
        conflicted_copy_of: original.id,
        properties: { title: "Copy" },
      },
      writer,
    );
    expect(asked.status, JSON.stringify(asked.body)).toBe(201);
    expect(asked.body.item.source).toBe(original.source);

    const reader = await keyWith("reader", {
      "core.note": "read",
      [other]: "write",
    });
    const update = await reader.updateItem(original.id, {
      version: original.version,
      properties: { title: "Changed" },
    });
    expect(update.status).toBe(403);
    const refused = await send(
      {
        type: "core.note",
        id: uuidv7(),
        conflicted_copy_of: original.id,
        properties: { title: "Copy" },
      },
      reader,
    );
    expect(refused.status).toBe(403);
    expect(code(refused)).toBe(update.error?.error.code);
    // A type the key may write is written, whatever the original's own type.
    const another = await send(
      {
        type: other,
        id: uuidv7(),
        conflicted_copy_of: original.id,
        properties: { title: "Copy" },
      },
      reader,
    );
    expect(another.status, JSON.stringify(another.body)).toBe(201);
  });

  it("answers a malformed body 400 before it asks for the original, whether that is missing or not", async () => {
    const readable = await made({ title: "Readable" });
    for (const original of [uuidv7(), readable.id]) {
      for (const body of [
        { type: "core.note", id: uuidv7(), properties: "x" },
        { id: uuidv7(), properties: { title: "Copy" } },
        { type: "core.note", id: "bad id!", properties: { title: "Copy" } },
      ]) {
        const asked = await send({ ...body, conflicted_copy_of: original });
        expect(asked.status, JSON.stringify(body)).toBe(400);
        expect(code(asked)).not.toBe("item_not_found");
      }
    }
    // The witness: a well-formed body for the missing original is answered 404.
    const missing = await send({
      type: "core.note",
      id: uuidv7(),
      conflicted_copy_of: uuidv7(),
      properties: { title: "Copy" },
    });
    expect(missing.status).toBe(404);
  });

  it("refuses a request for a copy that names no id 400 missing_required_field naming id, and writes nothing", async () => {
    const original = await made({ title: "Original" });
    const asked = await send({
      type: "core.note",
      conflicted_copy_of: original.id,
      properties: { title: "Copy" },
    });
    expect(asked.status, JSON.stringify(asked.body)).toBe(400);
    expect(code(asked)).toBe("missing_required_field");
    expect(asked.body.error.details.field).toBe("id");
    expect(await copiesOf(original.id)).toEqual([]);
    // The witness: the same request naming an id writes the copy.
    const named = await send({
      type: "core.note",
      id: uuidv7(),
      conflicted_copy_of: original.id,
      properties: { title: "Copy" },
    });
    expect(named.status, JSON.stringify(named.body)).toBe(201);
  });

  it("copies an original that holds 100 tags, and refuses only a request that adds a tag past the limit", async () => {
    const tags = Array.from({ length: 100 }, (_, index) => `held-${index}`);
    const original = await made({ title: "Full" }, { tags });
    const copied = await send({
      type: "core.note",
      id: uuidv7(),
      conflicted_copy_of: original.id,
      properties: { title: "Copy" },
    });
    expect(copied.status, JSON.stringify(copied.body)).toBe(201);
    expect(copied.body.metadata.tags).toEqual([...tags, "conflicted-copy"]);
    // A tag the copy already holds adds nothing.
    const held = await send({
      type: "core.note",
      id: uuidv7(),
      conflicted_copy_of: original.id,
      tags: ["held-3", "conflicted-copy"],
      properties: { title: "Copy" },
    });
    expect(held.status, JSON.stringify(held.body)).toBe(201);
    const id = uuidv7();
    const past = await send({
      type: "core.note",
      id,
      conflicted_copy_of: original.id,
      tags: ["one-more"],
      properties: { title: "Copy" },
    });
    expect(past.status, JSON.stringify(past.body)).toBe(400);
    expect(code(past)).toBe("validation_error");
    expect(await read(id)).toBeUndefined();
  });

  it("refuses a repeat from a key that has lost the right to write the type, as the first request would be", async () => {
    const original = await made({ title: "Original" });
    const keyed = await client.createKey({
      label: "repeat-lost",
      source: `${ctx.source}-repeat-lost`,
      type_permissions: { "core.note": "write" },
    });
    expect(keyed.status, JSON.stringify(keyed.error)).toBe(201);
    trackKey(ctx, keyed.data.id);
    const writer = new MarfaClient({
      baseUrl: apiUrl,
      apiKey: keyed.data.key!,
    });
    const body = {
      type: "core.note",
      id: uuidv7(),
      conflicted_copy_of: original.id,
      properties: { title: "Copy" },
    };
    const first = await send(body, writer);
    expect(first.status, JSON.stringify(first.body)).toBe(201);
    // The witness: while the key may write the type, the repeat is answered.
    const again = await send(body, writer);
    expect(again.status, JSON.stringify(again.body)).toBe(200);
    const lowered = await client.updateKey(keyed.data.id, {
      type_permissions: { "core.note": "read" },
    });
    expect(lowered.status, JSON.stringify(lowered.error)).toBe(200);
    const refused = await send(body, writer);
    expect(refused.status, JSON.stringify(refused.body)).toBe(403);
    expect(code(refused)).toBe("type_not_permitted");
    expect(refused.body.item).toBeUndefined();
  });

  it("replays a copy request under its Idempotency-Key with the answer it first gave", async () => {
    const original = await make();
    const key = `copy-${randomUUID()}`;
    const body = {
      type: "core.note",
      id: uuidv7(),
      conflicted_copy_of: original.id,
      properties: { title: "Copy" },
    };
    const first = await send(body, client, { "Idempotency-Key": key });
    expect(first.status, JSON.stringify(first.body)).toBe(201);
    const edited = await client.updateItem(body.id, {
      version: 1,
      properties: { title: "Edited" },
    });
    expect(edited.status).toBe(200);
    const replayed = await send(body, client, { "Idempotency-Key": key });
    expect(replayed.status).toBe(201);
    expect(replayed.body.item).toEqual(first.body.item);

    async function make() {
      return made({ title: "Replayed original" });
    }
  });
});
