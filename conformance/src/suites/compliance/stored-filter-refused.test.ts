import { afterAll, beforeAll, expect, it } from "vitest";
import type { MarfaClient } from "../../client/api.js";
import type { ApiResponse, BulkActionJob } from "../../client/types.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { withInstanceDatabase } from "../../utils/instance-database.js";
import { clientOf, exported } from "../../utils/transfers.js";

// Arranged in the stored file, on a server of its own, while the server is stopped: every door refuses these filters.

const TYPES = ["filters.deal", "filters.contract"] as const;
const SOUND = "tags not_exists";
const REFUSED = [
  'updated_at gt "today-7"',
  'updated_at gt "banana"',
  'properties.week lte "this_week"',
];

let server: FreshServer | undefined;
let client: MarfaClient;
let item: string;
const views = new Map<string, string>();
let sound: string;
let folder: string;
let hook: string;

async function made(
  answer: Promise<ApiResponse<{ item: { id: string } }>>,
): Promise<string> {
  const r = await answer;
  expect(r.status, JSON.stringify(r.error)).toBe(201);
  return r.data.item.id;
}

const held = async (id: string) => {
  const r = await client.getItem(id);
  expect(r.ok, JSON.stringify(r.error)).toBe(true);
  return r.data.item;
};

beforeAll(async () => {
  server = await bootFreshServer("stored-filter-refused");
  client = clientOf(server);
  for (const id of TYPES) {
    const r = await client.registerType({
      id,
      fields: { name: { type: "string" }, week: { type: "string" } },
    });
    expect(r.status, JSON.stringify(r.error)).toBe(201);
  }
  const [type] = TYPES;
  item = await made(client.createItem({ type, properties: { name: "one" } }));
  const query = { types: [type], filter: SOUND };
  for (const filter of REFUSED)
    views.set(filter, await made(client.createView({ title: "Kept", query })));
  sound = await made(
    client.createView({
      title: "Sound",
      query: { filter: `type eq "${type}"` },
    }),
  );
  folder = await made(client.createFolder({ title: "Kept", query }));
  const webhook = await client.createWebhook({
    url: "http://127.0.0.1:9/hook",
    events: ["item.updated"],
    type_filter: type,
  });
  expect(webhook.status, JSON.stringify(webhook.error)).toBe(201);
  hook = webhook.data.id;

  // The witness: each view lists before its filter is one the grammar refuses.
  for (const id of views.values())
    expect((await client.listViewItems(id, {})).data.data).toHaveLength(1);

  await server.restart(() => {
    withInstanceDatabase(server!.sqlitePath, (db) => {
      const store = db.prepare(
        "UPDATE items SET properties = jsonb_set(properties, '$.query.filter', ?) WHERE id = ?",
      );
      for (const [filter, id] of [...views, [REFUSED[2]!, folder] as const])
        expect(Number(store.run(filter, id).changes)).toBe(1);
    });
  });
  client = clientOf(server);
}, 2 * FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server?.stop();
}, 2 * FRESH_SERVER_TIMEOUT_MS);

it("says why it refuses a stored filter, for a view's items, its groups and an export of it", async ({
  signal,
}) => {
  for (const [filter, id] of views) {
    const listing = await client.listItems({ filter });
    expect(listing.status, filter).toBe(400);
    const why = listing.error!.error.message;
    for (const read of [
      await client.listViewItems(id, {}),
      await client.listViewGroups(id),
    ]) {
      expect(read.status, filter).toBe(400);
      expect(read.error?.error.code, filter).toBe("validation_error");
      expect(read.error?.error.message, filter).toContain(why);
    }
    const asked = { view: id, format: "json" };
    const { transfer } = await exported(client, asked, signal);
    expect(transfer.phase, filter).toBe("failed");
    expect(transfer.error?.message, filter).toContain(why);
  }
});

it("changes a view and a folder that keep a stored filter it refuses, and refuses that filter when it is sent", async () => {
  const title = `Renamed ${String(Date.now())}`;
  for (const id of [...views.values(), folder]) {
    const change = async (settings: Record<string, unknown>) => {
      const { version } = await held(id);
      return id === folder
        ? client.updateFolder(id, { ...settings, version })
        : client.updateView(id, { ...settings, version });
    };
    const { query } = (await held(id)).properties;
    const renamed = await change({ title });
    expect(renamed.status, JSON.stringify(renamed.error)).toBe(200);
    expect((await held(id)).properties).toMatchObject({ title, query });
    const sent = await change({ query });
    expect(sent.status).toBe(400);
    expect(sent.error?.error.details).toMatchObject({
      errors: [{ path: "/query/filter" }],
    });
  }
});

it("rewrites every setting a type move names beside a stored filter it refuses, and leaves that filter", async ({
  signal,
}) => {
  // A run of the test after this one finds the item in the other type.
  const { type: from } = await held(item);
  const to = TYPES.find((type) => type !== from)!;
  const started = await client.moveType(from, { to });
  expect(started.status, JSON.stringify(started.error)).toBe(202);
  const job = await client.pollBulkActionToTerminal(
    (started.data as BulkActionJob).id,
    signal,
  );
  expect(job.status, job.error).toBe("completed");
  expect(job.result).toMatchObject({ remaining: 0, settings_rewritten: true });
  expect(job.result).not.toHaveProperty("settings_error");
  expect(job.result?.settings).toHaveLength(views.size + 3);

  for (const [filter, id] of [...views, [REFUSED[2]!, folder] as const])
    expect((await held(id)).properties.query).toEqual({ types: [to], filter });
  expect((await held(sound)).properties.query).toEqual({
    filter: `type eq "${to}"`,
  });
  expect((await client.getWebhook(hook)).data.type_filter).toBe(to);
});
