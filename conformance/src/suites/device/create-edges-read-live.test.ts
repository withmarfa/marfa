import { randomUUID } from "node:crypto";
import { rmSync } from "node:fs";
import { dirname } from "node:path";
import { afterAll, afterEach, beforeAll, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import { CliDevice, newStore } from "../../device/cli-adapter.js";
import type { Edge, Outcome, QueuedWrite } from "../../device/protocol.js";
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

/** An item holds one link of this type. */
const ONE = "excerpt-of";

interface Held {
  id: string;
  key: string;
  /** Its one link, to `a`. */
  link: string;
}

const NOTE = { theirs: "note" };

async function holdsOne(
  type = ONE,
  properties: Record<string, unknown> = NOTE,
): Promise<Held> {
  const { id, key } = await linked("library");
  const made = await client.createEdge({
    from_id: id,
    to_id: type === ONE ? a : await note(),
    edge_type: type,
    properties,
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  return { id, key, link: made.data.edge.id };
}

/** Saves the item again by its natural key with a link to `target`, and gives the link the copy shows for the save. */
async function saveOver(
  device: CliDevice,
  { key }: Held,
  target: string,
  type = ONE,
  id?: string,
): Promise<string> {
  const saved = value(
    await device.create({
      type: "core.note",
      source: ctx.source,
      sourceId: key,
      properties: { title: "saved here" },
      edges: { [type]: [target] },
      ...(id === undefined ? {} : { id }),
    }),
  );
  const drawn = value(await device.edgesFrom(saved.item_id ?? "")).find(
    (edge) => edge.to_id === target && edge.version === 0,
  );
  expect(drawn, "the copy shows the link the save draws").toBeDefined();
  return drawn?.id ?? "";
}

async function change(
  device: CliDevice,
  link: string,
  edit: { to_id?: string; from_id?: string; note?: string },
): Promise<QueuedWrite> {
  const { note: written, ...ends } = edit;
  const { version } = value(await device.edge(link));
  const write = value(
    await device.updateEdge(link, {
      version,
      ...ends,
      properties: written === undefined ? {} : { [written]: "mine" },
    }),
  );
  if (write === null) throw new Error("the copy queued no write for the edit");
  return write;
}

const linksOf = (edges: Edge[], id: string, type = ONE) =>
  edges
    .filter((edge) => edge.from_id === id && edge.edge_type === type)
    .map((edge) => [edge.to_id, edge.properties]);

async function servedLinks(id: string, type = ONE) {
  const listed = await client.listItemEdges(id, { edge_type: type });
  expect(listed.ok, JSON.stringify(listed.error)).toBe(true);
  return linksOf(listed.data.data as unknown as Edge[], id, type);
}

it("leaves an item that holds one link with the one the person last put, behind a create by natural key that gives it another, in a page or not", async () => {
  const overruled: QueuedWrite[] = [];
  const cases: [
    string,
    (device: CliDevice, item: Held) => Promise<unknown>,
    unknown[],
  ][] = [
    [
      "removed the save's link and moved the held one to its place",
      async (device, item) => {
        value(await device.deleteEdge(await saveOver(device, item, b)));
        await change(device, item.link, { to_id: b });
      },
      [[b, NOTE]],
    ],
    [
      "removed the save's link, and moved the held one to its place and back",
      async (device, item) => {
        value(await device.deleteEdge(await saveOver(device, item, b)));
        await change(device, item.link, { to_id: b });
        await change(device, item.link, { to_id: a });
      },
      [[a, NOTE]],
    ],
    [
      "moved the held link, then removed the save's",
      async (device, item) => {
        const drawn = await saveOver(device, item, b);
        await change(device, item.link, { to_id: c });
        value(await device.deleteEdge(drawn));
      },
      [[c, NOTE]],
    ],
    [
      "wrote on the held link, then on the save's",
      async (device, item) => {
        const drawn = await saveOver(device, item, b);
        await change(device, item.link, { note: "held" });
        await change(device, drawn, { note: "drawn" });
      },
      [[b, { ...NOTE, held: "mine", drawn: "mine" }]],
    ],
    [
      "moved the held link, then wrote on the save's",
      async (device, item) => {
        const drawn = await saveOver(device, item, b);
        await change(device, item.link, { to_id: c });
        await change(device, drawn, { note: "drawn" });
      },
      [[c, { ...NOTE, drawn: "mine" }]],
    ],
    [
      "wrote on the held link, then removed the save's",
      async (device, item) => {
        const drawn = await saveOver(device, item, b);
        await change(device, item.link, { note: "held" });
        value(await device.deleteEdge(drawn));
      },
      [[a, { ...NOTE, held: "mine" }]],
    ],
    [
      "removed the save's link and moved the held one, where both led to one item",
      async (device, item) => {
        value(await device.deleteEdge(await saveOver(device, item, a)));
        await change(device, item.link, { to_id: c });
      },
      [[c, NOTE]],
    ],
    [
      "moved the save's link and removed the held one, where both led to one item",
      async (device, item) => {
        await change(device, await saveOver(device, item, a), { to_id: c });
        value(await device.deleteEdge(item.link));
      },
      [[c, NOTE]],
    ],
    [
      "removed the link of one save and moved that of the next, which led to one item",
      async (device, item) => {
        const first = await saveOver(device, item, b);
        const second = await saveOver(device, item, b);
        value(await device.deleteEdge(first));
        await change(device, second, { to_id: c });
      },
      [[c, {}]],
    ],
    [
      "removed the link of one save and moved that of the next, which led to one item, before a third save's",
      async (device, item) => {
        const first = await saveOver(device, item, b);
        const second = await saveOver(device, item, b);
        await saveOver(device, item, a);
        value(await device.deleteEdge(first));
        await change(device, second, { to_id: c });
      },
      [[c, {}]],
    ],
    [
      "wrote on the held link between two saves, then moved it",
      async (device, item) => {
        await saveOver(device, item, b);
        overruled.push(await change(device, item.link, { note: "held" }));
        await saveOver(device, item, a);
        await change(device, item.link, { to_id: c });
      },
      [[c, { ...NOTE, held: "mine" }]],
    ],
    [
      "wrote on the link of one save that names the item's ID and removed it, then saved the same again",
      async (device, item) => {
        const first = await saveOver(device, item, b, ONE, item.id);
        await change(device, first, { note: "removed" });
        value(await device.deleteEdge(first));
        await saveOver(device, item, b, ONE, item.id);
      },
      [[b, {}]],
    ],
    [
      "moved and removed the link of one save, then saved the item again and moved the held one",
      async (device, item) => {
        const first = await saveOver(device, item, b);
        await change(device, first, { to_id: c });
        value(await device.deleteEdge(first));
        await saveOver(device, item, a);
        await change(device, item.link, { to_id: c });
      },
      [[c, NOTE]],
    ],
    [
      "removed the save's link beside the held one, which led to the same item",
      async (device, item) =>
        value(await device.deleteEdge(await saveOver(device, item, a))),
      [[a, NOTE]],
    ],
    [
      "removed the save's link alone",
      async (device, item) =>
        value(await device.deleteEdge(await saveOver(device, item, b))),
      [],
    ],
  ];
  for (const count of [0, 50]) {
    overruled.length = 0;
    const others = await unlinked();
    const items = await Promise.all(cases.map(() => holdsOne()));
    const device = await deviceOf();
    for (const [at, [, act]] of cases.entries()) await act(device, items[at]!);
    await linkOthers(device, others, count);
    value(await device.drain());

    for (const [at, [name, , links]] of cases.entries()) {
      const { id } = items[at]!;
      const which = `${name}, ${String(count)} other links`;
      expect(await servedLinks(id), which).toEqual(links);
      expect(linksOf(value(await device.edgesFrom(id)), id), which).toEqual(
        links,
      );
    }
    // Only an edit that a later save overruled is refused, though what it wrote went with the later move.
    expect(
      value(await device.queue())
        .filter((write) => write.verdict !== "accepted")
        .map(({ id }) => id),
    ).toEqual(overruled.map(({ id }) => id));
  }
}, 120_000);

it("moves a link that had moved before, or that holds a note the copy showed, behind a create by natural key that names the item it leads to, and leaves it where only the create's own is removed", async () => {
  for (const noted of [false, true])
    for (const removed of [false, true]) {
      const at = `noted ${String(noted)}, removed ${String(removed)}`;
      const item = await holdsOne(ONE, noted ? NOTE : {});
      const device = await deviceOf();
      await change(device, item.link, { to_id: b });
      value(await device.drain());
      const drawn = await saveOver(device, item, b);
      const write = removed
        ? value(await device.deleteEdge(drawn))
        : await change(device, drawn, { to_id: c });
      value(await device.drain());
      expect(await verdictOf(device, write.id), at).toEqual(ACCEPTED);
      expect(await servedLinks(item.id), at).toEqual([
        [removed ? b : c, noted ? NOTE : {}],
      ]);
    }
}, 60_000);

it("takes the last of two creates by natural key that name the item's link, though the person moved the first one's between them, and keeps what another writer wrote on it", async () => {
  const item = await holdsOne();
  const device = await deviceOf();
  const moved = await change(device, await saveOver(device, item, a), {
    to_id: c,
  });
  await saveOver(device, item, a);
  value(await device.drain());
  expect(
    value(await device.queue())
      .filter((write) => write.verdict !== "accepted")
      .map(({ id }) => id),
  ).toEqual([moved.id]);
  expect(await servedLinks(item.id)).toEqual([[a, NOTE]]);
});

it("moves the link a create by natural key made where its answer was lost and the person then moved the one it replaced", async () => {
  let lose = true;
  const { url, sent } = await proxied(apiUrl, () => (lose ? "lose" : "pass"));
  const item = await holdsOne();
  const device = await deviceOf(url);
  const drawn = await saveOver(device, item, b);
  value(await device.drain());
  expect(await servedLinks(item.id)).toEqual([[b, {}]]);
  value(await device.deleteEdge(drawn));
  await change(device, item.link, { to_id: c });
  lose = false;
  value(await device.drain());
  expect(sent.map(({ replayed }) => replayed)).toEqual([false, true]);
  expect(await servedLinks(item.id)).toEqual([[c, NOTE]]);
});

it("moves the link a create by natural key made, which the copy took from the event before the create's answer was settled, after a removal of the one the copy showed for it", async () => {
  let unread: string | undefined;
  const { url } = await proxied(apiUrl, undefined, undefined, (path) =>
    unread !== undefined && path.includes(unread) ? "drop" : "pass",
  );
  const item = await holdsOne();
  const device = await deviceOf(url);
  const drawn = await saveOver(device, item, b);
  unread = item.id;
  value(await device.drain());
  value(await device.deleteEdge(drawn));
  unread = undefined;
  value(await device.catchUp());
  const [taken] = value(await device.edgesFrom(item.id));
  expect(taken?.to_id).toBe(b);
  await change(device, taken?.id ?? "", { to_id: c });
  value(await device.drain());
  expect(await servedLinks(item.id)).toEqual([[c, {}]]);
});

it("keeps in the queue what the person wrote on the link an item held before the last of two creates by natural key, which leave it out", async () => {
  for (const type of [ONE, TYPE]) {
    const item = await holdsOne(type);
    const device = await deviceOf();
    await saveOver(device, item, b, type);
    const written = await change(device, item.link, { note: "held" });
    await saveOver(device, item, c, type);
    value(await device.drain());
    expect(await servedLinks(item.id, type), type).toEqual([[c, {}]]);
    const kept = value(await device.queue()).find(
      ({ id }) => id === written.id,
    );
    expect(kept, type).toMatchObject({
      verdict: "refused",
      reason: "edge_not_found",
      body: { properties: { held: "mine" } },
    });
  }
});

it("leaves the one link an item holds where the person put it while a create by natural key that gives the item another waited, and what they then did to the create's link", async () => {
  // A key that does not claim the items' source yet, so the creates by natural key wait while the held links' edits go.
  const source = `${ctx.source}-one-link`;
  const minted = await client.createKey({
    label: source,
    source,
    type_permissions: { "*": "write" },
    edge_permissions: { "*": "write" },
  });
  expect(minted.ok, JSON.stringify(minted.error)).toBe(true);
  trackKey(ctx, minted.data.id);
  const items = await Promise.all(Array.from({ length: 4 }, () => holdsOne()));
  const [moved, removed, written, away] = items as [Held, Held, Held, Held];
  // An item holds one link of this type at either end.
  const type = "supersedes";
  const [given, to, onto] = [await holdsOne(type), await note(), await note()];
  const device = await deviceOf(apiUrl, minted.data.key);
  await saveOver(device, given, to, type);
  await change(device, given.link, { from_id: onto });
  await saveOver(device, moved, b);
  await change(device, moved.link, { to_id: c });
  value(await device.deleteEdge(await saveOver(device, removed, b)));
  await change(device, removed.link, { to_id: c });
  const drawn = await saveOver(device, written, b);
  await change(device, written.link, { note: "held" });
  await change(device, drawn, { note: "drawn" });
  const far = await saveOver(device, away, b);
  await change(device, away.link, { note: "held" });
  await change(device, far, { to_id: c });
  value(await device.drain());
  const held = { ...NOTE, held: "mine" };
  // The witness: the edits went ahead of the creates.
  expect(await Promise.all(items.map(({ id }) => servedLinks(id)))).toEqual([
    [[c, NOTE]],
    [[c, NOTE]],
    [[a, held]],
    [[a, held]],
  ]);

  const granted = await client.updateKey(minted.data.id, {
    sources: [ctx.source],
  });
  expect(granted.ok, JSON.stringify(granted.error)).toBe(true);
  value(await device.drain());
  expect(
    new Set(value(await device.queue()).map((write) => write.verdict)),
  ).toEqual(new Set(["accepted"]));
  const left = [
    [[c, NOTE]],
    [[c, NOTE]],
    [[a, { ...held, drawn: "mine" }]],
    [[c, held]],
  ];
  expect(await Promise.all(items.map(({ id }) => servedLinks(id)))).toEqual(
    left,
  );
  for (const [at, { id }] of items.entries())
    expect(linksOf(value(await device.edgesFrom(id)), id)).toEqual(left[at]);
  expect(await servedLinks(given.id, type)).toEqual([[to, {}]]);
  expect(value(await device.edgesFrom(onto)).map((edge) => edge.id)).toEqual([
    given.link,
  ]);
});

it("replaces no link another writer moved or wrote on since this device's own change of it, with a create by natural key that leaves it out", async () => {
  // Another writer moves the link to the item that the removed one led to.
  const item = await holdsOne(ONE, {});
  const device = await deviceOf();
  value(await device.deleteEdge(await saveOver(device, item, b)));
  await change(device, item.link, { to_id: c });
  value(await device.drain());
  const [settled] = (await client.listItemEdges(item.id, { edge_type: ONE }))
    .data.data;
  const theirs = await client.updateEdge(settled?.id ?? "", {
    version: settled?.version ?? 0,
    to_id: b,
  });
  expect(theirs.ok, JSON.stringify(theirs.error)).toBe(true);
  await saveOver(device, item, a);
  value(await device.drain());
  expect(await servedLinks(item.id)).toEqual([[b, {}]]);
  const last = value(await device.queue()).at(-1);
  expect([last?.verdict, last?.reason]).toEqual(REFUSED);

  // Another key sends the edit whose answer was lost, so its answer is read from the link as another writer left it.
  let lose = true;
  const { url } = await proxied(apiUrl, undefined, () =>
    lose ? "lose" : "pass",
  );
  const written = await holdsOne();
  const keys = await Promise.all(
    ["first", "second"].map(async (name) => {
      const label = `${ctx.source}-${name}`;
      const minted = await client.createKey({
        label,
        source: label,
        sources: [ctx.source],
        type_permissions: { "*": "write" },
        edge_permissions: { "*": "write" },
      });
      expect(minted.ok, JSON.stringify(minted.error)).toBe(true);
      trackKey(ctx, minted.data.id);
      return minted.data.key;
    }),
  );
  const first = await deviceOf(url, keys[0]);
  await change(first, written.link, { note: "mine" });
  value(await first.drain());
  lose = false;
  const said = await client.updateEdge(written.link, {
    version: 2,
    properties: { more: "theirs" },
  });
  expect(said.ok, JSON.stringify(said.error)).toBe(true);
  await saveOver(first, written, b);
  const second = new CliDevice({
    binary: requireBinary(),
    store: stores.at(-1) ?? "",
    url,
    key: keys[1],
  });
  value(await second.hydrate(["core.note"], "library"));
  value(await second.drain());
  expect(await servedLinks(written.id)).toEqual([
    [a, { ...NOTE, mine: "mine", more: "theirs" }],
  ]);
});

it("keeps a link this device moved or wrote on after a create by natural key that leaves it out, on a type that lets the item hold several", async () => {
  const [parent, listed] = [await holdsOne("parent-of"), await holdsOne(TYPE)];
  const child = await note();
  const device = await deviceOf();
  await saveOver(device, parent, child, "parent-of");
  await change(device, parent.link, { from_id: c });
  await saveOver(device, listed, b, TYPE);
  await change(device, listed.link, { note: "held" });
  const [moved, written] = [
    value(await device.edge(parent.link)),
    value(await device.edge(listed.link)),
  ];
  value(await device.drain());
  expect(value(await device.queue()).map((write) => write.verdict)).toEqual(
    Array.from({ length: 4 }, () => "accepted"),
  );
  expect(await servedLinks(parent.id, "parent-of")).toEqual([[child, {}]]);
  expect(await servedLinks(c, "parent-of")).toEqual([[moved.to_id, NOTE]]);
  expect(await servedLinks(listed.id, TYPE)).toEqual(
    expect.arrayContaining([
      [b, {}],
      [written.to_id, { ...NOTE, held: "mine" }],
    ]),
  );
});

it("leaves alone a link that runs from another item since a create by natural key gave its item another", async () => {
  // An item holds one link of this type at either end.
  const type = "supersedes";
  const [theirs, mine, given] = [
    await holdsOne(type),
    await holdsOne(type),
    await holdsOne(type),
  ];
  const [first, second, third, elsewhere, onto, taker, next] =
    await Promise.all(Array.from({ length: 7 }, () => note()));
  const device = await deviceOf();
  await saveOver(device, theirs, first!, type);
  await saveOver(device, mine, second!, type);
  const moved = await client.updateEdge(theirs.link, {
    version: 1,
    from_id: elsewhere,
  });
  expect(moved.ok, JSON.stringify(moved.error)).toBe(true);
  value(await device.catchUp());
  const own = await change(device, mine.link, { from_id: onto });
  // The link the create draws goes to another item, and takes nothing of the one it replaced.
  await change(device, await saveOver(device, given, third!, type), {
    from_id: taker,
  });
  const left = await change(device, given.link, { to_id: next });
  value(await device.drain());
  expect(await servedLinks(taker!, type)).toEqual([[third, {}]]);
  expect(await verdictOf(device, left.id)).toEqual([
    "refused",
    "edge_not_found",
  ]);
  expect(await servedLinks(theirs.id, type)).toEqual([[first, {}]]);
  expect(await servedLinks(mine.id, type)).toEqual([[second, {}]]);
  expect(await verdictOf(device, own.id)).toEqual([
    "refused",
    "edge_not_found",
  ]);
  expect(
    value(await device.edgesFrom(elsewhere!)).map((edge) => edge.id),
  ).toEqual([theirs.link]);
});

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

it("brings back no link another client removed, and shows the one it put in its place, where the lost answer to a create is replayed", async () => {
  let lose = true;
  const { url, sent } = await proxied(apiUrl, () => (lose ? "lose" : "pass"));
  // An item holds one link of this type.
  const type = "excerpt-of";
  for (const keyed of [false, true])
    for (const next of [[], [b]]) {
      const at = `keyed ${String(keyed)}, ${String(next.length)} put in its place`;
      const key = `replayed-${randomUUID()}`;
      const held = keyed ? await note({ source_id: key }) : undefined;
      const device = await deviceOf(url);
      lose = true;
      const saved = value(
        await device.create({
          type: "core.note",
          source: ctx.source,
          ...(keyed ? { sourceId: key } : {}),
          properties: { title: "saved here" },
          edges: { [type]: [a] },
        }),
      );
      value(await device.drain());
      const id = held ?? saved.item_id ?? "";
      trackItem(ctx, id);
      const links = async () =>
        (await client.listItemEdges(id, { edge_type: type })).data.data;
      const [drawn] = await links();
      expect(drawn?.to_id, at).toBe(a);
      const removed = await client.deleteEdge(drawn?.id ?? "");
      expect(removed.ok, JSON.stringify(removed.error)).toBe(true);
      for (const to of next) {
        const put = await client.createEdge({
          from_id: id,
          to_id: to,
          edge_type: type,
        });
        expect(put.ok, JSON.stringify(put.error)).toBe(true);
      }
      value(await device.catchUp());
      lose = false;
      value(await device.drain());

      expect(sent.at(-1)?.replayed, at).toBe(true);
      expect(await verdictOf(device, saved.id), at).toEqual(ACCEPTED);
      expect((await links()).map((edge) => edge.to_id)).toEqual(next);
      expect(
        value(await device.edgesFrom(id)).map((edge) => edge.to_id),
        at,
      ).toEqual(next);
    }
}, 60_000);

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
