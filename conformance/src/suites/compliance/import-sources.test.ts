import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { randomUUID } from "node:crypto";
import { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import {
  cleanup,
  createTestContext,
  trackItem,
  trackKey,
} from "../../utils/setup.js";
import { createNote, createTask } from "../../generators/items.js";
import { expectMatchesSchema } from "../../utils/openapi.js";

/**
 * An `import:` source belongs to no credential: any key that may write an
 * item's type may name one, so two machines importing one export land on
 * one item without a claim (`items/source-import`).
 */

let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;

beforeAll(async () => {
  ({ ctx, client, apiUrl } = await createTestContext(
    "compliance",
    "import-sources",
  ));
});

afterAll(async () => {
  await cleanup(ctx);
});

let counter = 0;

async function keyWith(
  types: Record<string, string>,
): Promise<{ client: MarfaClient; source: string }> {
  counter += 1;
  const source = `${ctx.source}-key-${counter}`;
  const made = await client.createKey({
    label: `import-sources-${counter}`,
    source,
    type_permissions: types,
  });
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  trackKey(ctx, made.data.id);
  return {
    client: new MarfaClient({ baseUrl: apiUrl, apiKey: made.data.key }),
    source,
  };
}

/** An import source unique to one run of one test. */
const importSource = (): string =>
  `import:${ctx.runId}.${randomUUID().slice(0, 8)}`;

describe("a write naming an import source", () => {
  it("lands one import source written by two keys on one item, with no claim", async () => {
    const first = await keyWith({ "core.note": "write" });
    const second = await keyWith({ "core.note": "write" });
    const source = importSource();
    const sourceId = randomUUID();

    const created = await first.client.createItem(
      createNote({
        source,
        source_id: sourceId,
        properties: { title: "imported", body: "first machine" },
      }),
    );
    expect(created.status, JSON.stringify(created.error)).toBe(201);
    trackItem(ctx, created.data.item.id);
    expect(created.data.item.source).toBe(source);

    const upserted = await second.client.createItem(
      createNote({
        source,
        source_id: sourceId,
        properties: { title: "imported", body: "second machine" },
      }),
    );
    expect(upserted.status, JSON.stringify(upserted.error)).toBe(200);
    expect(upserted.data.item.id).toBe(created.data.item.id);
    expect(upserted.data.item.source).toBe(source);
    expect(upserted.data.item.properties.body).toBe("second machine");

    const bulk = await second.client.bulkItems({
      items: [
        {
          type: "core.note",
          properties: { title: "imported", body: "bulk" },
          source,
          source_id: sourceId,
        },
      ],
      mode: "upsert",
    });
    expect(bulk.status, JSON.stringify(bulk.error)).toBe(200);
    expect(bulk.data.results[0]).toMatchObject({
      id: created.data.item.id,
      outcome: "updated",
    });

    // The witness: the same source_id under the key's own source is another
    // natural key, so what joined the writes above is the import source.
    const apart = await second.client.createItem(
      createNote({ source_id: sourceId }),
    );
    expect(apart.status, JSON.stringify(apart.error)).toBe(201);
    trackItem(ctx, apart.data.item.id);
    expect(apart.data.item.source).toBe(second.source);
    expect(apart.data.item.id).not.toBe(created.data.item.id);
  });

  it("refuses an import source to a key that may not write the entry's type", async () => {
    const reader = await keyWith({ "core.note": "read", "core.task": "write" });
    const source = importSource();
    const refused = await reader.client.createItem(
      createNote({ source, source_id: randomUUID() }),
    );
    expect(refused.status).toBe(403);
    expect(refused.error?.error.code).toBe("type_not_permitted");

    const bulk = await reader.client.bulkItems({
      items: [
        {
          type: "core.note",
          properties: { title: "imported" },
          source,
          source_id: randomUUID(),
        },
      ],
      atomic: false,
    });
    expect(bulk.status, JSON.stringify(bulk.error)).toBe(200);
    expect(bulk.data.results[0]?.outcome).toBe("errored");
    expect(bulk.data.results[0]?.error?.code).toBe("type_not_permitted");

    // The witness: the same key names the same import source for a type it
    // may write.
    const task = await reader.client.createItem(
      createTask({ source, source_id: randomUUID() }),
    );
    expect(task.status, JSON.stringify(task.error)).toBe(201);
    trackItem(ctx, task.data.item.id);
    expect(task.data.item.source).toBe(source);
  });

  it("refuses an import source name outside its grammar, naming source", async () => {
    const writer = await keyWith({ "core.note": "write" });
    for (const source of [
      "import:",
      "import:Notes",
      "Import:notes",
      "IMPORT:notes",
      "import:has space",
      "import:a/b",
      "import:notes:2026",
      `import:${"a".repeat(65)}`,
    ]) {
      const refused = await writer.client.createItem(
        createNote({ source, source_id: randomUUID() }),
      );
      expect(refused.status, source).toBe(400);
      expect(refused.error?.error.code, source).toBe("validation_error");
      expect(refused.error?.error.details?.field, source).toBe("source");
      await expectMatchesSchema("POST", "/items", 400, refused.error);

      const bulk = await writer.client.bulkItems({
        items: [
          {
            type: "core.note",
            properties: { title: "imported" },
            source,
            source_id: randomUUID(),
          },
        ],
        atomic: false,
      });
      expect(bulk.status, JSON.stringify(bulk.error)).toBe(200);
      expect(bulk.data.results[0]?.outcome, source).toBe("errored");
      expect(bulk.data.results[0]?.error?.code, source).toBe(
        "validation_error",
      );
    }

    // The witness: the longest name the grammar takes, of every character
    // it allows, lands.
    const longest = `import:${"a-b_c.9".repeat(9)}a`;
    expect(longest.length - "import:".length).toBe(64);
    const landed = await writer.client.createItem(
      createNote({ source: longest, source_id: randomUUID() }),
    );
    expect(landed.status, JSON.stringify(landed.error)).toBe(201);
    trackItem(ctx, landed.data.item.id);
    expect(landed.data.item.source).toBe(longest);
  });

  it("tells a key that may not read an import source's item only that its natural key is taken", async () => {
    const writer = await keyWith({ "core.note": "write" });
    const stranger = await keyWith({ "core.task": "write" });
    const source = importSource();
    const sourceId = randomUUID();
    const created = await writer.client.createItem(
      createNote({
        source,
        source_id: sourceId,
        properties: { title: "imported", body: "kept from the stranger" },
      }),
    );
    expect(created.status, JSON.stringify(created.error)).toBe(201);
    trackItem(ctx, created.data.item.id);

    const refused = await stranger.client.createItem(
      createTask({ source, source_id: sourceId }),
    );
    expect(refused.status).toBe(403);
    expect(refused.error?.error.code).toBe("type_not_permitted");
    expect(JSON.stringify(refused.error)).not.toContain(created.data.item.id);
    expect(JSON.stringify(refused.error)).not.toContain(
      "kept from the stranger",
    );

    const read = await stranger.client.getItem(created.data.item.id);
    expect(read.status).toBe(404);
    expect(read.error?.error.code).toBe("item_not_found");

    // The witness: the same task under a source_id nothing holds lands, so
    // the refusal is the natural key's.
    const fresh = await stranger.client.createItem(
      createTask({ source, source_id: randomUUID() }),
    );
    expect(fresh.status, JSON.stringify(fresh.error)).toBe(201);
    trackItem(ctx, fresh.data.item.id);
  });
});
