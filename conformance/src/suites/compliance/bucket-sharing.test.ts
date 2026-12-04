import { cpSync, rmSync } from "node:fs";
import { createHash, randomUUID } from "node:crypto";
import { afterAll, describe, expect, it } from "vitest";
import { type MarfaClient } from "../../client/api.js";
import { bucketAt, instanceIdOf, ownerOf } from "../../utils/backups.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
  stopFreshServers,
} from "../../utils/fresh-server.js";
import {
  bytesOf,
  clientsFor,
  ownObjectStore,
  runJob,
} from "../../utils/own-blob-server.js";

const DAY = 24 * 3_600_000;
const SETTINGS = {
  MARFA_BACKUP_INTERVAL_SECONDS: "0",
  MARFA_BLOB_CLEANUP_GRACE_SECONDS: "0",
};
const images: string[] = [];

afterAll(async () => {
  await stopFreshServers();
  for (const image of images) rmSync(image, { recursive: true, force: true });
}, FRESH_SERVER_TIMEOUT_MS);

function boot(
  name: string,
  store: Record<string, string>,
): Promise<FreshServer> {
  return bootFreshServer(name, { ...store, ...SETTINGS });
}

async function replicated(
  operator: MarfaClient,
  signal: AbortSignal,
): Promise<void> {
  for (let run = 0; run < 20; run++) {
    const { result } = await runJob<{ remaining: number }>(
      operator,
      "blob-replicate",
      signal,
    );
    if (result.remaining === 0) return;
  }
  throw new Error("replication did not finish");
}

async function file(
  server: FreshServer,
  words: string,
  signal: AbortSignal,
  named = true,
) {
  const { operator, working } = clientsFor(server);
  const bytes = bytesOf(words, 4096);
  const uploaded = await working.uploadBlob(bytes, "text/plain");
  expect(uploaded.status, JSON.stringify(uploaded.error)).toBe(201);
  let item: string | undefined;
  if (named) item = await name(server, uploaded.data.hash);
  await replicated(operator, signal);
  return { hash: uploaded.data.hash, bytes, item };
}

async function name(server: FreshServer, hash: string): Promise<string> {
  const created = await clientsFor(server).working.createItem({
    type: "core.file",
    properties: { blob_ref: hash, mime_type: "text/plain" },
  });
  expect(created.status, JSON.stringify(created.error)).toBe(201);
  return created.data.item.id;
}

async function unname(server: FreshServer, id: string): Promise<void> {
  const { working } = clientsFor(server);
  expect((await working.deleteItem(id)).status).toBe(200);
  const purged = await working.purgeItem(id);
  expect(purged.status, JSON.stringify(purged.error)).toBe(200);
}

async function purgeOrphans(
  server: FreshServer,
  signal: AbortSignal,
): Promise<void> {
  const { operator } = clientsFor(server);
  await runJob(operator, "blob-orphans", signal);
  await runJob(operator, "blob-orphans", signal);
}

async function cleanEverything(
  server: FreshServer,
  signal: AbortSignal,
): Promise<void> {
  const { operator } = clientsFor(server);
  await purgeOrphans(server, signal);
  await runJob(operator, "blob-integrity", signal);
  await replicated(operator, signal);
  const backup = await ownerOf(server).runBackup();
  expect(backup.status, JSON.stringify(backup.error)).toBe(200);
}

async function download(server: FreshServer, hash: string) {
  const read = await clientsFor(server).operator.downloadBlob(hash);
  return { status: read.status, bytes: new Uint8Array(read.data ?? []) };
}

describe("an object store's layout under its prefix", () => {
  it("keeps the files and the store's marker under the prefix's blobs folder and the backups under its backups and backup-parts folders", async ({
    signal,
  }) => {
    const store = ownObjectStore();
    const bucket = bucketAt(store.MARFA_OBJECT_STORE_PREFIX);
    const server = await boot("bucket-layout", store);
    const id = await instanceIdOf(server);
    const kept = await file(server, "a file under the blobs folder", signal);
    const run = await ownerOf(server).runBackup();
    expect(run.status, JSON.stringify(run.error)).toBe(200);

    const hex = kept.hash.replace(/^sha256:/, "");
    const keys = await bucket.keys();
    const files = keys.filter((key) => key.includes(hex));
    expect(files.length).toBe(1);
    expect(
      files[0]!.startsWith(`${store.MARFA_OBJECT_STORE_PREFIX}/blobs/${hex}/`),
    ).toBe(true);
    expect(keys).toContain(
      `${store.MARFA_OBJECT_STORE_PREFIX}/blobs/.marfa-store`,
    );
    expect(keys).toContain(
      `${store.MARFA_OBJECT_STORE_PREFIX}/backups/${id}/${run.data.backup.name}`,
    );
    expect(
      keys.filter(
        (key) =>
          !key.startsWith(`${store.MARFA_OBJECT_STORE_PREFIX}/blobs/`) &&
          !key.startsWith(`${store.MARFA_OBJECT_STORE_PREFIX}/backups/`) &&
          !key.startsWith(
            `${store.MARFA_OBJECT_STORE_PREFIX}/backup-parts/${id}/`,
          ),
      ),
    ).toEqual([]);
    expect(await bucket.partKeys(id)).not.toEqual([]);
  });

  it("starts beside objects an older layout left at the prefix's root, and never reads or deletes them", async ({
    signal,
  }) => {
    const store = ownObjectStore();
    const bucket = bucketAt(store.MARFA_OBJECT_STORE_PREFIX);
    const bytes = bytesOf("a file an older layout kept", 4096);
    const hex = createHash("sha256").update(bytes).digest("hex");
    const left = [
      `${store.MARFA_OBJECT_STORE_PREFIX}/.marfa-store`,
      `${store.MARFA_OBJECT_STORE_PREFIX}/${hex}/${randomUUID().replaceAll("-", "")}`,
    ];
    await bucket.put(left[0]!, randomUUID());
    await bucket.put(left[1]!, bytes);

    const server = await boot("bucket-older-layout", store);
    const { operator, working } = clientsFor(server);
    const s3 = (await operator.listBlobStores()).data.data.find(
      (found) => found.kind === "s3",
    )!;
    const marker = new TextDecoder().decode(
      await bucket.get(`${store.MARFA_OBJECT_STORE_PREFIX}/blobs/.marfa-store`),
    );
    expect(marker.trim()).toBe(s3.id);
    const uploaded = await working.uploadBlob(bytes, "text/plain");
    expect(uploaded.status).toBe(201);
    await replicated(operator, signal);
    const written = (await bucket.keys()).filter((key) =>
      key.startsWith(`${store.MARFA_OBJECT_STORE_PREFIX}/blobs/${hex}/`),
    );
    expect(written.length).toBe(1);

    await purgeOrphans(server, signal);
    expect((await download(server, uploaded.data.hash)).status).toBe(404);
    const after = await bucket.keys();
    expect(after).not.toContain(written[0]);
    for (const key of left) expect(after).toContain(key);
  });
});

describe("two servers on one prefix", () => {
  // A failed try can leave a hold set and the clock moved, which the retry would start from.
  it(
    "deletes none of the first server's objects from a server restored from its backup, through every clean-up, so the first server's backup still restores",
    { retry: 0 },
    async ({ signal }) => {
      const store = ownObjectStore();
      const bucket = bucketAt(store.MARFA_OBJECT_STORE_PREFIX);
      const first = await boot("bucket-first", store);
      const firstId = await instanceIdOf(first);
      const both = await file(first, "a file both servers wrote", signal);
      const adopted = await file(
        first,
        "a file only the first server wrote",
        signal,
      );
      const dropped = await file(
        first,
        "a file whose copy the second drops",
        signal,
      );
      const backup = await ownerOf(first).runBackup();
      expect(backup.status, JSON.stringify(backup.error)).toBe(200);
      const backupName = backup.data.backup.name;
      const written = await bucket.keys();

      const second = await boot("bucket-second", store);
      const { operator } = clientsFor(second);
      const own = await clientsFor(second).working.uploadBlob(
        both.bytes,
        "text/plain",
      );
      expect(own.status).toBe(201);
      await replicated(operator, signal);
      const ownObjects = (await bucket.keys()).filter(
        (key) => !written.includes(key),
      );
      expect(
        ownObjects.some((key) =>
          key.includes(`/blobs/${both.hash.replace(/^sha256:/, "")}/`),
        ),
      ).toBe(true);

      await second.setFault("hold:restore:before-commit");
      const interrupted = ownerOf(second)
        .restoreBackup(firstId, backupName)
        .catch(() => undefined);
      await second.waitForHold("hold:restore:before-commit", signal);
      await second.restart({ signal: "SIGKILL" });
      await interrupted;
      await cleanEverything(second, signal);
      expect(await bucket.keys()).toEqual(expect.arrayContaining(written));

      const restored = await ownerOf(second).restoreBackup(firstId, backupName);
      expect(restored.status, JSON.stringify(restored.error)).toBe(200);
      expect(restored.data.blobs_missing).toEqual([]);
      for (const kept of [both, adopted, dropped]) {
        expect(await download(second, kept.hash)).toEqual({
          status: 200,
          bytes: kept.bytes,
        });
      }

      // The witness: a file the second server wrote alone goes from the bucket.
      const witness = await file(
        second,
        "a file only the second server wrote",
        signal,
      );
      const witnessObjects = (await bucket.keys()).filter((key) =>
        key.includes(`/blobs/${witness.hash.replace(/^sha256:/, "")}/`),
      );
      expect(witnessObjects.length).toBe(1);

      const { operator: restarted } = clientsFor(second);
      const s3 = (await restarted.listBlobStores()).data.data.find(
        (found) => found.kind === "s3",
      )!;
      const drop = await restarted.deleteBlobCopy(dropped.hash, s3.id);
      expect(drop.status, JSON.stringify(drop.error)).toBe(200);
      for (const gone of [both, adopted, witness]) {
        await unname(second, gone.item!);
      }
      await cleanEverything(second, signal);
      for (const gone of [both, adopted, witness]) {
        expect((await download(second, gone.hash)).status).toBe(404);
      }
      await second.pauseClock(true);
      try {
        for (let day = 1; day <= 32; day++) {
          await second.advanceClock(DAY);
          if (day < 32) {
            const daily = await ownerOf(second).runBackup();
            expect(daily.status, JSON.stringify(daily.error)).toBe(200);
          } else {
            await cleanEverything(second, signal);
          }
        }
      } finally {
        await second.pauseClock(false);
      }

      const left = await bucket.keys();
      expect(left).toEqual(expect.arrayContaining(written));
      for (const key of [...ownObjects, ...witnessObjects]) {
        expect(left).not.toContain(key);
      }

      const { operator: firstOperator } = clientsFor(first);
      const integrity = await runJob<{ struck: number }>(
        firstOperator,
        "blob-integrity",
        signal,
      );
      expect(integrity.result.struck).toBe(0);
      const third = await boot("bucket-third", store);
      const again = await ownerOf(third).restoreBackup(firstId, backupName);
      expect(again.status, JSON.stringify(again.error)).toBe(200);
      expect(again.data.blobs_missing).toEqual([]);
      for (const kept of [both, adopted, dropped]) {
        expect(await download(third, kept.hash)).toEqual({
          status: 200,
          bytes: kept.bytes,
        });
      }
    },
  );

  it("refuses to drop the disk copy of each file a restore found in the bucket until it writes a copy of its own, and then drops it", async ({
    signal,
  }) => {
    const store = ownObjectStore();
    const bucket = bucketAt(store.MARFA_OBJECT_STORE_PREFIX);
    const first = await boot("bucket-own-first", store);
    const firstId = await instanceIdOf(first);
    const kept = await file(
      first,
      "a file the second server copies for itself",
      signal,
    );
    const backup = await ownerOf(first).runBackup();
    expect(backup.status, JSON.stringify(backup.error)).toBe(200);
    const hex = kept.hash.replace(/^sha256:/, "");
    const objects = async () =>
      (await bucket.keys()).filter((key) =>
        key.startsWith(`${store.MARFA_OBJECT_STORE_PREFIX}/blobs/${hex}/`),
      );
    const firsts = await objects();
    expect(firsts.length).toBe(1);

    const second = await boot("bucket-own-second", store);
    const { operator } = clientsFor(second);
    const stores = (await operator.listBlobStores()).data.data;
    const disk = stores.find((found) => found.kind === "disk")!;
    const s3 = stores.find((found) => found.kind === "s3")!;
    // The restore and the upload wake replication, which waits here until the drop is refused.
    await second.setFault("hold:housekeeping:blob-replicate");
    const restored = await ownerOf(second).restoreBackup(
      firstId,
      backup.data.backup.name,
    );
    expect(restored.status, JSON.stringify(restored.error)).toBe(200);
    expect(restored.data.blobs_missing).toEqual([]);
    await second.waitForHold("hold:housekeeping:blob-replicate", signal);
    const uploaded = await clientsFor(second).working.uploadBlob(
      kept.bytes,
      "text/plain",
    );
    expect(uploaded.status, JSON.stringify(uploaded.error)).toBeLessThan(300);
    const copies = (await operator.listBlobCopies(kept.hash)).data.data;
    expect(copies.map((copy) => copy.store_id).sort()).toEqual(
      [disk.id, s3.id].sort(),
    );
    const early = await operator.deleteBlobCopy(kept.hash, disk.id);
    expect(early.status).toBe(409);
    expect(early.error?.error.code).toBe("copies_below_minimum");
    expect(await objects()).toEqual(firsts);
    await second.clearFault();

    await replicated(operator, signal);
    const both = await objects();
    expect(both.length).toBe(2);
    expect(both).toEqual(expect.arrayContaining(firsts));

    const drop = await operator.deleteBlobCopy(kept.hash, disk.id);
    expect(drop.status, JSON.stringify(drop.error)).toBe(200);
    expect(await download(second, kept.hash)).toEqual({
      status: 200,
      bytes: kept.bytes,
    });
    const last = await operator.deleteBlobCopy(kept.hash, s3.id);
    expect(last.status).toBe(409);
    expect(last.error?.error.code).toBe("copies_below_minimum");
    expect(await objects()).toEqual(expect.arrayContaining(both));
  });

  it("keeps the files a backup in its folder names when its database never recorded that backup, and deletes only the backups it recorded", async ({
    signal,
  }) => {
    const store = ownObjectStore();
    const bucket = bucketAt(store.MARFA_OBJECT_STORE_PREFIX);
    const server = await boot("bucket-image", store);
    const id = await instanceIdOf(server);
    const early = await ownerOf(server).runBackup();
    expect(early.status, JSON.stringify(early.error)).toBe(200);
    const later = await file(
      server,
      "a file only a later backup names",
      signal,
      false,
    );
    const witness = await file(server, "a file no backup names", signal, false);
    const image = await server.image();
    images.push(image);

    await name(server, later.hash);
    const unrecorded = await ownerOf(server).runBackup();
    expect(unrecorded.status, JSON.stringify(unrecorded.error)).toBe(200);
    const unrecordedKey = `${store.MARFA_OBJECT_STORE_PREFIX}/backups/${id}/${unrecorded.data.backup.name}`;
    const earlyKey = `${store.MARFA_OBJECT_STORE_PREFIX}/backups/${id}/${early.data.backup.name}`;

    await server.restart(() => {
      for (const suffix of ["", "-wal", "-shm"]) {
        rmSync(`${server.sqlitePath}${suffix}`, { force: true });
      }
      cpSync(image, server.stateDir, { recursive: true, force: true });
    });
    await purgeOrphans(server, signal);
    expect((await download(server, witness.hash)).status).toBe(404);
    expect(await download(server, later.hash)).toEqual({
      status: 200,
      bytes: later.bytes,
    });

    await server.pauseClock(true);
    try {
      for (let day = 1; day <= 32; day++) {
        await server.advanceClock(DAY);
        const thinned = await ownerOf(server).runBackup();
        expect(thinned.status, JSON.stringify(thinned.error)).toBe(200);
      }
      const backups = await bucket.backupKeys();
      expect(backups).not.toContain(earlyKey);
      expect(backups).toContain(unrecordedKey);
      await purgeOrphans(server, signal);
      expect((await download(server, later.hash)).status).toBe(200);
    } finally {
      await server.pauseClock(false);
    }

    const fresh = await boot("bucket-image-fresh", store);
    const restored = await ownerOf(fresh).restoreBackup(
      id,
      unrecorded.data.backup.name,
    );
    expect(restored.status, JSON.stringify(restored.error)).toBe(200);
    expect(restored.data.blobs_missing).toEqual([]);
    expect(await download(fresh, later.hash)).toEqual({
      status: 200,
      bytes: later.bytes,
    });
  });
});
