import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import {
  attentionOf,
  backupConcerns,
  healthDetail,
} from "../../utils/backups.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import {
  bytesOf,
  clientsFor,
  leaveBacklog,
  ownObjectStore,
  replicateUntilCaughtUp,
  replicationIdle,
  runJob,
} from "../../utils/own-blob-server.js";
import { loseBlobs } from "../../utils/store-faults.js";
import { pollUntil } from "../../utils/wait.js";
import { faultWaiting } from "../../utils/armed-faults.js";

// Boots a server of its own: a hold acts on every store of its server, and each boot waits for the first scheduled runs so that no run between two steps is one the case did not ask for.
let server: FreshServer;
let operator: MarfaClient;
let working: MarfaClient;

const JOBS = ["blob-integrity", "blob-replicate", "blob-orphans"];
const HOLDS = ["hold:blob-has", "hold:blob-read"];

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

async function storesHang(): Promise<void> {
  await server.setFault("store-check-deadline=200");
  for (const hold of HOLDS) await server.setFault(hold);
}

async function waiting(): Promise<number> {
  return (await server.faults())
    .filter((fault) => HOLDS.includes(fault.name))
    .reduce((sum, fault) => sum + fault.waiting, 0);
}

async function objectStore(): Promise<string> {
  const stores = (await operator.listBlobStores()).data.data;
  return stores.find((store) => store.kind === "s3")!.id;
}

async function replicated(
  words: string,
  signal: AbortSignal,
  content = bytesOf(words, 120),
): Promise<string> {
  const upload = await working.uploadBlob(content, "text/plain");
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
  return hash;
}

function owner(): MarfaClient {
  return new MarfaClient({
    baseUrl: server.apiUrl,
    apiKey: "",
    controlSocket: server.controlSocket,
  });
}

const BOOT_HOOK_MS = FRESH_SERVER_TIMEOUT_MS + 90_000;

beforeAll(async () => {
  const signal = AbortSignal.timeout(BOOT_HOOK_MS);
  server = await bootFreshServer("blob-store-silent", ownObjectStore());
  ({ operator, working } = clientsFor(server));
  await jobsIdle(signal);
}, BOOT_HOOK_MS);

afterEach(async () => {
  await server.clearFault();
});

afterAll(async () => {
  await server.stop();
}, FRESH_SERVER_TIMEOUT_MS);

describe("an integrity check while no store answers", () => {
  it("finishes, counts each silent store as unreachable, strikes nothing, and checks the copies once the stores answer", async ({
    signal,
  }) => {
    // A store is left out of a run after three files in a row that do not read.
    const hash = await replicated("checked while the stores hang", signal);
    await replicated("a second file of the stores that hang", signal);
    await replicated("a third file of the stores that hang", signal);
    // The witness: with the stores answering, every copy is checked.
    expect(
      (await runJob(operator, "blob-integrity", signal)).result,
    ).toMatchObject({
      verified: 6,
      struck: 0,
      unreachable: 0,
    });

    await storesHang();
    const run = await runJob(operator, "blob-integrity", signal);
    expect(run.result).toEqual({
      verified: 0,
      struck: 0,
      bytes: 0,
      unreadable: 6,
      unreachable: 2,
    });
    expect(await waiting()).toBe(0);
    expect(
      (await operator.listBlobCopies(hash)).data.data.map((copy) => copy.kind),
    ).toEqual(expect.arrayContaining(["disk", "s3"]));
    const struck = await operator.listAudit({
      action: "blob.copy_struck",
      resource_id: hash,
    });
    expect(struck.data.data).toEqual([]);

    await server.clearFault();
    expect(
      (await runJob(operator, "blob-integrity", signal)).result,
    ).toMatchObject({
      verified: 6,
      struck: 0,
      unreachable: 0,
    });
    expect((await operator.listBlobCopies(hash)).data.data).toHaveLength(2);
  });
});

describe("a replication run while no store answers", () => {
  it("finishes, copies nothing, counts the copy in remaining, and makes it once the stores answer", async ({
    signal,
  }) => {
    const [hash] = await leaveBacklog(
      operator,
      working,
      [bytesOf("copied while the stores hang", 120)],
      signal,
    );

    await storesHang();
    const run = await runJob(operator, "blob-replicate", signal, "failed");
    expect(run.result).toMatchObject({ copied: 0, remaining: 1 });
    expect(await waiting()).toBe(0);
    expect(
      (await operator.listBlobCopies(hash!)).data.data.map((copy) => copy.kind),
    ).toEqual(["disk"]);

    await server.clearFault();
    expect(
      (await runJob(operator, "blob-replicate", signal)).result,
    ).toMatchObject({
      copied: 1,
      remaining: 0,
    });
    expect((await operator.listBlobCopies(hash!)).data.data).toHaveLength(2);
  });
});

describe("health and attention while the object store does not answer", () => {
  it(
    "answers health within its deadline, names the store and the files that wait, and clears once the store answers and replication has caught up",
    // The claim is a latency bound: a pass on the second try would pass a slow answer.
    { retry: 0 },
    async ({ signal }) => {
      const [hash] = await leaveBacklog(
        operator,
        working,
        [bytesOf("waiting while the store hangs", 120)],
        signal,
      );
      const quiet = await healthDetail(server);
      expect(quiet.backups).toMatchObject({ status: "ok", store_error: null });

      await storesHang();
      await runJob(operator, "blob-replicate", signal, "failed");
      const before = Date.now();
      const detail = await healthDetail(server);
      expect(Date.now() - before).toBeLessThan(2500);
      expect(detail.status).toBe("degraded");
      expect(detail.backups).toMatchObject({
        status: "failing",
        copies_waiting: 1,
      });
      expect(typeof detail.backups.store_error).toBe("string");
      const told = await backupConcerns(server);
      expect(told.map((concern) => concern.reference)).toEqual(["store"]);
      expect(told[0]!.title).toBe(
        "Files are waiting for their copy in the object store",
      );
      expect(told[0]!.description).toContain(
        "1 file waits for its second copy",
      );
      expect(
        (await attentionOf(server)).some((concern) => concern.kind === "job"),
      ).toBe(false);

      await server.clearFault();
      await replicateUntilCaughtUp(
        operator,
        "the object store's copy once it answers",
        signal,
      );
      await runJob(operator, "blob-replicate", signal);
      expect((await operator.listBlobCopies(hash!)).data.data).toHaveLength(2);
      const healed = await healthDetail(server);
      expect(healed.backups).toMatchObject({
        status: "ok",
        store_error: null,
        copies_waiting: 0,
      });
      expect(await backupConcerns(server)).toEqual([]);
    },
  );

  it("tells one file the object store refused as files waiting for their copy, not as a store that is gone", async ({
    signal,
  }) => {
    const [hash] = await leaveBacklog(
      operator,
      working,
      [bytesOf("refused by the object store", 120)],
      signal,
    );
    await server.setFault("fail:blob-write=1");
    const run = await runJob<{
      copied: number;
      remaining: number;
      refused: Record<string, string>;
    }>(operator, "blob-replicate", signal, "failed");
    expect(run.result).toMatchObject({ copied: 0, remaining: 1 });
    const bucket = (await operator.listBlobStores()).data.data.find(
      (store) => store.kind === "s3",
    )!;
    expect(run.result.refused).toEqual({
      [bucket.id]: expect.stringContaining("did not take a copy"),
    });
    const told = await backupConcerns(server);
    expect(told.map((concern) => concern.reference)).toEqual(["store"]);
    expect(told[0]!.title).toBe(
      "Files are waiting for their copy in the object store",
    );
    expect(told[0]!.description).toContain("1 file waits for its second copy");
    expect(told[0]!.title).not.toContain("not taking copies");

    // The witness: the object store takes the file once the refusal ends.
    await server.clearFault();
    await replicateUntilCaughtUp(operator, "the refused file's copy", signal);
    expect((await operator.listBlobCopies(hash!)).data.data).toHaveLength(2);
    expect(await backupConcerns(server)).toEqual([]);
  });
});

describe("a store's delete that does not answer", () => {
  it("leaves the deletion queued, skips the blob in later runs without waiting, refuses an upload and a restore of its bytes, and keeps the copy made once the delete ends", async ({
    signal,
  }) => {
    const content = bytesOf("deleted while the store hangs", 120);
    const hash = await replicated(
      "deleted while the store hangs",
      signal,
      content,
    );
    const s3 = await objectStore();
    const exported = await working.exportArchive();
    expect(exported.status, JSON.stringify(exported.error)).toBe(200);
    const archive = exported.data;
    await server.setFault("fail:blob-delete=1");
    const dropped = await operator.deleteBlobCopy(hash, s3);
    expect(dropped.status, JSON.stringify(dropped.error)).toBe(200);
    await server.clearFault();

    await server.setFault("store-check-deadline=200");
    await server.setFault("hold:blob-delete");
    const checked = await runJob(operator, "blob-integrity", signal);
    expect(checked.result).toMatchObject({ struck: 0, unreachable: 1 });
    expect(await faultWaiting(server, "hold:blob-delete")).toBe(1);

    const copied = await runJob(operator, "blob-replicate", signal, "failed");
    expect(copied.result).toMatchObject({ copied: 0, remaining: 1 });
    expect(await faultWaiting(server, "hold:blob-delete")).toBe(1);
    expect(
      (await operator.listBlobCopies(hash)).data.data.map((copy) => copy.kind),
    ).toEqual(["disk"]);

    const refused = await working.uploadBlob(content, "text/plain");
    expect(refused.status).toBe(503);
    expect(refused.error?.error.code).toBe("blob_store_unavailable");
    const restoreRefused = await owner().restoreArchive(archive);
    expect(restoreRefused.status).toBe(503);
    expect(restoreRefused.error?.error.code).toBe("blob_store_unavailable");

    await server.clearFault();
    await replicateUntilCaughtUp(
      operator,
      "the object store's copy made again",
      signal,
    );
    expect((await operator.listBlobCopies(hash)).data.data).toHaveLength(2);
    expect(
      (await runJob(operator, "blob-integrity", signal)).result,
    ).toMatchObject({
      struck: 0,
      unreachable: 0,
    });
    expect((await operator.listBlobCopies(hash)).data.data).toHaveLength(2);
    const again = await working.uploadBlob(content, "text/plain");
    expect(again.status, JSON.stringify(again.error)).toBe(201);
    // The witness: the same archive restores once the store has answered.
    const restored = await owner().restoreArchive(archive);
    expect(restored.status, JSON.stringify(restored.error)).toBe(200);
  });
});

describe("a strike whose delete does not answer", () => {
  it("counts the store as unreachable, asks it nothing more in the run, and keeps the copy struck", async ({
    signal,
  }) => {
    const hashes = [
      await replicated("struck while the disk's delete hangs, first", signal),
      await replicated("struck while the disk's delete hangs, second", signal),
    ];
    await loseBlobs(server, hashes);

    await server.setFault("store-check-deadline=200");
    await server.setFault("hold:blob-delete");
    const run = await runJob(operator, "blob-integrity", signal);
    expect(run.result).toMatchObject({ struck: 1, unreachable: 1 });
    expect(await faultWaiting(server, "hold:blob-delete")).toBe(1);
    const kinds = async (hash: string) =>
      (await operator.listBlobCopies(hash)).data.data
        .map((copy) => copy.kind)
        .sort();
    const left = await Promise.all(hashes.map(kinds));
    expect(left).toEqual(expect.arrayContaining([["s3"], ["disk", "s3"]]));

    // The witness: once the disk answers, the next run strikes the other.
    await server.clearFault("hold:blob-delete");
    await server.clearFault("store-check-deadline");
    const next = await runJob(operator, "blob-integrity", signal);
    expect(next.result).toMatchObject({ struck: 1, unreachable: 0 });
    await replicateUntilCaughtUp(
      operator,
      "the disk's copies made again",
      signal,
    );
    for (const hash of hashes)
      expect(await kinds(hash)).toEqual(["disk", "s3"]);
  });
});

describe("an upload while the disk does not finish a queued deletion of its bytes", () => {
  it("answers 503 blob_store_unavailable, and stores the bytes once the disk answers", async ({
    signal,
  }) => {
    const content = bytesOf("uploaded while the disk's deletion hangs", 120);
    const hash = await replicated(
      "uploaded while the disk's deletion hangs",
      signal,
      content,
    );
    const disk = (await operator.listBlobStores()).data.data.find(
      (store) => store.kind === "disk",
    )!.id;
    await server.setFault("fail:blob-delete=1");
    const dropped = await operator.deleteBlobCopy(hash, disk);
    expect(dropped.status, JSON.stringify(dropped.error)).toBe(200);
    await server.clearFault();

    await server.setFault("store-check-deadline=200");
    await server.setFault("hold:blob-delete");
    await runJob(operator, "blob-integrity", signal);
    const refused = await working.uploadBlob(content, "text/plain");
    expect(refused.status).toBe(503);
    expect(refused.error?.error.code).toBe("blob_store_unavailable");
    expect(await faultWaiting(server, "hold:blob-delete")).toBe(1);

    await server.clearFault();
    await pollUntil(
      "the upload stored once the disk answers",
      async () => {
        const stored = await working.uploadBlob(content, "text/plain");
        return stored.status === 201 ? true : undefined;
      },
      signal,
    );
    await replicateUntilCaughtUp(
      operator,
      "the copies of the uploaded blob",
      signal,
    );
    expect(
      (await operator.listBlobCopies(hash)).data.data
        .map((copy) => copy.kind)
        .sort(),
    ).toEqual(["disk", "s3"]);
  });
});

describe("a store's write that does not answer", () => {
  it("finishes the run, counts the copy in remaining, skips the blob in later runs without waiting, and refuses an upload of its bytes", async ({
    signal,
  }) => {
    const content = bytesOf("written while the store hangs", 120);
    const [hash] = await leaveBacklog(operator, working, [content], signal);

    await server.setFault("store-check-deadline=200");
    await server.setFault("hold:blob-write");
    const run = await runJob(operator, "blob-replicate", signal, "failed");
    expect(run.result).toMatchObject({ copied: 0, remaining: 1 });
    expect(await faultWaiting(server, "hold:blob-write")).toBe(1);

    const later = await runJob(operator, "blob-replicate", signal, "failed");
    expect(later.result).toMatchObject({ copied: 0, remaining: 1 });
    expect(await faultWaiting(server, "hold:blob-write")).toBe(1);
    expect(
      (await operator.listBlobCopies(hash!)).data.data.map((copy) => copy.kind),
    ).toEqual(["disk"]);

    const refused = await working.uploadBlob(content, "text/plain");
    expect(refused.status).toBe(503);
    expect(refused.error?.error.code).toBe("blob_store_unavailable");

    await server.clearFault();
    await replicateUntilCaughtUp(operator, "the object store's copy", signal);
    expect((await operator.listBlobCopies(hash!)).data.data).toHaveLength(2);
  });
});

describe("a drop while a store does not finish a write of the blob's bytes", () => {
  it("answers 503 blob_store_unavailable at once, keeps the copy, and drops it once the store answers", async ({
    signal,
  }) => {
    const content = bytesOf("dropped while the store's write hangs", 120);
    const [hash] = await leaveBacklog(operator, working, [content], signal);
    const disk = (await operator.listBlobStores()).data.data.find(
      (store) => store.kind === "disk",
    )!.id;

    await server.setFault("store-check-deadline=200");
    await server.setFault("hold:blob-write");
    const run = await runJob(operator, "blob-replicate", signal, "failed");
    expect(run.result).toMatchObject({ copied: 0, remaining: 1 });
    expect(await faultWaiting(server, "hold:blob-write")).toBe(1);

    const refused = await operator.deleteBlobCopy(hash!, disk);
    expect(refused.status).toBe(503);
    expect(refused.error?.error.code).toBe("blob_store_unavailable");
    expect(await faultWaiting(server, "hold:blob-write")).toBe(1);
    expect(
      (await operator.listBlobCopies(hash!)).data.data.map((copy) => copy.kind),
    ).toEqual(["disk"]);

    // The witness: once the store answers and the copy is made, the same
    // drop goes through.
    await server.clearFault();
    await replicateUntilCaughtUp(operator, "the object store's copy", signal);
    const dropped = await operator.deleteBlobCopy(hash!, disk);
    expect(dropped.status, JSON.stringify(dropped.error)).toBe(200);
    expect(
      (await operator.listBlobCopies(hash!)).data.data.map((copy) => copy.kind),
    ).toEqual(["s3"]);
  });
});

describe("a read of a blob's bytes while a store does not open them", () => {
  it("answers 503 blob_store_unavailable when no store opens the bytes, and serves them from a store that does", async ({
    signal,
  }) => {
    const content = bytesOf("read while the stores hang", 120);
    const hash = await replicated(
      "read while the stores hang",
      signal,
      content,
    );

    await storesHang();
    const refused = await working.downloadBlob(hash);
    expect(refused.status).toBe(503);
    expect(refused.error?.error.code).toBe("blob_store_unavailable");
    expect(await waiting()).toBe(0);

    await server.clearFault();
    await server.setFault("store-check-deadline=200");
    await server.setFault("hold:blob-read=1");
    const served = await working.downloadBlob(hash);
    expect(served.status, JSON.stringify(served.error)).toBe(200);
    expect(new Uint8Array(served.data)).toEqual(content);
    expect((await faultWaiting(server, "hold:blob-read")) ?? 0).toBe(0);
  });
});
