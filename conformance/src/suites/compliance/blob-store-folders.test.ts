import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { createHash } from "node:crypto";
import {
  cpSync,
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  renameSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";
import type { MarfaClient } from "../../client/api.js";
import {
  bootFreshServer,
  bootRefused,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
  type RefusedBoot,
} from "../../utils/fresh-server.js";
import {
  blobFolder,
  bytesOf,
  clientsFor,
  diskPath,
  DISK_ONLY,
  pastInstant,
  runJob,
} from "../../utils/own-blob-server.js";
import { attentionOf } from "../../utils/backups.js";
import { damageBlobs, diskHolds, loseBlobs } from "../../utils/store-faults.js";

// Boots a server of its own: with an object store attached an upload wakes replication and other files' integrity checks stamp copies, so here the one disk store is the only place a copy can be. The tests read in order: each leaves the blobs the next counts.
let server: FreshServer | undefined;
let operator: MarfaClient;
let working: MarfaClient;

const sizes = { first: 90, second: 110, altered: 130, missing: 150 } as const;
const content = {
  first: bytesOf("the first blob of the folder fixtures", sizes.first),
  second: bytesOf("the second blob of the folder fixtures", sizes.second),
  altered: bytesOf("a blob altered on the disk", sizes.altered),
  missing: bytesOf("a blob removed from the disk", sizes.missing),
};
const hashes = {} as Record<keyof typeof content, string>;
const stamps = {} as Record<"first" | "second", string>;

function pathIn(folder: string, hash: string): string {
  const hex = hash.slice("sha256:".length);
  return join(folder, hex.slice(0, 4), hex);
}

function sha256(bytes: Uint8Array): string {
  return `sha256:${createHash("sha256").update(bytes).digest("hex")}`;
}

async function upload(name: keyof typeof content): Promise<void> {
  const res = await working.uploadBlob(content[name], "text/plain");
  expect(res.status, JSON.stringify(res.error)).toBe(201);
  expect(res.data.hash).toBe(sha256(content[name]));
  hashes[name] = res.data.hash;
}

async function fileConcerns() {
  return (await attentionOf(server!)).filter(
    (concern) => concern.kind === "file",
  );
}

async function copies(hash: string) {
  const res = await operator.listBlobCopies(hash);
  expect(res.status, JSON.stringify(res.error)).toBe(200);
  return res.data.data;
}

beforeAll(async () => {
  server = await bootFreshServer("blob-store-folders", DISK_ONLY);
  ({ operator, working } = clientsFor(server));
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server?.stop();
}, FRESH_SERVER_TIMEOUT_MS);

describe("the copy record on an instance with one disk store", () => {
  it("records a new blob's one copy as the disk store, unverified", async () => {
    await upload("first");
    const stores = (await operator.listBlobStores()).data.data;
    expect(stores.map((store) => store.kind)).toEqual(["disk"]);
    expect(await copies(hashes.first)).toEqual([
      expect.objectContaining({
        store_id: stores[0]!.id,
        kind: "disk",
        detached: false,
        verified_at: null,
      }),
    ]);
  });

  it("stamps each intact copy with the time of the check, and moves the stamp on the next check", async ({
    signal,
  }) => {
    await upload("second");
    const first = await runJob(operator, "blob-integrity", signal);
    expect(first.result).toEqual({
      verified: 2,
      struck: 0,
      bytes: sizes.first + sizes.second,
      unreadable: 0,
      unreachable: 0,
    });
    const afterFirst = await Promise.all(
      [hashes.first, hashes.second].map(async (hash) => copies(hash)),
    );
    for (const [row] of afterFirst) {
      expect(row!.verified_at).not.toBeNull();
      expect(row!.verified_at! >= first.started_at).toBe(true);
      expect(row!.verified_at! <= first.finished_at).toBe(true);
    }
    stamps.first = afterFirst[0]![0]!.verified_at!;
    stamps.second = afterFirst[1]![0]!.verified_at!;

    await pastInstant(first.finished_at);
    const second = await runJob(operator, "blob-integrity", signal);
    expect(second.result.verified).toBe(2);
    for (const [index, hash] of [hashes.first, hashes.second].entries()) {
      const [row] = await copies(hash);
      expect(row!.verified_at! > [stamps.first, stamps.second][index]!).toBe(
        true,
      );
      expect(row!.verified_at! >= second.started_at).toBe(true);
      expect(row!.verified_at! <= second.finished_at).toBe(true);
    }
    stamps.first = (await copies(hashes.first))[0]!.verified_at!;
    stamps.second = (await copies(hashes.second))[0]!.verified_at!;
  });

  it("keeps a copy's recorded and verified times when the same bytes are uploaded again", async () => {
    const [before] = await copies(hashes.first);
    expect(before!.verified_at).toBe(stamps.first);
    await pastInstant(before!.recorded_at);

    const again = await working.uploadBlob(content.first, "text/plain");
    expect(again.status).toBe(201);
    expect(again.data.hash).toBe(hashes.first);

    expect(await copies(hashes.first)).toEqual([before]);
  });

  it("strikes a copy found altered or missing, counts it, keeps the bytes of the altered one and names them in attention, and removes the file of the missing one", async ({
    signal,
  }) => {
    await upload("altered");
    await upload("missing");
    // The witness: every copy is intact, so the strikes below are about
    // what is done to the two.
    const sound = await runJob(operator, "blob-integrity", signal);
    expect(sound.result).toEqual({
      verified: 4,
      struck: 0,
      bytes: sizes.first + sizes.second + sizes.altered + sizes.missing,
      unreadable: 0,
      unreachable: 0,
    });
    for (const hash of [hashes.altered, hashes.missing]) {
      expect(await copies(hash)).toHaveLength(1);
    }
    expect(await fileConcerns()).toEqual([]);

    // Rotted on the disk itself, at the same length, so only the digest
    // can tell and the bytes the server keeps are the rotted ones.
    const altered = diskPath(server!, hashes.altered);
    const rotten = Buffer.from(readFileSync(altered));
    rotten[0] = rotten[0]! ^ 0xff;
    writeFileSync(altered, rotten);
    await loseBlobs(server!, [hashes.missing]);
    expect(existsSync(diskPath(server!, hashes.missing))).toBe(true);
    const struck = await runJob(operator, "blob-integrity", signal);
    expect(struck.result).toEqual({
      verified: 2,
      struck: 2,
      bytes: sizes.first + sizes.second + sizes.altered + sizes.missing,
      unreadable: 0,
      unreachable: 0,
    });

    for (const hash of [hashes.altered, hashes.missing]) {
      expect(await copies(hash)).toEqual([]);
      const audited = await working.listAudit({
        action: "blob.copy_struck",
        resource_id: hash,
      });
      expect(audited.data.data).toHaveLength(1);
      expect(audited.data.data[0]?.details).toMatchObject({ kind: "disk" });
      const download = await operator.downloadBlob(hash);
      expect(download.status).toBe(404);
      expect(download.error?.error.code).toBe("blob_not_found");
    }
    expect((await copies(hashes.first))[0]!.verified_at).not.toBeNull();

    // The witness for the kept file: the missing copy's file, struck in the
    // same run, is deleted.
    expect(existsSync(diskPath(server!, hashes.missing))).toBe(false);
    expect(readFileSync(altered).equals(rotten)).toBe(true);
    const named = await fileConcerns();
    expect(named).toEqual([
      expect.objectContaining({
        reference: "damaged",
        title: "A file is damaged",
      }),
    ]);
    expect(named[0]!.description).toContain(
      `file ${hashes.altered}, of ${String(sizes.altered)} bytes: ${altered}, in store `,
    );
    expect(named[0]!.description).toContain(
      `holds ${String(sizes.altered)} bytes`,
    );
  });

  it("puts an upload of the same file in place of the damaged bytes it kept, and names them in attention no more", async ({
    signal,
  }) => {
    // The witness is the test before: the kept bytes are named until now.
    expect(await fileConcerns()).toHaveLength(1);
    const again = await working.uploadBlob(content.altered, "text/plain");
    expect(again.status, JSON.stringify(again.error)).toBe(201);
    expect(again.data.hash).toBe(hashes.altered);

    expect(
      readFileSync(diskPath(server!, hashes.altered)).equals(
        Buffer.from(content.altered),
      ),
    ).toBe(true);
    expect(await copies(hashes.altered)).toHaveLength(1);
    expect(await fileConcerns()).toEqual([]);
    const checked = await runJob(operator, "blob-integrity", signal);
    expect(checked.result).toMatchObject({ struck: 0, unreachable: 0 });
    expect((await copies(hashes.altered))[0]!.verified_at).not.toBeNull();
    expect((await operator.downloadBlob(hashes.altered)).status).toBe(200);
  });
});

describe("a blob that lost its last copy", () => {
  it("records a struck copy again when its bytes prove whole and no other copy is recorded", async ({
    signal,
  }) => {
    const sent = await working.uploadBlob(
      bytesOf("struck while whole", 130),
      "text/plain",
    );
    expect(sent.status, JSON.stringify(sent.error)).toBe(201);
    const { hash } = sent.data;
    const strike = async () => {
      const struck = await runJob(operator, "blob-integrity", signal);
      expect(struck.result).toMatchObject({ struck: 1 });
      expect((await operator.downloadBlob(hash)).status).toBe(404);
    };
    const foundAgain = async () => {
      await runJob(operator, "blob-integrity", signal);
      expect((await operator.downloadBlob(hash)).status).toBe(200);
      expect((await copies(hash))[0]!.verified_at).not.toBeNull();
    };

    // Struck while the file is away, so no deletion waits.
    const path = diskPath(server!, hash);
    renameSync(path, `${path}.away`);
    await strike();
    renameSync(`${path}.away`, path);
    await foundAgain();

    // Struck while the file is there, so its deletion waits.
    await loseBlobs(server!, [hash]);
    await server!.setFault("fail:blob-delete");
    await strike();
    await server!.clearFault();
    await foundAgain();
  });

  it("answers HEAD as GET does for a blob that lost its last copy", async ({
    signal,
  }) => {
    const bytes = bytesOf("a blob whose last copy goes", 140);
    const upload = await working.uploadBlob(bytes, "text/plain");
    expect(upload.status, JSON.stringify(upload.error)).toBe(201);
    const hash = upload.data.hash;
    const link = (await operator.getBlobUrl(hash)).data.url;
    expect(new URL(link).host).toBe(new URL(server!.apiUrl).host);
    const headLink = () => fetch(link, { method: "HEAD" });

    // The witness: every door that reads the bytes answers 200 while the
    // copy is there, so the 404s below are about the copy.
    expect((await operator.headBlob(hash)).status).toBe(200);
    expect((await operator.downloadBlob(hash)).status).toBe(200);
    expect((await headLink()).status).toBe(200);
    const served = await fetch(link);
    expect(served.status).toBe(200);
    await served.arrayBuffer();

    await loseBlobs(server!, [hash]);
    const struck = await runJob(operator, "blob-integrity", signal);
    expect(struck.result.struck).toBe(1);
    expect(await copies(hash)).toEqual([]);

    const download = await operator.downloadBlob(hash);
    expect(download.status).toBe(404);
    expect(download.error?.error.code).toBe("blob_not_found");
    expect((await operator.headBlob(hash)).status).toBe(404);
    const gone = await fetch(link);
    expect(gone.status).toBe(404);
    expect(
      ((await gone.json()) as { error: { code: string } }).error.code,
    ).toBe("blob_not_found");
    expect((await headLink()).status).toBe(404);
  });
});

describe("an integrity run over struck files and recorded copies", () => {
  it(
    "finds struck files again and checks the recorded copies in the same run, each with its share of the bytes",
    async ({ signal }) => {
      const own = await bootFreshServer("blob-store-search-bytes", {
        ...DISK_ONLY,
        MARFA_TEST_TUNING: "blob_integrity_batch_bytes=1000",
      });
      try {
        const { operator, working } = clientsFor(own);
        const uploaded = async (words: string) => {
          const sent = await working.uploadBlob(
            bytesOf(words, 300),
            "text/plain",
          );
          expect(sent.status, JSON.stringify(sent.error)).toBe(201);
          return sent.data.hash;
        };
        const struck = await Promise.all(
          ["one", "two", "three"].map((each) => uploaded(`struck ${each}`)),
        );
        await damageBlobs(own, struck);
        await runJob(operator, "blob-integrity", signal);
        const recorded = async (hashes: string[]) =>
          (
            await Promise.all(
              hashes.map(
                async (hash) => (await operator.listBlobCopies(hash)).data.data,
              ),
            )
          ).flat();
        expect(await recorded(struck)).toEqual([]);
        await own.clearFault();
        const others = await Promise.all(
          ["one", "two", "three", "four"].map((each) =>
            uploaded(`recorded ${each}`),
          ),
        );

        for (const run of [1, 2]) {
          const { result } = await runJob(operator, "blob-integrity", signal);
          expect(result).toMatchObject({ verified: 3, struck: 0, bytes: 900 });
          expect(await recorded(struck)).toHaveLength(run);
          expect(
            (await recorded(others)).filter((copy) => copy.verified_at),
          ).toHaveLength(run * 2);
        }
      } finally {
        await own.stop();
      }
    },
    FRESH_SERVER_TIMEOUT_MS,
  );
});

describe("a store is its folder", () => {
  it("keeps one store through a folder that holds its marker, and detaches it for a fresh folder", async ({
    signal,
  }) => {
    const before = (await operator.listBlobStores()).data.data;
    expect(before).toHaveLength(1);
    const original = before[0]!;
    const lastChecked = (await copies(hashes.second))[0]!.verified_at;
    const folder = blobFolder(server!);

    await server!.restart(() => {
      for (const entry of readdirSync(folder)) {
        if (entry !== ".marfa-store") {
          rmSync(join(folder, entry), { recursive: true, force: true });
        }
      }
    });
    ({ operator, working } = clientsFor(server!));
    const kept = (await operator.listBlobStores()).data.data;
    expect(kept.map((store) => [store.id, store.detached_at])).toEqual([
      [original.id, null],
    ]);
    expect(await copies(hashes.first)).toEqual([
      expect.objectContaining({ store_id: original.id, detached: false }),
    ]);
    expect(await diskHolds(server!.controlSocket, hashes.first)).toBe(false);

    const other = join(server!.stateDir, "other-blobs");
    await server!.restart({ env: { MARFA_BLOB_PATH: other } });
    ({ operator, working } = clientsFor(server!));
    const after = (await operator.listBlobStores()).data.data;
    expect(after).toHaveLength(2);
    const old = after.find((store) => store.id === original.id)!;
    const fresh = after.find((store) => store.id !== original.id)!;
    expect(old.detached_at).not.toBeNull();
    expect(Date.parse(old.detached_at!)).not.toBeNaN();
    expect(old.attached_at).toBe(original.attached_at);
    expect(fresh.detached_at).toBeNull();
    expect(fresh.kind).toBe("disk");

    expect(await copies(hashes.first)).toEqual([
      expect.objectContaining({ store_id: original.id, detached: true }),
    ]);

    const replication = await runJob(operator, "blob-replicate", signal);
    expect(replication.result).toMatchObject({ copied: 0, remaining: 0 });
    const integrity = await runJob(operator, "blob-integrity", signal);
    expect(integrity.result).toMatchObject({ verified: 0, struck: 0 });
    expect((await copies(hashes.second))[0]).toMatchObject({
      store_id: original.id,
      detached: true,
      verified_at: lastChecked,
    });

    const again = await working.uploadBlob(content.first, "text/plain");
    expect(again.status).toBe(201);
    const rows = await copies(hashes.first);
    expect(rows.map((row) => [row.store_id, row.detached])).toEqual([
      [original.id, true],
      [fresh.id, false],
    ]);
    const checked = await runJob(operator, "blob-integrity", signal);
    expect(checked.result).toMatchObject({ verified: 1, struck: 0 });

    const detachedDrop = await operator.deleteBlobCopy(
      hashes.first,
      original.id,
    );
    expect(detachedDrop.status).toBe(404);
    expect(detachedDrop.error?.error.code).toBe("blob_copy_not_found");
    const notHeld = await operator.deleteBlobCopy(hashes.second, fresh.id);
    expect(notHeld.status).toBe(404);
    expect(notHeld.error?.error.code).toBe("blob_copy_not_found");
    const refused = await operator.deleteBlobCopy(hashes.first, fresh.id);
    expect(refused.status).toBe(409);
    expect(refused.error?.error.code).toBe("copies_below_minimum");
    expect(refused.error?.error.details).toMatchObject({
      live: 1,
      min_copies: 1,
    });
    expect((await copies(hashes.first)).map((row) => row.store_id)).toEqual([
      original.id,
      fresh.id,
    ]);
    expect(existsSync(pathIn(other, hashes.first))).toBe(true);

    await server!.restart(() => {
      rmSync(join(folder, ".marfa-store"));
    });
    ({ operator, working } = clientsFor(server!));
    const back = (await operator.listBlobStores()).data.data;
    const attached = back.filter((store) => store.detached_at === null);
    expect(attached).toHaveLength(1);
    expect([original.id, fresh.id]).not.toContain(attached[0]!.id);
    expect(attached[0]!.kind).toBe("disk");
  });
});

describe("a blob held only by detached stores", () => {
  it("answers GET and HEAD 503 for a blob whose every copy is in a detached store", async () => {
    const rows = await copies(hashes.second);
    expect(rows.length).toBeGreaterThan(0);
    expect(rows.every((row) => row.detached)).toBe(true);

    // The witness: a blob the attached store holds is served.
    const held = await working.uploadBlob(
      bytesOf("held by the attached store", 100),
      "text/plain",
    );
    expect(held.status, JSON.stringify(held.error)).toBe(201);
    expect((await operator.downloadBlob(held.data.hash)).status).toBe(200);

    const download = await operator.downloadBlob(hashes.second);
    expect(download.status).toBe(503);
    expect(download.error?.error.code).toBe("blob_store_unavailable");
    expect((await operator.headBlob(hashes.second)).status).toBe(503);
  });
});

describe("a store whose folder is away", () => {
  const away = () => `${blobFolder(server!)}.away`;

  it("strikes nothing, answers 503 for the blob while no store can, and serves it again when the folder returns", async ({
    signal,
  }) => {
    const bytes = bytesOf("on a drive that goes away", 120);
    const uploaded = await working.uploadBlob(bytes, "text/plain");
    expect(uploaded.status, JSON.stringify(uploaded.error)).toBe(201);
    const hash = uploaded.data.hash;

    // The witness: with the folder there, the copy is checked and the blob
    // is served, so what follows is about the folder.
    const sound = await runJob(operator, "blob-integrity", signal);
    expect(sound.result).toMatchObject({ struck: 0, unreachable: 0 });
    expect(sound.result.verified).toBeGreaterThanOrEqual(1);
    expect((await operator.downloadBlob(hash)).status).toBe(200);
    const recorded = await copies(hash);
    expect(recorded).toHaveLength(1);

    renameSync(blobFolder(server!), away());
    const gone = await runJob(operator, "blob-integrity", signal);
    expect(gone.result).toEqual({
      verified: 0,
      struck: 0,
      bytes: 0,
      unreadable: 0,
      unreachable: 1,
    });
    expect(await copies(hash)).toEqual(recorded);
    const refused = await operator.downloadBlob(hash);
    expect(refused.status).toBe(503);
    expect(refused.error?.error.code).toBe("blob_store_unavailable");
    const audited = await working.listAudit({
      action: "blob.copy_struck",
      resource_id: hash,
    });
    expect(audited.data.data).toEqual([]);

    renameSync(away(), blobFolder(server!));
    const back = await operator.downloadBlob(hash);
    expect(back.status).toBe(200);
    expect(
      Buffer.from(back.data as ArrayBuffer).equals(Buffer.from(bytes)),
    ).toBe(true);
    const again = await runJob(operator, "blob-integrity", signal);
    expect(again.result).toMatchObject({ struck: 0, unreachable: 0 });
    expect((await copies(hash))[0]!.verified_at).not.toBeNull();
  });

  it("strikes nothing while an empty folder stands where the store was, as a mount point does without its drive", async ({
    signal,
  }) => {
    const bytes = bytesOf("on a drive that did not mount", 130);
    const uploaded = await working.uploadBlob(bytes, "text/plain");
    expect(uploaded.status, JSON.stringify(uploaded.error)).toBe(201);
    const hash = uploaded.data.hash;

    renameSync(blobFolder(server!), away());
    mkdirSync(blobFolder(server!));
    const empty = await runJob(operator, "blob-integrity", signal);
    expect(empty.result).toMatchObject({ struck: 0, unreachable: 1 });
    expect(await copies(hash)).toHaveLength(1);
    expect((await operator.downloadBlob(hash)).status).toBe(503);

    rmSync(blobFolder(server!), { recursive: true });
    renameSync(away(), blobFolder(server!));
    expect((await operator.downloadBlob(hash)).status).toBe(200);
  });

  it("answers blob storage down while the folder holds another store's marker, and ok when it holds the server's own", async () => {
    const marker = join(blobFolder(server!), ".marfa-store");
    const own = readFileSync(marker, "utf8");
    const blobStorage = async (): Promise<string | undefined> => {
      const response = await fetch(`${server!.apiUrl}/health`, {
        headers: { Authorization: `Bearer ${server!.managementKey}` },
      });
      const body = (await response.json()) as {
        components: Record<string, { status: string }>;
      };
      return body.components.blob_storage?.status;
    };

    // The witness: the server's own marker answers ok.
    expect(await blobStorage()).toBe("ok");

    writeFileSync(marker, "0198a3c2-7d4e-7a11-9c3b-5f2e8d1a6b40");
    try {
      expect(await blobStorage()).toBe("down");
    } finally {
      writeFileSync(marker, own);
    }
    expect(await blobStorage()).toBe("ok");
  });

  it("still strikes a copy missing from a folder that is there", async ({
    signal,
  }) => {
    const uploaded = await working.uploadBlob(
      bytesOf("removed from a folder that is present", 140),
      "text/plain",
    );
    expect(uploaded.status, JSON.stringify(uploaded.error)).toBe(201);
    const hash = uploaded.data.hash;

    await loseBlobs(server!, [hash]);
    const run = await runJob(operator, "blob-integrity", signal);
    expect(run.result).toMatchObject({ struck: 1, unreachable: 0 });
    expect(await copies(hash)).toEqual([]);
  });
});

describe("a store whose folder is missing at start", () => {
  it(
    "refuses to start while the folder or its marker is missing and the copy record names copies there, and creates neither",
    async () => {
      const uploaded = await working.uploadBlob(
        bytesOf("saved before the drive went away", 120),
        "text/plain",
      );
      expect(uploaded.status, JSON.stringify(uploaded.error)).toBe(201);
      const hash = uploaded.data.hash;
      const [copy] = await copies(hash);
      const folder = blobFolder(server!);
      const away = `${folder}.away`;
      const image = await server!.image();
      const refusals: RefusedBoot[] = [];
      const refusedStart = async (): Promise<RefusedBoot> => {
        const refused = await bootRefused("blob-folder-missing", {
          prepare: (_database, state) =>
            cpSync(image, state, { recursive: true }),
          extraEnv: { ...DISK_ONLY, MARFA_BLOB_PATH: folder },
        });
        refusals.push(refused);
        return refused;
      };
      try {
        await server!.restart(async () => {
          renameSync(folder, away);

          const missing = await refusedStart();
          expect(missing.code).toBe(1);
          expect(missing.output).toContain(folder);
          expect(missing.output).toContain("Mount or restore it");
          expect(existsSync(folder)).toBe(false);

          mkdirSync(folder);
          const unmarked = await refusedStart();
          expect(unmarked.code).toBe(1);
          expect(unmarked.output).toContain(folder);
          expect(readdirSync(folder)).toEqual([]);

          rmSync(folder, { recursive: true });
          renameSync(away, folder);
        });
      } finally {
        for (const refused of refusals) await refused.stop();
        rmSync(image, { recursive: true, force: true });
      }

      // The witness: with the folder back, the same store serves the blob.
      ({ operator, working } = clientsFor(server!));
      const stores = (await operator.listBlobStores()).data.data;
      expect(
        stores
          .filter((store) => store.detached_at === null)
          .map((store) => store.id),
      ).toEqual([copy!.store_id]);
      expect((await operator.downloadBlob(hash)).status).toBe(200);
    },
    3 * FRESH_SERVER_TIMEOUT_MS,
  );
});
