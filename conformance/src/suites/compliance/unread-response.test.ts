import { afterAll, describe, expect, it } from "vitest";
import { setTimeout as sleep } from "node:timers/promises";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  STOP_WITHIN_MS,
  stopFreshServers,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { clientsFor, DISK_ONLY } from "../../utils/own-blob-server.js";
import { askRaw, endedUnread } from "../../utils/raw-response.js";

/** More than the sockets and the server's own queue hold between them. */
const BYTES = 16 * 1024 * 1024;
const LIMIT_MS = 30_000;

async function serving(
  label: string,
  env: Record<string, string> = {},
): Promise<{ server: FreshServer; path: string }> {
  const server = await bootFreshServer(label, { ...DISK_ONLY, ...env });
  const { working } = clientsFor(server);
  const upload = await working.uploadBlob(
    Buffer.alloc(BYTES, 42),
    "application/octet-stream",
  );
  expect(upload.status).toBe(201);
  const { hash } = upload.data;
  const note = await working.createItem({
    type: "core.note",
    source: label,
    properties: { body: `![bytes](${hash})` },
  });
  expect(note.status).toBe(201);
  return { server, path: `/blobs/${hash}` };
}

afterAll(stopFreshServers, 2 * FRESH_SERVER_TIMEOUT_MS);

describe("a response its client is slow to take", () => {
  // The claim is an elapsed-time bound.
  it(
    "is given up and its connection ended once the client has taken nothing for 30 seconds",
    { retry: 0, timeout: FRESH_SERVER_TIMEOUT_MS + 4 * LIMIT_MS },
    async ({ signal }) => {
      const { server, path } = await serving("unread-response");
      const asked = performance.now();
      const socket = await askRaw(server.apiUrl, path, server.workingKey);
      try {
        await endedUnread(socket, signal);
        expect(performance.now() - asked).toBeGreaterThanOrEqual(LIMIT_MS);
      } finally {
        socket.destroy();
      }
      expect((await fetch(`${server.apiUrl}/health`)).status).toBe(200);
    },
  );

  it(
    "arrives whole when the client takes a little at a time for longer than the limit, with a pause inside it",
    { timeout: FRESH_SERVER_TIMEOUT_MS + 60_000 },
    async ({ signal }) => {
      const limit = 3_000;
      const { server, path } = await serving("slow-response", {
        MARFA_TEST_TUNING: `response_idle_ms=${String(limit)}`,
      });
      // The witness: the same response, taken by nobody, is given up.
      const unread = await askRaw(server.apiUrl, path, server.workingKey);
      await endedUnread(unread, signal);
      unread.destroy();

      const asked = performance.now();
      const socket = await askRaw(server.apiUrl, path, server.workingKey);
      let head: string | undefined;
      let taken = 0;
      let paused = false;
      for await (const chunk of socket as AsyncIterable<Buffer>) {
        head ??= chunk.subarray(0, 12).toString("latin1");
        taken += chunk.length;
        await sleep(50);
        if (!paused && taken > BYTES / 2) {
          paused = true;
          await sleep(limit - 1_000);
        }
      }
      expect(head).toBe("HTTP/1.1 200");
      expect(taken).toBeGreaterThan(BYTES);
      expect(performance.now() - asked).toBeGreaterThan(2 * limit);
    },
  );

  // The claim is a latency bound: a pass on the second try would pass a slow stop.
  it(
    "does not hold back a stop once the client takes nothing: the server exits with status 0",
    { retry: 0, timeout: 2 * FRESH_SERVER_TIMEOUT_MS },
    async () => {
      const { server, path } = await serving("unread-response-stop");
      const socket = await askRaw(server.apiUrl, path, server.workingKey);
      socket.on("error", () => undefined);
      try {
        const stoppedAt = performance.now();
        server.signal("SIGTERM");
        expect(await server.exit()).toMatchObject({ code: 0, signal: null });
        expect(performance.now() - stoppedAt).toBeLessThan(STOP_WITHIN_MS);
      } finally {
        socket.destroy();
      }
    },
  );
});
