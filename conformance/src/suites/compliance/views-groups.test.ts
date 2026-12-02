/**
 * The view's groups door: `GET /views/{id}/groups` answers each group of the
 * items a saved view lists to the key, with its count.
 */

import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import {
  createTestContext,
  trackItem,
  trackEdge,
  trackKey,
  trackView,
  cleanup,
} from "../../utils/setup.js";
import { expectMatchesSchema } from "../../utils/openapi.js";

let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;

beforeAll(async () => {
  ({ ctx, client, apiUrl } = await createTestContext(
    "compliance",
    "views-groups",
  ));
});

afterAll(async () => {
  await cleanup(ctx);
});

type Group = { key: unknown; count: number };

let batches = 0;
const writers = new Map<string, MarfaClient>();

/** A source of this test's own, with a key that writes under it. */
async function freshSource(): Promise<string> {
  batches += 1;
  const source = `${ctx.source}-g${String(batches)}`;
  const r = await client.createKey({
    label: `writer-${String(batches)}`,
    source,
    type_permissions: { "*": "write" },
  });
  expect(r.status, JSON.stringify(r.error)).toBe(201);
  trackKey(ctx, r.data.id);
  writers.set(source, new MarfaClient({ baseUrl: apiUrl, apiKey: r.data.key }));
  return source;
}

async function make(
  source: string,
  input: {
    type?: string;
    properties?: Record<string, unknown>;
    tags?: string[];
    occurred_at?: string;
    tier?: "library" | "feed";
  } = {},
): Promise<string> {
  const r = await writers.get(source)!.createItem({
    type: input.type ?? "core.note",
    source,
    properties: input.properties ?? { title: "An item" },
    ...(input.tags ? { tags: input.tags } : {}),
    ...(input.occurred_at ? { occurred_at: input.occurred_at } : {}),
    ...(input.tier ? { tier: input.tier } : {}),
  });
  expect(r.status, JSON.stringify(r.error)).toBe(201);
  trackItem(ctx, r.data.item.id);
  return r.data.item.id;
}

async function viewOf(
  source: string,
  settings: Record<string, unknown> = {},
): Promise<string> {
  const { query, ...rest } = settings as { query?: Record<string, unknown> };
  const r = await client.createView({
    title: "Grouped",
    ...rest,
    query: { filter: `source eq "${source}"`, ...(query ?? {}) },
  });
  expect(r.status, JSON.stringify(r.error)).toBe(201);
  trackView(ctx, r.data.item.id);
  return r.data.item.id;
}

async function groups(
  id: string,
  by: MarfaClient = client,
  timeZone?: string,
): Promise<Group[]> {
  const r = await by.listViewGroups(id, timeZone);
  expect(r.status, JSON.stringify(r.error)).toBe(200);
  return r.data.groups;
}

async function keyWith(
  label: string,
  type_permissions: Record<string, string>,
  more: Record<string, unknown> = {},
): Promise<MarfaClient> {
  const r = await client.createKey({
    label,
    source: `${ctx.source}-${label}`,
    type_permissions,
    ...more,
  });
  expect(r.status, JSON.stringify(r.error)).toBe(201);
  trackKey(ctx, r.data.id);
  return new MarfaClient({ baseUrl: apiUrl, apiKey: r.data.key });
}

async function edge(
  from: string,
  to: string,
  edgeType = "references",
): Promise<void> {
  const r = await client.createEdge({
    from_id: from,
    to_id: to,
    edge_type: edgeType,
  });
  expect(r.status, JSON.stringify(r.error)).toBe(201);
  trackEdge(ctx, r.data.edge.id);
}

describe("the view's groups door", () => {
  it("answers each tag, source and property group with its count, in the shape the document declares", async () => {
    const source = await freshSource();
    const other = await freshSource();
    await make(source, {
      tags: ["x", "y"],
      properties: { title: "A", stage: "won", amount: 5 },
    });
    await make(source, {
      tags: ["x"],
      properties: { title: "B", stage: "lost", amount: 5.0 },
    });
    await make(source, {
      properties: { title: "C", stage: "won", amount: true },
    });
    await make(other, { properties: { title: "D", stage: { at: 1 } } });
    const both = { filter: `source eq "${source}" OR source eq "${other}"` };

    const tags = await client.listViewGroups(
      await viewOf(source, { query: both, group: { by: "tags" } }),
    );
    expect(tags.status, JSON.stringify(tags.error)).toBe(200);
    await expectMatchesSchema("GET", "/views/{id}/groups", 200, tags.data);
    expect(Object.keys(tags.data)).toEqual(["groups"]);
    expect(tags.data.groups).toEqual([
      { key: "x", count: 2 },
      { key: "y", count: 1 },
      { key: null, count: 2 },
    ]);
    expect(
      await groups(
        await viewOf(source, {
          query: both,
          group: { by: "properties.stage" },
        }),
      ),
    ).toEqual([
      { key: "lost", count: 1 },
      { key: "won", count: 2 },
      { key: null, count: 1 },
    ]);
    expect(
      await groups(
        await viewOf(source, {
          query: both,
          group: { by: "properties.amount" },
        }),
      ),
    ).toEqual([
      { key: true, count: 1 },
      { key: 5, count: 2 },
      { key: null, count: 1 },
    ]);
    expect(
      await groups(
        await viewOf(source, { query: both, group: { by: "source" } }),
      ),
    ).toEqual(
      [source, other]
        .sort((a, b) => Buffer.compare(Buffer.from(a), Buffer.from(b)))
        .map((key) => ({ key, count: key === source ? 3 : 1 })),
    );
  });

  it("answers one null group for a view with no group, and no group for a view that lists nothing", async () => {
    const source = await freshSource();
    for (const title of ["One", "Two", "Three"]) {
      await make(source, { properties: { title } });
    }
    expect(await groups(await viewOf(source))).toEqual([
      { key: null, count: 3 },
    ]);
    const empty = await freshSource();
    expect(await groups(await viewOf(empty))).toEqual([]);
    expect(
      await groups(await viewOf(empty, { group: { by: "tags" } })),
    ).toEqual([]);
  });

  it("counts only the items the view lists to the key, leaving out the types it cannot read", async () => {
    const source = await freshSource();
    await make(source, { tags: ["shared"] });
    await make(source, {
      type: "core.entity",
      tags: ["shared"],
      properties: { name: "Hidden" },
    });
    await make(source, {
      type: "core.entity",
      tags: ["entity-only"],
      properties: { name: "Hidden too" },
    });
    await make(source, {
      tags: ["shared"],
      tier: "feed",
      properties: { title: "Left out" },
    });
    const id = await viewOf(source, {
      group: { by: "tags" },
      query: { filter: `source eq "${source}" AND tier neq "feed"` },
    });
    expect(await groups(id)).toEqual([
      { key: "entity-only", count: 1 },
      { key: "shared", count: 2 },
    ]);
    const reader = await keyWith("notes-only", {
      "core.note": "read",
      "system.view": "read",
    });
    expect(await groups(id, reader)).toEqual([{ key: "shared", count: 1 }]);
  });

  it("puts each item in its status group by its type's own words, with no status last", async () => {
    const source = await freshSource();
    for (const progress of ["finished", "abandoned", "started", "planned"]) {
      await make(source, {
        type: "core.media.book",
        properties: { title: `A ${progress} book`, progress },
      });
    }
    await make(source, {
      type: "core.task",
      properties: { title: "A done task", status: "completed" },
    });
    await make(source, { properties: { title: "A note" } });
    expect(
      await groups(await viewOf(source, { group: { by: "status_group" } })),
    ).toEqual([
      { key: "not_started", count: 1 },
      { key: "in_progress", count: 1 },
      { key: "completed", count: 2 },
      { key: "canceled", count: 1 },
      { key: null, count: 1 },
    ]);
    expect(
      await groups(
        await viewOf(source, {
          group: { by: "status_group", order: [null, "canceled"] },
        }),
      ),
    ).toEqual([
      { key: null, count: 1 },
      { key: "canceled", count: 1 },
      { key: "not_started", count: 1 },
      { key: "in_progress", count: 1 },
      { key: "completed", count: 2 },
    ]);
  });

  it("puts each item in a presence group by whether the field exists", async () => {
    const source = await freshSource();
    await make(source, { tags: ["t"], properties: { title: "A", due: "" } });
    await make(source, { properties: { title: "B", due: null } });
    await make(source, { properties: { title: "C" } });
    expect(
      await groups(
        await viewOf(source, { group: { by: "tags", bucket: "presence" } }),
      ),
    ).toEqual([
      { key: false, count: 2 },
      { key: true, count: 1 },
    ]);
    expect(
      await groups(
        await viewOf(source, {
          group: { by: "properties.due", bucket: "presence" },
        }),
      ),
    ).toEqual([
      { key: false, count: 2 },
      { key: true, count: 1 },
    ]);
  });

  // Paris moves from UTC+1 to UTC+2 at 2026-03-29T01:00:00Z. The item at
  // 22:30 on the 28th falls on the 28th at +1, and the one at 22:30 on the
  // 29th falls on the 30th at +2, so one fixed offset cannot answer both.
  const dated = [
    "2026-03-28T22:30:00Z",
    "2026-03-29T22:30:00Z",
    "2026-03-31T22:30:00Z",
    "2026-12-31T23:30:00Z",
  ];
  const expected: Record<string, { utc: Group[]; paris: Group[] }> = {
    day: {
      utc: [
        { key: "2026-03-28", count: 1 },
        { key: "2026-03-29", count: 1 },
        { key: "2026-03-31", count: 1 },
        { key: "2026-12-31", count: 1 },
      ],
      paris: [
        { key: "2026-03-28", count: 1 },
        { key: "2026-03-30", count: 1 },
        { key: "2026-04-01", count: 1 },
        { key: "2027-01-01", count: 1 },
      ],
    },
    week: {
      utc: [
        { key: "2026-03-23", count: 2 },
        { key: "2026-03-30", count: 1 },
        { key: "2026-12-28", count: 1 },
      ],
      paris: [
        { key: "2026-03-23", count: 1 },
        { key: "2026-03-30", count: 2 },
        { key: "2026-12-28", count: 1 },
      ],
    },
    month: {
      utc: [
        { key: "2026-03-01", count: 3 },
        { key: "2026-12-01", count: 1 },
      ],
      paris: [
        { key: "2026-03-01", count: 2 },
        { key: "2026-04-01", count: 1 },
        { key: "2027-01-01", count: 1 },
      ],
    },
    year: {
      utc: [{ key: "2026-01-01", count: 4 }],
      paris: [
        { key: "2026-01-01", count: 3 },
        { key: "2027-01-01", count: 1 },
      ],
    },
  };

  it.each(["day", "week", "month", "year"])(
    "buckets by %s in the named zone across a clock change, and in UTC with no zone named",
    async (bucket) => {
      const source = await freshSource();
      for (const occurred_at of dated) await make(source, { occurred_at });
      const id = await viewOf(source, { group: { by: "occurred_at", bucket } });
      expect(await groups(id, client, "Europe/Paris")).toEqual(
        expected[bucket]!.paris,
      );
      expect(await groups(id)).toEqual(expected[bucket]!.utc);
      expect(await groups(id, client, "UTC")).toEqual(expected[bucket]!.utc);
    },
  );

  it("keeps a missing or invalid date in the null group", async () => {
    const source = await freshSource();
    for (const due of ["2026-05-04", "2026-05-04T12:00:00Z", "not a date", 7]) {
      await make(source, { properties: { title: "Dated", due } });
    }
    await make(source, { properties: { title: "Undated" } });
    const id = await viewOf(source, {
      group: { by: "properties.due", bucket: "day" },
    });
    for (const zone of [undefined, "Pacific/Kiritimati"]) {
      expect(await groups(id, client, zone)).toEqual([
        { key: "2026-05-04", count: zone === undefined ? 2 : 1 },
        ...(zone === undefined ? [] : [{ key: "2026-05-05", count: 1 }]),
        { key: null, count: 3 },
      ]);
    }
  });

  it("puts the groups group.order names first and leaves out the groups group.hidden names", async () => {
    const source = await freshSource();
    for (const stage of ["won", "lost", "open", "open"]) {
      await make(source, { properties: { title: stage, stage } });
    }
    await make(source, { properties: { title: "No stage" } });
    const by = "properties.stage";
    expect(await groups(await viewOf(source, { group: { by } }))).toEqual([
      { key: "lost", count: 1 },
      { key: "open", count: 2 },
      { key: "won", count: 1 },
      { key: null, count: 1 },
    ]);
    expect(
      await groups(
        await viewOf(source, {
          group: { by, order: ["won", null], hidden: ["lost"] },
        }),
      ),
    ).toEqual([
      { key: "won", count: 1 },
      { key: null, count: 1 },
      { key: "open", count: 2 },
    ]);
    expect(
      await groups(await viewOf(source, { group: { by, hidden: [null] } })),
    ).toEqual([
      { key: "lost", count: 1 },
      { key: "open", count: 2 },
      { key: "won", count: 1 },
    ]);
  });

  it("counts an edge group by the far end, an edge to an item the key cannot read under its ID, and no backref from one", async () => {
    const source = await freshSource();
    const first = await make(source, { properties: { title: "First" } });
    const second = await make(source, { properties: { title: "Second" } });
    const entity = await make(source, {
      type: "core.entity",
      properties: { name: "Unread" },
    });
    await edge(first, second);
    await edge(first, entity);
    await edge(entity, second);
    const sorted = (rows: Group[]) =>
      [...rows].sort((a, b) =>
        a.key === null
          ? 1
          : b.key === null
            ? -1
            : String(a.key) < String(b.key)
              ? -1
              : 1,
      );
    const outgoing = await viewOf(source, {
      group: { by: "edge[references]" },
    });
    const incoming = await viewOf(source, {
      group: { by: "backref[references]" },
    });
    expect(await groups(outgoing)).toEqual(
      sorted([
        { key: second, count: 2 },
        { key: entity, count: 1 },
        { key: null, count: 1 },
      ]),
    );
    expect(await groups(incoming)).toEqual(
      sorted([
        { key: first, count: 2 },
        { key: entity, count: 1 },
        { key: null, count: 1 },
      ]),
    );

    const reader = await keyWith(
      "notes-and-references",
      { "core.note": "read", "system.view": "read" },
      { edge_permissions: { references: "read" } },
    );
    expect(await groups(outgoing, reader)).toEqual(
      sorted([
        { key: second, count: 1 },
        { key: entity, count: 1 },
        { key: null, count: 1 },
      ]),
    );
    expect(await groups(incoming, reader)).toEqual([
      { key: first, count: 1 },
      { key: null, count: 1 },
    ]);
  });

  it("leaves out a backref from an item the key's source filter leaves out", async () => {
    const shown = await freshSource();
    const hidden = await freshSource();
    const target = await make(shown, { properties: { title: "Target" } });
    const near = await make(shown, { properties: { title: "Near" } });
    const far = await make(hidden, { properties: { title: "Far" } });
    await edge(near, target);
    await edge(far, target);
    const id = await viewOf(shown, {
      group: { by: "backref[references]" },
      query: {
        filter: `source eq "${shown}" AND properties.title eq "Target"`,
      },
    });
    const sorted = [near, far].sort();
    expect(await groups(id)).toEqual(sorted.map((key) => ({ key, count: 1 })));
    const filtered = await keyWith(
      "filtered",
      { "*": "read" },
      {
        edge_permissions: { "*": "read" },
        enforcement_override: {
          source_filter: { types: ["core.note"], sources: [shown] },
        },
      },
    );
    expect(await groups(id, filtered)).toEqual([{ key: near, count: 1 }]);
  });

  it("refuses an edge group to a key that cannot read the edge type", async () => {
    const source = await freshSource();
    const parent = await make(source);
    await edge(parent, await make(source));
    const blind = await keyWith(
      "no-references",
      { "*": "read" },
      { edge_permissions: { about: "read" } },
    );
    for (const group of [
      { by: "edge[references]" },
      { by: "backref[references]", bucket: "presence" },
    ]) {
      const id = await viewOf(source, { group });
      expect((await groups(id)).length).toBe(2);
      const r = await blind.listViewGroups(id);
      expect(r.status).toBe(403);
      expect(r.error?.error.code).toBe("edge_type_not_permitted");
      await expectMatchesSchema("GET", "/views/{id}/groups", 403, r.error);
    }
    const tagged = await viewOf(source, { group: { by: "tags" } });
    expect((await blind.listViewGroups(tagged)).status).toBe(200);
  });

  it("refuses a time zone that is not an IANA name, naming time_zone", async () => {
    const source = await freshSource();
    await make(source);
    const id = await viewOf(source, {
      group: { by: "created_at", bucket: "day" },
    });
    expect((await groups(id, client, "America/New_York")).length).toBe(1);
    for (const zone of ["Mars/Olympus", "", "+02:00"]) {
      const r = await client.listViewGroups(id, zone);
      expect(r.status, zone).toBe(400);
      expect(r.error?.error.code).toBe("validation_error");
      expect(r.error?.error.details?.field).toBe("time_zone");
      await expectMatchesSchema("GET", "/views/{id}/groups", 400, r.error);
    }
  });

  it("answers 404 for a view the key cannot read, an item that is not a view and an ID nothing holds", async () => {
    const source = await freshSource();
    const id = await viewOf(source);
    const other = await make(source, { properties: { title: "Not a view" } });
    const blind = await keyWith("blind", { "core.note": "read" });
    expect((await client.listViewGroups(id)).status).toBe(200);
    for (const [by, target] of [
      [client, other],
      [client, "01920000-0000-7000-8000-00000000abcd"],
      [blind, id],
    ] as const) {
      const r = await by.listViewGroups(target);
      expect(r.status).toBe(404);
      expect(r.error?.error.code).toBe("item_not_found");
      await expectMatchesSchema("GET", "/views/{id}/groups", 404, r.error);
    }
  });

  it("refuses the groups of a revoked view, a view beneath an item to a key that cannot read parent-of edges and a key that reads no type, as it refuses their items", async () => {
    const source = await freshSource();
    const parent = await make(source, { properties: { title: "Parent" } });
    const revoked = await viewOf(source);
    await edge(parent, revoked, "parent-of");
    const beneath = await viewOf(source, { query: { beneath: parent } });
    const plain = await viewOf(source);
    const blind = await keyWith(
      "beneath-blind",
      { "*": "read" },
      { edge_permissions: { about: "read" } },
    );
    const none = await keyWith("reads-nothing", { "*": "none" });
    expect((await client.listViewGroups(revoked)).status).toBe(200);
    expect((await client.deleteItem(parent)).status).toBe(200);
    for (const [by, id, status] of [
      [client, revoked, 400],
      [blind, beneath, 403],
      [none, plain, 403],
    ] as const) {
      const items = await by.listViewItems(id);
      const r = await by.listViewGroups(id);
      expect(items.status).toBe(status);
      expect(r.status).toBe(status);
      expect(r.error?.error.code).toBe(items.error?.error.code);
      await expectMatchesSchema("GET", "/views/{id}/groups", status, r.error);
    }
  });
});
