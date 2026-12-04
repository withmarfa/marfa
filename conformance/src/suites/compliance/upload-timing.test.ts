import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { v7 as uuidv7 } from "uuid";
import type { MarfaClient } from "../../client/api.js";
import { itemsArchive, blobHash } from "../../utils/archive.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { clientsFor, DISK_ONLY } from "../../utils/own-blob-server.js";
import { inParts, pause, slowPost } from "../../utils/slow-body.js";
import { pollUntil } from "../../utils/wait.js";

// A server of its own with an idle limit of 3 seconds, so each part comes well inside it and a stall is ended quickly. The private control socket is the door, because a fixture can hold a request on it longer than its 30-second request deadline without waiting for the public listener's 180. A server that checks a 30-second deadline every 30 seconds cuts the body at the second check, a minute in, so the long case runs 66 seconds, a part every 2 seconds.
const IDLE_MS = 3000;
const PARTS = 33;
const GAP_MS = 2000;
const HEADERS = { "content-type": "application/octet-stream" };

let server: FreshServer;
let management: MarfaClient;
let working: MarfaClient;
// The two long uploads run together, so the file waits 66 seconds once; the blob starts a part later and ends only after the restore has answered, as a write that lands while a restore writes is refused.
let longRestore: Promise<Long>;
let longBlob: Promise<Long>;
const longRestoreId = uuidv7();
const longBlobBytes = Buffer.from("a blob sent a part at a time ".repeat(2000));

beforeAll(async () => {
  server = await bootFreshServer("upload-timing", {
    ...DISK_ONLY,
    MARFA_TEST_TUNING: `upload_idle_ms=${String(IDLE_MS)}`,
  });
  ({ operator: management, working } = clientsFor(server));
  longRestore = sendSlowly(
    "/restore",
    { "content-type": "application/x-tar" },
    noteArchive(longRestoreId, "restored after a long upload"),
  );
  longBlob = pause(GAP_MS).then(() =>
    sendSlowly("/blobs", HEADERS, longBlobBytes, longRestore),
  );
  // A fixture that fails before it awaits them must not leave them unhandled.
  longRestore.catch(() => undefined);
  longBlob.catch(() => undefined);
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server.stop();
}, FRESH_SERVER_TIMEOUT_MS);

function spooled(): Promise<string[]> {
  return server.scratch();
}

function noteArchive(id: string, body: string): Uint8Array {
  return itemsArchive([
    {
      id,
      type: "core.note",
      properties: { body },
      source: "upload-timing",
    },
  ]);
}

/** A blob of its own, so no case finds another's bytes already stored. */
function blobOf(seed: string): Uint8Array {
  return Buffer.from(seed.repeat(2000));
}

interface Long {
  started: number;
  finished: number;
  status: number;
  body: string;
}

async function sendSlowly(
  path: string,
  headers: Record<string, string>,
  body: Uint8Array,
  after?: Promise<unknown>,
): Promise<Long> {
  const upload = slowPost({ socketPath: server.controlSocket }, path, headers);
  const started = Date.now();
  for (const part of inParts(body, PARTS)) {
    await upload.write(part);
    await pause(GAP_MS);
  }
  await after?.catch(() => undefined);
  upload.end();
  const answered = await upload.answered;
  return { started, finished: Date.now(), ...answered };
}

describe("a body that takes longer than the fixed request deadline", () => {
  it("restores an archive whose body takes 66 seconds to arrive, a part at a time", async () => {
    const answered = await longRestore;
    expect(answered.finished - answered.started).toBeGreaterThan(60_000);
    expect(answered.status, answered.body).toBe(200);
    expect(JSON.parse(answered.body)).toMatchObject({ imported: 1 });
    expect((await working.getItem(longRestoreId)).status).toBe(200);
  }, 120_000);

  it("stores a blob whose body takes 66 seconds to arrive, a part at a time", async () => {
    const answered = await longBlob;
    expect(answered.finished - answered.started).toBeGreaterThan(60_000);
    expect(answered.status, answered.body).toBe(201);
    expect(JSON.parse(answered.body)).toMatchObject({
      hash: blobHash(longBlobBytes),
      size_bytes: longBlobBytes.length,
    });
    expect(
      (await management.downloadBlob(blobHash(longBlobBytes))).status,
    ).toBe(200);
  }, 120_000);
});

describe("a body that stops arriving", () => {
  it("ends a restore with 408 request_timeout, writes nothing and removes what it spooled", async ({
    signal,
  }) => {
    const id = uuidv7();
    const archive = noteArchive(id, "never finished arriving");
    const parts = inParts(archive, 4);
    const upload = slowPost({ socketPath: server.controlSocket }, "/restore", {
      "content-type": "application/x-tar",
    });
    for (const part of parts.slice(0, 3)) await upload.write(part);
    // The witness for the absence below: the part that arrived is on disk.
    await pollUntil(
      "the part of the archive to be spooled",
      () => spooled().then((files) => (files.length > 0 ? true : undefined)),
      signal,
    );
    const answered = await upload.answered;
    expect(answered.status, answered.body).toBe(408);
    expect(JSON.parse(answered.body).error.code).toBe("request_timeout");
    expect((await working.getItem(id)).status).toBe(404);
    await pollUntil(
      "the spool to empty",
      () => spooled().then((files) => (files.length === 0 ? true : undefined)),
      signal,
    );

    // The same archive, whole, restores: it was the stall that stopped it.
    const whole = slowPost({ socketPath: server.controlSocket }, "/restore", {
      "content-type": "application/x-tar",
    });
    await whole.write(archive);
    whole.end();
    expect((await whole.answered).status).toBe(200);
    expect((await working.getItem(id)).status).toBe(200);
  });

  it("ends a blob upload with 408 request_timeout and stores no blob, neither whole nor as far as it got", async ({
    signal,
  }) => {
    const bytes = blobOf("a blob that stopped arriving ");
    const parts = inParts(bytes, 4);
    const arrived = Buffer.concat(parts.slice(0, 3));
    const upload = slowPost(
      { socketPath: server.controlSocket },
      "/blobs",
      HEADERS,
    );
    for (const part of parts.slice(0, 3)) await upload.write(part);
    await pollUntil(
      "the part of the blob to be spooled",
      () => spooled().then((files) => (files.length > 0 ? true : undefined)),
      signal,
    );
    const answered = await upload.answered;
    expect(answered.status, answered.body).toBe(408);
    expect(JSON.parse(answered.body).error.code).toBe("request_timeout");
    expect((await management.downloadBlob(blobHash(bytes))).status).toBe(404);
    expect((await management.downloadBlob(blobHash(arrived))).status).toBe(404);
    await pollUntil(
      "the spool to empty",
      () => spooled().then((files) => (files.length === 0 ? true : undefined)),
      signal,
    );

    // The same bytes, whole, are stored: the stall alone kept them out.
    const whole = slowPost(
      { socketPath: server.controlSocket },
      "/blobs",
      HEADERS,
    );
    await whole.write(bytes);
    whole.end();
    expect((await whole.answered).status).toBe(201);
    expect((await management.downloadBlob(blobHash(bytes))).status).toBe(200);
  });
});
