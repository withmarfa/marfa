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
  DISK_ONLY,
  runJob,
} from "../../utils/own-blob-server.js";
import { damageBlobs, diskHolds } from "../../utils/store-faults.js";
import { attentionOf } from "../../utils/backups.js";
import { pollUntil } from "../../utils/wait.js";
import { faultFired } from "../../utils/armed-faults.js";

// Boots a server of its own: the shared server's sweep runs on its own clock, and a run between two steps would purge what the file means to report. `beforeAll` waits for the sweep's first run, thirty seconds after boot.
let server: FreshServer;
let operator: MarfaClient;
let working: MarfaClient;

const BOOT_HOOK_MS = FRESH_SERVER_TIMEOUT_MS + 60_000;

beforeAll(async () => {
  const signal = AbortSignal.timeout(BOOT_HOOK_MS);
  server = await bootFreshServer("blob-purge-faults", {
    ...DISK_ONLY,
    MARFA_BLOB_CLEANUP_GRACE_SECONDS: "0",
  });
  ({ operator, working } = clientsFor(server));
  await pollUntil(
    "the sweep's first run on its own clock",
    async () => {
      const jobs = await operator.listHousekeeping();
      const sweep = jobs.data.data.find((job) => job.name === "blob-orphans");
      return sweep !== undefined &&
        sweep.running_since === null &&
        Date.parse(sweep.next_run_at) - Date.now() >
          sweep.interval_seconds * 500
        ? sweep
        : undefined;
    },
    signal,
  );
}, BOOT_HOOK_MS);

afterEach(async () => {
  await server.clearFault();
});

afterAll(async () => {
  await server.stop();
}, FRESH_SERVER_TIMEOUT_MS);

interface Bytes {
  hash: string;
  data: Uint8Array;
}

async function unreferenced(words: string): Promise<Bytes> {
  const data = bytesOf(words, 120);
  const upload = await working.uploadBlob(data, "text/plain");
  expect(upload.status, JSON.stringify(upload.error)).toBe(201);
  return { hash: upload.data.hash, data };
}

async function reported(): Promise<string[]> {
  return (await operator.listBlobOrphans()).data.data.map((row) => row.hash);
}

async function reportedBlob(
  words: string,
  signal: AbortSignal,
): Promise<Bytes> {
  const blob = await unreferenced(words);
  await runJob(operator, "blob-orphans", signal);
  expect(await reported()).toContain(blob.hash);
  return blob;
}

async function listed(hash: string): Promise<boolean> {
  const read = await operator.downloadBlob(hash);
  const link = await operator.getBlobUrl(hash);
  const copies = await operator.listBlobCopies(hash);
  expect(read.status === 200, "download").toBe(link.status === 200);
  expect(read.status === 200, "copies").toBe(
    copies.status === 200 && copies.data.data.length > 0,
  );
  return read.status === 200;
}

describe("an orphan purge that nothing stops", () => {
  it("purges the blob on the run after the report, from the registry and from the disk, which is the witness for the cases below", async ({
    signal,
  }) => {
    const blob = await reportedBlob("purged without a fault", signal);
    expect(await diskHolds(server.controlSocket, blob.hash)).toBe(true);
    const run = await runJob<{ purged: number }>(
      operator,
      "blob-orphans",
      signal,
    );
    expect(run.result.purged).toBe(1);
    expect(await listed(blob.hash)).toBe(false);
    expect(await diskHolds(server.controlSocket, blob.hash)).toBe(false);
  });
});

describe("an orphan purge of a blob whose damaged bytes are kept", () => {
  it("removes the damaged bytes it kept of the blob, and names them in attention no more", async ({
    signal,
  }) => {
    const blob = await unreferenced("its last copy is damaged, then purged");
    const named = async () =>
      (await attentionOf(server))
        .filter((concern) => concern.kind === "file")
        .map((concern) => concern.description)
        .join(" ");
    await damageBlobs(server, [blob.hash]);
    await runJob(operator, "blob-integrity", signal);
    expect((await operator.listBlobCopies(blob.hash)).data.data).toEqual([]);
    // The witness: the strike kept the bytes, so their going below is the purge's.
    expect(await diskHolds(server.controlSocket, blob.hash)).toBe(true);
    expect(await named()).toContain(blob.hash);

    await runJob(operator, "blob-orphans", signal);
    expect(await reported()).toContain(blob.hash);
    const run = await runJob<{ purged: number }>(
      operator,
      "blob-orphans",
      signal,
    );
    expect(run.result.purged).toBe(1);
    expect(await diskHolds(server.controlSocket, blob.hash)).toBe(false);
    expect(await named()).not.toContain(blob.hash);
  });
});

describe("an orphan purge cut short after the blob left the registry", () => {
  it("finishes removing the bytes on the next run, and answers the run that was cut short ok", async ({
    signal,
  }) => {
    const blob = await reportedBlob("purge cut short at the delete", signal);
    await server.setFault("fail:blob-delete");
    const cut = await runJob<{ purged: number }>(
      operator,
      "blob-orphans",
      signal,
    );
    expect(await faultFired(server, "fail:blob-delete")).toBe(1);
    expect(cut.result.purged).toBe(1);

    expect(await listed(blob.hash)).toBe(false);
    expect(await reported()).not.toContain(blob.hash);
    expect(await diskHolds(server.controlSocket, blob.hash)).toBe(true);

    const finished = await runJob<{ purged: number }>(
      operator,
      "blob-orphans",
      signal,
    );
    expect(finished.result.purged).toBe(0);
    expect(await diskHolds(server.controlSocket, blob.hash)).toBe(false);
    expect(await listed(blob.hash)).toBe(false);
  });

  it("does not take the bytes of a blob an upload has stored again since", async ({
    signal,
  }) => {
    const blob = await reportedBlob("purge cut short, then sent again", signal);
    await server.setFault("fail:blob-delete");
    await runJob(operator, "blob-orphans", signal);
    expect(await diskHolds(server.controlSocket, blob.hash)).toBe(true);

    const again = await working.uploadBlob(blob.data, "text/plain");
    expect(again.status, JSON.stringify(again.error)).toBe(201);
    await runJob(operator, "blob-orphans", signal);
    const read = await operator.downloadBlob(blob.hash);
    expect(read.status).toBe(200);
    expect(new Uint8Array(read.data)).toEqual(blob.data);
  });
});

describe("an orphan purge that is cut short", () => {
  it("leaves no blob listed or linked with its bytes gone, whether it is cut before the registry lets go or after", async ({
    signal,
  }) => {
    const before = await reportedBlob(
      "cut short before the registry lets go",
      signal,
    );
    await server.setFault("fail:audit=blob.purge");
    await runJob(operator, "blob-orphans", signal);
    expect(await faultFired(server, "fail:audit")).toBe(1);
    expect(await listed(before.hash)).toBe(true);
    expect(await diskHolds(server.controlSocket, before.hash)).toBe(true);
    const read = await operator.downloadBlob(before.hash);
    expect(new Uint8Array(read.data)).toEqual(before.data);
    const link = await operator.getBlobUrl(before.hash);
    expect((await fetch(link.data.url)).status).toBe(200);
    expect(await reported()).toContain(before.hash);

    const after = await reportedBlob(
      "cut short after the registry lets go",
      signal,
    );
    await server.setFault("fail:blob-delete");
    await runJob(operator, "blob-orphans", signal);
    expect(await faultFired(server, "fail:blob-delete")).toBe(1);
    expect(await listed(after.hash)).toBe(false);
    expect(await diskHolds(server.controlSocket, after.hash)).toBe(true);

    await server.clearFault();
    await runJob(operator, "blob-orphans", signal);
    await runJob(operator, "blob-orphans", signal);
    for (const blob of [before, after]) {
      expect(await listed(blob.hash)).toBe(false);
      expect(await diskHolds(server.controlSocket, blob.hash)).toBe(false);
    }
  });
});

describe("an orphan purge that a write names the blob under", () => {
  async function runHeldAt(between: () => Promise<void>, signal: AbortSignal) {
    await server.setFault("hold:blob-orphans:purge");
    const sweep = operator.runHousekeeping("blob-orphans");
    await server.waitForHold("hold:blob-orphans:purge", signal);
    await between();
    await server.clearFault("hold:blob-orphans:purge");
    const run = await sweep;
    expect(run.status, JSON.stringify(run.error)).toBe(200);
    expect(run.data.outcome, run.data.error ?? "").toBe("succeeded");
    return run.data.result as { purged: number };
  }

  it("purges a blob that nothing names by the time the run reaches it, which is the witness for the case below", async ({
    signal,
  }) => {
    const blob = await reportedBlob("reported and left alone", signal);
    const result = await runHeldAt(async () => {
      expect(await diskHolds(server.controlSocket, blob.hash)).toBe(true);
    }, signal);
    expect(result.purged).toBe(1);
    expect(await listed(blob.hash)).toBe(false);
    expect(await diskHolds(server.controlSocket, blob.hash)).toBe(false);
  });

  it("keeps the blob when a write that names it commits after the run chose it and before the run purges it", async ({
    signal,
  }) => {
    const blob = await reportedBlob(
      "reported, then named while the run waits",
      signal,
    );
    let itemId = "";
    const result = await runHeldAt(async () => {
      const created = await working.createItem({
        type: "core.file",
        properties: { blob_ref: blob.hash, mime_type: "text/plain" },
      });
      expect(created.status, JSON.stringify(created.error)).toBe(201);
      itemId = created.data.item.id;
    }, signal);
    expect(result.purged).toBe(0);

    const read = await operator.downloadBlob(blob.hash);
    expect(read.status).toBe(200);
    expect(new Uint8Array(read.data)).toEqual(blob.data);
    expect(await diskHolds(server.controlSocket, blob.hash)).toBe(true);
    expect((await working.getItem(itemId)).status).toBe(200);
    expect(await reported()).not.toContain(blob.hash);
    await runJob(operator, "blob-orphans", signal);
    expect((await operator.downloadBlob(blob.hash)).status).toBe(200);
  });
});
