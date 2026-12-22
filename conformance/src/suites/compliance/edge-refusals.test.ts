import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { v7 as uuidv7 } from "uuid";
import { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import {
  createTestContext,
  trackItem,
  trackEdge,
  trackEdgeType,
  trackKey,
  cleanup,
} from "../../utils/setup.js";
import { createNote } from "../../generators/items.js";
import {
  baselineEventId,
  collectUntil,
  withStream,
} from "../../utils/stream.js";

let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;
let apiKey: string;

beforeAll(async () => {
  ({ ctx, client, apiUrl, apiKey } = await createTestContext(
    "compliance",
    "edge-refusals",
  ));
});

afterAll(async () => {
  await cleanup(ctx);
});

const UNKNOWN_ID = "00000000-0000-7000-8000-000000000000";

async function makeItem(label: string): Promise<string> {
  const r = await client.createItem(
    createNote({ source: ctx.source, properties: { body: `er-${label}` } }),
  );
  expect(r.ok).toBe(true);
  trackItem(ctx, r.data.item.id);
  return r.data.item.id;
}

async function makeEdge(
  source: string,
  target: string,
  edgeType = "about",
  properties?: Record<string, unknown>,
) {
  const r = await client.createEdge({
    from_id: source,
    to_id: target,
    edge_type: edgeType,
    ...(properties === undefined ? {} : { properties }),
  });
  expect(r.status, JSON.stringify(r.error)).toBe(201);
  trackEdge(ctx, r.data.edge.id);
  return r.data.edge;
}

async function keyClient(
  label: string,
  request: {
    type_permissions: Record<string, string>;
    edge_permissions: Record<string, string>;
  },
): Promise<MarfaClient> {
  const minted = await client.createKey({
    label: `${ctx.source}-${label}`,
    source: `${ctx.source}-${label}`,
    permissions: [],
    ...request,
  });
  expect(minted.ok, JSON.stringify(minted.error)).toBe(true);
  trackKey(ctx, minted.data.id);
  return new MarfaClient({ baseUrl: apiUrl, apiKey: minted.data.key });
}

function named(details: unknown): string[] {
  return (
    (details as { unknown_body_fields?: string[] } | undefined)
      ?.unknown_body_fields ?? []
  );
}

describe("POST /edges refusals", () => {
  it("refuses a body key the operation does not declare, naming each one, and creates nothing", async () => {
    const a = await makeItem("undeclared-a");
    const b = await makeItem("undeclared-b");
    const refused = await client.rawRequest<unknown>("/edges", {
      method: "POST",
      body: {
        from_id: a,
        to_id: b,
        edge_type: "about",
        weight: 5,
        data: {},
      },
    });
    expect(
      refused.status,
      "a create naming fields the operation does not declare was answered as success",
    ).toBe(400);
    expect(refused.error?.error.code).toBe("validation_error");
    expect(named(refused.error?.error.details)).toContain("weight");
    expect(named(refused.error?.error.details)).toContain("data");
    const none = await client.listItemEdges(a, { edge_type: "about" });
    expect(none.ok).toBe(true);
    expect(none.data.data, "the refused create stored an edge anyway").toEqual(
      [],
    );

    // The witness: the same body without the undeclared keys is created, and
    // a key inside `properties` is the edge type's, so it is kept.
    const edge = await makeEdge(a, b, "about", { weight: 5 });
    expect(edge.properties).toEqual({ weight: 5 });
    const one = await client.listItemEdges(a, { edge_type: "about" });
    expect(one.data.data.map((e) => e.id)).toEqual([edge.id]);
  });

  it("refuses an edge's ends named source_id and target_id, and source_version, as keys the operations do not declare", async () => {
    const a = await makeItem("old-ends-a");
    const b = await makeItem("old-ends-b");
    const c = await makeItem("old-ends-c");
    const created = await client.rawRequest<unknown>("/edges", {
      method: "POST",
      body: {
        from_id: a,
        to_id: b,
        source_id: a,
        target_id: b,
        edge_type: "about",
      },
    });
    expect(created.status).toBe(400);
    expect(created.error?.error.code).toBe("validation_error");
    expect(named(created.error?.error.details).sort()).toEqual([
      "source_id",
      "target_id",
    ]);
    const versioned = await client.rawRequest<unknown>(
      "/edges?source_version=1",
      {
        method: "POST",
        body: { from_id: a, to_id: b, edge_type: "about" },
      },
    );
    expect(versioned.status).toBe(400);
    expect(versioned.error?.error.details).toEqual({
      unknown_parameters: ["source_version"],
    });
    const none = await client.listItemEdges(a, { edge_type: "about" });
    expect(none.data.data, "a refused create stored an edge").toEqual([]);

    // The witness: the same create under the new names is written.
    const taken = await client.rawRequest<{ edge: { id: string } }>(
      "/edges?from_version=1",
      {
        method: "POST",
        body: { from_id: a, to_id: b, edge_type: "parent-of" },
      },
    );
    expect(taken.status, JSON.stringify(taken.error)).toBe(201);
    trackEdge(ctx, taken.data.edge.id);
    const id = taken.data.edge.id;

    const moved = await client.rawRequest<unknown>(`/edges/${id}`, {
      method: "PATCH",
      body: { version: 1, source_id: c },
    });
    expect(moved.status).toBe(400);
    expect(named(moved.error?.error.details)).toEqual(["source_id"]);
    const deleted = await client.rawRequest<unknown>(
      `/edges/${id}?source_version=1`,
      { method: "DELETE" },
    );
    expect(deleted.status).toBe(400);
    expect(deleted.error?.error.details).toEqual({
      unknown_parameters: ["source_version"],
    });
    const held = await client.getEdge(id);
    expect(
      [held.data.edge.from_id, held.data.edge.version],
      "a refused move or delete changed the edge",
    ).toEqual([a, 1]);

    // The witness: the move under the new name is taken.
    const taken2 = await client.rawRequest<{ edge: { from_id: string } }>(
      `/edges/${id}`,
      { method: "PATCH", body: { version: 1, from_id: c } },
    );
    expect(taken2.status, JSON.stringify(taken2.error)).toBe(200);
    expect(taken2.data.edge.from_id).toBe(c);
  });

  it("refuses an edge type registration naming its ends source and target, or written_at", async () => {
    for (const key of [
      "source_type_constraints",
      "target_type_constraints",
      "written_at",
    ]) {
      const id = `mock.old-names-${key.replaceAll("_", "-")}.${ctx.runId}`;
      const refused = await client.registerEdgeType({
        id,
        label: "Test edge type",
        cardinality: "many-to-many",
        ...({ [key]: key === "written_at" ? "source" : ["*"] } as Record<
          string,
          unknown
        >),
      });
      expect(refused.status, key).toBe(400);
      expect(refused.error?.error.code, key).toBe("invalid_schema");
      expect(
        (
          refused.error?.error.details as
            { errors?: Array<{ path: string }> } | undefined
        )?.errors?.map((error) => error.path),
        key,
      ).toEqual([`/${key}`]);
    }
    // The witness: the same registration under the new names is taken.
    const id = `mock.new-names.${ctx.runId}`;
    const taken = await client.registerEdgeType({
      id,
      label: "Test edge type",
      cardinality: "many-to-many",
      from_type_constraints: ["*"],
      to_type_constraints: ["*"],
      written_from: "from",
    });
    expect(taken.status, JSON.stringify(taken.error)).toBe(201);
    trackEdgeType(ctx, id);
  });

  it("refuses a second edge naming a triple one already holds as a duplicate", async () => {
    const a = await makeItem("dup-a");
    const b = await makeItem("dup-b");
    const first = await makeEdge(a, b);

    const repeat = await client.createEdge({
      from_id: a,
      to_id: b,
      edge_type: "about",
    });
    expect(repeat.status).toBe(400);
    expect(repeat.error?.error.code).toBe("edge_constraint_violation");
    expect(repeat.error?.error.details).toMatchObject({
      constraint: "duplicate",
      edge_type: "about",
      from_id: a,
      to_id: b,
    });

    const otherId = await client.createEdge({
      id: uuidv7(),
      from_id: a,
      to_id: b,
      edge_type: "about",
    });
    expect(otherId.status).toBe(400);
    expect(otherId.error?.error.details?.constraint).toBe("duplicate");

    // The witness for the triple being what is refused: the same pair in the
    // other direction, and the same direction under another type, both land.
    const reverse = await makeEdge(b, a);
    const otherType = await makeEdge(a, b, "references");
    expect(new Set([first.id, reverse.id, otherType.id]).size).toBe(3);

    const held = await client.listItemEdges(a, { edge_type: "about" });
    expect(held.data.data.map((e) => e.id)).toEqual([first.id]);
  });

  it("names the log head it judged a refused create at, below every event made after the refusal", async ({
    signal,
  }) => {
    const newer = await makeItem("head-newer");
    const older = await makeItem("head-older");
    const other = await makeItem("head-other");
    await makeEdge(newer, older, "supersedes");
    const before = BigInt(await baselineEventId(apiUrl, apiKey, signal));

    const refused = await client.createEdge({
      from_id: other,
      to_id: older,
      edge_type: "supersedes",
    });
    expect(refused.status).toBe(400);
    expect(refused.error?.error.code).toBe("edge_constraint_violation");
    const logHead = refused.error?.error.details?.log_head;
    expect(typeof logHead, JSON.stringify(refused.error)).toBe("string");
    expect(BigInt(logHead as string) >= before).toBe(true);

    const made = await makeEdge(other, older, "about");
    await withStream(
      apiUrl,
      apiKey,
      { lastEventId: logHead as string },
      async (stream) => {
        const { events } = await collectUntil(
          stream,
          (seen) =>
            seen.some(
              (event) =>
                (event.data as { edge?: { id?: string } }).edge?.id === made.id,
            ),
          `the edge ${made.id} made after the refusal`,
          signal,
        );
        const event = events.find(
          (seen) =>
            (seen.data as { edge?: { id?: string } }).edge?.id === made.id,
        );
        expect(BigInt(event?.id ?? "0") > BigInt(logHead as string)).toBe(true);
      },
    );
    const after = BigInt(await baselineEventId(apiUrl, apiKey, signal));
    expect(BigInt(logHead as string) < after).toBe(true);
  });

  it("answers an edge type nothing registered with edge_type_not_found", async () => {
    const a = await makeItem("unreg-a");
    const b = await makeItem("unreg-b");
    const unregistered = `mock.unregistered.${ctx.runId}`;

    const registered = `mock.registered.${ctx.runId}`;
    const reg = await client.registerEdgeType({
      label: "Test edge type",
      id: registered,
      cardinality: "many-to-many",
    });
    expect(reg.status, JSON.stringify(reg.error)).toBe(201);
    trackEdgeType(ctx, registered);
    await makeEdge(a, b, registered);

    const refused = await client.createEdge({
      from_id: a,
      to_id: b,
      edge_type: unregistered,
    });
    expect(refused.status).toBe(404);
    expect(refused.error?.error.code).toBe("edge_type_not_found");

    const all = await client.listItemEdges(a);
    expect(all.data.data.map((e) => e.edge_type)).toEqual([registered]);

    const narrow = await keyClient("unreg-narrow", {
      type_permissions: { "*": "write" },
      edge_permissions: { about: "write" },
    });
    const unreached = await narrow.createEdge({
      from_id: a,
      to_id: b,
      edge_type: unregistered,
    });
    expect(unreached.status).toBe(403);
    expect(unreached.error?.error.code).toBe("edge_type_not_permitted");
  });

  it("refuses a malformed from_id, to_id or edge id with invalid_id", async () => {
    const a = await makeItem("bad-id-a");
    const b = await makeItem("bad-id-b");

    const bodies = [
      { from_id: "not-an-id", to_id: b },
      { from_id: a, to_id: "not-an-id" },
      { id: "not-an-id", from_id: a, to_id: b },
    ];
    for (const body of bodies) {
      const r = await client.createEdge({ ...body, edge_type: "about" });
      expect(r.status, JSON.stringify(body)).toBe(400);
      expect(r.error?.error.code, JSON.stringify(body)).toBe("invalid_id");
    }

    const ok = await makeEdge(a, b);
    expect(ok.from_id).toBe(a);
    const held = await client.listItemEdges(a);
    expect(held.data.data.map((e) => e.id)).toEqual([ok.id]);
  });
});

describe("an edge named by an id that is malformed or unknown", () => {
  it("answers edge_not_found on read, update and delete, and touches no edge", async () => {
    const a = await makeItem("nf-a");
    const b = await makeItem("nf-b");
    const edge = await makeEdge(a, b);

    for (const id of ["not-an-id", "0123456789", UNKNOWN_ID]) {
      const read = await client.getEdge(id);
      expect(read.status, id).toBe(404);
      expect(read.error?.error.code, id).toBe("edge_not_found");

      const update = await client.updateEdge(id, {
        properties: { note: "no edge to write" },
        version: 1,
      });
      expect(update.status, id).toBe(404);
      expect(update.error?.error.code, id).toBe("edge_not_found");

      const removed = await client.deleteEdge(id);
      expect(removed.status, id).toBe(404);
      expect(removed.error?.error.code, id).toBe("edge_not_found");
    }

    // The witness: the same three operations answer for an edge that exists.
    const stored = await client.getEdge(edge.id);
    expect(stored.status).toBe(200);
    expect(stored.data.edge.version).toBe(1);
    const updated = await client.updateEdge(edge.id, {
      properties: { note: "written" },
      version: 1,
    });
    expect(updated.status).toBe(200);
    expect((await client.deleteEdge(edge.id)).status).toBe(200);
  });
});

describe("PATCH /edges/{id} versions and grants", () => {
  it("refuses an update body key the operation does not declare, naming each one, and writes nothing", async () => {
    const a = await makeItem("undeclared-update-a");
    const b = await makeItem("undeclared-update-b");
    const created = await makeEdge(a, b, "about", { note: "first" });
    const refused = await client.rawRequest<unknown>(`/edges/${created.id}`, {
      method: "PATCH",
      body: {
        version: created.version,
        properties: { note: "second" },
        weight: 9,
        data: {},
      },
    });
    expect(
      refused.status,
      "an update naming fields the operation does not declare was answered as success",
    ).toBe(400);
    expect(refused.error?.error.code).toBe("validation_error");
    expect(named(refused.error?.error.details)).toContain("weight");
    expect(named(refused.error?.error.details)).toContain("data");
    const stored = await client.getEdge(created.id);
    expect(stored.data.edge.version).toBe(created.version);
    expect(stored.data.edge.properties).toEqual({ note: "first" });

    // The witness: the same change without the undeclared keys is written.
    const landed = await client.updateEdge(created.id, {
      properties: { note: "second" },
      version: created.version,
    });
    expect(landed.status).toBe(200);
    expect(landed.data.edge.properties).toEqual({ note: "second" });
  });

  it("refuses a version other than the current one, lower or higher, and writes nothing", async () => {
    const a = await makeItem("ver-a");
    const b = await makeItem("ver-b");
    const created = await makeEdge(a, b);
    const advanced = await client.updateEdge(created.id, {
      properties: { n: 1 },
      version: created.version,
    });
    expect(advanced.status).toBe(200);
    const current = advanced.data.edge.version;
    expect(current).toBe(2);

    for (const version of [current - 1, current + 1, current + 100]) {
      const r = await client.updateEdge(created.id, {
        properties: { n: 99 },
        version,
      });
      expect(r.status, `version ${String(version)}`).toBe(409);
      expect(r.error?.error.code).toBe("version_conflict");
      const body = r.error as unknown as {
        current?: { id: string; version: number };
      };
      expect(body.current?.id).toBe(created.id);
      expect(body.current?.version).toBe(current);
    }

    const stored = await client.getEdge(created.id);
    expect(stored.data.edge.version).toBe(current);
    expect(stored.data.edge.properties).toEqual({ n: 1 });

    // The witness: the current version lands.
    const landed = await client.updateEdge(created.id, {
      properties: { n: 2 },
      version: current,
    });
    expect(landed.status).toBe(200);
    expect(landed.data.edge.version).toBe(current + 1);
  });

  it("answers a stale edge update with the edge as it stands and none of ancestor, conflicting_fields or merge_policy", async () => {
    const a = await makeItem("shape-a");
    const b = await makeItem("shape-b");
    const created = await makeEdge(a, b, "about", { note: "original" });
    const advanced = await client.updateEdge(created.id, {
      properties: { note: "winner" },
      version: created.version,
    });
    expect(advanced.status).toBe(200);

    for (const version of [0, created.version]) {
      const label = `version ${String(version)}`;
      const stale = await client.updateEdge(created.id, {
        properties: { note: "loser" },
        version,
      });
      expect(stale.status, label).toBe(409);
      expect(stale.headers.get("x-error-code"), label).toBe("version_conflict");
      const body = stale.error as unknown as Record<string, unknown> & {
        error: { code: string; status: number };
        current: { id: string };
      };
      expect(body.error.code, label).toBe("version_conflict");
      expect(body.error, label).not.toHaveProperty("status");
      expect(body.current, label).toEqual(advanced.data.edge);
      for (const absent of ["ancestor", "conflicting_fields", "merge_policy"]) {
        expect(body, `${label}: ${absent}`).not.toHaveProperty(absent);
      }
    }
  });

  it("names version in details.field where an update names none, and asks for it before it looks for the edge", async () => {
    const a = await makeItem("field-a");
    const b = await makeItem("field-b");
    const created = await makeEdge(a, b);

    for (const id of [created.id, UNKNOWN_ID]) {
      const refused = await client.rawRequest(`/edges/${id}`, {
        method: "PATCH",
        body: { properties: { note: "no version named" } },
      });
      expect(refused.status, id).toBe(400);
      expect(refused.error?.error.code, id).toBe("missing_required_field");
      expect(refused.error?.error.details?.field, id).toBe("version");
    }

    // The witness: the unknown id is refused as unknown once it names a
    // version, so the 400 above came first.
    const unknown = await client.updateEdge(UNKNOWN_ID, {
      properties: { note: "x" },
      version: 1,
    });
    expect(unknown.status).toBe(404);
    expect(unknown.error?.error.code).toBe("edge_not_found");
  });

  it("refuses an update and a delete from a key that reads the edge but may not write its type", async () => {
    const a = await makeItem("grant-a");
    const b = await makeItem("grant-b");
    const edge = await makeEdge(a, b, "references", { note: "kept" });

    const reader = await keyClient("edge-reader", {
      type_permissions: { "*": "write" },
      edge_permissions: { references: "read" },
    });
    const seen = await reader.getEdge(edge.id);
    expect(seen.status).toBe(200);

    const update = await reader.updateEdge(edge.id, {
      properties: { note: "changed" },
      version: edge.version,
    });
    expect(update.status).toBe(403);
    expect(update.error?.error.code).toBe("edge_type_not_permitted");
    expect(update.error?.error.details?.edge_type).toBe("references");

    const removed = await reader.deleteEdge(edge.id);
    expect(removed.status).toBe(403);
    expect(removed.error?.error.code).toBe("edge_type_not_permitted");
    expect(removed.error?.error.details?.edge_type).toBe("references");

    const untouched = await client.getEdge(edge.id);
    expect(untouched.data.edge.version).toBe(edge.version);
    expect(untouched.data.edge.properties).toEqual({ note: "kept" });

    // The witness: a key holding write on the same type, with the same type
    // grants, is allowed both.
    const writer = await keyClient("edge-writer", {
      type_permissions: { "*": "write" },
      edge_permissions: { references: "write" },
    });
    const allowed = await writer.updateEdge(edge.id, {
      properties: { note: "changed" },
      version: edge.version,
    });
    expect(allowed.status).toBe(200);
    expect((await writer.deleteEdge(edge.id)).status).toBe(200);
    expect((await client.getEdge(edge.id)).status).toBe(404);
  });
});

describe("DELETE /edges/{id} with a version", () => {
  const remove = (client: MarfaClient, id: string, query: string) =>
    client.rawRequest<unknown>(`/edges/${id}?${query}`, { method: "DELETE" });

  it("refuses a delete naming a version other than the current one, lower or higher, and keeps the edge, where the current one deletes it", async () => {
    const a = await makeItem("del-version-a");
    const b = await makeItem("del-version-b");
    const edge = await makeEdge(a, b);
    const updated = await client.updateEdge(edge.id, {
      properties: { note: "edited" },
      version: 1,
    });
    expect(updated.status).toBe(200);
    const stands = (await client.getEdge(edge.id)).data.edge;
    expect(stands.version).toBe(2);

    for (const version of [1, 3]) {
      const refused = await remove(client, edge.id, `version=${version}`);
      expect(refused.status, String(version)).toBe(409);
      expect(refused.error?.error.code).toBe("version_conflict");
      expect(
        (refused.error as unknown as { current: unknown }).current,
      ).toEqual(stands);
    }
    expect((await client.getEdge(edge.id)).data.edge).toEqual(stands);

    const removed = await remove(client, edge.id, "version=2");
    expect(removed.status, JSON.stringify(removed.error)).toBe(200);
    expect((await client.getEdge(edge.id)).status).toBe(404);
  });

  it("refuses a delete naming a version that is not a whole number of 0 or more, and keeps the edge", async () => {
    const a = await makeItem("del-bad-version-a");
    const b = await makeItem("del-bad-version-b");
    const edge = await makeEdge(a, b);

    for (const version of ["-1", "1.5", "one", ""]) {
      const refused = await remove(client, edge.id, `version=${version}`);
      expect(refused.status, version).toBe(400);
      expect(refused.error?.error.code, version).toBe("validation_error");
      expect(refused.error?.error.details?.field, version).toBe("version");
    }
    expect((await client.getEdge(edge.id)).status).toBe(200);
    // The witness: the same delete naming the version is taken.
    expect((await remove(client, edge.id, "version=1")).status).toBe(200);
  });

  it("asks for write on the edge type before it judges a stale version, and judges the edge's version before the from item's", async () => {
    const a = await makeItem("del-order-a");
    const b = await makeItem("del-order-b");
    const edge = await makeEdge(a, b, "references");
    const reader = await keyClient("edge-delete-reader", {
      type_permissions: { "*": "write" },
      edge_permissions: { references: "read" },
    });

    const malformed = await remove(client, UNKNOWN_ID, "version=one");
    expect(malformed.status).toBe(400);
    const blind = await keyClient("edge-delete-blind", {
      type_permissions: { "*": "write" },
      edge_permissions: { about: "write" },
    });
    const hidden = await remove(blind, edge.id, "version=9");
    expect(hidden.status).toBe(404);
    expect(hidden.error?.error.code).toBe("edge_not_found");

    const forbidden = await remove(reader, edge.id, "version=9");
    expect(forbidden.status).toBe(403);
    expect(forbidden.error?.error.code).toBe("edge_type_not_permitted");

    const both = await remove(client, edge.id, "version=9&from_version=9");
    expect(both.status).toBe(409);
    expect(
      (both.error as unknown as { current: { id: string } }).current.id,
    ).toBe(edge.id);

    // The witness: with the edge's version current, the from item's is judged.
    const from = await remove(client, edge.id, "version=1&from_version=9");
    expect(from.status).toBe(409);
    expect(
      (from.error as unknown as { current: { id: string } }).current.id,
    ).toBe(a);
    expect((await client.getEdge(edge.id)).status).toBe(200);
  });
});
