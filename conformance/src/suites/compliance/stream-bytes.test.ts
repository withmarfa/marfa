import { randomUUID } from "node:crypto";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { controlRequest } from "../../utils/control-request.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  stopFreshServers,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { clientsFor, DISK_ONLY } from "../../utils/own-blob-server.js";
import { pause } from "../../utils/slow-body.js";
import { StreamTap } from "../../utils/stream-taps.js";
import { tuning } from "../../utils/tuning.js";
import { askUnread } from "../../utils/unread-answer.js";
import { pollUntil } from "../../utils/wait.js";

/** Four of these fill a credential's room. */
const LARGE = 16_300_000;
const FILLS = 4;
const PART = 90_000;
// Enough to show that the large event has begun, and no more: Linux grows a socket's receive buffer
// with what its reader takes, up to 32 MB since 6.16 (`tcp_rmem`), and one that held the whole event
// would free its room.
const BEGUN = 4096;
const PING_MS = 30_000;

interface Log {
  server: FreshServer;
  /** The event before three more: a small one, the large one and another small one. */
  before: string;
  ids: string[];
  large: string;
}

let patient: Log;
let strict: Log;

/** Servers of their own: each holds one large event, and how long a stopped reader is waited for. */
async function booted(label: string, idleMs: number): Promise<Log> {
  const server = await bootFreshServer(label, {
    ...DISK_ONLY,
    ...tuning(`response_idle_ms=${String(idleMs)}`),
  });
  const { working } = clientsFor(server);
  const wrote = async (properties: Record<string, unknown>) => {
    const made = await working.bulkItems([{ type: "core.note", properties }]);
    expect(made.status, JSON.stringify(made.error)).toBe(200);
    return made.data.results[0]!.id!;
  };
  await wrote({ body: "before" });
  const watch = await StreamTap.open(server.apiUrl, server.workingKey, "0");
  const signal = AbortSignal.timeout(FRESH_SERVER_TIMEOUT_MS);
  await watch.until("the event before", (tap) => tap.ids().length > 0, signal);
  const before = watch.ids().at(-1)!;
  await wrote({ body: "small" });
  const count = Math.ceil(LARGE / PART);
  const parts = Array.from({ length: count }, (_, at) => [
    `part_${String(at)}`,
    "a".repeat(PART),
  ]);
  const large = await wrote({ ...Object.fromEntries(parts), body: "large" });
  await wrote({ body: "small again" });
  await watch.until(
    "the three events after it",
    (tap) => tap.ids().filter((id) => BigInt(id) > BigInt(before)).length >= 3,
    signal,
  );
  const ids = watch.ids().filter((id) => BigInt(id) > BigInt(before));
  watch.close();
  return { server, before, ids, large };
}

beforeAll(async () => {
  [patient, strict] = await Promise.all([
    booted("stream-bytes", 10 * PING_MS),
    booted("stream-bytes-strict", 3_000),
  ]);
}, 2 * FRESH_SERVER_TIMEOUT_MS);

afterAll(stopFreshServers, FRESH_SERVER_TIMEOUT_MS);

async function keyOf(
  log: Log,
  label: string,
): Promise<{ id: string; key: string }> {
  const minted = await controlRequest(log.server.controlSocket, "/keys", {
    method: "POST",
    body: {
      label,
      source: `stream-bytes-${label}-${randomUUID()}`,
      type_permissions: { "core.note": "write" },
    },
  });
  expect(minted.status, JSON.stringify(minted.body)).toBe(201);
  return minted.body as { id: string; key: string };
}

const opened = (log: Log, key: string, stopsAt?: number) =>
  StreamTap.open(log.server.apiUrl, key, log.before, stopsAt);

/** Streams that each stop reading inside the large event. */
async function filled(
  log: Log,
  key: string,
  signal: AbortSignal,
): Promise<StreamTap[]> {
  return Promise.all(
    Array.from({ length: FILLS }, async () => {
      const tap = await opened(log, key, BEGUN);
      await tap.until("it to stop", (tap) => tap.stopped(), signal);
      return tap;
    }),
  );
}

/** A stream that has the small event and waits for the large one, for long enough to see that it does. */
async function waiting(
  log: Log,
  key: string,
  signal: AbortSignal,
): Promise<StreamTap> {
  const tap = await opened(log, key);
  await tap.until("the small event", (tap) => tap.ids().length === 1, signal);
  await pause(1_000);
  expect(tap.begun()).toBe(0);
  expect(tap.ids()).toEqual(log.ids.slice(0, 1));
  return tap;
}

const whole = (log: Log) => (tap: StreamTap) =>
  tap.ids().length >= log.ids.length &&
  tap.frames.some((frame) => frame.event === "stream_live");

describe("the events the streams of one credential have yet to read", () => {
  it("have a large one wait past 64 MiB until others are read, and then reach the stream whole and in order, while everything else is answered", async ({
    signal,
  }) => {
    const [mine, other] = await Promise.all([
      keyOf(patient, "waits"),
      keyOf(patient, "other"),
    ]);
    const unread = await filled(patient, mine.key, signal);
    const waits = await waiting(patient, mine.key, signal);

    const others = await opened(patient, other.key);
    await others.until("every event", whole(patient), signal);
    expect(others.ids().slice(0, patient.ids.length)).toEqual(patient.ids);
    others.close();
    const past = await StreamTap.open(
      patient.server.apiUrl,
      mine.key,
      patient.ids[1],
    );
    await past.until("the small event", (tap) => tap.ids().length > 0, signal);
    past.close();
    const ask = (method: string, path: string, body?: unknown) =>
      askUnread(patient.server.apiUrl, method, path, mine.key, body);
    const read = await ask("GET", `/items/${patient.large}`);
    expect(read.statusCode).toBe(200);
    read.destroy();
    const saved = await ask("POST", "/items", {
      type: "core.note",
      properties: { body: "a save" },
    });
    expect(saved.statusCode).toBe(201);
    saved.resume();
    expect(waits.ids(), "it still waits").toHaveLength(1);

    unread[0]!.close();
    await waits.until("every event", whole(patient), signal);
    expect(waits.ids().slice(0, patient.ids.length)).toEqual(patient.ids);
    expect(new Set(waits.ids()).size).toBe(waits.ids().length);
    for (const tap of [...unread, waits]) tap.close();
  }, 60_000);

  it("all reach 40 streams that read, whatever they come to together", async ({
    signal,
  }) => {
    const { key } = await keyOf(patient, "readers");
    const taps = await Promise.all(
      Array.from({ length: 40 }, () => opened(patient, key)),
    );
    await Promise.all(
      taps.map((tap) => tap.until("every event", whole(patient), signal)),
    );
    for (const tap of taps) {
      expect(tap.ids().slice(0, patient.ids.length)).toEqual(patient.ids);
      expect(
        Math.max(...tap.frames.map((frame) => frame.bytes)),
      ).toBeGreaterThan(LARGE);
      tap.close();
    }
  }, 120_000);

  it("make room for one that waits once a stream that takes nothing is ended", async ({
    signal,
  }) => {
    const { key } = await keyOf(strict, "stalled");
    const unread = await filled(strict, key, signal);
    const waits = await waiting(strict, key, signal);
    await waits.until("every event", whole(strict), signal);
    expect(waits.ids()).toEqual(strict.ids);
    for (const tap of [...unread, waits]) tap.close();
  }, 60_000);

  it("leave a stream that waits its place among the viewers, which it gives up when its client leaves", async ({
    signal,
  }) => {
    const { operator } = clientsFor(patient.server);
    const cap = async (event_stream_max_viewers: number) => {
      const set = await operator.patchConfig({ event_stream_max_viewers });
      expect(set.status, JSON.stringify(set.error)).toBe(200);
    };
    const { key } = await keyOf(patient, "viewers");
    const unread = await filled(patient, key, signal);
    const waits = await waiting(patient, key, signal);
    const another = () =>
      askUnread(patient.server.apiUrl, "GET", "/events", key);
    await cap(FILLS + 1);
    try {
      const refused = await another();
      expect(refused.statusCode).toBe(503);
      expect(refused.headers["x-error-code"]).toBe("stream_capacity_exhausted");
      refused.resume();
      waits.close();
      const admitted = await pollUntil(
        "a viewer to be admitted once the one that waited left",
        async () => {
          const answer = await another();
          if (answer.statusCode === 200) return answer;
          answer.resume();
          return undefined;
        },
        signal,
      );
      admitted.destroy();
    } finally {
      await cap(0);
      for (const tap of unread) tap.close();
    }
  }, 60_000);

  it(
    "leave a stream that waits its :ping comments, and end it when its key is revoked",
    async ({ signal }) => {
      const { id, key } = await keyOf(patient, "revoked");
      const unread = await filled(patient, key, signal);
      const waits = await waiting(patient, key, signal);
      await waits.until("a :ping comment", (tap) => tap.pings > 0, signal);
      expect(waits.ids()).toHaveLength(1);
      const revoked = await controlRequest(
        patient.server.controlSocket,
        `/keys/${id}`,
        { method: "DELETE" },
      );
      expect(revoked.status).toBe(200);
      await pollUntil(
        "the stream to end",
        () => Promise.resolve(waits.ended || undefined),
        signal,
      );
      expect(waits.marker).toContain("event: stream_incomplete");
      expect(waits.marker).toContain('"reason":"credential_ended"');
      expect(waits.marker).toContain(`"cursor":"${patient.ids[0]!}"`);
      for (const tap of unread) tap.close();
    },
    PING_MS + 60_000,
  );

  // It stops the server the tests share, so a second run would find none.
  it(
    "end with server_stopping where one waits as the server stops, which it does within its budget",
    { retry: 0, timeout: 60_000 },
    async ({ signal }) => {
      const { key } = await keyOf(patient, "stop");
      const unread = await filled(patient, key, signal);
      const waits = await waiting(patient, key, signal);
      patient.server.signal("SIGTERM");
      await pollUntil(
        "the stream to end",
        () => Promise.resolve(waits.ended || undefined),
        signal,
      );
      expect(waits.marker).toContain('"reason":"server_stopping"');
      expect(waits.marker).toContain(`"cursor":"${patient.ids[0]!}"`);
      expect((await patient.server.exit()).ms).toBeLessThan(10_000);
      for (const tap of unread) tap.close();
    },
  );
});
