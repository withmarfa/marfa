import { describe, it, expect, beforeAll, afterAll } from "vitest";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  stopFreshServers,
} from "../../utils/fresh-server.js";
import { controlRequest, localFetch } from "../../utils/control-request.js";
import { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import {
  cleanup,
  createTestContext,
  trackEdge,
  trackEdgeType,
  trackItem,
  trackType,
  trackView,
  trackWebhook,
} from "../../utils/setup.js";
import {
  connectorFor,
  type RegisteredConnector,
} from "../../utils/registered-connector.js";
import { createNote } from "../../generators/items.js";
import { pageDoors, servedDocument } from "../../utils/openapi.js";
import { seedOrphans } from "../../utils/orphans.js";
import { startReceiver, type Receiver } from "../../utils/webhook-receiver.js";

// Every door holds exactly `LIMIT` items and is read at `LIMIT`; read one short first, it is the witness that the seed is what the door reads.

const LIMIT = 3;

function socket(): string {
  const path = process.env.MARFA_CONTROL_SOCKET;
  expect(path, "MARFA_CONTROL_SOCKET is required").toBeTruthy();
  return path!;
}

type Page = { data: { id?: string }[]; next_cursor: string | null };
type Read = (page: { limit: number; cursor?: string }) => Promise<Page>;

let client: MarfaClient;
let apiUrl: string;
let ctx: TestContext;
let receiver: Receiver;
const extra: TestContext[] = [];
let registered: RegisteredConnector | undefined;
const appVendors: string[] = [];

beforeAll(async () => {
  ({ ctx, client, apiUrl } = await createTestContext(
    "compliance",
    "full-last-page",
  ));
  receiver = await startReceiver();
});

afterAll(async () => {
  for (const vendor of appVendors) {
    await localFetch(socket(), `${apiUrl}/app-vendors/${vendor}/data`, {
      method: "DELETE",
    });
  }
  await receiver.close();
  await stopFreshServers();
  for (const own of extra) await cleanup(own);
  await cleanup(ctx);
});

async function connector(): Promise<RegisteredConnector> {
  registered ??= await connectorFor(ctx, "full-last-page", {
    keyChanges: { type_permissions: { "*": "write" } },
  });
  return registered;
}

function answered<T>(response: {
  ok: boolean;
  status: number;
  data: T;
  error?: unknown;
}): T {
  expect(response.ok, JSON.stringify(response.error)).toBe(true);
  return response.data;
}

async function notes(count: number, body?: string): Promise<string[]> {
  const created = answered(
    await client.bulkItems({
      items: Array.from({ length: count }, (_, i) =>
        createNote({
          source: ctx.source,
          properties: {
            title: `${body ?? "full-last-page"} ${String(i)}`,
            body: body ?? "full-last-page",
          },
        }),
      ),
    }),
  );
  const ids = created.results.map((entry) => String(entry.id));
  for (const id of ids) trackItem(ctx, id);
  expect(ids).toHaveLength(count);
  return ids;
}

let tableType: string | undefined;

async function tableItem(): Promise<string> {
  if (tableType === undefined) {
    const type = `user.full_last_page_${ctx.runId.replaceAll("-", "_")}`;
    answered(
      await client.registerType({
        id: type,
        fields: {},
        tables: { spend: { columns: { amount: { type: "number" } } } },
      } as never),
    );
    trackType(ctx, type, client);
    tableType = type;
  }
  const type = tableType;
  const created = answered(
    await client.createItem({ type, properties: {} } as never),
  );
  trackItem(ctx, created.item.id);
  return created.item.id;
}

async function edgesFrom(
  sources: string[],
  targets: string[],
  edgeType = "about",
): Promise<void> {
  const made = answered(
    await client.bulkEdges({
      edges: sources.map((source, i) => ({
        from_id: source,
        to_id: targets[i]!,
        edge_type: edgeType,
      })),
    }),
  );
  expect(made.counts.created).toBe(sources.length);
  for (const entry of made.results) trackEdge(ctx, entry.id!);
}

async function trashSummaryPage(): Promise<Read> {
  const query = `last-page-trash-${ctx.runId}`;
  const ids = await notes(LIMIT, query);
  for (const id of ids) expect((await client.deleteItem(id)).ok).toBe(true);
  return async ({ limit, cursor }) => {
    const params = new URLSearchParams({ q: query, limit: String(limit) });
    if (cursor) params.set("cursor", cursor);
    const response = await localFetch(socket(), `${apiUrl}/trash?${params}`);
    expect(response.status).toBe(200);
    const body = (await response.json()) as Page;
    expect(body.data.every((row) => ids.includes(row.id!))).toBe(true);
    return body;
  };
}

const seeds: Record<string, (signal: AbortSignal) => Promise<Read>> = {
  "GET /folders": async () => {
    const server = await bootFreshServer("full-last-page-folders");
    const writer = new MarfaClient({
      baseUrl: server.apiUrl,
      apiKey: server.workingKey,
    });
    const ids: string[] = [];
    for (let i = 0; i < LIMIT; i++) {
      ids.push(
        answered(await writer.createFolder({ title: `Folder ${String(i)}` }))
          .item.id,
      );
    }
    return async ({ limit, cursor }) => {
      const query = new URLSearchParams({ limit: String(limit) });
      if (cursor) query.set("cursor", cursor);
      const path = `/folders?${query}`;
      const local = await controlRequest(server.controlSocket, path);
      expect(local.status).toBe(200);
      const body = local.body as unknown as Page;
      expect(body.data.every((row) => ids.includes(row.id!))).toBe(true);
      return body;
    };
  },
  "GET /blobs/orphans": async (signal) => {
    const server = await bootFreshServer("full-last-page-orphans");
    await seedOrphans(server, LIMIT, signal);
    const operator = new MarfaClient({
      baseUrl: server.apiUrl,
      apiKey: server.managementKey,
    });
    return async (page) =>
      answered(await operator.listBlobOrphans(page)) as unknown as Page;
  },
  "GET /items/summaries": async () => {
    const name = `fullsummary${ctx.runId.replace(/[^a-z0-9]/gi, "")}`;
    const ids = await notes(LIMIT, name);
    return async (page) => {
      const query = new URLSearchParams({
        type: "core.note",
        q: name,
        limit: String(page.limit),
        ...(page.cursor === undefined ? {} : { cursor: page.cursor }),
      });
      const response = await localFetch(
        socket(),
        `${apiUrl}/items/summaries?${query}`,
      );
      expect(response.status).toBe(200);
      const body = (await response.json()) as Page;
      expect(body.data.every((row) => ids.includes(row.id!))).toBe(true);
      return body;
    };
  },
  "GET /items": async () => {
    const own = await createTestContext("compliance", "full-last-page-items");
    extra.push(own.ctx);
    const created = answered(
      await own.client.bulkItems({
        items: Array.from({ length: LIMIT }, () =>
          createNote({ source: own.ctx.source }),
        ),
      }),
    );
    for (const entry of created.results) trackItem(own.ctx, String(entry.id));
    return async (page) =>
      answered(
        await client.listItems({ source: own.ctx.source, ...page }),
      ) as Page;
  },
  "GET /trash": async () => trashSummaryPage(),
  "GET /app-vendors/{vendor}/data": async () => {
    const vendor = `app.flp_${ctx.runId.replaceAll("-", "_")}`;
    appVendors.push(vendor);
    const owned = (path: string, body: unknown) =>
      localFetch(socket(), `${apiUrl}${path}`, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify(body),
      });
    const registered = await owned("/types", {
      id: `${vendor}.setting`,
      version: 1,
      fields: { title: { type: "string" } },
    });
    expect(registered.status, await registered.clone().text()).toBe(201);
    const minted = await owned("/keys", {
      label: "full-last-page-app-data",
      source: `${ctx.source}-app-data`,
      type_permissions: { [`${vendor}.*`]: "write" },
      permissions: [],
    });
    expect(minted.status, await minted.clone().text()).toBe(201);
    const writer = new MarfaClient({
      baseUrl: apiUrl,
      apiKey: ((await minted.json()) as { key: string }).key,
    });
    const ids: string[] = [];
    for (let i = 0; i < LIMIT; i++) {
      ids.push(
        answered(
          await writer.createItem({
            type: `${vendor}.setting`,
            properties: { title: `setting ${String(i)}` },
          } as never),
        ).item.id,
      );
    }
    return async ({ limit, cursor }) => {
      const params = new URLSearchParams({ limit: String(limit) });
      if (cursor) params.set("cursor", cursor);
      const response = await localFetch(
        socket(),
        `${apiUrl}/app-vendors/${vendor}/data?${params}`,
      );
      expect(response.status).toBe(200);
      const body = (await response.json()) as Page;
      expect(body.data.every((row) => ids.includes(row.id!))).toBe(true);
      return body;
    };
  },
  "GET /edges": async () => {
    const edgeType = `mock.fulllastpage.${ctx.runId}`;
    const registered = await client.registerEdgeType({
      label: "Test edge type",
      id: edgeType,
      cardinality: "many-to-many",
    });
    expect(registered.status, JSON.stringify(registered.error)).toBe(201);
    trackEdgeType(ctx, edgeType);
    const [hub, ...ends] = await notes(1 + LIMIT);
    await edgesFrom(
      ends.map(() => hub!),
      ends,
      edgeType,
    );
    return async (page) =>
      answered(
        await client.listEdges({ edge_type: edgeType, ...page }),
      ) as Page;
  },
  "GET /items/{id}/edges": async () => {
    const [hub, ...ends] = await notes(1 + LIMIT);
    await edgesFrom(
      ends.map(() => hub!),
      ends,
    );
    return async (page) =>
      answered(await client.listItemEdges(hub!, page)) as Page;
  },
  "GET /items/{id}/tables/{table}/rows": async () => {
    const id = await tableItem();
    answered(
      await client.writeRows(id, "spend", {
        operations: Array.from({ length: LIMIT }, (_, i) => ({
          op: "put",
          values: { amount: i },
        })),
      }),
    );
    return async (page) =>
      answered(await client.listRows(id, "spend", page)) as unknown as Page;
  },
  "GET /items/{id}/tables/{table}/batches": async () => {
    const id = await tableItem();
    for (let i = 0; i < LIMIT; i++) {
      answered(
        await client.writeRows(id, "spend", {
          operations: [{ op: "put", values: { amount: i } }],
        }),
      );
    }
    return async (page) =>
      answered(await client.listBatches(id, "spend", page)) as unknown as Page;
  },
  "GET /items/{id}/versions": async () => {
    const [id] = await notes(1);
    // Each update leaves one snapshot behind.
    for (let version = 1; version <= LIMIT; version++) {
      answered(
        await client.updateItem(id!, {
          properties: { title: `history ${String(version)}` },
          version,
        }),
      );
    }
    return async (page) =>
      answered(await client.getVersions(id!, page)) as Page;
  },
  "GET /items/{id}/backrefs": async () => {
    const [target, ...sources] = await notes(1 + LIMIT);
    await edgesFrom(
      sources,
      sources.map(() => target!),
    );
    return async (page) =>
      answered(await client.listItemBackrefs(target!, page)) as Page;
  },
  "GET /audit": async () => {
    const [id] = await notes(1);
    for (let i = 0; i < LIMIT; i++) {
      answered(await client.addTags(id!, [`full-last-page-${String(i)}`]));
    }
    return async (page) =>
      answered(
        await client.listAudit({
          resource_id: id!,
          action: "item.tag",
          ...page,
        }),
      ) as Page;
  },
  "GET /search": async () => {
    const token = `fulllastpage${ctx.runId.replace(/[^a-z0-9]/gi, "")}`;
    await notes(LIMIT, token);
    return async (page) => answered(await client.search(token, page)) as Page;
  },
  "GET /views/{id}/items": async () => {
    const tag = `fulllastpageview${ctx.runId.replace(/[^a-z0-9]/gi, "")}`;
    const created = answered(
      await client.bulkItems({
        items: Array.from({ length: LIMIT }, (_, i) =>
          createNote({
            source: ctx.source,
            tags: [tag],
            properties: { title: `full-last-page view ${String(i)}` },
          }),
        ),
      }),
    );
    for (const entry of created.results) trackItem(ctx, String(entry.id));
    const view = await client.createView({
      title: "Full last page",
      query: { filter: `tags contains "${tag}"` },
    });
    expect(view.status, JSON.stringify(view.error)).toBe(201);
    trackView(ctx, view.data.item.id);
    return async (page) =>
      answered(await client.listViewItems(view.data.item.id, page)) as Page;
  },
  "GET /webhooks/{id}/deliveries": async (signal) => {
    const itemType = `mock.lastpage.${ctx.runId}`;
    answered(await client.registerType({ id: itemType, fields: {} }));
    const hook = answered(
      await client.createWebhook({
        url: receiver.hookUrl("full-last-page"),
        events: ["item.created"],
        type_filter: itemType,
      }),
    );
    trackWebhook(ctx, hook.id, client);
    const unrelated = answered(
      await client.createItem(createNote({ source: ctx.source })),
    );
    trackItem(ctx, unrelated.item.id);
    // One at a time: the bulk door sends nothing to a webhook unless asked
    // to with `enable_fanout`.
    const ids: string[] = [];
    for (let i = 0; i < LIMIT; i++) {
      const created = answered(
        await client.createItem({
          type: itemType,
          source: ctx.source,
          properties: {},
        }),
      );
      trackItem(ctx, created.item.id);
      ids.push(created.item.id);
    }
    for (const id of ids) {
      await receiver.waitFor(
        (r) => r.path === "/hook/full-last-page" && r.body.includes(id),
        signal,
      );
    }
    // The delivery is logged after the receiver answers, and the hook is
    // retired once all are logged so no later write adds an item.
    let logged = 0;
    for (let attempt = 0; attempt < 40 && logged < LIMIT; attempt++) {
      logged = answered(await client.listWebhookDeliveries(hook.id)).data
        .length;
      if (logged < LIMIT) await new Promise((r) => setTimeout(r, 250));
    }
    expect(logged).toBe(LIMIT);
    answered(await client.updateWebhook(hook.id, { active: false }));
    return async (page) =>
      answered(await client.listWebhookDeliveries(hook.id, page)) as Page;
  },
  "GET /connectors/{id}/runs": async () => {
    const own = await connector();
    const now = Date.now();
    for (let i = 0; i < LIMIT; i++) {
      answered(
        await own.client.reportConnectorRun({
          outcome: "succeeded",
          started_at: new Date(now - 2_000).toISOString(),
          finished_at: new Date(now - 1_000).toISOString(),
          summary: `run ${String(i)}`,
        }),
      );
    }
    return async (page) =>
      answered(await own.client.listConnectorRuns(own.id, page)) as Page;
  },
  "GET /connectors/{id}/deliveries": async () => {
    const own = await connector();
    const endpoint = answered(await own.client.createInboundEndpoint(own.id));
    for (let i = 0; i < LIMIT; i++) {
      const sent = await fetch(`${apiUrl}${endpoint.path}`, {
        method: "POST",
        body: `delivery ${String(i)}`,
      });
      expect(sent.status).toBe(202);
    }
    return async (page) =>
      answered(await own.client.listInboundDeliveries(own.id, page)) as Page;
  },
  "GET /connectors/{id}/agreements": async () => {
    const own = await connector();
    const rows = await notes(LIMIT, "agreement");
    answered(await own.client.takeConnectorHold(own.id, "full-last-page"));
    answered(
      await own.client.writeConnectorAgreements(own.id, {
        process: "full-last-page",
        set: rows.map((item_id) => ({ item_id, waiting: true, record: {} })),
      }),
    );
    return async (page) =>
      answered(await own.client.listConnectorAgreements(own.id, page)) as Page;
  },
  "GET /connectors/{id}/agreements/purged": async () => {
    const own = await connector();
    const rows = await notes(LIMIT, "purged");
    answered(await own.client.takeConnectorHold(own.id, "full-last-page"));
    answered(
      await own.client.writeConnectorAgreements(own.id, {
        process: "full-last-page",
        set: rows.map((item_id) => ({
          item_id,
          waiting: false,
          record: {},
          link: `of ${item_id}`,
        })),
      }),
    );
    for (const id of rows) {
      answered(await client.deleteItem(id));
      answered(await client.purgeItem(id));
    }
    return async (page) =>
      answered(await own.client.listPurgedLinks(own.id, page)) as Page;
  },
};

describe("a full last page answers a null cursor", () => {
  it("covers every door that takes a cursor and a limit", async () => {
    // Derived from the document, so a door that starts taking them
    // without a seed here turns this red.
    const document = await servedDocument();
    const cursorDoors = pageDoors(document).filter((door) => {
      const path = door.slice("GET ".length);
      const taken = (document.paths[path]?.get?.parameters ?? [])
        .filter((parameter) => parameter.in === "query")
        .map((parameter) => parameter.name);
      return ["cursor", "limit"].every((name) => taken.includes(name));
    });
    expect(cursorDoors).toHaveLength(20);
    expect(Object.keys(seeds).sort()).toEqual(cursorDoors.sort());
  });

  const seededDoors = Object.keys(seeds);
  it.for(seededDoors)(
    "%s answers null when the items fill the page exactly",
    { timeout: FRESH_SERVER_TIMEOUT_MS + 120_000 },
    async (door, { signal }) => {
      const read = await seeds[door]!(signal);

      const short = await read({ limit: LIMIT - 1 });
      expect(short.data, door).toHaveLength(LIMIT - 1);
      expect(short.next_cursor, door).not.toBeNull();
      const rest = await read({ limit: LIMIT, cursor: short.next_cursor! });
      expect(rest.data, door).toHaveLength(1);
      expect(rest.next_cursor, door).toBeNull();

      const full = await read({ limit: LIMIT });
      expect(full.data, door).toHaveLength(LIMIT);
      expect(full.next_cursor, door).toBeNull();
    },
  );
});
