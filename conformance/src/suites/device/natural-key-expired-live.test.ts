import { afterAll, beforeAll, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import { CliDevice, newStore } from "../../device/cli-adapter.js";
import type { Outcome } from "../../device/protocol.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import {
  DAY_MS,
  movedClock,
  QUIET_SCHEDULE,
  quiet,
  runJob,
} from "../../utils/moved-clock.js";
import { clientsFor } from "../../utils/own-blob-server.js";
import { requireBinary } from "./harness.js";

const TYPE = "user.device-expired-key";

let server: FreshServer;
let working: MarfaClient;

beforeAll(async () => {
  const signal = AbortSignal.timeout(FRESH_SERVER_TIMEOUT_MS);
  server = await bootFreshServer("device-natural-key-expired", QUIET_SCHEDULE);
  ({ working } = clientsFor(server));
  await quiet(server, ["feed-expiry", "event-log-cleanup"], signal);
  const registered = await working.registerType({
    id: TYPE,
    fields: { title: { type: "string" } },
    retention_policy: { feed_days: 1 },
  } as never);
  expect(registered.status, JSON.stringify(registered.error)).toBe(201);
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server.stop();
}, FRESH_SERVER_TIMEOUT_MS);

function value<T>(answer: Outcome<T>): T {
  expect(answer.ok, JSON.stringify(answer)).toBe(true);
  if (!answer.ok) throw new Error(answer.refusal.raw);
  return answer.value;
}

async function landsAsNewItem(
  copy: "caught up" | "not yet caught up",
  signal: AbortSignal,
): Promise<void> {
  const key = `expired-${copy.replaceAll(" ", "-")}-${String(Date.now())}`;
  const made = await working.createItem({
    type: TYPE,
    tier: "feed",
    source_id: key,
    properties: { title: "first" },
  } as never);
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  const binned = made.data.item.id;

  const device = new CliDevice({
    binary: requireBinary(),
    store: newStore(`natural-key-expired-${copy.replaceAll(" ", "-")}`),
    url: server.apiUrl,
    key: server.workingKey,
  });
  value(await device.hydrate([TYPE], "feed"));
  expect(value(await device.get(binned)).state).toBe("active");

  await movedClock(server).advance(3 * DAY_MS);
  const run = await runJob(server, "feed-expiry", signal);
  expect(run.outcome, String(run.error)).toBe("succeeded");
  if (copy === "caught up") value(await device.catchUp());

  const queued = value(
    await device.create({
      type: TYPE,
      tier: "feed",
      sourceId: key,
      properties: { title: "second" },
    }),
  );
  const report = value(await device.drain());
  const verdict = report.verdicts.find((entry) => entry.id === queued.id);
  expect(verdict?.verdict, JSON.stringify(verdict)).toBe("accepted");
  expect(verdict?.item_id).not.toBe(binned);
  const fresh = verdict?.item_id ?? "";

  const served = await working.getItem(fresh);
  expect(served.data.item.state).toBe("active");
  expect(served.data.item.source_id).toBe(key);
  expect(served.data.item.properties.title).toBe("second");

  value(await device.catchUp());
  const mine = value(await device.get(fresh));
  expect(mine.state).toBe("active");
  expect(mine.source_id).toBe(key);
  expect(mine.properties.title).toBe("second");

  const old = (await working.getItem(binned, "any")).data.item;
  expect(old.state).toBe("trashed");
  expect(old.source_id ?? null).toBeNull();
  expect(old.properties.title).toBe("first");
}

it("lands a keyed create on a new item where the feed's expiry binned the item and the copy has caught up, and frees the key on the binned one", async ({
  signal,
}) => {
  await landsAsNewItem("caught up", signal);
});

it("lands a keyed create on a new item where the feed's expiry binned the item and the copy has not caught up, and frees the key on the binned one", async ({
  signal,
}) => {
  await landsAsNewItem("not yet caught up", signal);
});
