import { randomUUID } from "node:crypto";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { MarfaItem, TestContext, TypeSchema } from "../../client/types.js";
import { callTool, connectMcp } from "../../utils/mcp.js";
import {
  cleanup,
  createTestContext,
  trackItem,
  trackKey,
} from "../../utils/setup.js";

interface Resolved {
  item: MarfaItem;
  conflict_resolution?: {
    fields: string[];
    strategy: Record<string, string>;
    conflicted_copy_id?: string;
  };
}

interface Move {
  type?: string;
  properties?: Record<string, unknown>;
  clear_properties?: string[];
}

let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;
let apiKey: string;

beforeAll(async () => {
  ({ ctx, client, apiUrl, apiKey } = await createTestContext(
    "sync",
    "late-edit",
  ));
});

afterAll(async () => {
  await cleanup(ctx);
});

const TEXT_MOVED: Move = {
  properties: { description: "moved words" },
  clear_properties: ["body"],
};

async function made(
  type = "core.note",
  properties: Record<string, unknown> = {
    title: "dinner",
    body: "first words",
  },
): Promise<MarfaItem> {
  const created = await client.createItem({
    type,
    source: ctx.source,
    source_id: `late-${randomUUID()}`,
    properties,
  });
  expect(created.status, JSON.stringify(created.error)).toBe(201);
  trackItem(ctx, created.data.item.id);
  return created.data.item;
}

async function patch(
  item: { id: string },
  body: Record<string, unknown>,
  { query = "", as = client, key = randomUUID() as string } = {},
) {
  const answer = await as.rawRequest<Resolved>(`/items/${item.id}${query}`, {
    method: "PATCH",
    headers: { "Idempotency-Key": key },
    body,
  });
  const copy = answer.data?.conflict_resolution?.conflicted_copy_id;
  if (copy !== undefined) trackItem(ctx, copy);
  return answer;
}

async function moved(
  item: MarfaItem,
  { type = "core.event", ...rest }: Move = {},
): Promise<MarfaItem> {
  const answer = await patch(item, {
    version: item.version,
    type,
    retype: true,
    ...rest,
  });
  expect(answer.status, JSON.stringify(answer.error)).toBe(200);
  return answer.data.item;
}

const AUTO = { query: "?conflict=auto" };

async function held(id: string): Promise<MarfaItem> {
  const read = await client.getItem(id);
  expect(read.status, JSON.stringify(read.error)).toBe(200);
  return read.data.item;
}

async function refusedNaming(
  item: MarfaItem,
  body: Record<string, unknown>,
  fields: string[],
  options: Parameters<typeof patch>[2] = {},
): Promise<void> {
  const before = await held(item.id);
  const refused = await patch(
    item,
    { version: item.version, ...body },
    options,
  );
  expect(refused.status, JSON.stringify(refused.data)).toBe(409);
  const error = refused.error as unknown as {
    error: { code: string };
    conflicting_fields: string[];
  };
  expect(error.error.code).toBe("version_conflict");
  expect(error.conflicting_fields).toEqual(fields);
  expect(await held(item.id)).toEqual(before);
  const copies = await client.listItemBackrefs(item.id, {
    edge_type: "derived-from",
  });
  expect(copies.data.data).toEqual([]);
}

async function keptIn(
  answer: Awaited<ReturnType<typeof patch>>,
): Promise<MarfaItem> {
  expect(answer.status, JSON.stringify(answer.error)).toBe(200);
  const copy = answer.data.conflict_resolution?.conflicted_copy_id;
  expect(copy, "no conflicted copy was written").toBeTruthy();
  return held(copy!);
}

describe("an edit of text sent after the item moved to a type without the field", () => {
  it("is refused naming the field, whether the text was left in it or moved out of it", async () => {
    for (const move of [{}, TEXT_MOVED]) {
      const note = await made();
      await moved(note, move);
      await refusedNaming(note, { properties: { body: "late words" } }, [
        "body",
      ]);
    }

    // The witness: the same edit lands where the new type declares the field.
    const note = await made();
    await moved(note, { type: "core.task" });
    const landed = await patch(note, {
      version: note.version,
      properties: { body: "late words" },
    });
    expect(landed.status, JSON.stringify(landed.error)).toBe(200);
    expect(landed.data.item.type).toBe("core.task");
    expect(landed.data.item.properties.body).toBe("late words");
  });

  it("goes to a conflicted copy of the earlier type under conflict=auto, and leaves the item's own text", async () => {
    for (const move of [{}, TEXT_MOVED]) {
      const note = await made();
      const event = await moved(note, move);
      const answer = await patch(
        note,
        { version: note.version, properties: { body: "late words" } },
        AUTO,
      );
      const copy = await keptIn(answer);
      expect(answer.data.conflict_resolution).toMatchObject({
        fields: ["body"],
        strategy: { body: "keep_both_copies" },
      });
      expect(answer.data.item.type).toBe("core.event");
      expect(answer.data.item.properties).toEqual(event.properties);
      expect(copy.type).toBe("core.note");
      expect(copy.properties).toEqual({ title: "dinner", body: "late words" });

      const detail = await client.getItem(copy.id);
      expect(detail.data.metadata.tags).toEqual(["conflicted-copy"]);
      const links = await client.listItemEdges(copy.id, {
        edge_type: "derived-from",
      });
      expect(links.data.data.map((edge) => edge.to_id)).toEqual([note.id]);
    }
  });

  it("lands the write's other changes on the item, and gives the copy all of them", async () => {
    const note = await made();
    await moved(note, TEXT_MOVED);
    const answer = await patch(
      note,
      {
        version: note.version,
        properties: { title: "late title", body: "late words" },
      },
      AUTO,
    );
    const copy = await keptIn(answer);
    expect(answer.data.item.properties).toEqual({
      title: "late title",
      description: "moved words",
    });
    expect(copy.properties).toEqual({
      title: "late title",
      body: "late words",
    });
  });

  it("keeps the text apart whatever the earlier type's policy says", async () => {
    const highlight = await made("core.highlight", { text: "a passage" });
    const type = await client.getType("core.highlight");
    expect(type.data.merge_policy?.fields).not.toHaveProperty("text");
    await moved(highlight, { type: "core.note" });
    const copy = await keptIn(
      await patch(
        highlight,
        { version: highlight.version, properties: { text: "late passage" } },
        AUTO,
      ),
    );
    expect(copy.type).toBe("core.highlight");
    expect(copy.properties.text).toBe("late passage");
  });

  it("is kept apart when the write replaces every property, with the clears the write makes on the copy", async () => {
    const note = await made("core.note", {
      title: "dinner",
      body: "first words",
      notes: "bring wine",
    });
    const event = await moved(note);
    const replace = {
      properties_mode: "replace",
      properties: { title: "dinner", body: "late words" },
    };
    await refusedNaming(note, replace, ["body"]);
    const answer = await patch(
      note,
      { version: note.version, ...replace },
      AUTO,
    );
    const copy = await keptIn(answer);
    expect(copy.properties).toEqual({ title: "dinner", body: "late words" });
    const { notes: _cleared, ...left } = event.properties;
    expect(answer.data.item.properties).toEqual(left);
  });

  it("merges a write that empties the text, since it hides no words", async () => {
    const own = { type: "core.event", retype: true, ...TEXT_MOVED };
    for (const [write, properties] of [
      [{ clear_properties: ["body"] }, { title: "dinner" }],
      [{ properties: { body: "" } }, { title: "dinner", body: "" }],
      [own, { title: "dinner", description: "moved words" }],
    ] as const) {
      for (const options of [{}, AUTO]) {
        const note = await made();
        await moved(note);
        const merged = await patch(
          note,
          { version: note.version, ...write },
          options,
        );
        const at = JSON.stringify([write, options, merged.error]);
        expect(merged.status, at).toBe(200);
        expect(merged.data.conflict_resolution, at).toBeUndefined();
        expect(merged.data.item.type, at).toBe("core.event");
        expect(merged.data.item.properties, at).toEqual(properties);
      }
    }
  });

  it("names one copy however often the same write is sent", async () => {
    const note = await made();
    await moved(note);
    const send = (key: string) =>
      patch(
        note,
        { version: note.version, properties: { body: "late words" } },
        { ...AUTO, key },
      );
    const key = randomUUID();
    const first = await keptIn(await send(key));
    const again = await keptIn(await send(key));
    expect(again.id).toBe(first.id);

    // The witness: another write makes a copy of its own.
    const other = await keptIn(await send(randomUUID()));
    expect(other.id).not.toBe(first.id);
  });

  it("is judged by the type the item holds now, after a move away and back", async () => {
    const note = await made();
    const back = await moved(await moved(note), { type: "core.note" });
    expect(back.version).toBe(3);
    const landed = await patch(note, {
      version: note.version,
      properties: { body: "late words" },
    });
    expect(landed.status, JSON.stringify(landed.error)).toBe(200);
    expect(landed.data.item.properties.body).toBe("late words");

    const twice = await made();
    await moved(await moved(twice, { type: "core.task" }));
    const copy = await keptIn(
      await patch(
        twice,
        { version: twice.version, properties: { body: "late words" } },
        AUTO,
      ),
    );
    expect(copy.type).toBe("core.note");
  });
});

describe("the other operations that take a version", () => {
  it("refuses the text from a create by natural key and from a bulk entry, and lands neither", async () => {
    const note = await made();
    const event = await moved(note);
    const late = {
      type: "core.event",
      source: ctx.source,
      source_id: note.source_id!,
      version: note.version,
      properties: { body: "late words" },
    };
    const create = await client.createItem(late);
    expect(create.status).toBe(409);
    expect(create.error?.error.code).toBe("version_conflict");

    const bulk = await client.bulkItems({ atomic: false, items: [late] });
    expect(bulk.data.results[0]?.outcome).toBe("errored");
    expect(bulk.data.results[0]?.error?.code).toBe("version_conflict");
    expect(await held(note.id)).toEqual(event);

    // The witness: the same entry at the version the item is at lands.
    const current = await client.bulkItems({
      atomic: false,
      items: [{ ...late, version: event.version }],
    });
    expect(current.data.results[0]?.outcome).toBe("updated");
    expect((await held(note.id)).properties.body).toBe("late words");
  });

  it("names the text among the fields that conflict to a stale marfa_update", async () => {
    const note = await made();
    await moved(note);
    const mcp = await connectMcp(apiUrl, apiKey);
    try {
      const answer = await callTool(mcp, "marfa_update", {
        id: note.id,
        version: note.version,
        properties: { body: "late words" },
      });
      expect(answer.isError).toBe(true);
      const { error } = answer.body as {
        error: { code: string; conflicting_fields: string[] };
      };
      expect(error.code).toBe("version_conflict");
      expect(error.conflicting_fields).toEqual(["body"]);
      const emptied = await callTool(mcp, "marfa_update", {
        id: note.id,
        version: note.version,
        clear_properties: ["body"],
      });
      expect(emptied.isError).toBe(true);
      expect(emptied.body).toMatchObject({ error: { conflicting_fields: [] } });
    } finally {
      await mcp.close();
    }
  });
});

describe("a late edit that names no text its item left behind", () => {
  it("lands a value that is not text, though the item's type does not declare it", async () => {
    const event = await made("core.event", {
      title: "dinner",
      start_at: "2026-03-01T18:00:00Z",
    });
    const note = await moved(event, { type: "core.note" });
    expect(note.properties.start_at).toBeTruthy();
    const landed = await patch(
      event,
      {
        version: event.version,
        properties: { start_at: "2026-03-01T19:00:00Z" },
      },
      AUTO,
    );
    expect(landed.status, JSON.stringify(landed.error)).toBe(200);
    expect(landed.data.conflict_resolution).toBeUndefined();
    expect(landed.data.item.properties.start_at).toBe("2026-03-01T19:00:00Z");
  });

  it("lands text named at the version the item is at, and echoed text changes nothing", async () => {
    const note = await made();
    const event = await moved(note);
    const echoed = await patch(note, {
      version: note.version,
      properties: { title: "late title", body: "first words" },
    });
    expect(echoed.status, JSON.stringify(echoed.error)).toBe(200);
    expect(echoed.data.item.properties).toEqual({
      ...event.properties,
      title: "late title",
    });
    const landed = await patch(note, {
      version: echoed.data.item.version,
      properties: { body: "meant words" },
    });
    expect(landed.status, JSON.stringify(landed.error)).toBe(200);
    expect(landed.data.item.properties.body).toBe("meant words");
  });
});

describe("text that no copy of the earlier type can hold", () => {
  const late = { properties: { body: "late words" } };

  it("is refused under conflict=auto to a credential that may only read the earlier type", async () => {
    const note = await made();
    await moved(note);
    const minted = await new MarfaClient({
      baseUrl: apiUrl,
      apiKey: process.env.MARFA_API_KEY!,
    }).createKey({
      label: `${ctx.source}-reads-notes`,
      source: `${ctx.source}-reads-notes`,
      type_permissions: { "core.note": "read", "core.event": "write" },
      default_tier: "library",
    });
    expect(minted.status, JSON.stringify(minted.error)).toBe(201);
    trackKey(ctx, minted.data.id);
    const as = new MarfaClient({ baseUrl: apiUrl, apiKey: minted.data.key });
    await refusedNaming(note, late, ["body"], { ...AUTO, as });

    // The witness: the credential may write the item it now is.
    const landed = await patch(
      note,
      { version: note.version, properties: { title: "late title" } },
      { ...AUTO, as },
    );
    expect(landed.status, JSON.stringify(landed.error)).toBe(200);
  });

  it("is refused under conflict=auto where the earlier type is gone, for any field the item's type does not declare", async () => {
    const id = `user.late${randomUUID().slice(0, 8)}`;
    const registered = await client.registerType({
      id,
      fields: { memo: { type: "string" }, count: { type: "integer" } },
    });
    expect(registered.ok, JSON.stringify(registered.error)).toBe(true);
    const memo = await made(id, { memo: "first words", count: 1 });
    await moved(memo, { type: "core.event", properties: { title: "dinner" } });

    // The witness: while the type is registered, a copy holds the text.
    const copy = await keptIn(
      await patch(
        memo,
        { version: memo.version, properties: { memo: "late words" } },
        AUTO,
      ),
    );
    expect((await client.deleteItem(copy.id)).ok).toBe(true);
    const purged = await client.rawRequest(`/items/${copy.id}/purge`, {
      method: "POST",
    });
    expect(purged.ok, JSON.stringify(purged.error)).toBe(true);

    const gone = await client.deleteType(id);
    expect(gone.ok, JSON.stringify(gone.error)).toBe(true);
    await refusedNaming(
      memo,
      { properties: { memo: "late words", count: 2 } },
      ["count", "memo"],
      AUTO,
    );
  });

  it("is refused under conflict=auto where the earlier type refuses the copy", async () => {
    const id = `user.late${randomUUID().slice(0, 8)}`;
    const declared = (required: boolean): TypeSchema => ({
      id,
      fields: {
        memo: { type: "string" },
        due: { type: "string", required },
      },
    });
    const registered = await client.registerType(declared(false));
    expect(registered.ok, JSON.stringify(registered.error)).toBe(true);
    const memo = await made(id, { memo: "first words" });
    await moved(memo, { type: "core.event", properties: { title: "dinner" } });
    const replaced = await client.replaceType(id, declared(true), true);
    expect(replaced.ok, JSON.stringify(replaced.error)).toBe(true);
    await refusedNaming(
      memo,
      { properties: { memo: "late words" } },
      ["memo"],
      AUTO,
    );
    const kept = await keptIn(
      await patch(
        memo,
        {
          version: memo.version,
          properties: { memo: "late words", due: "soon" },
        },
        AUTO,
      ),
    );
    expect(kept.properties).toEqual({ memo: "late words", due: "soon" });
  });

  it("is refused under conflict=auto where the copy would lose a change to its link", async () => {
    const id = `user.late${randomUUID().slice(0, 8)}`;
    const registered = await client.registerType({
      id,
      fields: { memo: { type: "string" }, address: { type: "string" } },
      link_field: "address",
    });
    expect(registered.ok, JSON.stringify(registered.error)).toBe(true);
    const address = `late:${randomUUID()}`;
    const memo = await made(id, { memo: "first words", address });
    await moved(memo, { type: "core.event", properties: { title: "dinner" } });
    await refusedNaming(
      memo,
      { properties: { memo: "late words", address: `${address}/2` } },
      ["address", "memo"],
      AUTO,
    );

    // The witness: a copy that loses no change to the link is written.
    const kept = await keptIn(
      await patch(
        memo,
        { version: memo.version, properties: { memo: "late words" } },
        AUTO,
      ),
    );
    expect(kept.properties).toEqual({ memo: "late words" });
  });
});
