import { randomUUID } from "node:crypto";
import { rmSync } from "node:fs";
import { dirname } from "node:path";
import { afterAll, beforeAll, expect, it } from "vitest";
import type { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import { BindingDevice } from "../../device/binding-adapter.js";
import { newStore } from "../../device/cli-adapter.js";
import type { Outcome } from "../../device/protocol.js";
import {
  cleanup,
  createTestContext,
  trackEdge,
  trackItem,
  trackKey,
} from "../../utils/setup.js";
import { requireModule } from "./harness.js";

/**
 * A preview and a trash of several items through the binding against a real
 * server, which decides what a trash takes with an item and what its digest
 * stands for.
 */

let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;
const devices: BindingDevice[] = [];

beforeAll(async () => {
  ({ client, ctx, apiUrl } = await createTestContext(
    "device",
    "trash-several",
  ));
});

afterAll(async () => {
  for (const made of devices) {
    await made.close();
    rmSync(dirname(made.store), { recursive: true, force: true });
  }
  if (ctx) await cleanup(ctx);
});

function value<T>(answer: Outcome<T>): T {
  expect(answer.ok, JSON.stringify(answer)).toBe(true);
  if (!answer.ok) throw new Error(answer.refusal.raw);
  return answer.value;
}

async function note(title: string): Promise<string> {
  const created = await client.createItem({
    type: "core.note",
    source: ctx.source,
    properties: { title, body: title },
  });
  expect(created.ok, JSON.stringify(created.error)).toBe(true);
  trackItem(ctx, created.data.item.id);
  return created.data.item.id;
}

/** `child` beneath `parent`, which a trash of the parent takes with it. */
async function beneath(parent: string, child: string): Promise<void> {
  const edge = await client.createEdge({
    from_id: parent,
    to_id: child,
    edge_type: "parent-of",
  });
  expect(edge.ok, JSON.stringify(edge.error)).toBe(true);
  trackEdge(ctx, edge.data.edge.id);
}

async function hydrated(label: string): Promise<BindingDevice> {
  // A source is one key's alone, and a retried test mints again.
  const source = `${ctx.source}-${label}-${randomUUID()}`;
  const minted = await client.createKey({
    label: source,
    source,
    default_tier: "library",
    permissions: [],
    type_permissions: { "core.note": "write" },
    edge_permissions: { "parent-of": "write" },
  });
  expect(minted.ok, JSON.stringify(minted.error)).toBe(true);
  trackKey(ctx, minted.data.id);
  const device = await BindingDevice.start({
    module: requireModule(),
    store: newStore(`trash-several-${label}`),
    url: apiUrl,
    key: minted.data.key,
  });
  devices.push(device);
  value(
    await device.call("hydrateWith", ["core.note"], "library", ["parent-of"]),
  );
  return device;
}

async function binned(device: BindingDevice): Promise<string[]> {
  const listed = value(
    await device.call<{ items: Array<{ id: string }> }>("list", {
      states: ["trashed"],
    }),
  );
  return listed.items.map((item) => item.id);
}

it("previews and trashes several items on a real server, answering settled once the copy shows what the trash took", async () => {
  const parent = await note("Trashed parent");
  const child = await note("Taken with its parent");
  const named = await note("Trashed beside them");
  const left = await note("Left alone");
  await beneath(parent, child);
  const device = await hydrated("settled");

  const preview = value(await device.previewTrash([parent, named, parent]));
  expect(preview.count).toBe(3);
  expect(preview.items.map((item) => item.id)).toEqual([parent, named]);
  expect(preview.items[0]!.takes.map((taken) => taken.id)).toEqual([child]);
  // The witness: the preview moved nothing.
  expect(await binned(device)).not.toContain(parent);

  expect(value(await device.trashItems(preview))).toEqual({ settled: true });
  const shown = await binned(device);
  expect(shown).toEqual(expect.arrayContaining([parent, child, named]));
  expect(shown).not.toContain(left);
  expect(value(await device.queue())).toEqual([]);
  for (const id of [parent, child, named]) {
    expect((await client.getItem(id, "trashed")).ok, id).toBe(true);
  }
  expect((await client.getItem(left)).data.item.state).toBe("active");
});

it("passes on a real server's refusal of a plan that changed since the preview", async () => {
  const parent = await note("Previewed alone");
  const device = await hydrated("changed");
  const preview = value(await device.previewTrash([parent]));
  const child = await note("Added since the preview");
  await beneath(parent, child);

  const refused = await device.trashItems(preview);
  expect(refused.ok, "a trash went through on a stale preview").toBe(false);
  if (refused.ok) return;
  expect(refused.refusal.server).toMatchObject({
    status: 409,
    code: "trash_plan_changed",
  });
  expect(await binned(device)).not.toContain(parent);
  expect((await client.getItem(parent)).data.item.state).toBe("active");

  // The witness: previewed again, the same trash goes through.
  const again = value(await device.previewTrash([parent]));
  expect(value(await device.trashItems(again))).toEqual({ settled: true });
  expect(await binned(device)).toContain(parent);
});
