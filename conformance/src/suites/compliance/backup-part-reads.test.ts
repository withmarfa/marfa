import {
  CompleteMultipartUploadCommand,
  CreateMultipartUploadCommand,
  S3Client,
  UploadPartCommand,
} from "@aws-sdk/client-s3";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import {
  backupConcerns,
  backupInBucket,
  bucketAt,
  healthDetail,
  instanceIdOf,
  ownerOf,
  partName,
  sha256Of,
} from "../../utils/backups.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import {
  objectStoreProxy,
  type ObjectStoreProxy,
  type ReadFault,
} from "../../utils/object-store-proxy.js";
import { clientsFor, ownObjectStore } from "../../utils/own-blob-server.js";

const DAY_MS = 24 * 3_600_000;

interface Arranged {
  server: FreshServer;
  /** A part only the first backup names, and one both backups name. */
  older: string;
  shared: { name: string; size: number };
  keys: { older: string; shared: string };
  stored(name: string): Promise<Uint8Array>;
  /** Writes the object `key` again under a new ETag. */
  rewrite(key: string): Promise<void>;
}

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

/** The same bytes as a multipart upload: a new ETag, so the next backup reads them. */
async function rewritten(key: string, body: Uint8Array): Promise<void> {
  const client = new S3Client({
    region: process.env.MARFA_OBJECT_STORE_REGION!,
    endpoint: process.env.MARFA_OBJECT_STORE_ENDPOINT!,
    forcePathStyle: true,
    credentials: {
      accessKeyId: process.env.MARFA_OBJECT_STORE_ACCESS_KEY_ID!,
      secretAccessKey: process.env.MARFA_OBJECT_STORE_SECRET_ACCESS_KEY!,
    },
  });
  const object = { Bucket: process.env.MARFA_OBJECT_STORE_BUCKET!, Key: key };
  const begun = await client.send(new CreateMultipartUploadCommand(object));
  const part = await client.send(
    new UploadPartCommand({
      ...object,
      UploadId: begun.UploadId,
      PartNumber: 1,
      Body: body,
    }),
  );
  await client.send(
    new CompleteMultipartUploadCommand({
      ...object,
      UploadId: begun.UploadId,
      MultipartUpload: { Parts: [{ PartNumber: 1, ETag: part.ETag }] },
    }),
  );
}

/** Two backups a day apart: a part only the first names, and one both name. */
async function twoBackups(): Promise<Arranged> {
  proxy.pass();
  const store = ownObjectStore();
  const server = await bootFreshServer("backup-part-reads", {
    ...store,
    MARFA_OBJECT_STORE_ENDPOINT: proxy.endpoint,
    MARFA_BACKUP_INTERVAL_SECONDS: "0",
    MARFA_TEST_TUNING: "blob_read_idle_ms=2000",
  });
  servers.push(server);
  const bucket = bucketAt(store.MARFA_OBJECT_STORE_PREFIX!);
  const instance = await instanceIdOf(server);
  const backedUp = async (title: string) => {
    const created = await clientsFor(server).working.createItem({
      type: "core.note",
      properties: { title, body: title },
    });
    expect(created.status, JSON.stringify(created.error)).toBe(201);
    const run = await ownerOf(server).runBackup();
    expect(run.status, JSON.stringify(run.error)).toBe(200);
    const { manifest } = await backupInBucket(
      bucket,
      instance,
      run.data.backup.name,
    );
    return manifest.parts;
  };
  const first = await backedUp("before the first backup");
  await server.advanceClock(DAY_MS);
  const second = await backedUp("before the second backup");

  const secondNames = new Set(second.map(partName));
  const older = first.find(
    (part) =>
      part.entry === "items.ndjson.gz" && !secondNames.has(partName(part)),
  )!;
  const shared = first.find((part) => secondNames.has(partName(part)))!;
  const keyOf = (name: string) =>
    `${bucket.prefix}/backup-parts/${instance}/${name}`;
  const keys = {
    older: keyOf(partName(older)),
    shared: keyOf(partName(shared)),
  };
  return {
    server,
    older: partName(older),
    shared: { name: partName(shared), size: shared.size_bytes },
    keys,
    stored: (name) => bucket.get(keyOf(name)),
    rewrite: async (key) => rewritten(key, await bucket.get(key)),
  };
}

/** Two backups, then two of their parts written again under new ETags. */
async function arranged(): Promise<Arranged> {
  const two = await twoBackups();
  for (const key of [two.keys.older, two.keys.shared]) await two.rewrite(key);
  return two;
}

/** The requests of `method` for the object `key` since `since`. */
function sentFor(method: string, key: string, since: number): number {
  return proxy
    .requests()
    .slice(since)
    .filter((request) => request.method === method)
    .filter((request) => request.path.endsWith(key)).length;
}

/** Takes a backup and answers the bytes it sent. */
async function sent(server: FreshServer): Promise<number> {
  const run = await ownerOf(server).runBackup();
  expect(run.status, JSON.stringify(run.error)).toBe(200);
  return run.data.sent_bytes;
}

/** The reads of either part the proxy failed since `since`. */
function failedReads(keys: Arranged["keys"], since: number): string[] {
  return proxy
    .requests()
    .slice(since)
    .filter((request) => request.failed)
    .map((request) => request.path)
    .filter((path) => [keys.older, keys.shared].some((k) => path.endsWith(k)));
}

describe("a backup run whose read of a part the object store will not give", () => {
  it(
    "completes the backup where the read answers InvalidObjectState, stores again the part the backup names, and says in health and attention that a part is damaged",
    async () => {
      const { server, older, shared, keys, stored } = await arranged();
      expect((await healthDetail(server)).backups.damaged_parts).toBe(0);
      proxy.failReads([keys.older, keys.shared], {
        status: 403,
        code: "InvalidObjectState",
      });
      const since = proxy.requests().length;

      const run = await ownerOf(server).runBackup();
      expect(run.status, JSON.stringify(run.error)).toBe(200);
      expect(run.data.outcome).toBe("put");
      expect(failedReads(keys, since).some((p) => p.endsWith(older))).toBe(
        true,
      );
      expect(
        failedReads(keys, since).some((p) => p.endsWith(shared.name)),
      ).toBe(true);
      // This backup does not name the older part.
      expect(run.data.sent_bytes).toBe(shared.size);
      const puts = proxy
        .requests()
        .slice(since)
        .filter((request) => request.method === "PUT")
        .map((request) => request.path);
      expect(puts.some((path) => path.endsWith(keys.shared))).toBe(true);
      expect(puts.some((path) => path.endsWith(keys.older))).toBe(false);
      expect(`${sha256Of(await stored(shared.name))}.ndjson.gz`).toBe(
        shared.name,
      );
      expect((await healthDetail(server)).backups).toMatchObject({
        status: "failing",
        damaged_parts: 1,
      });
      expect(
        (await backupConcerns(server)).map((entry) => entry.reference),
      ).toContain("parts_damaged");
    },
    FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "answers 503 blob_store_unavailable and counts no part damaged where the read answers AccessDenied or SlowDown or does not answer, and backs up once it answers",
    async () => {
      const { server, keys } = await arranged();
      const faults: [string, ReadFault][] = [
        ["AccessDenied", { status: 403, code: "AccessDenied" }],
        ["SlowDown", { status: 503, code: "SlowDown" }],
        ["no answer", "silent"],
      ];
      for (const [said, fault] of faults) {
        proxy.failReads([keys.older, keys.shared], fault);
        const since = proxy.requests().length;
        const run = await ownerOf(server).runBackup();
        expect(run.status, `${said}: ${JSON.stringify(run.data)}`).toBe(503);
        expect(run.error?.error.code, said).toBe("blob_store_unavailable");
        expect(failedReads(keys, since).length, said).toBeGreaterThan(0);
        expect((await healthDetail(server)).backups.damaged_parts, said).toBe(
          0,
        );
        expect(
          (await backupConcerns(server)).map((entry) => entry.reference),
          said,
        ).not.toContain("parts_damaged");
      }

      // The witness: with the reads answered, the same run completes.
      proxy.pass();
      const run = await ownerOf(server).runBackup();
      expect(run.status, JSON.stringify(run.error)).toBe(200);
      expect(run.data.sent_bytes).toBe(0);
      expect((await healthDetail(server)).backups.damaged_parts).toBe(0);
    },
    FRESH_SERVER_TIMEOUT_MS,
  );
});

describe("a backup run that finds a part its object store keeps archived", () => {
  it(
    "stores again the part listed as DEEP_ARCHIVE that it names, reads neither it nor the one listed as GLACIER, and counts that one damaged in health and attention",
    async () => {
      const { server, older, shared, keys, stored } = await twoBackups();
      // The witness: listed as the store lists them, nothing is sent or damaged.
      expect(await sent(server)).toBe(0);
      expect((await healthDetail(server)).backups.damaged_parts).toBe(0);
      proxy.storageClass(keys.older, "GLACIER");
      proxy.storageClass(keys.shared, "DEEP_ARCHIVE");
      const since = proxy.requests().length;

      expect(await sent(server)).toBe(shared.size);
      expect(sentFor("GET", keys.older, since)).toBe(0);
      expect(sentFor("GET", keys.shared, since)).toBe(0);
      expect(sentFor("PUT", keys.shared, since)).toBe(1);
      expect(sentFor("PUT", keys.older, since)).toBe(0);
      expect(`${sha256Of(await stored(shared.name))}.ndjson.gz`).toBe(
        shared.name,
      );
      expect(older).not.toBe(shared.name);
      expect((await healthDetail(server)).backups).toMatchObject({
        status: "failing",
        damaged_parts: 1,
      });
      expect(
        (await backupConcerns(server)).map((entry) => entry.reference),
      ).toContain("parts_damaged");
    },
    FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "takes a part in Intelligent-Tiering as held until its HEAD answers an archive tier, and a part in a class that reads at once or in one it does not know as held",
    async () => {
      const { server, shared, keys } = await twoBackups();
      for (const named of [
        "INTELLIGENT_TIERING",
        "STANDARD_IA",
        "ONEZONE_IA",
        "GLACIER_IR",
        "A_CLASS_NOT_YET_NAMED",
      ]) {
        proxy.storageClass(keys.shared, named);
        expect(await sent(server), named).toBe(0);
        expect((await healthDetail(server)).backups.damaged_parts, named).toBe(
          0,
        );
      }
      for (const tier of ["ARCHIVE_ACCESS", "DEEP_ARCHIVE_ACCESS"]) {
        // The backup that stored the part again left it in the class a write takes.
        proxy.storageClass(keys.shared, "INTELLIGENT_TIERING");
        proxy.archiveTier(keys.shared, tier);
        const since = proxy.requests().length;
        expect(await sent(server), tier).toBe(shared.size);
        expect(sentFor("HEAD", keys.shared, since), tier).toBeGreaterThan(0);
        expect(sentFor("GET", keys.shared, since), tier).toBe(0);
      }
    },
    FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "answers 503 blob_store_unavailable and counts no part damaged where the HEAD of an Intelligent-Tiering part is refused or does not answer, and backs up once it answers",
    async () => {
      const { server, keys } = await twoBackups();
      await server.setFault("store-check-deadline=2000");
      proxy.storageClass(keys.shared, "INTELLIGENT_TIERING");
      const faults: [string, ReadFault][] = [
        ["AccessDenied", { status: 403, code: "AccessDenied" }],
        ["SlowDown", { status: 503, code: "SlowDown" }],
        ["no answer", "silent"],
      ];
      for (const [said, fault] of faults) {
        proxy.failHeads([keys.shared], fault);
        const since = proxy.requests().length;
        const run = await ownerOf(server).runBackup();
        expect(run.status, `${said}: ${JSON.stringify(run.data)}`).toBe(503);
        expect(run.error?.error.code, said).toBe("blob_store_unavailable");
        expect(sentFor("HEAD", keys.shared, since), said).toBeGreaterThan(0);
        expect(sentFor("PUT", keys.shared, since), said).toBe(0);
        expect((await healthDetail(server)).backups.damaged_parts, said).toBe(
          0,
        );
      }

      // The witness: with the HEAD answered, the same run completes.
      proxy.pass();
      proxy.storageClass(keys.shared, "INTELLIGENT_TIERING");
      expect(await sent(server)).toBe(0);
    },
    FRESH_SERVER_TIMEOUT_MS,
  );
});
