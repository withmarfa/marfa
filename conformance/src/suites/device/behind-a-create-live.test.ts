import { randomUUID } from "node:crypto";
import { rmSync } from "node:fs";
import { dirname } from "node:path";
import { afterAll, afterEach, beforeAll, expect, it } from "vitest";
import type { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import { CliDevice, newStore } from "../../device/cli-adapter.js";
import type { Outcome, QueuedWrite } from "../../device/protocol.js";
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
    "behind-a-create",
  ));
});
afterEach(() => {
  for (const store of stores.splice(0))
    rmSync(dirname(store), { recursive: true, force: true });
});
afterAll(async () => {
  if (ctx) await cleanup(ctx);
});

function value<T>(outcome: Outcome<T>): T {
  expect(outcome.ok, JSON.stringify(outcome)).toBe(true);
  if (!outcome.ok) throw new Error(outcome.refusal.raw);
  return outcome.value;
}

async function deviceOf(): Promise<CliDevice> {
  const store = newStore("behind-a-create");
  stores.push(store);
  const device = new CliDevice({
    binary: requireBinary(),
    store,
    url: apiUrl,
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

/** A feed item another writer made under a natural key, which a copy of the library does not hold. */
async function theirs(
  properties: Record<string, unknown>,
  ...edits: Record<string, unknown>[]
): Promise<Theirs> {
  const key = `behind-${randomUUID()}`;
  const made = await client.createItem({
    type: "core.note",
    tier: "feed",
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

/** The writer's body stands in the version the item was made at in the first two, and only in a later one in the third. */
const HISTORIES: [string, Record<string, unknown>[]][] = [
  ["made with the body", [{ title: "A", body: "their words" }]],
  ["retitled since", [{ title: "first", body: "their words" }, { title: "A" }]],
  [
    "written since",
    [{ title: "A", body: "first words" }, { body: "their words" }],
  ],
];

it("sends an edit behind a keyed create that landed on an item the copy never showed on the version answered, where the item holds what the edit changes as the copy showed it", async () => {
  for (const [label, [first, ...edits]] of HISTORIES)
    for (const title of ["A", "typed here"])
      for (const exact of [false, true]) {
        const at = `${label}, create names ${title}, exact ${String(exact)}`;
        const item = await theirs(first ?? {}, ...edits);
        const device = await deviceOf();
        const create = value(
          await device.create({
            type: "core.note",
            source: ctx.source,
            sourceId: item.key,
            properties: { title },
          }),
        );
        value(
          await device.update(create.item_id ?? "", {
            version: 0,
            properties: { title: "B" },
            exact,
          }),
        );

        value(await device.drain());

        const landed = item.version + (title === "A" ? 0 : 1);
        expect(await lastWrite(device), at).toMatchObject({
          kind: "update_item",
          verdict: "accepted",
          base_version: landed,
        });
        expect(await served(item.id), at).toMatchObject({
          version: landed + 1,
          properties: { title: "B", body: "their words" },
        });
      }
}, 120_000);

it("replaces no text the copy never showed with an edit behind a keyed create that landed on it, and keeps the edit as a conflicted copy once released", async () => {
  for (const [label, [first, ...edits]] of HISTORIES)
    for (const title of ["A", "typed here"]) {
      const at = `${label}, create names ${title}`;
      const item = await theirs(first ?? {}, ...edits);
      const device = await deviceOf();
      const create = value(
        await device.create({
          type: "core.note",
          source: ctx.source,
          sourceId: item.key,
          properties: { title },
        }),
      );
      const edit = value(
        await device.update(create.item_id ?? "", {
          version: 0,
          properties: { body: "my words" },
        }),
      );

      value(await device.drain());

      expect(await lastWrite(device), at).toMatchObject({
        kind: "update_item",
        verdict: "blocked",
        reason: "ancestor_unavailable",
      });
      expect((await served(item.id)).properties, at).toMatchObject({
        title,
        body: "their words",
      });
      expect(value(await device.get(item.id))?.properties, at).toMatchObject({
        body: "my words",
      });

      value(await device.release({ id: edit.id }));
      value(await device.drain());

      const kept = await lastWrite(device);
      expect(kept, at).toMatchObject({ verdict: "conflicted" });
      const copy = kept.conflicted_copy_id ?? "";
      trackItem(ctx, copy);
      expect((await served(copy)).properties, at).toMatchObject({
        title,
        body: "my words",
      });
      expect((await served(item.id)).properties, at).toMatchObject({
        title,
        body: "their words",
      });
    }
}, 120_000);

it("refuses an exact edit behind a keyed create that landed on text the copy never showed", async () => {
  for (const [label, [first, ...edits]] of HISTORIES) {
    const item = await theirs(first ?? {}, ...edits);
    const device = await deviceOf();
    const create = value(
      await device.create({
        type: "core.note",
        source: ctx.source,
        sourceId: item.key,
        properties: { title: "A" },
      }),
    );
    value(
      await device.update(create.item_id ?? "", {
        version: 0,
        properties: { body: "my words" },
        exact: true,
      }),
    );

    value(await device.drain());

    expect(await lastWrite(device), label).toMatchObject({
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
