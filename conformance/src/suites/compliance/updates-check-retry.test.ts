import { afterAll, beforeAll, expect, it } from "vitest";
import type { MarfaClient } from "../../client/api.js";
import type { HousekeepingRun, UpdateStatus } from "../../client/types.js";
import { controlRequest } from "../../utils/control-request.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
  stopFreshServers,
} from "../../utils/fresh-server.js";
import {
  DAY_MS,
  HOUR_MS,
  jobs,
  MINUTE_MS,
  movedClock,
  operatorOf,
  QUIET_SCHEDULE,
} from "../../utils/moved-clock.js";
import {
  rateLimited,
  type ReleaseAnswer,
  releaseAfter,
  ReleaseFeed,
} from "../../utils/release-feed.js";
import { pollUntil } from "../../utils/wait.js";

const INTERVAL_MS = 6 * HOUR_MS;

let feed: ReleaseFeed;
// A server of its own, since the stored check and its schedule are the instance's.
let server: FreshServer;

beforeAll(async () => {
  feed = await ReleaseFeed.start();
  server = await bootFreshServer("updates-check-retry", QUIET_SCHEDULE);
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await stopFreshServers();
  await feed.stop();
}, FRESH_SERVER_TIMEOUT_MS);

interface Checked {
  run: HousekeepingRun;
  read: UpdateStatus;
}

async function check(operator: MarfaClient): Promise<Checked> {
  const run = await operator.runHousekeeping("release-check");
  expect(run.status, JSON.stringify(run.error)).toBe(200);
  expect(run.data.outcome, JSON.stringify(run.data)).toBe("succeeded");
  const read = await operator.getUpdate();
  expect(read.status, JSON.stringify(read.error)).toBe(200);
  return { run: run.data, read: read.data };
}

/** Expects the next check between `least` and `most` after the run's answer, which came between its start and its finish. */
function expectNext(
  { run, read }: Checked,
  least: number,
  most: number,
  why: string,
): void {
  const next = Date.parse(read.next_check_at ?? "");
  expect(next, why).toBeGreaterThanOrEqual(Date.parse(run.started_at) + least);
  expect(next, why).toBeLessThanOrEqual(Date.parse(run.finished_at) + most);
}

it("says that GitHub's rate limit refused the check and when it checks again, once the limit ends and no later than one interval", async () => {
  const operator = operatorOf(server);
  await server.setFault(feed.fault);
  const limit = (
    resetsIn: number,
    headers: Record<string, string> = {},
    githubsClock = 0,
  ): ReleaseAnswer => {
    const now = Date.now() + githubsClock;
    return rateLimited(now, now + resetsIn, headers);
  };
  const without = (
    answer: ReleaseAnswer,
    ...names: string[]
  ): ReleaseAnswer => ({
    ...answer,
    headers: Object.fromEntries(
      Object.entries(answer.headers ?? {}).filter(
        ([name]) => !names.includes(name),
      ),
    ),
  });
  const after = (wait: number): [number, number] => [wait, wait + MINUTE_MS];
  const FORTY = 40 * MINUTE_MS;
  const cases: [string, () => ReleaseAnswer, [number, number]][] = [
    ["a reset in 40 minutes", () => limit(FORTY), after(FORTY)],
    [
      "a 429 with a reset",
      () => ({ ...limit(FORTY), status: 429 }),
      after(FORTY),
    ],
    [
      "a reset, by a clock 5 hours ahead of the server's",
      () => limit(FORTY, {}, 5 * HOUR_MS),
      after(FORTY),
    ],
    [
      "a reset, by a clock 5 hours behind the server's",
      () => limit(FORTY, {}, -5 * HOUR_MS),
      after(FORTY),
    ],
    [
      "a reset and no date",
      () => without(limit(FORTY), "date"),
      after(FORTY - 1_000),
    ],
    [
      "retry-after alone",
      () => without(limit(0, { "retry-after": "1800" }), "x-ratelimit-reset"),
      after(30 * MINUTE_MS),
    ],
    [
      "retry-after while requests remain",
      () =>
        limit(20 * MINUTE_MS, {
          "retry-after": "1800",
          "x-ratelimit-remaining": "12",
        }),
      after(30 * MINUTE_MS),
    ],
    [
      "a reset later than retry-after",
      () => limit(FORTY, { "retry-after": "60" }),
      after(FORTY),
    ],
    [
      "retry-after later than a reset",
      () => limit(FORTY, { "retry-after": "3000" }),
      after(50 * MINUTE_MS),
    ],
    ["a reset that is past", () => limit(-HOUR_MS), after(MINUTE_MS)],
    [
      "retry-after of 0",
      () => limit(-HOUR_MS, { "retry-after": "0" }),
      after(MINUTE_MS),
    ],
    [
      "a 403 that only its message calls a rate limit, whatever reset it gives",
      () => limit(FORTY, { "x-ratelimit-remaining": "12" }),
      [MINUTE_MS, 15 * MINUTE_MS],
    ],
    [
      "a reset that does not read",
      () => limit(0, { "x-ratelimit-reset": "soon" }),
      [MINUTE_MS, 15 * MINUTE_MS],
    ],
    [
      "a 429 that names no time",
      () => ({ status: 429 }),
      [MINUTE_MS, 15 * MINUTE_MS],
    ],
    [
      "a reset in 30 days",
      () => limit(30 * 24 * HOUR_MS),
      [INTERVAL_MS, INTERVAL_MS],
    ],
    [
      "a retry-after no clock reaches",
      () => limit(0, { "retry-after": "9223372036854775807" }),
      [INTERVAL_MS, INTERVAL_MS],
    ],
  ];
  for (const [what, answer, [least, most]] of cases) {
    const before = feed.asked;
    feed.answer = answer();
    const checked = await check(operator);
    expect(feed.asked, `${what}: asked inside the limit`).toBe(before + 1);
    expectNext(checked, least, most, what);
    const { check_error: failed, next_check_at: next } = checked.read;
    expect(failed?.message, what).toMatch(/GitHub's limit on requests/);
    expect(failed?.message, what).toContain(next);
    // Without the time, whose digits can spell a status.
    expect(failed?.message.replace(next ?? "", ""), what).not.toMatch(
      /ratelimit|retry-after|403|429/,
    );
    expect((await jobs(server))["release-check"]?.next_run_at, what).toBe(next);
  }

  // The witness: a 403 that is not for the limit is worded as the status it is.
  feed.answer = {
    ...limit(FORTY, { "x-ratelimit-remaining": "12" }),
    body: JSON.stringify({ message: "Resource not accessible by integration" }),
  };
  const refused = await check(operator);
  expect(refused.read.check_error?.message).toBe("the host answered 403");
  expectNext(refused, INTERVAL_MS, INTERVAL_MS, "a plain 403");
}, 60_000);

it("checks again within 15 minutes of a check that could not reach GitHub, and one interval after any other", async () => {
  const operator = operatorOf(server);
  const githubs = `http://api.github.com:${String(feed.port)}/latest`;
  const running = (await operator.getUpdate()).data.release;
  const newest = feed.release(releaseAfter(running));

  const soon = async (what: string) => {
    const checked = await check(operator);
    expect(checked.read.check_error?.message, what).toEqual(expect.any(String));
    expectNext(checked, MINUTE_MS, 15 * MINUTE_MS, what);
  };
  const interval = async (what: string) => {
    const checked = await check(operator);
    expectNext(checked, INTERVAL_MS, INTERVAL_MS, what);
    return checked.read;
  };

  await server.setFault(feed.fault);
  for (const status of [500, 502, 503]) {
    feed.answer = { status };
    await soon(String(status));
  }
  // Each goes back to the interval, though the check before it left a sooner time.
  for (const [what, answer] of [
    ["a 403", { status: 403 }],
    ["a 404", { status: 404 }],
    ["no release", { status: 200, body: "<html>sign in</html>" }],
    ["elsewhere", { status: 302, headers: { location: "http://localhost/" } }],
  ] as [string, ReleaseAnswer][]) {
    feed.answer = { status: 500 };
    await soon("a 500");
    feed.answer = answer;
    expect((await interval(what)).check_error, what).not.toBeNull();
  }

  feed.answer = "silence";
  await soon("no answer");

  await server.setFault("release-feed=http://127.0.0.1:9/latest");
  await soon("no connection");

  // A network that sends every name to its own sign-in page answers with a private address.
  await server.setFault("resolve:api.github.com=127.0.0.1");
  await server.setFault(`release-feed=${githubs}`);
  await soon("an address that is not public");
  await server.setFault("resolve:api.github.com=stall:6000");
  await soon("a name that does not resolve");

  await server.setFault(feed.fault);
  feed.answer = newest;
  const found = await interval("a release");
  expect(found.check_error).toBeNull();
  expect(found.latest?.release).toBe(releaseAfter(running));
}, 90_000);

it(
  "answers next_check_at as the time the release-check job is next due, after a restart too, and as null while the check is off",
  async ({ signal }) => {
    const operator = operatorOf(server);
    await server.setFault(feed.fault);
    const now = Date.now();
    feed.answer = rateLimited(now, now + 40 * MINUTE_MS);
    const { read } = await check(operator);
    expect(read.next_check_at).toEqual(expect.any(String));

    await server.restart();
    const back = operatorOf(server);
    const restarted = (await back.getUpdate()).data;
    expect(restarted.next_check_at).toBe(read.next_check_at);
    expect(restarted.check_error).toEqual(read.check_error);
    expect((await jobs(server))["release-check"]?.next_run_at).toBe(
      read.next_check_at,
    );

    const off = await back.patchConfig({ update_check_enabled: false });
    expect(off.status, JSON.stringify(off.error)).toBe(200);
    const silent = await back.getUpdate();
    expect(silent.data).toMatchObject({
      check_enabled: false,
      next_check_at: null,
      check_error: null,
    });
    const on = await back.patchConfig({ update_check_enabled: null });
    expect(on.status, JSON.stringify(on.error)).toBe(200);
    expect((await back.getUpdate()).data.next_check_at).toBe(
      read.next_check_at,
    );

    // Set back a day, the clock leaves the check more than an interval ahead, so the scheduler brings it nearer.
    const jump = async (ms: number): Promise<void> => {
      const moved = await controlRequest(
        server.controlSocket,
        "/_control/test/clock",
        { method: "POST", body: { jump_ms: ms } },
      );
      expect(moved.status, JSON.stringify(moved.body)).toBe(200);
    };
    await jump(-DAY_MS);
    try {
      const nearer = await pollUntil(
        "the scheduler to bring the check nearer",
        async () => {
          const { data } = await back.getUpdate();
          return data.next_check_at === read.next_check_at ? undefined : data;
        },
        signal,
      );
      expect(nearer.check_error?.message).toContain(nearer.next_check_at);
      expect(nearer.check_error?.message).not.toContain(read.next_check_at);
    } finally {
      await jump(DAY_MS);
    }
  },
  FRESH_SERVER_TIMEOUT_MS,
);

it(
  "leaves the schedule as it was where the server is stopped in a check, so that a due one is made at the next start",
  async ({ signal }) => {
    // A server of its own, which the fixture stops and whose clock it moves.
    const fresh = await bootFreshServer(
      "updates-check-stopped",
      QUIET_SCHEDULE,
    );
    try {
      let operator = operatorOf(fresh);
      const clock = movedClock(fresh);
      const running = (await operator.getUpdate()).data.release;
      const newest = feed.release(releaseAfter(running));
      const row = async () => (await jobs(fresh))["release-check"]!;
      const askedSince = (before: number) =>
        pollUntil(
          "the check to reach the feed",
          () => Promise.resolve(feed.asked > before ? true : undefined),
          signal,
        );

      await fresh.setFault(feed.fault);
      feed.answer = newest;
      await check(operator);
      const scheduled = await row();

      // Asked for by hand, ahead of schedule.
      feed.answer = "silence";
      let before = feed.asked;
      const asking = operator.runHousekeeping("release-check");
      await askedSince(before);
      await fresh.restart();
      await asking;
      operator = operatorOf(fresh);
      const kept = await row();
      expect(kept.next_run_at).toBe(scheduled.next_run_at);
      expect(kept.last_finished_at).toBe(scheduled.last_finished_at);
      expect(kept.running_since).toBeNull();

      // Made by the scheduler, once due.
      await fresh.setFault(feed.fault);
      before = feed.asked;
      await clock.advance(Date.parse(kept.next_run_at!) - clock.now());
      await askedSince(before);
      // Off through the restart, since the fault that names the feed is gone at a start and can only be set once the server is up.
      const off = await operator.patchConfig({ update_check_enabled: false });
      expect(off.status, JSON.stringify(off.error)).toBe(200);
      await fresh.restart();
      operator = operatorOf(fresh);
      await fresh.setFault(feed.fault);
      feed.answer = newest;
      before = feed.asked;
      const on = await operator.patchConfig({ update_check_enabled: null });
      expect(on.status, JSON.stringify(on.error)).toBe(200);
      await askedSince(before);
    } finally {
      await fresh.stop();
    }
  },
  FRESH_SERVER_TIMEOUT_MS,
);

it(
  "makes no scheduled check inside GitHub's rate limit, though one was due sooner, and makes one once the limit ends",
  async ({ signal }) => {
    // A server of its own, whose clock the fixture stops and moves.
    const fresh = await bootFreshServer("updates-check-limit", QUIET_SCHEDULE);
    try {
      const operator = operatorOf(fresh);
      const clock = movedClock(fresh);
      const running = (await operator.getUpdate()).data.release;
      await fresh.setFault(feed.fault);
      await clock.pause();
      const next = async () =>
        Date.parse((await operator.getUpdate()).data.next_check_at ?? "");

      feed.answer = { status: 500 };
      await check(operator);
      const ends = clock.now() + 40 * MINUTE_MS;
      expect(await next(), "the witness: one is due sooner").toBeLessThan(ends);

      feed.answer = rateLimited(clock.now(), ends);
      await check(operator);
      const due = await next();
      expect(due).toBeGreaterThanOrEqual(ends);

      const before = feed.asked;
      feed.answer = feed.release(releaseAfter(running));
      await clock.advance(due - 1 - clock.now());
      // One pass starts every job that is due, so the attention check it starts here shows that it left the release check.
      await pollUntil(
        "the scheduler to look one millisecond before the check is due",
        async () => {
          const { last_finished_at: finished, last_started_at: started } = (
            await jobs(fresh)
          )["attention-check"]!;
          return Date.parse(started ?? "") === clock.now() && finished !== null
            ? true
            : undefined;
        },
        signal,
      );
      expect(feed.asked).toBe(before);
      expect((await operator.getUpdate()).data.check_error).not.toBeNull();

      await clock.advance(1);
      const read = await pollUntil(
        "the scheduled check to find the release",
        async () => {
          const { data } = await operator.getUpdate();
          return data.check_error === null ? data : undefined;
        },
        signal,
      );
      expect(feed.asked).toBe(before + 1);
      expect(read.latest?.release).toBe(releaseAfter(running));
      expect(Date.parse(read.next_check_at ?? "")).toBe(
        clock.now() + INTERVAL_MS,
      );
    } finally {
      await fresh.stop();
    }
  },
  FRESH_SERVER_TIMEOUT_MS,
);
