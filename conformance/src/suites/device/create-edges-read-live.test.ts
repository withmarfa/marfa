import { randomUUID } from "node:crypto";
import { createServer, type Server } from "node:http";
import type { AddressInfo } from "node:net";
import { rmSync } from "node:fs";
import { dirname } from "node:path";
import { Readable } from "node:stream";
import { afterAll, afterEach, beforeAll, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import { CliDevice, newStore } from "../../device/cli-adapter.js";
import type { Outcome, QueuedWrite } from "../../device/protocol.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import {
  DAY_MS,
  movedClock,
  QUIET_SCHEDULE,
  quiet,
  runJob,
} from "../../utils/moved-clock.js";
import { cleanup, createTestContext, trackItem } from "../../utils/setup.js";
import { requireBinary } from "./harness.js";

const TYPE = "references";

let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;
let apiKey: string;
/** Notes every link leads to. */
let a: string;
let b: string;
let c: string;
const stores: string[] = [];
const proxies: Server[] = [];
let fresh: FreshServer | undefined;

beforeAll(async () => {
  ({ client, ctx, apiUrl, apiKey } = await createTestContext(
    "device",
    "create-edges-read",
  ));
  a = await note();
  b = await note();
  c = await note();
});
afterEach(() => {
  for (const store of stores.splice(0))
    rmSync(dirname(store), { recursive: true, force: true });
});
afterAll(async () => {
  for (const proxy of proxies) {
    proxy.closeAllConnections();
    await new Promise<void>((resolve) => proxy.close(() => resolve()));
  }
  if (fresh) await fresh.stop();
  if (ctx) await cleanup(ctx);
}, FRESH_SERVER_TIMEOUT_MS);

function value<T>(outcome: Outcome<T>): T {
  expect(outcome.ok, JSON.stringify(outcome)).toBe(true);
  if (!outcome.ok) throw new Error(outcome.refusal.raw);
  return outcome.value;
}

async function note(
  fields: { tier?: "feed" | "library"; source_id?: string } = {},
): Promise<string> {
  const made = await client.createItem({
    type: "core.note",
    tier: "library",
    source: ctx.source,
    properties: { title: "theirs" },
    ...fields,
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  trackItem(ctx, made.data.item.id);
  return made.data.item.id;
}

async function draw(
  from: string,
  to: string,
  properties: Record<string, unknown> = {},
): Promise<{ id: string; version: number }> {
  const made = await client.createEdge({
    from_id: from,
    to_id: to,
    edge_type: TYPE,
    properties,
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  return made.data.edge;
}

/** An item under a natural key that holds links to `targets`, drawn by a key other than the device's. */
async function linked(
  tier: "feed" | "library",
  ...targets: string[]
): Promise<{ id: string; key: string }> {
  const key = `linked-${randomUUID()}`;
  const id = await note({ tier, source_id: key });
  for (const target of targets) await draw(id, target);
  return { id, key };
}

/** A device whose copy holds the library alone. */
async function deviceOf(url = apiUrl, key = apiKey): Promise<CliDevice> {
  const store = newStore("create-edges-read");
  stores.push(store);
  const device = new CliDevice({
    binary: requireBinary(),
    store,
    url,
    key,
  });
  value(await device.hydrate(["core.note"], "library"));
  return device;
}

async function save(
  device: CliDevice,
  key: string,
  targets: string[],
  fields: { tier?: "feed" | "library"; id?: string; source?: string } = {},
): Promise<QueuedWrite> {
  return value(
    await device.create({
      type: "core.note",
      source: ctx.source,
      sourceId: key,
      properties: { title: "saved here" },
      edges: { [TYPE]: targets },
      ...fields,
    }),
  );
}

async function verdictOf(device: CliDevice, id: string) {
  const write = value(await device.queue()).find((queued) => queued.id === id);
  return [write?.verdict, write?.reason ?? null];
}

async function served(id: string) {
  const item = await client.getItem(id);
  expect(item.ok, JSON.stringify(item.error)).toBe(true);
  const links = await client.listItemEdges(id, { edge_type: TYPE, limit: 500 });
  expect(links.ok, JSON.stringify(links.error)).toBe(true);
  return {
    title: item.data.item.properties.title,
    links: links.data.data
      .filter((edge) => edge.from_id === id)
      .map((edge) => edge.to_id)
      .sort(),
  };
}

interface SentCreate {
  body: string;
  replayed: boolean;
  code: string | null;
}

/** A way to `target` that loses the answer to each create of one item while `fate.lose` is set, after the server has taken it. */
async function losing(
  target: string,
  fate: { lose: boolean },
): Promise<{ url: string; sent: SentCreate[] }> {
  const sent: SentCreate[] = [];
  const listener = createServer((request, response) => {
    void (async () => {
      const chunks: Buffer[] = [];
      for await (const chunk of request) chunks.push(Buffer.from(chunk));
      const body = Buffer.concat(chunks);
      const headers = new Headers();
      for (const [name, held] of Object.entries(request.headers))
        if (
          held !== undefined &&
          !["host", "connection", "content-length"].includes(name)
        )
          headers.set(name, Array.isArray(held) ? held.join(", ") : held);
      const upstream = await fetch(`${target}${request.url}`, {
        method: request.method,
        headers,
        ...(body.length === 0 ? {} : { body }),
        redirect: "manual",
      });
      if (request.method === "POST" && request.url === "/items") {
        sent.push({
          body: body.toString(),
          replayed: upstream.headers.get("idempotency-replayed") === "true",
          code: upstream.headers.get("x-error-code"),
        });
        if (fate.lose) {
          await upstream.arrayBuffer();
          request.socket.destroy();
          return;
        }
      }
      const returned: Record<string, string> = {};
      upstream.headers.forEach((kept, name) => {
        if (
          !["content-length", "content-encoding", "transfer-encoding"].includes(
            name,
          )
        )
          returned[name] = kept;
      });
      response.writeHead(upstream.status, returned);
      if (upstream.body === null) {
        response.end();
        return;
      }
      const stream = Readable.fromWeb(upstream.body as never);
      stream.on("error", () => response.destroy());
      response.on("close", () => stream.destroy());
      stream.pipe(response);
    })().catch(() => response.destroy());
  });
  await new Promise<void>((resolve) =>
    listener.listen(0, "127.0.0.1", resolve),
  );
  proxies.push(listener);
  const { port } = listener.address() as AddressInfo;
  return { url: `http://127.0.0.1:${String(port)}`, sent };
}

const REFUSED = ["refused", "version_conflict"];
const ACCEPTED = ["accepted", null];

it("deletes no edge the copy did not show with a create by natural key, and refuses the create", async () => {
  for (const tier of [undefined, "feed"] as const) {
    const unheld = await linked("feed", a, b);
    const device = await deviceOf();
    const saved = await save(device, unheld.key, [c], tier ? { tier } : {});
    value(await device.drain());
    expect(await verdictOf(device, saved.id), tier).toEqual(REFUSED);
    expect(await served(unheld.id), tier).toEqual({
      title: "theirs",
      links: [a, b].sort(),
    });

    const held = await linked("library", a);
    value(await device.catchUp());
    expect(value(await device.edgesFrom(held.id))).toHaveLength(1);
    await draw(held.id, b);
    const again = await save(device, held.key, [c], tier ? { tier } : {});
    value(await device.drain());
    expect(await verdictOf(device, again.id), tier).toEqual(REFUSED);
    expect(await served(held.id), tier).toEqual({
      title: "theirs",
      links: [a, b].sort(),
    });
  }
}, 60_000);

it("takes a create by natural key that names every edge its item holds, with or without another, whether or not the copy holds the item", async () => {
  for (const tier of ["feed", "library"] as const)
    for (const targets of [
      [a, b],
      [a, b, c],
    ]) {
      const item = await linked(tier, a, b);
      const device = await deviceOf();
      const saved = await save(device, item.key, targets);
      value(await device.drain());
      expect(await verdictOf(device, saved.id), tier).toEqual(ACCEPTED);
      expect(await served(item.id), tier).toEqual({
        title: "saved here",
        links: [...targets].sort(),
      });
    }
}, 60_000);

it("removes an edge the copy showed when a create by natural key left it out", async () => {
  for (const tier of [undefined, "library"] as const) {
    const item = await linked("library", a, b);
    const device = await deviceOf();
    const saved = await save(device, item.key, [c], tier ? { tier } : {});
    value(await device.drain());
    expect(await verdictOf(device, saved.id), tier).toEqual(ACCEPTED);
    expect(await served(item.id), tier).toEqual({
      title: "saved here",
      links: [c],
    });
  }
}, 60_000);

it("deletes no edge another writer changed since the copy showed it with a create by natural key", async () => {
  const key = `linked-${randomUUID()}`;
  const id = await note({ source_id: key });
  const edge = await draw(id, a);
  const device = await deviceOf();
  const saved = await save(device, key, [c]);
  const changed = await client.updateEdge(edge.id, {
    version: edge.version,
    properties: { note: "their note" },
  });
  expect(changed.ok, JSON.stringify(changed.error)).toBe(true);
  value(await device.drain());
  expect(await verdictOf(device, saved.id)).toEqual(REFUSED);
  expect((await served(id)).links).toEqual([a]);
});

it("keeps the edges of the device that drained first where two save one natural key offline with different edges", async () => {
  const key = `linked-${randomUUID()}`;
  const [first, second] = [await deviceOf(), await deviceOf()];
  const one = await save(first, key, [a]);
  const two = await save(second, key, [b]);
  value(await first.drain());
  value(await second.drain());
  expect(await verdictOf(first, one.id)).toEqual(ACCEPTED);
  expect(await verdictOf(second, two.id)).toEqual(REFUSED);
  const landed = value(await first.queue()).at(0)?.item_id ?? "";
  trackItem(ctx, landed);
  expect((await served(landed)).links).toEqual([a]);
});

it("takes a create by natural key behind this device's own writes to the edges it replaces", async () => {
  const device = await deviceOf();
  // Naming no source, a create falls under the key's own.
  for (const source of [ctx.source, undefined]) {
    const key = `linked-${randomUUID()}`;
    await save(device, key, [a], { source });
    const again = await save(device, key, [b], { source });
    value(await device.drain());
    expect(await verdictOf(device, again.id), source).toEqual(ACCEPTED);
    const landed = value(await device.queue()).at(-1)?.item_id ?? "";
    trackItem(ctx, landed);
    expect((await served(landed)).links, source).toEqual([b]);
  }

  const item = await linked("library", a, b);
  value(await device.catchUp());
  const shown = value(await device.edgesFrom(item.id));
  const to = (target: string) =>
    shown.find((edge) => edge.to_id === target)?.id ?? "";
  value(
    await device.updateEdge(to(a), {
      version: 1,
      properties: { note: "mine" },
    }),
  );
  value(await device.deleteEdge(to(b)));
  value(await device.createEdge({ source: item.id, target: c, type: TYPE }));
  const last = await save(device, item.key, [b]);
  value(await device.drain());
  expect(await verdictOf(device, last.id)).toEqual(ACCEPTED);
  expect((await served(item.id)).links).toEqual([b]);
}, 60_000);

it("reads every edge of an item that holds more than one page of them before it sends a create by its natural key", async () => {
  const key = `linked-${randomUUID()}`;
  const id = await note({ tier: "feed", source_id: key });
  const targets: string[] = [];
  for (let at = 0; at < 60; at += 1) {
    const target = await note();
    targets.push(target);
    await draw(id, target);
  }
  const device = await deviceOf();
  const saved = await save(device, key, targets);
  value(await device.drain());
  expect(await verdictOf(device, saved.id)).toEqual(ACCEPTED);
  expect(await served(id)).toEqual({
    title: "saved here",
    links: [...targets].sort(),
  });
}, 60_000);

it("replaces the edges of an item with a create by its natural key made again once the copy shows them", async () => {
  const item = await linked("library", a);
  const device = await deviceOf();
  await draw(item.id, b);
  const refused = await save(device, item.key, [c]);
  value(await device.drain());
  expect(await verdictOf(device, refused.id)).toEqual(REFUSED);

  value(await device.catchUp());
  const again = await save(device, item.key, [c]);
  value(await device.drain());
  expect(await verdictOf(device, again.id)).toEqual(ACCEPTED);
  expect((await served(item.id)).links).toEqual([c]);
}, 60_000);

it("judges a create blocked for the edges of the item it names by what the copy shows when it is released", async () => {
  const item = await linked("library", a);
  const device = await deviceOf();
  await draw(item.id, b);
  const saved = await save(device, item.key, [c], { id: item.id });
  value(await device.drain());
  const blocked = ["blocked", "conflict_unresolved"];
  expect(await verdictOf(device, saved.id)).toEqual(blocked);

  value(await device.catchUp());
  value(await device.release({ id: saved.id }));
  await draw(item.id, (await linked("library")).id);
  value(await device.drain());
  expect(await verdictOf(device, saved.id)).toEqual(blocked);
  expect((await served(item.id)).links).toHaveLength(3);

  value(await device.catchUp());
  value(await device.release({ id: saved.id }));
  value(await device.drain());
  expect(await verdictOf(device, saved.id)).toEqual(ACCEPTED);
  expect((await served(item.id)).links).toEqual([c]);
}, 60_000);

it("sends a create by natural key whose answer was lost again as it first went, and it is taken", async () => {
  const fate = { lose: true };
  const { url, sent } = await losing(apiUrl, fate);
  const item = await linked("feed", a);
  const device = await deviceOf(url);
  const saved = await save(device, item.key, [a, b]);
  value(await device.drain());
  expect(await verdictOf(device, saved.id)).toEqual([null, null]);
  await draw(item.id, c);
  fate.lose = false;
  value(await device.drain());
  expect(await verdictOf(device, saved.id)).toEqual(ACCEPTED);
  expect(sent.map((one) => [one.body, one.replayed])).toEqual([
    [sent[0]?.body, false],
    [sent[0]?.body, true],
  ]);
  expect(await served(item.id)).toEqual({
    title: "saved here",
    links: [a, b, c].sort(),
  });
});

it(
  "accepts a create by natural key sent again once the server keeps no answer under its key, where the item holds what the create sent, and refuses one another writer overtook",
  async ({ signal }) => {
    // A server of its own: it sets the event log's retention and runs its cleanup, which are the instance's.
    fresh = await bootFreshServer("device-create-edges-read", QUIET_SCHEDULE);
    const server = fresh;
    await quiet(server, ["event-log-cleanup"], signal);
    const writer = new MarfaClient({
      baseUrl: server.apiUrl,
      apiKey: server.workingKey,
    });
    const made = async (sourceId?: string): Promise<string> => {
      const item = await writer.createItem({
        type: "core.note",
        tier: "library",
        properties: { title: "theirs" },
        ...(sourceId ? { source_id: sourceId } : {}),
      });
      expect(item.ok, JSON.stringify(item.error)).toBe(true);
      return item.data.item.id;
    };
    const targets = [await made(), await made(), await made()];
    const linksOf = async (id: string) =>
      (await writer.listItemEdges(id, { edge_type: TYPE })).data.data.map(
        (edge) => edge.to_id,
      );
    const fate = { lose: true };
    const { url, sent } = await losing(server.apiUrl, fate);
    const lost = [];
    for (const key of ["stands", "overtaken"]) {
      const id = await made(key);
      const device = await deviceOf(url, server.workingKey);
      const write = value(
        await device.create({
          type: "core.note",
          sourceId: key,
          properties: { title: "saved here" },
          edges: { [TYPE]: [targets[0] ?? ""] },
        }),
      );
      value(await device.drain());
      expect(await verdictOf(device, write.id)).toEqual([null, null]);
      expect(await linksOf(id)).toEqual([targets[0]]);
      lost.push({ id, device, write });
    }
    const drawn = await writer.createEdge({
      from_id: lost[1]?.id ?? "",
      to_id: targets[1] ?? "",
      edge_type: TYPE,
    });
    expect(drawn.ok, JSON.stringify(drawn.error)).toBe(true);

    // The server keeps the answers under an Idempotency-Key only as long as the event log.
    const set = await writer.patchConfig({ event_log_retention_days: 1 });
    expect(set.status, JSON.stringify(set.error)).toBe(200);
    await movedClock(server).advance(2 * DAY_MS);
    const swept = await runJob(server, "event-log-cleanup", signal);
    expect(swept.outcome, String(swept.error)).toBe("succeeded");

    fate.lose = false;
    const verdicts = [];
    for (const { device, write } of lost) {
      value(await device.drain());
      verdicts.push(await verdictOf(device, write.id));
    }
    expect(
      sent.slice(2).map((one) => [one.replayed, one.code]),
      "the server answered from a kept answer, so nothing below is about a create meeting its own edges",
    ).toEqual([
      [false, "version_conflict"],
      [false, "version_conflict"],
    ]);
    expect(verdicts).toEqual([ACCEPTED, REFUSED]);
    expect(await linksOf(lost[1]?.id ?? "")).toHaveLength(2);
  },
  4 * FRESH_SERVER_TIMEOUT_MS,
);
