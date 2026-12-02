import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { MarfaClient } from "../../client/api.js";
import { expectMatchesSchema } from "../../utils/openapi.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  stopFreshServers,
} from "../../utils/fresh-server.js";

/**
 * The bounds on a view's groups. A view past the item bound holds more than
 * 100,000 items, which a file on the run's shared server cannot add and
 * remove in reasonable time, so the server is the file's own.
 */

const ITEMS = 100_000;
const GROUPS = 1_000;
const BULK_PAGE = 500;

let client: MarfaClient;

async function write(
  count: number,
  item: (i: number) => { type: string; properties: Record<string, unknown> },
): Promise<void> {
  for (let written = 0; written < count; written += BULK_PAGE) {
    const page = await client.bulkItems({
      items: Array.from(
        { length: Math.min(BULK_PAGE, count - written) },
        (_, i) => item(written + i),
      ),
      mode: "create_only",
    });
    expect(page.status, JSON.stringify(page.error)).toBe(200);
  }
}

async function view(settings: Record<string, unknown>): Promise<string> {
  const r = await client.createView({ title: "Bounded", ...settings });
  expect(r.status, JSON.stringify(r.error)).toBe(201);
  return r.data.item.id;
}

beforeAll(async () => {
  const server = await bootFreshServer("views-groups-bounds");
  client = new MarfaClient({
    baseUrl: server.apiUrl,
    apiKey: server.workingKey,
  });
  await write(ITEMS + 1, (i) => ({
    type: "core.note",
    properties: { title: "Counted", i },
  }));
  await write(GROUPS + 1, (n) => ({
    type: "core.entity",
    properties: { name: "Grouped", n },
  }));
}, FRESH_SERVER_TIMEOUT_MS + 600_000);

afterAll(stopFreshServers, FRESH_SERVER_TIMEOUT_MS);

describe("the bounds on a view's groups", () => {
  it("refuses the groups of a view that lists more than 100,000 items, and answers one that lists 100,000", async () => {
    const all = await view({
      query: { types: ["core.note"] },
      group: { by: "tags" },
    });
    const refused = await client.listViewGroups(all);
    expect(refused.status).toBe(400);
    expect(refused.error?.error.code).toBe("validation_error");
    expect(refused.error?.error.details?.field).toBe("group");
    await expectMatchesSchema("GET", "/views/{id}/groups", 400, refused.error);

    const narrowed = await view({
      query: { types: ["core.note"], filter: "properties.i neq 0" },
      group: { by: "tags" },
    });
    const r = await client.listViewGroups(narrowed);
    expect(r.status, JSON.stringify(r.error)).toBe(200);
    expect(r.data.groups).toEqual([{ key: null, count: ITEMS }]);
  }, 120_000);

  it("refuses more than 1,000 groups, naming group.by, and answers 1,000", async () => {
    const all = await view({
      query: { types: ["core.entity"] },
      group: { by: "properties.n" },
    });
    const refused = await client.listViewGroups(all);
    expect(refused.status).toBe(400);
    expect(refused.error?.error.code).toBe("validation_error");
    expect(refused.error?.error.details?.field).toBe("group.by");
    await expectMatchesSchema("GET", "/views/{id}/groups", 400, refused.error);

    const hidden = await view({
      query: { types: ["core.entity"] },
      group: { by: "properties.n", hidden: [GROUPS] },
    });
    const r = await client.listViewGroups(hidden);
    expect(r.status, JSON.stringify(r.error)).toBe(200);
    expect(r.data.groups).toHaveLength(GROUPS);
    expect(r.data.groups[0]).toEqual({ key: 0, count: 1 });
    expect(r.data.groups.at(-1)).toEqual({ key: GROUPS - 1, count: 1 });
  }, 120_000);
});
