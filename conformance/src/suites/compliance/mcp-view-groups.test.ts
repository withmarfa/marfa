/**
 * `marfa_get` with `groups`: a saved view's groups, as `GET /views/{id}/groups`
 * answers them, within the tool's answer budget.
 */

import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { v7 as uuidv7 } from "uuid";
import { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import {
  createTestContext,
  trackItem,
  trackKey,
  trackView,
  cleanup,
} from "../../utils/setup.js";
import {
  callTool,
  connectMcp,
  toolError,
  toolResult,
  type McpConnection,
} from "../../utils/mcp.js";

const BUDGET = 40_000;

let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;
let apiKey: string;
let mcp: McpConnection;
const connections: McpConnection[] = [];

beforeAll(async () => {
  ({ ctx, client, apiUrl, apiKey } = await createTestContext(
    "compliance",
    "mcp-view-groups",
  ));
  mcp = await connectMcp(apiUrl, apiKey);
  connections.push(mcp);
});

afterAll(async () => {
  for (const connection of connections) await connection.close();
  await cleanup(ctx);
});

let marks = 0;

/** A tag of this test's own, so a view lists only what the test wrote. */
function freshMark(): string {
  marks += 1;
  return `${ctx.source}-m${String(marks)}`;
}

async function make(input: {
  type?: string;
  tags: string[];
  occurred_at?: string;
  properties?: Record<string, unknown>;
}): Promise<string> {
  const r = await client.createItem({
    type: input.type ?? "core.note",
    source: ctx.source,
    tags: input.tags,
    ...(input.occurred_at ? { occurred_at: input.occurred_at } : {}),
    properties: input.properties ?? { title: "An item" },
  });
  expect(r.status, JSON.stringify(r.error)).toBe(201);
  trackItem(ctx, r.data.item.id);
  return r.data.item.id;
}

async function viewOf(
  mark: string,
  group: Record<string, unknown>,
  types?: string[],
): Promise<string> {
  const r = await client.createView({
    title: "Grouped",
    query: {
      filter: `tags contains "${mark}"`,
      ...(types ? { types } : {}),
    },
    group,
  });
  expect(r.status, JSON.stringify(r.error)).toBe(201);
  trackView(ctx, r.data.item.id);
  return r.data.item.id;
}

async function served(
  id: string,
  by: MarfaClient = client,
  timeZone?: string,
): Promise<unknown[]> {
  const r = await by.listViewGroups(id, timeZone);
  expect(r.status, JSON.stringify(r.error)).toBe(200);
  return r.data.groups;
}

async function reader(): Promise<{ api: MarfaClient; tool: McpConnection }> {
  const r = await client.createKey({
    label: "notes-only",
    source: `${ctx.source}-notes-only`,
    type_permissions: { "core.note": "read", "system.view": "read" },
  });
  expect(r.status, JSON.stringify(r.error)).toBe(201);
  trackKey(ctx, r.data.id);
  const tool = await connectMcp(apiUrl, r.data.key);
  connections.push(tool);
  return {
    api: new MarfaClient({ baseUrl: apiUrl, apiKey: r.data.key }),
    tool,
  };
}

describe("marfa_get with groups", () => {
  it("answers a view's groups as the API does, in the time zone asked, for the owner and for a key that reads less", async () => {
    const mark = freshMark();
    await make({ tags: [mark, "red"], occurred_at: "2026-03-31T22:30:00Z" });
    await make({ tags: [mark, "red"], occurred_at: "2026-04-01T10:00:00Z" });
    await make({ tags: [mark, "blue"], occurred_at: "2026-02-10T10:00:00Z" });
    await make({
      type: "core.entity",
      tags: [mark, "green"],
      occurred_at: "2026-05-10T10:00:00Z",
      properties: { name: "Unread" },
    });
    const byTag = await viewOf(mark, { by: "tags", hidden: [mark] });
    const byMonth = await viewOf(mark, { by: "occurred_at", bucket: "month" });
    const { api, tool } = await reader();

    for (const [by, connection, id, zone] of [
      [client, mcp, byTag, undefined],
      [client, mcp, byMonth, undefined],
      [client, mcp, byMonth, "Europe/Paris"],
      [api, tool, byTag, undefined],
      [api, tool, byMonth, "Europe/Paris"],
    ] as const) {
      const expected = await served(id, by, zone);
      expect(expected.length, `${id} in ${String(zone)}`).toBeGreaterThan(1);
      const answer = toolResult(
        await callTool(connection, "marfa_get", {
          ids: [id],
          groups: true,
          ...(zone ? { time_zone: zone } : {}),
        }),
      );
      expect(answer).toEqual({ id, groups: expected });
    }
    // The zone moves the item written late on 31 March into April.
    expect(await served(byMonth, client, "Europe/Paris")).not.toEqual(
      await served(byMonth),
    );
    // The key that reads less is not told of the entity's group.
    expect(await served(byTag, api)).not.toEqual(await served(byTag));
  });

  it("leaves out the groups that do not fit and says how many", async () => {
    const mark = freshMark();
    const count = 700;
    const page = await client.bulkItems({
      items: Array.from({ length: count }, (_, i) => ({
        type: "core.note",
        source: ctx.source,
        tags: [mark],
        properties: {
          title: `${String(i).padStart(4, "0")} ${"a long title to fill the budget ".repeat(3)}`,
        },
      })),
      mode: "create_only",
    });
    expect(page.status, JSON.stringify(page.error)).toBe(200);
    for (const entry of page.data.results) trackItem(ctx, entry.id!);
    const id = await viewOf(mark, { by: "title" });
    const whole = await served(id);
    expect(whole).toHaveLength(count);

    const answer = await callTool(mcp, "marfa_get", {
      ids: [id],
      groups: true,
    });
    const body = toolResult(answer);
    expect(answer.text.length).toBeLessThanOrEqual(BUDGET);
    const kept = body.groups as unknown[];
    expect(kept.length).toBeGreaterThan(0);
    expect(kept).toEqual(whole.slice(0, kept.length));
    expect(body.left_out).toBe(count - kept.length);
    expect(body.hint).toEqual(expect.any(String));

    // A view whose groups fit has nothing left out.
    const small = await viewOf(mark, { by: "tags" });
    const fits = toolResult(
      await callTool(mcp, "marfa_get", { ids: [small], groups: true }),
    );
    expect(fits).toEqual({ id: small, groups: [{ key: mark, count }] });

    // One group whose whole answer is just within the budget is kept whole.
    const alone = freshMark();
    const frame = JSON.stringify({
      id: small,
      groups: [{ key: "", count: 1 }],
    }).length;
    const title = "t".repeat(BUDGET - 100 - frame);
    await make({ tags: [alone], properties: { title } });
    const near = await viewOf(alone, { by: "title" });
    const nearAnswer = await callTool(mcp, "marfa_get", {
      ids: [near],
      groups: true,
    });
    expect(nearAnswer.text.length).toBe(BUDGET - 100);
    expect(toolResult(nearAnswer)).toEqual({
      id: near,
      groups: [{ key: title, count: 1 }],
    });
  });

  it("refuses groups with more than one ID or with an option that reads items, and a time zone without groups", async () => {
    const mark = freshMark();
    const note = await make({ tags: [mark] });
    const id = await viewOf(mark, { by: "tags" });
    expect(
      toolResult(await callTool(mcp, "marfa_get", { ids: [id], groups: true }))
        .groups,
    ).toEqual([{ key: mark, count: 1 }]);
    for (const off of [{ edges: false }, { file_link: false }]) {
      const answered = await callTool(mcp, "marfa_get", {
        ids: [id],
        groups: true,
        ...off,
      });
      expect(toolResult(answered), JSON.stringify(off)).toEqual({
        id,
        groups: [{ key: mark, count: 1 }],
      });
    }
    for (const extra of [
      { ids: ["bad-id", note] },
      { ids: ["bad-id"], edges: true },
      { ids: [id, note] },
      { edges: true },
      { file_link: true },
      { field: "title" },
      { offset: 0 },
    ]) {
      const refused = await callTool(mcp, "marfa_get", {
        ids: [id],
        groups: true,
        ...extra,
      });
      expect(toolError(refused).code, JSON.stringify(extra)).toBe(
        "validation_error",
      );
    }
    expect(
      toolResult(await callTool(mcp, "marfa_get", { ids: [note] })).items,
    ).toHaveLength(1);
    const zoned = await callTool(mcp, "marfa_get", {
      ids: [note],
      time_zone: "Europe/Paris",
    });
    expect(toolError(zoned).code).toBe("validation_error");
  });

  it("answers the error the API answers for an unknown time zone, a malformed ID, an item that is not a view and a view the key cannot read", async () => {
    const mark = freshMark();
    const note = await make({ tags: [mark] });
    const view = await viewOf(mark, { by: "tags" });
    const blind = await client.createKey({
      label: "notes-no-views",
      source: `${ctx.source}-notes-no-views`,
      type_permissions: { "core.note": "read" },
    });
    expect(blind.status, JSON.stringify(blind.error)).toBe(201);
    trackKey(ctx, blind.data.id);
    const blindApi = new MarfaClient({
      baseUrl: apiUrl,
      apiKey: blind.data.key,
    });
    const blindTool = await connectMcp(apiUrl, blind.data.key);
    connections.push(blindTool);

    for (const [label, by, connection, id, zone] of [
      ["an unknown zone", client, mcp, view, "Mars/Olympus"],
      ["a malformed ID", client, mcp, "bad-id", undefined],
      ["a note", client, mcp, note, undefined],
      ["an ID nothing holds", client, mcp, uuidv7(), undefined],
      ["a view the key cannot read", blindApi, blindTool, view, undefined],
    ] as const) {
      const door = await by.listViewGroups(id, zone);
      expect(door.status, label).toBeGreaterThanOrEqual(400);
      const refused = toolError(
        await callTool(connection, "marfa_get", {
          ids: [id],
          groups: true,
          ...(zone ? { time_zone: zone } : {}),
        }),
      );
      expect(refused.code, label).toBe(door.error?.error.code);
    }
  });
});
