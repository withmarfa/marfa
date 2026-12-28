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

// Each command opens the device's store and closes it again.

let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;
let apiKey: string;
let type: string;
const stores: string[] = [];
const proxies: CreateProxy[] = [];

beforeAll(async () => {
  ({ client, ctx, apiUrl, apiKey } = await createTestContext(
    "device",
    "open-editor",
  ));
  type = `user.open_${randomUUID().slice(0, 8)}`;
  const registered = await client.registerType({
    id: type,
    fields: {
      title: { type: "string" },
      body: { type: "string" },
    },
    merge_policy: { default: "keep_both_copies" },
  });
  expect(registered.ok, JSON.stringify(registered.error)).toBe(true);
  trackType(ctx, type, client);
});
afterEach(() => {
  for (const store of stores.splice(0))
    rmSync(dirname(store), { recursive: true, force: true });
});
afterAll(async () => {
  for (const proxy of proxies) await proxy.stop();
  if (ctx) await cleanup(ctx);
});

type Field = "title" | "body";
type Properties = Partial<Record<Field, string>>;

function value<T>(outcome: Outcome<T>): T {
  expect(outcome.ok, JSON.stringify(outcome)).toBe(true);
  if (!outcome.ok) throw new Error(outcome.refusal.raw);
  return outcome.value;
}

async function served(id: string) {
  const read = await client.getItem(id);
  expect(read.ok, JSON.stringify(read.error)).toBe(true);
  return read.data.item;
}

interface Open {
  device: CliDevice;
  id: string;
  /** The version the editor opened the item at. */
  version: number;
}

async function opened(url = apiUrl): Promise<Open> {
  const made = await client.createItem({
    type,
    tier: "library",
    source: ctx.source,
    properties: { title: "a title", body: "a body" },
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  const { id, version } = made.data.item;
  trackItem(ctx, id);
  const store = newStore("open-editor");
  stores.push(store);
  const device = new CliDevice({
    binary: requireBinary(),
    store,
    url,
    key: apiKey,
  });
  value(await device.hydrate([type], "library"));
  return { device, id, version };
}

async function save(
  { device, id, version }: Open,
  properties: Properties,
): Promise<QueuedWrite> {
  return value(await device.update(id, { version, properties, asRead: true }));
}

async function theirs(id: string, properties: Properties): Promise<void> {
  const { version } = await served(id);
  const edited = await client.updateItem(id, { version, properties });
  expect(edited.ok, JSON.stringify(edited.error)).toBe(true);
}

/** The editor opens the item while `mine` waits over what another writer made of it since. */
async function openedOver(mine: Properties, other: Properties): Promise<Open> {
  const open = await opened();
  await save(open, mine);
  await theirs(open.id, other);
  value(await open.device.catchUp());
  const shown = value(await open.device.get(open.id));
  expect(shown).toMatchObject({ version: open.version + 1, properties: mine });
  return { ...open, version: shown.version };
}

async function drained(device: CliDevice): Promise<void> {
  expect(value(await device.drain())).toMatchObject({
    stopped: null,
    unavailable: null,
  });
}

/** What each conflicted copy the device's writes made holds. */
async function copies(device: CliDevice) {
  const made = value(await device.queue())
    .map((write) => write.conflicted_copy_id)
    .filter((id) => typeof id === "string");
  for (const id of made) trackItem(ctx, id);
  return Promise.all(made.map(async (id) => (await served(id)).properties));
}

it("sends a save from an editor that showed this device's own text over another writer's to the conflicted copy of that text", async () => {
  for (const field of ["title", "body"] as const) {
    const other = { title: "a title", body: "a body", [field]: "theirs" };
    const open = await openedOver({ [field]: "mine" }, { [field]: "theirs" });
    await drained(open.device);
    expect(await copies(open.device), field).toMatchObject([
      { [field]: "mine" },
    ]);

    await save(open, { [field]: "mine and more" });
    await drained(open.device);

    expect((await served(open.id)).properties, field).toEqual(other);
    expect(await copies(open.device), field).toMatchObject([
      { [field]: "mine and more" },
    ]);

    // The witness: an editor that opened the item once it showed their text.
    value(await open.device.catchUp());
    const { version, properties } = value(await open.device.get(open.id));
    expect(properties, field).toEqual(other);
    await save({ ...open, version }, { [field]: "theirs and mine" });
    await drained(open.device);
    expect((await served(open.id)).properties[field]).toBe("theirs and mine");
    expect(await copies(open.device), field).toHaveLength(1);
  }
}, 60_000);

it("lands what is typed on text just read, where the event of a write came before its answer", async () => {
  let lose = false;
  const proxy = await createProxy(
    apiUrl,
    () => "pass",
    () => (lose ? "lose" : "pass"),
  );
  proxies.push(proxy);
  const open = await opened(proxy.url);
  const { device, id } = open;
  const sent = async () => {
    lose = true;
    expect(value(await device.drain()).unavailable).not.toBeNull();
    lose = false;
    value(await device.catchUp());
  };
  await theirs(id, { body: "theirs" });
  await save(open, { body: "mine" });
  await sent();
  const shown = value(await device.get(id));
  expect(shown.properties.body).toBe("mine");
  expect(shown.version).toBe((await served(id)).version - 1);
  await drained(device);

  let body = "theirs";
  for (let nth = 1; nth <= 3; nth += 1) {
    const { version, properties } = value(await device.get(id));
    expect(properties.body).toBe(body);
    body = `${body} and mine`;
    await save({ ...open, version }, { body });
    await sent();
    await drained(device);
    expect((await served(id)).properties.body).toBe(body);
  }
  expect(await copies(device)).toHaveLength(1);
}, 60_000);

it("keeps a save in a new conflicted copy once the one that kept its text is in the bin or purged", async () => {
  for (const purged of [false, true]) {
    const at = `purged ${String(purged)}`;
    const open = await openedOver({ body: "mine" }, { body: "theirs" });
    await drained(open.device);
    const [first] = value(await open.device.queue());
    const gone = first?.conflicted_copy_id ?? "";
    trackItem(ctx, gone);
    const { version } = await served(gone);
    const binned = await client.deleteItem(gone, { version });
    expect(binned.ok, JSON.stringify(binned.error)).toBe(true);
    if (purged) {
      const purge = await client.purgeItem(gone, { version });
      expect(purge.ok, JSON.stringify(purge.error)).toBe(true);
    }
    value(await open.device.catchUp());

    for (const body of ["mine and more", "mine and yet more"]) {
      await save(open, { body });
      await drained(open.device);
    }

    expect((await served(open.id)).properties.body, at).toBe("theirs");
    const writes = value(await open.device.queue());
    expect(
      writes.map((write) => write.verdict),
      at,
    ).toEqual(["conflicted", "conflicted", "accepted"]);
    const kept = writes[1]?.conflicted_copy_id ?? "";
    trackItem(ctx, kept);
    expect((await served(kept)).properties.body, at).toBe("mine and yet more");
  }
}, 60_000);

it("keeps every save of an editor that goes on naming the version it opened in one conflicted copy", async () => {
  for (const hidden of [true, false])
    for (const sentBetween of [true, false])
      for (const typed of [["body"], ["title", "body"]] as Field[][]) {
        const at = `hidden ${String(hidden)}, sent between ${String(sentBetween)}, ${typed.join(" and ")}`;
        const open = hidden
          ? await openedOver({ body: "mine" }, { body: "theirs" })
          : await opened();
        if (!hidden) {
          await theirs(open.id, { body: "theirs" });
          value(await open.device.catchUp());
        }
        for (let nth = 1; nth <= 10; nth += 1) {
          await save(
            open,
            Object.fromEntries(typed.map((field) => [field, `mine ${nth}`])),
          );
          if (sentBetween) await drained(open.device);
        }
        await drained(open.device);

        expect((await served(open.id)).properties.body, at).toBe("theirs");
        expect(await copies(open.device), at).toMatchObject([
          Object.fromEntries(typed.map((field) => [field, "mine 10"])),
        ]);
      }
}, 180_000);

it("sends no own text back over the text it hid when an editor saves the whole form", async () => {
  for (const answered of [true, false]) {
    const at = `answered ${String(answered)}`;
    const open = await openedOver({ body: "mine" }, { body: "theirs" });
    if (answered) await drained(open.device);
    await save(open, { title: "my title", body: "mine" });
    await drained(open.device);

    expect((await served(open.id)).properties, at).toEqual({
      title: "my title",
      body: "theirs",
    });
    expect(await copies(open.device), at).toMatchObject([{ body: "mine" }]);
  }
}, 60_000);

it("makes no conflicted copy again once it is purged, when an editor saves the whole form after its answered writes were cleared", async () => {
  const open = await opened();
  await theirs(open.id, { body: "theirs" });
  value(await open.device.catchUp());
  await save(open, { body: "mine" });
  await drained(open.device);
  const [first] = value(await open.device.queue());
  const copy = first?.conflicted_copy_id ?? "";
  trackItem(ctx, copy);
  expect((await served(copy)).properties.body).toBe("mine");
  expect((await client.deleteItem(copy)).ok).toBe(true);
  expect((await client.purgeItem(copy)).ok).toBe(true);
  value(await open.device.catchUp());
  value(await open.device.forget());

  await save(open, { title: "my title", body: "mine" });
  await drained(open.device);

  expect(await copies(open.device)).toEqual([]);
  expect((await served(open.id)).properties).toEqual({
    title: "my title",
    body: "theirs",
  });
}, 60_000);

it("keeps another writer's text from what is typed over an older value a whole-form save showed in its place", async () => {
  const open = await opened();
  await theirs(open.id, { body: "theirs" });
  value(await open.device.catchUp());
  await save(open, { title: "my title", body: "a body" });
  const shown = value(await open.device.get(open.id));
  expect(shown).toMatchObject({
    version: open.version + 1,
    properties: { title: "my title", body: "a body" },
  });
  await drained(open.device);
  const stands = { title: "my title", body: "theirs" };
  expect((await served(open.id)).properties).toEqual(stands);

  await save({ ...open, version: shown.version }, { body: "a body and more" });
  await drained(open.device);

  expect((await served(open.id)).properties).toEqual(stands);
  expect(await copies(open.device)).toMatchObject([
    { body: "a body and more" },
  ]);
}, 60_000);
