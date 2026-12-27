import { expect } from "vitest";
import { MarfaClient } from "../client/api.js";
import type { HousekeepingJobRow, HousekeepingRun } from "../client/types.js";
import { controlRequest } from "./control-request.js";
import type { FreshServer } from "./fresh-server.js";
import { QUIET_TUNING, tuning } from "./tuning.js";
import { pollUntil } from "./wait.js";

export const MINUTE_MS = 60 * 1000;
export const HOUR_MS = 60 * MINUTE_MS;
export const DAY_MS = 24 * HOUR_MS;

export const QUIET_SCHEDULE: Record<string, string> = tuning(...QUIET_TUNING);

export const operatorOf = (server: FreshServer): MarfaClient =>
  new MarfaClient({ baseUrl: server.apiUrl, apiKey: server.managementKey });

export const writerOf = (server: FreshServer): MarfaClient =>
  new MarfaClient({ baseUrl: server.apiUrl, apiKey: server.workingKey });

/** Sets the server's wall clock by `ms`, as an owner or a host would, with no time passing. */
export async function jumpClock(
  server: FreshServer,
  ms: number,
): Promise<void> {
  const moved = await controlRequest(
    server.controlSocket,
    "/_control/test/clock",
    { method: "POST", body: { jump_ms: ms } },
  );
  expect(moved.status, JSON.stringify(moved.body)).toBe(200);
}

export async function runJob(
  server: FreshServer,
  name: string,
  signal: AbortSignal,
): Promise<HousekeepingRun> {
  return pollUntil(
    `housekeeping job ${name} to stop running`,
    async () => {
      const run = await operatorOf(server).runHousekeeping(name);
      if (run.status === 200) return run.data;
      // A loaded CI runner can also answer 503 `write_contention` while the job's own writes hold the database.
      expect(
        ["housekeeping_job_running", "write_contention"],
        `${name}: ${JSON.stringify(run.error)}`,
      ).toContain(run.error?.error.code);
      return undefined;
    },
    signal,
  );
}

const FIRST_RUN_REACH_MS = 90_000;

export async function quiet(
  server: FreshServer,
  names: readonly string[],
  signal: AbortSignal,
): Promise<void> {
  for (const name of names) {
    for (;;) {
      expect((await runJob(server, name, signal)).outcome, name).toBe(
        "succeeded",
      );
      const next = Date.parse((await jobs(server))[name]?.next_run_at ?? "");
      expect(Number.isNaN(next), `${name} has a next run`).toBe(false);
      const left = next - (Date.now() + server.clockOffsetMs);
      if (left > FIRST_RUN_REACH_MS) break;
      await new Promise((resolve) => setTimeout(resolve, left + 100));
    }
  }
}

/** A run asked for ahead of schedule leaves the schedule where it was, so the scheduler still makes its own first run; waiting for it stops that run landing between the fixture's setup and its own. */
export async function settle(
  server: FreshServer,
  names: readonly string[],
  signal: AbortSignal,
): Promise<void> {
  let due: string[] = [];
  await pollUntil(
    () => `no job to be due within a day (still due: ${due.join(", ")})`,
    async () => {
      const listed = await jobs(server);
      due = names.filter(
        (name) =>
          Date.parse(listed[name]?.next_run_at ?? "") < Date.now() + DAY_MS,
      );
      return due.length === 0 ? true : undefined;
    },
    signal,
    250,
  );
}

export async function jobs(
  server: FreshServer,
): Promise<Record<string, HousekeepingJobRow>> {
  const listed = await operatorOf(server).listHousekeeping();
  expect(listed.status).toBe(200);
  return Object.fromEntries(listed.data.data.map((row) => [row.name, row]));
}

export function movedClock(server: FreshServer): {
  advance(ms: number): Promise<void>;
  now(): number;
  pause(): Promise<void>;
  resume(): Promise<void>;
} {
  let pausedNow: number | undefined;
  return {
    async advance(ms) {
      await server.advanceClock(ms);
      if (pausedNow !== undefined) pausedNow += ms;
    },
    now: () => pausedNow ?? Date.now() + server.clockOffsetMs,
    async pause() {
      pausedNow = await server.pauseClock(true);
    },
    async resume() {
      await server.pauseClock(false);
      pausedNow = undefined;
    },
  };
}

export interface Moment {
  before: number;
  run(): Promise<void>;
}

export async function playOut(
  clock: ReturnType<typeof movedClock>,
  moments: readonly Moment[],
): Promise<void> {
  const ordered = [...moments].sort((a, b) => b.before - a.before);
  let at = ordered[0]?.before ?? 0;
  for (const moment of ordered) {
    if (at > moment.before) await clock.advance(at - moment.before);
    at = moment.before;
    await moment.run();
  }
  if (at > 0) await clock.advance(at);
}
