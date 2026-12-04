import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import {
  createTestContext,
  trackItem,
  trackType,
  cleanup,
} from "../../utils/setup.js";
import {
  baselineEventId,
  collectUntil,
  withStream,
  withStreamAtCursor,
} from "../../utils/stream.js";
import { openEventStream } from "../../utils/sse.js";

// Both cases are about a gap that closes silently: if the replay path resolves a filter differently from the live path, or a write never reached the log, the client is missing items with nothing erroring, and only a full re-import recovers it.

let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;
let apiKey: string;
let childType: string;

beforeAll(async () => {
  ({ ctx, client, apiUrl, apiKey } = await createTestContext("sync", "replay"));
  childType = `user.${ctx.runId}-replay-child`;
  const registered = await client.registerType({
    id: childType,
    parent: "core.note",
    fields: {},
  });
  expect(
    registered.ok,
    `could not register the subtype: ${JSON.stringify(registered.error)}`,
  ).toBe(true);
  trackType(ctx, childType, client);
});

afterAll(async () => {
  await cleanup(ctx);
});

function itemIds(events: { data: unknown }[]): Set<string> {
  return new Set(
    events
      .map((e) => (e.data as { item?: { id?: string } })?.item?.id)
      .filter((id): id is string => typeof id === "string"),
  );
}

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

describe("replay", () => {
  it("resolves a type filter through the same subtree the live stream does", async (context) => {
    const eventId = await baselineEventId(apiUrl, apiKey, context.signal);

    const child = await client.createItem({
      type: childType,
      source: ctx.source,
      properties: { body: "replay-subtype-child" },
    });
    expect(child.ok).toBe(true);
    trackItem(ctx, child.data.item.id);

    const unrelated = await client.createItem({
      type: "core.task",
      source: ctx.source,
      properties: { title: "replay-subtype-unrelated" },
    });
    expect(
      unrelated.ok,
      `the control item could not be created: ${JSON.stringify(unrelated.error)}`,
    ).toBe(true);
    trackItem(ctx, unrelated.data.item.id);

    // Written last, and the only reason this read can end on an observation: a replay scans the log from the resume point, so an arrived sentinel proves the scan passed everything ahead of it; a quiet window would make a slow page and a dropped item the same result.
    const sentinel = await makeNote("replay-subtype-sentinel");

    const { events } = await withStream(
      apiUrl,
      apiKey,
      { lastEventId: eventId, query: [["type", "core.note"]] },
      (stream) =>
        collectUntil(
          stream,
          (evts) => itemIds(evts).has(sentinel),
          `the replay to reach the sentinel ${sentinel}`,
          context.signal,
        ),
    );
    const replayedIds = itemIds(events);

    // The control. A filter that admits everything would pass the assertion
    // below without resolving anything, so the unrelated type has to be
    // absent for the presence of the child to mean the subtree was resolved.
    expect(
      replayedIds.has(unrelated.data.item.id),
      "the type filter admitted an unrelated type, so it is not filtering",
    ).toBe(false);

    expect(
      replayedIds.has(child.data.item.id),
      `a ${childType} item is a core.note by inheritance and was dropped from a core.note replay`,
    ).toBe(true);
  });

  it("carries a bulk write, so a catch-up after an import is complete", async (context) => {
    await makeNote("replay-bulk-marker");
    const eventId = await baselineEventId(apiUrl, apiKey, context.signal);

    // `enable_fanout: false` is the point of the case: the flag governs outbound work and never whether the write is recorded, and a server that read it as "do not publish" would drop the items from every replay.
    const bulk = await client.bulkItems({
      enable_fanout: false,
      items: [
        {
          type: "core.note",
          source: ctx.source,
          properties: { body: "replay-bulk-one" },
        },
        {
          type: "core.note",
          source: ctx.source,
          properties: { body: "replay-bulk-two" },
        },
      ],
    });
    expect(
      bulk.ok,
      `the bulk write was refused: ${JSON.stringify(bulk.error)}`,
    ).toBe(true);
    // Recorded off the write rather than a listing: a bulk response reports outcomes, so an extraction assuming the single-create shape silently records nothing and the items outlive the run.
    const bulkIds = bulk.data.results
      .map((r) => r.id)
      .filter((id): id is string => typeof id === "string");
    for (const id of bulkIds) trackItem(ctx, id);
    // Before anything else: a skipped or refused entry carries no id, so a short list means items were not written.
    expect(
      bulkIds,
      `the bulk write did not create two items: ${JSON.stringify(bulk.data.results)}`,
    ).toHaveLength(2);

    const sentinel = await makeNote("replay-bulk-sentinel");

    const { events } = await withStream(
      apiUrl,
      apiKey,
      { lastEventId: eventId },
      (stream) =>
        collectUntil(
          stream,
          (evts) => itemIds(evts).has(sentinel),
          `the replay to reach the sentinel ${sentinel}`,
          context.signal,
        ),
    );
    const replayedIds = itemIds(events);

    // The control. A replay that ignored `Last-Event-ID` and dumped the whole
    // log would contain the bulk items for the wrong reason, so no replayed
    // frame may carry an id at or below the cursor the stream resumed from.
    const cursor = BigInt(eventId);
    const atOrBefore = events
      .map((e) => e.id)
      .filter((id): id is string => typeof id === "string" && id !== "")
      .filter((id) => BigInt(id) <= cursor);
    expect(
      atOrBefore,
      `the replay carried events at or before the resume point ${eventId}, so it is not honoring Last-Event-ID`,
    ).toEqual([]);

    for (const id of bulkIds) {
      expect(
        replayedIds.has(id),
        `a bulk-written item (${id}) never reached the event log, so a client catching up after an import is silently short`,
      ).toBe(true);
    }
  });

  it("delivers a subtype's events live to a stream filtered by its parent type, and withholds an unrelated type", async (context) => {
    await withStreamAtCursor(
      apiUrl,
      apiKey,
      { query: [["type", "core.note"]], signal: context.signal },
      async (stream) => {
        const child = await client.createItem({
          type: childType,
          source: ctx.source,
          properties: { body: "live-subtype-child" },
        });
        expect(child.ok).toBe(true);
        trackItem(ctx, child.data.item.id);
        const unrelated = await client.createItem({
          type: "core.task",
          source: ctx.source,
          properties: { title: "live-subtype-unrelated" },
        });
        expect(unrelated.ok).toBe(true);
        trackItem(ctx, unrelated.data.item.id);
        const sentinel = await makeNote("live-subtype-sentinel");

        const { events } = await collectUntil(
          stream,
          (evts) => itemIds(evts).has(sentinel),
          `the sentinel ${sentinel} on a stream filtered to core.note`,
          context.signal,
        );
        const seen = itemIds(events);
        expect(
          seen.has(unrelated.data.item.id),
          "the type filter admitted an unrelated type, so it is not filtering",
        ).toBe(false);
        expect(
          seen.has(child.data.item.id),
          `a ${childType} item is a core.note by inheritance and was dropped from a live core.note stream`,
        ).toBe(true);
      },
    );
  });

  it("takes a list of types as their union, up to ten entries and not eleven", async (context) => {
    await withStreamAtCursor(
      apiUrl,
      apiKey,
      { query: [["type", `core.task, ${childType}`]], signal: context.signal },
      async (stream) => {
        const task = await client.createItem({
          type: "core.task",
          source: ctx.source,
          properties: { title: "union-task" },
        });
        expect(task.ok).toBe(true);
        trackItem(ctx, task.data.item.id);
        const note = await makeNote("union-note");
        const child = await client.createItem({
          type: childType,
          source: ctx.source,
          properties: { body: "union-child" },
        });
        expect(child.ok).toBe(true);
        trackItem(ctx, child.data.item.id);

        const { events } = await collectUntil(
          stream,
          (evts) => itemIds(evts).has(child.data.item.id),
          "the last of two types in the list",
          context.signal,
        );
        const seen = itemIds(events);
        expect(seen.has(task.data.item.id)).toBe(true);
        expect(
          seen.has(note),
          "a type outside the list was delivered, so the list is not filtering",
        ).toBe(false);
      },
    );

    // Ten entries are accepted, blank ones left out of the count, and the
    // eleventh is refused.
    const patterns = (count: number) =>
      Array.from({ length: count - 1 }, (_, i) => `nothing${String(i)}.*`);
    const accepted = [`core.task`, ...patterns(10)].join(",,") + ",";
    const tooMany = ["core.task", ...patterns(11)].join(",");
    const ten = await openEventStream(apiUrl, apiKey, {
      query: [["type", accepted]],
      connectTimeoutMs: 30_000,
    });
    try {
      expect(ten.response.status).toBe(200);
    } finally {
      await ten.close();
    }
    const eleven = await openEventStream(apiUrl, apiKey, {
      query: [["type", tooMany]],
      connectTimeoutMs: 30_000,
    });
    try {
      expect(eleven.response.status).toBe(400);
      expect(
        ((await eleven.response.json()) as { error: { code: string } }).error
          .code,
      ).toBe("validation_error");
    } finally {
      await eleven.close();
    }
  });

  it("announces what a bulk-action job changes to a live stream and to a replay", async (context) => {
    const tag = `replay-job-${ctx.runId}`;
    const rows: string[] = [];
    for (let n = 0; n < 3; n += 1) {
      const created = await client.createItem({
        type: "core.note",
        source: ctx.source,
        tags: [tag],
        properties: { body: `replay-job-${String(n)}` },
      });
      expect(created.ok).toBe(true);
      trackItem(ctx, created.data.item.id);
      rows.push(created.data.item.id);
    }
    const eventId = await baselineEventId(apiUrl, apiKey, context.signal);
    const changed = (events: { event: string; data: unknown }[]) =>
      events
        .filter((e) => e.event === "item.state_changed")
        .map((e) => (e.data as { item?: { id?: string } }).item?.id)
        .filter((id): id is string => id !== undefined && rows.includes(id))
        .sort();

    const live = await withStreamAtCursor(
      apiUrl,
      apiKey,
      { signal: context.signal },
      async (stream) => {
        const queued = await client.bulkAction({
          action: "transition",
          state: "archived",
          filter: { tags: [tag] },
        });
        expect(queued.status).toBe(202);
        const job = await client.pollBulkActionToTerminal(
          (queued.data as { id: string }).id,
          context.signal,
        );
        expect(job.status).toBe("completed");
        expect(job.succeeded).toBe(3);
        const sentinel = await makeNote("replay-job-sentinel");
        const { events } = await collectUntil(
          stream,
          (evts) => itemIds(evts).has(sentinel),
          `the sentinel ${sentinel} after the job finished`,
          context.signal,
        );
        return { events, sentinel };
      },
    );
    expect(changed(live.events)).toEqual([...rows].sort());

    const replayed = await withStream(
      apiUrl,
      apiKey,
      { lastEventId: eventId },
      (stream) =>
        collectUntil(
          stream,
          (evts) => itemIds(evts).has(live.sentinel),
          "the replay to reach the sentinel written after the job",
          context.signal,
        ),
    );
    expect(changed(replayed.events)).toEqual([...rows].sort());
  });
});
