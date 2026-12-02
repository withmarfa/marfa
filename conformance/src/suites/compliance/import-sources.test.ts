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
import {
  approvedApp,
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { withInstanceDatabase } from "../../utils/instance-database.js";

/**
 * An `import:<type>/<name>` source belongs to no credential: any key or app
 * that may write the type may name one, so two machines importing one export
 * land on one item without a claim (`items/source-import`).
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

/** An import source of `type`, unique to one run of one test. */
const importSource = (type = "core.note"): string =>
  `import:${type}/${ctx.runId.toLowerCase()}.${randomUUID().slice(0, 8)}`;

function bulkEntry(type: string, source: string, sourceId = randomUUID()) {
  return {
    type,
    properties: { title: "imported" },
    source,
    source_id: sourceId,
  };
}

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
      items: [bulkEntry("core.note", source)],
      atomic: false,
    });
    expect(bulk.status, JSON.stringify(bulk.error)).toBe(200);
    expect(bulk.data.results[0]?.outcome).toBe("errored");
    expect(bulk.data.results[0]?.error?.code).toBe("type_not_permitted");

    // The witness: the same key names an import source of a type it may
    // write.
    const taskSource = importSource("core.task");
    const task = await reader.client.createItem(
      createTask({ source: taskSource, source_id: randomUUID() }),
    );
    expect(task.status, JSON.stringify(task.error)).toBe(201);
    trackItem(ctx, task.data.item.id);
    expect(task.data.item.source).toBe(taskSource);
  });

  it("refuses an import source name outside its grammar, naming source", async () => {
    const writer = await keyWith({ "core.note": "write" });
    for (const source of [
      "import:",
      "import:notes",
      "import:core.note",
      "import:core.note/",
      "import:/notes",
      "import:core/notes",
      "import:Core.note/notes",
      "import:core.note/Notes",
      "Import:core.note/notes",
      "IMPORT:core.note/notes",
      "import:core.note/has space",
      "import:core.note/a/b",
      "import:core.note/notes:2026",
      `import:core.note/${"a".repeat(65)}`,
    ]) {
      const refused = await writer.client.createItem(
        createNote({ source, source_id: randomUUID() }),
      );
      expect(refused.status, source).toBe(400);
      expect(refused.error?.error.code, source).toBe("validation_error");
      expect(refused.error?.error.details?.field, source).toBe("source");
      await expectMatchesSchema("POST", "/items", 400, refused.error);

      const bulk = await writer.client.bulkItems({
        items: [bulkEntry("core.note", source)],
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
    const longest = `import:core.note/${"a-b_c.9".repeat(9)}a`;
    expect(longest.length - "import:core.note/".length).toBe(64);
    const landed = await writer.client.createItem(
      createNote({ source: longest, source_id: randomUUID() }),
    );
    expect(landed.status, JSON.stringify(landed.error)).toBe(201);
    trackItem(ctx, landed.data.item.id);
    expect(landed.data.item.source).toBe(longest);
  });

  it("refuses an import source bound to another type, a type under it included, naming source", async () => {
    const parent = `user.import-parent-${ctx.runId.toLowerCase()}`;
    const child = `${parent}.child`;
    for (const body of [
      { id: parent, fields: { title: { type: "string" } } },
      { id: child, parent, fields: { extra: { type: "string" } } },
    ]) {
      const registered = await client.registerType(body as never);
      expect(registered.status, JSON.stringify(registered.error)).toBe(201);
    }
    const writer = await keyWith({
      "core.note": "write",
      "core.task": "write",
      [parent]: "write",
      [child]: "write",
    });

    const noteSource = importSource();
    const noteSourceId = randomUUID();
    const note = await writer.client.createItem(
      createNote({ source: noteSource, source_id: noteSourceId }),
    );
    expect(note.status, JSON.stringify(note.error)).toBe(201);
    trackItem(ctx, note.data.item.id);

    for (const [type, source, sourceId] of [
      ["core.task", noteSource, noteSourceId],
      ["core.task", noteSource, randomUUID()],
      [child, importSource(parent), randomUUID()],
      [parent, importSource(child), randomUUID()],
    ] as const) {
      const refused = await writer.client.createItem({
        type,
        properties: { title: "bound elsewhere" },
        source,
        source_id: sourceId,
      });
      expect(refused.status, `${type} ${source}`).toBe(400);
      expect(refused.error?.error.code).toBe("validation_error");
      expect(refused.error?.error.details?.field).toBe("source");
      expect(JSON.stringify(refused.error)).not.toContain(note.data.item.id);

      const bulk = await writer.client.bulkItems({
        items: [bulkEntry(type, source, sourceId)],
        atomic: false,
      });
      expect(bulk.status, JSON.stringify(bulk.error)).toBe(200);
      expect(bulk.data.results[0]?.outcome, `${type} ${source}`).toBe(
        "errored",
      );
      expect(bulk.data.results[0]?.error?.code).toBe("validation_error");
    }

    // The witness: each type takes an import source bound to itself.
    for (const type of ["core.task", parent, child]) {
      const source = importSource(type);
      const landed = await writer.client.createItem({
        type,
        properties: { title: "bound here" },
        source,
        source_id: randomUUID(),
      });
      expect(landed.status, JSON.stringify(landed.error)).toBe(201);
      trackItem(ctx, landed.data.item.id);
      expect(landed.data.item.source).toBe(source);
    }
  });

  it("refuses to move an item under an import source to another type, naming source", async () => {
    const writer = await keyWith({
      "core.note": "write",
      "core.bookmark": "write",
    });
    const imported = await writer.client.createItem(
      createNote({ source: importSource(), source_id: randomUUID() }),
    );
    expect(imported.status, JSON.stringify(imported.error)).toBe(201);
    trackItem(ctx, imported.data.item.id);
    const moved = {
      type: "core.bookmark",
      retype: true,
      properties: { url: "https://example.com/imported" },
    };

    const refused = await writer.client.updateItem(imported.data.item.id, {
      ...moved,
      version: imported.data.item.version,
    });
    expect(refused.status).toBe(400);
    expect(refused.error?.error.code).toBe("validation_error");
    expect(refused.error?.error.details?.field).toBe("source");

    const bulk = await writer.client.bulkItems({
      items: [
        {
          id: imported.data.item.id,
          type: "core.bookmark",
          properties: moved.properties,
        },
      ],
      retype: true,
      atomic: false,
    });
    expect(bulk.status, JSON.stringify(bulk.error)).toBe(200);
    expect(bulk.data.results[0]?.outcome).toBe("errored");
    expect(bulk.data.results[0]?.error?.code).toBe("validation_error");
    const kept = await writer.client.getItem(imported.data.item.id);
    expect(kept.data.item.type).toBe("core.note");

    // The witness: the same move of a note under the key's own source lands.
    const own = await writer.client.createItem(createNote({}));
    expect(own.status, JSON.stringify(own.error)).toBe(201);
    trackItem(ctx, own.data.item.id);
    const landed = await writer.client.updateItem(own.data.item.id, {
      ...moved,
      version: own.data.item.version,
    });
    expect(landed.status, JSON.stringify(landed.error)).toBe(200);
    expect(landed.data.item.type).toBe("core.bookmark");
  });

  it("refuses to move a natural key or settle a tombstone under an import source, which no credential owns", async () => {
    const writer = await keyWith({ "core.note": "write" });
    const source = importSource();
    const imported = await writer.client.createItem(
      createNote({ source, source_id: randomUUID() }),
    );
    expect(imported.status, JSON.stringify(imported.error)).toBe(201);
    trackItem(ctx, imported.data.item.id);
    const id = imported.data.item.id;

    const patched = await writer.client.updateItem(id, {
      source_id: randomUUID(),
      version: imported.data.item.version,
    });
    expect(patched.status).toBe(403);
    expect(patched.error?.error.code).toBe("forbidden");
    expect(patched.error?.error.details?.source).toBe(source);

    const bulk = await writer.client.bulkItems({
      items: [{ id, type: "core.note", source_id: randomUUID() }],
      atomic: false,
    });
    expect(bulk.status, JSON.stringify(bulk.error)).toBe(200);
    expect(bulk.data.results[0]?.outcome).toBe("errored");
    expect(bulk.data.results[0]?.error?.code).toBe("forbidden");
    expect(bulk.data.results[0]?.error?.details?.source).toBe(source);

    const later = new Date(Date.now() + 3_600_000).toISOString();
    const settled = await writer.client.settleTombstones({
      type: "core.note",
      source,
      source_ids: [imported.data.item.source_id ?? ""],
      settled_at: later,
    });
    expect(settled.status).toBe(403);
    expect(settled.error?.error.code).toBe("forbidden");
    expect(settled.error?.error.details?.source).toBe(source);

    // The witness: the same key changes the item by its id, and settles
    // under its own source.
    const changed = await writer.client.updateItem(id, {
      properties: { body: "changed by id" },
      version: imported.data.item.version,
    });
    expect(changed.status, JSON.stringify(changed.error)).toBe(200);
    expect(changed.data.item.source_id).toBe(imported.data.item.source_id);
    const own = await writer.client.settleTombstones({
      type: "core.note",
      source: writer.source,
      source_ids: [randomUUID()],
      settled_at: later,
    });
    expect(own.status, JSON.stringify(own.error)).toBe(200);
  });
});

describe("an import source on a server of its own", () => {
  let server: FreshServer;
  let keys: MarfaClient;

  beforeAll(async () => {
    server = await bootFreshServer("import-sources");
    keys = new MarfaClient({
      baseUrl: server.apiUrl,
      apiKey: server.workingKey,
    });
  }, FRESH_SERVER_TIMEOUT_MS);

  afterAll(async () => {
    await server?.stop();
  }, FRESH_SERVER_TIMEOUT_MS);

  async function freshKey(label: string) {
    const made = await keys.createKey({
      label,
      source: `${label}-${randomUUID().slice(0, 8)}`,
      type_permissions: { "core.note": "write" },
    });
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    return {
      id: made.data.id,
      client: new MarfaClient({
        baseUrl: server.apiUrl,
        apiKey: made.data.key,
      }),
    };
  }

  it(
    "lands an OAuth app's write under an import source on the item a key's write made",
    async () => {
      const key = await freshKey("import-key");
      const source = `import:core.note/app-${randomUUID().slice(0, 8)}`;
      const sourceId = randomUUID();
      const created = await key.client.createItem(
        createNote({ source, source_id: sourceId }),
      );
      expect(created.status, JSON.stringify(created.error)).toBe(201);

      const approved = await approvedApp(server, [
        "core.note:read",
        "core.note:write",
      ]);
      const app = new MarfaClient({
        baseUrl: server.apiUrl,
        apiKey: approved.token,
      });
      const landed = await app.createItem(
        createNote({
          source,
          source_id: sourceId,
          properties: { title: "imported", body: "from the app" },
        }),
      );
      expect(landed.status, JSON.stringify(landed.error)).toBe(200);
      expect(landed.data.item.id).toBe(created.data.item.id);
      expect(landed.data.item.source).toBe(source);

      // The witness: under the app's own source the same source_id is another
      // item, so what joined the two writes is the import source.
      const apart = await app.createItem(createNote({ source_id: sourceId }));
      expect(apart.status, JSON.stringify(apart.error)).toBe(201);
      expect(apart.data.item.id).not.toBe(created.data.item.id);
    },
    FRESH_SERVER_TIMEOUT_MS,
  );

  it("keeps an import source a key claimed before it was reserved for that key alone", async () => {
    const holder = await freshKey("import-holder");
    const other = await freshKey("import-other");
    const held = "import:core.note/held";
    const oldSpelling = "import:x";
    // No door takes an import claim now, so the claims stand in for a key
    // that made them before the prefix was reserved.
    withInstanceDatabase(server.sqlitePath, (db) => {
      const insert = db.prepare(
        "INSERT INTO api_key_sources (key_id, source, position) VALUES (?, ?, ?)",
      );
      insert.run(holder.id, held, 0);
      insert.run(holder.id, oldSpelling, 1);
    });

    for (const source of [held, oldSpelling]) {
      const written = await holder.client.createItem(
        createNote({ source, source_id: randomUUID() }),
      );
      expect(written.status, `${source} ${JSON.stringify(written.error)}`).toBe(
        201,
      );
      expect(written.data.item.source).toBe(source);
    }

    const refused = await other.client.createItem(
      createNote({ source: held, source_id: randomUUID() }),
    );
    expect(refused.status).toBe(403);
    expect(refused.error?.error.code).toBe("forbidden");
    expect(refused.error?.error.details?.source).toBe(held);
    const bulk = await other.client.bulkItems({
      items: [bulkEntry("core.note", held)],
      atomic: false,
    });
    expect(bulk.status, JSON.stringify(bulk.error)).toBe(200);
    expect(bulk.data.results[0]?.error?.code).toBe("forbidden");
    const misspelled = await other.client.createItem(
      createNote({ source: oldSpelling, source_id: randomUUID() }),
    );
    expect(misspelled.status).toBe(400);

    // The witness: the same key lands under an import source nobody holds.
    const free = await other.client.createItem(
      createNote({ source: "import:core.note/free", source_id: randomUUID() }),
    );
    expect(free.status, JSON.stringify(free.error)).toBe(201);
  });
});
