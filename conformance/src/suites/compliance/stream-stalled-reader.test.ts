import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { connect, type Socket } from "node:net";
import { connect as connectTls } from "node:tls";
import { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import { createTestContext, trackItem, cleanup } from "../../utils/setup.js";
import { createNote } from "../../generators/items.js";
import { parseSse } from "../../utils/sse.js";
import { collectUntil, withStream } from "../../utils/stream.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  STOP_WITHIN_MS,
  stopFreshServers,
} from "../../utils/fresh-server.js";

// A raw socket, so no client library buffers on the reader's behalf.

let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;
let apiKey: string;

beforeAll(async () => {
  ({ ctx, client, apiUrl, apiKey } = await createTestContext(
    "compliance",
    "stream-stalled-reader",
  ));
});

afterAll(async () => {
  await cleanup(ctx);
  await stopFreshServers();
}, 2 * FRESH_SERVER_TIMEOUT_MS);

/** Written while the socket is not read: more than the socket buffers hold. */
const WRITTEN = 16 * 1024 * 1024;
/** The ping interval `events.md` states, and room beyond it. */
const PING_MS = 30_000;
const BODY = "x".repeat(90_000);

async function stalledSubscriber(
  apiUrl: string,
  apiKey: string,
): Promise<{
  socket: Socket;
  readAll: () => Promise<{ text: string; terminated: boolean }>;
}> {
  const url = new URL(apiUrl);
  const tls = url.protocol === "https:";
  const port = Number(url.port || (tls ? 443 : 80));
  const socket: Socket = tls
    ? connectTls({ host: url.hostname, port, servername: url.hostname })
    : connect({ host: url.hostname, port });
  await new Promise<void>((resolve, reject) => {
    socket.once(tls ? "secureConnect" : "connect", () => resolve());
    socket.once("error", reject);
  });
  const chunks: Buffer[] = [];
  let ended: (() => void) | undefined;
  const terminated = (): boolean =>
    Buffer.concat(chunks).subarray(-5).toString("latin1") === "0\r\n\r\n";
  socket.on("data", (chunk: Buffer) => {
    chunks.push(chunk);
    // The response ends with its last chunk; the connection may stay open.
    if (terminated()) ended?.();
  });
  // A write made after this frame is one the stream has to deliver.
  const opened = new Promise<void>((resolve, reject) => {
    const look = (): void => {
      if (!Buffer.concat(chunks).includes("event: stream_cursor\n")) return;
      socket.off("data", look);
      socket.pause();
      resolve();
    };
    socket.on("data", look);
    socket.once("close", () => {
      reject(new Error("the stream closed before its stream_cursor"));
    });
  });
  socket.write(
    `GET ${url.pathname.replace(/\/$/, "")}/events HTTP/1.1\r\n` +
      `Host: ${url.host}\r\n` +
      `Authorization: Bearer ${apiKey}\r\n` +
      "Accept: text/event-stream\r\n\r\n",
  );
  await opened;
  const readAll = (): Promise<{ text: string; terminated: boolean }> =>
    new Promise((resolve, reject) => {
      ended = () => {
        resolve({
          text: dechunk(Buffer.concat(chunks)),
          terminated: terminated(),
        });
      };
      socket.once("end", ended);
      socket.once("close", ended);
      socket.once("error", reject);
      socket.resume();
    });
  return { socket, readAll };
}

function dechunk(raw: Buffer): string {
  const split = raw.indexOf("\r\n\r\n");
  const head = raw.subarray(0, split).toString("latin1");
  let body = raw.subarray(split + 4);
  if (!/transfer-encoding:\s*chunked/i.test(head)) return body.toString("utf8");
  const parts: Buffer[] = [];
  for (;;) {
    const lineEnd = body.indexOf("\r\n");
    if (lineEnd < 0) break;
    const size = parseInt(body.subarray(0, lineEnd).toString("latin1"), 16);
    if (!Number.isFinite(size) || size === 0) break;
    parts.push(body.subarray(lineEnd + 2, lineEnd + 2 + size));
    body = body.subarray(lineEnd + 2 + size + 2);
  }
  return Buffer.concat(parts).toString("utf8");
}

describe("a reader that stops reading", () => {
  it("is closed once it has taken nothing for a ping interval, and resumes from the last id it took", async ({
    signal,
  }) => {
    const { socket, readAll } = await stalledSubscriber(apiUrl, apiKey);
    try {
      const writtenIds: string[] = [];
      let last = "";
      for (let written = 0; written < WRITTEN; written += 10 * BODY.length) {
        const r = await client.bulkItems(
          Array.from({ length: 10 }, (_, i) =>
            createNote({
              source: ctx.source,
              properties: { body: `${String(written)}-${String(i)}${BODY}` },
            }),
          ),
        );
        expect(r.ok, JSON.stringify(r.error)).toBe(true);
        for (const result of r.data.results) {
          if (result.id) {
            trackItem(ctx, result.id);
            writtenIds.push(result.id);
            last = result.id;
          }
        }
      }

      // The reader's system can take a last piece some seconds after the reader stops, and the
      // limit counts from it.
      await new Promise((r) => setTimeout(r, PING_MS + 15_000));

      // Reading now reaches the end of the stream: the server closed it, and
      // would otherwise hold it open for good.
      const read = await readAll();
      const { terminated } = read;
      // A client takes an event only when it is whole: the frame the
      // connection was cut inside is not one the reader received.
      const text = read.text.slice(0, read.text.lastIndexOf("\n\n") + 2);
      expect(terminated, "the response ended as a finished one does").toBe(
        false,
      );
      const ids = [...text.matchAll(/^id: (\d+)$/gm)].map((m) => m[1]!);
      // The witness: the stream delivered before the reader stopped.
      expect(ids.length).toBeGreaterThan(0);
      const lastId = ids.at(-1)!;
      expect(text).not.toContain(last);

      const itemOf = (e: { data: unknown }): string | undefined =>
        (e.data as { item?: { id?: string } }).item?.id;
      const received = new Set(
        parseSse(text)
          .filter((e) => e.event === "item.created")
          .map(itemOf),
      );
      const unsent = writtenIds.filter((id) => !received.has(id));
      // Both halves of the premise: the reader got some of what was written
      // and missed the rest.
      expect(unsent.length).toBeGreaterThan(0);
      expect(unsent.length).toBeLessThan(writtenIds.length);
      expect(unsent).toEqual(
        writtenIds.slice(writtenIds.length - unsent.length),
      );

      const resumed = await withStream(
        apiUrl,
        apiKey,
        { lastEventId: lastId },
        async (stream) => {
          const { events } = await collectUntil(
            stream,
            (evts) => evts.some((e) => itemOf(e) === last),
            `the last write ${last} on a resume from the cursor`,
            signal,
          );
          return events;
        },
      );
      const mine = new Set(writtenIds);
      const delivered = resumed
        .filter((e) => e.event === "item.created")
        .map(itemOf)
        .filter((id): id is string => id !== undefined && mine.has(id));
      expect(delivered).toEqual(unsent);
      const cursor = BigInt(lastId);
      for (const e of resumed.filter((frame) => frame.id !== undefined)) {
        expect(BigInt(e.id!) > cursor).toBe(true);
      }
    } finally {
      socket.destroy();
    }
  }, 180_000);

  // The claim is a latency bound: a pass on the second try would pass a slow stop.
  it(
    "does not hold back a stop: the server stops within its budget with a status of 0",
    { retry: 0, timeout: 180_000 },
    async () => {
      const fresh = await bootFreshServer("stream-stalled-reader-stop");
      const writer = new MarfaClient({
        baseUrl: fresh.apiUrl,
        apiKey: fresh.workingKey,
      });
      const { socket } = await stalledSubscriber(
        fresh.apiUrl,
        fresh.workingKey,
      );
      try {
        for (let written = 0; written < WRITTEN; written += 10 * BODY.length) {
          const r = await writer.bulkItems(
            Array.from({ length: 10 }, (_, i) =>
              createNote({
                source: "stream-stalled-reader-stop",
                properties: { body: `${String(written)}-${String(i)}${BODY}` },
              }),
            ),
          );
          expect(r.ok, JSON.stringify(r.error)).toBe(true);
        }
        // The reader holds a frame the server cannot hand over, and is still
        // inside the ping interval, so only the stop can end the stream.
        const stoppedAt = Date.now();
        fresh.signal("SIGTERM");
        expect(await fresh.exit()).toMatchObject({ code: 0, signal: null });
        expect(Date.now() - stoppedAt).toBeLessThan(STOP_WITHIN_MS);
      } finally {
        socket.destroy();
      }
    },
  );
});
