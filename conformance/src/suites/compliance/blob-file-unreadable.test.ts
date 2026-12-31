import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest";
import type { MarfaClient } from "../../client/api.js";
import { attentionOf } from "../../utils/backups.js";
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
  runJob,
} from "../../utils/own-blob-server.js";
import { loseBlobs, unreadBlobs } from "../../utils/store-faults.js";

// Servers of their own: a run's counts are of every file the instance holds, and the entry in attention is one for the whole instance.
interface Booted {
  server: FreshServer;
  operator: MarfaClient;
  files: Map<string, Uint8Array>;
}

async function boot(
  label: string,
  count: number,
  tuning = "",
): Promise<Booted> {
  const server = await bootFreshServer(label, {
    ...DISK_ONLY,
    MARFA_BLOB_CLEANUP_ENABLED: "false",
    MARFA_TEST_TUNING: tuning,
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
        reference: "damaged",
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

describe("integrity runs that each take half of a store's files", () => {
  it(
    "puts a file it could not read behind the files it tried less recently, and tries it again",
    async ({ signal }) => {
      const { server, operator, files } = await boot(
        "blob-file-unreadable-order",
        20,
        "blob_integrity_batch=10",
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
