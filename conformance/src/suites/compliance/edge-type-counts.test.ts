import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import { expectMatchesSchema } from "../../utils/openapi.js";
import {
  cleanup,
  createTestContext,
  getOwnerClient,
  trackEdge,
  trackEdgeType,
  trackItem,
  trackKey,
} from "../../utils/setup.js";

/** The counts `GET /edge-types?include=counts` answers (`edges/types-counts`). */
let ctx: TestContext;
let client: MarfaClient;
let apiUrl: string;
let link: string;
let secret: string;
let unused: string;
let reader: MarfaClient;

interface Listed {
  id: string;
  count?: number;
}

beforeAll(async () => {
  ({ ctx, client, apiUrl } = await createTestContext(
    "compliance",
    "edge-type-counts",
  ));
  const part = ctx.runId.replaceAll("-", "");
  [link, secret, unused] = ["link", "secret", "unused"].map(
    (name) => `counted-${name}-${part}`,
  ) as [string, string, string];
  for (const id of [link, secret, unused]) {
    const made = await client.registerEdgeType({
      id,
      cardinality: "many-to-many",
    });
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    trackEdgeType(ctx, id);
  }

  const note = async () => {
    const made = await client.createItem({
      type: "core.note",
      properties: { body: ctx.runId },
    });
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    trackItem(ctx, made.data.item.id);
    return made.data.item;
  };
  const task = await client.createItem({
    type: "core.task",
    properties: { title: ctx.runId },
  });
  expect(task.status, JSON.stringify(task.error)).toBe(201);
  trackItem(ctx, task.data.item.id);

  const [first, second, binned] = [await note(), await note(), await note()];
  const edge = async (from: string, to: string, type: string) => {
    const made = await client.createEdge({
      from_id: from,
      to_id: to,
      edge_type: type,
    });
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    trackEdge(ctx, made.data.edge.id);
  };
  // From a note to a task the reader cannot read, between notes, from a note
  // that goes to the bin, and from the task the reader cannot read.
  await edge(first.id, task.data.item.id, link);
  await edge(second.id, first.id, link);
  await edge(binned.id, first.id, link);
  await edge(task.data.item.id, first.id, link);
  await edge(first.id, second.id, secret);
  const trashed = await client.deleteItem(binned.id, {
    version: binned.version,
  });
  expect(trashed.status, JSON.stringify(trashed.error)).toBe(200);

  reader = await keyed("reader", {
    type_permissions: { "core.note": "read" },
    edge_permissions: { [link]: "read", [unused]: "read" },
  });
});

afterAll(async () => {
  await cleanup(ctx);
});

async function keyed(
  label: string,
  grant: {
    type_permissions: Record<string, string>;
    edge_permissions: Record<string, string>;
  },
): Promise<MarfaClient> {
  const minted = await getOwnerClient().createKey({
    label: `${ctx.source}-${label}`,
    source: `${ctx.source}-${label}`,
    ...grant,
  });
  expect(minted.status, JSON.stringify(minted.error)).toBe(201);
  trackKey(ctx, minted.data.id);
  return new MarfaClient({ baseUrl: apiUrl, apiKey: minted.data.key });
}

async function counted(
  by: MarfaClient,
  query = "?include=counts",
): Promise<Map<string, Listed>> {
  const answer = await by.rawRequest<{ data: Listed[] }>(`/edge-types${query}`);
  expect(answer.status, JSON.stringify(answer.error)).toBe(200);
  await expectMatchesSchema("GET", "/edge-types", 200, answer.data);
  return new Map(answer.data.data.map((entry) => [entry.id, entry]));
}

/** How many edges paging the listing to its end answers. */
async function paged(by: MarfaClient, edgeType: string): Promise<number> {
  let total = 0;
  let cursor: string | undefined;
  do {
    const page = await by.listEdges({
      edge_type: edgeType,
      limit: 1,
      ...(cursor !== undefined && { cursor }),
    });
    expect(page.status, JSON.stringify(page.error)).toBe(200);
    total += page.data.data.length;
    cursor = page.data.next_cursor ?? undefined;
  } while (cursor !== undefined);
  return total;
}

describe("GET /edge-types?include=counts", () => {
  it("counts for each edge type the edges a full paging of the listing answers the same credential, the bin's included", async () => {
    const whole = await counted(client);
    expect(whole.get(link)?.count).toBe(4);
    expect(whole.get(secret)?.count).toBe(1);
    expect(whole.get(unused)?.count).toBe(0);
    expect(await paged(client, link)).toBe(4);

    const narrow = await counted(reader);
    // The edge from the task is the one left out; the one from the binned
    // note and the one to the task stay.
    expect(narrow.get(link)?.count).toBe(3);
    expect(await paged(reader, link)).toBe(3);
    expect(narrow.get(unused)?.count).toBe(0);
    // Listed, since the registry is open, and not counted.
    expect(narrow.get(secret)).toBeDefined();
    expect(narrow.get(secret)).not.toHaveProperty("count");
  });

  it("gives no count without include=counts, or to a key whose type map reaches no type", async () => {
    // The witness: the same list with the parameter has counts.
    expect((await counted(client)).get(link)).toHaveProperty("count", 4);
    for (const entry of (await counted(client, "")).values()) {
      expect(entry).not.toHaveProperty("count");
    }
    const nothing = await keyed("nothing", {
      type_permissions: {},
      edge_permissions: { "*": "read" },
    });
    expect((await nothing.listEdges()).status).toBe(403);
    const listed = await counted(nothing);
    expect(listed.get(link)).toBeDefined();
    for (const entry of listed.values()) {
      expect(entry).not.toHaveProperty("count");
    }
  });

  it("refuses an include it does not take", async () => {
    const refused = await client.rawRequest("/edge-types?include=edges");
    expect(refused.status).toBe(400);
    expect(refused.error?.error.code).toBe("validation_error");
    expect(refused.error?.error.details).toMatchObject({ field: "include" });
  });
});
