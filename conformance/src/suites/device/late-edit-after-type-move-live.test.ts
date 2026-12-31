import { randomUUID } from "node:crypto";
import { rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { afterAll, afterEach, beforeAll, expect, it } from "vitest";
import type { MarfaClient } from "../../client/api.js";
import type { MarfaItem, TestContext } from "../../client/types.js";
import { CliDevice, CliFolder, newStore } from "../../device/cli-adapter.js";
import type { Outcome } from "../../device/protocol.js";
import {
  cleanup,
  createTestContext,
  trackFolder,
  trackItem,
} from "../../utils/setup.js";
import { tempFolder } from "../../utils/temp-folder.js";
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

it("keeps text typed behind an unsent title in the conflicted note, and gives the event the title", async () => {
  const note = await held();
  for (const properties of [{ title: "supper" }, { body: "late words" }])
    value(
      await note.device.update(note.id, { version: note.version, properties }),
    );
  const theirs = await movedElsewhere(note.id, {});
  await drained(note.device);

  const titled = { ...theirs.properties, title: "supper" };
  const copy = await keptBeside(
    note,
    { ...theirs, properties: titled },
    "the title first",
  );
  expect(copy).toMatchObject({
    type: "core.note",
    properties: { body: "late words" },
  });
}, 60_000);

it("moves its own note to an event with edits made before and after the move, and makes no copy", async () => {
  const note = await held();
  for (const edit of [
    { properties: { title: "supper" } },
    { type: "core.event", properties: {} },
    { properties: { body: "more words" } },
    { properties: { description: "about it" } },
  ])
    value(
      await note.device.update(note.id, { version: note.version, ...edit }),
    );
  await drained(note.device);

  expect(await served(note.id)).toMatchObject({
    type: "core.event",
    properties: {
      title: "supper",
      body: "more words",
      description: "about it",
    },
  });
  const queued = value(await note.device.queue());
  expect(queued.map((write) => write.conflicted_copy_id ?? null)).toEqual(
    queued.map(() => null),
  );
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

it("lands its own move of the text to the event's field where another device moved the type alone", async () => {
  const note = await held();
  value(
    await note.device.update(note.id, {
      version: note.version,
      type: "core.event",
      properties: { description: "first words" },
      clear: ["body"],
    }),
  );
  await movedElsewhere(note.id, {});
  await drained(note.device);

  const now = await served(note.id);
  expect(now.type).toBe("core.event");
  expect(now.properties).toEqual({
    title: "dinner",
    description: "first words",
  });
  const queued = value(await note.device.queue());
  expect(queued.map((write) => write.conflicted_copy_id ?? null)).toEqual([
    null,
  ]);
  expect(value(await note.device.get(note.id))).toMatchObject({
    type: "core.event",
    properties: now.properties,
  });
}, 60_000);

/** Another device moves the note to an event, or, as the control, changes its text. */
const ELSEWHERE = {
  "the type moved": (id: string) => movedElsewhere(id, {}),
  "the text changed": async (id: string) => {
    const { version } = await served(id);
    const properties = { body: "their words" };
    const changed = await client.updateItem(id, { version, properties });
    expect(changed.ok, JSON.stringify(changed.error)).toBe(true);
    return changed.data.item;
  },
};

async function linkTarget(): Promise<{ id: string; link: string }> {
  const made = await client.createItem({
    type: "core.note",
    tier: "library",
    source: ctx.source,
    properties: { title: "target" },
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  const { id } = made.data.item;
  trackItem(ctx, id);
  return { id, link: `[[${id}]]` };
}

async function referencesFrom(id: string): Promise<string[]> {
  const listed = await client.listItemEdges(id, { edge_type: "references" });
  expect(listed.ok, JSON.stringify(listed.error)).toBe(true);
  return listed.data.data.map((edge) => edge.to_id);
}

async function copyMade(device: CliDevice): Promise<string> {
  const copies = value(await device.queue()).flatMap(
    (write) => write.conflicted_copy_id ?? [],
  );
  expect(copies).toHaveLength(1);
  trackItem(ctx, copies[0]!);
  return copies[0]!;
}

it("draws a link typed behind text that conflicted from the conflicted note alone", async () => {
  for (const [change, elsewhere] of Object.entries(ELSEWHERE)) {
    for (const answered of [true, false]) {
      const at = `${change}, the conflict answered first ${String(answered)}`;
      const target = await linkTarget();
      const note = await held();
      await type(note, "late words");
      await elsewhere(note.id);
      if (answered) await drained(note.device);
      await type(note, `late words ${target.link}`);
      await drained(note.device);
      value(await note.device.catchUp());
      await drained(note.device);

      const copy = await copyMade(note.device);
      expect((await served(copy)).properties.body, at).toBe(
        `late words ${target.link}`,
      );
      expect(await referencesFrom(copy), at).toEqual([target.id]);
      expect(await referencesFrom(note.id), at).toEqual([]);
    }
  }
}, 120_000);

it("draws no link from the event for text that went to a conflicted note", async () => {
  for (const [at, elsewhere] of Object.entries(ELSEWHERE)) {
    const target = await linkTarget();
    const note = await held();
    value(
      await note.device.update(note.id, {
        version: note.version,
        properties: { body: `late words ${target.link}` },
      }),
    );
    expect(
      value(await note.device.queue()).map((write) => write.kind),
      at,
    ).toEqual(["update_item", "create_edge"]);
    await elsewhere(note.id);
    await drained(note.device);
    value(await note.device.catchUp());
    await drained(note.device);

    expect(await referencesFrom(note.id), at).toEqual([]);
    expect(await referencesFrom(await copyMade(note.device)), at).toEqual([
      target.id,
    ]);
  }
}, 120_000);

it("draws no link from the event for a file's text that went to a conflicted note", async () => {
  const changes = {
    "the type moved alone": ELSEWHERE["the type moved"],
    "the text moved with the type": (id: string) =>
      movedElsewhere(id, MOVES["the text moved too"]),
    "the text changed": ELSEWHERE["the text changed"],
  };
  for (const [at, elsewhere] of Object.entries(changes)) {
    // A name of its own: one that another item has too names neither.
    const label = `late-${randomUUID().slice(0, 8)}`;
    const made = await client.createFolder({
      title: label,
      query: { types: ["core.note", "core.event"] },
      defaults: { type: "core.note" },
    });
    expect(made.ok, JSON.stringify(made.error)).toBe(true);
    trackFolder(ctx, made.data.item.id);
    const root = tempFolder(`marfa-${label}-`);
    const folder = new CliFolder(join(root, "Home"), {
      binary: requireBinary(),
      url: apiUrl,
      key: apiKey,
      registry: join(root, "folders.json"),
    });
    value(await folder.add(made.data.item.id));
    const save = (name: string, text: string): void =>
      writeFileSync(join(folder.dir, `${name}.md`), text);
    save(label, "first words\n");
    save(`${label} target`, "target\n");
    value(await folder.push());
    const items = value(await folder.device().list({ source: ctx.source }));
    const titled = (title: string): string => {
      const found = items.find((item) => item.properties.title === title);
      expect(found, title).toBeDefined();
      trackItem(ctx, found!.id);
      return found!.id;
    };
    const [note, target] = [titled(label), titled(`${label} target`)];

    const theirs = await elsewhere(note);
    save(label, `late words [[${label} target]]\n`);
    value(await folder.push());
    value(await folder.push());

    const copies = await client.listItemBackrefs(note, {
      edge_type: "derived-from",
    });
    expect(copies.data.data, at).toHaveLength(1);
    expect((await served(note)).properties, at).toEqual(theirs.properties);
    const copy = copies.data.data[0]!.from_id;
    trackItem(ctx, copy);
    expect(await referencesFrom(note), at).toEqual([]);
    expect(await referencesFrom(copy), at).toEqual([target]);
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
