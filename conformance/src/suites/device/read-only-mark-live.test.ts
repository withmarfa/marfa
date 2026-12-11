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
import { requireBinary } from "./harness.js";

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
