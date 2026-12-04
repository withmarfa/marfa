import { randomUUID } from "node:crypto";
import { dirname, join } from "node:path";
import { expect } from "vitest";
import { MarfaClient } from "../client/api.js";
import type { FreshServer } from "./fresh-server.js";
import { pollUntil } from "./wait.js";

export const DISK_ONLY: Record<string, string> = {
  MARFA_OBJECT_STORE_BUCKET: "",
};

export const PUBLIC_ONLY: Record<string, string> = {
  MARFA_ALLOW_PRIVATE_ADDRESSES: "false",
  MARFA_OBJECT_STORE_BUCKET: "",
  MARFA_OBJECT_STORE_ENDPOINT: "",
};

/** No lookup is sure to find the name, so a fixture scripts it. */
export function storeByName(endpoint: string): string {
  const named = new URL(endpoint);
  named.hostname = "s3.garage.localhost";
  return named.toString().replace(/\/$/, "");
}

/** A store's id is read from a marker under its prefix, so a server sharing the run's prefix would be the same store, and each would count the other's blobs as copies it holds. */
export function ownObjectStore(): Record<string, string> {
  for (const name of [
    "MARFA_OBJECT_STORE_BUCKET",
    "MARFA_OBJECT_STORE_ENDPOINT",
  ]) {
    if (!process.env[name]) {
      throw new Error(
        `${name} is required for the object-store fixtures: source the env file \`pnpm garage:up\` writes.`,
      );
    }
  }
  return { MARFA_OBJECT_STORE_PREFIX: `fixture-${randomUUID()}` };
}

export function clientsFor(server: FreshServer): {
  operator: MarfaClient;
  working: MarfaClient;
  local: MarfaClient;
} {
  return {
    local: new MarfaClient({
      baseUrl: server.apiUrl,
      controlSocket: server.controlSocket,
    }),
    operator: new MarfaClient({
      baseUrl: server.apiUrl,
      apiKey: server.managementKey,
    }),
    working: new MarfaClient({
      baseUrl: server.apiUrl,
      apiKey: server.workingKey,
    }),
  };
}

export async function everythingClient(
  server: FreshServer,
): Promise<MarfaClient> {
  const local = new MarfaClient({
    baseUrl: server.apiUrl,
    controlSocket: server.controlSocket,
  });
  const minted = await local.createKey({
    label: "reaches everything",
    source: `everything-${randomUUID()}`,
  });
  expect(minted.status, JSON.stringify(minted.error)).toBe(201);
  return new MarfaClient({ baseUrl: server.apiUrl, apiKey: minted.data.key });
}

export function blobFolder(server: FreshServer): string {
  return join(dirname(server.sqlitePath), "blobs");
}

export function diskPath(server: FreshServer, hash: string): string {
  const hex = hash.slice("sha256:".length);
  return join(blobFolder(server), hex.slice(0, 4), hex);
}

export async function runJob<T = Record<string, number>>(
  operator: MarfaClient,
  name: string,
  signal: AbortSignal,
  ending: "succeeded" | "failed" | "either" = "succeeded",
): Promise<{
  result: T;
  outcome: string;
  error: string | null;
  started_at: string;
  finished_at: string;
}> {
  return pollUntil(
    `housekeeping job ${name} to stop running`,
    async () => {
      const res = await operator.runHousekeeping(name);
      if (res.status === 409) return undefined;
      expect(res.status, `${name}: ${JSON.stringify(res.error)}`).toBe(200);
      if (ending !== "either") {
        expect(res.data.outcome, res.data.error ?? "").toBe(ending);
      }
      return {
        result: res.data.result as T,
        outcome: res.data.outcome,
        error: res.data.error ?? null,
        started_at: res.data.started_at,
        finished_at: res.data.finished_at,
      };
    },
    signal,
  );
}

export async function replicateUntilCaughtUp(
  operator: MarfaClient,
  what: string,
  signal: AbortSignal,
): Promise<void> {
  await pollUntil(
    what,
    async () => {
      const run = await runJob<{ remaining: number }>(
        operator,
        "blob-replicate",
        signal,
        "either",
      );
      if (run.result.remaining !== 0) return undefined;
      expect(run.outcome).toBe("succeeded");
      return true;
    },
    signal,
  );
}

export function bytesOf(words: string, size: number): Uint8Array {
  const text = `${words} ${randomUUID()} `;
  if (text.length > size) {
    throw new Error(`${String(size)} bytes cannot hold "${words}" and a uuid`);
  }
  return new TextEncoder().encode(text.padEnd(size, "."));
}

export async function pastInstant(iso: string): Promise<void> {
  while (new Date().toISOString() <= iso) {
    await new Promise((resolve) => setTimeout(resolve, 2));
  }
}

/** Resolves once the clock reads a millisecond other than this one's, so two items written one after the other carry different creation times. */
export async function nextMillisecond(): Promise<void> {
  const now = Date.now();
  while (Date.now() === now) {
    await new Promise((resolve) => setTimeout(resolve, 1));
  }
}

export async function replicationIdle(
  operator: MarfaClient,
  signal: AbortSignal,
): Promise<void> {
  await pollUntil(
    "replication to go idle",
    async () => {
      const jobs = (await operator.listHousekeeping()).data.data;
      const job = jobs.find((row) => row.name === "blob-replicate");
      return job !== undefined &&
        job.running_since === null &&
        Date.parse(job.next_run_at) > Date.now() + 60_000
        ? true
        : undefined;
    },
    signal,
  );
}

export async function leaveBacklog(
  operator: MarfaClient,
  working: MarfaClient,
  contents: readonly Uint8Array[],
  signal: AbortSignal,
): Promise<string[]> {
  const stores = (await operator.listBlobStores()).data.data;
  const s3 = stores.find((store) => store.kind === "s3")!;
  const hashes: string[] = [];
  for (const content of contents) {
    await nextMillisecond();
    const upload = await working.uploadBlob(content, "text/plain");
    expect(upload.status, JSON.stringify(upload.error)).toBe(201);
    hashes.push(upload.data.hash);
  }
  for (const hash of hashes) {
    await pollUntil(
      `the object store's copy of ${hash}`,
      async () =>
        (await operator.listBlobCopies(hash)).data.data.length === 2
          ? true
          : undefined,
      signal,
    );
  }
  await replicationIdle(operator, signal);
  for (const hash of hashes) {
    const dropped = await operator.deleteBlobCopy(hash, s3.id);
    expect(dropped.status, JSON.stringify(dropped.error)).toBe(200);
  }
  return hashes;
}

export async function whenCopied(
  operator: MarfaClient,
  hashes: readonly string[],
  signal: AbortSignal,
): Promise<void> {
  for (const hash of hashes) {
    await pollUntil(
      `the object store's copy of ${hash}`,
      async () =>
        (await operator.listBlobCopies(hash)).data.data.length === 2
          ? true
          : undefined,
      signal,
    );
  }
}
