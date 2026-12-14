import { randomUUID } from "node:crypto";
import { expect } from "vitest";
import { MarfaClient } from "../client/api.js";
import type { FreshServer } from "./fresh-server.js";
import { pollUntil } from "./wait.js";

/** Leaves exactly `count` unreferenced blobs on `server`, reported by a finished sweep. */
export async function seedOrphans(
  server: FreshServer,
  count: number,
  signal: AbortSignal,
): Promise<void> {
  const writer = new MarfaClient({
    baseUrl: server.apiUrl,
    apiKey: server.workingKey,
  });
  const operator = new MarfaClient({
    baseUrl: server.apiUrl,
    apiKey: server.managementKey,
  });
  // The first scheduled sweep runs thirty seconds after boot and would purge what a sweep before it reported; once it has run, the next is a day away.
  await pollUntil(
    "the orphan sweep's first scheduled run",
    async () => {
      const listing = await operator.listHousekeeping();
      expect(listing.status).toBe(200);
      const sweep = listing.data.data.find(
        (job) => job.name === "blob-orphans",
      );
      return sweep &&
        sweep.running_since === null &&
        Date.parse(sweep.next_run_at) > Date.now() + 3_600_000
        ? true
        : undefined;
    },
    signal,
    250,
  );
  const run = async (name: string) => {
    for (;;) {
      const ran = await operator.runHousekeeping(name);
      if (ran.status === 409) continue;
      expect(ran.status, JSON.stringify(ran.error)).toBe(200);
      expect(ran.data.outcome, ran.data.error ?? "").toBe("succeeded");
      return ran.data.result as { remaining?: number };
    }
  };
  const salt = randomUUID();
  for (let i = 0; i < count; i++) {
    const upload = await writer.uploadBlob(
      new TextEncoder().encode(`orphan ${salt} ${String(i)}`),
      "text/plain",
    );
    expect(upload.ok, JSON.stringify(upload.error)).toBe(true);
  }
  // A sweep leaves a blob that replication is still copying for a later run.
  while ((await run("blob-replicate")).remaining !== 0);
  await run("blob-orphans");
  const reported = await operator.listBlobOrphans({ limit: 1 });
  expect(reported.data.count).toBe(count);
}
