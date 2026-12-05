import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { MarfaEdge, MarfaItem, TestContext } from "../../client/types.js";
import {
  cleanup,
  createTestContext,
  trackEdge,
  trackEdgeType,
  trackItem,
} from "../../utils/setup.js";

let client: MarfaClient;
let ctx: TestContext;
let edgeType: string;

const BOGUS = `1:${"0".repeat(64)}`;

beforeAll(async () => {
  ({ ctx, client } = await createTestContext(
    "compliance",
    "edge-fingerprint-writes",
  ));
  edgeType = `mock.edge-fingerprint.${ctx.runId}`;
  const registered = await client.registerEdgeType({
    label: "Fingerprinted edge",
    id: edgeType,
    cardinality: "many-to-many",
  });
  expect(registered.status, JSON.stringify(registered.error)).toBe(201);
  trackEdgeType(ctx, edgeType);
});

afterAll(async () => {
  await cleanup(ctx);
});

interface Answer {
  status: number;
  body: Record<string, any>;
}

async function send(
  method: string,
  path: string,
  body?: unknown,
): Promise<Answer> {
  const answer = await client.rawRequest<Record<string, any>>(path, {
    method,
    ...(body === undefined ? {} : { body: body as Record<string, unknown> }),
  });
  return {
    status: answer.status,
    body: (answer.ok ? answer.data : answer.error) as Record<string, any>,
  };
}

async function note(): Promise<MarfaItem> {
  const made = await client.createItem({
    type: "core.note",
    source: ctx.source,
    properties: { title: "End" },
  });
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  trackItem(ctx, made.data.item.id);
  return made.data.item;
}

async function edge(
  properties: Record<string, unknown> = { weight: 1 },
): Promise<{ edge: MarfaEdge; from: MarfaItem; to: MarfaItem }> {
  const [from, to] = [await note(), await note()];
  const made = await client.createEdge({
    from_id: from.id,
    to_id: to.id,
    edge_type: edgeType,
    properties,
  });
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  trackEdge(ctx, made.data.edge.id);
  expect(made.data.edge.fingerprint).toMatch(/^1:[0-9a-f]{64}$/);
  return { edge: made.data.edge, from, to };
}

async function readEdge(id: string): Promise<MarfaEdge> {
  const found = await client.getEdge(id);
  expect(found.status, JSON.stringify(found.error)).toBe(200);
  return found.data.edge;
}

function query(fields: Record<string, string | number>): string {
  const pairs = Object.entries(fields).map(([name, value]) => [
    name,
    String(value),
  ]);
  return `?${new URLSearchParams(pairs).toString()}`;
}

describe("an edge write that names a fingerprint", () => {
  it("answers an edge update and delete naming the edge's version with another fingerprint version_conflict carrying current, and changes nothing", async () => {
    const { edge: made } = await edge();
    const update = await send("PATCH", `/edges/${made.id}`, {
      version: 1,
      fingerprint: BOGUS,
      properties: { weight: 2 },
    });
    expect(update.status).toBe(409);
    expect(update.body.error.code).toBe("version_conflict");
    expect(update.body.current.id).toBe(made.id);
    expect(update.body.current.fingerprint).toBe(made.fingerprint);
    const deleted = await send(
      "DELETE",
      `/edges/${made.id}${query({ version: 1, fingerprint: BOGUS })}`,
    );
    expect(deleted.status).toBe(409);
    expect(deleted.body.error.code).toBe("version_conflict");
    expect(deleted.body.current.id).toBe(made.id);
    const after = await readEdge(made.id);
    expect(after.version).toBe(1);
    expect(after.properties).toEqual({ weight: 1 });

    // The witness: each names the edge's own fingerprint and is written.
    const updated = await send("PATCH", `/edges/${made.id}`, {
      version: 1,
      fingerprint: made.fingerprint,
      properties: { weight: 2 },
    });
    expect(updated.status, JSON.stringify(updated.body)).toBe(200);
    const removed = await send(
      "DELETE",
      `/edges/${made.id}${query({ version: 2, fingerprint: updated.body.edge.fingerprint })}`,
    );
    expect(removed.status, JSON.stringify(removed.body)).toBe(200);
  });

  it("refuses a bulk upsert entry naming an edge's version with another fingerprint version_conflict, and writes the entry naming its own", async () => {
    const one = await edge();
    const two = await edge();
    const page = await send("POST", "/edges/bulk", {
      atomic: false,
      edges: [
        {
          from_id: one.from.id,
          to_id: one.to.id,
          edge_type: edgeType,
          version: 1,
          fingerprint: BOGUS,
          properties: { weight: 5 },
        },
        {
          from_id: two.from.id,
          to_id: two.to.id,
          edge_type: edgeType,
          version: 1,
          fingerprint: two.edge.fingerprint,
          properties: { weight: 5 },
        },
      ],
    });
    expect(page.status, JSON.stringify(page.body)).toBe(200);
    expect(page.body.results[0].error.code).toBe("version_conflict");
    expect(page.body.results[1].error).toBeUndefined();
    expect((await readEdge(one.edge.id)).properties).toEqual({ weight: 1 });
    expect((await readEdge(two.edge.id)).properties).toEqual({ weight: 5 });
    const alone = await send("POST", "/edges/bulk", {
      atomic: false,
      edges: [
        {
          from_id: one.from.id,
          to_id: one.to.id,
          edge_type: edgeType,
          fingerprint: one.edge.fingerprint,
          properties: { weight: 6 },
        },
      ],
    });
    expect(alone.status, JSON.stringify(alone.body)).toBe(200);
    expect(alone.body.results[0].error.code).toBe("validation_error");
  });

  it("answers an edge create and delete naming the from item's version with another from_fingerprint version_conflict, and changes no edge", async () => {
    const { edge: made, from, to } = await edge();
    const created = await send(
      "POST",
      `/edges${query({ from_version: 1, from_fingerprint: BOGUS })}`,
      { from_id: from.id, to_id: (await note()).id, edge_type: edgeType },
    );
    expect(created.status).toBe(409);
    expect(created.body.error.code).toBe("version_conflict");
    expect(created.body.current.id).toBe(from.id);
    const deleted = await send(
      "DELETE",
      `/edges/${made.id}${query({ from_version: 1, from_fingerprint: BOGUS })}`,
    );
    expect(deleted.status).toBe(409);
    expect(deleted.body.error.code).toBe("version_conflict");
    expect(deleted.body.current.id).toBe(from.id);
    expect((await readEdge(made.id)).to_id).toBe(to.id);
    const alone = await send(
      "DELETE",
      `/edges/${made.id}${query({ from_fingerprint: from.fingerprint ?? "" })}`,
    );
    expect(alone.status).toBe(400);
    expect(alone.body.error.details.field).toBe("from_fingerprint");

    // The witness: the same delete naming the from item's own fingerprint removes the edge.
    const removed = await send(
      "DELETE",
      `/edges/${made.id}${query({ from_version: 1, from_fingerprint: from.fingerprint ?? "" })}`,
    );
    expect(removed.status, JSON.stringify(removed.body)).toBe(200);
  });

  it("asks an edge write's fingerprint form where it asks its version's, and its match where it asks whether that version is stale", async () => {
    const { edge: made } = await edge();
    const malformed = await send(
      "DELETE",
      `/edges/${made.id}${query({ version: 1, fingerprint: "1:short", from_version: 1 })}`,
    );
    expect(malformed.status).toBe(400);
    expect(malformed.body.error.details.field).toBe("fingerprint");
    const undeclared = await send("PATCH", `/edges/${made.id}`, {
      version: 1,
      fingerprint: "1:short",
      properties: { weight: 3 },
      surplus: true,
    });
    expect(undeclared.status).toBe(400);
    expect(JSON.stringify(undeclared.body)).toContain("surplus");
    expect(undeclared.body.error.details?.field).not.toBe("fingerprint");
    // A stale version is asked before a malformed id in a move, and a fingerprint that is not the edge's in the same place.
    const moved = await send("PATCH", `/edges/${made.id}`, {
      version: 1,
      fingerprint: BOGUS,
      from_id: "not-an-id",
    });
    expect(moved.status).toBe(409);
    expect(moved.body.error.code).toBe("version_conflict");
    const witness = await send("PATCH", `/edges/${made.id}`, {
      version: 1,
      fingerprint: made.fingerprint,
      from_id: "not-an-id",
    });
    expect(witness.status).toBe(400);
  });
});
