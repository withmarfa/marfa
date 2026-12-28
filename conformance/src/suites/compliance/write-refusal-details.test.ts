import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import {
  createTestContext,
  trackEdge,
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
    "write-refusal-details",
  ));
});

afterAll(async () => {
  await cleanup(ctx);
});

async function keyWith(
  label: string,
  maps: {
    type_permissions: Record<string, string>;
    edge_permissions?: Record<string, string>;
    extension_permissions?: Record<string, string>;
  },
): Promise<MarfaClient> {
  const minted = await client.createKey({
    label: `${ctx.source}-${label}`,
    source: `${ctx.source}-${label}`,
    edge_permissions: {},
    extension_permissions: {},
    ...maps,
  });
  expect(minted.status, JSON.stringify(minted.error)).toBe(201);
  trackKey(ctx, minted.data.id);
  return new MarfaClient({ baseUrl: apiUrl, apiKey: minted.data.key });
}

async function note(body: string): Promise<{ id: string; version: number }> {
  const res = await client.createItem({
    type: "core.note",
    source: ctx.source,
    properties: { body },
  });
  expect(res.status, JSON.stringify(res.error)).toBe(201);
  trackItem(ctx, res.data.item.id);
  return res.data.item;
}

describe("a refusal caused by a missing grant names it", () => {
  it("names the type, edge type or extension namespace and the level the key lacks", async () => {
    const reader = await keyWith("reader", {
      type_permissions: { "core.note": "read" },
    });
    const writer = await keyWith("writer", {
      type_permissions: { "core.note": "write" },
    });
    const target = await note("grant target");

    const create = await reader.createItem({
      type: "core.note",
      properties: { body: "refused" },
    });
    expect(create.status).toBe(403);
    expect(create.error?.error.code).toBe("type_not_permitted");
    expect(create.error?.error.details?.grant).toEqual({
      kind: "type",
      name: "core.note",
      level: "write",
    });

    const unheld = await reader.createItem({
      type: "core.task",
      properties: { title: "refused" },
    });
    expect(unheld.status).toBe(403);
    expect(unheld.error?.error.details?.grant).toEqual({
      kind: "type",
      name: "core.task",
      level: "write",
    });

    const edge = await writer.createEdge({
      from_id: target.id,
      to_id: target.id,
      edge_type: "references",
    });
    expect(edge.status).toBe(403);
    expect(edge.error?.error.code).toBe("edge_type_not_permitted");
    expect(edge.error?.error.details?.grant).toEqual({
      kind: "edge_type",
      name: "references",
      level: "write",
    });

    const extension = await writer.setItemExtension(target.id, "notes-app", {
      pinned: true,
    });
    expect(extension.status).toBe(403);
    expect(extension.error?.error.code).toBe("forbidden");
    expect(extension.error?.error.details?.grant).toEqual({
      kind: "extension",
      name: "notes-app",
      level: "write",
    });

    const tagged = await reader.addTags(target.id, ["x"]);
    expect(tagged.status).toBe(403);
    expect(tagged.error?.error.details?.grant).toEqual({
      kind: "type",
      name: "core.note",
      level: "write",
    });

    const folder = await writer.createFolder({ title: "refused" });
    expect(folder.status).toBe(403);
    expect(folder.error?.error.details?.grant).toEqual({
      kind: "type",
      name: "system.folder",
      level: "write",
    });

    const view = await writer.createView({ title: "refused" });
    expect(view.status).toBe(403);
    expect(view.error?.error.details?.grant).toEqual({
      kind: "type",
      name: "system.view",
      level: "write",
    });
  });

  it("answers a type nothing registers as it answers a registered type the key holds no grant on, on a write", async () => {
    const reader = await keyWith("unregistered", {
      type_permissions: { "core.task": "read" },
    });
    const refusal = async (type: string) => {
      const res = await reader.rawRequest<unknown>("/items", {
        method: "POST",
        body: { type, source: ctx.source, properties: {} },
      });
      expect(res.status, type).toBe(403);
      const error = res.error?.error as unknown as {
        code: string;
        message: string;
        details: { grant: { kind: string; name: string; level: string } };
      };
      expect(error.code, type).toBe("type_not_permitted");
      expect(error.details.grant.name, type).toBe(type);
      return {
        code: error.code,
        message: error.message.replaceAll(type, "<type>"),
        grant: { ...error.details.grant, name: "<type>" },
      };
    };

    // The witness: the registered type is one that exists, and the key
    // holds nothing on it.
    const registered = await client.getType("core.note");
    expect(registered.status).toBe(200);
    const known = await refusal("core.note");
    const unknown = await refusal("core.nothing_registers_this");
    expect(unknown).toEqual(known);
  });

  it("names the level read where the key may not read the type, on a list, its counts and an export", async () => {
    const holder = await keyWith("note-reader", {
      type_permissions: { "core.note": "read" },
    });
    const blind = await keyWith("task-only", {
      type_permissions: { "core.task": "write" },
    });
    const read = { kind: "type", name: "core.note", level: "read" };

    for (const path of [
      "/items?type=core.note",
      "/items/stats?type=core.note",
      "/export?type=core.note",
    ]) {
      // The witness: a key that holds the read is served.
      const served = await holder.rawRequest(path);
      expect(served.status, path).toBe(200);

      const refused = await blind.rawRequest(path);
      expect(refused.status, path).toBe(403);
      expect(refused.error?.error.code, path).toBe("type_not_permitted");
      expect(refused.error?.error.details?.grant, path).toEqual(read);
    }
  });

  it("names the edge type and the level the key lacks beside the grant, on every door that writes an edge", async () => {
    const source = await note("edge refusal source");
    const target = await note("edge refusal target");
    const made = await client.createEdge({
      from_id: source.id,
      to_id: target.id,
      edge_type: "references",
    });
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    trackEdge(ctx, made.data.edge.id);
    const edgeId = made.data.edge.id;

    const holder = await keyWith("edge-writer", {
      type_permissions: { "core.note": "write" },
      edge_permissions: { references: "write" },
    });
    const reader = await keyWith("edge-reader", {
      type_permissions: { "core.note": "write" },
      edge_permissions: { references: "read" },
    });

    // The witness: a key holding the write is served.
    const created = await holder.createEdge({
      from_id: target.id,
      to_id: source.id,
      edge_type: "references",
    });
    expect(created.status, JSON.stringify(created.error)).toBe(201);
    trackEdge(ctx, created.data.edge.id);

    const refusals = [
      await reader.createEdge({
        from_id: source.id,
        to_id: target.id,
        edge_type: "references",
      }),
      await reader.updateEdge(edgeId, { properties: {}, version: 1 }),
      await reader.deleteEdge(edgeId),
    ];
    for (const refused of refusals) {
      expect(refused.status).toBe(403);
      expect(refused.error?.error.code).toBe("edge_type_not_permitted");
      expect(refused.error?.error.details).toEqual({
        edge_type: "references",
        required: "write",
        grant: { kind: "edge_type", name: "references", level: "write" },
      });
    }
    expect((await client.getEdge(edgeId)).status).toBe(200);
  });

  it("names the grant on a bulk page, inside the rollback or on the entry", async () => {
    const reader = await keyWith("bulk-reader", {
      type_permissions: { "core.note": "read" },
    });
    const writer = await keyWith("bulk-writer", {
      type_permissions: { "core.note": "write" },
    });
    const target = await note("bulk grant target");
    const typeWrite = { kind: "type", name: "core.note", level: "write" };
    const edgeWrite = {
      kind: "edge_type",
      name: "references",
      level: "write",
    };

    const entry = { type: "core.note", properties: { body: "refused" } };
    const atomic = await reader.bulkItems({ atomic: true, items: [entry] });
    expect(atomic.status).toBe(403);
    expect(atomic.error?.error.code).toBe("bulk_atomic_rollback");
    expect(
      (atomic.error?.error.details?.details as { grant?: unknown }).grant,
    ).toEqual(typeWrite);
    const loose = await reader.bulkItems({ atomic: false, items: [entry] });
    expect(loose.status).toBe(200);
    expect(loose.data.results[0]?.error?.details?.grant).toEqual(typeWrite);

    const edge = {
      from_id: target.id,
      to_id: target.id,
      edge_type: "references",
    };
    const edgesAtomic = await writer.bulkEdges({ atomic: true, edges: [edge] });
    expect(edgesAtomic.status).toBe(403);
    expect(edgesAtomic.error?.error.code).toBe("bulk_atomic_rollback");
    expect(
      (edgesAtomic.error?.error.details?.details as { grant?: unknown }).grant,
    ).toEqual(edgeWrite);
    const edgesLoose = await writer.bulkEdges({ atomic: false, edges: [edge] });
    expect(edgesLoose.status).toBe(200);
    expect(edgesLoose.data.results[0]?.error?.details?.grant).toEqual(
      edgeWrite,
    );
  });

  it("names the map, the entry and the level a mint or an update reaches past, and no grant for a permission", async () => {
    const minted = await client.createKey({
      label: `${ctx.source}-minter`,
      source: `${ctx.source}-minter`,
      permissions: ["keys.mint"],
      type_permissions: { "core.note": "read" },
    });
    expect(minted.status, JSON.stringify(minted.error)).toBe(201);
    trackKey(ctx, minted.data.id);
    const minter = new MarfaClient({
      baseUrl: apiUrl,
      apiKey: minted.data.key,
    });
    const every = { "*": "write" };
    for (const [asked, scope, grant] of [
      [{ type_permissions: every }, "*:write", ["type", "*"]],
      [
        { extension_permissions: every },
        "extension.*:write",
        ["extension", "*"],
      ],
      [
        { extension_permissions: { "app.cursor": "write" } },
        "extension.app.cursor:write",
        ["extension", "app.cursor"],
      ],
      [
        { extension_permissions: { "my notes": "write" } },
        "extension.*:write",
        ["extension", "my notes"],
      ],
      [
        { extension_permissions: { café: "write" } },
        "extension.*:write",
        ["extension", "café"],
      ],
      [
        { edge_permissions: { about: "write" } },
        "edge.about:write",
        ["edge_type", "about"],
      ],
      [
        { metadata_permissions: { types: "write" } },
        "metadata.types:write",
        ["metadata", "types"],
      ],
      [
        { profile_permissions: { email: "write" } },
        "profile.email:write",
        ["profile", "email"],
      ],
      [{ permissions: ["audit.read"] }, "audit.read", undefined],
    ] as const) {
      for (const [door, refused] of [
        [
          "a mint",
          await minter.createKey({
            label: "past the minter",
            source: `${ctx.source}-past`,
            ...asked,
          } as never),
        ],
        ["an update", await minter.updateKey(minted.data.id, asked as never)],
      ] as const) {
        expect(refused.status, `${door}: ${scope}`).toBe(403);
        expect(refused.error?.error.details, `${door}: ${scope}`).toEqual({
          required_scope: scope,
          ...(grant && {
            grant: { kind: grant[0], name: grant[1], level: "write" },
          }),
        });
      }
    }
  });

  it("names no grant where no grant would open the door", async () => {
    const wide = await keyWith("wide", { type_permissions: { "*": "write" } });
    const fenced = await wide.createItem({
      type: "system.connection",
      properties: { kind: "app", status: "active" },
    });
    expect(fenced.status).toBe(403);
    expect(fenced.error?.error.code).toBe("type_not_permitted");
    expect(fenced.error?.error.details?.grant).toBeUndefined();

    const reachesNone = await keyWith("reaches-none", {
      type_permissions: {},
    });
    const reader = await keyWith("reaches-notes", {
      type_permissions: { "core.note": "read" },
    });
    const target = await note("no grant opens this");
    for (const path of ["/items", `/items/${target.id}`]) {
      expect((await reader.rawRequest(path)).status, path).toBe(200);
      const refused = await reachesNone.rawRequest(path);
      expect(refused.status, path).toBe(403);
      expect(refused.error?.error.code, path).toBe("type_not_permitted");
      expect(refused.error?.error.details?.grant, path).toBeUndefined();
    }
    const writeless = await reachesNone.createItem({
      type: "core.note",
      properties: { body: "refused" },
    });
    expect(writeless.status).toBe(403);
    expect(writeless.error?.error.details?.grant).toBeUndefined();

    const extender = await keyWith("extender", {
      type_permissions: { "core.note": "write" },
      extension_permissions: { "*": "write" },
    });
    const stored = await extender.setItemExtension(target.id, "notes-app", {
      pinned: true,
    });
    expect(stored.status, JSON.stringify(stored.error)).toBe(200);
    for (const namespace of ["core", "marfa", "system"]) {
      const reserved = await extender.setItemExtension(target.id, namespace, {
        pinned: true,
      });
      expect(reserved.status, namespace).toBe(403);
      expect(reserved.error?.error.code, namespace).toBe("forbidden");
      expect(reserved.error?.error.details?.grant, namespace).toBeUndefined();
    }

    const bytes = new TextEncoder().encode(`upload ${ctx.runId}`);
    expect((await extender.uploadBlob(bytes, "text/plain")).status).toBe(201);
    const upload = await reader.uploadBlob(bytes, "text/plain");
    expect(upload.status).toBe(403);
    expect(upload.error?.error.code).toBe("type_not_permitted");
    expect(upload.error?.error.details?.grant).toBeUndefined();

    const blind = await keyWith("blind", {
      type_permissions: { "core.task": "write" },
    });
    const hidden = await note("unreadable");
    const patched = await blind.updateItem(hidden.id, {
      properties: { body: "x" },
      version: hidden.version,
    });
    expect(patched.status).toBe(404);
    expect(patched.error?.error.details).toBeUndefined();
  });
});

describe("a write to an item in the bin says so", () => {
  it("answers 404 with details.trashed to a key that may read the type, and nothing to one that may not", async () => {
    const { id, version } = await note("binned");
    // The witness: the same write lands while the item is live.
    const live = await client.addTags(id, ["live"]);
    expect(live.status).toBe(200);
    const stored = await client.setItemExtension(id, "notes-app", {
      pinned: true,
    });
    expect(stored.status, JSON.stringify(stored.error)).toBe(200);
    const reads = {
      "GET /items/{id}": () => client.getItem(id),
      "GET /items/{id}/versions": () => client.getVersions(id),
      "GET /items/{id}/extensions": () => client.listItemExtensions(id),
      "GET /items/{id}/extensions/{namespace}": () =>
        client.getItemExtension(id, "notes-app"),
    };
    for (const [door, read] of Object.entries(reads)) {
      expect((await read()).status, door).toBe(200);
    }
    expect((await client.deleteItem(id)).status).toBe(200);

    const patched = await client.updateItem(id, {
      properties: { body: "edited offline" },
      version: version + 1,
    });
    expect(patched.status).toBe(404);
    expect(patched.error?.error.code).toBe("item_not_found");
    expect(patched.error?.error.details).toEqual({ trashed: true });

    const again = await client.deleteItem(id);
    expect(again.status).toBe(404);
    expect(again.error?.error.details).toEqual({ trashed: true });

    for (const write of [
      () => client.replaceTags(id, { tags: ["late"] }),
      () => client.addTags(id, ["late"]),
      () => client.removeTag(id, "live"),
      () => client.setItemExtension(id, "notes-app", { late: true }),
    ]) {
      const refused = await write();
      expect(refused.status).toBe(404);
      expect(refused.error?.error.details).toEqual({ trashed: true });
    }

    for (const [door, read] of Object.entries(reads)) {
      const refused = await read();
      expect(refused.status, door).toBe(404);
      expect(refused.error?.error.code, door).toBe("item_not_found");
      expect(refused.error?.error.details, door).toEqual({ trashed: true });
    }

    const blind = await keyWith("blind-bin", {
      type_permissions: { "core.task": "write" },
    });
    const hidden = await blind.updateItem(id, {
      properties: { body: "x" },
      version,
    });
    expect(hidden.status).toBe(404);
    expect(hidden.error?.error.details).toBeUndefined();
    for (const [door, read] of Object.entries({
      "GET /items/{id}": () => blind.getItem(id),
      "GET /items/{id}?state=any": () => blind.getItem(id, "any"),
      "GET /items/{id}/versions": () => blind.getVersions(id),
      "GET /items/{id}/extensions": () => blind.listItemExtensions(id),
    })) {
      const unseen = await read();
      expect(unseen.status, door).toBe(404);
      expect(unseen.error?.error.code, door).toBe("item_not_found");
      expect(unseen.error?.error.details, door).toBeUndefined();
    }
  });
  it("answers a delete of an extension namespace on an item in the bin 404 with details.trashed, and nothing to a key that may not read the type", async () => {
    const { id } = await note("binned extension");
    // The witness: the same delete lands while the item is live.
    const stored = await client.setItemExtension(id, "notes-app", { a: 1 });
    expect(stored.status, JSON.stringify(stored.error)).toBe(200);
    const live = await client.deleteItemExtension(id, "notes-app");
    expect(live.status).toBe(200);
    expect(
      (await client.setItemExtension(id, "notes-app", { a: 2 })).status,
    ).toBe(200);
    expect((await client.deleteItem(id)).status).toBe(200);

    const refused = await client.deleteItemExtension(id, "notes-app");
    expect(refused.status).toBe(404);
    expect(refused.error?.error.code).toBe("item_not_found");
    expect(refused.error?.error.details).toEqual({ trashed: true });

    const blind = await keyWith("blind-bin-extension", {
      type_permissions: { "core.task": "write" },
    });
    const hidden = await blind.deleteItemExtension(id, "notes-app");
    expect(hidden.status).toBe(404);
    expect(hidden.error?.error.details).toBeUndefined();
  });
});

describe("a delete may name the version it read", () => {
  it("refuses a stale one as a stale write carrying nothing to merge, and trashes nothing", async () => {
    const { id, version } = await note("conditional delete");
    const moved = await client.updateItem(id, {
      properties: { body: "moved on" },
      version,
    });
    expect(moved.status).toBe(200);

    const stale = await client.deleteItem(id, { version });
    expect(stale.status).toBe(409);
    expect(stale.error?.error.code).toBe("version_conflict");
    const body = stale.error as unknown as {
      error: { status: number };
      current: { version: number; properties: Record<string, unknown> };
      ancestor?: unknown;
    };
    expect(body.error).not.toHaveProperty("status");
    expect(body.current.version).toBe(version + 1);
    expect(body.current.properties.body).toBe("moved on");
    expect(body.ancestor).toBeUndefined();
    expect((await client.getItem(id)).status).toBe(200);

    const current = await client.deleteItem(id, { version: version + 1 });
    expect(current.status, JSON.stringify(current.error)).toBe(200);
    expect((await client.getItem(id)).status).toBe(404);
  });

  it("deletes unconditionally where no version is named", async () => {
    const { id } = await note("unconditional delete");
    expect(
      (await client.updateItem(id, { properties: { body: "x" }, version: 1 }))
        .status,
    ).toBe(200);
    expect((await client.deleteItem(id)).status).toBe(200);
  });
});
