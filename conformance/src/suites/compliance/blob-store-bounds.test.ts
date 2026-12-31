import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { createHash, randomUUID } from "node:crypto";
import {
  DeleteObjectCommand,
  GetObjectCommand,
  HeadObjectCommand,
  ListObjectsV2Command,
  PutObjectCommand,
  S3Client,
} from "@aws-sdk/client-s3";
import type { MarfaClient } from "../../client/api.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
  stopFreshServers,
} from "../../utils/fresh-server.js";
import {
  bytesOf,
  clientsFor,
  leaveBacklog,
  ownObjectStore,
  pastInstant,
  replicationIdle,
  runJob,
  whenCopied,
} from "../../utils/own-blob-server.js";
import {
  attentionOf,
  backupConcerns,
  bucketAt,
  healthDetail,
  instanceIdOf,
  partName,
  sha256Of,
} from "../../utils/backups.js";
import { damageBlobs, diskHolds, loseBlobs } from "../../utils/store-faults.js";
import { getManagementClient } from "../../utils/setup.js";

// Own servers: a bound is a setting and the run's server has the defaults. The integrity job's first run on its own clock is a minute after boot, and these tests finish well inside it.
async function boot(
  label: string,
  settings: Record<string, string>,
): Promise<{
  server: FreshServer;
  operator: MarfaClient;
  working: MarfaClient;
}> {
  const server = await bootFreshServer(label, {
    ...ownObjectStore(),
    ...settings,
  });
  return { server, ...clientsFor(server) };
}

afterAll(stopFreshServers, FRESH_SERVER_TIMEOUT_MS);

function sha256(bytes: Uint8Array): string {
  return createHash("sha256").update(bytes).digest("hex");
}

async function objectStoreOf(operator: MarfaClient): Promise<{
  id: string;
  objects: S3Client;
  marker: string;
  keysOf: (hash: string) => Promise<string[]>;
}> {
  const s3 = (await operator.listBlobStores()).data.data.find(
    (store) => store.kind === "s3",
  )!;
  const prefix = s3.locator.slice(
    `s3://${process.env.MARFA_OBJECT_STORE_BUCKET!}/`.length,
  );
  const objects = new S3Client({
    region: process.env.MARFA_OBJECT_STORE_REGION!,
    endpoint: process.env.MARFA_OBJECT_STORE_ENDPOINT!,
    forcePathStyle: true,
    credentials: {
      accessKeyId: process.env.MARFA_OBJECT_STORE_ACCESS_KEY_ID!,
      secretAccessKey: process.env.MARFA_OBJECT_STORE_SECRET_ACCESS_KEY!,
    },
  });
  const keysOf = async (hash: string) => {
    const listed = await objects.send(
      new ListObjectsV2Command({
        Bucket: process.env.MARFA_OBJECT_STORE_BUCKET!,
        Prefix: `${prefix}/blobs/${hash.slice("sha256:".length)}`,
      }),
    );
    return (listed.Contents ?? []).map((object) => object.Key!).sort();
  };
  return { id: s3.id, objects, marker: `${prefix}/blobs/.marfa-store`, keysOf };
}

describe("a replication run that is bounded by count", () => {
  let operator: MarfaClient;
  let working: MarfaClient;

  beforeAll(async () => {
    ({ operator, working } = await boot("blob-store-count-bounds", {
      MARFA_TEST_TUNING: "blob_replicate_batch=2,blob_integrity_batch=1",
      MARFA_BLOB_CLEANUP_ENABLED: "false",
    }));
  }, FRESH_SERVER_TIMEOUT_MS);

  const sizes = [100, 200, 400];
  let hashes: string[] = [];

  it("copies at most the batch, answers what it did, and runs again on its own for the rest", async ({
    signal,
  }) => {
    hashes = await leaveBacklog(
      operator,
      working,
      sizes.map((size) => bytesOf(`blob of ${String(size)}`, size)),
      signal,
    );
    for (const hash of hashes) {
      expect((await operator.listBlobCopies(hash)).data.data).toHaveLength(1);
    }

    const run = await runJob(operator, "blob-replicate", signal);

    expect(run.result.copied).toBe(2);
    expect(run.result.remaining).toBe(1);
    expect([300, 500, 600]).toContain(run.result.bytes);

    await whenCopied(operator, hashes, signal);
  });

  it("checks no more copies than the batch in one run, least recently checked first and across the stores", async ({
    signal,
  }) => {
    const stores = (await operator.listBlobStores()).data.data;
    const order = [...hashes].sort().flatMap((hash) =>
      stores
        .map((store) => store.id)
        .sort()
        .map((store) => ({ hash, store })),
    );
    const sizeOf = new Map(
      hashes.map((hash, index) => [hash, sizes[index]!] as const),
    );
    const stamped = async () => {
      const found = new Map<string, string>();
      for (const hash of hashes) {
        for (const row of (await operator.listBlobCopies(hash)).data.data) {
          if (row.verified_at !== null) {
            found.set(`${hash} ${row.store_id}`, row.verified_at);
          }
        }
      }
      return found;
    };

    expect((await stamped()).size).toBe(0);
    for (const [index, copy] of order.entries()) {
      const run = await runJob(operator, "blob-integrity", signal);
      expect(run.result).toEqual({
        verified: 1,
        struck: 0,
        bytes: sizeOf.get(copy.hash),
        unreadable: 0,
        unreachable: 0,
      });
      const now = await stamped();
      expect([...now.keys()].sort(), `after run ${String(index + 1)}`).toEqual(
        order
          .slice(0, index + 1)
          .map((each) => `${each.hash} ${each.store}`)
          .sort(),
      );
    }

    for (const copy of order.slice(0, 2)) {
      const before = await stamped();
      const key = `${copy.hash} ${copy.store}`;
      await pastInstant(before.get(key)!);
      const run = await runJob(operator, "blob-integrity", signal);
      expect(run.result.verified).toBe(1);
      const after = await stamped();
      expect(after.get(key)! > before.get(key)!).toBe(true);
      for (const [other, stamp] of before) {
        if (other !== key) expect(after.get(other)).toBe(stamp);
      }
    }
  });

  it("leaves blob-orphans out of the listing and answers 404 for it when the sweep is switched off", async () => {
    // The witness: the run's own server, with the sweep on, lists it.
    const sharedNames = (
      await getManagementClient().listHousekeeping()
    ).data.data.map((row) => row.name);
    expect(sharedNames).toContain("blob-orphans");

    const names = (await operator.listHousekeeping()).data.data.map(
      (row) => row.name,
    );
    expect(names).toContain("blob-replicate");
    expect(names).toContain("blob-integrity");
    expect(names).not.toContain("blob-orphans");
    const run = await operator.runHousekeeping("blob-orphans");
    expect(run.status).toBe(404);
    expect(run.error?.error.code).toBe("housekeeping_job_not_found");
    const report = await operator.listBlobOrphans();
    expect(report.status).toBe(200);
    expect(report.data).toEqual({
      data: [],
      next_cursor: null,
      count: 0,
      size_bytes: 0,
      found_at: null,
    });
  });
});

describe("a replication run that is bounded by bytes", () => {
  let operator: MarfaClient;
  let working: MarfaClient;

  beforeAll(async () => {
    ({ operator, working } = await boot("blob-store-replication-bytes", {
      MARFA_TEST_TUNING: "blob_replicate_batch_bytes=200",
    }));
  }, FRESH_SERVER_TIMEOUT_MS);

  it("copies a blob larger than the bound when it is the run's first, and nothing more", async ({
    signal,
  }) => {
    const hashes = await leaveBacklog(
      operator,
      working,
      [bytesOf("a blob larger than the bound", 300)],
      signal,
    );
    const run = await runJob(operator, "blob-replicate", signal);
    expect(run.result).toEqual({ copied: 1, bytes: 300, remaining: 0 });
    await whenCopied(operator, hashes, signal);
  });

  it("stops before the blob that would push the copied bytes past the bound", async ({
    signal,
  }) => {
    const hashes = await leaveBacklog(
      operator,
      working,
      [
        bytesOf("the first of two at the bound", 100),
        bytesOf("the second of two at the bound", 100),
        new TextEncoder().encode("x"),
      ],
      signal,
    );

    const run = await runJob(operator, "blob-replicate", signal);

    expect(run.result).toEqual({ copied: 2, bytes: 200, remaining: 1 });
    await whenCopied(operator, hashes, signal);
  });
});

describe("an integrity run that is bounded by bytes", () => {
  let operator: MarfaClient;
  let working: MarfaClient;

  beforeAll(async () => {
    ({ operator, working } = await boot("blob-store-integrity-bytes", {
      MARFA_TEST_TUNING: "blob_integrity_batch_bytes=200",
    }));
  }, FRESH_SERVER_TIMEOUT_MS);

  async function uploadAndCopy(
    bytes: Uint8Array,
    signal: AbortSignal,
  ): Promise<string> {
    const upload = await working.uploadBlob(bytes, "text/plain");
    expect(upload.status, JSON.stringify(upload.error)).toBe(201);
    await whenCopied(operator, [upload.data.hash], signal);
    return upload.data.hash;
  }

  async function unverified(hash: string): Promise<number> {
    const rows = (await operator.listBlobCopies(hash)).data.data;
    return rows.filter((row) => row.verified_at === null).length;
  }

  it("checks a copy larger than the bound when it is the run's first, and nothing more", async ({
    signal,
  }) => {
    const big = await uploadAndCopy(
      bytesOf("a copy larger than the bound", 300),
      signal,
    );
    for (const left of [1, 0]) {
      const run = await runJob(operator, "blob-integrity", signal);
      expect(run.result).toEqual({
        verified: 1,
        struck: 0,
        bytes: 300,
        unreadable: 0,
        unreachable: 0,
      });
      expect(await unverified(big)).toBe(left);
    }
  });

  it("stops before the copy that would push the bytes read past the bound", async ({
    signal,
  }) => {
    const candidates = Array.from({ length: 94 }, (_, i) =>
      new TextEncoder().encode(String.fromCharCode(0x21 + i)),
    );
    let larger = bytesOf("two copies that read the bound exactly", 100);
    let smaller = candidates.find((each) => sha256(each) > sha256(larger));
    while (smaller === undefined) {
      larger = bytesOf("two copies that read the bound exactly", 100);
      smaller = candidates.find((each) => sha256(each) > sha256(larger));
    }
    const first = await uploadAndCopy(larger, signal);
    const second = await uploadAndCopy(smaller, signal);

    const bound = await runJob(operator, "blob-integrity", signal);
    expect(bound.result).toEqual({
      verified: 2,
      struck: 0,
      bytes: 200,
      unreadable: 0,
      unreachable: 0,
    });
    expect(await unverified(first)).toBe(0);
    expect(await unverified(second)).toBe(2);

    const rest = await runJob(operator, "blob-integrity", signal);
    expect(rest.result).toEqual({
      verified: 2,
      struck: 0,
      bytes: 2,
      unreadable: 0,
      unreachable: 0,
    });
    expect(await unverified(second)).toBe(0);
  });
});

describe("an integrity run while the disk store cannot be reached", () => {
  it(
    "checks the copies of a store that can answer when another cannot be reached",
    async ({ signal }) => {
      const { server, operator, working } = await boot(
        "blob-store-unreachable-others",
        { MARFA_TEST_TUNING: "blob_integrity_batch=9" },
      );
      const hashes: string[] = [];
      for (const label of ["one", "two", "three", "four", "five", "six"]) {
        const upload = await working.uploadBlob(
          bytesOf(`blob ${label} of six`, 100),
          "text/plain",
        );
        expect(upload.status, JSON.stringify(upload.error)).toBe(201);
        hashes.push(upload.data.hash);
      }
      await whenCopied(operator, hashes, signal);
      const stores = (await operator.listBlobStores()).data.data;
      const disk = stores.find((store) => store.kind === "disk")!;
      const s3 = stores.find((store) => store.kind === "s3")!;

      // The bucket has this long too, and no read of the held disk ends. The run has room for three tries of the disk and the bucket's six copies, and for none of the disk's other three.
      await server.setFault("store-check-deadline=5000");
      await server.setFault("hold:blob-read");
      try {
        const run = await runJob(operator, "blob-integrity", signal);
        expect(run.result).toEqual({
          verified: 6,
          struck: 0,
          bytes: 600,
          unreadable: 3,
          unreachable: 1,
        });
      } finally {
        await server.clearFault("hold:blob-read");
        await server.clearFault("store-check-deadline");
      }
      for (const hash of hashes) {
        const rows = (await operator.listBlobCopies(hash)).data.data;
        expect(rows.map((row) => row.store_id).sort()).toEqual(
          [disk.id, s3.id].sort(),
        );
        expect(
          rows.find((row) => row.store_id === s3.id)?.verified_at,
        ).not.toBe(null);
        expect(rows.find((row) => row.store_id === disk.id)?.verified_at).toBe(
          null,
        );
      }
    },
    FRESH_SERVER_TIMEOUT_MS,
  );
});

describe("a replication run over a copy that does not hash to its name", () => {
  it(
    "records no copy for bytes that do not hash to the blob's name",
    async ({ signal }) => {
      const { server, operator, working } = await boot(
        "blob-store-replicate-verifies",
        {},
      );
      const content = bytesOf("bytes the disk will lose", 120);
      const upload = await working.uploadBlob(content, "text/plain");
      expect(upload.status, JSON.stringify(upload.error)).toBe(201);
      const hash = upload.data.hash;
      await whenCopied(operator, [hash], signal);
      await replicationIdle(operator, signal);
      const stores = (await operator.listBlobStores()).data.data;
      const s3 = stores.find((store) => store.kind === "s3")!;
      const disk = stores.find((store) => store.kind === "disk")!;
      expect((await operator.deleteBlobCopy(hash, s3.id)).status).toBe(200);

      await damageBlobs(server, [hash]);
      const refused = await runJob(operator, "blob-replicate", signal);
      expect(refused.result.copied).toBe(0);
      expect(refused.result.bytes).toBe(0);
      expect(
        (await operator.listBlobCopies(hash)).data.data.map(
          (row) => row.store_id,
        ),
      ).toEqual([disk.id]);

      // The witness: the same run with the right bytes on the disk records
      // the object store's copy.
      await server.clearFault("damage:blob");
      const placed = await runJob(operator, "blob-replicate", signal);
      expect(placed.result).toEqual({ copied: 1, bytes: 120, remaining: 0 });
      expect(
        (await operator.listBlobCopies(hash)).data.data
          .map((row) => row.store_id)
          .sort(),
      ).toEqual([disk.id, s3.id].sort());
    },
    FRESH_SERVER_TIMEOUT_MS,
  );
});

describe("an integrity run over the object store's copies", () => {
  it(
    "strikes an object-store copy that is missing or not as long as the blob",
    async ({ signal }) => {
      const { operator, working } = await boot("blob-store-integrity-s3", {});
      const s3 = await objectStoreOf(operator);
      const { objects } = s3;
      const keyOf = async (hash: string) => {
        const keys = await s3.keysOf(hash);
        expect(keys).toHaveLength(1);
        return keys[0]!;
      };
      const size = 100;
      const blobs = {
        missing: bytesOf("an object that goes missing", size),
        shorter: bytesOf("an object replaced by fewer bytes", size),
        longer: bytesOf("an object replaced by more bytes", size),
        sameLength: bytesOf("an object replaced by other bytes", size),
        intact: bytesOf("an object left alone", size),
      };
      const hashes = {} as Record<keyof typeof blobs, string>;
      for (const [name, content] of Object.entries(blobs)) {
        const upload = await working.uploadBlob(content, "text/plain");
        expect(upload.status, JSON.stringify(upload.error)).toBe(201);
        hashes[name as keyof typeof blobs] = upload.data.hash;
      }
      await whenCopied(operator, Object.values(hashes), signal);
      await replicationIdle(operator, signal);

      await objects.send(
        new DeleteObjectCommand({
          Bucket: process.env.MARFA_OBJECT_STORE_BUCKET!,
          Key: await keyOf(hashes.missing),
        }),
      );
      for (const [name, bytes, metadata] of [
        ["shorter", new Uint8Array(size - 1).fill(0x41), {}],
        ["longer", new Uint8Array(size + 1).fill(0x41), {}],
        [
          "sameLength",
          new Uint8Array(size).fill(0x41),
          { "marfa-store": s3.id },
        ],
      ] as const) {
        await objects.send(
          new PutObjectCommand({
            Bucket: process.env.MARFA_OBJECT_STORE_BUCKET!,
            Key: await keyOf(hashes[name]),
            Body: bytes,
            Metadata: metadata,
          }),
        );
      }

      const run = await runJob(operator, "blob-integrity", signal);
      expect(run.result).toEqual({
        verified: 7,
        struck: 3,
        bytes: 10 * size,
        unreadable: 0,
        unreachable: 0,
      });

      const struck = async (hash: string) =>
        (
          await working.listAudit({
            action: "blob.copy_struck",
            resource_id: hash,
          })
        ).data.data;
      for (const name of ["missing", "shorter", "longer"] as const) {
        const rows = await struck(hashes[name]);
        expect(rows, name).toHaveLength(1);
        expect(rows[0]?.details, name).toMatchObject({
          kind: "s3",
          store_id: s3.id,
        });
      }

      // The witnesses: an intact copy is stamped, and so is one replaced by
      // other bytes of the same length, which the store was never asked to
      // hash.
      for (const name of ["intact", "sameLength"] as const) {
        expect(await struck(hashes[name]), name).toHaveLength(0);
        const copy = (await operator.listBlobCopies(hashes[name])).data.data
          .filter((row) => row.store_id === s3.id)
          .at(0);
        expect(copy?.verified_at, name).not.toBeNull();
      }
    },
    FRESH_SERVER_TIMEOUT_MS,
  );
});

describe("an integrity run over a blob's last copy, in the object store", () => {
  it(
    "keeps the object of an altered copy and names it in attention, and deletes it once an upload records the blob again",
    async ({ signal }) => {
      const server = await bootFreshServer(
        "blob-store-kept-object",
        ownObjectStore(),
      );
      const { operator, working } = clientsFor(server);
      const s3 = await objectStoreOf(operator);
      const fileConcerns = async () =>
        (await attentionOf(server)).filter(
          (concern) => concern.kind === "file",
        );
      const size = 100;
      const content = bytesOf("an object altered while it is the last", size);
      const upload = await working.uploadBlob(content, "text/plain");
      expect(upload.status, JSON.stringify(upload.error)).toBe(201);
      const hash = upload.data.hash;
      await whenCopied(operator, [hash], signal);
      await replicationIdle(operator, signal);
      const disk = (await operator.listBlobStores()).data.data.find(
        (store) => store.kind === "disk",
      )!;
      const dropped = await operator.deleteBlobCopy(hash, disk.id);
      expect(dropped.status, JSON.stringify(dropped.error)).toBe(200);
      const [kept] = await s3.keysOf(hash);
      expect(await s3.keysOf(hash)).toEqual([kept]);

      const altered = new Uint8Array(size - 1).fill(0x41);
      await s3.objects.send(
        new PutObjectCommand({
          Bucket: process.env.MARFA_OBJECT_STORE_BUCKET!,
          Key: kept,
          Body: altered,
        }),
      );
      const run = await runJob(operator, "blob-integrity", signal);
      expect(run.result).toMatchObject({ struck: 1, unreachable: 0 });
      expect((await operator.listBlobCopies(hash)).data.data).toEqual([]);
      expect(await s3.keysOf(hash)).toEqual([kept]);
      const read = await s3.objects.send(
        new GetObjectCommand({
          Bucket: process.env.MARFA_OBJECT_STORE_BUCKET!,
          Key: kept,
        }),
      );
      expect(await read.Body!.transformToByteArray()).toEqual(altered);
      const named = await fileConcerns();
      expect(named).toEqual([
        expect.objectContaining({
          reference: "damaged",
          title: "A file is damaged",
        }),
      ]);
      expect(named[0]!.description).toContain(
        `object ${kept!} in bucket ${process.env.MARFA_OBJECT_STORE_BUCKET!}, in store ${s3.id}, holds ${size - 1} bytes`,
      );

      const again = await working.uploadBlob(content, "text/plain");
      expect(again.status, JSON.stringify(again.error)).toBe(201);
      expect(await fileConcerns()).toEqual([]);
      await whenCopied(operator, [hash], signal);
      await replicationIdle(operator, signal);
      await runJob(operator, "blob-integrity", signal);
      const after = await s3.keysOf(hash);
      expect(after).toHaveLength(1);
      expect(after).not.toContain(kept);
      const fetched = await operator.downloadBlob(hash);
      expect(fetched.status, JSON.stringify(fetched.error)).toBe(200);
    },
    FRESH_SERVER_TIMEOUT_MS,
  );
});

describe("an integrity run over an altered object while a good copy stands", () => {
  it(
    "keeps the object of an altered copy beside a good one, names it not in attention, and deletes it once replication writes a new one",
    async ({ signal }) => {
      const server = await bootFreshServer(
        "blob-store-kept-beside-good",
        ownObjectStore(),
      );
      const { operator, working } = clientsFor(server);
      const s3 = await objectStoreOf(operator);
      const size = 100;
      const content = bytesOf("an object altered beside a good copy", size);
      const upload = await working.uploadBlob(content, "text/plain");
      expect(upload.status, JSON.stringify(upload.error)).toBe(201);
      const hash = upload.data.hash;
      await whenCopied(operator, [hash], signal);
      await replicationIdle(operator, signal);
      const [kept] = await s3.keysOf(hash);

      const altered = new Uint8Array(size - 1).fill(0x42);
      await s3.objects.send(
        new PutObjectCommand({
          Bucket: process.env.MARFA_OBJECT_STORE_BUCKET!,
          Key: kept,
          Body: altered,
        }),
      );
      const run = await runJob(operator, "blob-integrity", signal);
      expect(run.result).toMatchObject({ struck: 1, unreachable: 0 });
      // Replication may write the new object at once, so the kept one is looked for among them.
      expect(await s3.keysOf(hash)).toContain(kept);
      const read = await s3.objects.send(
        new GetObjectCommand({
          Bucket: process.env.MARFA_OBJECT_STORE_BUCKET!,
          Key: kept,
        }),
      );
      expect(await read.Body!.transformToByteArray()).toEqual(altered);
      // The witness is the test before: a kept object with no good copy is named.
      expect(
        (await attentionOf(server)).filter(
          (concern) => concern.kind === "file",
        ),
      ).toEqual([]);

      await whenCopied(operator, [hash], signal);
      await replicationIdle(operator, signal);
      await runJob(operator, "blob-integrity", signal);
      const after = await s3.keysOf(hash);
      expect(after).toHaveLength(1);
      expect(after).not.toContain(kept);
    },
    FRESH_SERVER_TIMEOUT_MS,
  );
});

describe("an object store's copies of one blob", () => {
  it(
    "writes each object-store copy of a blob to an object of its own",
    async ({ signal }) => {
      const { operator, working } = await boot("blob-store-object-per-write", {
        MARFA_BLOB_CLEANUP_ENABLED: "false",
      });
      const s3 = await objectStoreOf(operator);
      const upload = await working.uploadBlob(
        bytesOf("written to the object store twice", 100),
        "text/plain",
      );
      expect(upload.status, JSON.stringify(upload.error)).toBe(201);
      const hash = upload.data.hash;
      await whenCopied(operator, [hash], signal);
      await replicationIdle(operator, signal);
      const first = await s3.keysOf(hash);
      expect(first).toHaveLength(1);

      const dropped = await operator.deleteBlobCopy(hash, s3.id);
      expect(dropped.status, JSON.stringify(dropped.error)).toBe(200);
      expect(await s3.keysOf(hash)).toEqual([]);
      const run = await runJob(operator, "blob-replicate", signal);
      expect(run.result).toMatchObject({ copied: 1, remaining: 0 });

      const second = await s3.keysOf(hash);
      expect(second).toHaveLength(1);
      expect(second[0]).not.toBe(first[0]);
      const fetched = await operator.downloadBlob(hash);
      expect(fetched.status, JSON.stringify(fetched.error)).toBe(200);
    },
    FRESH_SERVER_TIMEOUT_MS,
  );
});

describe("an object store's answer for an object it did not write", () => {
  it(
    "names the store in each object and takes no answer for an object that does not name it",
    async ({ signal }) => {
      const { operator, working } = await boot("blob-store-object-writer", {
        MARFA_BLOB_CLEANUP_ENABLED: "false",
      });
      const s3 = await objectStoreOf(operator);
      const bucket = process.env.MARFA_OBJECT_STORE_BUCKET!;
      const disk = (await operator.listBlobStores()).data.data.find(
        (store) => store.kind === "disk",
      )!;
      const content = bytesOf("rewritten by hand with the same bytes", 100);
      const upload = await working.uploadBlob(content, "text/plain");
      expect(upload.status, JSON.stringify(upload.error)).toBe(201);
      const hash = upload.data.hash;
      await whenCopied(operator, [hash], signal);
      await replicationIdle(operator, signal);
      const [object] = await s3.keysOf(hash);
      const head = await s3.objects.send(
        new HeadObjectCommand({ Bucket: bucket, Key: object }),
      );
      expect(head.Metadata).toMatchObject({ "marfa-store": s3.id });
      const storesOf = async () =>
        (await operator.listBlobCopies(hash)).data.data
          .map((row) => row.store_id)
          .sort();

      const copyIn = async (store: string) =>
        (await operator.listBlobCopies(hash)).data.data.find(
          (row) => row.store_id === store,
        );
      const first = await runJob(operator, "blob-integrity", signal);
      expect(first.result).toMatchObject({ verified: 2, unreachable: 0 });
      const stamped = (await copyIn(s3.id))?.verified_at;
      expect(stamped).toEqual(expect.any(String));

      await s3.objects.send(
        new PutObjectCommand({ Bucket: bucket, Key: object, Body: content }),
      );
      const refused = await operator.deleteBlobCopy(hash, disk.id);
      expect(refused.status, JSON.stringify(refused.error)).toBe(409);
      expect(refused.error?.error.code).toBe("copies_below_minimum");
      const checked = await runJob(operator, "blob-integrity", signal);
      expect(checked.result).toMatchObject({
        verified: 1,
        struck: 0,
        unreachable: 1,
      });
      expect(await storesOf()).toEqual([disk.id, s3.id].sort());
      expect((await copyIn(s3.id))?.verified_at).toBe(stamped);
      expect(await s3.keysOf(hash)).toEqual([object]);

      // The witness: the object named for the store again is stamped, and
      // confirms the same drop.
      await s3.objects.send(
        new PutObjectCommand({
          Bucket: bucket,
          Key: object,
          Body: content,
          Metadata: { "marfa-store": s3.id },
        }),
      );
      const again = await runJob(operator, "blob-integrity", signal);
      expect(again.result).toMatchObject({
        verified: 2,
        struck: 0,
        unreachable: 0,
      });
      expect((await copyIn(s3.id))?.verified_at).not.toBe(stamped);
      const dropped = await operator.deleteBlobCopy(hash, disk.id);
      expect(dropped.status, JSON.stringify(dropped.error)).toBe(200);
      expect(await storesOf()).toEqual([s3.id]);
    },
    FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "strikes an object altered at the blob's length when an archive export reads it again without the store's name, and keeps its bytes",
    async ({ signal }) => {
      const { server, operator, working } = await boot(
        "blob-store-export-unnamed",
        { MARFA_BLOB_CLEANUP_ENABLED: "false" },
      );
      const s3 = await objectStoreOf(operator);
      const bucket = process.env.MARFA_OBJECT_STORE_BUCKET!;
      const size = 100;
      const content = bytesOf("an object altered and then unnamed", size);
      const upload = await working.uploadBlob(content, "text/plain");
      expect(upload.status, JSON.stringify(upload.error)).toBe(201);
      const hash = upload.data.hash;
      const note = await working.createItem({
        type: "core.note",
        properties: { body: `![bytes](${hash})` },
      });
      expect(note.status, JSON.stringify(note.error)).toBe(201);
      await whenCopied(operator, [hash], signal);
      await replicationIdle(operator, signal);
      const [object] = await s3.keysOf(hash);
      const storesOf = async () =>
        (await operator.listBlobCopies(hash)).data.data.map(
          (row) => row.store_id,
        );
      expect(await storesOf()).toContain(s3.id);

      const altered = content.slice();
      altered[0] = altered[0]! ^ 0xff;
      await s3.objects.send(
        new PutObjectCommand({
          Bucket: bucket,
          Key: object,
          Body: altered,
          Metadata: { "marfa-store": s3.id },
        }),
      );
      // The disk file answers missing, so the export reads the object.
      await loseBlobs(server, [hash]);
      // The export waits before it reads the object again, and meanwhile the
      // object loses its metadata, as it does behind a store that drops it.
      await server.setFault("hold:blob-read=2");
      const sent = fetch(`${server.apiUrl}/export?format=archive`, {
        headers: { Authorization: `Bearer ${server.workingKey}` },
      });
      await server.waitForHold("hold:blob-read", signal);
      await s3.objects.send(
        new PutObjectCommand({ Bucket: bucket, Key: object, Body: altered }),
      );
      await server.clearFault("hold:blob-read");
      const res = await sent;
      expect(res.status).toBe(200);
      await expect(res.arrayBuffer()).rejects.toThrow();

      expect(await storesOf()).not.toContain(s3.id);
      expect(await s3.keysOf(hash)).toEqual([object]);
      const kept = await s3.objects.send(
        new GetObjectCommand({ Bucket: bucket, Key: object }),
      );
      expect(await kept.Body!.transformToByteArray()).toEqual(altered);
    },
    FRESH_SERVER_TIMEOUT_MS,
  );
});

describe("bytes whose deletion waits", () => {
  it(
    "keeps whole bytes whose deletion waits when the bucket lost their other copy, whether or not it lost the store's marker too",
    async ({ signal }) => {
      const { server, operator, working } = await boot(
        "blob-store-last-bytes",
        {},
      );
      const s3 = await objectStoreOf(operator);
      const Bucket = process.env.MARFA_OBJECT_STORE_BUCKET!;
      const disk = (await operator.listBlobStores()).data.data.find(
        (store) => store.kind === "disk",
      )!;
      const dropped = async (words: string) => {
        const upload = await working.uploadBlob(
          bytesOf(words, 100),
          "text/plain",
        );
        expect(upload.status, JSON.stringify(upload.error)).toBe(201);
        const hash = upload.data.hash;
        await whenCopied(operator, [hash], signal);
        await replicationIdle(operator, signal);
        await server.setFault("fail:blob-delete");
        expect((await operator.deleteBlobCopy(hash, disk.id)).status).toBe(200);
        expect(await diskHolds(server.controlSocket, hash)).toBe(true);
        await server.clearFault("fail:blob-delete");
        return hash;
      };
      const lost = async (hash: string) => {
        for (const Key of await s3.keysOf(hash)) {
          await s3.objects.send(new DeleteObjectCommand({ Bucket, Key }));
        }
      };

      // The witness: a run deletes the bytes of a file the bucket still holds.
      const held = await dropped("still in the bucket");
      await runJob(operator, "blob-integrity", signal);
      expect(await diskHolds(server.controlSocket, held)).toBe(false);

      const alone = await dropped("gone from the bucket");
      await lost(alone);
      await runJob(operator, "blob-replicate", signal, "either");
      await runJob(operator, "blob-integrity", signal);
      expect((await operator.downloadBlob(alone)).status).toBe(200);

      const unmarked = await dropped("gone with the marker");
      await lost(unmarked);
      await s3.objects.send(
        new DeleteObjectCommand({ Bucket, Key: s3.marker }),
      );
      await runJob(operator, "blob-replicate", signal, "either");
      await runJob(operator, "blob-integrity", signal);
      expect((await operator.downloadBlob(unmarked)).status).toBe(200);
    },
    FRESH_SERVER_TIMEOUT_MS,
  );
});

describe("an object store that answers with another store's marker", () => {
  it(
    "changes no copy on the answers of an object store that holds another store's marker",
    async ({ signal }) => {
      const { operator, working } = await boot("blob-store-not-itself", {
        MARFA_BLOB_CLEANUP_ENABLED: "false",
      });
      const s3 = await objectStoreOf(operator);
      const bucket = process.env.MARFA_OBJECT_STORE_BUCKET!;
      const disk = (await operator.listBlobStores()).data.data.find(
        (store) => store.kind === "disk",
      )!;
      const kept = await working.uploadBlob(
        bytesOf("copied before the endpoint changed", 100),
        "text/plain",
      );
      expect(kept.status, JSON.stringify(kept.error)).toBe(201);
      const first = kept.data.hash;
      await whenCopied(operator, [first], signal);
      await replicationIdle(operator, signal);
      const [object] = await s3.keysOf(first);
      const marker = await (
        await s3.objects.send(
          new GetObjectCommand({ Bucket: bucket, Key: s3.marker }),
        )
      ).Body!.transformToByteArray();
      const storesOf = async (hash: string) =>
        (await operator.listBlobCopies(hash)).data.data
          .map((row) => row.store_id)
          .sort();
      const both = [disk.id, s3.id].sort();

      await s3.objects.send(
        new PutObjectCommand({
          Bucket: bucket,
          Key: s3.marker,
          Body: randomUUID(),
        }),
      );
      const later = await working.uploadBlob(
        bytesOf("uploaded after the endpoint changed", 100),
        "text/plain",
      );
      expect(later.status, JSON.stringify(later.error)).toBe(201);
      const second = later.data.hash;
      await replicationIdle(operator, signal);
      const copied = await runJob(operator, "blob-replicate", signal, "failed");
      expect(copied.result).toMatchObject({ copied: 0, remaining: 1 });
      expect(await storesOf(second)).toEqual([disk.id]);

      const refused = await operator.deleteBlobCopy(first, disk.id);
      expect(refused.status, JSON.stringify(refused.error)).toBe(409);
      expect(refused.error?.error.code).toBe("copies_below_minimum");
      const stamped = await runJob(operator, "blob-integrity", signal);
      expect(stamped.result).toMatchObject({ verified: 2, unreachable: 1 });
      const copy = (await operator.listBlobCopies(first)).data.data.find(
        (row) => row.store_id === s3.id,
      );
      expect(copy?.verified_at).toBeNull();

      await s3.objects.send(
        new DeleteObjectCommand({ Bucket: bucket, Key: object }),
      );
      const checked = await runJob(operator, "blob-integrity", signal);
      expect(checked.result).toMatchObject({ struck: 0, unreachable: 1 });
      expect(await storesOf(first)).toEqual(both);

      // The witness: the store's own marker back, the same runs change the
      // copy record.
      await s3.objects.send(
        new PutObjectCommand({ Bucket: bucket, Key: s3.marker, Body: marker }),
      );
      const struck = await runJob(operator, "blob-integrity", signal);
      expect(struck.result).toMatchObject({ struck: 1, unreachable: 0 });
      expect(await storesOf(first)).toEqual([disk.id]);
      const replicated = await runJob(operator, "blob-replicate", signal);
      expect(replicated.result).toMatchObject({ copied: 2, remaining: 0 });
      expect(await storesOf(first)).toEqual(both);
      expect(await storesOf(second)).toEqual(both);
      const dropped = await operator.deleteBlobCopy(first, disk.id);
      expect(dropped.status, JSON.stringify(dropped.error)).toBe(200);
      expect(await storesOf(first)).toEqual([s3.id]);
    },
    FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "says in health, attention and the store list that the bucket lost the store's marker, purges nothing, still puts a backup, and clears once the marker is back",
    async ({ signal }) => {
      const { server, operator, working } = await boot("blob-store-unmarked", {
        MARFA_BLOB_CLEANUP_GRACE_SECONDS: "0",
      });
      const s3 = await objectStoreOf(operator);
      const Bucket = process.env.MARFA_OBJECT_STORE_BUCKET!;
      const marked = { Bucket, Key: s3.marker };
      const upload = await working.uploadBlob(
        bytesOf("nothing names this file", 100),
        "text/plain",
      );
      expect(upload.status, JSON.stringify(upload.error)).toBe(201);
      await whenCopied(operator, [upload.data.hash], signal);
      await runJob(operator, "blob-orphans", signal);
      const said = async () => ({
        health: (await healthDetail(server)).backups,
        attention: (await backupConcerns(server)).filter(
          (concern) => concern.reference === "store",
        ),
        listed: (await operator.listBlobStores()).data.data.find(
          (store) => store.id === s3.id,
        )!.error,
      });
      const quiet = { attention: [], listed: null };
      expect(await said()).toMatchObject(quiet);

      const marker = await (
        await s3.objects.send(new GetObjectCommand(marked))
      ).Body!.transformToByteArray();
      await s3.objects.send(new DeleteObjectCommand(marked));
      const checked = await runJob(operator, "blob-integrity", signal);
      expect(checked.result).toMatchObject({ struck: 0, unreachable: 1 });
      const told = await said();
      expect(told.health.status).toBe("failing");
      expect(told.health.store_error).toContain(
        "does not hold this store's marker",
      );
      expect(told.listed).toBe(told.health.store_error);
      expect(told.attention).toEqual([
        expect.objectContaining({
          title: "The object store is not the one the server keeps copies in",
          settings: [
            "object_store_bucket",
            "object_store_endpoint",
            "object_store_access_key_id",
            "object_store_secret_access_key",
          ],
        }),
      ]);
      const swept = await runJob(operator, "blob-orphans", signal);
      expect(swept.result).toMatchObject({ purged: 0 });
      const backup = await operator.runBackup();
      expect(backup.status, JSON.stringify(backup.error)).toBe(200);
      expect((await said()).health.status).toBe("failing");

      await s3.objects.send(new PutObjectCommand({ ...marked, Body: marker }));
      const back = await runJob(operator, "blob-integrity", signal);
      expect(back.result).toMatchObject({ verified: 2, unreachable: 0 });
      const cleared = await said();
      expect(cleared).toMatchObject(quiet);
      expect(cleared.health.store_error).toBeNull();
      const purged = await runJob(operator, "blob-orphans", signal);
      expect(purged.result).toMatchObject({ purged: 1 });
    },
    FRESH_SERVER_TIMEOUT_MS,
  );

  // A failed try leaves the clock paused and moved, which the retry would start from.
  it(
    "refuses a drop of the bucket's copy, thins no backup and deletes no part while the bucket lost the store's marker, and does each once it is back",
    { retry: 0, timeout: FRESH_SERVER_TIMEOUT_MS },
    async ({ signal }) => {
      const { server, operator, working } = await boot(
        "blob-store-unmarked-backups",
        { MARFA_BACKUP_INTERVAL_SECONDS: "0" },
      );
      const s3 = await objectStoreOf(operator);
      const prefix = s3.marker.slice(0, -"/blobs/.marfa-store".length);
      const bucket = bucketAt(prefix);
      const instance = await instanceIdOf(server);
      const upload = await working.uploadBlob(
        bytesOf("a file the backups name", 100),
        "text/plain",
      );
      expect(upload.status, JSON.stringify(upload.error)).toBe(201);
      const hash = upload.data.hash;
      const note = await working.createItem({
        type: "core.note",
        properties: { body: `![bytes](${hash})` },
      });
      expect(note.status, JSON.stringify(note.error)).toBe(201);
      await whenCopied(operator, [hash], signal);

      const HOUR = 3_600_000;
      const now = await server.pauseClock(true);
      const noon = new Date(now + 24 * HOUR).setUTCHours(12, 0, 0, 0);
      const backUp = async () => {
        const run = await operator.runBackup();
        expect(run.status, JSON.stringify(run.error)).toBe(200);
        return {
          key: `${prefix}/backups/${instance}/${run.data.backup.name}`,
          removed: run.data.removed,
        };
      };
      await server.advanceClock(noon - now);
      const older = await backUp();
      await server.advanceClock(HOUR);
      const newer = await backUp();

      const marker = await bucket.get(s3.marker);
      await bucket.delete(s3.marker);
      await runJob(operator, "blob-integrity", signal);
      const copies = (await operator.listBlobCopies(hash)).data.data;
      expect(copies).toHaveLength(2);
      const refused = await operator.deleteBlobCopy(hash, s3.id);
      expect(refused.status).toBe(503);
      expect(refused.error?.error.code).toBe("blob_store_unavailable");
      expect((await operator.listBlobCopies(hash)).data.data).toEqual(copies);
      const unknown = await operator.deleteBlobCopy(hash, randomUUID());
      expect(unknown.error?.error.code).toBe("blob_copy_not_found");

      const loose = new TextEncoder().encode(`no backup names ${randomUUID()}`);
      const part = `${prefix}/backup-parts/${instance}/${partName({ sha256: sha256Of(loose) })}`;
      await bucket.put(part, loose);
      await server.advanceClock(48 * HOUR);
      expect((await backUp()).removed).toBe(0);
      expect(await bucket.backupKeys()).toContain(older.key);
      expect(await bucket.partKeys(instance)).toContain(part);

      // The witness: with the marker back, the same calls reach the next answer and delete both.
      await bucket.put(s3.marker, marker);
      await runJob(operator, "blob-integrity", signal);
      const held = await operator.deleteBlobCopy(hash, s3.id);
      expect(held.error?.error.code).toBe("copy_held_by_backup");
      await server.advanceClock(HOUR);
      expect((await backUp()).removed).toBe(1);
      const left = await bucket.backupKeys();
      expect(left).not.toContain(older.key);
      expect(left).toContain(newer.key);
      expect(await bucket.partKeys(instance)).not.toContain(part);
    },
  );
});
