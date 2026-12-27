import { randomUUID } from "node:crypto";
import { rmSync } from "node:fs";
import { dirname } from "node:path";
import { afterAll, afterEach, beforeAll, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import { CliDevice, newStore } from "../../device/cli-adapter.js";
import type { Outcome, QueuedWrite } from "../../device/protocol.js";
import {
  type CreateProxy,
  createProxy,
  type Fate,
} from "../../utils/create-proxy.js";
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
import {
  cleanup,
  createTestContext,
  trackItem,
  trackKey,
} from "../../utils/setup.js";
import {
  connect,
  issuerOrigin,
  registerApp,
  signIn,
} from "../../utils/signed-in.js";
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
const proxies: CreateProxy[] = [];
const servers: FreshServer[] = [];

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
  for (const proxy of proxies) await proxy.stop();
  for (const server of servers) await server.stop();
  if (ctx) await cleanup(ctx);
}, 2 * FRESH_SERVER_TIMEOUT_MS);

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

async function proxied(
  ...args: Parameters<typeof createProxy>
): Promise<CreateProxy> {
  const proxy = await createProxy(...args);
  proxies.push(proxy);
  return proxy;
}

const REFUSED = ["refused", "version_conflict"];
const ACCEPTED = ["accepted", null];

it("keeps each edge the copy did not show with a create by natural key, and lands the rest of the create and the edits behind it", async () => {
  for (const tier of [undefined, "library"] as const) {
    const at = `tier ${tier ?? "not named"}`;
    const device = await deviceOf();
    const unheld = await linked("library", a, b);
    const saved = await save(device, unheld.key, [c], tier ? { tier } : {});
    value(
      await device.update(saved.item_id ?? "", {
        version: 0,
        properties: { body: "typed offline" },
      }),
    );
    value(await device.drain());
    expect(value(await device.queue()), at).toMatchObject([
      { verdict: "accepted" },
      { verdict: "accepted" },
    ]);
    expect(await served(unheld.id), at).toEqual({
      title: "saved here",
      links: [a, b, c].sort(),
    });

    const held = await linked("library", a);
    value(await device.catchUp());
    expect(value(await device.edgesFrom(held.id))).toHaveLength(1);
    await draw(held.id, b);
    const again = await save(device, held.key, [c], tier ? { tier } : {});
    value(await device.drain());
    expect(await verdictOf(device, again.id), at).toEqual(ACCEPTED);
    expect(await served(held.id), at).toEqual({
      title: "saved here",
      links: [b, c].sort(),
    });
  }
}, 60_000);

it("saves an item twice with a key that cannot read the item an unseen edge leads to, and keeps the edge", async () => {
  const source = `${ctx.source}-one-type`;
  const minted = await client.createKey({
    label: source,
    source,
    type_permissions: { "core.note": "write" },
    edge_permissions: { "*": "write" },
  });
  expect(minted.ok, JSON.stringify(minted.error)).toBe(true);
  trackKey(ctx, minted.data.id);
  const device = await deviceOf(apiUrl, minted.data.key);
  const key = `one-type-${randomUUID()}`;
  const saveWith = async (target: string): Promise<string> => {
    const write = value(
      await device.create({
        type: "core.note",
        sourceId: key,
        properties: { title: "saved here" },
        edges: { [TYPE]: [target] },
      }),
    );
    value(await device.drain());
    expect(await verdictOf(device, write.id)).toEqual(ACCEPTED);
    return value(await device.queue()).at(-1)?.item_id ?? "";
  };
  const id = await saveWith(a);
  trackItem(ctx, id);
  for (const target of [b, c]) {
    value(await device.catchUp());
    const hidden = await client.createItem({
      type: "core.bookmark",
      tier: "library",
      source: ctx.source,
      properties: { url: `https://example.com/${randomUUID()}` },
    });
    expect(hidden.ok, JSON.stringify(hidden.error)).toBe(true);
    trackItem(ctx, hidden.data.item.id);
    await draw(id, hidden.data.item.id);

    await saveWith(target);

    expect((await served(id)).links).toEqual(
      [target, hidden.data.item.id].sort(),
    );
  }
});

it("keeps an edge the copy did not show to an item in the bin", async () => {
  const device = await deviceOf();
  const target = await note();
  const item = await linked("library", target);
  const removed = await client.deleteItem(target);
  expect(removed.ok, JSON.stringify(removed.error)).toBe(true);
  const saved = await save(device, item.key, [c]);
  value(await device.drain());
  expect(await verdictOf(device, saved.id)).toEqual(ACCEPTED);
  expect((await served(item.id)).links).toEqual([c, target].sort());
});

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

it("keeps a link this device made after a create by natural key, though the copy had shown another to the same item and the link's answer is let go before the create lands", async () => {
  let down = true;
  const proxy = await proxied(apiUrl, () => (down ? "drop" : "pass"));
  const others = await Promise.all(Array.from({ length: 8 }, () => note()));
  const item = await linked("library", a);
  const device = await deviceOf(proxy.url);
  const [shown] = value(await device.edgesFrom(item.id));
  value(await device.deleteEdge(shown?.id ?? ""));
  const saved = await save(device, item.key, [c]);
  value(await device.drain());

  value(await device.createEdge({ source: item.id, target: a, type: TYPE }));
  value(await device.createEdge({ source: item.id, target: b, type: TYPE }));
  // Enough links for a page, which lands though the create ahead of them does not (`queue-and-verdicts/create-pages`).
  for (const source of others)
    for (const target of others.filter((other) => other !== source))
      value(await device.createEdge({ source, target, type: TYPE }));
  value(await device.drain());
  expect((await served(item.id)).links).toEqual([a, b].sort());
  value(await device.forget());
  expect(value(await device.queue()).map(({ id }) => id)).toEqual([saved.id]);

  down = false;
  value(await device.drain());
  expect(await verdictOf(device, saved.id)).toEqual(ACCEPTED);
  expect((await served(item.id)).links).toEqual([a, b, c].sort());
}, 60_000);

/** Notes with no link between them, for `linkOthers`. A copy holds those made before it is filled. */
const unlinked = () => Promise.all(Array.from({ length: 9 }, () => note()));

/** Links between other notes: 50 waiting creates of links make a page, which goes ahead of every other write (`queue-and-verdicts/create-pages`). */
async function linkOthers(
  device: CliDevice,
  others: string[],
  count: number,
): Promise<void> {
  const pairs = others.flatMap((source) =>
    others
      .filter((target) => target !== source)
      .map((target) => ({ source, target, type: TYPE })),
  );
  for (const link of pairs.slice(0, count))
    value(await device.createEdge(link));
}

/** Removes the link to `target` that the copy shows for a create still waiting. */
async function removeDrawn(
  device: CliDevice,
  saved: QueuedWrite,
  target: string,
): Promise<QueuedWrite> {
  const drawn = value(await device.edgesFrom(saved.item_id ?? "")).find(
    (edge) => edge.to_id === target,
  );
  expect(drawn?.version, "the copy shows the link the create draws").toBe(0);
  return value(await device.deleteEdge(drawn?.id ?? ""));
}

it("keeps a link made again after a removal of the one a create by natural key drew, in a page or not, and removes one nobody made again", async () => {
  for (const count of [48, 49]) {
    const at = `${String(count)} other links`;
    const again = await linked("library");
    const gone = await linked("library");
    const others = await unlinked();
    const device = await deviceOf();
    for (const item of [again, gone])
      await removeDrawn(device, await save(device, item.key, [b]), b);
    value(await device.createEdge({ source: again.id, target: b, type: TYPE }));
    await linkOthers(device, others, count);
    value(await device.drain());

    expect((await served(again.id)).links, at).toEqual([b]);
    expect((await served(gone.id)).links, at).toEqual([]);
    expect(
      value(await device.edgesFrom(again.id)).map((edge) => edge.to_id),
      at,
    ).toEqual([b]);
    expect(
      new Set(value(await device.queue()).map((write) => write.verdict)),
      at,
    ).toEqual(new Set(["accepted"]));
  }
}, 60_000);

it("keeps another writer's link this device made again after removing it, and removes one it made again and removed, while a create by natural key waits", async () => {
  // A key that does not claim the items' source yet, so the creates by natural key wait while the links go.
  const source = `${ctx.source}-waiting`;
  const minted = await client.createKey({
    label: source,
    source,
    type_permissions: { "*": "write" },
    edge_permissions: { "*": "write" },
  });
  expect(minted.ok, JSON.stringify(minted.error)).toBe(true);
  trackKey(ctx, minted.data.id);
  const kept = await linked("library");
  const removed = await linked("library");
  const device = await deviceOf(apiUrl, minted.data.key);
  const creates: QueuedWrite[] = [];
  const links: QueuedWrite[] = [];
  for (const item of [kept, removed]) {
    // Another writer's link the copy has not seen, which the server refuses the device's own create of.
    await draw(item.id, b);
    const saved = await save(device, item.key, [b]);
    await removeDrawn(device, saved, b);
    const link = value(
      await device.createEdge({ source: item.id, target: b, type: TYPE }),
    );
    creates.push(saved);
    links.push(link);
  }
  value(await device.deleteEdge(links[1]?.edge_id ?? ""));
  value(await device.drain());
  for (const { id } of creates)
    expect(await verdictOf(device, id)).toEqual([
      "blocked",
      "credential_refused",
    ]);
  for (const { id } of links)
    expect(await verdictOf(device, id)).toEqual([
      "refused",
      "edge_constraint_violation",
    ]);

  const granted = await client.updateKey(minted.data.id, {
    sources: [ctx.source],
  });
  expect(granted.ok, JSON.stringify(granted.error)).toBe(true);
  value(await device.drain());

  expect((await served(kept.id)).links).toEqual([b]);
  expect((await served(removed.id)).links).toEqual([]);
}, 60_000);

it("keeps a link made after a create by natural key that waits, and after a removal of the link it drew, though the queue is cleared between them", async () => {
  let down = true;
  const proxy = await proxied(apiUrl, () => (down ? "drop" : "pass"));
  const removed = await linked("library");
  const left = await linked("library");
  const others = await unlinked();
  const device = await deviceOf(proxy.url);
  const waiting = [await save(device, removed.key, [b])];
  waiting.push(await removeDrawn(device, waiting[0]!, b));
  waiting.push(await save(device, left.key, [b]));
  waiting.push(await save(device, left.key, [c]));
  for (const { id } of [removed, left])
    waiting.push(
      value(await device.createEdge({ source: id, target: b, type: TYPE })),
    );
  await linkOthers(device, others, 48);
  value(await device.drain());
  // The witness: the links reached the server ahead of the creates.
  for (const { id } of [removed, left])
    expect((await served(id)).links).toEqual([b]);
  value(await device.forget());
  expect(value(await device.queue()).map(({ id }) => id)).toEqual(
    waiting.map(({ id }) => id),
  );

  down = false;
  value(await device.drain());
  expect((await served(removed.id)).links).toEqual([b]);
  expect((await served(left.id)).links).toEqual([b, c].sort());
  value(await device.forget());
  expect(value(await device.queue())).toEqual([]);
}, 60_000);

it("removes a link this device made and another client made first, when a create by natural key behind it leaves it out", async () => {
  const item = await linked("library");
  const device = await deviceOf();
  value(await device.createEdge({ source: item.id, target: b, type: TYPE }));
  await draw(item.id, b);
  const saved = await save(device, item.key, [a]);
  value(await device.drain());
  expect(await verdictOf(device, saved.id)).toEqual(ACCEPTED);
  expect((await served(item.id)).links).toEqual([a]);
});

it("keeps an edge another writer changed since the copy showed it with a create by natural key", async () => {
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
  expect(await verdictOf(device, saved.id)).toEqual(ACCEPTED);
  expect((await served(id)).links).toEqual([a, c].sort());
  const kept = await client.getEdge(edge.id);
  expect(kept.data.edge.properties).toEqual({ note: "their note" });
});

it("keeps the edges of both devices where two save one natural key offline with different edges", async () => {
  const key = `linked-${randomUUID()}`;
  const [first, second] = [await deviceOf(), await deviceOf()];
  const one = await save(first, key, [a]);
  const two = await save(second, key, [b]);
  value(await first.drain());
  value(await second.drain());
  expect(await verdictOf(first, one.id)).toEqual(ACCEPTED);
  expect(await verdictOf(second, two.id)).toEqual(ACCEPTED);
  const landed = value(await first.queue()).at(0)?.item_id ?? "";
  trackItem(ctx, landed);
  expect((await served(landed)).links).toEqual([a, b].sort());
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

it("removes an edge it kept with a create by natural key made again once the copy shows it", async () => {
  const item = await linked("library", a);
  const device = await deviceOf();
  await draw(item.id, b);
  await save(device, item.key, [c]);
  value(await device.drain());
  expect((await served(item.id)).links).toEqual([b, c].sort());

  value(await device.catchUp());
  const again = await save(device, item.key, [c]);
  value(await device.drain());
  expect(await verdictOf(device, again.id)).toEqual(ACCEPTED);
  expect((await served(item.id)).links).toEqual([c]);
}, 60_000);

it("refuses a create by natural key whose edge cannot stand beside one the copy did not show, until the copy shows it", async () => {
  // An item holds one edge of this type.
  const one = "excerpt-of";
  const links = async (id: string) =>
    (await client.listItemEdges(id, { edge_type: one })).data.data.map(
      (edge) => edge.to_id,
    );
  for (const named of [false, true]) {
    const item = await linked("library");
    const device = await deviceOf();
    const drawn = await client.createEdge({
      from_id: item.id,
      to_id: a,
      edge_type: one,
    });
    expect(drawn.ok, JSON.stringify(drawn.error)).toBe(true);
    const make = async () =>
      value(
        await device.create({
          type: "core.note",
          source: ctx.source,
          sourceId: item.key,
          properties: { title: "saved here" },
          edges: { [one]: [b] },
          ...(named ? { id: item.id } : {}),
        }),
      );
    const saved = await make();
    value(await device.drain());
    expect(await verdictOf(device, saved.id)).toEqual(
      named ? ["blocked", "conflict_unresolved"] : REFUSED,
    );
    expect(await links(item.id)).toEqual([a]);

    value(await device.catchUp());
    if (named) value(await device.release({ id: saved.id }));
    const last = named ? saved : await make();
    value(await device.drain());
    expect(await verdictOf(device, last.id)).toEqual(ACCEPTED);
    expect(await links(item.id)).toEqual([b]);
  }
}, 60_000);

it("reads the edges again and sends a create by natural key again where another writer draws one after the read, and stops after four sends", async () => {
  let drawing = 0;
  let item = "";
  const proxy = await proxied(apiUrl, async (body): Promise<Fate> => {
    if (drawing > 0 && body.read_edges !== undefined) {
      drawing -= 1;
      await draw(item, await note());
    }
    return "pass";
  });
  for (const [races, verdict] of [
    [1, ACCEPTED],
    [3, ACCEPTED],
    [4, REFUSED],
  ] as const) {
    const held = await linked("library", a);
    item = held.id;
    const device = await deviceOf(proxy.url);
    const saved = await save(device, held.key, [c]);
    drawing = races;
    const before = proxy.sent.length;
    value(await device.drain());
    drawing = 0;
    expect(await verdictOf(device, saved.id), String(races)).toEqual(verdict);
    expect(proxy.sent.length - before, String(races)).toBe(
      Math.min(races + 1, 4),
    );
    const { links } = await served(held.id);
    expect(links, String(races)).toHaveLength(races + 1);
    expect(links.includes(a), String(races)).toBe(verdict === REFUSED);
  }
}, 60_000);

it("reads the edges under a natural key again once an edit in the queue ahead has moved another item onto it", async () => {
  const device = await deviceOf();
  const item = await linked("library", a);
  value(await device.catchUp());
  const [first, onto] = [`linked-${randomUUID()}`, `linked-${randomUUID()}`];
  const ahead = await save(device, first, [a]);
  value(
    await device.attempt([
      ...["items", "update", item.id, "--version", "1"],
      ...["--properties", "{}", "--source-id", onto],
    ]),
  );
  const saved = await save(device, onto, [c]);
  value(await device.drain());
  expect(await verdictOf(device, saved.id)).toEqual(ACCEPTED);
  expect((await served(item.id)).links).toEqual([c]);
  const made = value(await device.queue()).find(({ id }) => id === ahead.id);
  trackItem(ctx, made?.item_id ?? "");
}, 60_000);

it("replaces the edges the copy showed with a create queued before the device knew its key's source", async () => {
  const item = await linked("library", a);
  const device = await deviceOf();
  await draw(item.id, b);
  const saved = value(
    await device.attempt([
      ...["items", "create", "--type", "core.note", "--source-id", item.key],
      ...["--properties", '{"title":"saved here"}'],
      ...["--edges", JSON.stringify({ [TYPE]: [c] })],
    ]),
  ) as QueuedWrite;
  value(await device.drain());
  expect(await verdictOf(device, saved.id)).toEqual(ACCEPTED);
  expect((await served(item.id)).links).toEqual([b, c].sort());
});

it(
  "saves an item by natural key under an app's token, which the server names no source for, keeping the edges the copy did not show",
  async () => {
    // A server of its own: an app is registered with the instance.
    const server = await bootFreshServer("device-create-edges-app");
    servers.push(server);
    const writer = new MarfaClient({
      baseUrl: server.apiUrl,
      apiKey: server.workingKey,
    });
    const made = async () =>
      (
        await writer.createItem({
          type: "core.note",
          tier: "library",
          properties: { title: "target" },
        })
      ).data.item.id;
    const [one, two, three] = [await made(), await made(), await made()];
    const origin = await issuerOrigin(server);
    const cookie = await signIn(server, origin);
    const scope = "content:read content:write edge.*:read edge.*:write";
    const app = await registerApp(server, scope);
    const token =
      (await connect(server, origin, cookie, app, scope)).access_token ?? "";
    const saveIn = async (device: CliDevice, targets: string[]) => {
      const write = value(
        await device.create({
          type: "core.note",
          sourceId: "saved",
          properties: { title: "saved here" },
          edges: { [TYPE]: targets },
        }),
      );
      value(await device.drain());
      value(await device.catchUp());
      expect(await verdictOf(device, write.id)).toEqual(ACCEPTED);
      const id = value(await device.queue()).at(-1)?.item_id ?? "";
      const links = await writer.listItemEdges(id, { edge_type: TYPE });
      return { id, links: links.data.data.map((edge) => edge.to_id).sort() };
    };
    const first = await deviceOf(server.apiUrl, token);
    const { id } = await saveIn(first, [one]);
    expect((await saveIn(first, [one])).links).toEqual([one]);

    // This copy never saw an answer that names the app's source.
    const second = await deviceOf(server.apiUrl, token);
    const drawn = await writer.createEdge({
      from_id: id,
      to_id: two,
      edge_type: TYPE,
    });
    expect(drawn.ok, JSON.stringify(drawn.error)).toBe(true);
    expect((await saveIn(second, [three])).links).toEqual([two, three].sort());
    expect((await saveIn(second, [three])).links).toEqual([three]);
  },
  2 * FRESH_SERVER_TIMEOUT_MS,
);

it("sends a create by natural key whose answer was lost again as it first went, and it is taken", async () => {
  let lose = true;
  const { url, sent } = await proxied(apiUrl, () => (lose ? "lose" : "pass"));
  const item = await linked("feed", a);
  const device = await deviceOf(url);
  const saved = await save(device, item.key, [b]);
  value(await device.drain());
  expect(await verdictOf(device, saved.id)).toEqual([null, null]);
  await draw(item.id, c);
  lose = false;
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
    const server = await bootFreshServer(
      "device-create-edges-read",
      QUIET_SCHEDULE,
    );
    servers.push(server);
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
    const targets = [await made(), await made()] as const;
    const linksOf = async (id: string) =>
      (await writer.listItemEdges(id, { edge_type: TYPE })).data.data.map(
        (edge) => edge.to_id,
      );
    let lose = true;
    const { url, sent } = await proxied(server.apiUrl, () =>
      lose ? "lose" : "pass",
    );
    const lost = [];
    for (const [key, held] of [
      ["stands", true],
      // The server takes no place on an item a create lands on.
      ["stands with a place", false],
      ["drawn to since", true],
      ["retitled since", true],
    ] as const) {
      const early = held ? await made(key) : "";
      const device = await deviceOf(url, server.workingKey);
      const id = early || (await made(key));
      const write = value(
        await device.create({
          type: "core.note",
          sourceId: key,
          properties: { title: "saved here" },
          edges: { [TYPE]: [targets[0]] },
          ...(held ? {} : { captureLatitude: 51.5, captureLongitude: -0.1 }),
        }),
      );
      value(await device.drain());
      expect(await verdictOf(device, write.id)).toEqual([null, null]);
      expect(await linksOf(id)).toEqual([targets[0]]);
      lost.push({ key, id, device, write });
    }
    const drawn = await writer.createEdge({
      from_id: lost[2]?.id ?? "",
      to_id: targets[1],
      edge_type: TYPE,
    });
    expect(drawn.ok, JSON.stringify(drawn.error)).toBe(true);
    const retitled = await writer.updateItem(lost[3]?.id ?? "", {
      version: 2,
      properties: { title: "theirs since" },
    });
    expect(retitled.ok, JSON.stringify(retitled.error)).toBe(true);

    // The server keeps the answers under an Idempotency-Key only as long as the event log.
    const set = await writer.patchConfig({ event_log_retention_days: 1 });
    expect(set.status, JSON.stringify(set.error)).toBe(200);
    await movedClock(server).advance(2 * DAY_MS);
    const swept = await runJob(server, "event-log-cleanup", signal);
    expect(swept.outcome, String(swept.error)).toBe("succeeded");

    lose = false;
    const verdicts = [];
    for (const { key, device, write } of lost) {
      const before = sent.length;
      value(await device.drain());
      verdicts.push([key, await verdictOf(device, write.id)]);
      expect(
        [sent[before]?.replayed, sent[before]?.code],
        `the server answered ${key} from a kept answer, so nothing below is about a create meeting its own edges`,
      ).toEqual([false, "version_conflict"]);
    }
    expect(verdicts).toEqual([
      ["stands", ACCEPTED],
      ["stands with a place", ACCEPTED],
      ["drawn to since", ACCEPTED],
      ["retitled since", REFUSED],
    ]);
    expect((await linksOf(lost[2]?.id ?? "")).sort()).toEqual(
      [...targets].sort(),
    );
    const kept = await writer.getItem(lost[3]?.id ?? "");
    expect(kept.data.item.properties.title).toBe("theirs since");
  },
  4 * FRESH_SERVER_TIMEOUT_MS,
);
