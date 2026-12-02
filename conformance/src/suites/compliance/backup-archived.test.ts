import { afterAll, beforeAll, describe, expect, it } from "vitest";
import {
  backupConcerns,
  backupInBucket,
  bucketAt,
  healthDetail,
  instanceIdOf,
  ownerOf,
  partName,
} from "../../utils/backups.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import {
  objectStoreProxy,
  type ObjectStoreProxy,
} from "../../utils/object-store-proxy.js";
import {
  bytesOf,
  clientsFor,
  ownObjectStore,
  replicateUntilCaughtUp,
  runJob,
} from "../../utils/own-blob-server.js";

/**
 * An object store that keeps an object archived answers a `HEAD` of it with its size and
 * names its class, and answers a `GET` with the error code `InvalidObjectState`. The proxy
 * answers so for the objects a case archives.
 */
const DAY_MS = 24 * 3_600_000;
const YEAR_SECONDS = "31536000";
const ARCHIVED = { status: 403, code: "InvalidObjectState" };

let proxy: ObjectStoreProxy;
const servers: FreshServer[] = [];

beforeAll(async () => {
  ownObjectStore();
  proxy = await objectStoreProxy(process.env.MARFA_OBJECT_STORE_ENDPOINT!);
});

afterAll(async () => {
  for (const server of servers) await server.stop();
  await proxy?.close();
}, FRESH_SERVER_TIMEOUT_MS);

/** A server on the object store `store` names, reached through the proxy. */
async function booted(
  name: string,
  store: Record<string, string>,
  interval = "0",
): Promise<FreshServer> {
  const server = await bootFreshServer(name, {
    ...store,
    MARFA_OBJECT_STORE_ENDPOINT: proxy.endpoint,
    MARFA_BACKUP_INTERVAL_SECONDS: interval,
  });
  servers.push(server);
  return server;
}

function archive(key: string): void {
  proxy.storageClass(key, "GLACIER");
  proxy.failReads([key], ARCHIVED);
}

function restored(key: string): void {
  proxy.storageClass(key, "STANDARD");
  proxy.pass();
}

describe("an object store that keeps an object archived", () => {
  it(
    "checks the parts the readable backups name while a manifest is archived, deletes no part, and names the archived backup in health and attention until it reads again",
    async () => {
      proxy.pass();
      const own = ownObjectStore();
      const bucket = bucketAt(own.MARFA_OBJECT_STORE_PREFIX!);
      const server = await booted("backup-archived-manifest", own);
      const id = await instanceIdOf(server);
      const { working } = clientsFor(server);
      const taken = async (title: string) => {
        const created = await working.createItem({
          type: "core.note",
          properties: { title, body: title },
        });
        expect(created.status, JSON.stringify(created.error)).toBe(201);
        const run = await ownerOf(server).runBackup();
        expect(run.status, JSON.stringify(run.error)).toBe(200);
        const name = run.data.backup.name;
        const { manifest } = await backupInBucket(bucket, id, name);
        await server.advanceClock(DAY_MS);
        return { name, parts: manifest.parts };
      };
      const first = await taken("the first backup");
      const second = await taken("the second backup");
      const heldBySecond = new Set(second.parts.map(partName));
      const onlyFirst = first.parts
        .filter((part) => !heldBySecond.has(partName(part)))
        .map(partName);
      const items = second.parts.find(
        (part) => part.entry === "items.ndjson.gz",
      )!;
      const partKey = (name: string) =>
        `${bucket.prefix}/backup-parts/${id}/${name}`;
      const manifestKey = `${bucket.prefix}/backups/${id}/${first.name}`;
      expect(onlyFirst.length).toBeGreaterThan(0);
      proxy.storageClass(partKey(partName(items)), "GLACIER");
      archive(manifestKey);
      proxy.failReads([manifestKey, partKey(partName(items))], ARCHIVED);
      const third = await working.createItem({
        type: "core.note",
        properties: { title: "before the third backup" },
      });
      expect(third.status, JSON.stringify(third.error)).toBe(201);

      const run = await ownerOf(server).runBackup();
      expect(run.status, JSON.stringify(run.error)).toBe(200);

      const detail = await healthDetail(server);
      expect(detail.backups).toMatchObject({
        status: "failing",
        damaged_parts: 1,
        archived_backups: [first.name],
      });
      const references = (await backupConcerns(server)).map(
        (concern) => concern.reference,
      );
      expect(references).toContain("manifests_archived");
      const kept = await bucket.partKeys(id);
      for (const name of onlyFirst) expect(kept).toContain(partKey(name));

      restored(manifestKey);
      proxy.storageClass(partKey(partName(items)), "GLACIER");
      proxy.restoreFromArchive(partKey(partName(items)));
      await server.advanceClock(DAY_MS);
      const created = await working.createItem({
        type: "core.note",
        properties: { title: "after the manifest was restored" },
      });
      expect(created.status, JSON.stringify(created.error)).toBe(201);
      const again = await ownerOf(server).runBackup();
      expect(again.status, JSON.stringify(again.error)).toBe(200);
      expect((await healthDetail(server)).backups).toMatchObject({
        archived_backups: [],
      });
      expect(
        (await backupConcerns(server)).map((concern) => concern.reference),
      ).not.toContain("manifests_archived");
    },
    FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "reports a file copy it keeps archived in health and attention without striking it, refuses a restore that needs it and says it is archived, and counts it intact once it reads at once",
    async () => {
      proxy.pass();
      const own = ownObjectStore();
      const bucket = bucketAt(own.MARFA_OBJECT_STORE_PREFIX!);
      const server = await booted("backup-archived-copy", own, YEAR_SECONDS);
      const { operator, working } = clientsFor(server);
      const id = await instanceIdOf(server);
      const uploaded = await working.uploadBlob(
        bytesOf("a file whose copy the store archives", 4096),
        "text/plain",
      );
      expect(uploaded.status, JSON.stringify(uploaded.error)).toBe(201);
      const hash = uploaded.data.hash;
      const file = await working.createItem({
        type: "core.file",
        properties: { blob_ref: hash, mime_type: "text/plain" },
      });
      expect(file.status, JSON.stringify(file.error)).toBe(201);
      await replicateUntilCaughtUp(operator, "the file's copy in the bucket");
      const run = await ownerOf(server).runBackup();
      expect(run.status, JSON.stringify(run.error)).toBe(200);
      const name = run.data.backup.name;
      const object = (await bucket.keys()).find(
        (key) => key.includes("/blobs/") && key.includes(hash.slice(7)),
      )!;
      expect(object, "the file's object in the bucket").toBeTruthy();
      archive(object);

      const checked = await runJob<{ struck: number }>(
        operator,
        "blob-integrity",
      );
      expect(checked.result.struck).toBe(0);
      expect(await bucket.keys()).toContain(object);
      expect((await healthDetail(server)).backups).toMatchObject({
        status: "failing",
        archived_files: 1,
      });
      expect(
        (await backupConcerns(server)).map((concern) => concern.reference),
      ).toContain("files_archived");

      const restorer = await booted("backup-archived-restore", own);
      const refused = await ownerOf(restorer).restoreBackup(id, name);
      expect(refused.status, JSON.stringify(refused.data)).toBe(409);
      expect(refused.error?.error.code).toBe("backup_files_missing");
      expect(refused.error?.error.details).toMatchObject({
        archived_blobs: [hash],
      });
      expect(refused.error?.error.message).toContain("archived");

      proxy.restoreFromArchive(object);
      const again = await runJob<{ verified: number }>(
        operator,
        "blob-integrity",
      );
      expect(again.result.verified).toBeGreaterThan(0);
      expect((await healthDetail(server)).backups).toMatchObject({
        status: "ok",
        archived_files: 0,
      });
      const done = await ownerOf(restorer).restoreBackup(id, name);
      expect(done.status, JSON.stringify(done.error)).toBe(200);
    },
    FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "says the object store's marker is archived, and names it, where the marker is in an archived storage class",
    async () => {
      proxy.pass();
      const own = ownObjectStore();
      const first = await booted("backup-archived-marker", own);
      await first.stop();
      archive(`${own.MARFA_OBJECT_STORE_PREFIX}/blobs/.marfa-store`);

      const second = await booted("backup-archived-marker-again", own);
      const detail = await healthDetail(second);
      expect(detail.backups.status).toBe("failing");
      const said = String(detail.backups.store_error);
      expect(said).toContain("archived");
      expect(said).toContain(".marfa-store");
    },
    FRESH_SERVER_TIMEOUT_MS,
  );
});
