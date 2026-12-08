import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { randomUUID } from "node:crypto";
import { v7 as uuidv7 } from "uuid";
import { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import {
  cleanup,
  createTestContext,
  trackEdgeType,
  trackItem,
  trackKey,
} from "../../utils/setup.js";
import {
  callTool,
  connectMcp,
  toolError,
  toolResult,
  type McpConnection,
} from "../../utils/mcp.js";
import type { SseEvent } from "../../utils/sse.js";
import { collectUntil, withStreamAtCursor } from "../../utils/stream.js";

let ctx: TestContext;
let client: MarfaClient;
let apiUrl: string;
let apiKey: string;
let mcp: McpConnection;

beforeAll(async () => {
  ({ ctx, client, apiUrl, apiKey } = await createTestContext(
    "compliance",
    "mcp-item-edges",
  ));
  mcp = await connectMcp(apiUrl, apiKey, "2026-07-28", "/mcp/schema");
});

afterAll(async () => {
  await mcp?.close();
  await cleanup(ctx);
});

interface Made {
  id: string;
  version: number;
}

async function save(
  type = "core.note",
  properties: Record<string, unknown> = { body: "kept" },
): Promise<Made> {
  const made = await client.createItem({ type, properties });
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  trackItem(ctx, made.data.item.id);
  return { id: made.data.item.id, version: made.data.item.version };
}

const task = (): Promise<Made> => save("core.task", { title: "a parent" });

async function link(from: string, type: string, to: string): Promise<void> {
  const made = await client.createEdge({
    from_id: from,
    to_id: to,
    edge_type: type,
  });
  expect(made.status, JSON.stringify(made.error)).toBe(201);
}

async function sourcesOf(id: string, type: string): Promise<string[]> {
  const listed = await client.listItemBackrefs(id, { edge_type: type });
  expect(listed.status, JSON.stringify(listed.error)).toBe(200);
  return listed.data.data.map((edge) => edge.from_id).sort();
}

async function targetsOf(id: string, type: string): Promise<string[]> {
  const listed = await client.listItemEdges(id, { edge_type: type });
  expect(listed.status, JSON.stringify(listed.error)).toBe(200);
  return listed.data.data.map((edge) => edge.to_id).sort();
}

async function savedAs(mark: string): Promise<string[]> {
  const listed = await client.listItems({
    state: "any",
    filter: `properties.body eq "${mark}"`,
    limit: 50,
  });
  expect(listed.status, JSON.stringify(listed.error)).toBe(200);
  return listed.data.data.map((item) => item.id);
}

async function create(
  edges: Record<string, string[]>,
  as: McpConnection = mcp,
  extra: Record<string, unknown> = {},
) {
  const mark = `mark-${randomUUID()}`;
  const answer = await callTool(as, "marfa_create", {
    type: "core.note",
    properties: { body: mark },
    edges,
    ...extra,
  });
  if (!answer.isError) trackItem(ctx, answer.body.id as string);
  return { answer, mark };
}

async function created(
  edges: Record<string, string[]>,
  as: McpConnection = mcp,
): Promise<Made> {
  const { answer } = await create(edges, as);
  const result = toolResult(answer);
  return { id: result.id as string, version: result.version as number };
}

async function refusedCreate(
  edges: Record<string, string[]>,
  as: McpConnection = mcp,
  extra: Record<string, unknown> = {},
) {
  const { answer, mark } = await create(edges, as, extra);
  const error = toolError(answer);
  expect(await savedAs(mark)).toEqual([]);
  return error;
}

async function connectScoped(
  label: string,
  types: Record<string, "read" | "write">,
  edges: Record<string, "read" | "write">,
  rest: Record<string, unknown> = {},
): Promise<McpConnection> {
  const minted = await client.createKey({
    label: `${ctx.source}-${label}`,
    source: `${ctx.source}-${label}`,
    type_permissions: types,
    edge_permissions: edges,
    permissions: [],
    ...rest,
  });
  expect(minted.ok, JSON.stringify(minted.error)).toBe(true);
  trackKey(ctx, minted.data.id);
  return connectMcp(apiUrl, minted.data.key, "2026-07-28", "/mcp/schema");
}

async function reverseOf(
  label: string,
  rest: Record<string, unknown>,
): Promise<string> {
  const id = `mock.mcp-${label}.${ctx.runId}-${randomUUID().slice(0, 8)}`;
  const made = await client.registerEdgeType({
    id,
    label: "Test edge type",
    cardinality: "many-to-many",
    reverse_name: `${id}-reverse`,
    ...rest,
  });
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  trackEdgeType(ctx, id);
  return `${id}-reverse`;
}

interface Entry {
  index: number;
  outcome: string;
  id?: string;
  reason?: string;
  error?: { code: string; details?: Record<string, unknown> };
}

async function bulk(
  items: Record<string, unknown>[],
  options: Record<string, unknown> = {},
  as: McpConnection = mcp,
) {
  const answer = await callTool(as, "marfa_bulk_save", { items, ...options });
  const results = (answer.body.results ?? []) as Entry[];
  for (const entry of results) {
    if (entry.id !== undefined) trackItem(ctx, entry.id);
  }
  return { answer, results };
}

const entry = (
  mark: string,
  extra: Record<string, unknown> = {},
): Record<string, unknown> => ({
  type: "core.note",
  properties: { body: mark },
  ...extra,
});

describe("marfa_create with a reverse name", () => {
  it("writes the edge from each item named to the item saved", async () => {
    const parent = await task();
    const part = await save();
    const note = await created({
      "child-of": [parent.id, parent.id],
      "has-attachment": [part.id],
    });
    expect(await sourcesOf(note.id, "parent-of")).toEqual([parent.id]);
    expect(await sourcesOf(note.id, "attached-to")).toEqual([part.id]);
    expect(await targetsOf(note.id, "parent-of")).toEqual([]);
  });

  it("asks of the item named what POST /edges asks of a from item, and saves nothing it refuses", async () => {
    const parent = await task();
    const readsParent = await connectScoped(
      "reads-parent",
      { "core.note": "write", "core.task": "read" },
      { "parent-of": "write" },
    );
    const noGrant = await connectScoped(
      "no-grant",
      { "core.note": "write", "core.task": "write" },
      { "in-collection": "write" },
    );
    const blind = await connectScoped(
      "blind",
      { "core.note": "write" },
      { "parent-of": "write" },
    );
    const full = await connectScoped(
      "full",
      { "core.note": "write", "core.task": "write" },
      { "parent-of": "write" },
    );
    try {
      const edges = { "child-of": [parent.id] };
      expect((await refusedCreate(edges, readsParent)).code).toBe(
        "type_not_permitted",
      );
      expect(await refusedCreate(edges, noGrant)).toMatchObject({
        code: "edge_type_not_permitted",
        details: { edge_type: "parent-of" },
      });
      expect((await refusedCreate(edges, blind)).code).toBe("item_not_found");
      const note = await created(edges, full);
      expect(await sourcesOf(note.id, "parent-of")).toEqual([parent.id]);
    } finally {
      await Promise.all(
        [readsParent, noGrant, blind, full].map((held) => held.close()),
      );
    }
  });

  it("saves nothing when the item named is missing or in the trash", async () => {
    const trashed = await task();
    expect((await client.deleteItem(trashed.id)).status).toBe(200);
    for (const parent of [uuidv7(), trashed.id]) {
      expect((await refusedCreate({ "child-of": [parent] })).code, parent).toBe(
        "item_not_found",
      );
    }
  });

  it("saves nothing for a second parent, a self-edge or a cycle", async () => {
    const first = await task();
    const second = await task();
    expect(
      await refusedCreate({ "child-of": [first.id, second.id] }),
    ).toMatchObject({
      code: "edge_constraint_violation",
      details: { edge_type: "parent-of" },
    });
    const id = uuidv7();
    expect((await refusedCreate({ "child-of": [id] }, mcp, { id })).code).toBe(
      "edge_cycle",
    );
    expect(
      (
        await refusedCreate({
          "parent-of": [first.id],
          "child-of": [first.id],
        })
      ).code,
    ).toBe("edge_cycle");
    expect(await sourcesOf(first.id, "parent-of")).toEqual([]);
  });
});

describe("marfa_create by source_id with edges", () => {
  async function upsert(
    sourceId: string,
    edges?: Record<string, string[]>,
  ): Promise<Record<string, unknown>> {
    const result = toolResult(
      await callTool(mcp, "marfa_create", {
        type: "core.note",
        properties: { body: "kept" },
        source_id: sourceId,
        ...(edges === undefined ? {} : { edges }),
      }),
    );
    if (result.created === true) trackItem(ctx, result.id as string);
    return result;
  }

  it("replaces the item's edges of a type listed by source_id and only adds those of a reverse name", async () => {
    const sourceId = `s-${randomUUID()}`;
    const [oldList, newList] = [
      await save("core.collection", { title: "old" }),
      await save("core.collection", { title: "new" }),
    ];
    const [held, added, unwanted] = [await save(), await save(), await save()];
    const first = await upsert(sourceId, {
      "in-collection": [oldList.id],
      "has-attachment": [held.id],
    });
    const id = first.id as string;
    await link(added.id, "attached-to", id);

    const moved = await upsert(sourceId, {
      "in-collection": [newList.id],
      "has-attachment": [unwanted.id],
    });
    expect(moved).toMatchObject({ id, created: false, updated: true });
    expect(await targetsOf(id, "in-collection")).toEqual([newList.id]);
    expect(await sourcesOf(id, "attached-to")).toEqual(
      [held.id, added.id, unwanted.id].sort(),
    );

    const none = await upsert(sourceId, { "has-attachment": [] });
    expect(none).toMatchObject({ id, created: false, updated: false });
    expect(await sourcesOf(id, "attached-to")).toEqual(
      [held.id, added.id, unwanted.id].sort(),
    );
  });

  it("answers updated when a repeat adds only an edge to the item by a reverse name, at the version it held", async () => {
    const sourceId = `s-${randomUUID()}`;
    const parent = await task();
    const first = await upsert(sourceId);
    const id = first.id as string;

    const linked = await upsert(sourceId, { "child-of": [parent.id] });
    expect(linked).toMatchObject({
      id,
      version: first.version,
      created: false,
      updated: true,
    });
    expect(await sourcesOf(id, "parent-of")).toEqual([parent.id]);

    const again = await upsert(sourceId, { "child-of": [parent.id] });
    expect(again).toMatchObject({
      id,
      version: first.version,
      created: false,
      updated: false,
    });
  });
});

describe("marfa_bulk_save edges", () => {
  it("writes each entry's edges, by edge type and by reverse name", async () => {
    const parent = await task();
    const collection = await save("core.collection", { title: "a list" });
    const { answer, results } = await bulk([
      entry(`m-${randomUUID()}`, {
        edges: { "in-collection": [collection.id] },
      }),
      entry(`m-${randomUUID()}`, { edges: { "child-of": [parent.id] } }),
    ]);
    toolResult(answer);
    const [listed, child] = results.map((result) => result.id ?? "");
    expect(await targetsOf(listed!, "in-collection")).toEqual([collection.id]);
    expect(await sourcesOf(child!, "parent-of")).toEqual([parent.id]);
  });

  it("reports an entry whose edge is refused and saves the others where atomic is false", async () => {
    const parent = await task();
    const good = `m-${randomUUID()}`;
    const bad = `m-${randomUUID()}`;
    const worse = `m-${randomUUID()}`;
    const { answer, results } = await bulk(
      [
        entry(good, { edges: { "child-of": [parent.id] } }),
        entry(bad, { edges: { "child-of": [uuidv7()] } }),
        entry(worse, { edges: { "in-collection": [uuidv7()] } }),
      ],
      { atomic: false },
    );
    toolResult(answer);
    expect(results.map((result) => result.outcome)).toEqual([
      "created",
      "errored",
      "errored",
    ]);
    expect(results[1]?.error?.code).toBe("item_not_found");
    expect(await savedAs(good)).toHaveLength(1);
    expect(await savedAs(bad)).toEqual([]);
    expect(await savedAs(worse)).toEqual([]);
  });

  it("saves no entry when an entry's edge is refused and atomic is left out", async () => {
    const parent = await task();
    const good = `m-${randomUUID()}`;
    const items = [
      entry(good, { edges: { "child-of": [parent.id] } }),
      entry(`m-${randomUUID()}`, { edges: { "child-of": [uuidv7()] } }),
    ];
    const error = toolError((await bulk(items)).answer);
    expect(error).toMatchObject({
      code: "bulk_atomic_rollback",
      details: { index: 1, code: "item_not_found" },
    });
    expect(await savedAs(good)).toEqual([]);
    expect(await targetsOf(parent.id, "parent-of")).toEqual([]);
  });

  it("replaces an item's edges of a type listed and only adds those of a reverse name", async () => {
    const sourceId = `s-${randomUUID()}`;
    const mark = `m-${randomUUID()}`;
    const [oldList, newList, parent, other] = [
      await save("core.collection", { title: "old" }),
      await save("core.collection", { title: "new" }),
      await task(),
      await task(),
    ];
    const [held, added, unwanted] = [await save(), await save(), await save()];
    const send = (
      edges: Record<string, string[]>,
      options: Record<string, unknown> = {},
    ) =>
      bulk([entry(mark, { source_id: sourceId, edges })], {
        mode: "upsert",
        atomic: false,
        ...options,
      });

    const first = await send({
      "in-collection": [oldList.id],
      "has-attachment": [held.id],
    });
    const id = first.results[0]?.id ?? "";
    await link(added.id, "attached-to", id);

    const skipped = await send(
      { "has-attachment": [unwanted.id] },
      { mode: "create_only" },
    );
    expect(skipped.results[0]?.outcome).toBe("skipped");
    expect(await sourcesOf(id, "attached-to")).toEqual(
      [held.id, added.id].sort(),
    );

    const standing = await send({ "has-attachment": [held.id] });
    expect(standing.results[0]).toMatchObject({
      outcome: "skipped",
      reason: "unchanged",
    });

    const moved = await send({
      "in-collection": [newList.id],
      "has-attachment": [unwanted.id],
      "child-of": [parent.id],
    });
    expect(moved.results[0]?.outcome).toBe("updated");
    expect(await targetsOf(id, "in-collection")).toEqual([newList.id]);
    expect(await sourcesOf(id, "attached-to")).toEqual(
      [held.id, added.id, unwanted.id].sort(),
    );

    const none = await send({ "has-attachment": [], "child-of": [] });
    expect(none.results[0]?.outcome).toBe("skipped");
    expect(await sourcesOf(id, "attached-to")).toHaveLength(3);

    const refused = await send({ "child-of": [other.id] });
    expect(refused.results[0]).toMatchObject({
      outcome: "errored",
      error: { code: "edge_constraint_violation" },
    });
    expect(await sourcesOf(id, "parent-of")).toEqual([parent.id]);
  });
});

describe("the order an item write asks a reverse name's refusals in", () => {
  async function saved(as: McpConnection) {
    const sourceId = `s-${randomUUID()}`;
    const send = async (extra: Record<string, unknown> = {}) => {
      const { results } = await bulk(
        [entry("kept", { source_id: sourceId, ...extra })],
        { mode: "upsert", atomic: false },
        as,
      );
      return results[0]!;
    };
    return { id: (await send()).id!, send };
  }

  const invalid = { properties: { body: 7 } };
  const stale = { version: 99 };

  it("answers a hidden parent, another hidden item and a missing one alike, whatever else the entry breaks", async () => {
    const [parent, other] = [await task(), await task()];
    const blind = await connectScoped(
      "leak-blind",
      { "core.note": "write" },
      { "parent-of": "write" },
    );
    const ungranted = await connectScoped(
      "leak-ungranted",
      { "core.note": "write" },
      { "in-collection": "write" },
    );
    try {
      for (const as of [blind, ungranted]) {
        const { id, send } = await saved(as);
        await link(parent.id, "parent-of", id);
        // The witness: each fault is refused as its own where no edge is named.
        expect((await send(invalid)).error?.code).toBe("invalid_properties");
        expect((await send(stale)).error?.code).toBe("ancestor_unavailable");

        for (const fault of [{}, invalid, stale, { ...invalid, ...stale }]) {
          for (const named of [parent.id, other.id, uuidv7()]) {
            const refused = await send({
              ...fault,
              edges: { "child-of": [named] },
            });
            expect(refused, JSON.stringify(fault)).toMatchObject({
              outcome: "errored",
              error: {
                code: "item_not_found",
                message: `Edge from item not found: ${named}`,
              },
            });
          }
        }
        expect(await sourcesOf(id, "parent-of")).toEqual([parent.id]);
      }
    } finally {
      await Promise.all([blind.close(), ungranted.close()]);
    }
  });

  it("asks for the item named and write on its type before write on the edge type", async () => {
    const [parent, other, trashed] = [await task(), await task(), await task()];
    expect((await client.deleteItem(trashed.id)).status).toBe(200);
    const bookmark = await save("core.bookmark", {
      url: `https://example.com/${randomUUID()}`,
    });
    const as = await connectScoped(
      "order-ungranted",
      { "core.note": "write", "core.task": "read" },
      { "in-collection": "write" },
    );
    const writes = await connectScoped(
      "order-writes",
      { "core.note": "write", "core.task": "write" },
      { "in-collection": "write" },
    );
    try {
      for (const missing of [bookmark.id, trashed.id, uuidv7()]) {
        expect(
          (await refusedCreate({ "child-of": [missing] }, as)).code,
          missing,
        ).toBe("item_not_found");
      }
      expect((await refusedCreate({ "child-of": [parent.id] }, as)).code).toBe(
        "type_not_permitted",
      );
      // The witness: with write on the type, the edge type is what is refused.
      expect(
        (await refusedCreate({ "child-of": [parent.id] }, writes)).code,
      ).toBe("edge_type_not_permitted");

      const note = await save();
      const updated = async (on: McpConnection, to_id: string) =>
        toolError(
          await callTool(on, "marfa_update", {
            ...note,
            add_edges: [{ edge_type: "child-of", to_id }],
          }),
        ).code;
      expect(await updated(as, bookmark.id)).toBe("item_not_found");
      expect(await updated(as, parent.id)).toBe("type_not_permitted");
      expect(await updated(writes, parent.id)).toBe("edge_type_not_permitted");

      const { id, send } = await saved(as);
      await link(parent.id, "parent-of", id);
      for (const named of [parent.id, other.id]) {
        expect(
          (await send({ edges: { "child-of": [named] } })).error?.code,
        ).toBe("type_not_permitted");
      }
    } finally {
      await Promise.all([as.close(), writes.close()]);
    }
  });

  it("answers what reads only the edge and its ends before the item's version and properties, and the rest after", async () => {
    const required = await reverseOf("required", {
      property_schema: { score: { type: "number", required: true } },
    });
    const fromTask = await reverseOf("from-task", {
      from_type_constraints: ["core.task"],
    });
    const [parent, other, trashed, note] = [
      await task(),
      await task(),
      await task(),
      await save(),
    ];
    expect((await client.deleteItem(trashed.id)).status).toBe(200);
    const readsTasks = await connectScoped(
      "order-reads-tasks",
      { "core.note": "write", "core.task": "read" },
      { "parent-of": "write" },
    );
    try {
      const { id, send } = await saved(mcp);
      const code = async (extra: Record<string, unknown>) =>
        (await send(extra)).error?.code;
      for (const fault of [invalid, stale]) {
        const told = JSON.stringify(fault);
        for (const missing of [uuidv7(), trashed.id]) {
          const edges = { "child-of": [missing] };
          expect(await code({ ...fault, edges }), told).toBe("item_not_found");
        }
        expect(
          await code({ ...fault, edges: { "child-of": [id] } }),
          told,
        ).toBe("edge_cycle");
        expect(
          (await send({ ...fault, edges: { [required]: [note.id] } })).error,
          told,
        ).toMatchObject({
          code: "invalid_properties",
          details: { edge_type: required.replace(/-reverse$/, "") },
        });
        expect(
          await code({ ...fault, edges: { [fromTask]: [note.id] } }),
          told,
        ).toBe("edge_constraint_violation");
      }
      expect(await code({ edges: { [required]: [uuidv7()] } })).toBe(
        "item_not_found",
      );

      const reader = await saved(readsTasks);
      for (const fault of [invalid, stale]) {
        const edges = { "child-of": [other.id] };
        expect((await reader.send({ ...fault, edges })).error?.code).toBe(
          "type_not_permitted",
        );
      }

      // What reads the edges held waits for the version and the properties.
      await link(parent.id, "parent-of", id);
      const second = { edges: { "child-of": [other.id] } };
      expect(await code({ ...invalid, ...second })).toBe("invalid_properties");
      expect(await code({ ...stale, ...second })).toBe("ancestor_unavailable");
      expect(await code(second)).toBe("edge_constraint_violation");
    } finally {
      await readsTasks.close();
    }
  });

  it("answers a hidden or missing parent and a self-edge before a property strict mode refuses, on a new item and a saved one", async () => {
    const [parent, other] = [await task(), await task()];
    const strict = await connectScoped(
      "strict-blind",
      { "core.note": "write" },
      { "parent-of": "write" },
      { enforcement_override: { strict_mode: { types: ["core.note"] } } },
    );
    try {
      const { id, send } = await saved(strict);
      await link(parent.id, "parent-of", id);
      const undeclared = { properties: { body: "kept", undeclared: 1 } };
      // The witness: strict mode refuses the property where no edge is named.
      for (const refused of [
        (await send(undeclared)).error,
        await refusedCreate({}, strict, undeclared),
      ]) {
        expect(refused).toMatchObject({
          code: "invalid_properties",
          details: { code: "unknown_property" },
        });
      }
      for (const named of [parent.id, other.id, uuidv7()]) {
        const edges = { "child-of": [named] };
        const missing = {
          code: "item_not_found",
          message: `Edge from item not found: ${named}`,
        };
        expect(await refusedCreate(edges, strict, undeclared)).toMatchObject(
          missing,
        );
        expect((await send({ ...undeclared, edges })).error).toMatchObject(
          missing,
        );
      }
      const own = uuidv7();
      expect(
        (
          await refusedCreate({ "child-of": [own] }, strict, {
            ...undeclared,
            id: own,
          })
        ).code,
      ).toBe("edge_cycle");
      expect(
        (await send({ ...undeclared, edges: { "child-of": [id] } })).error
          ?.code,
      ).toBe("edge_cycle");
    } finally {
      await strict.close();
    }
  });

  it("answers unknown_type before an endpoint type the edge type refuses, and after a hidden or missing parent", async () => {
    const toTask = await reverseOf("to-task", {
      to_type_constraints: ["core.task"],
    });
    const fromTask = await reverseOf("from-task-only", {
      from_type_constraints: ["core.task"],
    });
    const forward = fromTask.replace(/-reverse$/, "");
    const [parent, note] = [await task(), await save()];
    const unregistered = {
      type: `user.unregistered${randomUUID().slice(0, 8)}`,
    };
    const blind = await connectScoped(
      "unregistered-blind",
      { "core.note": "write", "user.*": "write" },
      { "*": "write" },
    );
    try {
      for (const edges of [
        { [toTask]: [note.id] },
        { [forward]: [note.id] },
        { [toTask]: [note.id], [forward]: [note.id] },
      ]) {
        const told = JSON.stringify(edges);
        // The witness: an item of a registered type is refused for its type's end.
        expect((await refusedCreate(edges)).code, told).toBe(
          "edge_constraint_violation",
        );
        expect((await refusedCreate(edges, mcp, unregistered)).code, told).toBe(
          "unknown_type",
        );
        const { results } = await bulk(
          [entry("kept", { ...unregistered, edges })],
          { atomic: false },
        );
        expect(results[0]?.error?.code, told).toBe("unknown_type");
      }
      for (const named of [parent.id, uuidv7()]) {
        expect(
          await refusedCreate({ [toTask]: [named] }, blind, unregistered),
        ).toMatchObject({
          code: "item_not_found",
          message: `Edge from item not found: ${named}`,
        });
      }
    } finally {
      await blind.close();
    }
  });

  it("skips an entry whose edge stands from an item the credential may only read, and refuses a new one", async () => {
    const [parent, other] = [await task(), await task()];
    const readsParent = await connectScoped(
      "standing-reads-parent",
      { "core.note": "write", "core.task": "read" },
      { "parent-of": "write" },
    );
    try {
      const { id, send } = await saved(readsParent);
      await link(parent.id, "parent-of", id);
      expect(await send({ edges: { "child-of": [parent.id] } })).toMatchObject({
        outcome: "skipped",
        reason: "unchanged",
      });
      expect(
        (await send({ edges: { "child-of": [other.id] } })).error?.code,
      ).toBe("type_not_permitted");
    } finally {
      await readsParent.close();
    }
  });
});

/** The frames `act` causes, read up to the frame of an item written after it. */
async function announced(
  act: () => Promise<void>,
  signal: AbortSignal,
): Promise<SseEvent[]> {
  return withStreamAtCursor(apiUrl, apiKey, { signal }, async (stream) => {
    await act();
    const witness = (await save()).id;
    const ofWitness = (frame: SseEvent) =>
      (frame.data as { item?: { id?: string } }).item?.id === witness;
    const { events } = await collectUntil(
      stream,
      (frames) => frames.some(ofWitness),
      `the witness ${witness}`,
      signal,
    );
    return events.slice(0, events.findIndex(ofWitness));
  });
}

describe("what marfa_bulk_save announces for edges", () => {
  it("announces the edge a reverse name adds and no item.updated for the entry's item", async ({
    signal,
  }) => {
    const sourceId = `s-${randomUUID()}`;
    const mark = `m-${randomUUID()}`;
    const [list, part] = [
      await save("core.collection", { title: "a list" }),
      await save(),
    ];
    const send = async (edges: Record<string, string[]>) => {
      const { results } = await bulk(
        [entry(mark, { source_id: sourceId, edges })],
        { mode: "upsert" },
      );
      return results[0]!;
    };
    const id = (await send({})).id!;
    const framesOf = (frames: SseEvent[]) =>
      frames.flatMap((frame) => {
        const data = frame.data as {
          item?: { id: string };
          edge?: { from_id: string; to_id: string };
        };
        const touches =
          data.item?.id === id ||
          data.edge?.from_id === id ||
          data.edge?.to_id === id;
        return touches ? [frame.event] : [];
      });

    const added = await announced(async () => {
      expect((await send({ "has-attachment": [part.id] })).outcome).toBe(
        "updated",
      );
    }, signal);
    expect(framesOf(added)).toEqual(["edge.created"]);

    // The witness: an edge from the item, added the same way, is announced as its change.
    const listed = await announced(async () => {
      expect((await send({ "in-collection": [list.id] })).outcome).toBe(
        "updated",
      );
    }, signal);
    expect(framesOf(listed)).toEqual(["item.updated", "edge.created"]);
  });
});

describe("marfa_update with a reverse name", () => {
  it("adds and removes the edge from the item named, naming the step as the call did", async () => {
    const parent = await task();
    const note = await save();
    const ref = { edge_type: "child-of", to_id: parent.id };
    const added = toolResult(
      await callTool(mcp, "marfa_update", { ...note, add_edges: [ref] }),
    );
    expect(added.applied).toEqual([`add_edge child-of ${parent.id}`]);
    expect(await sourcesOf(note.id, "parent-of")).toEqual([parent.id]);

    const removed = toolResult(
      await callTool(mcp, "marfa_update", { ...note, remove_edges: [ref] }),
    );
    expect(removed.applied).toEqual([`remove_edge child-of ${parent.id}`]);
    expect(await sourcesOf(note.id, "parent-of")).toEqual([]);

    const gone = toolError(
      await callTool(mcp, "marfa_update", { ...note, remove_edges: [ref] }),
    );
    expect(gone).toMatchObject({
      code: "edge_not_found",
      failed_step: "remove_edge child-of",
      applied: [],
    });
  });

  it("refuses what the credential may not write on the item named", async () => {
    const parent = await task();
    const note = await save();
    const readsParent = await connectScoped(
      "update-reads-parent",
      { "core.note": "write", "core.task": "read" },
      { "parent-of": "write" },
    );
    try {
      const ref = { edge_type: "child-of", to_id: parent.id };
      expect(
        toolError(
          await callTool(readsParent, "marfa_update", {
            ...note,
            add_edges: [ref],
          }),
        ),
      ).toMatchObject({
        code: "type_not_permitted",
        failed_step: "add_edge child-of",
      });
      expect(await sourcesOf(note.id, "parent-of")).toEqual([]);

      await link(parent.id, "parent-of", note.id);
      expect(
        toolError(
          await callTool(readsParent, "marfa_update", {
            ...note,
            remove_edges: [ref],
          }),
        ).code,
      ).toBe("type_not_permitted");
      expect(await sourcesOf(note.id, "parent-of")).toEqual([parent.id]);
    } finally {
      await readsParent.close();
    }
  });
});

describe("a reverse name at the item operations", () => {
  it("is refused by POST /items, POST /items/bulk and PATCH /items/{id}", async () => {
    const parent = await task();
    const note = await save();
    const mark = `m-${randomUUID()}`;
    const edges = { "child-of": [parent.id] };
    const posted = await client.createItem({
      type: "core.note",
      properties: { body: mark },
      edges,
    });
    expect([posted.status, posted.error?.error.code]).toEqual([
      404,
      "edge_type_not_found",
    ]);
    const paged = await client.bulkItems({
      atomic: false,
      items: [{ type: "core.note", properties: { body: mark }, edges }],
    });
    expect(paged.data.results[0]?.error?.code).toBe("edge_type_not_found");
    const patched = await client.updateItem(note.id, {
      version: note.version,
      edges,
    });
    expect(patched.error?.error.code).toBe("edge_type_not_found");
    expect(await savedAs(mark)).toEqual([]);
    expect(await sourcesOf(note.id, "parent-of")).toEqual([]);
  });
});
