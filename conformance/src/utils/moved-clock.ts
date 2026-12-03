import { expect } from "vitest";
import { MarfaClient } from "../client/api.js";
import type { HousekeepingJobRow, HousekeepingRun } from "../client/types.js";
import type { FreshServer } from "./fresh-server.js";
import { QUIET_TUNING, tuning } from "./tuning.js";

export const MINUTE_MS = 60 * 1000;
export const HOUR_MS = 60 * MINUTE_MS;
export const DAY_MS = 24 * HOUR_MS;

export const QUIET_SCHEDULE: Record<string, string> = tuning(...QUIET_TUNING);

export const operatorOf = (server: FreshServer): MarfaClient =>
  new MarfaClient({ baseUrl: server.apiUrl, apiKey: server.managementKey });

export const writerOf = (server: FreshServer): MarfaClient =>
  new MarfaClient({ baseUrl: server.apiUrl, apiKey: server.workingKey });

export async function runJob(
  server: FreshServer,
  name: string,
  budgetMs = 60_000,
): Promise<HousekeepingRun> {
  const deadline = Date.now() + budgetMs;
  for (;;) {
    const run = await operatorOf(server).runHousekeeping(name);
    if (run.status === 200) return run.data;
    expect(run.error?.error.code, `${name}: ${JSON.stringify(run.error)}`).toBe(
      "housekeeping_job_running",
    );
    if (Date.now() > deadline) {
      throw new Error(`${name} was still running ${String(budgetMs)}ms on`);
    }
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
}

const FIRST_RUN_REACH_MS = 90_000;

export async function quiet(
  server: FreshServer,
  names: readonly string[],
): Promise<void> {
  for (const name of names) {
    for (;;) {
      expect((await runJob(server, name)).outcome, name).toBe("succeeded");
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
): Promise<void> {
  const deadline = Date.now() + 60_000;
  for (;;) {
    const listed = await jobs(server);
    const due = names.filter(
      (name) =>
        Date.parse(listed[name]?.next_run_at ?? "") < Date.now() + DAY_MS,
    );
    if (due.length === 0) return;
    if (Date.now() > deadline) {
      throw new Error(
        `${due.join(", ")} still due within a day after a minute`,
      );
    }
    await new Promise((resolve) => setTimeout(resolve, 250));
  }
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
