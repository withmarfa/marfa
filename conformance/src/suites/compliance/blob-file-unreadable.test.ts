import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest";
import type { MarfaClient } from "../../client/api.js";
import { afterFirstScheduledBackup, attentionOf } from "../../utils/backups.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
  stopFreshServers,
} from "../../utils/fresh-server.js";
import {
  blobFolder,
  bytesOf,
  clientsFor,
  DISK_ONLY,
  pastInstant,
  replicateUntilCaughtUp,
  replicationIdle,
  runJob,
} from "../../utils/own-blob-server.js";
import {
  damageBlobs,
  loseBlobs,
  unreadBlobs,
} from "../../utils/store-faults.js";
import { tempFolder } from "../../utils/temp-folder.js";

// Servers of their own: a run's counts are of every file the instance holds, and the entry in attention is one for the whole instance.
interface Booted {
  server: FreshServer;
  operator: MarfaClient;
  files: Map<string, Uint8Array>;
}

async function boot(
  label: string,
  count: number,
  settings: Record<string, string> = {},
): Promise<Booted> {
  const server = await bootFreshServer(label, {
    ...DISK_ONLY,
    MARFA_BLOB_CLEANUP_ENABLED: "false",
    ...settings,
  });
  const { operator, working } = clientsFor(server);
  const files = new Map<string, Uint8Array>();
  for (let at = 0; at < count; at += 1) {
    const content = bytesOf(`file ${String(at)} of ${label}`, 100);
    const upload = await working.uploadBlob(content, "text/plain");
    expect(upload.status, JSON.stringify(upload.error)).toBe(201);
    files.set(upload.data.hash, content);
  }
  // In the order a run takes files it never tried.
  return {
    server,
    operator,
    files: new Map([...files].sort(([a], [b]) => (a < b ? -1 : 1))),
  };
}

async function fileConcerns(server: FreshServer) {
  return (await attentionOf(server)).filter(
    (concern) => concern.kind === "file",
  );
}

afterAll(stopFreshServers, FRESH_SERVER_TIMEOUT_MS);

describe("an integrity run over a store where one file can't be read", () => {
  let booted: Booted;

  beforeAll(async () => {
    booted = await boot("blob-file-unreadable", 20);
  }, FRESH_SERVER_TIMEOUT_MS);

  afterEach(async () => {
    await booted.server.clearFault();
  });

  it("checks a store's other files when one can't be read, counts that one, and strikes nothing", async ({
    signal,
  }) => {
    const { server, operator, files } = booted;
    const [first] = files.keys();
    await unreadBlobs(server, [first!]);
    const run = await runJob(operator, "blob-integrity", signal);
    expect(run.result).toEqual({
      verified: 19,
      struck: 0,
      bytes: 1900,
      unreadable: 1,
      unreachable: 0,
    });
    const copies = await operator.listBlobCopies(first!);
    expect(copies.data.data).toEqual([
      expect.objectContaining({ kind: "disk", verified_at: null }),
    ]);
    await server.clearFault();
    expect((await operator.downloadBlob(first!)).status).toBe(200);
  });

  it("counts a file whose read never ends, and checks the store's other files", async ({
    signal,
  }) => {
    const { server, operator } = booted;
    await server.setFault("store-check-deadline=500");
    await server.setFault("hold:blob-read=1");
    const run = await runJob(operator, "blob-integrity", signal);
    expect(run.result).toEqual({
      verified: 19,
      struck: 0,
      bytes: 1900,
      unreadable: 1,
      unreachable: 0,
    });
  });

  it("tells the owner how many files can't be read until each reads, is uploaded again or is gone", async ({
    signal,
  }) => {
    const { server, operator, files } = booted;
    const { working } = clientsFor(server);
    // A failed try can leave a file struck.
    for (const content of files.values()) {
      expect((await working.uploadBlob(content, "text/plain")).status).toBe(
        201,
      );
    }
    // The witness: with every file read, nothing is told.
    const sound = await runJob(operator, "blob-integrity", signal);
    expect(sound.result).toMatchObject({ verified: 20, unreadable: 0 });
    expect(await fileConcerns(server)).toEqual([]);

    const [read, , uploaded, , gone] = [...files.keys()] as string[];
    await unreadBlobs(server, [read!, uploaded!, gone!]);
    const failed = await runJob(operator, "blob-integrity", signal);
    expect(failed.result).toMatchObject({ verified: 17, unreadable: 3 });
    const [disk] = (await operator.listBlobStores()).data.data;
    const told = await fileConcerns(server);
    expect(told).toEqual([
      expect.objectContaining({
        reference: "unreadable",
        title: "3 files can't be read",
      }),
    ]);
    for (const hash of [read, uploaded, gone]) {
      expect(told[0]!.description).toContain(
        `file ${hash!}, in store ${disk!.id}`,
      );
      expect(told[0]!.description).not.toContain(
        `/${hash!.slice("sha256:".length)}`,
      );
    }
    expect(told[0]!.description).not.toContain(blobFolder(server));

    const again = await working.uploadBlob(files.get(uploaded!)!, "text/plain");
    expect(again.status, JSON.stringify(again.error)).toBe(201);
    expect((await fileConcerns(server))[0]!.title).toBe(
      "2 files can't be read",
    );

    await unreadBlobs(server, [read!]);
    await loseBlobs(server, [gone!]);
    const struck = await runJob(operator, "blob-integrity", signal);
    expect(struck.result).toMatchObject({ struck: 1, unreadable: 1 });
    expect((await fileConcerns(server))[0]!.title).toBe("A file can't be read");

    await server.clearFault();
    const whole = await runJob(operator, "blob-integrity", signal);
    expect(whole.result).toMatchObject({ unreadable: 0, unreachable: 0 });
    expect(await fileConcerns(server)).toEqual([]);
  });

  it("stops telling of a file that can't be read once a restore puts its bytes back", async ({
    signal,
  }) => {
    const { server, operator, files } = booted;
    const { working, local } = clientsFor(server);
    const [hash, content] = [...files][0]!;
    expect((await working.uploadBlob(content, "text/plain")).status).toBe(201);
    const note = await working.createItem({
      type: "core.note",
      properties: { body: `![bytes](${hash})` },
    });
    expect(note.status, JSON.stringify(note.error)).toBe(201);
    const exported = await working.exportArchive();
    expect(exported.status, JSON.stringify(exported.error)).toBe(200);

    await unreadBlobs(server, [hash]);
    const failed = await runJob(operator, "blob-integrity", signal);
    expect(failed.result).toMatchObject({ unreadable: 1 });
    expect(await fileConcerns(server)).toHaveLength(1);

    const restored = await local.restoreArchive(exported.data);
    expect(restored.status, JSON.stringify(restored.error)).toBe(200);
    expect(await fileConcerns(server)).toEqual([]);
  });
});

describe("integrity runs over files that lost their copy or their bytes", () => {
  it(
    "checks the recorded copies in every run while three files with no copy recorded can't be read",
    async ({ signal }) => {
      const { server, operator, files } = await boot(
        "blob-file-unreadable-search",
        6,
      );
      const lost = [...files.keys()].slice(0, 3);
      // Struck while the files are there, so their deletion waits. One a run, since the fault fails one deletion.
      for (const [at, hash] of lost.entries()) {
        if (at > 0) await unreadBlobs(server, lost.slice(0, at));
        await loseBlobs(server, [hash]);
        await server.setFault("fail:blob-delete");
        const struck = await runJob(operator, "blob-integrity", signal);
        expect(struck.result).toMatchObject({ struck: 1 });
      }
      await server.clearFault();

      await unreadBlobs(server, lost);
      for (let at = 0; at < 2; at += 1) {
        const run = await runJob(operator, "blob-integrity", signal);
        expect(run.result).toEqual({
          verified: 3,
          struck: 0,
          bytes: 300,
          unreadable: 0,
          unreachable: 0,
        });
      }

      // The witness: the runs tried those files, and one records them once they read.
      await server.clearFault();
      const found = await runJob(operator, "blob-integrity", signal);
      expect(found.result).toMatchObject({ verified: 6 });
    },
    FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "tells of a damaged file and of one that can't be read in an entry each",
    async ({ signal }) => {
      const { server, operator, files } = await boot(
        "blob-file-unreadable-both",
        2,
      );
      const [damaged, unread] = [...files.keys()] as [string, string];
      await damageBlobs(server, [damaged]);
      await runJob(operator, "blob-integrity", signal);
      const first = await fileConcerns(server);
      expect(first.map((entry) => entry.reference)).toEqual(["damaged"]);

      await unreadBlobs(server, [unread]);
      await runJob(operator, "blob-integrity", signal);
      const told = await fileConcerns(server);
      expect(told.map((entry) => entry.reference).sort()).toEqual([
        "damaged",
        "unreadable",
      ]);
      const entry = told.find(({ reference }) => reference === "unreadable")!;
      expect(entry.title).toBe("A file can't be read");
      expect(entry.description).toContain(unread);
      expect(entry.description).not.toContain(damaged);
    },
    FRESH_SERVER_TIMEOUT_MS,
  );
});

describe("a copy the last check could not read beside a good one", () => {
  // A server each: the faults act on the first read and the first deletion of a run.
  async function inBothStores(label: string, signal: AbortSignal) {
    const { server, operator } = await boot(label, 0, {
      MARFA_BACKUP_PATH: tempFolder("marfa-unreadable-"),
      MARFA_BACKUP_INTERVAL_SECONDS: "31536000",
    });
    // A backup that named the file would keep its copy in the folder.
    await afterFirstScheduledBackup(server, signal);
    const upload = await clientsFor(server).working.uploadBlob(
      bytesOf(label, 100),
      "text/plain",
    );
    expect(upload.status, JSON.stringify(upload.error)).toBe(201);
    await replicateUntilCaughtUp(operator, "the second copy", signal);
    await replicationIdle(operator, signal);
    const { hash } = upload.data;
    const stores = (await operator.listBlobStores()).data.data;
    return {
      server,
      operator,
      hash,
      folder: stores.find((store) => store.kind === "folder")!.id,
      heldIn: async () =>
        (await operator.listBlobCopies(hash)).data.data
          .map((copy) => copy.kind)
          .sort(),
    };
  }

  it(
    "refuses a drop while the last check could not read the only other copy, and allows it once a check reads that copy",
    async ({ signal }) => {
      const { server, operator, hash, folder, heldIn } = await inBothStores(
        "blob-file-unreadable-drop",
        signal,
      );
      await unreadBlobs(server, [hash]);
      const failed = await runJob(operator, "blob-integrity", signal);
      expect(failed.result).toMatchObject({ unreadable: 1 });

      // The disk answers for the file again, but no check has read it since.
      await server.clearFault();
      const refused = await operator.deleteBlobCopy(hash, folder);
      expect(refused.status).toBe(409);
      expect(refused.error?.error.code).toBe("copies_below_minimum");
      expect(await heldIn()).toEqual(["disk", "folder"]);

      const read = await runJob(operator, "blob-integrity", signal);
      expect(read.result).toMatchObject({ unreadable: 0 });
      const dropped = await operator.deleteBlobCopy(hash, folder);
      expect(dropped.status, JSON.stringify(dropped.error)).toBe(200);
    },
    FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "keeps whole bytes whose deletion waits while the last check could not read their only other copy",
    async ({ signal }) => {
      const { server, operator, hash, folder, heldIn } = await inBothStores(
        "blob-file-unreadable-left",
        signal,
      );
      await server.setFault("fail:blob-delete");
      const dropped = await operator.deleteBlobCopy(hash, folder);
      expect(dropped.status, JSON.stringify(dropped.error)).toBe(200);
      expect(await heldIn()).toEqual(["disk"]);
      // Reads fail while the disk still gives the file's size.
      await server.setFault("fail:blob-delete");
      await server.setFault("fail:blob-read");
      await runJob(operator, "blob-integrity", signal);
      expect((await fileConcerns(server))[0]!.description).toContain(hash);
      await server.clearFault();

      // Bytes that stayed and are whole are recorded as the folder's copy again.
      await runJob(operator, "blob-integrity", signal);
      expect(await heldIn()).toEqual(["disk", "folder"]);
    },
    FRESH_SERVER_TIMEOUT_MS,
  );
});

describe("integrity runs that each take half of a store's files", () => {
  it(
    "puts a file it could not read behind the files it tried less recently, and tries it again",
    async ({ signal }) => {
      const { server, operator, files } = await boot(
        "blob-file-unreadable-order",
        20,
        { MARFA_TEST_TUNING: "blob_integrity_batch=10" },
      );
      const [first] = files.keys();
      await unreadBlobs(server, [first!]);
      for (const [verified, unreadable] of [
        [9, 1],
        [10, 0],
        [9, 1],
      ]) {
        const run = await runJob(operator, "blob-integrity", signal);
        expect(run.result).toMatchObject({ verified, unreadable });
        await pastInstant(run.finished_at);
      }
    },
    FRESH_SERVER_TIMEOUT_MS,
  );
});
