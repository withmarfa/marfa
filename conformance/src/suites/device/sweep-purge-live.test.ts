import { rmSync } from "node:fs";
import { dirname } from "node:path";
import { afterAll, beforeAll, expect, it, vi } from "vitest";
import type { MarfaClient } from "../../client/api.js";
import { CliDevice, newStore } from "../../device/cli-adapter.js";
import type { Change, FollowReport, Outcome } from "../../device/protocol.js";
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
  writerOf,
} from "../../utils/moved-clock.js";
import { requireBinary } from "./harness.js";

// A server of its own: the fixture moves the clock and runs the retention sweep, which purges from the whole instance's bin.

let server: FreshServer;
let writer: MarfaClient;
const stores: string[] = [];

beforeAll(async () => {
  const signal = AbortSignal.timeout(FRESH_SERVER_TIMEOUT_MS);
  server = await bootFreshServer("device-sweep-purge", QUIET_SCHEDULE);
  writer = writerOf(server);
  await quiet(server, ["trash-purge"], signal);
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  for (const store of stores)
    rmSync(dirname(store), { recursive: true, force: true });
  await server.stop();
}, FRESH_SERVER_TIMEOUT_MS);

function value<T>(answer: Outcome<T>): T {
  expect(answer.ok, JSON.stringify(answer)).toBe(true);
  if (!answer.ok) throw new Error(answer.refusal.raw);
  return answer.value;
}

function device(label: string): CliDevice {
  const store = newStore(label);
  stores.push(store);
  return new CliDevice({
    binary: requireBinary(),
    store,
    url: server.apiUrl,
    key: server.workingKey,
  });
}

async function made(type: string, title: string): Promise<string> {
  const item = await writer.createItem({
    type,
    tier: "library",
    properties: { title },
  });
  expect(item.status, JSON.stringify(item.error)).toBe(201);
  return item.data.item.id;
}

async function referencing(from: string, to: string): Promise<string> {
  const edge = await writer.createEdge({
    from_id: from,
    to_id: to,
    edge_type: "references",
  });
  expect(edge.status, JSON.stringify(edge.error)).toBe(201);
  return edge.data.edge.id;
}

async function listingPages(): Promise<number> {
  return (await server.output())
    .split("\n")
    .filter((line) => line.startsWith("{"))
    .map((line) => JSON.parse(line) as { method?: string; route?: string })
    .filter((entry) => entry.method === "GET" && entry.route === "/items")
    .length;
}

async function held(copy: CliDevice): Promise<string[]> {
  return value(await copy.list({ allStates: true })).map((item) => item.id);
}

async function heldEdges(copy: CliDevice, to: string): Promise<string[]> {
  return value(await copy.edgesTo(to)).map((edge) => edge.id);
}

function toldOf(follow: { stdout: string }, id: string, event: string) {
  return follow.stdout
    .split("\n")
    .filter((line) => line.startsWith("{"))
    .map((line) => JSON.parse(line) as Partial<Change>)
    .some((change) => change.event === event && change.item_id === id);
}

/** Writes a note after the change and waits for the follow to tell it, so a change not told by then was never told. */
async function toldBy(
  follow: { stdout: string; stderr: string },
  id: string,
  event: string,
): Promise<string> {
  const sentinel = await made("core.note", "sentinel");
  await vi.waitFor(
    () => {
      expect(
        toldOf(follow, sentinel, "item.created"),
        `the follow never told the sentinel: ${follow.stdout} ${follow.stderr}`,
      ).toBe(true);
    },
    { timeout: 30_000, interval: 50 },
  );
  expect(
    toldOf(follow, id, event),
    `the follow told no ${event} for ${id}: ${follow.stdout}`,
  ).toBe(true);
  return sentinel;
}

// retry: 0 because a failed try leaves its rows and a moved clock on the file's server.
it(
  "takes a sweep's purge as events, as a requested purge, without expiring a copy or reading a listing page",
  { retry: 0 },
  async ({ signal }) => {
    const config = (await writer.getConfig()).data as Record<string, unknown>;
    const set = await writer.updateConfig({
      ...config,
      trash_retention_days: 1,
    });
    expect(set.status, JSON.stringify(set.error)).toBe(200);

    const kept = await made("core.note", "kept");
    const requested = await made("core.note", "purged on request");
    const swept = await made("core.note", "purged by the sweep");
    const task = await made("core.task", "held by the other slice");
    const requestedEdge = await referencing(requested, kept);
    const sweptEdge = await referencing(swept, kept);
    for (const id of [requested, swept])
      expect((await writer.deleteItem(id)).status).toBe(200);

    const following = device("sweep-purge-follow");
    const catching = device("sweep-purge-catch-up");
    const elsewhere = device("sweep-purge-elsewhere");
    for (const copy of [following, catching])
      value(
        await copy.hydrate(["core.note"], "library", {
          edgeTypes: ["references"],
        }),
      );
    // The witness: a hydration reads listing pages, and the log records each.
    const beforeOther = await listingPages();
    value(await elsewhere.hydrate(["core.task"], "library"));
    expect(await listingPages()).toBeGreaterThan(beforeOther);
    expect(await held(elsewhere)).toEqual([task]);
    for (const copy of [following, catching]) {
      expect((await held(copy)).sort()).toEqual(
        [kept, requested, swept].sort(),
      );
      expect((await heldEdges(copy, kept)).sort()).toEqual(
        [requestedEdge, sweptEdge].sort(),
      );
    }

    const follow = following.holdFollow(120);
    try {
      expect((await writer.purgeItem(requested)).status).toBe(200);
      const sentinels = [await toldBy(follow, requested, "item.purged")];

      const before = await listingPages();
      await movedClock(server).advance(2 * DAY_MS);
      const sweep = await runJob(server, "trash-purge", signal);
      expect(sweep.outcome).toBe("succeeded");
      expect(sweep.result).toMatchObject({ deleted: 1 });
      expect((await writer.getItem(swept)).status).toBe(404);
      // The sentinel is written after the sweep, so the follow telling it shows the held stream outlived the sweep.
      sentinels.push(await toldBy(follow, swept, "item.purged"));
      follow.interrupt();
      await follow.exited();
      expect(follow.exitCode(), follow.stderr).toBe(0);
      const report = JSON.parse(
        follow.stdout.trim().split("\n").at(-1) ?? "null",
      ) as FollowReport;
      expect(report.reconnects).toBe(0);

      value(await catching.catchUp());
      value(await elsewhere.catchUp());
      expect(
        await listingPages(),
        "a device read a listing page after the sweep",
      ).toBe(before);

      for (const copy of [following, catching]) {
        expect(value(await copy.status()).hydration).toBe("complete");
        expect((await held(copy)).sort()).toEqual([kept, ...sentinels].sort());
        expect(await heldEdges(copy, kept)).toEqual([]);
        const [byRequest, bySweep] = [
          await copy.get(requested),
          await copy.get(swept),
        ];
        expect(byRequest.ok).toBe(false);
        expect(bySweep.ok).toBe(false);
        if (!byRequest.ok && !bySweep.ok)
          expect(bySweep.refusal.code).toBe(byRequest.refusal.code);
      }
      expect(value(await elsewhere.status()).hydration).toBe("complete");
      expect(await held(elsewhere)).toEqual([task]);
    } finally {
      await follow.stop();
    }
  },
);
