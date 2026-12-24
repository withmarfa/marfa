import { randomUUID } from "node:crypto";
import { rmSync } from "node:fs";
import { dirname } from "node:path";
import { afterAll, afterEach, beforeAll, expect, it } from "vitest";
import type { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import { CliDevice, newStore } from "../../device/cli-adapter.js";
import type { Outcome, QueuedWrite } from "../../device/protocol.js";
import { type CreateProxy, createProxy } from "../../utils/create-proxy.js";
import { cleanup, createTestContext, trackItem } from "../../utils/setup.js";
import { requireBinary } from "./harness.js";

let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;
let apiKey: string;
const stores: string[] = [];
const proxies: CreateProxy[] = [];

beforeAll(async () => {
  ({ client, ctx, apiUrl, apiKey } = await createTestContext(
    "device",
    "behind-a-create",
  ));
});
afterEach(() => {
  for (const store of stores.splice(0))
    rmSync(dirname(store), { recursive: true, force: true });
});
afterAll(async () => {
  for (const proxy of proxies) await proxy.stop();
  if (ctx) await cleanup(ctx);
});

function value<T>(outcome: Outcome<T>): T {
  expect(outcome.ok, JSON.stringify(outcome)).toBe(true);
  if (!outcome.ok) throw new Error(outcome.refusal.raw);
  return outcome.value;
}

async function deviceOf(url = apiUrl): Promise<CliDevice> {
  const store = newStore("behind-a-create");
  stores.push(store);
  const device = new CliDevice({
    binary: requireBinary(),
    store,
    url,
    key: apiKey,
  });
  value(await device.hydrate(["core.note"], "library"));
  return device;
}

interface Theirs {
  id: string;
  key: string;
  version: number;
}

/** An item another writer made under a natural key. A copy of the library does not hold it in the feed, nor in the library where the copy was filled first. */
async function theirsIn(
  tier: "feed" | "library",
  properties: Record<string, unknown>,
  ...edits: Record<string, unknown>[]
): Promise<Theirs> {
  const key = `behind-${randomUUID()}`;
  const made = await client.createItem({
    type: "core.note",
    tier,
    source: ctx.source,
    source_id: key,
    properties,
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  const { id } = made.data.item;
  trackItem(ctx, id);
  let version = 1;
  for (const edit of edits) {
    const edited = await client.updateItem(id, { version, properties: edit });
    expect(edited.ok, JSON.stringify(edited.error)).toBe(true);
    version = edited.data.item.version;
  }
  return { id, key, version };
}

const theirs = (
  properties: Record<string, unknown>,
  ...edits: Record<string, unknown>[]
) => theirsIn("feed", properties, ...edits);

async function served(id: string) {
  const read = await client.getItem(id);
  expect(read.ok, JSON.stringify(read.error)).toBe(true);
  return read.data.item;
}

async function lastWrite(device: CliDevice): Promise<QueuedWrite> {
  const write = value(await device.queue()).at(-1);
  if (!write) throw new Error("the queue holds no write");
  return write;
}

/** Saves `properties` under the key of an item, as an app does that does not know whether the server holds it. */
async function save(
  device: CliDevice,
  key: string,
  properties: Record<string, unknown>,
  edges?: Record<string, string[]>,
): Promise<string> {
  const create = value(
    await device.create({
      type: "core.note",
      source: ctx.source,
      sourceId: key,
      properties,
      ...(edges ? { edges } : {}),
    }),
  );
  return create.item_id ?? "";
}

async function edit(
  device: CliDevice,
  id: string,
  properties: Record<string, unknown>,
  exact = false,
): Promise<QueuedWrite> {
  return value(await device.update(id, { version: 0, properties, exact }));
}

async function verdicts(device: CliDevice) {
  return value(await device.queue()).map((write) => write.verdict);
}

/** The item's one conflicted copy, by the write that made it. */
async function copied(device: CliDevice, write = 1) {
  const id = value(await device.queue()).at(write)?.conflicted_copy_id ?? "";
  expect(id, "the write made no conflicted copy").not.toBe("");
  trackItem(ctx, id);
  return (await served(id)).properties;
}

/** The writer's body stands in the version the item was made at in the first two, and only in a later one in the third. */
const HISTORIES: [string, Record<string, unknown>[]][] = [
  ["made with the body", [{ title: "A", body: "their words" }]],
  ["retitled since", [{ title: "first", body: "their words" }, { title: "A" }]],
  [
    "written since",
    [{ title: "A", body: "first words" }, { body: "their words" }],
  ],
];

it("sends each edit behind a keyed create that landed on an item the copy never showed on the version answered, where the item holds what the edits change as the copy showed it", async () => {
  for (const [label, [first, ...edits]] of HISTORIES)
    for (const title of ["A", "typed here"])
      for (const exact of [false, true]) {
        const at = `${label}, create names ${title}, exact ${String(exact)}`;
        const item = await theirs(first ?? {}, ...edits);
        const device = await deviceOf();
        const id = await save(device, item.key, { title });
        await edit(device, id, { title: "B" }, exact);
        await edit(device, id, { title: "C" }, exact);

        value(await device.drain());

        const landed = item.version + (title === "A" ? 0 : 1);
        expect(value(await device.queue()), at).toMatchObject([
          { verdict: "accepted" },
          { verdict: "accepted", base_version: landed },
          { verdict: "accepted", base_version: landed + 1 },
        ]);
        expect(await served(item.id), at).toMatchObject({
          version: landed + 2,
          properties: { title: "C", body: "their words" },
        });
      }
}, 120_000);

it("keeps the edits of text the copy never showed, behind a keyed create that landed on it, as one conflicted copy at once, and bases the next edit on the writer's text", async () => {
  for (const [label, [first, ...edits]] of HISTORIES)
    for (const title of ["A", "typed here"]) {
      const at = `${label}, create names ${title}`;
      const device = await deviceOf();
      const item = await theirsIn("library", first ?? {}, ...edits);
      const id = await save(device, item.key, { title });
      for (const body of ["one", "one two", "one two three"])
        await edit(device, id, { body });
      await edit(device, id, { title: "mine" });

      value(await device.drain());

      expect(await verdicts(device), at).toEqual([
        "accepted",
        "conflicted",
        "accepted",
        "accepted",
        "accepted",
      ]);
      expect(await copied(device), at).toMatchObject({ body: "one two three" });
      expect((await served(item.id)).properties, at).toEqual({
        title: "mine",
        body: "their words",
      });

      value(await device.catchUp());
      const shown = value(await device.get(item.id));
      expect(shown.properties, at).toMatchObject({ body: "their words" });
      value(
        await device.update(item.id, {
          version: shown.version,
          properties: { body: `${String(shown.properties.body)} and mine` },
        }),
      );
      value(await device.drain());
      expect((await served(item.id)).properties, at).toMatchObject({
        body: "their words and mine",
      });
    }
}, 120_000);

it("keeps an edit that goes on from text waiting to become a conflicted copy off the writer's text", async () => {
  let reachable = true;
  const proxy = await createProxy(apiUrl, (body) =>
    reachable || body.conflicted_copy_of === undefined ? "pass" : "drop",
  );
  proxies.push(proxy);
  for (const more of [
    { body: "my words and more" },
    { body: "my words and more", title: "mine" },
  ]) {
    const at = Object.keys(more).join(" and ");
    const device = await deviceOf(proxy.url);
    const item = await theirsIn("library", { title: "A", body: "their words" });
    const id = await save(device, item.key, { title: "A" });
    await edit(device, id, { body: "my words" });
    reachable = false;
    value(await device.drain());
    expect(await verdicts(device), at).toEqual(["accepted", null]);
    value(await device.catchUp());

    const shown = value(await device.get(item.id));
    expect([shown.version, shown.properties.body], at).toEqual([1, "my words"]);
    value(
      await device.update(item.id, {
        version: shown.version,
        properties: more,
      }),
    );
    reachable = true;
    value(await device.drain());

    expect((await served(item.id)).properties, at).toEqual({
      title: "A",
      body: "their words",
    });
    if ("title" in more) {
      expect(await verdicts(device), at).toEqual([
        "accepted",
        "conflicted",
        "conflicted",
      ]);
      expect(await copied(device, 2), at).toMatchObject(more);
    } else {
      expect(await verdicts(device), at).toEqual([
        "accepted",
        "conflicted",
        "accepted",
      ]);
      expect(await copied(device), at).toMatchObject(more);
    }
  }
}, 60_000);

it("empties its queue each time an app saves items by natural key and then sends each one's unchanged body", async () => {
  const items: Theirs[] = [];
  for (let at = 0; at < 12; at += 1)
    items.push(await theirs({ title: `n${String(at)}`, body: "same words" }));
  const device = await deviceOf();
  for (const run of ["first", "second"]) {
    for (const [at, item] of items.entries()) {
      const id = await save(device, item.key, { title: `n${String(at)}` });
      await edit(device, id, { body: "same words" });
    }
    value(await device.drain());
    expect(new Set(await verdicts(device)), run).toEqual(new Set(["accepted"]));
    value(await device.forget());
    expect(value(await device.queue()), run).toEqual([]);
  }
  for (const item of items) expect((await served(item.id)).version).toBe(1);
}, 60_000);

it("sends an edit behind a keyed create on the version answered where the item holds what the copy held of it when the create was queued", async () => {
  for (const [label, first] of [
    ["made with the body", { title: "A", body: "old" }],
    ["body added since", { title: "A" }],
  ] as const)
    for (const title of ["A", "A2"])
      for (const exact of [false, true]) {
        const at = `${label}, second save names ${title}, exact ${String(exact)}`;
        const device = await deviceOf();
        const key = `behind-${randomUUID()}`;
        const made = await save(device, key, first);
        if (!("body" in first)) await edit(device, made, { body: "old" });
        value(await device.drain());
        value(await device.forget());
        const again = await save(device, key, { title });
        await edit(device, again, { body: "new" }, exact);
        value(await device.drain());
        expect(await verdicts(device), at).toEqual(["accepted", "accepted"]);
        const id = (await lastWrite(device)).item_id ?? "";
        trackItem(ctx, id);
        expect((await served(id)).properties, at).toEqual({
          title,
          body: "new",
        });
      }
}, 120_000);

it("refuses an exact edit behind a keyed create that landed on text the copy never showed", async () => {
  for (const [label, [first, ...edits]] of HISTORIES)
    for (const body of ["my words", "their words"]) {
      const item = await theirs(first ?? {}, ...edits);
      const device = await deviceOf();
      const id = await save(device, item.key, { title: "A" });
      await edit(device, id, { body }, true);

      value(await device.drain());

      expect(await lastWrite(device), `${label}, ${body}`).toMatchObject({
        verdict: "refused",
        reason: "version_conflict",
      });
      expect((await served(item.id)).properties, label).toMatchObject({
        body: "their words",
      });
    }
}, 120_000);

it("sends every edit behind a keyed create that made its item on the version it made", async () => {
  const device = await deviceOf();
  const key = `behind-${randomUUID()}`;
  const create = value(
    await device.create({
      type: "core.note",
      source: ctx.source,
      sourceId: key,
      properties: { title: "A" },
    }),
  );
  value(
    await device.update(create.item_id ?? "", {
      version: 0,
      properties: { body: "my words" },
    }),
  );

  value(await device.drain());

  const edit = await lastWrite(device);
  trackItem(ctx, edit.item_id ?? "");
  expect(edit).toMatchObject({ verdict: "accepted", base_version: 1 });
  expect(await served(edit.item_id ?? "")).toMatchObject({
    version: 2,
    properties: { title: "A", body: "my words" },
  });
});

it("keeps the properties another writer gave a link where an edit of that link, drawn with a keyed create, waits behind the create", async () => {
  const target = await client.createItem({
    type: "core.note",
    tier: "library",
    properties: { title: "target" },
  });
  expect(target.ok, JSON.stringify(target.error)).toBe(true);
  const to = target.data.item.id;
  trackItem(ctx, to);
  for (const note of ["their note", undefined]) {
    const item = await theirs({ title: "A" });
    const drawn = await client.createEdge({
      from_id: item.id,
      to_id: to,
      edge_type: "references",
      ...(note ? { properties: { note } } : {}),
    });
    expect(drawn.ok, JSON.stringify(drawn.error)).toBe(true);
    const device = await deviceOf();
    const create = value(
      await device.create({
        type: "core.note",
        source: ctx.source,
        sourceId: item.key,
        properties: { title: "A" },
        edges: { references: [to] },
      }),
    );
    const [shown] = value(await device.edgesFrom(create.item_id ?? ""));
    expect(shown).toMatchObject({ to_id: to, version: 0, properties: {} });
    value(
      await device.updateEdge(shown?.id ?? "", {
        version: 0,
        properties: { note: "my note" },
      }),
    );

    value(await device.drain());

    expect(await lastWrite(device)).toMatchObject(
      note
        ? { verdict: "blocked", reason: "conflict_unresolved" }
        : { verdict: "accepted" },
    );
    const links = await client.listItemEdges(item.id, {
      edge_type: "references",
    });
    expect(links.data.data).toMatchObject([
      { to_id: to, properties: { note: note ?? "my note" } },
    ]);
  }
}, 60_000);

it("keeps a link another writer gave properties where a removal of it, drawn with a keyed create, waits behind the create, and removes it once the removal is released", async () => {
  const target = await theirs({ title: "target" });
  for (const note of ["their note", undefined])
    for (const edited of [false, true]) {
      const at = `${note ?? "no note"}, edited first ${String(edited)}`;
      const item = await theirs({ title: "A" });
      const drawn = await client.createEdge({
        from_id: item.id,
        to_id: target.id,
        edge_type: "references",
        ...(note ? { properties: { note } } : {}),
      });
      expect(drawn.ok, JSON.stringify(drawn.error)).toBe(true);
      const device = await deviceOf();
      const id = await save(
        device,
        item.key,
        { title: "A" },
        { references: [target.id] },
      );
      const [shown] = value(await device.edgesFrom(id));
      if (edited)
        value(
          await device.updateEdge(shown?.id ?? "", {
            version: 0,
            properties: { note: "my note" },
          }),
        );
      const removal = value(await device.deleteEdge(shown?.id ?? ""));

      value(await device.drain());

      const links = async () =>
        (await client.listItemEdges(item.id, { edge_type: "references" })).data
          .data;
      if (note === undefined) {
        expect((await lastWrite(device)).verdict, at).toBe("accepted");
        expect(await links(), at).toEqual([]);
        continue;
      }
      expect(await lastWrite(device), at).toMatchObject({
        kind: "delete_edge",
        verdict: "blocked",
        reason: "conflict_unresolved",
      });
      expect(await links(), at).toMatchObject([{ properties: { note } }]);
      value(await device.release({ id: removal.id }));
      value(await device.drain());
      expect((await lastWrite(device)).verdict, at).toBe("accepted");
      expect(await links(), at).toEqual([]);
    }
}, 60_000);
