import { expect } from "vitest";
import type { FreshServer } from "./fresh-server.js";
import { operatorOf } from "./moved-clock.js";

/**
 * The witness is an order the target records, never when this process sends or receives: a job that does not yield between its steps runs from the first hold to the second before `/health` can finish.
 * `/health` is asked once while the job is held too, so the write probe has committed before the job writes.
 */

async function health(server: FreshServer): Promise<void> {
  const answer = await fetch(`${server.apiUrl}/health`);
  await answer.arrayBuffer();
  expect(answer.status).toBe(200);
}

function nameOf(spec: string): string {
  const at = spec.indexOf("=");
  return at < 0 ? spec : spec.slice(0, at);
}

export async function heldWhenHealthAnswered(
  server: FreshServer,
  job: {
    start: string;
    later: string;
    begin: () => Promise<() => Promise<void>>;
  },
  signal: AbortSignal,
): Promise<string[]> {
  const release = `release:${nameOf(job.start).slice("hold:".length)}`;
  let finish: (() => Promise<void>) | undefined;
  let recorded: Awaited<ReturnType<FreshServer["faults"]>>[number] | undefined;
  let finished = false;
  try {
    await server.setFault(job.start);
    await server.setFault(job.later);
    finish = await job.begin();
    await server.waitForHold(nameOf(job.start), signal);
    await health(server);
    await server.setFault(release);
    await health(server);
    recorded = (await server.faults()).find((fault) => fault.name === release);
    expect(recorded?.fired, `${release} released the job`).toBe(1);
    expect(recorded?.held_when_answered, "/health answered").toBeDefined();
    await server.waitForHold(nameOf(job.later), signal);
    await server.clearFault();
    await finish();
    finished = true;
  } finally {
    await server.clearFault();
    if (!finished && finish !== undefined) await finish().catch(() => {});
  }
  return recorded?.held_when_answered ?? [];
}

export async function audited(
  server: FreshServer,
  action: string,
): Promise<number> {
  let count = 0;
  let cursor: string | undefined;
  do {
    const page = await operatorOf(server).listAudit({
      action,
      limit: 200,
      cursor,
    });
    expect(page.status).toBe(200);
    count += page.data.data.length;
    cursor = page.data.next_cursor ?? undefined;
  } while (cursor !== undefined);
  return count;
}
