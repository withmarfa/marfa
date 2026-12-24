import { randomBytes } from "node:crypto";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { v7 as uuidv7 } from "uuid";
import type { MarfaClient } from "../../client/api.js";
import {
  archiveLines,
  blobHash,
  editLineFile,
  itemsArchive,
  ndjson,
} from "../../utils/archive.js";
import { fresh, local, mint } from "../../utils/connector-plugin.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { bucketAt } from "../../utils/backups.js";
import { objectStoreProxy } from "../../utils/object-store-proxy.js";
import {
  bytesOf,
  clientsFor,
  DISK_ONLY,
  everythingClient,
  ownObjectStore,
  replicateUntilCaughtUp,
} from "../../utils/own-blob-server.js";
import { signedInApp } from "../../utils/signed-in.js";
import { tempFolder } from "../../utils/temp-folder.js";

// Boots a server of its own: a restore holds every write, and backups are the instance's.
let server: FreshServer;
let owner: MarfaClient;
const backups = tempFolder("marfa-restore-files-");
const NOTES = "core.note:write backups.manage";
/** What the command line's sign-in asks for that a restore can need. */
const COMMAND_LINE =
  "*:write app.*:write edge.*:write metadata:write schema.write connectors.manage config.manage blobs.manage backups.manage";

beforeAll(async () => {
  server = await bootFreshServer("restore-file-access", {
    ...DISK_ONLY,
    MARFA_BACKUP_PATH: backups,
    MARFA_BACKUP_INTERVAL_SECONDS: "0",
  });
  owner = await everythingClient(server);
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(() => server?.stop(), FRESH_SERVER_TIMEOUT_MS);

const app = (scope: string) => signedInApp(server, scope);

interface Bytes {
  data: Uint8Array;
  hash: string;
}

function bytes(): Bytes {
  const data = new Uint8Array(randomBytes(64));
  return { data, hash: blobHash(data) };
}

async function uploaded(client: MarfaClient, file = bytes()): Promise<Bytes> {
  const sent = await client.uploadBlob(file.data, "text/plain");
  expect(sent.status, JSON.stringify(sent.error)).toBeLessThan(300);
  return file;
}

async function make(
  type: string,
  properties: Record<string, unknown>,
): Promise<{ id: string; version: number }> {
  const made = await owner.createItem({ type, properties });
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  return made.data.item;
}

const fileOf = (hash: string) =>
  make("core.file", { blob_ref: hash, mime_type: "text/plain" });

/** A file the owner holds, which an app that reads no file item can't read. */
async function ownersFile(): Promise<Bytes> {
  const file = await uploaded(owner);
  await fileOf(file.hash);
  return file;
}

async function purge(id: string): Promise<void> {
  expect((await owner.deleteItem(id)).status).toBe(200);
  expect((await owner.purgeItem(id)).status).toBe(200);
}

const reads = async (client: MarfaClient, hash: string) =>
  (await client.headBlob(hash)).status === 200;

interface Lending {
  type?: string;
  carry?: Uint8Array;
  listed?: boolean;
}

/** An archive that lists the file and holds no item. */
const listing = (hash: string) =>
  itemsArchive(
    [],
    [],
    [],
    undefined,
    [],
    [{ hash, mime_type: "text/plain", size_bytes: 64, state: "not_carried" }],
  );

/** An archive of items that each name `hash` and list it as lent. */
function lending(
  hash: string,
  { type = "core.note", carry, listed = true }: Lending = {},
  items = 1,
): { archive: Uint8Array; ids: string[] } {
  const ids = Array.from({ length: items }, () => uuidv7());
  const properties =
    type === "core.file"
      ? { blob_ref: hash, mime_type: "text/plain", size_bytes: 64 }
      : { title: "Restored", body: hash };
  const archive = editLineFile(
    itemsArchive(
      ids.map((id) => ({ id, type, source: "restore-files", properties })),
      carry === undefined ? [] : [{ data: carry, mime_type: "text/plain" }],
      [],
      undefined,
      [],
      carry === undefined && listed
        ? [
            {
              hash,
              mime_type: "text/plain",
              size_bytes: 64,
              state: "not_carried",
            },
          ]
        : [],
    ),
    "items",
    (text) =>
      ndjson(
        text
          .split("\n")
          .filter((line) => line !== "")
          .map((line) => ({
            ...(JSON.parse(line) as object),
            lending_blobs: [hash],
          })),
      ),
  );
  return { archive, ids };
}

async function restore(client: MarfaClient, archive: Uint8Array) {
  const answer = await client.restoreArchive(archive);
  expect(answer.status, JSON.stringify(answer.error)).toBe(200);
  return answer.data;
}

async function backedUp(on = owner) {
  const ran = await on.runBackup();
  expect(ran.status, JSON.stringify(ran.error)).toBe(200);
  return ran.data.backup;
}

describe("a file an archive an app sends lists as lent", () => {
  it("lends nothing where the instance holds it, the archive does not carry it and the app could not read it, and is counted once", async () => {
    const caller = await app(NOTES);
    for (const listed of [true, false]) {
      const { hash } = await ownersFile();
      const { archive } = lending(hash, { listed }, 3);
      const first = await restore(caller, archive);
      expect(await reads(caller, hash)).toBe(false);
      expect(first).toMatchObject({ imported: 3, blobs_not_lent: 1 });
      // The same archive again writes no line, so it withholds nothing.
      expect(await restore(caller, archive)).toMatchObject({
        duplicates: 3,
        blobs_not_lent: 0,
      });
    }
  });

  it("lends nothing where only an earlier version of an item names it, and nothing where no item does", async () => {
    const caller = await app(`core.file:read ${NOTES}`);
    const [replaced, purged] = [await uploaded(owner), await uploaded(owner)];
    const item = await fileOf(replaced.hash);
    expect(await reads(caller, replaced.hash)).toBe(true);
    const changed = await owner.updateItem(item.id, {
      properties: { blob_ref: (await uploaded(owner)).hash },
      version: item.version,
    });
    expect(changed.status, JSON.stringify(changed.error)).toBe(200);
    await purge((await fileOf(purged.hash)).id);
    for (const { hash } of [replaced, purged]) {
      expect(await reads(caller, hash)).toBe(false);
      const answer = await restore(caller, lending(hash).archive);
      expect(await reads(caller, hash)).toBe(false);
      expect(answer.blobs_not_lent).toBe(1);
    }
  });

  it("lends where the archive carries its bytes, the app had uploaded it or the app could read it", async () => {
    const carried = await ownersFile();
    const caller = await app(NOTES);
    expect(
      await restore(
        caller,
        lending(carried.hash, { carry: carried.data }).archive,
      ),
    ).toMatchObject({ blobs_not_lent: 0 });
    expect(await reads(caller, carried.hash)).toBe(true);

    const sender = await app(NOTES);
    const own = await uploaded(sender, await ownersFile());
    const readable = await ownersFile();
    const reader = await app(`core.file:read ${NOTES}`);
    for (const [client, { hash }] of [
      [sender, own],
      [reader, readable],
    ] as const) {
      expect(await restore(client, lending(hash).archive)).toMatchObject({
        blobs_not_lent: 0,
      });
      const other = await app("core.note:read");
      expect(await reads(other, hash)).toBe(true);
    }
  });

  it("stays as listed where nothing holds it, and lends for the local command and an app holding blobs.manage", async () => {
    const reader = await app("core.note:read");
    const later = bytes();
    const caller = await app(NOTES);
    expect(await restore(caller, lending(later.hash).archive)).toMatchObject({
      blobs_missing: [later.hash],
      blobs_not_lent: 0,
    });
    await uploaded(owner, later);
    expect(await reads(reader, later.hash)).toBe(true);

    for (const client of [local(server), await app(`blobs.manage ${NOTES}`)]) {
      const { hash } = await ownersFile();
      expect(await reads(reader, hash)).toBe(false);
      expect(await restore(client, lending(hash).archive)).toMatchObject({
        blobs_not_lent: 0,
      });
      expect(await reads(reader, hash)).toBe(true);
    }
  });

  it("gives a file item no size where it does not lend, and the size where it does", async () => {
    const caller = await app(NOTES);
    const type = "core.file";
    const sizeOf = async (id: string) =>
      (await owner.getItem(id)).data.item.properties["size_bytes"];
    const [held, carried] = [await ownersFile(), await ownersFile()];
    const dead = lending(held.hash, { type });
    await restore(caller, dead.archive);
    expect(await sizeOf(dead.ids[0]!)).toBeUndefined();
    const live = lending(carried.hash, { type, carry: carried.data });
    await restore(caller, live.archive);
    expect(await sizeOf(live.ids[0]!)).toBe(64);
  });

  it("holds an edge and an extension to the same rule", async () => {
    const kind = `holds-${fresh()}`;
    const registered = await owner.registerEdgeType({
      id: kind,
      label: "Holds",
      reverse_label: "Held",
      description: "Holds a file in its properties.",
      cardinality: "many-to-many",
      from_type_constraints: ["*"],
      to_type_constraints: ["*"],
      cascade_on_delete: "orphan",
      property_schema: { file: { type: "string" } },
    } as never);
    expect(registered.status, JSON.stringify(registered.error)).toBe(201);
    const caller = await app(
      "core.note:write edge.*:write metadata:write backups.manage",
    );
    // No scope names an extension's namespace, so a key reads through one.
    const reader = (
      await mint(
        server,
        `reader-${fresh()}`,
        [],
        { "core.note": "read" },
        {
          extension_permissions: { acme: "read" },
        },
      )
    ).client;
    const through = (hash: string, by: "edge" | "extension") => {
      const [from_id, to_id] = [uuidv7(), uuidv7()];
      const plain = itemsArchive(
        [from_id, to_id].map((id) => ({
          id,
          type: "core.note",
          source: "restore-files",
          properties: { title: "Restored" },
        })),
      );
      return by === "edge"
        ? editLineFile(plain, "edges", () =>
            ndjson([
              {
                edge: {
                  id: uuidv7(),
                  from_id,
                  to_id,
                  edge_type: kind,
                  properties: { file: hash },
                },
                lending_blobs: [hash],
              },
            ]),
          )
        : editLineFile(plain, "items", (text) =>
            ndjson(
              text
                .trim()
                .split("\n")
                .map((line) => ({
                  ...(JSON.parse(line) as object),
                  metadata: {
                    tags: [],
                    extensions: { acme: { file: hash } },
                  },
                  lending_extensions: { acme: [hash] },
                })),
            ),
          );
    };
    for (const by of ["edge", "extension"] as const) {
      const [kept, lent] = [await ownersFile(), await ownersFile()];
      const answer = await restore(caller, through(kept.hash, by));
      expect(await reads(reader, kept.hash), by).toBe(false);
      expect(answer, by).toMatchObject({ imported: 2, blobs_not_lent: 1 });
      await restore(local(server), through(lent.hash, by));
      expect(await reads(reader, lent.hash), by).toBe(true);
    }
  });
});

describe("a file only the object store holds", () => {
  const booted: FreshServer[] = [];
  const store = ownObjectStore();
  const boot = async (name: string, env: Record<string, string> = {}) => {
    const made = await bootFreshServer(`restore-file-access-${name}`, {
      ...store,
      MARFA_BACKUP_INTERVAL_SECONDS: "0",
      ...env,
    });
    booted.push(made);
    return made;
  };
  let origin: FreshServer;

  beforeAll(async () => {
    origin = await boot("origin");
  }, FRESH_SERVER_TIMEOUT_MS);

  afterAll(async () => {
    for (const one of booted) await one.stop();
  }, FRESH_SERVER_TIMEOUT_MS);

  /** Files in the bucket, each named by a note of the owner's that lends it. */
  async function inTheStore(count: number, signal: AbortSignal) {
    const { operator, working } = clientsFor(origin);
    const files: { hash: string; note: string }[] = [];
    for (let at = 0; at < count; at++) {
      const sent = await working.uploadBlob(
        bytesOf("restore-files", 64),
        "text/plain",
      );
      expect(sent.status, JSON.stringify(sent.error)).toBe(201);
      const { hash } = sent.data;
      const made = await working.createItem({
        type: "core.note",
        properties: { title: "Stored", body: hash },
      });
      expect(made.status, JSON.stringify(made.error)).toBe(201);
      files.push({ hash, note: made.data.item.id });
    }
    await replicateUntilCaughtUp(operator, "the files' copies", signal);
    return files;
  }

  it(
    "lends nothing for an app, listed among the archive's files or only on an item's line, nor once a later archive finds it",
    async ({ signal }) => {
      const [listed, unlisted, owners] = await inTheStore(3, signal);
      const next = await boot("next");
      const caller = await signedInApp(next, NOTES);
      // The witness: the same two archives open the file where the owner sends the first.
      await restore(
        local(next),
        lending(owners!.hash, { listed: false }).archive,
      );
      await restore(caller, listing(owners!.hash));
      expect(await reads(caller, owners!.hash)).toBe(true);

      for (const [file, among] of [
        [listed!, true],
        [unlisted!, false],
      ] as const) {
        const sent = lending(file.hash, { listed: among }).archive;
        const first = await restore(caller, sent);
        await restore(caller, listing(file.hash));
        expect(await reads(caller, file.hash)).toBe(false);
        expect(first).toMatchObject({ imported: 1, blobs_not_lent: 1 });
      }
    },
    2 * FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "lends nothing where the store keeps it archived, nor once the store gives it again",
    async ({ signal }) => {
      const [file] = await inTheStore(1, signal);
      const { hash } = file!;
      const key = (
        await bucketAt(store["MARFA_OBJECT_STORE_PREFIX"]!).keys()
      ).find((one) => one.includes(`/blobs/${hash.slice(7)}/`))!;
      expect(key).toBeTruthy();
      const proxy = await objectStoreProxy(
        process.env["MARFA_OBJECT_STORE_ENDPOINT"]!,
      );
      const next = await boot("archived", {
        MARFA_OBJECT_STORE_ENDPOINT: proxy.endpoint,
      });
      const caller = await signedInApp(next, NOTES);
      proxy.storageClass(key, "GLACIER");
      proxy.failReads([key], { status: 403, code: "InvalidObjectState" });
      const first = await restore(caller, lending(hash).archive);
      expect(first.blobs_missing).toEqual([hash]);
      proxy.storageClass(key, "STANDARD");
      proxy.pass();
      expect(await restore(caller, listing(hash))).toMatchObject({
        blobs_missing: [],
      });
      expect(await reads(await everythingClient(next), hash)).toBe(true);
      expect(await reads(caller, hash)).toBe(false);
      expect(first.blobs_not_lent).toBe(1);
      await next.stop();
      await proxy.close();
    },
    2 * FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "is counted where an app restores its own archive onto a new instance, and lends from a backup",
    async ({ signal }) => {
      const [file] = await inTheStore(1, signal);
      const { hash, note } = file!;
      const exporter = await signedInApp(origin, NOTES);
      const exported = await exporter.exportArchive({ files: "false" });
      expect(exported.status, JSON.stringify(exported.error)).toBe(200);
      const lent = new Set(
        archiveLines(exported.data, "items").flatMap(
          (line) => (line as { lending_blobs: string[] }).lending_blobs,
        ),
      );
      expect(lent).toContain(hash);
      const backup = await backedUp(await everythingClient(origin));

      const byArchive = await boot("by-archive");
      const sender = await signedInApp(byArchive, NOTES);
      expect(await restore(sender, exported.data)).toMatchObject({
        blobs_missing: [],
        blobs_not_lent: lent.size,
      });
      expect((await sender.getItem(note)).status).toBe(200);
      expect(await reads(sender, hash)).toBe(false);

      const byBackup = await boot("by-backup");
      const caller = await signedInApp(byBackup, NOTES);
      const answer = await caller.restoreBackup(
        backup.instance_id,
        backup.name,
      );
      expect(answer.status, JSON.stringify(answer.error)).toBe(200);
      expect(answer.data).toMatchObject({
        blobs_missing: [],
        blobs_not_lent: 0,
      });
      expect(await reads(caller, hash)).toBe(true);
    },
    3 * FRESH_SERVER_TIMEOUT_MS,
  );
});

describe("a file a backup lists as lent", () => {
  it("lends whatever the caller reads, where the same archive sent lends nothing", async () => {
    const file = await uploaded(owner);
    await fileOf(file.hash);
    const note = await make("core.note", { title: "n", body: file.hash });
    const caller = await app("core.note:read backups.manage");
    expect(await reads(caller, file.hash)).toBe(true);
    const backup = await backedUp();
    const exported = await owner.exportArchive({ files: "false" });

    await purge(note.id);
    expect(await reads(caller, file.hash)).toBe(false);
    expect((await restore(caller, exported.data)).blobs_not_lent).toBe(1);
    expect((await caller.getItem(note.id)).status).toBe(200);
    expect(await reads(caller, file.hash)).toBe(false);

    await purge(note.id);
    const answer = await caller.restoreBackup(backup.instance_id, backup.name);
    expect(answer.status, JSON.stringify(answer.error)).toBe(200);
    expect(answer.data).toMatchObject({ imported: 1, blobs_not_lent: 0 });
    expect(await reads(caller, file.hash)).toBe(true);
  });
});

describe("the owner's whole backup", () => {
  it(
    "comes back over the same instance after a purge and onto a new one, for the command line's scopes and for an app that reads only notes",
    async () => {
      const file = await uploaded(owner);
      const held = await fileOf(file.hash);
      const note = await make("core.note", { title: "Whole", body: file.hash });
      const task = await make("core.task", { title: "Whole" });
      for (const [from_id, to_id, edge_type] of [
        [task.id, note.id, "parent-of"],
        [note.id, held.id, "references"],
      ] as const) {
        const drawn = await owner.createEdge({ from_id, to_id, edge_type });
        expect(drawn.status, JSON.stringify(drawn.error)).toBe(201);
      }
      const backup = await backedUp();
      const scopes = [COMMAND_LINE, "core.note:read backups.manage"];
      for (const scope of scopes) {
        const caller = await app(scope);
        await purge(note.id);
        const over = await caller.restoreBackup(
          backup.instance_id,
          backup.name,
        );
        expect(over.status, JSON.stringify(over.error)).toBe(200);
        expect(over.data, scope).toMatchObject({
          imported: 1,
          edges_imported: 2,
          blobs_missing: [],
          blobs_not_lent: 0,
        });
        expect((await caller.getItem(note.id)).status).toBe(200);
        expect(await reads(caller, file.hash), scope).toBe(true);
      }

      const everything = await owner.exportArchive({ state: "any" });
      const lines = (archive: Uint8Array, name: "items" | "edges") =>
        archiveLines(archive, name).filter(
          // Each sign-in is an item of its own, which a restore revokes.
          (line) => !JSON.stringify(line).includes('"system.connection"'),
        );
      const last = await backedUp();
      for (const scope of scopes) {
        const destination = await bootFreshServer("restore-file-access-new", {
          ...DISK_ONLY,
          MARFA_BACKUP_PATH: backups,
          MARFA_BACKUP_INTERVAL_SECONDS: "0",
        });
        try {
          const caller = await signedInApp(destination, scope);
          const moved = await caller.restoreBackup(last.instance_id, last.name);
          expect(moved.status, JSON.stringify(moved.error)).toBe(200);
          expect(moved.data, scope).toMatchObject({
            duplicates: 0,
            edges_skipped: 0,
            blobs_not_lent: 0,
          });
          const there = await (
            await everythingClient(destination)
          ).exportArchive({ state: "any" });
          for (const name of ["items", "edges"] as const) {
            expect(lines(there.data, name), `${scope} ${name}`).toEqual(
              lines(everything.data, name),
            );
          }
          expect(await reads(caller, file.hash), scope).toBe(true);
        } finally {
          await destination.stop();
        }
      }
    },
    3 * FRESH_SERVER_TIMEOUT_MS,
  );
});
