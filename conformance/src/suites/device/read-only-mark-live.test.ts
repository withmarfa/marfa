import { DatabaseSync } from "node:sqlite";
import { afterAll, beforeAll, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import { CliDevice, newStore } from "../../device/cli-adapter.js";
import type { Outcome } from "../../device/protocol.js";
import {
  connectorFor,
  type RegisteredConnector,
} from "../../utils/registered-connector.js";
import {
  cleanup,
  createTestContext,
  getOwnerClient,
  trackItem,
} from "../../utils/setup.js";
import {
  asStoreBeforeLastActivity,
  asStoreBeforeReadOnlyMark,
  requireBinary,
} from "./harness.js";

const REASON = "Shared with view access only";

let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;
let apiKey: string;

beforeAll(async () => {
  ({ client, ctx, apiUrl, apiKey } = await createTestContext(
    "device",
    "read-only-mark",
  ));
});

afterAll(async () => {
  if (ctx) await cleanup(ctx);
});

function value<T>(answer: Outcome<T>): T {
  expect(answer.ok, JSON.stringify(answer)).toBe(true);
  if (!answer.ok) throw new Error(answer.refusal.raw);
  return answer.value;
}

// The copy reads read_only every 15 minutes; a read that long ago makes the next catch-up read it.
function readLongAgo(device: CliDevice): void {
  const store = new DatabaseSync(device.store);
  try {
    store
      .prepare("UPDATE meta SET value = ? WHERE key = 'read_only_read_at'")
      .run(String(Math.floor(Date.now() / 1000) - 16 * 60));
  } finally {
    store.close();
  }
}

function claimant(label: string) {
  return connectorFor(ctx, label, {
    register: false,
    keyChanges: {
      sources: [ctx.source],
      type_permissions: { "core.note": "write" },
    },
  });
}

async function register(connector: RegisteredConnector, label: string) {
  const registered = await connector.client.registerConnector({
    name: `${ctx.runId} ${label}`,
  });
  expect(registered.status, JSON.stringify(registered.error)).toBe(201);
}

it("clears an item's mark in a working copy once the connector that marked it is revoked, and marks it again once a connector that holds its source registers", async () => {
  const made = await client.createItem({
    type: "core.note",
    tier: "library",
    properties: { title: `${ctx.runId} marked`, body: "" },
  });
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  const note = made.data.item;
  trackItem(ctx, note.id);
  const marking = await claimant("marking");
  await register(marking, "marking");
  // Installing a connector's plugin changes the types the copy holds, so the one registered later is installed before the copy is made.
  const later = await claimant("registered again");
  const marked = await marking.client.updateItem(note.id, {
    read_only_reason: REASON,
    version: note.version,
  });
  expect(marked.status, JSON.stringify(marked.error)).toBe(200);

  const device = new CliDevice({
    binary: requireBinary(),
    store: newStore("read-only-mark"),
    url: apiUrl,
    key: apiKey,
  });
  value(await device.hydrate(["core.note"], "library"));
  const markOf = async () => {
    const held = value(await device.get(note.id));
    return [held.read_only, held.read_only_reason ?? null];
  };
  const look = async () => {
    readLongAgo(device);
    value(await device.catchUp());
  };
  expect(await markOf()).toEqual([true, REASON]);

  // The witness: a read while the connector stands keeps the mark.
  await look();
  expect(await markOf()).toEqual([true, REASON]);

  expect((await getOwnerClient().revokeKey(marking.keyId)).ok).toBe(true);
  const served = await client.getItem(note.id);
  expect(served.data.item).toMatchObject({
    read_only: false,
    read_only_reason: REASON,
  });
  await look();
  expect(await markOf(), "a revoked connector's mark stayed").toEqual([
    false,
    REASON,
  ]);

  await register(later, "registered again");
  await look();
  expect(await markOf(), "a mark in force again was not held").toEqual([
    true,
    REASON,
  ]);
});

async function markedNote(label: string) {
  const made = await client.createItem({
    type: "core.note",
    tier: "library",
    properties: { title: `${ctx.runId} ${label}`, body: "" },
  });
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  trackItem(ctx, made.data.item.id);
  const marking = await claimant(label);
  await register(marking, label);
  const marked = await marking.client.updateItem(made.data.item.id, {
    read_only_reason: REASON,
    version: made.data.item.version,
  });
  expect(marked.status, JSON.stringify(marked.error)).toBe(200);
  const copy = new CliDevice({
    binary: requireBinary(),
    store: newStore(label),
    url: apiUrl,
    key: apiKey,
  });
  value(await copy.hydrate(["core.note"], "library"));
  return { item: marked.data.item, copy };
}

it("reads an item's read_only_reason on a copy upgraded from before it held it, once the refill the upgrade owes has run", async () => {
  const { item, copy } = await markedNote("read-only-mark-upgrade");
  const markOf = async () => {
    const held = value(await copy.get(item.id));
    return [held.read_only, held.read_only_reason ?? null];
  };
  expect(await markOf()).toEqual([true, REASON]);
  asStoreBeforeReadOnlyMark(copy.store);

  expect(value(await copy.status()).hydration).toBe("stale");
  // The witness: the upgraded copy holds no mark until it reads the item again.
  expect(await markOf()).toEqual([false, null]);
  const refill = value(await copy.hydrate(["core.note"], "library"));
  expect(refill.in_place).toBe(true);
  expect(await markOf()).toEqual([true, REASON]);
});

it("holds the server's last_activity_at for a marked item on a copy upgraded from before it held it, once the refill the upgrade owes has run", async () => {
  const { item, copy } = await markedNote("read-only-mark-activity-upgrade");
  const updatedAt = item.updated_at ?? "";
  const lastActivityAt = item.last_activity_at ?? "";
  expect(lastActivityAt).not.toBe("");
  expect(lastActivityAt < updatedAt).toBe(true);
  expect(value(await copy.get(item.id)).last_activity_at).toBe(lastActivityAt);
  asStoreBeforeLastActivity(copy.store);

  expect(value(await copy.status()).hydration).toBe("stale");
  // The witness: the upgraded copy stands in with the time of the mark until it reads the item again.
  expect(value(await copy.get(item.id)).last_activity_at).toBe(updatedAt);
  const refill = value(await copy.hydrate(["core.note"], "library"));
  expect(refill.in_place).toBe(true);
  expect(
    value(await copy.get(item.id)).last_activity_at,
    "the copy kept the time of the mark",
  ).toBe(lastActivityAt);
});
