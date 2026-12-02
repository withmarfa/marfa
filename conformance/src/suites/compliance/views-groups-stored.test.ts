import { afterAll, beforeAll, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { withInstanceDatabase } from "../../utils/instance-database.js";

/**
 * A view's groups over stored values no door writes: a view's sort the view
 * doors refuse, and an item's properties that are not an object. Arranged in
 * the stored file, on a server of its own, while the server is stopped.
 */

const INTERNAL = {
  error: { code: "internal_error", message: "Internal server error" },
};

let server: FreshServer | undefined;
let client: MarfaClient;
let sorted: string;
const byProperties = new Map<string, string>();
let byTags: string;
let damaged: string;
let wide: string;
let wideDamaged: string;
let witnesses: Record<string, unknown> = {};

const groupsOf = (id: string) =>
  fetch(`${server!.apiUrl}/views/${id}/groups`, {
    headers: { authorization: `Bearer ${server!.workingKey}` },
  });

beforeAll(async () => {
  server = await bootFreshServer("views-groups-stored");
  client = new MarfaClient({
    baseUrl: server.apiUrl,
    apiKey: server.workingKey,
  });
  const created = await client.createItem({
    type: "core.note",
    tags: ["stored"],
    properties: { title: "Damaged", stage: "ready" },
  });
  expect(created.status, JSON.stringify(created.error)).toBe(201);
  damaged = created.data.item.id;
  const view = async (settings: Record<string, unknown>) => {
    const made = await client.createView({
      title: "Stored",
      query: { types: ["core.note"], filter: 'tags contains "stored"' },
      ...settings,
    });
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    return made.data.item.id;
  };
  sorted = await view({
    sort: [{ by: "title", direction: "asc" }],
    group: { by: "tags" },
  });
  for (const by of ["properties.stage", "title", "status_group"]) {
    byProperties.set(by, await view({ group: { by } }));
  }
  byTags = await view({ group: { by: "tags" } });

  // More than 1,000 groups, and the damaged item written after all of them.
  const page = await client.bulkItems({
    items: Array.from({ length: 1_001 }, (_, n) => ({
      type: "core.note",
      tags: ["wide"],
      properties: { title: "Wide", stage: `s${String(n)}` },
    })),
    mode: "create_only",
  });
  expect(page.status, JSON.stringify(page.error)).toBe(200);
  const last = await client.createItem({
    type: "core.note",
    tags: ["wide"],
    properties: { title: "Wide damaged", stage: "last" },
  });
  expect(last.status, JSON.stringify(last.error)).toBe(201);
  wideDamaged = last.data.item.id;
  const made = await client.createView({
    title: "Wide",
    query: { types: ["core.note"], filter: 'tags contains "wide"' },
    group: { by: "properties.stage" },
  });
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  wide = made.data.item.id;

  // The witnesses: each view answers before its stored value is damaged.
  witnesses = {
    sortedItems: (await client.listViewItems(sorted, {})).status,
    sortedGroups: (await client.listViewGroups(sorted)).data.groups,
    stage: (await client.listViewGroups(byProperties.get("properties.stage")!))
      .data.groups,
    wide: (await client.listViewGroups(wide)).status,
  };

  await server.restart(() => {
    withInstanceDatabase(server!.sqlitePath, (db) => {
      const sort = db
        .prepare(
          "UPDATE items SET properties = jsonb_set(properties, '$.sort', jsonb(?)) WHERE id = ?",
        )
        .run(JSON.stringify([{ by: "layout", direction: "asc" }]), sorted);
      expect(Number(sort.changes)).toBe(1);
      const properties = db
        .prepare("UPDATE items SET properties = jsonb('[]') WHERE id = ?")
        .run(damaged);
      expect(Number(properties.changes)).toBe(1);
      const wideProperties = db
        .prepare("UPDATE items SET properties = jsonb('[]') WHERE id = ?")
        .run(wideDamaged);
      expect(Number(wideProperties.changes)).toBe(1);
    });
  });
  client = new MarfaClient({
    baseUrl: server.apiUrl,
    apiKey: server.workingKey,
  });
}, 2 * FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server?.stop();
}, 2 * FRESH_SERVER_TIMEOUT_MS);

it("refuses the groups of a view whose stored sort it cannot list, as it refuses its items", async () => {
  expect(witnesses.sortedItems).toBe(200);
  expect(witnesses.sortedGroups).toEqual([{ key: "stored", count: 1 }]);
  const items = await client.listViewItems(sorted, {});
  expect(items.status).toBe(400);
  expect(items.error?.error.code).toBe("validation_error");
  const groups = await client.listViewGroups(sorted);
  expect(groups.status).toBe(400);
  expect(groups.error?.error.code).toBe("validation_error");
});

it("answers 500 internal_error when a listed item's stored properties do not read and the view groups by a property, and counts it when the view groups by tags", async () => {
  expect(witnesses.stage).toEqual([{ key: "ready", count: 1 }]);
  for (const [by, id] of byProperties) {
    const answer = await groupsOf(id);
    expect(answer.status, by).toBe(500);
    expect(await answer.json(), by).toEqual(INTERNAL);
  }
  const tags = await client.listViewGroups(byTags);
  expect(tags.status, JSON.stringify(tags.error)).toBe(200);
  expect(tags.data.groups).toEqual([{ key: "stored", count: 1 }]);
});

it("answers 500 internal_error for a damaged item whatever the count of groups, even when the view has more than 1,000 groups", async () => {
  expect(witnesses.wide).toBe(400);
  const answer = await groupsOf(wide);
  expect(answer.status).toBe(500);
  expect(await answer.json()).toEqual(INTERNAL);
});
