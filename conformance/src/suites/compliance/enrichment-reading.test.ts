// Boots a server of its own and restarts it to switch a limit, OCR or enrichment.
import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { crc32, deflateSync } from "node:zlib";
import { MarfaClient } from "../../client/api.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { callTool, connectMcp } from "../../utils/mcp.js";
import { QUIET_SCHEDULE, quiet, runJob } from "../../utils/moved-clock.js";
import {
  DOCX_MIME,
  docx,
  longParagraph,
} from "../../utils/office-documents.js";

const BOOT_HOOK_MS = 2 * FRESH_SERVER_TIMEOUT_MS;

const MIB = 1024 * 1024;

let server: FreshServer;
let client: MarfaClient;
let operator: MarfaClient;
let unread: string[];

function clients(): void {
  client = new MarfaClient({
    baseUrl: server.apiUrl,
    apiKey: server.workingKey,
  });
  operator = new MarfaClient({
    baseUrl: server.apiUrl,
    apiKey: server.managementKey,
  });
}

beforeAll(async () => {
  const signal = AbortSignal.timeout(BOOT_HOOK_MS);

  server = await bootFreshServer("enrichment-reading", {
    ...QUIET_SCHEDULE,
    // A second store would keep the copy a test takes from the disk.
    MARFA_OBJECT_STORE_BUCKET: "",
    MARFA_ENRICHMENT_ENABLED: "true",
    MARFA_ENRICHMENT_OCR_ENABLED: "true",
    MARFA_ENRICHMENT_MAX_ATTEMPTS: "2",
    MARFA_ENRICHMENT_MAX_BLOB_BYTES: String(4 * MIB),
    MARFA_ENRICHMENT_MAX_INFLATED_BYTES: String(MIB),
    MARFA_ENRICHMENT_MAX_MEMORY_BYTES: String(64 * MIB),
  });
  clients();
  // Every sweep below is run by hand, so the scheduler's first one is spent here.
  await quiet(server, ["enrichment-sweep"], signal);
  const root = await client.root();
  expect(root.status).toBe(200);
  unread = root.data.unread_types;
}, BOOT_HOOK_MS);

afterAll(async () => {
  await server?.stop();
}, 2 * FRESH_SERVER_TIMEOUT_MS);

async function restart(env: Record<string, string>): Promise<void> {
  await server.restart({ env });
  clients();
}

async function drained(
  env: Record<string, string>,
  signal: AbortSignal,
): Promise<void> {
  await restart(env);
  let left: unknown[];
  do {
    left = Object.values((await sweep(signal)) as Record<string, number>);
  } while (left.some((count) => count !== 0));
}

function chunk(name: string, data: Buffer): Buffer {
  const body = Buffer.concat([Buffer.from(name), data]);
  const framed = Buffer.alloc(body.length + 8);
  framed.writeUInt32BE(data.length, 0);
  body.copy(framed, 4);
  framed.writeUInt32BE(crc32(body), body.length + 4);
  return framed;
}

function blankPicture(width: number, height = 100): Buffer {
  const header = Buffer.alloc(13);
  header.writeUInt32BE(width, 0);
  header.writeUInt32BE(height, 4);
  header.set([8, 0, 0, 0, 0], 8);
  const row = Buffer.concat([Buffer.from([0]), Buffer.alloc(width, 0xff)]);
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk("IHDR", header),
    chunk("IDAT", deflateSync(Buffer.concat(Array(height).fill(row)))),
    chunk("IEND", Buffer.alloc(0)),
  ]);
}

async function upload(bytes: Uint8Array, mime: string): Promise<string> {
  const uploaded = await client.uploadBlob(bytes, mime);
  expect(uploaded.status).toBe(201);
  return uploaded.data.hash;
}

async function fileItem(
  bytes: Uint8Array,
  mime: string,
  type = "core.file",
): Promise<string> {
  const hash = await upload(bytes, mime);
  const created = await client.createItem({
    type,
    properties: { blob_ref: hash, mime_type: mime },
  });
  expect(created.status, JSON.stringify(created.error)).toBe(201);
  return created.data.item.id;
}

async function answer(
  id: string,
  query = "?include=reading",
  by = client,
): Promise<{
  reading?: unknown;
  item: { properties: Record<string, unknown> };
}> {
  const read = await by.rawRequest<{
    reading?: unknown;
    item: { properties: Record<string, unknown> };
  }>(`/items/${id}${query}`);
  expect(read.status, JSON.stringify(read.error)).toBe(200);
  return read.data;
}

async function reading(id: string): Promise<unknown> {
  return (await answer(id)).reading;
}

function wav(seconds: number): Buffer {
  const samples = 8000 * seconds;
  const bytes = Buffer.alloc(44 + samples, 0x80);
  bytes.write("RIFF", 0, "ascii");
  bytes.writeUInt32LE(bytes.length - 8, 4);
  bytes.write("WAVEfmt ", 8, "ascii");
  bytes.writeUInt32LE(16, 16);
  bytes.writeUInt16LE(1, 20);
  bytes.writeUInt16LE(1, 22);
  bytes.writeUInt32LE(8000, 24);
  bytes.writeUInt32LE(8000, 28);
  bytes.writeUInt16LE(1, 32);
  bytes.writeUInt16LE(8, 34);
  bytes.write("data", 36, "ascii");
  bytes.writeUInt32LE(samples, 40);
  return bytes;
}

async function fill(
  id: string,
  properties: Record<string, unknown>,
): Promise<void> {
  const held = await client.getItem(id);
  const changed = await client.rawRequest(`/items/${id}`, {
    method: "PATCH",
    body: { properties, version: held.data.item.version },
  });
  expect(changed.status, JSON.stringify(changed.error)).toBe(200);
}

async function asked(id: string): Promise<Record<string, unknown>> {
  const mcp = await connectMcp(server.apiUrl, server.workingKey);
  try {
    const got = await callTool(mcp, "marfa_get", { ids: [id] });
    expect(got.isError, got.text).toBe(false);
    return (got.body.items as Record<string, unknown>[])[0]!;
  } finally {
    await mcp.close();
  }
}

async function sweep(signal: AbortSignal) {
  const run = await runJob(server, "enrichment-sweep", signal);
  expect(run.outcome, run.error ?? "").toBe("succeeded");
  return run.result;
}

const waiting = { state: "waiting" };
const read = { state: "read" };
const filled = { state: "filled" };
const notRead = (reason: string, limit?: string) => ({
  state: "not_read",
  reason,
  ...(limit !== undefined && { limit }),
});

describe("what a file item says became of its bytes", () => {
  it("names the types it reads no text from, at the root and in its log", async ({
    signal,
  }) => {
    const lines = (await server.output()).split("\n");
    const picture = await fileItem(
      readFileSync(
        fileURLToPath(new URL("./fixtures/ocr-sample.png", import.meta.url)),
      ),
      "image/png",
      "core.file.image",
    );
    await sweep(signal);
    const text = (await answer(picture)).item.properties.extracted_text;

    if (unread.length === 0) {
      expect(String(text)).toMatch(/\w/);
      expect(await reading(picture)).toEqual(read);
    } else {
      expect(unread).toEqual(
        expect.arrayContaining(["application/pdf", "image/png"]),
      );
      expect(text).toBeUndefined();
      expect(await reading(picture)).toEqual(notRead("ocr"));
      expect(
        lines.filter((line) => unread.every((type) => line.includes(type))),
      ).not.toEqual([]);
    }
  }, 240_000);

  it("says a file is waiting, then read, and says nothing unless asked", async ({
    signal,
  }) => {
    const text = await fileItem(Buffer.from("a quokka"), "text/plain");
    const blank = await fileItem(
      blankPicture(200),
      "image/png",
      "core.file.image",
    );
    const note = await client.createItem({
      type: "core.note",
      properties: { body: "not a file" },
    });
    expect(note.status).toBe(201);

    expect(await reading(text)).toEqual(waiting);
    expect((await asked(text)).reading).toEqual(waiting);
    expect(await reading(note.data.item.id)).toBeUndefined();

    await sweep(signal);

    expect(await asked(text)).not.toHaveProperty("reading");

    expect(await reading(text)).toEqual(read);
    expect((await answer(text)).item.properties.extracted_text).toBe(
      "a quokka",
    );
    expect(await answer(text, "")).not.toHaveProperty("reading");
    expect(await reading(blank)).toEqual(
      unread.includes("image/png") ? notRead("ocr") : read,
    );
    expect(
      (await answer(blank)).item.properties.extracted_text,
    ).toBeUndefined();

    const minted = await client.createKey({
      label: "reads files only",
      source: "enrichment-reading-reader",
      type_permissions: { "core.file": "read" },
    });
    expect(minted.ok, JSON.stringify(minted.error)).toBe(true);
    const reader = new MarfaClient({
      baseUrl: server.apiUrl,
      apiKey: minted.data.key,
    });
    expect((await answer(text, "?include=reading", reader)).reading).toEqual(
      read,
    );
  }, 240_000);

  it("names why a file was not read", async ({ signal }) => {
    const archive = await fileItem(
      Buffer.from("PK not read"),
      "application/zip",
    );
    const locked = await fileItem(
      readFileSync(
        fileURLToPath(new URL("./fixtures/encrypted.pdf", import.meta.url)),
      ),
      "application/pdf",
    );
    const inflates = await fileItem(docx(longParagraph(2 * MIB)), DOCX_MIME);
    const huge = await fileItem(
      blankPicture(5000, 5000),
      "image/png",
      "core.file.image",
    );
    const large = await fileItem(Buffer.alloc(5 * MIB, "a"), "text/plain");
    const broken = await fileItem(Buffer.from("not a document"), DOCX_MIME);
    const largePdf = await fileItem(
      Buffer.alloc(5 * MIB, "p"),
      "application/pdf",
    );
    const lostBytes = Buffer.from("bytes the store loses");
    const lost = await fileItem(lostBytes, "text/plain");
    const lostHash = (await answer(lost)).item.properties.blob_ref as string;
    await server.setFault(`lose:blob=${lostHash}`);
    expect((await runJob(server, "blob-integrity", signal)).outcome).toBe(
      "succeeded",
    );

    await sweep(signal);

    expect(await reading(archive)).toEqual(notRead("unsupported"));
    expect(await reading(locked)).toEqual(
      notRead(unread.includes("application/pdf") ? "unsupported" : "encrypted"),
    );
    expect(await reading(inflates)).toEqual(notRead("over_limit", "inflated"));
    expect(await reading(large)).toEqual(notRead("over_limit", "blob"));
    expect(await reading(largePdf)).toEqual(
      unread.includes("application/pdf")
        ? notRead("unsupported")
        : notRead("over_limit", "blob"),
    );
    expect(await reading(huge)).toEqual(
      unread.includes("image/png")
        ? notRead("ocr")
        : notRead("over_limit", "memory"),
    );
    expect(await reading(lost)).toEqual(notRead("missing"));
    expect(await reading(broken)).toEqual(waiting);

    await sweep(signal);
    expect(await reading(broken)).toEqual(notRead("failed"));

    await server.clearFault();
    await restart({
      MARFA_ENRICHMENT_MAX_INFLATED_BYTES: String(64 * MIB),
    });
    expect(await reading(inflates)).toEqual(waiting);
    expect(await reading(locked)).not.toEqual(waiting);
    await sweep(signal);
    expect(await reading(inflates)).toEqual(read);
  }, 240_000);

  it("says a file already holding what a reading gives was filled", async ({
    signal,
  }) => {
    const given = { extracted_text: "the client's own words" };
    const holding = async (bytes: Uint8Array, mime: string) => {
      const hash = await upload(bytes, mime);
      const created = await client.createItem({
        type: "core.file",
        properties: { blob_ref: hash, mime_type: mime, ...given },
      });
      expect(created.status, JSON.stringify(created.error)).toBe(201);
      return created.data.item.id;
    };
    const locked = await holding(
      readFileSync(
        fileURLToPath(new URL("./fixtures/encrypted.pdf", import.meta.url)),
      ),
      "application/pdf",
    );
    const plain = await holding(Buffer.from("never opened"), "text/plain");
    const gaveUp = await fileItem(Buffer.from("not a document"), DOCX_MIME);
    // The witness: the same sweep reads a file that holds nothing yet.
    const empty = await fileItem(Buffer.from("opened"), "text/plain");

    await sweep(signal);
    expect(await reading(empty)).toEqual(read);
    expect(await reading(locked)).toEqual(filled);
    expect(await reading(plain)).toEqual(filled);

    expect(await reading(gaveUp)).toEqual(waiting);
    expect((await asked(gaveUp)).reading).toEqual(waiting);
    await fill(gaveUp, given);
    await sweep(signal);
    expect(await reading(gaveUp)).toEqual(filled);
    expect(await asked(gaveUp)).not.toHaveProperty("reading");
  }, 240_000);

  it("says filled of a file once read that has nothing left to give", async ({
    signal,
  }) => {
    const id = await fileItem(
      Buffer.from("read, then relabeled"),
      "text/plain",
    );
    await sweep(signal);
    expect(await reading(id)).toEqual(read);

    await fill(id, { mime_type: "text/markdown" });
    expect(await reading(id)).toEqual(waiting);
    await sweep(signal);
    expect(await reading(id)).toEqual(filled);
  }, 240_000);

  it("says a file of a type no build reads text from is unsupported", async ({
    signal,
  }) => {
    const sound = await fileItem(wav(1), "audio/wav", "core.file.audio");
    const video = await fileItem(Buffer.from("no film"), "video/mp4");
    const heic = await fileItem(Buffer.from("no heic"), "image/heic");
    const avif = await fileItem(Buffer.from("no avif"), "image/avif");
    const unknown = await fileItem(
      Buffer.alloc(5 * MIB, "z"),
      "application/zip",
    );
    const largeDrawing = await fileItem(
      Buffer.alloc(5 * MIB, " "),
      "image/svg+xml",
    );
    const filledDrawing = await fileItem(
      Buffer.from('<svg xmlns="http://www.w3.org/2000/svg" id="filled"/>'),
      "image/svg+xml",
    );
    await fill(filledDrawing, { extracted_text: "a drawing" });
    const unnamed = await client.createItem({
      type: "core.file",
      properties: {
        blob_ref: await upload(wav(2), "audio/wav"),
        mime_type: " ",
      },
    });
    expect(unnamed.status, JSON.stringify(unnamed.error)).toBe(201);
    const all = [
      sound,
      video,
      heic,
      avif,
      unknown,
      largeDrawing,
      filledDrawing,
      unnamed.data.item.id,
    ];
    const unsupported = all.map(() => notRead("unsupported"));

    expect(await Promise.all(all.map(reading))).toEqual(unsupported);
    await sweep(signal);
    // The witness: the sweep did reach the sound, and took its length.
    expect((await answer(sound)).item.properties.duration).toBe(1);
    expect(await Promise.all(all.map(reading))).toEqual(unsupported);
  }, 240_000);

  it("counts a picture whose text was skipped as skipped", async ({
    signal,
  }) => {
    await drained({ MARFA_ENRICHMENT_OCR_ENABLED: "false" }, signal);
    const picture = await fileItem(
      blankPicture(201),
      "image/png",
      "core.file.image",
    );
    const drawing = await fileItem(
      Buffer.from('<svg xmlns="http://www.w3.org/2000/svg"/>'),
      "image/svg+xml",
      "core.file.image",
    );
    const text = await fileItem(Buffer.from("a wombat"), "text/plain");

    expect(await sweep(signal)).toEqual({
      extracted: 1,
      skipped: 2,
      failed: 0,
    });

    expect(await reading(drawing)).toEqual(notRead("unsupported"));
    expect(await reading(picture)).toEqual(notRead("ocr"));
    expect((await answer(picture)).item.properties.width).toBe(201);
    expect(await reading(text)).toEqual(read);
  }, 240_000);

  it("says a file is not read while enrichment is off", async ({ signal }) => {
    const before = await fileItem(Buffer.from("read before"), "text/plain");
    await sweep(signal);
    await restart({ MARFA_ENRICHMENT_ENABLED: "false" });
    const after = await fileItem(Buffer.from("added while off"), "text/plain");

    expect(await reading(after)).toEqual(notRead("disabled"));
    expect(await reading(before)).toEqual(read);
  }, 240_000);

  it("says a file named by a reference that does not lend is not lent", async () => {
    const hash = await upload(Buffer.from("never sent"), "text/plain");
    const minted = await client.createKey({
      label: "files and bookmarks",
      source: "enrichment-reading-planter",
      type_permissions: { "core.file": "write", "core.bookmark": "write" },
    });
    expect(minted.ok, JSON.stringify(minted.error)).toBe(true);
    const planter = new MarfaClient({
      baseUrl: server.apiUrl,
      apiKey: minted.data.key,
    });
    const bookmark = await planter.createItem({
      type: "core.bookmark",
      properties: {
        url: "https://example.com/planted",
        blob_ref: hash,
        mime_type: "text/plain",
      },
    });
    expect(bookmark.status, JSON.stringify(bookmark.error)).toBe(201);
    const id = bookmark.data.item.id;
    const retyped = await planter.rawRequest(`/items/${id}`, {
      method: "PATCH",
      body: {
        type: "core.file",
        retype: true,
        properties: {},
        version: bookmark.data.item.version,
      },
    });
    expect(retyped.ok, JSON.stringify(retyped.error)).toBe(true);

    expect(await reading(id)).toEqual(notRead("not_lent"));
  }, 120_000);

  it("says waiting while the last attempt is read, and failed once it is spent", async ({
    signal,
  }) => {
    await drained({ MARFA_ENRICHMENT_MAX_ATTEMPTS: "1" }, signal);
    const interrupted = await fileItem(
      Buffer.from("the server stops on this one"),
      "text/plain",
    );
    await server.setFault("hold:blob-read");
    const sweeping = operator
      .runHousekeeping("enrichment-sweep")
      .catch(() => undefined);
    await server.waitForHold("hold:blob-read", signal);

    expect(await reading(interrupted)).toEqual(waiting);

    await server.restart({
      signal: "SIGKILL",
      env: { MARFA_ENRICHMENT_MAX_ATTEMPTS: "1" },
    });
    await sweeping;
    clients();
    expect(await reading(interrupted)).toEqual(notRead("failed"));
  }, 240_000);
});
