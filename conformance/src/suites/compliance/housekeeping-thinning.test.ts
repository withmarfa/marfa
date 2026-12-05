import { afterAll, beforeAll, describe, expect, it } from "vitest";
import type { MarfaClient } from "../../client/api.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  stopFreshServers,
  type FreshServer,
} from "../../utils/fresh-server.js";
import {
  DAY_MS,
  HOUR_MS,
  movedClock,
  QUIET_SCHEDULE,
  quiet,
  runJob,
  writerOf,
} from "../../utils/moved-clock.js";
import {
  history,
  item,
  register,
  thin,
  update,
} from "../../utils/version-history.js";

const BOOT_HOOK_MS = 2 * FRESH_SERVER_TIMEOUT_MS;

// The instance defaults differ from the built-in ones, so a job reading any other value thins differently; the type declaring a field is the witness.

afterAll(stopFreshServers, 2 * FRESH_SERVER_TIMEOUT_MS);

// The daily window is no smaller than the recent one, and the weekly no smaller than the daily.
const DEFAULTS = {
  ...QUIET_SCHEDULE,
  MARFA_VERSION_RECENT_DAYS: "1",
  MARFA_VERSION_DAILY_SNAPSHOT_DAYS: "2",
  MARFA_VERSION_WEEKLY_SNAPSHOT_DAYS: "20",
};

async function toNoon(clock: ReturnType<typeof movedClock>): Promise<void> {
  const soon = new Date(clock.now() + 60 * 60_000);
  let noon = Date.UTC(
    soon.getUTCFullYear(),
    soon.getUTCMonth(),
    soon.getUTCDate(),
    12,
  );
  if (noon < soon.getTime()) noon += DAY_MS;
  await clock.advance(noon - clock.now());
}

async function awayFromMidnight(
  clock: ReturnType<typeof movedClock>,
): Promise<void> {
  const intoDay = clock.now() % DAY_MS;
  if (intoDay > DAY_MS - 120_000) await clock.advance(DAY_MS - intoDay + 1_000);
}

describe("version thinning by the instance defaults", () => {
  let server: FreshServer;
  let writer: MarfaClient;
  let clock: ReturnType<typeof movedClock>;

  beforeAll(async () => {
    const signal = AbortSignal.timeout(BOOT_HOOK_MS);

    server = await bootFreshServer("housekeeping-thinning", DEFAULTS);
    writer = writerOf(server);
    clock = movedClock(server);
    await quiet(server, ["version-thinning"], signal);
  }, BOOT_HOOK_MS);

  it(
    "takes recent_days from the instance default when no type in the chain declares it",
    async ({ signal }) => {
      await awayFromMidnight(clock);
      const bare = await register(writer);
      const partial = await register(writer, { max_versions: 100 });
      const declaring = await register(writer, { recent_days: 30 });
      const left = await item(writer, bare);
      const other = await item(writer, partial);
      const kept = await item(writer, declaring);
      await update(writer, left, 4);
      await update(writer, other, 4);
      await update(writer, kept, 4);

      // A day and a half on: past the default's day, inside the declared thirty.
      await clock.advance(1.5 * DAY_MS);
      await thin(server, signal);

      // Four snapshots from one day: the default keeps the latest of the day.
      expect(await history(writer, left)).toEqual([4]);
      // A type that declares another field leaves this one to the default.
      expect(await history(writer, other)).toEqual([4]);
      // The witness: the same four snapshots, kept by the declared window.
      expect(await history(writer, kept)).toEqual([1, 2, 3, 4]);
    },
    FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "answers no fingerprint of a snapshot it thinned, and keeps the fingerprint of each snapshot it kept",
    async ({ signal }) => {
      await awayFromMidnight(clock);
      const id = await item(writer, await register(writer));
      await update(writer, id, 4);
      const before = await writer.getVersions(id);
      expect(before.status, JSON.stringify(before.error)).toBe(200);
      const prints = new Map(
        before.data.data.map((v) => [v.version, v.fingerprint]),
      );
      // The witness: before the run, every snapshot is answered its own fingerprint.
      expect([...prints.keys()]).toEqual([1, 2, 3, 4]);
      expect(new Set(prints.values()).size).toBe(4);
      for (const print of prints.values()) {
        expect(print).toMatch(/^1:[0-9a-f]{64}$/);
      }

      await clock.advance(1.5 * DAY_MS);
      await thin(server, signal);

      const after = await writer.getVersions(id);
      expect(after.data.data.map((v) => [v.version, v.fingerprint])).toEqual([
        [4, prints.get(4)],
      ]);
      const text = JSON.stringify([
        after.data,
        (await writer.getItem(id)).data,
      ]);
      for (const version of [1, 2, 3]) {
        expect(text).not.toContain(prints.get(version));
      }
    },
    FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "takes daily_snapshot_days from the instance default when no type in the chain declares it",
    async ({ signal }) => {
      // A Monday noon, so the snapshots of a Monday and a Tuesday share a
      // week and differ in day.
      const now = new Date(clock.now());
      const monday = Date.UTC(
        now.getUTCFullYear(),
        now.getUTCMonth(),
        now.getUTCDate() + ((8 - now.getUTCDay()) % 7 || 7),
        12,
      );
      await clock.advance(monday - clock.now());

      const bare = await register(writer);
      const partial = await register(writer, { max_versions: 100 });
      const declaring = await register(writer, { daily_snapshot_days: 60 });
      const left = await item(writer, bare);
      const other = await item(writer, partial);
      const kept = await item(writer, declaring);
      const all = [left, other, kept];
      for (const id of all) await update(writer, id, 2);
      await clock.advance(DAY_MS);
      for (const id of all) await update(writer, id, 1);

      // Thursday evening: the Tuesday's snapshot is two days and a quarter
      // old, past the default's two days and inside the declared sixty.
      await clock.advance(2.25 * DAY_MS);
      await thin(server, signal);

      // Past the daily window the week keeps one snapshot, the latest.
      expect(await history(writer, left)).toEqual([3]);
      expect(await history(writer, other)).toEqual([3]);
      // The witness: inside the declared window a day keeps one, so the
      // Monday's latest and the Tuesday's stay.
      expect(await history(writer, kept)).toEqual([2, 3]);
    },
    FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "takes weekly_snapshot_days from the instance default when no type in the chain declares it",
    async ({ signal }) => {
      await awayFromMidnight(clock);
      const bare = await register(writer);
      const partial = await register(writer, { max_versions: 100 });
      const declaring = await register(writer, { weekly_snapshot_days: 365 });
      const left = await item(writer, bare);
      const other = await item(writer, partial);
      const kept = await item(writer, declaring);
      const all = [left, other, kept];
      for (const id of all) await update(writer, id, 2);

      // The newest snapshot is written twenty days and a half on, and the
      // first two are then twenty-one days old: past the default's twenty.
      await clock.advance(20.5 * DAY_MS);
      for (const id of all) await update(writer, id, 1);
      await clock.advance(0.5 * DAY_MS);
      await thin(server, signal);

      // Beyond the weekly window a snapshot is removed.
      expect(await history(writer, left)).toEqual([3]);
      expect(await history(writer, other)).toEqual([3]);
      // The witness: inside the declared year a week keeps one.
      expect(await history(writer, kept)).toEqual([2, 3]);
    },
    FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "thins an item whose type is no longer registered by the instance defaults",
    async ({ signal }) => {
      await awayFromMidnight(clock);
      const keeping = { recent_days: 3650 };
      const gone = await register(writer, keeping);
      const registered = await register(writer, keeping);
      const orphan = await item(writer, gone);
      const witness = await item(writer, registered);
      await update(writer, orphan, 4);
      await update(writer, witness, 4);
      const removed = await writer.deleteType(gone, true);
      expect(removed.status, JSON.stringify(removed.error)).toBe(200);

      await clock.advance(1.5 * DAY_MS);
      await thin(server, signal);

      // The defaults keep the latest snapshot of the day.
      expect(await history(writer, orphan)).toEqual([4]);
      // The witness: the policy the removed type held, kept by a type that
      // still holds it.
      expect(await history(writer, witness)).toEqual([1, 2, 3, 4]);
    },
    FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "thins by day inside the daily window where a type declares only a weekly_snapshot_days of 0",
    async ({ signal }) => {
      const bare = await register(writer);
      const weeklyZero = await register(writer, { weekly_snapshot_days: 0 });
      // The witness: a recent window of thirty days holds every snapshot of
      // the history below but the oldest, so none goes for being a second one
      // of its day.
      const keeping = await register(writer, { recent_days: 30 });
      const ids = [
        await item(writer, bare),
        await item(writer, weeklyZero),
        await item(writer, keeping),
      ];

      // The run is a noon, thirty-one days on, and a snapshot is written at
      // each of these: thirty-one days before it, past every default window;
      // 22:00 on the second day before it, and 08:00 and 10:00 on the day
      // before it, all three past the recent window of a day and inside the
      // daily window of two, the last two on one UTC day; and two hours before it.
      await toNoon(clock);
      for (const id of ids) await update(writer, id, 1);
      const steps = [
        31 * DAY_MS - 38 * HOUR_MS,
        10 * HOUR_MS,
        2 * HOUR_MS,
        24 * HOUR_MS,
        2 * HOUR_MS,
      ];
      for (const [at, step] of steps.entries()) {
        await clock.advance(step);
        if (at < steps.length - 1) {
          for (const id of ids) await update(writer, id, 1);
        }
      }
      await thin(server, signal);

      // The default weekly window of twenty days removes the oldest; the daily window keeps the later of two on one day.
      expect(await history(writer, ids[0])).toEqual([2, 4, 5]);
      // A weekly window of 0 keeps the oldest, past every window; the daily window of two days keeps the latest of a day.
      expect(await history(writer, ids[1])).toEqual([1, 2, 4, 5]);
      expect(await history(writer, ids[2])).toEqual([2, 3, 4, 5]);
    },
    FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "keeps every snapshot inside a recent_days a type declares alone, though it is longer than the weekly window",
    async ({ signal }) => {
      const bare = await register(writer);
      const declaring = await register(writer, { recent_days: 30 });
      const ids = [await item(writer, bare), await item(writer, declaring)];

      await toNoon(clock);
      for (const id of ids) await update(writer, id, 3);
      await clock.advance(25 * DAY_MS);
      for (const id of ids) await update(writer, id, 1);
      await clock.advance(1_000);
      await thin(server, signal);

      // Twenty-five days old: past the default weekly window, inside the declared recent one, so the type keeps all four.
      expect(await history(writer, ids[0])).toEqual([4]);
      expect(await history(writer, ids[1])).toEqual([1, 2, 3, 4]);
    },
    FRESH_SERVER_TIMEOUT_MS,
  );
});

describe("version thinning by the default for most versions", () => {
  it(
    "takes max_versions from the instance default when no type in the chain declares it",
    async ({ signal }) => {
      const server = await bootFreshServer("housekeeping-thinning-max", {
        ...QUIET_SCHEDULE,
        MARFA_VERSION_MAX_VERSIONS: "2",
      });
      try {
        await quiet(server, ["version-thinning"], signal);
        const writer = writerOf(server);
        const bare = await register(writer);
        const partial = await register(writer, { recent_days: 30 });
        const declaring = await register(writer, { max_versions: 10 });
        const left = await item(writer, bare);
        const other = await item(writer, partial);
        const kept = await item(writer, declaring);
        for (const id of [left, other, kept]) await update(writer, id, 4);

        await thin(server, signal);

        expect(await history(writer, left)).toEqual([3, 4]);
        expect(await history(writer, other)).toEqual([3, 4]);
        expect(await history(writer, kept)).toEqual([1, 2, 3, 4]);
      } finally {
        await server.stop();
      }
    },
    2 * FRESH_SERVER_TIMEOUT_MS,
  );
});

describe("version thinning while a type is replaced", () => {
  it(
    "thins each item by the policy as it stands when its snapshots are removed",
    async ({ signal }) => {
      const server = await bootFreshServer(
        "housekeeping-thinning-race",
        QUIET_SCHEDULE,
      );
      try {
        await quiet(server, ["version-thinning"], signal);
        const writer = writerOf(server);
        const first = await register(writer, { max_versions: 2 });
        const second = await register(writer, { max_versions: 2 });
        // In the order the job takes them, the first held at its item.
        const held = await item(writer, first);
        const behind = await item(writer, second);
        await update(writer, held, 6);
        await update(writer, behind, 6);

        await server.setFault("hold:version-thinning:item");
        const run = runJob(server, "version-thinning", signal);
        await server.waitForHold("hold:version-thinning:item", signal);

        // The job has chosen to thin the first item to two and is holding.
        // Both types are replaced with room for more.
        for (const [type, max] of [
          [first, 5],
          [second, 3],
        ] as const) {
          const replaced = await writer.replaceType(type, {
            id: type,
            fields: { title: { type: "string" } },
            version_policy: { max_versions: max },
          });
          expect(replaced.status, JSON.stringify(replaced.error)).toBe(200);
        }
        // The witness: the job has removed nothing while it is held.
        expect(await history(writer, held)).toHaveLength(6);

        await server.clearFault();
        expect((await run).outcome).toBe("succeeded");

        expect(await history(writer, held)).toEqual([2, 3, 4, 5, 6]);
        expect(await history(writer, behind)).toEqual([4, 5, 6]);
      } finally {
        await server.stop();
      }
    },
    2 * FRESH_SERVER_TIMEOUT_MS,
  );
});
