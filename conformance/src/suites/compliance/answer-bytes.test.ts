import type { IncomingMessage } from "node:http";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { controlRequest } from "../../utils/control-request.js";
import { clientsFor, DISK_ONLY } from "../../utils/own-blob-server.js";
import { pause } from "../../utils/slow-body.js";
import { tuning } from "../../utils/tuning.js";
import { askUnread, readAnswer } from "../../utils/unread-answer.js";

const ROOM_WAIT_MS = 3000;
const CREDENTIAL_BYTES = 64 * 1024 * 1024;
/** Four of these fill a credential's room, and none is held whole by the sockets of a reader that has stopped. */
const LARGE = 16_300_000;
const FILLS = 4;
const PART = 90_000;

let server: FreshServer;
let large: string;
const hash = { of: "" };

beforeAll(async () => {
  server = await bootFreshServer("answer-bytes", {
    ...DISK_ONLY,
    ...tuning(`room_wait_ms=${String(ROOM_WAIT_MS)}`),
  });
  const count = Math.ceil(LARGE / PART);
  const properties = Object.fromEntries(
    Array.from({ length: count }, (_, at) => [
      `part_${String(at)}`,
      "a".repeat(PART),
    ]),
  );
  const { working } = clientsFor(server);
  const made = await working.bulkItems({
    items: [{ type: "core.note", properties: { ...properties, body: "x" } }],
  } as never);
  expect(made.status, JSON.stringify(made.error)).toBe(200);
  large = made.data.results[0]!.id!;
  const upload = await working.uploadBlob(
    Buffer.alloc(LARGE, "b"),
    "text/plain",
  );
  expect(upload.status).toBe(201);
  hash.of = upload.data.hash;
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server.stop();
}, FRESH_SERVER_TIMEOUT_MS);

async function keyOf(label: string): Promise<string> {
  const minted = await controlRequest(server.controlSocket, "/keys", {
    method: "POST",
    body: {
      label,
      source: `answer-bytes-${label}`,
      permissions: ["blobs.manage"],
      type_permissions: { "core.note": "write" },
    },
  });
  expect(minted.status, JSON.stringify(minted.body)).toBe(201);
  return minted.body.key as string;
}

const read = (key: string, path = `/items/${large}`) =>
  askUnread(server.apiUrl, "GET", path, key);

async function filled(key: string): Promise<IncomingMessage[]> {
  const unread = await Promise.all(
    Array.from({ length: FILLS }, () => read(key)),
  );
  for (const answer of unread) {
    expect(answer.statusCode).toBe(200);
    answer.pause();
  }
  return unread;
}

/** Whether the server has begun the answer yet. */
function watched(answer: Promise<IncomingMessage>): () => boolean {
  let begun = false;
  void answer.then(() => (begun = true));
  return () => begun;
}

const note = { type: "core.note", properties: { body: "small" } };

describe("the answers one credential has yet to read", () => {
  it("have the next one wait past 64 MiB until they are read, while another credential is answered", async () => {
    const [mine, other] = [await keyOf("waits"), await keyOf("other")];
    const [first, ...rest] = await filled(mine);
    const next = read(mine);
    const begun = watched(next);
    const others = await read(other);
    expect(others.statusCode).toBe(200);
    others.destroy();
    await pause(ROOM_WAIT_MS / 3);
    expect(begun()).toBe(false);

    expect((await readAnswer(first!)).whole).toBe(true);
    const answered = await next;
    expect(answered.statusCode).toBe(200);
    const { text, whole } = await readAnswer(answered);
    expect(whole).toBe(true);
    expect((JSON.parse(text) as { item: { id: string } }).item.id).toBe(large);
    for (const answer of rest) answer.destroy();
  }, 30_000);

  async function expectRefused(asked: Promise<IncomingMessage>): Promise<void> {
    const started = performance.now();
    const answer = await asked;
    expect(answer.statusCode).toBe(429);
    expect(performance.now() - started).toBeGreaterThan(ROOM_WAIT_MS - 100);
    expect(answer.headers["retry-after"]).toBe("5");
    const { text } = await readAnswer(answer);
    expect(JSON.parse(text)).toMatchObject({
      error: { code: "rate_limited", details: { retry_after_seconds: 5 } },
    });
  }

  it("have the next large read refused 429 rate_limited with Retry-After when it has waited too long", async () => {
    const mine = await keyOf("refused");
    const unread = await filled(mine);
    await expectRefused(read(mine));
    for (const answer of unread) answer.destroy();
  }, 30_000);

  it("to writes have the next write refused when they have waited too long, and it does nothing", async () => {
    const mine = await keyOf("writes");
    const head = await askUnread(server.apiUrl, "GET", `/items/${large}`, mine);
    const { item } = JSON.parse((await readAnswer(head)).text) as {
      item: { version: number };
    };
    const unread: IncomingMessage[] = [];
    for (let at = 0; at < FILLS; at++) {
      const changed = await askUnread(
        server.apiUrl,
        "PATCH",
        `/items/${large}`,
        mine,
        {
          version: item.version + at,
          properties: { title: `title ${String(at)}` },
        },
      );
      expect(changed.statusCode).toBe(200);
      changed.pause();
      unread.push(changed);
    }
    const id = "019537a0-7b80-7000-8000-0000000000aa";
    await expectRefused(
      askUnread(server.apiUrl, "POST", "/items", mine, { ...note, id }),
    );
    const never = await read(mine, `/items/${id}`);
    expect(never.statusCode).toBe(404);
    never.resume();
    for (const answer of unread) answer.destroy();
    const made = await askUnread(server.apiUrl, "POST", "/items", mine, {
      ...note,
      id,
    });
    expect(made.statusCode).toBe(201);
    made.resume();
  }, 30_000);

  it("stop counting when their connection ends", async () => {
    const mine = await keyOf("ended");
    for (const answer of await filled(mine)) answer.destroy();
    for (const answer of await filled(mine)) answer.destroy();
  }, 30_000);

  it("leave a save, a small answer, a blob, an export and an event stream to be answered at once", async () => {
    const mine = await keyOf("small");
    const unread = await filled(mine);
    const waits = read(mine);
    const begun = watched(waits);
    for (const path of [
      "/keys/current",
      `/blobs/${hash.of}`,
      "/export",
      "/events",
    ]) {
      const answer = await read(mine, path);
      expect(answer.statusCode, path).toBe(200);
      answer.destroy();
    }
    const saved = await askUnread(server.apiUrl, "POST", "/items", mine, note);
    expect(saved.statusCode).toBe(201);
    saved.resume();
    expect(begun()).toBe(false);
    for (const answer of unread) answer.destroy();
    (await waits).destroy();
  }, 30_000);

  it("are sent whole when one alone is larger than 64 MiB", async () => {
    const mine = await keyOf("alone");
    // Four bytes a character, so a tag at its longest takes about 500 bytes of the answer.
    const [items, each, pages] = [340, 100, 4];
    for (let page = 0; page < pages; page++) {
      const tagged = Array.from({ length: items }, (_, item) => ({
        ...note,
        tags: Array.from({ length: each }, (_, at) => {
          const own = `${String(page)}-${String(item)}-${String(at)}-`;
          return own + "😀".repeat(128 - own.length);
        }),
      }));
      const made = await askUnread(server.apiUrl, "POST", "/items/bulk", mine, {
        items: tagged,
      });
      expect(made.statusCode).toBe(200);
      made.resume();
    }
    const { text, whole } = await readAnswer(await read(mine, "/tags"));
    expect(whole).toBe(true);
    expect(Buffer.byteLength(text)).toBeGreaterThan(CREDENTIAL_BYTES);
    expect((JSON.parse(text) as { data: unknown[] }).data).toHaveLength(
      items * each * pages,
    );
  }, 120_000);
});
