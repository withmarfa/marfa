import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  stopFreshServers,
} from "../../utils/fresh-server.js";
import type { SseEvent } from "../../utils/sse.js";
import {
  createTestContext,
  trackItem,
  trackEdge,
  cleanup,
} from "../../utils/setup.js";
import {
  baselineEventId,
  collectUntil,
  MUTATION_EVENT_NAMES,
  withStream,
  withStreamAtCursor,
} from "../../utils/stream.js";
import { detectSyncCapabilities, requireRule } from "./capabilities.js";
import type { SyncCapabilities } from "./capabilities.js";

// Hydration subscribes before it reads, so a write between the two arrives as an event; that only works if the server, at the moment it opens the stream, says which point the read is relative to. Without an announcement the client resumes from nothing and replays a backlog, or from the first event it sees and loses what preceded it.
// A filtered subscription is the same failure with a narrower blast radius: a client sent no edge events keeps a graph that decays quietly.

let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;
let apiKey: string;
let caps: SyncCapabilities;

beforeAll(async () => {
  ({ ctx, client, apiUrl, apiKey } = await createTestContext(
    "sync",
    "stream-contract",
  ));
  caps = await detectSyncCapabilities({ client, ctx, apiUrl, apiKey });
});

afterAll(async () => {
  await cleanup(ctx);
  await stopFreshServers();
}, 2 * FRESH_SERVER_TIMEOUT_MS);

async function makeNote(body: string): Promise<string> {
  const created = await client.createItem({
    type: "core.note",
    source: ctx.source,
    properties: { body },
  });
  expect(created.ok).toBe(true);
  trackItem(ctx, created.data.item.id);
  return created.data.item.id;
}

function itemIds(events: { data: unknown }[]): Set<string> {
  return new Set(
    events
      .map((e) => (e.data as { item?: { id?: string } })?.item?.id)
      .filter((id): id is string => typeof id === "string"),
  );
}

describe("the stream announces where it starts", () => {
  it("announces a cursor a client can resume from", async (context) => {
    requireRule(caps, "announcedCursor");

    // Written before the subscription opens. It is the control: the announced
    // cursor is meant to be the log's *current* position, so a resume from it
    // must not bring this back. A server announcing a zero or an empty value
    // would replay it and fail here.
    const before = await makeNote("announced-cursor-before");

    const isAnnouncement = (e: SseEvent): boolean =>
      !MUTATION_EVENT_NAMES.has(e.event) && e.event !== "catchup_too_old";
    const PROBE_BODY = "announced-cursor-probe";
    const isProbe = (e: SseEvent): boolean =>
      (e.data as { item?: { properties?: { body?: unknown } } })?.item
        ?.properties?.body === PROBE_BODY;

    const opened = await withStream(apiUrl, apiKey, {}, async (stream) => {
      // The probe is written the moment the announcement arrives, from inside the read, so it is the first write after the announced position by observation rather than a pause. Its frame is recognized by its body, because it can arrive before the write's own response. A stream that never announces never writes it and fails on the wait, which is the control.
      let writing: Promise<string> | undefined;
      const { events } = await collectUntil(
        stream,
        (evts) => {
          if (writing === undefined && evts.some(isAnnouncement)) {
            writing = makeNote(PROBE_BODY);
          }
          return evts.some(isProbe);
        },
        "a frame announcing the stream's position, then item.created for the probe written after it",
        context.signal,
      );
      const frame = events.find(isAnnouncement);
      expect(
        frame,
        `a fresh connection sent no frame announcing its position, so a client cannot say which point its hydrating read is relative to (saw: ${events.map((e) => e.event).join(", ") || "no typed events"})`,
      ).toBeDefined();
      expect(writing, "the probe was never written").toBeDefined();
      const probe = await writing!;
      return { frame: frame!, probe, events };
    });
    const { frame: announced, probe, events: firstRead } = opened;

    const cursor =
      (announced.data as { cursor?: unknown })?.cursor ?? announced.id;
    expect(
      typeof cursor === "string" || typeof cursor === "number",
      `the announcement carried no cursor value to resume from: ${JSON.stringify(announced.data)}`,
    ).toBe(true);

    const after = await makeNote("announced-cursor-after");
    // Written last, so the resumed read ends on a frame rather than on
    // silence. Both assertions below are about what the backlog contains, and
    // a read that stopped early satisfies the first one and fails the second
    // for a reason that has nothing to do with the cursor.
    const sentinel = await makeNote("announced-cursor-sentinel");

    const { events } = await withStream(
      apiUrl,
      apiKey,
      { lastEventId: String(cursor) },
      (stream) =>
        collectUntil(
          stream,
          (evts) => itemIds(evts).has(sentinel),
          `the resumed stream to reach the sentinel ${sentinel}`,
          context.signal,
        ),
    );
    const replayed = itemIds(events);

    expect(
      replayed.has(before),
      "resuming from the announced cursor replayed a write that preceded the announcement, so the value is not the position the stream was at",
    ).toBe(false);
    expect(
      replayed.has(after),
      "resuming from the announced cursor missed a write made after it, so a client hydrating from that point has a hole it will never learn about",
    ).toBe(true);
    // The probe was the first write after the announcement, so it is the
    // one a cursor announced one too high would skip: a resume that
    // carries the later write and not this one has named a position past
    // the head rather than at it.
    expect(
      replayed.has(probe),
      "resuming from the announced cursor missed the first write after it, so the announcement names a position past the head",
    ).toBe(true);
    // Every id the first stream delivered above the cursor, not the probe alone: another fixture's write between the announcement and the probe is carried too.
    // Ids at or below the cursor are left out on purpose: a write landing between the subscription attaching and the head read is delivered live under an id the announcement covers, indistinguishable by ids from a head announced one too high; the probe check above is exact for that.
    const cursorId = BigInt(String(cursor));
    const resumedIds = new Set(
      events
        .map((e) => e.id)
        .filter((id): id is string => typeof id === "string" && id !== ""),
    );
    const delivered = firstRead
      .map((e) => e.id)
      .filter((id): id is string => typeof id === "string" && id !== "")
      .filter((id) => BigInt(id) > cursorId);
    expect(
      delivered.length,
      "the first stream delivered no event above the announced cursor",
    ).toBeGreaterThan(0);
    for (const id of delivered) {
      expect(
        resumedIds.has(id),
        `the resumed read missed event ${id}, which the first stream delivered above the announced cursor ${String(cursorId)}`,
      ).toBe(true);
    }
  });
});

describe("the stream says when it is live", () => {
  it("marks the end of the replay with a cursor a filtered reader can resume from", async (context) => {
    const eventId = await baselineEventId(apiUrl, apiKey, context.signal);
    const note = await makeNote("live-note");
    // The log's head is an item the filtered stream is never sent, so no
    // frame with an id can show the reader that the replay reached it.
    const bookmark = await client.createItem({
      type: "core.bookmark",
      source: ctx.source,
      properties: { url: "https://example.com/live-head" },
    });
    expect(bookmark.ok).toBe(true);
    trackItem(ctx, bookmark.data.item.id);

    const { events } = await withStream(
      apiUrl,
      apiKey,
      { lastEventId: eventId, query: [["type", "core.note"]] },
      (stream) =>
        collectUntil(
          stream,
          (evts) => evts.some((e) => e.event === "stream_live"),
          "the frame that says the replay is done",
          context.signal,
        ),
    );
    const announced = events.find((e) => e.event === "stream_cursor");
    const live = events.find((e) => e.event === "stream_live");
    expect(announced, "the stream announced no cursor").toBeDefined();
    expect(live).toBeDefined();
    // No id of its own, so a client keeping the last id it received is not
    // moved by it; what it carries is a position the client may adopt.
    expect(live?.id ?? "").toBe("");
    const head = BigInt(
      String((announced?.data as { cursor?: unknown })?.cursor),
    );
    const rawCursor = (live?.data as { cursor?: unknown })?.cursor;
    // A string, as the header carries it and as the announcement is: a
    // number would lose precision above 2^53 on the client.
    expect(typeof rawCursor).toBe("string");
    const cursor = BigInt(String(rawCursor));
    expect(
      cursor >= head,
      `the live cursor ${String(cursor)} sits below the announced head ${String(head)}`,
    ).toBe(true);
    expect(itemIds(events).has(note)).toBe(true);
    expect(itemIds(events).has(bookmark.data.item.id)).toBe(false);
    expect(events.indexOf(live!)).toBeGreaterThan(
      events.findIndex(
        (e) => (e.data as { item?: { id?: string } })?.item?.id === note,
      ),
    );

    const after = await makeNote("live-after");
    const { events: resumed } = await withStream(
      apiUrl,
      apiKey,
      { lastEventId: String(cursor) },
      (stream) =>
        collectUntil(
          stream,
          (evts) => itemIds(evts).has(after),
          `the resumed stream to reach ${after}`,
          context.signal,
        ),
    );
    expect(itemIds(resumed).has(note)).toBe(false);
    expect(itemIds(resumed).has(bookmark.data.item.id)).toBe(false);
    expect(itemIds(resumed).has(after)).toBe(true);

    // The witness for the bookmark's absence: an unfiltered resume from
    // the older cursor does carry it, so it is the marker's cursor that
    // left it out and not this key or the type.
    const { events: fromBefore } = await withStream(
      apiUrl,
      apiKey,
      { lastEventId: eventId },
      (stream) =>
        collectUntil(
          stream,
          (evts) => itemIds(evts).has(after),
          `the older resume to reach ${after}`,
          context.signal,
        ),
    );
    expect(itemIds(fromBefore).has(bookmark.data.item.id)).toBe(true);
  });
});

describe("a filtered stream carries the graph", () => {
  it("delivers edge events to a stream filtered by item type", async (context) => {
    requireRule(caps, "edgeEventsUnderFilter");

    const outcome = await withStreamAtCursor(
      apiUrl,
      apiKey,
      { query: [["type", "core.note"]], signal: context.signal },
      async (stream) => {
        const source = await client.createItem({
          type: "core.note",
          source: ctx.source,
          properties: { body: "filtered-edge-source" },
        });
        const target = await client.createItem({
          type: "core.note",
          source: ctx.source,
          properties: { body: "filtered-edge-target" },
        });
        expect(source.ok && target.ok).toBe(true);
        trackItem(ctx, source.data.item.id);
        trackItem(ctx, target.data.item.id);

        // The exclusion control: a filter that admits everything would pass the edge assertion below without filtering at all.
        const unrelated = await client.createItem({
          type: "core.task",
          source: ctx.source,
          properties: { title: "filtered-edge-unrelated" },
        });
        expect(
          unrelated.ok,
          `the control item could not be created: ${JSON.stringify(unrelated.error)}`,
        ).toBe(true);
        trackItem(ctx, unrelated.data.item.id);

        const edge = await client.createEdge({
          from_id: source.data.item.id,
          to_id: target.data.item.id,
          edge_type: "about",
        });
        expect(edge.ok).toBe(true);
        trackEdge(ctx, edge.data.edge.id);

        // A sentinel note written after the edge: both kinds arrive in id order, and a note passes the filter whatever the answer about edges, so a server withholding edges ends the read with a finding rather than a misleading timeout.
        const sentinel = await client.createItem({
          type: "core.note",
          source: ctx.source,
          properties: { body: "filtered-edge-sentinel" },
        });
        expect(sentinel.ok).toBe(true);
        trackItem(ctx, sentinel.data.item.id);
        const seen = await collectUntil(
          stream,
          (events) => itemIds(events).has(sentinel.data.item.id),
          `item.created for the sentinel note ${sentinel.data.item.id}`,
          context.signal,
        );
        return {
          events: seen.events,
          edgeId: edge.data.edge.id,
          unrelatedId: unrelated.data.item.id,
        };
      },
    );

    expect(
      itemIds(outcome.events).has(outcome.unrelatedId),
      "a stream filtered to core.note delivered a core.task, so it is not filtering and the assertion below would mean nothing",
    ).toBe(false);

    const edgeIds = new Set(
      outcome.events
        .map((e) => (e.data as { edge?: { id?: string } })?.edge?.id)
        .filter((id): id is string => typeof id === "string"),
    );
    expect(
      edgeIds.has(outcome.edgeId),
      "a stream filtered by item type dropped the edge between two items it did deliver, so a filtered client's graph goes stale with nothing to say so",
    ).toBe(true);
  });

  it("sends an edge event under a type filter whatever the types of its ends", async (context) => {
    const outcome = await withStream(
      apiUrl,
      apiKey,
      { query: [["type", "core.task"]] },
      async (stream) => {
        // The first frame is sent once the subscription is attached, so the
        // writes below are published to a stream that will see them.
        await collectUntil(
          stream,
          (events) => events.some((e) => e.event === "stream_cursor"),
          "the frame announcing the stream's position",
          context.signal,
        );

        const source = await makeNote("unfiltered-edge-source");
        const target = await makeNote("unfiltered-edge-target");
        const edge = await client.createEdge({
          from_id: source,
          to_id: target,
          edge_type: "about",
        });
        expect(edge.ok, JSON.stringify(edge.error)).toBe(true);
        trackEdge(ctx, edge.data.edge.id);

        // A task passes the filter and is written after the edge, so its
        // frame arriving shows the stream was delivering, and that the
        // frames before it have arrived or were withheld.
        const sentinel = await client.createItem({
          type: "core.task",
          source: ctx.source,
          properties: { title: "unfiltered-edge-sentinel" },
        });
        expect(sentinel.ok, JSON.stringify(sentinel.error)).toBe(true);
        trackItem(ctx, sentinel.data.item.id);
        const seen = await collectUntil(
          stream,
          (events) => itemIds(events).has(sentinel.data.item.id),
          `item.created for the sentinel task ${sentinel.data.item.id}`,
          context.signal,
        );
        return {
          events: seen.events,
          ends: [source, target],
          edgeId: edge.data.edge.id,
        };
      },
    );

    // The witness that the filter is on: the notes it excludes were not sent.
    const delivered = itemIds(outcome.events);
    for (const note of outcome.ends) {
      expect(
        delivered.has(note),
        `a stream filtered to core.task delivered the note ${note}, so it is not filtering and the assertion below would mean nothing`,
      ).toBe(false);
    }

    const created = outcome.events.find(
      (e) =>
        e.event === "edge.created" &&
        (e.data as { edge?: { id?: string } }).edge?.id === outcome.edgeId,
    );
    expect(
      created,
      "a stream filtered by item type withheld an edge between two items of another type",
    ).toBeDefined();
  });
});

describe("the stream announces where an empty log starts", () => {
  it(
    "announces cursor 0 on a log that holds no event",
    async (context) => {
      // A server of this test's own, because the shared server's log holds
      // every other file's events.
      const fresh = await bootFreshServer("stream-empty-log");
      const firstFrame = async (): Promise<SseEvent> =>
        withStream(fresh.apiUrl, fresh.workingKey, {}, async (stream) => {
          const { events } = await collectUntil(
            stream,
            (seen) => seen.length > 0,
            "the stream's first typed frame",
            context.signal,
          );
          return events[0]!;
        });

      const empty = await firstFrame();
      expect(empty.event).toBe("stream_cursor");
      expect(empty.data).toEqual({ event_type: "stream_cursor", cursor: "0" });
      expect(empty.id).toBeUndefined();

      // The witness: the zero is the empty log's, and not a value the stream
      // announces whatever the log holds.
      const writer = new MarfaClient({
        baseUrl: fresh.apiUrl,
        apiKey: fresh.workingKey,
      });
      const created = await writer.createItem({
        type: "core.note",
        properties: { body: "first-event" },
      });
      expect(created.ok, JSON.stringify(created.error)).toBe(true);
      const afterWrite = await firstFrame();
      expect(afterWrite.event).toBe("stream_cursor");
      const cursor = (afterWrite.data as { cursor?: string }).cursor;
      expect(BigInt(cursor ?? "0") > 0n).toBe(true);
    },
    FRESH_SERVER_TIMEOUT_MS,
  );
});
