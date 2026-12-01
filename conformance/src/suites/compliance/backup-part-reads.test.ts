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

/**
 * A backup run whose read of a part the object store answers with an error.
 * The server reaches the run's store through a proxy of the fixture's own,
 * which answers that read as the case says and passes every other request on.
 */
const DAY_MS = 24 * 3_600_000;

interface Arranged {
  server: FreshServer;
  /** A part only the first backup names, and one both backups name. */
  older: string;
  shared: { name: string; size: number };
  keys: { older: string; shared: string };
  stored(name: string): Promise<Uint8Array>;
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

/**
 * Writes the object again with the same bytes as a multipart upload, which
 * gives it another ETag, so the next backup reads it.
 */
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

/** Two backups a day apart, then two of their parts written again under new ETags. */
async function arranged(): Promise<Arranged> {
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
  for (const key of [keys.older, keys.shared]) {
    await rewritten(key, await bucket.get(key));
  }
  return {
    server,
    older: partName(older),
    shared: { name: partName(shared), size: shared.size_bytes },
    keys,
    stored: (name) => bucket.get(keyOf(name)),
  };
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
      // The shared part is stored again, and the older one, which this backup
      // does not name, is not.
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

      // The witness: with the reads answered, the same run completes and finds
      // both parts whole.
      proxy.pass();
      const run = await ownerOf(server).runBackup();
      expect(run.status, JSON.stringify(run.error)).toBe(200);
      expect(run.data.sent_bytes).toBe(0);
      expect((await healthDetail(server)).backups.damaged_parts).toBe(0);
    },
    FRESH_SERVER_TIMEOUT_MS,
  );
});
