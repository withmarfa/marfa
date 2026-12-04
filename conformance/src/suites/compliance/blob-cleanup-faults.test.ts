import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import {
  bytesOf,
  clientsFor,
  ownObjectStore,
  replicationIdle,
  runJob,
} from "../../utils/own-blob-server.js";
import { diskHolds } from "../../utils/store-faults.js";
import { pollUntil } from "../../utils/wait.js";
import { faultFired } from "../../utils/armed-faults.js";

// Boots a server of its own: the shared server's scheduler runs these jobs on its own clock, and a run between two steps would do the retry the case watches for. Each boot waits for the first scheduled runs.
let server: FreshServer;
let operator: MarfaClient;
let working: MarfaClient;
let diskStoreId: string;

const JOBS = ["blob-integrity", "blob-replicate", "blob-orphans"];

async function jobsIdle(signal: AbortSignal): Promise<void> {
  await pollUntil(
    "the first scheduled run of each blob job",
    async () => {
      const jobs = (await operator.listHousekeeping()).data.data;
      return JOBS.every((name) => {
        const job = jobs.find((row) => row.name === name);
        return (
          job !== undefined &&
          job.running_since === null &&
          Date.parse(job.next_run_at) - Date.now() > job.interval_seconds * 500
        );
      })
        ? true
        : undefined;
    },
    signal,
  );
}

const BOOT_HOOK_MS = FRESH_SERVER_TIMEOUT_MS + 90_000;

beforeAll(async () => {
  const signal = AbortSignal.timeout(BOOT_HOOK_MS);
  server = await bootFreshServer("blob-cleanup-faults", {
    ...ownObjectStore(),
    MARFA_TEST_TUNING: "blob_integrity_batch=1",
  });
  ({ operator, working } = clientsFor(server));
  await jobsIdle(signal);
  const stores = (await operator.listBlobStores()).data.data;
  diskStoreId = stores.find((store) => store.kind === "disk")!.id;
}, BOOT_HOOK_MS);

afterEach(async () => {
  await server.clearFault();
});

afterAll(async () => {
  await server.stop();
}, FRESH_SERVER_TIMEOUT_MS);

async function replicated(words: string, signal: AbortSignal): Promise<string> {
  const data = bytesOf(words, 120);
  const upload = await working.uploadBlob(data, "text/plain");
  expect(upload.status, JSON.stringify(upload.error)).toBe(201);
  const hash = upload.data.hash;
  const note = await working.createItem({
    type: "core.note",
    properties: { body: `![bytes](${hash})` },
  });
  expect(note.status, JSON.stringify(note.error)).toBe(201);
  await pollUntil(
    `the object store's copy of ${hash}`,
    async () =>
      (await operator.listBlobCopies(hash)).data.data.length === 2
        ? true
        : undefined,
    signal,
  );
  await replicationIdle(operator, signal);
  expect(await diskHolds(server.controlSocket, hash)).toBe(true);
  return hash;
}

async function dropWithTheStoreFailing(hash: string): Promise<void> {
  await server.setFault("fail:blob-delete");
  const dropped = await operator.deleteBlobCopy(hash, diskStoreId);
  expect(dropped.status, JSON.stringify(dropped.error)).toBe(200);
  expect(await faultFired(server, "fail:blob-delete")).toBe(1);
  const copies = (await operator.listBlobCopies(hash)).data.data;
  expect(copies.map((copy) => copy.kind)).toEqual(["s3"]);
  expect(await diskHolds(server.controlSocket, hash)).toBe(true);
}

describe("the bytes of a copy that was dropped", () => {
  it("are deleted when nothing stops the drop, which is the witness for the cases below", async ({
    signal,
  }) => {
    const hash = await replicated("dropped without a fault", signal);
    const dropped = await operator.deleteBlobCopy(hash, diskStoreId);
    expect(dropped.status).toBe(200);
    expect(await diskHolds(server.controlSocket, hash)).toBe(false);
  });

  it("are deleted on a later run once the store can, when it could not delete them at the drop", async ({
    signal,
  }) => {
    const hash = await replicated("dropped while the store failed", signal);
    await dropWithTheStoreFailing(hash);

    await runJob(operator, "blob-integrity", signal);
    expect(await diskHolds(server.controlSocket, hash)).toBe(false);
    expect(await faultFired(server, "fail:blob-delete")).toBe(1);
  });
});

describe("the bytes of other copies, while a store keeps failing to delete one", () => {
  it("are deleted by the runs that follow, each run taking one copy, including after a restart", async ({
    signal,
  }) => {
    const stuck = await replicated("a copy whose delete fails", signal);
    const other = await replicated("a copy queued behind it", signal);
    await dropWithTheStoreFailing(stuck);
    await dropWithTheStoreFailing(other);

    await server.setFault("fail:blob-delete");
    await runJob(operator, "blob-integrity", signal);
    expect(await faultFired(server, "fail:blob-delete")).toBe(1);
    expect(await diskHolds(server.controlSocket, stuck)).toBe(true);
    expect(await diskHolds(server.controlSocket, other)).toBe(true);

    await server.restart();
    ({ operator, working } = clientsFor(server));
    await jobsIdle(signal);
    await runJob(operator, "blob-integrity", signal);
    expect(await diskHolds(server.controlSocket, other)).toBe(false);
    expect(await diskHolds(server.controlSocket, stuck)).toBe(true);

    await runJob(operator, "blob-integrity", signal);
    expect(await diskHolds(server.controlSocket, stuck)).toBe(false);
  });
});
