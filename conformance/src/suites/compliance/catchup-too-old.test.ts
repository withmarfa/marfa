import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import { createTestContext, trackItem, cleanup } from "../../utils/setup.js";
import { createNote } from "../../generators/items.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  stopFreshServers,
  type FreshServer,
} from "../../utils/fresh-server.js";
import {
  DAY_MS,
  movedClock,
  QUIET_SCHEDULE,
  quiet,
  runJob,
} from "../../utils/moved-clock.js";
import { openEventStream, parseSse, type SseEvent } from "../../utils/sse.js";
import { collectUntil, withStream } from "../../utils/stream.js";

let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;
let apiKey: string;
let server: FreshServer | undefined;

beforeAll(async () => {
  ({ ctx, client, apiUrl, apiKey } = await createTestContext(
    "compliance",
    "catchup-too-old",
  ));
  server = await bootFreshServer("catchup-too-old", QUIET_SCHEDULE);
}, FRESH_SERVER_TIMEOUT_MS + 60_000);

afterAll(async () => {
  await cleanup(ctx);
  await stopFreshServers();
}, 2 * FRESH_SERVER_TIMEOUT_MS);

// Bounded: a stream that replays and then goes live never closes on its own.
async function readUntil(
  response: Response,
  done: (events: SseEvent[]) => boolean,
  budgetMs = 30_000,
): Promise<{ text: string; closed: boolean }> {
  const reader = response.body!.getReader();
  const decoder = new TextDecoder();
  const outOfTime = Symbol("out of time");
  let text = "";
  // Parsed as frames complete: a replay from the log's start can carry
  // megabytes, and re-parsing all of it per chunk outruns the budget.
  const events: SseEvent[] = [];
  let pending = "";
  const deadline = Date.now() + budgetMs;
  for (;;) {
    if (done(events)) return { text, closed: false };
    const remaining = deadline - Date.now();
    const next = await Promise.race([
      reader.read(),
      new Promise<typeof outOfTime>((resolve) =>
        setTimeout(() => resolve(outOfTime), Math.max(remaining, 0)),
      ),
    ]);
    if (next === outOfTime) {
      throw new Error(
        `the stream delivered nothing that satisfied the read within ${String(budgetMs)}ms; it had sent:\n${text.slice(-2000)}`,
      );
    }
    if (next.done) return { text, closed: true };
    const chunk = decoder.decode(next.value, { stream: true });
    text += chunk;
    pending += chunk;
    const end = pending.lastIndexOf("\n\n");
    if (end >= 0) {
      events.push(...parseSse(pending.slice(0, end + 2)));
      pending = pending.slice(end + 2);
    }
  }
}

describe("the cursor a catch-up resumes from", () => {
  it("replays from a cursor of zero when the log begins at one", async () => {
    // `Last-Event-ID: 0` is what a device holds after hydrating an instance whose log was empty, so resuming from it has missed nothing.
    const seed = await client.createItem(
      createNote({ source: ctx.source, properties: { body: "catchup-seed" } }),
    );
    expect(seed.ok).toBe(true);
    trackItem(ctx, seed.data.item.id);
    const seededId = seed.data.item.id;

    // Subscriptions go through openEventStream; see the helper for why a write beside an open stream deadlocks.
    const stream = await openEventStream(apiUrl, apiKey, { lastEventId: "0" });
    expect(stream.response.status).toBe(200);

    // Closed whatever the read did, so a read that ran out of time does not leave the subscription open into the next file.
    let text: string;
    try {
      ({ text } = await readUntil(stream.response, (events) =>
        events.some(
          (e) =>
            (e.event === "item.created" &&
              (e.data as { item?: { id?: string } }).item?.id === seededId) ||
            e.event === "catchup_too_old",
        ),
      ));
    } finally {
      await stream.close();
    }

    const events = parseSse(text);
    expect(events.find((e) => e.event === "catchup_too_old")).toBeUndefined();
    expect(
      events.some((e) => e.id === "1"),
      "the replay from cursor 0 did not deliver event 1, so either the log no longer begins at 1 or the resume started later than the cursor",
    ).toBe(true);
    const replayed = events.find(
      (e) =>
        e.event === "item.created" &&
        (e.data as { item?: { id?: string } }).item?.id === seededId,
    );
    expect(replayed).toBeDefined();
  });
});

describe("a cursor behind the oldest event the log keeps", () => {
  it(
    "answers 200 and a terminal catchup_too_old frame naming the oldest retained id and the cursor, and delivers a cursor still in the log",
    async ({ signal }) => {
      // A request cannot age an event, and retention keeps at least an hour, so
      // the server's clock moves past the window between the third note and
      // the fourth, and the sweep retires the first three.
      const fresh = server!;
      await quiet(fresh, ["event-log-cleanup"]);
      const writer = new MarfaClient({
        baseUrl: fresh.apiUrl,
        apiKey: fresh.workingKey,
      });
      const written: string[] = [];
      for (let n = 1; n <= 6; n += 1) {
        if (n === 4) await movedClock(fresh).advance(31 * DAY_MS);
        const created = await writer.createItem({
          type: "core.note",
          properties: { body: `retired-${String(n)}` },
        });
        expect(created.ok, JSON.stringify(created.error)).toBe(true);
        written.push(created.data.item.id);
      }

      const idOf = (e: SseEvent) =>
        (e.data as { item?: { id?: string } })?.item?.id;
      const ids = await withStream(
        fresh.apiUrl,
        fresh.workingKey,
        { lastEventId: "0" },
        async (stream) => {
          const { events } = await collectUntil(
            stream,
            (seen) => seen.some((e) => idOf(e) === written[5]),
            "the sixth note in a replay from cursor 0",
            signal,
          );
          return written.map((note) => {
            const frame = events.find((e) => idOf(e) === note);
            expect(frame?.id, `no event for ${note}`).toBeDefined();
            return BigInt(frame!.id!);
          });
        },
      );
      const oldest = ids[3]!;
      expect((await runJob(fresh, "event-log-cleanup")).outcome).toBe(
        "succeeded",
      );

      interface Answer {
        events: SseEvent[];
        closed: boolean;
      }
      const open = async (cursor: string, until: (e: SseEvent[]) => boolean) =>
        withStream(
          fresh.apiUrl,
          fresh.workingKey,
          { lastEventId: cursor },
          async (stream): Promise<Answer> => {
            expect(stream.response.status).toBe(200);
            const { events } = await collectUntil(
              stream,
              until,
              `a frame ending the read from cursor ${cursor}`,
              signal,
            );
            const reader = stream.response.body!.getReader();
            const next = await Promise.race([
              reader.read(),
              new Promise<"open">((resolve) =>
                setTimeout(() => resolve("open"), 2_000),
              ),
            ]);
            return { events, closed: next !== "open" && next.done };
          },
        );
      const tooOld = (e: SseEvent[]) =>
        e.some((frame) => frame.event === "catchup_too_old");
      const hasNote = (e: SseEvent[], note: string) =>
        e.some((frame) => idOf(frame) === note);

      const refusedCursor = String(oldest - 2n);
      const refused = await open(refusedCursor, tooOld);
      const frame = refused.events.find((e) => e.event === "catchup_too_old");
      expect(frame?.data).toEqual({
        event_type: "catchup_too_old",
        min_retained_id: String(oldest),
        requested: refusedCursor,
      });
      expect(frame?.id).toBeUndefined();
      expect(refused.events.map((e) => e.event)).toEqual([
        "stream_cursor",
        "catchup_too_old",
      ]);
      const opening = refused.events[0]?.data as { cursor?: string };
      expect(BigInt(opening.cursor ?? "-1") >= ids[5]!).toBe(true);
      expect(
        refused.closed,
        "the stream stayed open after catchup_too_old",
      ).toBe(true);
      expect(refused.events.some((e) => e.event === "stream_live")).toBe(false);
      expect(refused.events.some((e) => e.id !== undefined)).toBe(false);

      const zero = await open("0", tooOld);
      expect(
        zero.events.find((e) => e.event === "catchup_too_old")?.data,
      ).toMatchObject({
        min_retained_id: String(oldest),
        requested: "0",
      });

      // The witnesses. The largest cursor accepted is the one just before the
      // oldest retained event, which has missed nothing: the replay starts at
      // that event.
      const edge = await open(String(oldest - 1n), (e) =>
        hasNote(e, written[5]!),
      );
      expect(tooOld(edge.events)).toBe(false);
      expect(edge.events.find((e) => idOf(e) === written[3])?.id).toBe(
        String(oldest),
      );
      expect(hasNote(edge.events, written[2]!)).toBe(false);

      const inLog = await open(String(ids[4]!), (e) => hasNote(e, written[5]!));
      expect(tooOld(inLog.events)).toBe(false);
      expect(hasNote(inLog.events, written[4]!)).toBe(false);
      expect(hasNote(inLog.events, written[3]!)).toBe(false);
    },
    2 * FRESH_SERVER_TIMEOUT_MS,
  );
});
