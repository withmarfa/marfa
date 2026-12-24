import { execFileSync } from "node:child_process";
import {
  closeSync,
  constants,
  linkSync,
  openSync,
  readFileSync,
  renameSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";
import { setTimeout } from "node:timers/promises";
import { afterAll, beforeAll, expect, it } from "vitest";
import type { MarfaClient } from "../../client/api.js";
import { signInOwnerWithPassword } from "../../client/owner-session.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import {
  blobFolder,
  bytesOf,
  clientsFor,
  DISK_ONLY,
} from "../../utils/own-blob-server.js";
import { TEST_OWNER } from "../../utils/target.js";
import { pollUntil } from "../../utils/wait.js";

const WITHIN_MS = 10_000;

// Boots a server of its own: the case takes its whole blob folder out of reach.
let server: FreshServer;
let working: MarfaClient;

beforeAll(async () => {
  server = await bootFreshServer("blob-folder-silent", DISK_ONLY);
  ({ working } = clientsFor(server));
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server.stop();
}, FRESH_SERVER_TIMEOUT_MS);

/** The blob folder does not answer until the function this gives is called. */
function silence(): (signal: AbortSignal) => Promise<void> {
  const marker = join(blobFolder(server), ".marfa-store");
  const store = readFileSync(marker, "utf8");
  const pipe = join(server.stateDir, "silent-marker");
  // Opening a FIFO to read waits until something opens it to write, so the server's work holds its thread, which a `hold` fault does not.
  execFileSync("mkfifo", [pipe]);
  rmSync(marker);
  linkSync(pipe, marker);
  return async (signal) => {
    writeFileSync(`${marker}.back`, store);
    renameSync(`${marker}.back`, marker);
    await pollUntil(
      "the end of every read of the pipe",
      async () => {
        let writer: number;
        try {
          writer = openSync(pipe, constants.O_WRONLY | constants.O_NONBLOCK);
        } catch (error) {
          // No reader is left.
          if ((error as NodeJS.ErrnoException).code === "ENXIO") return true;
          throw error;
        }
        // A reader that has not run again before the writer closes goes on waiting on macOS.
        await setTimeout(50);
        closeSync(writer);
        return undefined;
      },
      signal,
    );
  };
}

function ask(path: string, key?: string): Promise<Response> {
  return fetch(`${server.apiUrl}${path}`, {
    headers: key === undefined ? {} : { Authorization: `Bearer ${key}` },
    signal: AbortSignal.timeout(WITHIN_MS),
  });
}

async function together(
  count: number,
  one: () => Promise<Response>,
): Promise<Set<number>> {
  const statuses = await Promise.all(
    Array.from({ length: count }, async () => {
      const response = await one();
      await response.arrayBuffer();
      return response.status;
    }),
  );
  return new Set(statuses);
}

it(
  "answers what needs no file while the blob folder does not answer, however many health checks and file reads wait for it, and serves and takes files once it does",
  // The claim is a latency bound: a pass on the second try would pass a slow answer.
  { retry: 0, timeout: 180_000 },
  async ({ signal }) => {
    const content = bytesOf("read while the folder is silent", 300_000);
    const upload = await working.uploadBlob(content, "text/plain");
    expect(upload.status, JSON.stringify(upload.error)).toBe(201);
    const note = await working.createItem({
      type: "core.note",
      properties: { body: `![bytes](${upload.data.hash})` },
    });
    expect(note.status, JSON.stringify(note.error)).toBe(201);
    const file = () => ask(`/blobs/${upload.data.hash}`, server.workingKey);
    // The witness: a folder that answers gives every one of many readers the file.
    expect(await together(200, file)).toEqual(new Set([200]));

    await server.setFault("store-check-deadline=1000");
    const answer = silence();
    try {
      expect(await together(100, file)).toEqual(new Set([503]));
      for (let wave = 0; wave < 6; wave += 1) {
        expect(await together(100, () => ask("/health"))).toEqual(
          new Set([200]),
        );
      }
      const health = await ask("/health");
      expect(await health.json()).toMatchObject({
        status: "degraded",
        components: {
          database: { status: "ok" },
          blob_storage: { status: "degraded" },
        },
      });

      expect((await ask("/items?limit=1", server.workingKey)).status).toBe(200);
      const written = await working.createItem({
        type: "core.note",
        properties: { body: "written while the folder is silent" },
      });
      expect(written.status, JSON.stringify(written.error)).toBe(201);
      await signInOwnerWithPassword(
        server.apiUrl,
        new URL(server.apiUrl).origin,
        TEST_OWNER,
      );
      const copy = await ask("/events?edges=all&copy=true", server.workingKey);
      expect(copy.status).toBe(200);
      await copy.body?.cancel();

      const refused = await file();
      expect(refused.status).toBe(503);
      expect(await refused.json()).toMatchObject({
        error: { code: "blob_store_unavailable" },
      });
    } finally {
      await answer(signal);
    }

    await server.clearFault();
    expect(await together(200, file)).toEqual(new Set([200]));
    const again = await working.uploadBlob(
      bytesOf("stored once the folder answers", 120),
      "text/plain",
    );
    expect(again.status, JSON.stringify(again.error)).toBe(201);
    expect(await (await ask("/health")).json()).toMatchObject({
      components: { blob_storage: { status: "ok" } },
    });
  },
);
