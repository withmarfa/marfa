import { randomBytes } from "node:crypto";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import { readLineFile } from "../../utils/archive.js";
import {
  approvedApp,
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { clientsFor, DISK_ONLY } from "../../utils/own-blob-server.js";
import { pollUntil } from "../../utils/wait.js";

// Socket buffers can absorb the whole export before revocation, so hold it at a check.
const NOTES = 800;
const NOTE_BYTES = 30 * 1024;
const BLOB_BYTES = 24 * 1024 * 1024;
const FIRST_PART = 256 * 1024;
// Leave a readable prefix and unsent data on either side of the hold.
const HELD_AT = { ndjson: 1, archive: 8, blob: 10 } as const;
const TEST_MS = 180_000;

let server: FreshServer;
let working: MarfaClient;
let keys = 0;

beforeAll(async () => {
  server = await bootFreshServer("export-credential", DISK_ONLY);
  ({ working } = clientsFor(server));
  for (let first = 0; first < NOTES; first += 25) {
    const made = await working.bulkItems(
      Array.from({ length: 25 }, (_, at) => ({
        type: "core.note",
        properties: {
          body: randomBytes(NOTE_BYTES).toString("base64"),
          title: `note ${String(first + at)}`,
        },
      })),
    );
    expect(made.status, JSON.stringify(made.error)).toBe(200);
  }
  const blob = await working.uploadBlob(
    new Uint8Array(randomBytes(BLOB_BYTES)),
    "application/octet-stream",
  );
  expect(blob.status, JSON.stringify(blob.error)).toBe(201);
  const file = await working.createItem({
    type: "core.file",
    properties: {
      blob_ref: blob.data.hash,
      mime_type: "application/octet-stream",
    },
  });
  expect(file.status, JSON.stringify(file.error)).toBe(201);
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server.clearFault();
  await server.stop();
}, FRESH_SERVER_TIMEOUT_MS);

interface Scoped {
  id: string;
  key: string;
}

async function mint(
  typePermissions: Record<string, string>,
  expiresAt?: string,
): Promise<Scoped> {
  keys += 1;
  const minted = await working.createKey({
    label: `export-credential-${String(keys)}`,
    source: `export-credential-${String(keys)}`,
    type_permissions: typePermissions,
    permissions: [],
    ...(expiresAt && { expires_at: expiresAt }),
  });
  expect(minted.status, JSON.stringify(minted.error)).toBe(201);
  return { id: minted.data.id, key: minted.data.key };
}

async function connectedApp(): Promise<{
  token: string;
  disconnect: () => Promise<void>;
}> {
  const { token, clientId } = await approvedApp(server, ["core.note:read"]);
  const headers = { authorization: `Bearer ${server.managementKey}` };
  return {
    token,
    async disconnect() {
      const listed = await fetch(`${server.apiUrl}/grants`, { headers });
      const { data } = (await listed.json()) as {
        data: { id: string; client_id: string }[];
      };
      const grant = data.find((one) => one.client_id === clientId);
      expect(grant, "the approved app is not listed").toBeDefined();
      const revoked = await fetch(`${server.apiUrl}/grants/${grant!.id}`, {
        method: "DELETE",
        headers,
      });
      expect(revoked.status).toBe(200);
    },
  };
}

const readsNotes = () => mint({ "core.note": "read", "core.task": "read" });

function open(format: "ndjson" | "archive", type: string, key: string) {
  return fetch(`${server.apiUrl}/export?format=${format}&type=${type}`, {
    headers: { Authorization: `Bearer ${key}` },
  });
}

interface Taken {
  bytes: Buffer;
  failed: boolean;
}

async function readToEnd(
  reader: ReadableStreamDefaultReader<Uint8Array>,
  chunks: Buffer[],
): Promise<boolean> {
  try {
    for (;;) {
      const { done, value } = await reader.read();
      if (done) return false;
      chunks.push(Buffer.from(value));
    }
  } catch {
    return true;
  }
}

async function firstPartTaken(
  chunks: Buffer[],
  signal: AbortSignal,
): Promise<void> {
  await pollUntil(
    "the export's first part to arrive before the hold",
    () =>
      chunks.reduce((sum, chunk) => sum + chunk.length, 0) >= FIRST_PART
        ? true
        : undefined,
    signal,
    20,
  );
}

async function takeAcross(
  signal: AbortSignal,
  opened: () => Promise<Response>,
  heldAt: number,
  change: () => Promise<unknown>,
): Promise<Taken> {
  const chunks: Buffer[] = [];
  await server.setFault(`hold:export-check=${String(heldAt)}`);
  let reading: Promise<boolean> | undefined;
  try {
    const response = await opened();
    expect(response.status).toBe(200);
    reading = readToEnd(response.body!.getReader(), chunks);
    await server.waitForHold("hold:export-check", signal);
    await firstPartTaken(chunks, signal);
    await change();
  } finally {
    await server.clearFault("hold:export-check");
  }
  const failed = await reading;
  return { bytes: Buffer.concat(chunks), failed };
}

const standing = () => Promise.resolve();

const noteLines = (bytes: Buffer) =>
  bytes
    .toString("utf8")
    .split("\n")
    .filter((line) => line.startsWith('{"item"')).length;

function archivedNotes(bytes: Buffer): number {
  const items = readLineFile(new Uint8Array(bytes), "items");
  return (items ?? "").trim().split("\n").length;
}

describe("an ndjson export held partway", () => {
  it("arrives whole when its credential stands, which is the witness for the cases below", async ({
    signal,
  }) => {
    const { key } = await readsNotes();
    const taken = await takeAcross(
      signal,
      () => open("ndjson", "core.note", key),
      HELD_AT.ndjson,
      standing,
    );
    expect(taken.failed).toBe(false);
    expect(noteLines(taken.bytes)).toBe(NOTES);
  });

  it(
    "ends with an error when its key is revoked",
    async ({ signal }) => {
      const { id, key } = await readsNotes();
      const taken = await takeAcross(
        signal,
        () => open("ndjson", "core.note", key),
        HELD_AT.ndjson,
        async () => {
          expect((await working.revokeKey(id)).status).toBe(200);
        },
      );
      expect(taken.failed).toBe(true);
      expect(noteLines(taken.bytes)).toBeLessThan(NOTES);
    },
    TEST_MS,
  );

  it(
    "ends with an error when the app that opened it is disconnected",
    async ({ signal }) => {
      const app = await connectedApp();
      const taken = await takeAcross(
        signal,
        () => open("ndjson", "core.note", app.token),
        HELD_AT.ndjson,
        app.disconnect,
      );
      expect(taken.failed).toBe(true);
      expect(noteLines(taken.bytes)).toBeLessThan(NOTES);
    },
    TEST_MS,
  );

  it(
    "ends with an error when its key passes its expiry",
    async ({ signal }) => {
      const hour = 60 * 60 * 1000;
      const { key } = await mint(
        { "core.note": "read" },
        new Date(Date.now() + server.clockOffsetMs + hour).toISOString(),
      );
      const taken = await takeAcross(
        signal,
        () => open("ndjson", "core.note", key),
        HELD_AT.ndjson,
        async () => {
          await server.advanceClock(2 * hour);
        },
      );
      expect(taken.failed).toBe(true);
      expect(noteLines(taken.bytes)).toBeLessThan(NOTES);
    },
    TEST_MS,
  );

  it(
    "ends with an error when its key is narrowed to types the export does not carry",
    async ({ signal }) => {
      const { id, key } = await readsNotes();
      const taken = await takeAcross(
        signal,
        () => open("ndjson", "core.note", key),
        HELD_AT.ndjson,
        async () => {
          const narrowed = await working.updateKey(id, {
            type_permissions: { "core.task": "read" },
          });
          expect(narrowed.status, JSON.stringify(narrowed.error)).toBe(200);
        },
      );
      expect(taken.failed).toBe(true);
      expect(noteLines(taken.bytes)).toBeLessThan(NOTES);
    },
    TEST_MS,
  );

  it(
    "arrives whole when its key is narrowed to what the export still carries",
    async ({ signal }) => {
      const { id, key } = await readsNotes();
      const taken = await takeAcross(
        signal,
        () => open("ndjson", "core.note", key),
        HELD_AT.ndjson,
        async () => {
          const narrowed = await working.updateKey(id, {
            type_permissions: { "core.note": "read" },
          });
          expect(narrowed.status, JSON.stringify(narrowed.error)).toBe(200);
        },
      );
      expect(taken.failed).toBe(false);
      expect(noteLines(taken.bytes)).toBe(NOTES);
    },
    TEST_MS,
  );
});

describe("an archive export held partway", () => {
  it(
    "arrives whole when its credential stands, which is the witness for the cases below",
    async ({ signal }) => {
      const { key } = await readsNotes();
      const taken = await takeAcross(
        signal,
        () => open("archive", "core.note", key),
        HELD_AT.archive,
        standing,
      );
      expect(taken.failed).toBe(false);
      expect(archivedNotes(taken.bytes)).toBe(NOTES);
    },
    TEST_MS,
  );

  it(
    "ends with an error when its key is revoked",
    async ({ signal }) => {
      const { id, key } = await readsNotes();
      const taken = await takeAcross(
        signal,
        () => open("archive", "core.note", key),
        HELD_AT.archive,
        async () => {
          expect((await working.revokeKey(id)).status).toBe(200);
        },
      );
      expect(taken.failed).toBe(true);
      expect(() => archivedNotes(taken.bytes)).toThrow();
    },
    TEST_MS,
  );

  it(
    "ends with an error when the app that opened it is disconnected",
    async ({ signal }) => {
      const app = await connectedApp();
      const taken = await takeAcross(
        signal,
        () => open("archive", "core.note", app.token),
        HELD_AT.archive,
        app.disconnect,
      );
      expect(taken.failed).toBe(true);
      expect(() => archivedNotes(taken.bytes)).toThrow();
    },
    TEST_MS,
  );

  it(
    "ends with an error when its key passes its expiry",
    async ({ signal }) => {
      const hour = 60 * 60 * 1000;
      const { key } = await mint(
        { "core.note": "read" },
        new Date(Date.now() + server.clockOffsetMs + hour).toISOString(),
      );
      const taken = await takeAcross(
        signal,
        () => open("archive", "core.note", key),
        HELD_AT.archive,
        async () => {
          await server.advanceClock(2 * hour);
        },
      );
      expect(taken.failed).toBe(true);
      expect(() => archivedNotes(taken.bytes)).toThrow();
    },
    TEST_MS,
  );

  it(
    "ends with an error when its key is narrowed to types the export does not carry",
    async ({ signal }) => {
      const { id, key } = await readsNotes();
      const taken = await takeAcross(
        signal,
        () => open("archive", "core.note", key),
        HELD_AT.archive,
        async () => {
          const narrowed = await working.updateKey(id, {
            type_permissions: { "core.task": "read" },
          });
          expect(narrowed.status, JSON.stringify(narrowed.error)).toBe(200);
        },
      );
      expect(taken.failed).toBe(true);
      expect(() => archivedNotes(taken.bytes)).toThrow();
    },
    TEST_MS,
  );

  it(
    "arrives whole when its key is narrowed to what the export still carries",
    async ({ signal }) => {
      const { id, key } = await readsNotes();
      const taken = await takeAcross(
        signal,
        () => open("archive", "core.note", key),
        HELD_AT.archive,
        async () => {
          const narrowed = await working.updateKey(id, {
            type_permissions: { "core.note": "read" },
          });
          expect(narrowed.status, JSON.stringify(narrowed.error)).toBe(200);
        },
      );
      expect(taken.failed).toBe(false);
      expect(archivedNotes(taken.bytes)).toBe(NOTES);
    },
    TEST_MS,
  );

  it(
    "ends with an error when its key is revoked while a blob is being sent",
    async ({ signal }) => {
      const { id, key } = await mint({ "core.file": "read" });
      const witness = await takeAcross(
        signal,
        () => open("archive", "core.file", key),
        HELD_AT.blob,
        standing,
      );
      expect(witness.failed).toBe(false);
      expect(witness.bytes.length).toBeGreaterThan(BLOB_BYTES);

      const taken = await takeAcross(
        signal,
        () => open("archive", "core.file", key),
        HELD_AT.blob,
        async () => {
          expect((await working.revokeKey(id)).status).toBe(200);
        },
      );
      expect(taken.failed).toBe(true);
      expect(taken.bytes.length).toBeLessThan(witness.bytes.length);
    },
    TEST_MS,
  );

  it(
    "is refused 401 when its key is revoked while the selection is read",
    async ({ signal }) => {
      const { id, key } = await readsNotes();
      await server.setFault("hold:export-page=1");
      const pending = open("archive", "core.note", key);
      try {
        await server.waitForHold("hold:export-page", signal);
        expect((await working.revokeKey(id)).status).toBe(200);
      } finally {
        await server.clearFault();
      }
      const response = await pending;
      expect(response.status).toBe(401);
      await response.arrayBuffer();
    },
    TEST_MS,
  );
});
