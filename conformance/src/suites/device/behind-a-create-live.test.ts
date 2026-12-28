import { randomUUID } from "node:crypto";
import { rmSync } from "node:fs";
import { dirname } from "node:path";
import { afterAll, afterEach, beforeAll, expect, it } from "vitest";
import type { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import { CliDevice, newStore } from "../../device/cli-adapter.js";
import type { Outcome, QueuedWrite } from "../../device/protocol.js";
import { type CreateProxy, createProxy } from "../../utils/create-proxy.js";
import {
  cleanup,
  createTestContext,
  trackItem,
  trackType,
} from "../../utils/setup.js";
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

async function deviceOf(
  url = apiUrl,
  types = ["core.note"],
): Promise<CliDevice> {
  const store = newStore("behind-a-create");
  stores.push(store);
  const device = new CliDevice({
    binary: requireBinary(),
    store,
    url,
    key: apiKey,
  });
  value(await device.hydrate(types, "library"));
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

/** A drain that reached the server: one that did not reports it, and leaves every write queued. */
async function drained(device: CliDevice): Promise<void> {
  expect(value(await device.drain())).toMatchObject({
    stopped: null,
    unavailable: null,
  });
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

        await drained(device);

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

      await drained(device);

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
      await drained(device);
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
    expect([shown.version, shown.properties.body], at).toEqual([
      -1,
      "my words",
    ]);
    value(
      await device.update(item.id, {
        version: shown.version,
        properties: more,
      }),
    );
    reachable = true;
    await drained(device);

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

/** A device that shows "my words" over a writer's text, its edit waiting to become a conflicted copy while the server is out of reach for one. */
async function waitingForCopy(tier: "feed" | "library", itsId = false) {
  let reachable = false;
  let answered = true;
  const proxy = await createProxy(
    apiUrl,
    (body) =>
      reachable || body.conflicted_copy_of === undefined ? "pass" : "drop",
    () => (answered ? "pass" : "lose"),
  );
  proxies.push(proxy);
  const make = () => theirsIn(tier, { title: "A", body: "their words" });
  // An item outside the slice made after the fill would leave the copy with its own event.
  const before = tier === "feed" ? await make() : undefined;
  const device = await deviceOf(proxy.url);
  const item = before ?? (await make());
  const create = value(
    await device.create({
      type: "core.note",
      source: ctx.source,
      sourceId: item.key,
      ...(itsId ? { id: item.id } : {}),
      properties: { title: itsId ? "typed here" : "A" },
    }),
  );
  await edit(device, create.item_id ?? "", { body: "my words" });
  value(await device.drain());
  value(await device.catchUp());
  expect(await verdicts(device)).toEqual(["accepted", null]);
  return {
    device,
    item,
    reach: () => (reachable = true),
    /** An edit the server takes, its answer lost, and its own event caught up. */
    editUnanswered: async (properties: Record<string, unknown>) => {
      const { version } = value(await device.get(item.id));
      value(await device.update(item.id, { version, properties }));
      answered = false;
      value(await device.drain());
      answered = true;
      value(await device.catchUp());
    },
  };
}

it("makes one conflicted copy with the whole text whichever answer is lost on the way", async () => {
  for (const lost of ["create", "copy"]) {
    let answers = false;
    const proxy = await createProxy(apiUrl, (body) => {
      if (answers) return "pass";
      const copy = body.conflicted_copy_of !== undefined;
      return copy === (lost === "copy") ? "lose" : "pass";
    });
    proxies.push(proxy);
    const device = await deviceOf(proxy.url);
    const item = await theirsIn("library", { title: "A", body: "first words" });
    const id = await save(device, item.key, { title: "A" });
    await edit(device, id, { body: "my words" });
    value(await device.drain());
    const written = await client.updateItem(item.id, {
      version: 1,
      properties: { body: "their words" },
    });
    expect(written.ok, JSON.stringify(written.error)).toBe(true);
    const open = value(await device.queue())[0]?.item_id ?? "";
    const typed = value(
      await device.update(open, {
        version: value(await device.get(open)).version,
        properties: { body: "my words and more" },
      }),
    );
    const [, first] = value(await device.queue());
    expect(value(await device.withdraw(first?.id ?? "")), lost).toEqual([]);
    expect(value(await device.queue()), lost).toHaveLength(3);

    answers = true;
    await drained(device);

    expect(await verdicts(device), lost).toEqual([
      "accepted",
      "conflicted",
      "accepted",
    ]);
    const copy = await copied(device);
    expect(copy, lost).toMatchObject({ body: "my words and more" });
    expect((await lastWrite(device)).id, lost).toBe(typed.id);
    expect((await served(item.id)).properties.body, lost).toBe("their words");
  }
}, 60_000);

it("lands only what a save of the whole form changed while the copy shows text waiting to become a conflicted copy", async () => {
  const form = { title: "mine", body: "my words" };
  for (const [label, tier, saved] of [
    ["merged", "library", { properties: form }],
    ["whole", "library", { properties: form, replace: true }],
    ["exact", "library", { properties: form, exact: true }],
    ["outside the slice", "feed", { properties: form }],
    ["after a fill", "library", { properties: form }],
  ] as const) {
    const { device, item, reach } = await waitingForCopy(tier);
    if (label === "after a fill")
      value(await device.hydrate(["core.note"], "library"));
    const shown = value(await device.get(item.id));
    expect(shown.properties, label).toMatchObject({ body: "my words" });
    value(await device.update(item.id, { version: shown.version, ...saved }));
    reach();
    await drained(device);

    expect(await verdicts(device), label).toEqual([
      "accepted",
      "conflicted",
      "accepted",
    ]);
    expect((await served(item.id)).properties, label).toEqual({
      title: "mine",
      body: "their words",
    });
    expect(await copied(device), label).toMatchObject({
      body: "my words",
    });
  }
}, 120_000);

it("lands a title saved with the unchanged body behind a keyed create, and makes one conflicted copy", async () => {
  const device = await deviceOf();
  const item = await theirs({ title: "A", body: "their words" });
  const id = await save(device, item.key, { title: "A" });
  await edit(device, id, { title: "A", body: "one" });
  await edit(device, id, { title: "mine", body: "one" });

  await drained(device);

  expect(await verdicts(device)).toEqual([
    "accepted",
    "conflicted",
    "accepted",
  ]);
  expect(await copied(device)).toMatchObject({ body: "one" });
  expect((await served(item.id)).properties).toEqual({
    title: "mine",
    body: "their words",
  });
});

it("shows an item at a version of its own while text over it waits to become a conflicted copy, and refuses a save that names it once the copy is made or the item moves", async () => {
  for (const itsId of [false, true]) {
    const at = `create names the item's ID ${String(itsId)}`;
    const { device, item, reach } = await waitingForCopy("library", itsId);
    const refusesNaming = async (version: number) => {
      const late = await device.update(item.id, {
        version,
        properties: { title: "A", body: "my words and more" },
      });
      expect(late.ok, `${at}, naming ${String(version)}`).toBe(false);
      expect(late.ok ? "" : late.refusal.raw, at).toContain("read it again");
    };
    const { version } = await served(item.id);
    const shown = value(await device.get(item.id));
    expect([shown.version, shown.properties.body], at).toEqual([
      -version,
      "my words",
    ]);
    const retitled = await client.updateItem(item.id, {
      version,
      properties: { title: "their title" },
    });
    expect(retitled.ok, JSON.stringify(retitled.error)).toBe(true);
    value(await device.catchUp());
    await refusesNaming(shown.version);
    expect(value(await device.get(item.id)), at).toMatchObject({
      version: -version - 1,
      properties: { title: "their title", body: "my words" },
    });
    reach();
    await drained(device);

    await refusesNaming(-version - 1);
    const now = value(await device.get(item.id));
    expect(now.properties.body, at).toBe("their words");
    expect(now.version, at).toBe((await served(item.id)).version);
    value(
      await device.update(item.id, {
        version: now.version,
        properties: { body: "their words and mine" },
      }),
    );
    await drained(device);
    expect((await served(item.id)).properties.body, at).toBe(
      "their words and mine",
    );
    expect(await copied(device), at).toMatchObject({ body: "my words" });
  }
}, 60_000);

it("keeps a save said to be read at a version the copy no longer shows as a conflicted copy, once the copy is made or the item moves", async () => {
  for (const itsId of [false, true]) {
    const at = `create names the item's ID ${String(itsId)}`;
    const { device, item, reach, editUnanswered } = await waitingForCopy(
      "library",
      itsId,
    );
    const { version, properties } = await served(item.id);
    const shown = value(await device.get(item.id));
    expect(shown.version, at).toBe(-version);
    const saveLate = (named: number, body: string, exact = false) =>
      device.update(item.id, {
        version: named,
        asRead: true,
        exact,
        properties: { title: String(properties.title), body },
      });
    const retitled = await client.updateItem(item.id, {
      version,
      properties: { title: "their title" },
    });
    expect(retitled.ok, JSON.stringify(retitled.error)).toBe(true);
    value(await device.catchUp());
    const exact = await saveLate(-version, "my exact words", true);
    expect(exact.ok ? "" : exact.refusal.raw, at).toContain("version_conflict");
    value(await saveLate(-version, "my words and more"));
    expect(value(await device.get(item.id)), at).toMatchObject({
      version: -version - 1,
      properties: { body: "my words and more" },
    });
    for (const typed of [{ body: "my words and yet more" }, { title: "mine" }])
      value(
        await device.update(item.id, {
          version: -version - 1,
          properties: typed,
        }),
      );
    reach();
    await drained(device);

    let stands = { title: "mine", body: "their words" };
    expect(await verdicts(device), at).toEqual([
      "accepted",
      "conflicted",
      "accepted",
      "accepted",
      "accepted",
    ]);
    expect(await copied(device), at).toMatchObject({
      body: "my words and yet more",
    });
    expect((await served(item.id)).properties, at).toEqual(stands);
    for (const named of [-version, -version - 1, 0]) {
      stands = { ...stands, title: `my title at ${String(named)}` };
      await editUnanswered({ title: stands.title });
      const body = `my words, read at ${String(named)}`;
      value(await saveLate(named, body));
      await drained(device);
      expect((await lastWrite(device)).verdict, at).toBe("accepted");
      expect(await copied(device), at).toMatchObject({ body });
      expect((await served(item.id)).properties, at).toEqual(stands);
      expect(value(await device.get(item.id)), at).toMatchObject({
        version: (await served(item.id)).version,
        properties: stands,
      });
    }
    value(
      await device.update(item.id, {
        version: -version,
        asRead: true,
        properties: stands,
      }),
    );
    await drained(device);
    expect(await lastWrite(device), at).toMatchObject({
      verdict: "accepted",
      conflicted_copy_id: null,
    });
  }
}, 120_000);

it("shows what another writer changed beneath a waiting save of the whole form, and sends no old value back over it", async () => {
  let lose = false;
  const proxy = await createProxy(
    apiUrl,
    () => "pass",
    () => (lose ? "lose" : "pass"),
  );
  proxies.push(proxy);
  for (const answerLost of [false, true]) {
    const at = `answer lost ${String(answerLost)}`;
    const item = await theirsIn("library", { title: "A", body: "first words" });
    const device = await deviceOf(proxy.url);
    value(
      await device.update(item.id, {
        version: 1,
        properties: { title: "A", body: "my words" },
        clear: ["notes"],
      }),
    );
    const written = await client.updateItem(item.id, {
      version: 1,
      properties: { title: "B", notes: "their notes" },
    });
    expect(written.ok, JSON.stringify(written.error)).toBe(true);
    if (answerLost) {
      lose = true;
      value(await device.drain());
      lose = false;
    }
    value(await device.catchUp());

    const shown = value(await device.get(item.id));
    expect(shown.properties, at).toEqual({
      title: "B",
      body: "my words",
      notes: "their notes",
    });
    value(
      await device.update(item.id, {
        version: shown.version,
        properties: { ...shown.properties, body: "my words and more" },
        replace: true,
      }),
    );
    await drained(device);
    expect((await served(item.id)).properties, at).toEqual({
      title: "B",
      body: "my words and more",
      notes: "their notes",
    });
  }
}, 60_000);

it("holds what is typed over text whose conflicted copy the server refused, and keeps both in one copy once a release makes it", async () => {
  const type = `user.behind_${randomUUID().slice(0, 8)}`;
  const registered = await client.registerType({
    id: type,
    fields: {
      url: { type: "string" },
      title: { type: "string" },
      notes: { type: "string" },
    },
    link_field: "url",
    merge_policy: { default: "keep_both_copies" },
  });
  expect(registered.ok, JSON.stringify(registered.error)).toBe(true);
  trackType(ctx, type, client);
  const make = async (key: string, properties: Record<string, unknown>) => {
    const made = await client.createItem({
      type,
      tier: "library",
      source: ctx.source,
      source_id: key,
      properties,
    });
    expect(made.ok, JSON.stringify(made.error)).toBe(true);
    trackItem(ctx, made.data.item.id);
    return made.data.item.id;
  };
  const link = `https://example.com/${randomUUID()}`;
  const other = await make(`other-${randomUUID()}`, { url: link });
  const device = await deviceOf(apiUrl, [type]);
  const key = `behind-${randomUUID()}`;
  const id = await make(key, { title: "A", notes: "their words" });
  const create = value(
    await device.create({
      type,
      source: ctx.source,
      sourceId: key,
      properties: { title: "A" },
    }),
  );
  await edit(device, create.item_id ?? "", { notes: "my words", url: link });
  await edit(device, create.item_id ?? "", { title: "early" });
  await drained(device);
  const [, refused, early] = value(await device.queue());
  expect(early?.verdict).toBe("accepted");
  expect(refused).toMatchObject({
    verdict: "blocked",
    reason: "server_restored",
  });
  value(await device.catchUp());

  for (const change of [
    { title: "mine", notes: "my words", url: link },
    { notes: "my words and more" },
  ]) {
    const shown = value(await device.get(id));
    expect(shown.properties).toMatchObject({ notes: "my words", url: link });
    value(
      await device.update(id, {
        version: shown.version,
        properties: change,
        replace: "title" in change,
      }),
    );
    await drained(device);
  }

  expect(value(await device.queue()).slice(1)).toMatchObject([
    { verdict: "blocked", reason: "server_restored" },
    { verdict: "accepted" },
    { verdict: "accepted" },
    { verdict: "blocked", reason: "awaiting_dependency" },
  ]);
  expect((await served(id)).properties).toEqual({
    title: "mine",
    notes: "their words",
  });
  expect(value(await device.get(id)).properties).toMatchObject({
    title: "mine",
    notes: "my words and more",
  });

  const freed = await client.updateItem(other, {
    version: 1,
    properties: { url: `${link}/moved` },
  });
  expect(freed.ok, JSON.stringify(freed.error)).toBe(true);
  value(await device.release({ id: refused?.id ?? "" }));
  await drained(device);
  expect(await verdicts(device)).toEqual([
    "accepted",
    "conflicted",
    "accepted",
    "accepted",
    "accepted",
  ]);
  expect(await copied(device)).toMatchObject({ notes: "my words and more" });
  expect((await served(id)).properties).toEqual({
    title: "mine",
    notes: "their words",
  });
}, 60_000);

it("draws a link in text that became a conflicted copy from the copy alone", async () => {
  const title = `Target ${randomUUID()}`;
  const target = await theirsIn("library", { title });
  const device = await deviceOf();
  const links = async (id: string) =>
    (await client.listItemEdges(id, { edge_type: "references" })).data.data
      .filter((edge) => edge.from_id === id)
      .map((edge) => edge.to_id);
  for (const body of ["their words", undefined]) {
    const item = await theirsIn("library", {
      title: "A",
      ...(body ? { body } : {}),
    });
    const id = await save(device, item.key, { title: "A" });
    await edit(device, id, { body: `my words [[${title}]]` });

    await drained(device);

    if (body === undefined) {
      expect(await links(item.id)).toEqual([target.id]);
      value(await device.forget());
      continue;
    }
    const copy = value(await device.queue()).at(1)?.conflicted_copy_id ?? "";
    trackItem(ctx, copy);
    expect(value(await device.queue())).toHaveLength(2);
    expect(await links(item.id)).toEqual([]);
    expect(await links(copy)).toEqual([target.id]);
    value(await device.forget());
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
    await drained(device);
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
        await drained(device);
        value(await device.forget());
        const again = await save(device, key, { title });
        await edit(device, again, { body: "new" }, exact);
        await drained(device);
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

      await drained(device);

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

  await drained(device);

  const edit = await lastWrite(device);
  trackItem(ctx, edit.item_id ?? "");
  expect(edit).toMatchObject({ verdict: "accepted", base_version: 1 });
  expect(await served(edit.item_id ?? "")).toMatchObject({
    version: 2,
    properties: { title: "A", body: "my words" },
  });
});

it("keeps the properties another writer gave a link where an edit of that link, drawn with a keyed create, waits behind the create, and lays the edit over them once it is released", async () => {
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

    await drained(device);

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
    if (note === undefined) continue;
    const blocked = await lastWrite(device);
    value(await device.release({ id: blocked.id }));
    await drained(device);
    expect(await lastWrite(device)).toMatchObject({ verdict: "accepted" });
    const edge = await client.getEdge(drawn.data.edge.id);
    expect(edge.data.edge.properties).toEqual({ note: "my note" });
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

      await drained(device);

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
      await drained(device);
      expect((await lastWrite(device)).verdict, at).toBe("accepted");
      expect(await links(), at).toEqual([]);
    }
}, 60_000);
