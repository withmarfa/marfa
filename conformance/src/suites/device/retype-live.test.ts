import { rmSync } from "node:fs";
import { dirname } from "node:path";
import { afterAll, beforeAll, expect, it, vi } from "vitest";
import { MarfaClient } from "../../client/api.js";
import { CliDevice, newStore } from "../../device/cli-adapter.js";
import type { Change, FollowReport, Outcome } from "../../device/protocol.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { requireBinary } from "./harness.js";

// A server of its own: the listing pages are counted in its log.

let server: FreshServer;
let elsewhere: MarfaClient;
const stores: string[] = [];

beforeAll(async () => {
  server = await bootFreshServer("device-retype");
  elsewhere = new MarfaClient({
    baseUrl: server.apiUrl,
    apiKey: server.workingKey,
  });
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  for (const store of stores)
    rmSync(dirname(store), { recursive: true, force: true });
  await server.stop();
}, FRESH_SERVER_TIMEOUT_MS);

function value<T>(answer: Outcome<T>): T {
  expect(answer.ok, JSON.stringify(answer)).toBe(true);
  if (!answer.ok) throw new Error(answer.refusal.raw);
  return answer.value;
}

/** The witness of every count after it: the hydration's own pages are in the log. */
async function hydrated(
  label: string,
  types: string[],
  key = server.workingKey,
): Promise<CliDevice> {
  const store = newStore(label);
  stores.push(store);
  const device = new CliDevice({
    binary: requireBinary(),
    store,
    url: server.apiUrl,
    key,
  });
  const before = await listingPages();
  value(await device.hydrate(types, "library"));
  expect(await listingPages()).toBeGreaterThan(before);
  return device;
}

async function listingPages(): Promise<number> {
  return (await server.output())
    .split("\n")
    .filter((line) => line.startsWith("{"))
    .map((line) => JSON.parse(line) as { method?: string; route?: string })
    .filter((entry) => entry.method === "GET" && entry.route === "/items")
    .length;
}

async function note(title: string, type = "core.note"): Promise<string> {
  const made = await elsewhere.createItem({
    type,
    tier: "library",
    tags: ["kept"],
    properties: { title, body: "as written" },
  });
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  return made.data.item.id;
}

async function retyped(id: string, type: string): Promise<number> {
  const read = await elsewhere.getItem(id);
  const moved = await elsewhere.updateItem(id, {
    version: read.data.item.version,
    type,
    retype: true,
  });
  expect(moved.ok, JSON.stringify(moved.error)).toBe(true);
  return moved.data.item.version;
}

async function held(device: CliDevice): Promise<Record<string, string>> {
  expect(value(await device.status()).hydration).toBe("complete");
  return Object.fromEntries(
    value(await device.list()).map((item) => [item.id, item.type]),
  );
}

it("takes another client's change of type from its event, reading no listing page", async () => {
  const [moved, still] = [await note("moved"), await note("still")];
  const device = await hydrated("retype", ["core.note", "core.task"]);
  const { version } = value(await device.get(moved));
  value(
    await device.update(moved, {
      version,
      properties: { body: "an edit not sent yet" },
    }),
  );

  const at = await retyped(moved, "core.task");
  const before = await listingPages();
  value(await device.catchUp());
  expect(await held(device)).toMatchObject({
    [moved]: "core.task",
    [still]: "core.note",
  });
  expect(value(await device.get(moved))).toMatchObject({
    tags: ["kept"],
    properties: { title: "moved", body: "an edit not sent yet" },
  });

  value(await device.drain());
  expect(value(await device.queue()).map((row) => row.verdict)).toEqual([
    "accepted",
  ]);
  expect((await elsewhere.getItem(moved)).data.item).toMatchObject({
    type: "core.task",
    version: at + 1,
    properties: { title: "moved", body: "an edit not sent yet" },
  });
  expect(await listingPages()).toBe(before);
});

it("takes it on a held stream", async () => {
  const id = await note("followed");
  const device = await hydrated("retype-follow", ["core.note", "core.task"]);
  const before = await listingPages();
  const follow = device.holdFollow(120);
  const told = (event: string, item: string) =>
    vi.waitFor(
      () =>
        expect(
          follow.stdout
            .split("\n")
            .filter((line) => line.startsWith("{"))
            .map((line) => JSON.parse(line) as Partial<Change>)
            .map((change) => `${change.event} ${change.item_id}`),
          follow.stderr,
        ).toContain(`${event} ${item}`),
      { timeout: 30_000, interval: 50 },
    );
  try {
    await told("item.created", await note("the stream is held"));
    await retyped(id, "core.task");
    await told("item.updated", id);
    const after = await note("the same stream is held still");
    await told("item.created", after);
    follow.interrupt();
    await follow.exited();
    expect(follow.exitCode(), follow.stderr).toBe(0);
    const report = JSON.parse(
      follow.stdout.trim().split("\n").at(-1) ?? "null",
    ) as FollowReport;
    expect(report.reconnects).toBe(0);
    expect(await held(device)).toMatchObject({
      [id]: "core.task",
      [after]: "core.note",
    });
    expect(await listingPages()).toBe(before);
  } finally {
    await follow.stop();
  }
});

async function linked(
  from: string,
  to: string,
  type = "references",
): Promise<string> {
  const edge = await elsewhere.createEdge({
    from_id: from,
    to_id: to,
    edge_type: type,
  });
  expect(edge.status, JSON.stringify(edge.error)).toBe(201);
  return edge.data.edge.id;
}

async function drawnTo(device: CliDevice, id: string): Promise<string[]> {
  return value(await device.edgesTo(id)).map((edge) => edge.id);
}

it("lets the item go where its slice does not take the new type, and brings it back with its edges when it returns", async () => {
  const [id, target] = [await note("away and back"), await note("target")];
  const edge = await linked(id, target);
  const device = await hydrated("retype-slice", ["core.note"]);
  expect(await drawnTo(device, target)).toEqual([edge]);

  const before = await listingPages();
  await retyped(id, "core.task");
  value(await device.catchUp());
  expect(Object.keys(await held(device))).not.toContain(id);
  expect(await drawnTo(device, target)).toEqual([]);

  await retyped(id, "core.note");
  value(await device.catchUp());
  expect(await held(device)).toMatchObject({ [id]: "core.note" });
  expect(value(await device.get(id)).tags).toEqual(["kept"]);
  expect(await drawnTo(device, target)).toEqual([edge]);
  expect(await listingPages()).toBe(before);
});

it("brings an item in with its edges though it went to the bin before the device read them", async () => {
  const [id, target] = [await note("binned since"), await note("its target")];
  const edge = await linked(id, target);
  await retyped(id, "core.task");
  const device = await hydrated("retype-binned", ["core.note"]);
  expect(await drawnTo(device, target)).toEqual([]);

  await retyped(id, "core.note");
  expect((await elsewhere.deleteItem(id)).status).toBe(200);
  value(await device.catchUp());
  expect(
    value(await device.list({ allStates: true })).find(
      (item) => item.id === id,
    ),
  ).toMatchObject({ state: "trashed", type: "core.note" });
  expect(await drawnTo(device, target)).toEqual([edge]);
});

it("brings an item its own write returned to the slice back by the event, with its edges", async () => {
  const [id, target] = [await note("returned here"), await note("linked to")];
  const edge = await linked(id, target);
  const device = await hydrated("retype-returned", ["core.note"]);
  const { version } = value(await device.get(id));
  for (const type of ["core.task", "core.note"])
    value(await device.update(id, { type, version, properties: {} }));

  await retyped(id, "core.task");
  value(await device.catchUp());
  value(await device.drain());
  expect((await elsewhere.getItem(id)).data.item.type).toBe("core.note");
  expect(Object.keys(await held(device))).not.toContain(id);

  value(await device.catchUp());
  expect(await held(device)).toMatchObject({ [id]: "core.note" });
  expect(await drawnTo(device, target)).toEqual([edge]);
});

async function filedUnder(edge: string, parent: string): Promise<void> {
  const { version } = (await elsewhere.getEdge(edge)).data.edge;
  const moved = await elsewhere.updateEdge(edge, { version, from_id: parent });
  expect(moved.ok, JSON.stringify(moved.error)).toBe(true);
}

it("takes another client's move of a note to another parent from its event, reading no listing page", async () => {
  const [first, second, child] = [
    await note("first parent"),
    await note("second parent"),
    await note("child"),
  ];
  const project = await note("a parent outside the slice", "core.task");
  const edge = await linked(first, child, "parent-of");
  const device = await hydrated("moved-parent", ["core.note"]);
  const parents = async () => {
    expect(value(await device.status()).hydration).toBe("complete");
    return value(await device.edgesTo(child)).map((held) => held.from_id);
  };
  expect(await parents()).toEqual([first]);
  const { version } = value(await device.get(child));
  value(
    await device.update(child, {
      version,
      properties: { body: "an edit not sent yet" },
    }),
  );

  const before = await listingPages();
  for (const [parent, held] of [
    [second, [second]],
    [project, []],
    [first, [first]],
  ] as const) {
    await filedUnder(edge, parent);
    value(await device.catchUp());
    expect(await parents()).toEqual(held);
  }
  value(await device.drain());
  expect((await elsewhere.getItem(child)).data.item.properties).toMatchObject({
    title: "child",
    body: "an edit not sent yet",
  });
  expect(await listingPages()).toBe(before);
});

it("expires where its key reads only one of an edge's two from items, and fills again without the edge or with it", async () => {
  const [parent, child] = [await note("a note"), await note("a child")];
  const project = await note("unread by the key", "core.task");
  const edge = await linked(parent, child, "parent-of");
  const owner = new MarfaClient({
    baseUrl: server.apiUrl,
    controlSocket: server.controlSocket,
  });
  const minted = await owner.createKey({
    label: "reads notes",
    source: "reads-notes",
    permissions: [],
    type_permissions: { "core.note": "read" },
    edge_permissions: { "*": "read" },
  });
  expect(minted.ok, JSON.stringify(minted.error)).toBe(true);
  const types = ["core.note"];
  const device = await hydrated("moved-across", types, minted.data.key);
  expect(await drawnTo(device, child)).toEqual([edge]);

  for (const [to, held] of [
    [project, []],
    [parent, [edge]],
  ] as const) {
    await filedUnder(edge, to);
    expect(await device.catchUp()).toMatchObject({
      ok: false,
      refusal: { code: "copy_expired" },
    });
    value(await device.hydrate(types, "library"));
    expect(await drawnTo(device, child)).toEqual(held);
  }
});
