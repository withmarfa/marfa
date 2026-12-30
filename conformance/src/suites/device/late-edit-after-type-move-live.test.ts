import { rmSync } from "node:fs";
import { dirname } from "node:path";
import { afterAll, afterEach, beforeAll, expect, it } from "vitest";
import type { MarfaClient } from "../../client/api.js";
import type { MarfaItem, TestContext } from "../../client/types.js";
import { CliDevice, newStore } from "../../device/cli-adapter.js";
import type { Outcome } from "../../device/protocol.js";
import { cleanup, createTestContext, trackItem } from "../../utils/setup.js";
import { requireBinary } from "./harness.js";

let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;
let apiKey: string;
const stores: string[] = [];

beforeAll(async () => {
  ({ client, ctx, apiUrl, apiKey } = await createTestContext(
    "device",
    "late-edit",
  ));
});
afterEach(() => {
  for (const store of stores.splice(0))
    rmSync(dirname(store), { recursive: true, force: true });
});
afterAll(async () => {
  if (ctx) await cleanup(ctx);
});

const MOVES = {
  "the type alone": {},
  "the text moved too": {
    properties: { description: "first words, moved" },
    clear_properties: ["body"],
  },
};

function value<T>(outcome: Outcome<T>): T {
  expect(outcome.ok, JSON.stringify(outcome)).toBe(true);
  if (!outcome.ok) throw new Error(outcome.refusal.raw);
  return outcome.value;
}

async function served(id: string): Promise<MarfaItem> {
  const read = await client.getItem(id);
  expect(read.ok, JSON.stringify(read.error)).toBe(true);
  return read.data.item;
}

interface Held {
  device: CliDevice;
  id: string;
  /** The version an editor opened the note at. */
  version: number;
}

async function held(types = ["core.note", "core.event"]): Promise<Held> {
  const made = await client.createItem({
    type: "core.note",
    tier: "library",
    source: ctx.source,
    properties: { title: "dinner", body: "first words" },
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  const { id, version } = made.data.item;
  trackItem(ctx, id);
  const store = newStore("late-edit");
  stores.push(store);
  const device = new CliDevice({
    binary: requireBinary(),
    store,
    url: apiUrl,
    key: apiKey,
  });
  value(await device.hydrate(types, "library"));
  return { device, id, version };
}

/** Another device moves the note to an event. */
async function movedElsewhere(
  id: string,
  move: Record<string, unknown>,
): Promise<MarfaItem> {
  const { version } = await served(id);
  const moved = await client.updateItem(id, {
    version,
    type: "core.event",
    retype: true,
    ...move,
  });
  expect(moved.ok, JSON.stringify(moved.error)).toBe(true);
  return moved.data.item;
}

async function type(
  { device, id, version }: Held,
  body: string,
): Promise<void> {
  value(
    await device.update(id, { version, properties: { body }, asRead: true }),
  );
}

async function drained(device: CliDevice): Promise<void> {
  expect(value(await device.drain())).toMatchObject({
    stopped: null,
    unavailable: null,
  });
}

/** Asserts the other device's event stands, and gives the one conflicted copy as this device lists it. */
async function keptBeside(
  { device, id }: Held,
  theirs: MarfaItem,
  at: string,
): Promise<{ type: string; properties: Record<string, unknown> }> {
  const queued = value(await device.queue());
  const copies = new Set(
    queued.map((write) => write.conflicted_copy_id).filter(Boolean),
  );
  for (const copy of copies) trackItem(ctx, copy!);
  const now = await served(id);
  expect(now.type, at).toBe("core.event");
  expect(now.properties, at).toEqual(theirs.properties);
  expect([...copies], at).toHaveLength(1);
  const [copy] = [...copies];

  value(await device.catchUp());
  const listed = value(await device.list({ type: ["core.note"] })).filter(
    (item) => item.id === copy,
  );
  expect(listed, at).toHaveLength(1);
  const links = value(await device.edgesTo(id)).filter(
    (edge) => edge.edge_type === "derived-from",
  );
  expect(
    links.map((edge) => edge.from_id),
    at,
  ).toEqual([copy]);
  return listed[0]!;
}

it("keeps text typed on a closed note in a conflicted note that the device lists, where another device moved the note to an event", async () => {
  for (const [at, move] of Object.entries(MOVES)) {
    const note = await held();
    value(
      await note.device.update(note.id, {
        version: note.version,
        properties: { body: "late words" },
      }),
    );
    const theirs = await movedElsewhere(note.id, move);
    await drained(note.device);

    const copy = await keptBeside(note, theirs, at);
    expect(copy, at).toMatchObject({
      type: "core.note",
      properties: { title: "dinner", body: "late words" },
    });
    expect(value(await note.device.get(note.id)), at).toMatchObject({
      type: "core.event",
      properties: theirs.properties,
    });
  }
}, 60_000);

it("keeps all that an open editor goes on typing in the one conflicted note", async () => {
  for (const [at, move] of Object.entries(MOVES)) {
    for (const unsent of [true, false]) {
      const when = `${at}, unsent text at the move ${String(unsent)}`;
      const note = await held();
      if (unsent) await type(note, "late words");
      const theirs = await movedElsewhere(note.id, move);
      value(await note.device.catchUp());
      await type(note, "late words, and more");
      await drained(note.device);
      await type(note, "late words, and more, and an end");
      await drained(note.device);

      const copy = await keptBeside(note, theirs, when);
      expect(copy.properties, when).toMatchObject({
        body: "late words, and more, and an end",
      });
    }
  }
}, 120_000);

it("holds the conflicted note where the device takes notes and no events", async () => {
  const note = await held(["core.note"]);
  await type(note, "late words");
  const theirs = await movedElsewhere(note.id, {});
  await drained(note.device);
  value(await note.device.catchUp());

  expect((await served(note.id)).properties).toEqual(theirs.properties);
  const listed = value(await note.device.list({ source: ctx.source }));
  expect(listed.find((item) => item.id === note.id)).toBeUndefined();
  expect(
    listed.map((item) => [item.type, item.properties.body]),
  ).toContainEqual(["core.note", "late words"]);
  for (const item of listed) trackItem(ctx, item.id);
}, 60_000);
