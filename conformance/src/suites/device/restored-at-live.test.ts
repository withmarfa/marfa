import { afterAll, beforeAll, describe, expect, it } from "vitest";
import type { MarfaClient } from "../../client/api.js";
import { CliDevice, newStore } from "../../device/cli-adapter.js";
import type { Item, Outcome } from "../../device/protocol.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { clientsFor } from "../../utils/own-blob-server.js";
import { asStoreBeforeRestoredAt, requireBinary } from "./harness.js";

let server: FreshServer;
let working: MarfaClient;

beforeAll(async () => {
  server = await bootFreshServer("device-restored-at");
  ({ working } = clientsFor(server));
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server.stop();
}, FRESH_SERVER_TIMEOUT_MS);

function value<T>(answer: Outcome<T>): T {
  expect(answer.ok, JSON.stringify(answer)).toBe(true);
  if (!answer.ok) throw new Error(answer.refusal.raw);
  return answer.value;
}

function device(label: string): CliDevice {
  return new CliDevice({
    binary: requireBinary(),
    store: newStore(label),
    url: server.apiUrl,
    key: server.workingKey,
  });
}

async function held(on: CliDevice, id: string): Promise<Item> {
  return value(await on.get(id));
}

async function note(title: string): Promise<string> {
  const made = await working.createItem({
    type: "core.note",
    tier: "feed",
    properties: { title, body: "body" },
  });
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  return made.data.item.id;
}

async function served(id: string): Promise<string | null> {
  const read = await working.getItem(id);
  expect(read.status, JSON.stringify(read.error)).toBe(200);
  return read.data.item.restored_at;
}

describe("restored_at in a working copy", () => {
  it("holds restored_at as the server answers it, and stamps it on an item the device brings back offline", async () => {
    const online = await note("restored on the server");
    const offline = await note("restored on the device");
    expect((await working.deleteItem(online)).ok).toBe(true);
    expect((await working.restoreItem(online)).status).toBe(200);
    const restoredAt = await served(online);
    expect(restoredAt).toEqual(expect.any(String));

    const copy = device("restored-at");
    value(await copy.hydrate(["core.note"], "feed"));
    expect((await held(copy, online)).restored_at).toBe(restoredAt);
    expect((await held(copy, offline)).restored_at).toBeNull();

    value(await copy.deleteItem(offline));
    value(await copy.restoreItem(offline));
    const stamped = (await held(copy, offline)).restored_at;
    expect(stamped).toEqual(expect.any(String));

    value(await copy.drain());
    value(await copy.catchUp());
    const answered = await served(offline);
    expect(answered).toEqual(expect.any(String));
    expect((await held(copy, offline)).restored_at).toBe(answered);

    expect((await working.deleteItem(online)).ok).toBe(true);
    expect((await working.restoreItem(online)).status).toBe(200);
    value(await copy.catchUp());
    expect((await held(copy, online)).restored_at).toBe(await served(online));
    expect(await served(online)).not.toBe(restoredAt);
  });

  it("reads restored_at on a copy upgraded from before it held it, once the refill the upgrade owes has run", async () => {
    const restored = await note("restored before the upgrade");
    expect((await working.deleteItem(restored)).ok).toBe(true);
    expect((await working.restoreItem(restored)).status).toBe(200);
    const restoredAt = await served(restored);
    expect(restoredAt).toEqual(expect.any(String));

    const copy = device("restored-at-upgrade");
    value(await copy.hydrate(["core.note"], "feed"));
    const queued = value(
      await copy.create({
        type: "core.note",
        tier: "feed",
        properties: { title: "queued before the upgrade", body: "body" },
      }),
    );
    asStoreBeforeRestoredAt(copy.store);

    const status = value(await copy.status());
    expect(status.hydration).toBe("stale");
    // The witness: the upgraded copy does not hold the time until it reads the item again.
    expect((await held(copy, restored)).restored_at).toBeNull();
    expect(value(await copy.queue()).map((write) => write.id)).toEqual([
      queued.id,
    ]);
    const refused = await copy.catchUp();
    expect(refused.ok ? refused.value : refused.refusal).toMatchObject({
      code: "copy_expired",
      raw: expect.stringContaining("catchup_too_old"),
    });

    const refill = value(await copy.hydrate(["core.note"], "feed"));
    expect(refill.in_place).toBe(true);
    expect((await held(copy, restored)).restored_at).toBe(restoredAt);
    expect(value(await copy.queue()).map((write) => write.id)).toEqual([
      queued.id,
    ]);
    value(await copy.drain());
    expect(value(await copy.queue()).map((write) => write.verdict)).toEqual([
      "accepted",
    ]);
  });
});
