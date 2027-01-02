import {
  cpSync,
  existsSync,
  mkdirSync,
  readdirSync,
  renameSync,
  rmdirSync,
  rmSync,
} from "node:fs";
import { randomUUID } from "node:crypto";
import {
  type AddressInfo,
  connect,
  createServer as createListener,
  type Socket,
} from "node:net";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import {
  attentionOf,
  expectPlainWords,
  instanceIdOf,
  ownerOf,
} from "../../utils/backups.js";
import { beatReceiver } from "../../utils/beat-receiver.js";
import {
  bootFreshServer,
  bootRefused,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
  type RefusedBoot,
} from "../../utils/fresh-server.js";
import { storeSettingRow } from "../../utils/instance-database.js";
import {
  blobFolder,
  bytesOf,
  clientsFor,
  diskPath,
  DISK_ONLY,
  ownObjectStore,
  replicateUntilCaughtUp,
  runJob,
  storeByName,
  whenCopied,
} from "../../utils/own-blob-server.js";
import { pollUntil } from "../../utils/wait.js";
import { tempFolder } from "../../utils/temp-folder.js";

const DISK = {
  MARFA_OBJECT_STORE_BUCKET: "",
  MARFA_BACKUP_INTERVAL_SECONDS: "0",
};

async function backups(server: FreshServer) {
  const answer = await clientsFor(server).operator.rawRequest<{
    backups: Record<string, unknown>;
  }>("/health");
  expect(answer.status, JSON.stringify(answer.data)).toBe(200);
  return answer.data.backups;
}

function withEachOtherCharacter(allowed: RegExp): string[] {
  const names: string[] = [];
  for (let code = 0x20; code <= 0x7e; code += 1) {
    const character = String.fromCharCode(code);
    if (!allowed.test(character)) names.push(`a${character}b`);
  }
  return names;
}

function hyphenatedNames(): string[] {
  const letters = [..."aenstx"];
  return letters.flatMap((first) =>
    letters.flatMap((second) =>
      ["a", "0", "-"].map((last) => `${first}${second}--${last}`),
    ),
  );
}

async function storeDoor() {
  const store = new URL(process.env.MARFA_OBJECT_STORE_ENDPOINT!);
  const sockets = new Set<Socket>();
  let fault: "drop" | "403 Forbidden" | "503 Service Unavailable" | undefined;
  const track = (socket: Socket, onError: () => void) => {
    sockets.add(socket);
    socket.on("error", onError);
    socket.on("close", () => sockets.delete(socket));
  };
  const door = createListener((inbound) => {
    if (fault !== undefined) {
      const status = fault;
      track(inbound, () => inbound.destroy());
      inbound.once("data", () => {
        if (status === "drop") inbound.destroy();
        else
          inbound.end(
            `HTTP/1.1 ${status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n`,
          );
      });
      return;
    }
    const outbound = connect(Number(store.port), store.hostname);
    const end = () => {
      inbound.destroy();
      outbound.destroy();
    };
    track(inbound, end);
    track(outbound, end);
    inbound.pipe(outbound).pipe(inbound);
  });
  await new Promise<void>((resolve) =>
    door.listen(0, "127.0.0.1", () => resolve()),
  );
  const { port } = door.address() as AddressInfo;
  const dropConnections = () => {
    for (const socket of sockets) socket.destroy();
  };
  return {
    url: `http://127.0.0.1:${String(port)}/`,
    fail: (how: typeof fault) => {
      fault = how;
      dropConnections();
    },
    close: () =>
      new Promise<void>((resolve) => {
        door.close(() => resolve());
        dropConnections();
      }),
  };
}

function manifests(root: string, instance: string): string[] {
  const dir = join(root, "backups", instance);
  return existsSync(dir)
    ? readdirSync(dir).filter((name) => name.endsWith(".json"))
    : [];
}

describe("a destination set through /config", () => {
  it(
    "takes a backup folder set through /config without a restart, and finishes a backup that was running in the folder it began in",
    async ({ signal }) => {
      const server = await bootFreshServer("destination-swap", DISK);
      const first = tempFolder("marfa-destination-first-");
      const second = tempFolder("marfa-destination-second-");
      try {
        const { operator, local } = clientsFor(server);
        const owner = ownerOf(server);
        const id = await instanceIdOf(server);
        const set = await local.patchConfig({ backup_path: first });
        expect(set.status, JSON.stringify(set.error)).toBe(200);
        await pollUntil(
          "the first folder to be in use",
          async () =>
            (await backups(server)).destination === "folder" ? true : undefined,
          signal,
        );

        await server.setFault("hold:backup:put");
        const running = owner.runBackup();
        await server.waitForHold("hold:backup:put", signal);
        const moved = await local.patchConfig({ backup_path: second });
        expect(moved.status, JSON.stringify(moved.error)).toBe(200);
        await pollUntil(
          "the second folder to be in use",
          async () => {
            const stores = (await operator.listBlobStores()).data.data;
            return stores.some(
              (store) => store.locator === join(second, "files", id),
            )
              ? true
              : undefined;
          },
          signal,
        );
        await server.clearFault();
        const held = await running;
        expect(held.status, JSON.stringify(held.error)).toBe(200);
        expect(manifests(first, id)).toEqual([`${held.data.backup.name}`]);
        expect(manifests(second, id)).toEqual([]);

        const next = await owner.runBackup();
        expect(next.status, JSON.stringify(next.error)).toBe(200);
        expect(manifests(second, id)).toEqual([`${next.data.backup.name}`]);
        expect(manifests(first, id)).toEqual([`${held.data.backup.name}`]);
      } finally {
        await server.stop();
        rmSync(first, { recursive: true, force: true });
        rmSync(second, { recursive: true, force: true });
      }
    },
    FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "reports an object store that refuses its secret as unusable, keeps serving files from the disk, and takes the store once the secret is right",
    async ({ signal }) => {
      const server = await bootFreshServer(
        "destination-wrong-secret",
        ownObjectStore(),
      );
      try {
        const { operator, working } = clientsFor(server);
        await pollUntil(
          "the object store to be in use",
          async () =>
            (await backups(server)).destination === "bucket" ? true : undefined,
          signal,
        );

        const wrong = await operator.patchConfig({
          object_store_secret_access_key: `wrong-${randomUUID()}`,
        });
        expect(wrong.status, JSON.stringify(wrong.error)).toBe(200);
        const unusable = await pollUntil(
          "the store to be unusable",
          async () => {
            const said = await backups(server);
            return said.reason === "destination_unusable" ? said : undefined;
          },
          signal,
        );
        expect(unusable.status).toBe("failing");
        expect(String(unusable.store_error)).toContain("The object store");
        const concerns = (await attentionOf(server)).filter(
          (concern) =>
            concern.kind === "backup" && concern.reference === "store",
        );
        expect(concerns.map((concern) => concern.title)).toEqual([
          "The backup destination cannot be used",
        ]);

        const bytes = bytesOf("served from the disk", 64);
        const upload = await working.uploadBlob(bytes, "text/plain");
        expect(upload.status, JSON.stringify(upload.error)).toBe(201);
        const read = await operator.downloadBlob(upload.data.hash);
        expect(new Uint8Array(read.data)).toEqual(bytes);
        const stores = (await operator.listBlobStores()).data.data;
        expect(
          stores.filter(
            (store) => store.kind === "s3" && store.detached_at === null,
          ),
        ).toEqual([]);

        const mended = await operator.patchConfig({
          object_store_secret_access_key: null,
        });
        expect(mended.status, JSON.stringify(mended.error)).toBe(200);
        await pollUntil(
          "the store to be in use again",
          async () =>
            (await backups(server)).destination === "bucket" ? true : undefined,
          signal,
        );
        await replicateUntilCaughtUp(
          operator,
          "the file's copy in the store",
          signal,
        );
        expect(
          (await operator.listBlobCopies(upload.data.hash)).data.data,
        ).toHaveLength(2);
      } finally {
        await server.stop();
      }
    },
    FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "takes an untidy object store setting in its plain spelling, and refuses an endpoint that carries a credential without repeating it",
    async () => {
      const server = await bootFreshServer("destination-untidy", DISK);
      try {
        const { operator, local } = clientsFor(server);
        const set = await local.patchConfig({
          object_store_endpoint: "http://127.0.0.1:9/",
          object_store_prefix: "/fixtures/untidy/",
          object_store_region: "  eu-west-1 ",
        });
        expect(set.status, JSON.stringify(set.error)).toBe(200);
        expect(set.data).toMatchObject({
          object_store_endpoint: "http://127.0.0.1:9",
          object_store_prefix: "fixtures/untidy",
          object_store_region: "eu-west-1",
        });

        const carried = "http://keyid:hush-hush@127.0.0.1:9";
        const refused = await local.patchConfig({
          object_store_endpoint: carried,
        });
        expect(refused.status).toBe(400);
        const said = JSON.stringify(refused.error);
        expect(said).toContain("object_store_endpoint");
        expect(said).not.toContain("hush-hush");
        expect(said).not.toContain("keyid");
        expect((await operator.getConfig()).data).toMatchObject({
          object_store_endpoint: "http://127.0.0.1:9",
        });

        const blank = await local.patchConfig({
          object_store_endpoint: "   ",
          object_store_region: "",
        });
        expect(blank.status, JSON.stringify(blank.error)).toBe(200);
        expect(blank.data).not.toHaveProperty("object_store_endpoint");
        expect(blank.data).not.toHaveProperty("object_store_region");
        expect(blank.data).toMatchObject({
          object_store_prefix: "fixtures/untidy",
        });
      } finally {
        await server.stop();
      }
    },
    FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "refuses an object store region that is not a plain name, and takes the names real stores use",
    async () => {
      const server = await bootFreshServer("destination-region", DISK);
      try {
        const { operator, local } = clientsFor(server);
        for (const plain of [
          "auto",
          "us-east-1",
          "eu-west-2",
          "US",
          "my_region",
          "-a",
          "a-",
        ]) {
          const set = await local.patchConfig({
            object_store_region: plain,
          });
          expect(set.status, JSON.stringify(set.error)).toBe(200);
          expect(set.data).toMatchObject({ object_store_region: plain });
        }
        for (const odd of [
          ...withEachOtherCharacter(/[A-Za-z0-9_-]/),
          "a".repeat(64),
        ]) {
          const refused = await local.patchConfig({
            object_store_region: odd,
          });
          expect(refused.status, odd).toBe(400);
          expect(JSON.stringify(refused.error), odd).toContain(
            "object_store_region",
          );
        }
        expect((await operator.getConfig()).data).toMatchObject({
          object_store_region: "a-",
        });
        const answers = new Set<number>();
        for (const name of hyphenatedNames()) {
          const answer = await local.patchConfig({
            object_store_region: name,
          });
          answers.add(answer.status);
          if (answer.status !== 200) {
            expect(answer.status, name).toBe(400);
            expect(JSON.stringify(answer.error), name).toContain(
              "object_store_region",
            );
          }
        }
        expect([...answers].sort()).toEqual([200, 400]);
        const padded = await local.patchConfig({
          object_store_region: "  eu-west-1 ",
        });
        expect(padded.status, JSON.stringify(padded.error)).toBe(200);
        expect(padded.data).toMatchObject({ object_store_region: "eu-west-1" });
        for (const blank of ["", "   "]) {
          const cleared = await local.patchConfig({
            object_store_region: blank,
          });
          expect(cleared.status, JSON.stringify(cleared.error)).toBe(200);
          expect(cleared.data).not.toHaveProperty("object_store_region");
        }
      } finally {
        await server.stop();
      }
    },
    FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "refuses an object store bucket that is not a valid name, and takes the names real stores use",
    async () => {
      const server = await bootFreshServer("destination-bucket", DISK);
      try {
        const { operator, local } = clientsFor(server);
        const endpoint = await local.patchConfig({
          object_store_endpoint: "http://127.0.0.1:9/",
        });
        expect(endpoint.status, JSON.stringify(endpoint.error)).toBe(200);
        for (const valid of [
          "marfa",
          "my-bucket",
          "my.bucket.name",
          "tenant:bucket",
          "My_Old_Bucket",
        ]) {
          const set = await local.patchConfig({
            object_store_bucket: valid,
          });
          expect(set.status, JSON.stringify(set.error)).toBe(200);
          expect(set.data).toMatchObject({ object_store_bucket: valid });
        }
        for (const odd of [
          ...withEachOtherCharacter(/[A-Za-z0-9._:-]/),
          ".",
          "..",
          "b\u00fccket",
          "b".repeat(256),
        ]) {
          const refused = await local.patchConfig({
            object_store_bucket: odd,
          });
          expect(refused.status, odd).toBe(400);
          expect(JSON.stringify(refused.error), odd).toContain(
            "object_store_bucket",
          );
        }
        expect((await operator.getConfig()).data).toMatchObject({
          object_store_bucket: "My_Old_Bucket",
        });
        const padded = await local.patchConfig({
          object_store_bucket: "  my.bucket ",
        });
        expect(padded.status, JSON.stringify(padded.error)).toBe(200);
        expect(padded.data).toMatchObject({ object_store_bucket: "my.bucket" });
        for (const blank of ["", "   "]) {
          const cleared = await local.patchConfig({
            object_store_bucket: blank,
          });
          expect(cleared.status, JSON.stringify(cleared.error)).toBe(200);
          expect(cleared.data).not.toHaveProperty("object_store_bucket");
        }
      } finally {
        await server.stop();
      }
    },
    FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "refuses object store settings addressed by virtual host that cannot make the store's host, and takes the same values by path",
    async () => {
      const server = await bootFreshServer("destination-virtual-host", DISK);
      try {
        const { operator, local } = clientsFor(server);
        const named = (answer: { error?: { error: { details?: unknown } } }) =>
          (
            (
              answer.error?.error.details as
                { errors?: { path: string }[] } | undefined
            )?.errors ?? []
          ).map((error) => error.path);
        const set = async (changes: Record<string, unknown>) => {
          const answer = await local.patchConfig(changes);
          expect(answer.status, JSON.stringify(answer.error)).toBe(200);
        };
        await set({
          object_store_endpoint: "http://s3.localhost:9",
          object_store_path_style: false,
        });
        for (const bucket of [
          "tenant:bucket",
          "My_Old_Bucket",
          "Marfa",
          "-marfa",
          "marfa-",
          "my..bucket",
          "b".repeat(64),
        ]) {
          const refused = await local.patchConfig({
            object_store_bucket: bucket,
          });
          expect(refused.status, bucket).toBe(400);
          expect(named(refused), bucket).toEqual(["/object_store_bucket"]);
          // The witness: by path, the same bucket is taken.
          await set({
            object_store_bucket: bucket,
            object_store_path_style: true,
          });
          const back = await local.patchConfig({
            object_store_path_style: false,
          });
          expect(back.status, bucket).toBe(400);
          expect(named(back), bucket).toEqual(["/object_store_path_style"]);
          await set({ object_store_bucket: null });
          await set({ object_store_path_style: false });
        }
        // A host of 252 characters, which "marfa." before it takes past 253.
        const long = `${["b", "c", "d"].map((letter) => letter.repeat(63)).join(".")}.${"e".repeat(50)}.localhost`;
        expect(long).toHaveLength(252);
        expect(`marfa.${long}`.length).toBeGreaterThan(253);
        // Removing every trailing dot would bring this name under the limit.
        const dotted = `${["b", "c", "d"].map((letter) => letter.repeat(63)).join(".")}.${"e".repeat(40)}.localhost.......`;
        expect(`marfa.${dotted}`.length).toBeGreaterThan(253);
        for (const endpoint of [
          "http://127.0.0.1:9",
          "http://[::1]:9",
          `http://${long}:9`,
          `http://${dotted}:9`,
          "http://s3.localhost..:9",
          "http://s3..localhost:9",
          `http://${"s".repeat(64)}.localhost:9`,
        ]) {
          const refused = await local.patchConfig({
            object_store_bucket: "marfa",
            object_store_endpoint: endpoint,
          });
          expect(refused.status, endpoint).toBe(400);
          expect(named(refused), endpoint).toEqual(["/object_store_endpoint"]);
          const said = JSON.stringify(refused.error);
          expect(said).not.toContain(new URL(endpoint).hostname);
          expect(said).not.toContain("s3.localhost");
          await set({
            object_store_bucket: "marfa",
            object_store_endpoint: endpoint,
            object_store_path_style: true,
          });
          await set({ object_store_bucket: null });
          await set({ object_store_path_style: false });
        }
        // With "marfa." before it, a host of 253 characters and the dot that names the root.
        const longest = `${["b", "c", "d"].map((letter) => letter.repeat(63)).join(".")}.${"e".repeat(45)}.localhost.`;
        expect(`marfa.${longest}`.length).toBe(254);
        for (const [bucket, endpoint] of [
          ["my.marfa-bucket", "http://s3.localhost:9"],
          ["s3", "http://s3.localhost:9"],
          ["marfa", `http://${longest}:9`],
        ]) {
          await set({
            object_store_bucket: bucket,
            object_store_endpoint: endpoint,
          });
          expect((await operator.getConfig()).data).toMatchObject({
            object_store_bucket: bucket,
            object_store_path_style: false,
          });
          await set({ object_store_bucket: null });
        }
      } finally {
        await server.stop();
      }
    },
    FRESH_SERVER_TIMEOUT_MS,
  );
});

describe("a stored store setting that does not read", () => {
  const unreadable = { key: "object_store_region", value: "not a region" };
  const unreadablePath = { key: "backup_path", value: "not/an/absolute/path" };

  async function storeConcerns(server: FreshServer) {
    return (await attentionOf(server)).filter(
      (concern) => concern.kind === "backup" && concern.reference === "store",
    );
  }

  async function diskServerWithOrphan(
    label: string,
    signal: AbortSignal,
    env: Record<string, string> = {},
  ) {
    const server = await bootFreshServer(label, {
      ...DISK,
      ...env,
      MARFA_BLOB_CLEANUP_GRACE_SECONDS: "0",
    });
    const { operator, working } = clientsFor(server);
    const bytes = bytesOf("nothing names these bytes", 100);
    const upload = await working.uploadBlob(bytes, "text/plain");
    expect(upload.status, JSON.stringify(upload.error)).toBe(201);
    const stores = (await operator.listBlobStores()).data.data;
    const first = await runJob(operator, "blob-orphans", signal);
    expect(first.result).toMatchObject({ purged: 0 });
    return {
      server,
      hash: upload.data.hash,
      diskId: stores.find((store) => store.kind === "disk")!.id,
    };
  }

  async function expectHeldBack(
    server: FreshServer,
    hash: string,
    diskId: string,
    signal: AbortSignal,
  ) {
    const { operator, working } = clientsFor(server);
    const stores = (await operator.listBlobStores()).data.data;
    expect(
      stores
        .filter((store) => store.detached_at === null)
        .map((store) => store.id),
    ).toEqual([diskId]);
    const told = await storeConcerns(server);
    expect(told).toHaveLength(1);
    expect(told[0]!.settings).toEqual([unreadablePath.key]);
    expect(told[0]!.description).not.toContain(unreadablePath.value);
    const health = await operator.rawRequest<{
      backups: Record<string, unknown>;
      components: Record<string, { status: string }>;
    }>("/health");
    expect(health.data.components.blob_storage?.status).toBe("down");
    expect(health.data.backups).toMatchObject({
      destination: "folder",
      reason: "destination_unusable",
    });
    const read = await operator.downloadBlob(hash);
    expect(read.status).toBe(503);
    expect(read.error?.error.code).toBe("blob_store_unavailable");
    const upload = await working.uploadBlob(
      bytesOf("sent while the folder is away", 100),
      "text/plain",
    );
    expect(upload.status).toBe(503);
    expect(upload.error?.error.code).toBe("blob_store_unavailable");
    const sweep = await runJob(operator, "blob-orphans", signal);
    expect(sweep.result).toMatchObject({ purged: 0 });
  }

  it(
    "starts, attaches no object store, purges nothing and names the setting without its value while a stored object store setting does not read, and takes the store once it is set again",
    async ({ signal }) => {
      const server = await bootFreshServer("destination-unreadable", {
        ...ownObjectStore(),
        MARFA_BACKUP_INTERVAL_SECONDS: "0",
        MARFA_BLOB_CLEANUP_GRACE_SECONDS: "0",
      });
      try {
        const before = clientsFor(server);
        await pollUntil(
          "the object store to be in use",
          async () =>
            (await backups(server)).destination === "bucket" ? true : undefined,
          signal,
        );
        const upload = await before.working.uploadBlob(
          bytesOf("nothing names these bytes", 100),
          "text/plain",
        );
        expect(upload.status, JSON.stringify(upload.error)).toBe(201);
        const hash = upload.data.hash;
        await whenCopied(before.operator, [hash], signal);
        const stores = (await before.operator.listBlobStores()).data.data;
        const bucket = stores.find((store) => store.kind === "s3")!;
        expect(bucket.detached_at).toBeNull();
        const first = await runJob(before.operator, "blob-orphans", signal);
        expect(first.result).toMatchObject({ purged: 0 });

        await server.restart(() => {
          storeSettingRow(server.sqlitePath, unreadable.key, unreadable.value);
        });
        const { operator, local } = clientsFor(server);
        const after = (await operator.listBlobStores()).data.data;
        expect(
          after.find((store) => store.id === bucket.id)!.detached_at,
        ).not.toBeNull();
        const told = await storeConcerns(server);
        expect(told).toHaveLength(1);
        expect(told[0]!.settings).toEqual([unreadable.key]);
        expect(told[0]!.description).not.toContain(unreadable.value);
        expect(await backups(server)).toMatchObject({
          destination: "bucket",
          reason: "destination_unusable",
        });
        const held = await runJob(operator, "blob-orphans", signal);
        expect(held.result).toMatchObject({ purged: 0 });
        expect(existsSync(diskPath(server, hash))).toBe(true);
        expect((await operator.downloadBlob(hash)).status).toBe(200);

        const set = await local.patchConfig({ [unreadable.key]: null });
        expect(set.status, JSON.stringify(set.error)).toBe(200);
        await pollUntil(
          "the object store to be in use again",
          async () => {
            const said = await backups(server);
            return said.destination === "bucket" &&
              said.reason !== "destination_unusable"
              ? true
              : undefined;
          },
          signal,
        );
        expect(await storeConcerns(server)).toEqual([]);
        // The witness: with the store back, the same sweep purges the file.
        const purged = await runJob(operator, "blob-orphans", signal);
        expect(purged.result).toMatchObject({ purged: 1 });
        expect((await operator.downloadBlob(hash)).status).toBe(404);
      } finally {
        await server.stop();
      }
    },
    2 * FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "starts over an emptied blob folder while a stored object store setting does not read, answers 503 for the file it held, and serves it once the setting is set again",
    async ({ signal }) => {
      const server = await bootFreshServer("destination-unreadable-empty", {
        ...ownObjectStore(),
        MARFA_BACKUP_INTERVAL_SECONDS: "0",
      });
      try {
        const before = clientsFor(server);
        await pollUntil(
          "the object store to be in use",
          async () =>
            (await backups(server)).destination === "bucket" ? true : undefined,
          signal,
        );
        const bytes = bytesOf("held by the bucket too", 100);
        const upload = await before.working.uploadBlob(bytes, "text/plain");
        expect(upload.status, JSON.stringify(upload.error)).toBe(201);
        const hash = upload.data.hash;
        await whenCopied(before.operator, [hash], signal);
        const disk = (await before.operator.listBlobStores()).data.data.find(
          (store) => store.kind === "disk",
        )!;

        await server.restart(() => {
          storeSettingRow(server.sqlitePath, unreadable.key, unreadable.value);
          rmSync(blobFolder(server), { recursive: true, force: true });
        });
        const { operator, local } = clientsFor(server);
        const told = await storeConcerns(server);
        expect(told).toHaveLength(1);
        expect(told[0]!.settings).toEqual([unreadable.key]);
        expect(told[0]!.description).not.toContain(unreadable.value);
        const absent = await operator.downloadBlob(hash);
        expect(absent.status).toBe(503);
        expect(readdirSync(blobFolder(server))).toEqual([]);
        const kept = (await operator.listBlobStores()).data.data.find(
          (store) => store.id === disk.id,
        )!;
        expect(kept.detached_at).toBeNull();

        const set = await local.patchConfig({ [unreadable.key]: null });
        expect(set.status, JSON.stringify(set.error)).toBe(200);
        const served = await pollUntil(
          "the file to be served",
          async () => {
            const download = await operator.downloadBlob(hash);
            return download.status === 200 ? download : undefined;
          },
          signal,
        );
        expect(
          Buffer.from(served.data as ArrayBuffer).equals(Buffer.from(bytes)),
        ).toBe(true);
      } finally {
        await server.stop();
      }
    },
    2 * FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "purges nothing while the object store the settings name cannot be used, and purges the same file once no store is named",
    async ({ signal }) => {
      const server = await bootFreshServer("destination-unusable-purge", {
        ...DISK,
        MARFA_BLOB_CLEANUP_GRACE_SECONDS: "0",
      });
      try {
        const { operator, working, local } = clientsFor(server);
        const named = await local.patchConfig({
          object_store_bucket: "marfa",
          object_store_endpoint: "http://127.0.0.1:9/",
        });
        expect(named.status, JSON.stringify(named.error)).toBe(200);
        await pollUntil(
          "the store to be unusable",
          async () =>
            (await storeConcerns(server)).length === 1 ? true : undefined,
          signal,
        );
        const upload = await working.uploadBlob(
          bytesOf("nothing names these bytes", 100),
          "text/plain",
        );
        expect(upload.status, JSON.stringify(upload.error)).toBe(201);
        const hash = upload.data.hash;
        for (let run = 0; run < 2; run += 1) {
          const held = await runJob(operator, "blob-orphans", signal);
          expect(held.result).toMatchObject({ purged: 0 });
        }
        expect((await operator.downloadBlob(hash)).status).toBe(200);

        const cleared = await local.patchConfig({
          object_store_bucket: "",
        });
        expect(cleared.status, JSON.stringify(cleared.error)).toBe(200);
        await pollUntil(
          "the store to be let go",
          async () =>
            (await storeConcerns(server)).length === 0 ? true : undefined,
          signal,
        );
        // The witness: with no store named, the same sweep purges the file.
        const purged = await runJob(operator, "blob-orphans", signal);
        expect(purged.result).toMatchObject({ purged: 1 });
        expect((await operator.downloadBlob(hash)).status).toBe(404);
      } finally {
        await server.stop();
      }
    },
    FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "tries the object store again when a sweep finds it out of use, and purges the file once it answers, with no restart or settings write",
    async ({ signal }) => {
      const door = await storeDoor();
      const server = await bootFreshServer("destination-store-returns", {
        ...ownObjectStore(),
        MARFA_OBJECT_STORE_ENDPOINT: door.url,
        MARFA_BACKUP_INTERVAL_SECONDS: "0",
        MARFA_BLOB_CLEANUP_GRACE_SECONDS: "0",
      });
      try {
        const before = clientsFor(server);
        await pollUntil(
          "the object store to be in use",
          async () =>
            (await backups(server)).destination === "bucket" ? true : undefined,
          signal,
        );
        const upload = await before.working.uploadBlob(
          bytesOf("nothing names these bytes", 100),
          "text/plain",
        );
        expect(upload.status, JSON.stringify(upload.error)).toBe(201);
        const hash = upload.data.hash;
        await whenCopied(before.operator, [hash], signal);
        const first = await runJob(before.operator, "blob-orphans", signal);
        expect(first.result).toMatchObject({ purged: 0 });

        await server.restart(() => door.fail("403 Forbidden"));
        const { operator } = clientsFor(server);
        expect(await storeConcerns(server)).toHaveLength(1);
        const held = await runJob(operator, "blob-orphans", signal);
        expect(held.result).toMatchObject({ purged: 0 });
        expect((await operator.downloadBlob(hash)).status).toBe(200);

        door.fail(undefined);
        const purged = await runJob(operator, "blob-orphans", signal);
        expect(purged.result).toMatchObject({ purged: 1 });
        expect(await storeConcerns(server)).toEqual([]);
        expect((await operator.downloadBlob(hash)).status).toBe(404);
      } finally {
        await server.stop();
        await door.close();
      }
    },
    2 * FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "keeps an object store it has used in use when the store drops the connection or answers 503 as it starts, and copies a file saved meanwhile once the store answers",
    async ({ signal }) => {
      const door = await storeDoor();
      const server = await bootFreshServer("destination-store-away", {
        ...ownObjectStore(),
        MARFA_OBJECT_STORE_ENDPOINT: door.url,
        MARFA_BACKUP_INTERVAL_SECONDS: "0",
      });
      try {
        for (const fault of ["drop", "503 Service Unavailable"] as const) {
          await server.restart(() => door.fail(fault));
          const { operator, working } = clientsFor(server);
          const stores = (await operator.listBlobStores()).data.data;
          const bucket = stores.filter((store) => store.kind === "s3");
          expect(bucket, fault).toMatchObject([{ detached_at: null }]);
          const upload = await working.uploadBlob(
            bytesOf("sent while the store is away", 100),
            "text/plain",
          );
          expect(upload.status, JSON.stringify(upload.error)).toBe(201);
          const waits = await runJob(
            operator,
            "blob-replicate",
            signal,
            "failed",
          );
          expect(waits.result).toMatchObject({ copied: 0, remaining: 1 });

          door.fail(undefined);
          await replicateUntilCaughtUp(operator, "the file's copy", signal);
          const copies = await operator.listBlobCopies(upload.data.hash);
          expect(
            copies.data.data.map((copy) => copy.store_id).sort(),
            fault,
          ).toEqual(stores.map((store) => store.id).sort());
        }
      } finally {
        await server.stop();
        await door.close();
      }
    },
    3 * FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "counts in remaining each file with no copy in an object store that refuses it, and no file that has one",
    async ({ signal }) => {
      const door = await storeDoor();
      const server = await bootFreshServer("destination-store-remaining", {
        ...ownObjectStore(),
        MARFA_OBJECT_STORE_ENDPOINT: door.url,
        MARFA_BACKUP_INTERVAL_SECONDS: "0",
      });
      try {
        const before = clientsFor(server);
        const copied = await before.working.uploadBlob(
          bytesOf("copied before the refusal", 100),
          "text/plain",
        );
        expect(copied.status, JSON.stringify(copied.error)).toBe(201);
        await whenCopied(before.operator, [copied.data.hash], signal);

        await server.restart(() => door.fail("403 Forbidden"));
        const { operator, working } = clientsFor(server);
        expect(await storeConcerns(server)).toHaveLength(1);
        const none = await runJob(operator, "blob-replicate", signal);
        expect(none.result).toMatchObject({ copied: 0, remaining: 0 });
        const upload = await working.uploadBlob(
          bytesOf("sent during the refusal", 100),
          "text/plain",
        );
        expect(upload.status, JSON.stringify(upload.error)).toBe(201);
        const waits = await runJob(operator, "blob-replicate", signal);
        expect(waits.result).toMatchObject({ copied: 0, remaining: 1 });
        expect(await storeConcerns(server)).toHaveLength(1);
      } finally {
        await server.stop();
        await door.close();
      }
    },
    2 * FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "starts, purges nothing and names the setting without its value while a stored backup_path does not read, and purges the file once it is set again",
    async ({ signal }) => {
      const { server, hash } = await diskServerWithOrphan(
        "destination-path-unreadable",
        signal,
      );
      try {
        await server.restart(() => {
          storeSettingRow(
            server.sqlitePath,
            unreadablePath.key,
            unreadablePath.value,
          );
        });
        const { operator, local } = clientsFor(server);
        const told = await storeConcerns(server);
        expect(told).toHaveLength(1);
        expect(told[0]!.settings).toEqual([unreadablePath.key]);
        expect(told[0]!.description).not.toContain(unreadablePath.value);
        const held = await runJob(operator, "blob-orphans", signal);
        expect(held.result).toMatchObject({ purged: 0 });
        expect(existsSync(diskPath(server, hash))).toBe(true);
        expect((await operator.downloadBlob(hash)).status).toBe(200);

        const set = await local.patchConfig({ [unreadablePath.key]: null });
        expect(set.status, JSON.stringify(set.error)).toBe(200);
        await pollUntil(
          "the setting to be taken",
          async () =>
            (await storeConcerns(server)).length === 0 ? true : undefined,
          signal,
        );
        // The witness: with the setting read, the same sweep purges the file.
        const purged = await runJob(operator, "blob-orphans", signal);
        expect(purged.result).toMatchObject({ purged: 1 });
        expect((await operator.downloadBlob(hash)).status).toBe(404);
      } finally {
        await server.stop();
      }
    },
    2 * FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "starts over a missing or empty blob folder while a stored backup_path does not read, leaves the folder and its store alone, and serves the files once the folder returns",
    async ({ signal }) => {
      // Outside the state folder, where the adapter makes no folder at a boot.
      const folder = join(tempFolder("marfa-destination-disk-"), "blobs");
      const away = `${folder}.away`;
      const { server, hash, diskId } = await diskServerWithOrphan(
        "destination-path-folder-away",
        signal,
        { MARFA_BLOB_PATH: folder },
      );
      try {
        await server.restart(() => {
          storeSettingRow(
            server.sqlitePath,
            unreadablePath.key,
            unreadablePath.value,
          );
          renameSync(folder, away);
        });
        await expectHeldBack(server, hash, diskId, signal);
        expect(existsSync(folder)).toBe(false);

        await server.restart(() => {
          mkdirSync(folder);
        });
        await expectHeldBack(server, hash, diskId, signal);
        expect(readdirSync(folder)).toEqual([]);

        rmdirSync(folder);
        renameSync(away, folder);
        const { operator, working, local } = clientsFor(server);
        expect((await operator.downloadBlob(hash)).status).toBe(200);
        const later = await working.uploadBlob(
          bytesOf("sent once the folder is back", 100),
          "text/plain",
        );
        expect(later.status, JSON.stringify(later.error)).toBe(201);
        const held = await runJob(operator, "blob-orphans", signal);
        expect(held.result).toMatchObject({ purged: 0 });
        expect((await operator.downloadBlob(hash)).status).toBe(200);

        const set = await local.patchConfig({ [unreadablePath.key]: null });
        expect(set.status, JSON.stringify(set.error)).toBe(200);
        await pollUntil(
          "the setting to be taken",
          async () =>
            (await storeConcerns(server)).length === 0 ? true : undefined,
          signal,
        );
        // The witness: both files were there to purge all along.
        const purged = await runJob(operator, "blob-orphans", signal);
        expect(purged.result).toMatchObject({ purged: 2 });
        expect((await operator.downloadBlob(hash)).status).toBe(404);
      } finally {
        await server.stop();
      }
    },
    3 * FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "refuses the next start over that folder once the setting reads again, and starts once the folder returns",
    async ({ signal }) => {
      const { server, hash, diskId } = await diskServerWithOrphan(
        "destination-path-next-start",
        signal,
      );
      const folder = blobFolder(server);
      const away = `${folder}.away`;
      let image: string | undefined;
      let refused: RefusedBoot | undefined;
      try {
        await server.restart(() => {
          storeSettingRow(
            server.sqlitePath,
            unreadablePath.key,
            unreadablePath.value,
          );
          renameSync(folder, away);
          mkdirSync(folder);
        });
        const set = await clientsFor(server).local.patchConfig({
          [unreadablePath.key]: null,
        });
        expect(set.status, JSON.stringify(set.error)).toBe(200);
        await pollUntil(
          "the setting to be taken",
          async () =>
            (await storeConcerns(server)).length === 0 ? true : undefined,
          signal,
        );
        const taken = await server.image();
        image = taken;

        await server.restart(async () => {
          refused = await bootRefused("destination-path-refused", {
            prepare: (_database, state) =>
              cpSync(taken, state, { recursive: true }),
            extraEnv: { ...DISK_ONLY, MARFA_BLOB_PATH: folder },
          });
          expect(refused.code).toBe(1);
          expect(refused.output).toContain(folder);
          expect(readdirSync(folder)).toEqual([]);
          rmdirSync(folder);
          renameSync(away, folder);
        });

        // The witness: with the folder back, the same store serves the file.
        const { operator } = clientsFor(server);
        const stores = (await operator.listBlobStores()).data.data;
        expect(
          stores
            .filter((store) => store.detached_at === null)
            .map((store) => store.id),
        ).toEqual([diskId]);
        expect((await operator.downloadBlob(hash)).status).toBe(200);
      } finally {
        await refused?.stop();
        if (image) rmSync(image, { recursive: true, force: true });
        await server.stop();
      }
    },
    3 * FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "refuses the next start over that folder when the store named since holds none of its copies, and rebuilds it from the store that does",
    async ({ signal }) => {
      const store = ownObjectStore();
      const server = await bootFreshServer("destination-other-store", {
        ...store,
        MARFA_BACKUP_INTERVAL_SECONDS: "0",
      });
      let image: string | undefined;
      let refused: RefusedBoot | undefined;
      try {
        const before = clientsFor(server);
        await pollUntil(
          "the object store to be in use",
          async () =>
            (await backups(server)).destination === "bucket" ? true : undefined,
          signal,
        );
        const upload = await before.working.uploadBlob(
          bytesOf("held by the first store", 100),
          "text/plain",
        );
        expect(upload.status, JSON.stringify(upload.error)).toBe(201);
        const hash = upload.data.hash;
        await whenCopied(before.operator, [hash], signal);

        const folder = blobFolder(server);
        await server.restart(() => {
          storeSettingRow(server.sqlitePath, unreadable.key, unreadable.value);
          rmSync(folder, { recursive: true, force: true });
        });
        const { operator, local } = clientsFor(server);
        const other = await local.patchConfig({
          [unreadable.key]: null,
          object_store_prefix: `fixture-${randomUUID()}`,
        });
        expect(other.status, JSON.stringify(other.error)).toBe(200);
        await pollUntil(
          "the other store to be in use",
          async () =>
            (await storeConcerns(server)).length === 0 ? true : undefined,
          signal,
        );
        expect((await operator.downloadBlob(hash)).status).toBe(503);
        const taken = await server.image();
        image = taken;

        const back = await local.patchConfig({
          object_store_prefix: store.MARFA_OBJECT_STORE_PREFIX,
        });
        expect(back.status, JSON.stringify(back.error)).toBe(200);
        await server.restart(async () => {
          refused = await bootRefused("destination-other-store-refused", {
            prepare: (_database, state) =>
              cpSync(taken, state, { recursive: true }),
            extraEnv: { MARFA_BLOB_PATH: folder },
          });
          expect(refused.code).toBe(1);
          expect(refused.output).toContain(folder);
          expect(readdirSync(folder)).toEqual([]);
        });

        // The witness: the store that holds the copies rebuilds the folder.
        const after = clientsFor(server).operator;
        expect((await after.downloadBlob(hash)).status).toBe(200);
        await replicateUntilCaughtUp(
          after,
          "the folder to be filled again",
          signal,
        );
        expect(existsSync(diskPath(server, hash))).toBe(true);
      } finally {
        await refused?.stop();
        if (image) rmSync(image, { recursive: true, force: true });
        await server.stop();
      }
    },
    3 * FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "refuses to start over an emptied blob folder while the setting that does not read is not one that names the store",
    async ({ signal }) => {
      const { server } = await diskServerWithOrphan(
        "destination-still-judged",
        signal,
      );
      const folder = blobFolder(server);
      const image = await server.image();
      const refusals: RefusedBoot[] = [];
      const refusedStart = async (
        setting: { key: string; value: string },
        env: Record<string, string>,
      ) => {
        const refused = await bootRefused("destination-still-refused", {
          prepare: (_database, state) => {
            cpSync(image, state, { recursive: true });
            storeSettingRow(
              join(state, "marfa.db"),
              setting.key,
              setting.value,
            );
          },
          extraEnv: { ...env, MARFA_BLOB_PATH: folder },
        });
        refusals.push(refused);
        expect(refused.code).toBe(1);
        expect(refused.output).toContain(folder);
        expect(existsSync(folder)).toBe(false);
      };
      try {
        await server.restart(async () => {
          renameSync(folder, `${folder}.away`);
          await refusedStart(unreadable, DISK_ONLY);
          await refusedStart(unreadablePath, {
            MARFA_OBJECT_STORE_BUCKET: "marfa",
            MARFA_OBJECT_STORE_ENDPOINT: "http://127.0.0.1:9/",
          });
          renameSync(`${folder}.away`, folder);
        });
      } finally {
        for (const refused of refusals) await refused.stop();
        rmSync(image, { recursive: true, force: true });
        await server.stop();
      }
    },
    3 * FRESH_SERVER_TIMEOUT_MS,
  );
  it(
    "starts over an emptied blob folder while the stored object store settings cannot make the store's host, names them on the attention list, and takes the store once path style is set again",
    async ({ signal }) => {
      const server = await bootFreshServer("destination-virtual-host-stored", {
        ...ownObjectStore(),
        MARFA_BACKUP_INTERVAL_SECONDS: "0",
      });
      try {
        const before = clientsFor(server);
        await pollUntil(
          "the object store to be in use",
          async () =>
            (await backups(server)).destination === "bucket" ? true : undefined,
          signal,
        );
        const bytes = bytesOf("held by a bucket reached by path", 100);
        const upload = await before.working.uploadBlob(bytes, "text/plain");
        expect(upload.status, JSON.stringify(upload.error)).toBe(201);
        const hash = upload.data.hash;
        await whenCopied(before.operator, [hash], signal);

        // The run's store is at an IP address, which no host can go after.
        await server.restart(() => {
          storeSettingRow(
            server.sqlitePath,
            "object_store_path_style",
            "false",
          );
          rmSync(blobFolder(server), { recursive: true, force: true });
        });
        const { operator, local } = clientsFor(server);
        const told = await storeConcerns(server);
        expect(told).toHaveLength(1);
        expectPlainWords(told[0]!);
        expect(told[0]!.settings).toEqual(["object_store_path_style"]);
        expect(told[0]!.description).not.toContain(
          new URL(process.env.MARFA_OBJECT_STORE_ENDPOINT!).hostname,
        );
        const health = await operator.rawRequest<{
          backups: Record<string, unknown>;
        }>("/health");
        expect(health.status, JSON.stringify(health.data)).toBe(503);
        expect(health.data.backups).toMatchObject({
          destination: "bucket",
          reason: "destination_unusable",
        });
        expect((await operator.downloadBlob(hash)).status).toBe(503);
        expect(readdirSync(blobFolder(server))).toEqual([]);

        const set = await local.patchConfig({
          object_store_path_style: true,
        });
        expect(set.status, JSON.stringify(set.error)).toBe(200);
        const served = await pollUntil(
          "the file to be served",
          async () => {
            const download = await operator.downloadBlob(hash);
            return download.status === 200 ? download : undefined;
          },
          signal,
        );
        expect(
          Buffer.from(served.data as ArrayBuffer).equals(Buffer.from(bytes)),
        ).toBe(true);
        expect(await storeConcerns(server)).toEqual([]);
      } finally {
        await server.stop();
      }
    },
    2 * FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "attaches no object store over a stored endpoint whose host holds an empty label or ends in more than one dot, and takes the longest host with one dot at its end",
    async ({ signal }) => {
      const server = await bootFreshServer("destination-host-dots", {
        ...ownObjectStore(),
        MARFA_BACKUP_INTERVAL_SECONDS: "0",
      });
      try {
        const labels = ["c", "d", "e"].map((letter) => letter.repeat(63));
        // With "b." before it, 253 characters and the dot that names the root.
        const longest = `${labels.join(".")}.${"f".repeat(51)}.invalid.`;
        expect(`b.${longest}`.length).toBe(254);
        const short = `${labels.join(".")}.${"f".repeat(40)}.invalid`;
        const stored = async (endpoint: string) => {
          await server.restart(() => {
            storeSettingRow(server.sqlitePath, "object_store_bucket", "b");
            storeSettingRow(
              server.sqlitePath,
              "object_store_endpoint",
              endpoint,
            );
            storeSettingRow(
              server.sqlitePath,
              "object_store_path_style",
              "false",
            );
          });
          const told = await storeConcerns(server);
          expect(told, endpoint).toHaveLength(1);
          expect(told[0]!.description).not.toContain("f".repeat(40));
          expect(await backups(server)).toMatchObject({
            destination: "bucket",
            reason: "destination_unusable",
          });
          return told[0]!.settings ?? [];
        };
        for (const endpoint of [
          `http://${short}..:9`,
          `http://${short}........:9`,
          "http://s3..invalid:9",
          `http://${longest.replace(".invalid.", "x.invalid.")}:9`,
        ]) {
          expect(await stored(endpoint), endpoint).toContain(
            "object_store_path_style",
          );
        }
        for (const endpoint of [`http://${longest}:9`, `http://${short}:9`]) {
          expect(await stored(endpoint), endpoint).not.toContain(
            "object_store_path_style",
          );
        }

        // The witness that a valid host attaches: the run's own store, reached
        // at the name its bucket is served under. The store serves no name
        // with a dot at its end, so that one is judged by the cases above. The
        // lookup is scripted once the server is up, as a start clears faults.
        const run = new URL(process.env.MARFA_OBJECT_STORE_ENDPOINT!);
        const named = new URL(storeByName(run.toString())).hostname;
        const bucket = process.env.MARFA_OBJECT_STORE_BUCKET!;
        await server.restart(() => {
          storeSettingRow(server.sqlitePath, "object_store_bucket", bucket);
          storeSettingRow(
            server.sqlitePath,
            "object_store_endpoint",
            `http://${named}:${run.port}`,
          );
          storeSettingRow(
            server.sqlitePath,
            "object_store_path_style",
            "false",
          );
        });
        await server.setFault(`resolve:${bucket}.${named}=127.0.0.1`);
        const set = await clientsFor(server).local.patchConfig({
          object_store_prefix: `fixture-${randomUUID()}`,
        });
        expect(set.status, JSON.stringify(set.error)).toBe(200);
        await pollUntil(
          "the object store to be in use",
          async () => {
            const said = await backups(server);
            return said.destination === "bucket" &&
              said.reason !== "destination_unusable"
              ? true
              : undefined;
          },
          signal,
        );
        expect(await storeConcerns(server)).toEqual([]);
      } finally {
        await server.stop();
      }
    },
    4 * FRESH_SERVER_TIMEOUT_MS,
  );
});

describe("the notice addresses set through /config", () => {
  it(
    "lists and sends the heartbeat to a heartbeat_url set through /config, without a restart",
    async ({ signal }) => {
      const beats = await beatReceiver();
      const server = await bootFreshServer("notice-heartbeat", DISK);
      try {
        const { operator } = clientsFor(server);
        const listed = async () =>
          (await operator.listHousekeeping()).data.data.map((job) => job.name);
        expect(await listed()).not.toContain("heartbeat");

        const set = await operator.patchConfig({ heartbeat_url: beats.url });
        expect(set.status, JSON.stringify(set.error)).toBe(200);
        await pollUntil(
          "the heartbeat to be listed",
          async () =>
            (await listed()).includes("heartbeat") ? true : undefined,
          signal,
        );
        const before = beats.count();
        const run = await runJob<{ ok: boolean }>(
          operator,
          "heartbeat",
          signal,
        );
        expect(run.result.ok).toBe(true);
        expect(beats.count()).toBeGreaterThan(before);
      } finally {
        await server.stop();
        await beats.close();
      }
    },
    FRESH_SERVER_TIMEOUT_MS,
  );
});
