import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import {
  createTestContext,
  trackItem,
  trackEdge,
  cleanup,
} from "../../utils/setup.js";
import type { SseEvent } from "../../utils/sse.js";
import {
  baselineEventId,
  collectUntil,
  withStream,
  withStreamAtCursor,
} from "../../utils/stream.js";

// A connector resumes from the last id it received, a sound cursor only if the stream delivers ids in order, replayed and live alike: an edge frame waits on a read before it is sent, so it can fall behind a higher id and nothing ever replays it. The gap closes silently, which is why it is asserted.

let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;
let apiKey: string;

beforeAll(async () => {
  ({ ctx, client, apiUrl, apiKey } = await createTestContext("sync", "resume"));
});

afterAll(async () => {
  await cleanup(ctx);
});

async function makeNote(body: string): Promise<string> {
  const created = await client.createItem({
    type: "core.note",
    source: ctx.source,
    properties: { body },
  });
  expect(created.ok, `the note could not be created: ${body}`).toBe(true);
  trackItem(ctx, created.data.item.id);
  return created.data.item.id;
}

async function makeEdge(source: string, target: string): Promise<string> {
  const created = await client.createEdge({
    from_id: source,
    to_id: target,
    edge_type: "about",
  });
  expect(
    created.ok,
    `the edge could not be created: ${JSON.stringify(created.error)}`,
  ).toBe(true);
  trackEdge(ctx, created.data.edge.id);
  return created.data.edge.id;
}

function itemIds(events: SseEvent[]): Set<string> {
  return new Set(
    events
      .map((e) => (e.data as { item?: { id?: string } })?.item?.id)
      .filter((id): id is string => typeof id === "string"),
  );
}

// Per frame rather than per edge: an edge created then deleted has two frames, and a read that lost the second would still name the edge.
function edgeFrames(events: SseEvent[]): Set<string> {
  return new Set(
    events
      .map((e) => {
        const id = (e.data as { edge?: { id?: string } })?.edge?.id;
        return typeof id === "string" ? `${e.event}:${id}` : undefined;
      })
      .filter((key): key is string => key !== undefined),
  );
}

function expectAscending(ids: bigint[], read: string): void {
  for (let i = 1; i < ids.length; i += 1) {
    expect(
      ids[i]! > ids[i - 1]!,
      `the ${read} read delivered ids out of order: ${ids.join(", ")}`,
    ).toBe(true);
  }
}

function eventIds(events: SseEvent[]): bigint[] {
  return events
    .map((e) => e.id)
    .filter((id): id is string => typeof id === "string" && id !== "")
    .map((id) => BigInt(id));
}

function announcedHead(events: SseEvent[]): bigint | undefined {
  const frame = events.find((e) => e.event === "stream_cursor");
  const cursor = (frame?.data as { cursor?: unknown } | undefined)?.cursor;
  return typeof cursor === "string" ? BigInt(cursor) : undefined;
}

describe("resuming from the head", () => {
  it("a reader that closes at the head and resumes from its last id misses nothing and repeats nothing", async (context) => {
    await makeNote("resume-marker");
    const eventId = await baselineEventId(apiUrl, apiKey, context.signal);

    const before: string[] = [];
    for (const n of [1, 2, 3, 4, 5]) {
      before.push(await makeNote(`resume-before-${String(n)}`));
    }

    // Writes issued once the stream has announced its head, started from inside the read so they land past it by observation rather than a pause: a server slow to read its head would otherwise see them all land before it and replay the lot.
    // A purge announces every edge of the item before the item, and an edge frame waits on a read before it is sent, where a later frame could overtake it. Each write must arrive exactly once across the two reads.
    let during: string[] = [];
    let duringEdge = "";
    let doomed = "";
    const doomedEdges: string[] = [];
    const write = async (): Promise<void> => {
      const [one, edge, two] = await Promise.all([
        makeNote("resume-during-1"),
        makeEdge(before[0]!, before[1]!),
        makeNote("resume-during-2"),
      ]);
      during = [one, two];
      duringEdge = edge;
      // The item is gone by the time the reads are judged, so neither it
      // nor its edges are tracked for teardown.
      const created = await client.createItem({
        type: "core.note",
        source: ctx.source,
        properties: { body: "resume-purged" },
      });
      expect(created.ok, "the item to purge could not be created").toBe(true);
      doomed = created.data.item.id;
      for (const target of [before[2]!, before[3]!]) {
        const made = await client.createEdge({
          from_id: doomed,
          to_id: target,
          edge_type: "about",
        });
        expect(made.ok, "an edge of the item to purge failed").toBe(true);
        doomedEdges.push(made.data.edge.id);
      }
      const trashed = await client.deleteItem(doomed);
      expect(trashed.ok, "the item could not be trashed").toBe(true);
      const purged = await client.purgeItem(doomed);
      expect(purged.ok, "the item could not be purged").toBe(true);
    };
    const first = await withStream(
      apiUrl,
      apiKey,
      { lastEventId: eventId },
      async (stream) => {
        // A failure inside the writes ends the read with its own message
        // rather than as a read that timed out waiting for the purge.
        let failed: (err: unknown) => void = () => undefined;
        const failure = new Promise<never>((_, reject) => {
          failed = reject;
        });
        let writes: Promise<void> | undefined;
        const read = collectUntil(
          stream,
          (evts) => {
            if (
              writes === undefined &&
              evts.some((e) => e.event === "stream_cursor")
            ) {
              writes = write();
              writes.catch(failed);
            }
            return (
              doomed !== "" &&
              evts.some(
                (e) =>
                  e.event === "item.purged" &&
                  (e.data as { item?: { id?: string } })?.item?.id === doomed,
              )
            );
          },
          "the announced head, then the purge of the item written after it to reach the stream",
          context.signal,
        );
        const { events } = await Promise.race([read, failure]);
        await writes;
        return events;
      },
    );

    const firstIds = eventIds(first);
    const head = announcedHead(first);
    expect(head, "the first read was not announced a head").toBeDefined();
    expect(
      firstIds.length,
      "the first read reached the purge without receiving an event with an id",
    ).toBeGreaterThan(0);
    // The witness that the first read went past its replay: it received
    // ids above the head it was announced, which only live delivery
    // carries.
    expect(
      firstIds.some((id) => id > head!),
      `the first read received no id past the announced head ${String(head!)}, so it never left the replay`,
    ).toBe(true);
    expectAscending(firstIds, "first");
    // The control: a resume that honors `Last-Event-ID` carries no event at or
    // below the cursor it resumed from.
    const atOrBefore = firstIds.filter((id) => id <= BigInt(eventId));
    expect(
      atOrBefore.map(String),
      `the first read carried events at or before its cursor ${eventId}, so it is not resuming from it`,
    ).toEqual([]);
    const lastReceived = firstIds[firstIds.length - 1]!;

    const afterEdge = await makeEdge(before[2]!, before[3]!);
    const after = [
      await makeNote("resume-after-1"),
      await makeNote("resume-after-2"),
    ];
    const sentinel = after[after.length - 1]!;

    const second = await withStream(
      apiUrl,
      apiKey,
      { lastEventId: String(lastReceived) },
      (stream) =>
        collectUntil(
          stream,
          (evts) => itemIds(evts).has(sentinel),
          `the resumed read to reach the sentinel ${sentinel}`,
          context.signal,
        ).then((result) => result.events),
    );

    const secondIds = eventIds(second);
    expectAscending(secondIds, "resumed");
    for (const id of secondIds) {
      expect(
        id > lastReceived,
        `the resumed read carried id ${String(id)}, at or below the cursor ${String(lastReceived)}`,
      ).toBe(true);
    }

    // Once each across the two reads, and once within a read: a frame
    // sent twice under one id would pass a check that only looked across.
    const delivered = new Map<bigint, number>();
    for (const id of [...firstIds, ...secondIds]) {
      delivered.set(id, (delivered.get(id) ?? 0) + 1);
    }
    for (const [id, times] of delivered) {
      expect(
        times,
        `the event ${String(id)} was delivered ${String(times)} times`,
      ).toBe(1);
    }
    const seenFirst = itemIds(first);
    const seenSecond = itemIds(second);
    for (const id of [...before, ...during, doomed, ...after]) {
      expect(
        seenFirst.has(id) || seenSecond.has(id),
        `the item ${id} was delivered by neither read, so a reader resuming from the last id it received has a gap it will never learn about`,
      ).toBe(true);
    }
    const framesFirst = edgeFrames(first);
    const framesSecond = edgeFrames(second);
    const expected = [
      `edge.created:${duringEdge}`,
      ...doomedEdges.map((id) => `edge.created:${id}`),
      ...doomedEdges.map((id) => `edge.deleted:${id}`),
      `edge.created:${afterEdge}`,
    ];
    for (const frame of expected) {
      expect(
        framesFirst.has(frame) || framesSecond.has(frame),
        `the frame ${frame} was delivered by neither read, so an edge frame fell behind the cursor`,
      ).toBe(true);
      expect(
        framesFirst.has(frame) && framesSecond.has(frame),
        `the frame ${frame} was delivered by both reads`,
      ).toBe(false);
    }
  });
});

describe("the order across item and edge frames", () => {
  it("a purge's edge.deleted frames carry lower ids than its item.purged frame, live and replayed", async (context) => {
    const peers = [
      await makeNote("purge-order-a"),
      await makeNote("purge-order-b"),
    ];
    const doomed = await client.createItem({
      type: "core.note",
      source: ctx.source,
      properties: { body: "purge-order-doomed" },
    });
    expect(doomed.ok, "the item to purge could not be created").toBe(true);
    const doomedId = doomed.data.item.id;
    const edgeIds: string[] = [];
    for (const target of peers) {
      const made = await client.createEdge({
        from_id: doomedId,
        to_id: target,
        edge_type: "about",
      });
      expect(made.ok, "an edge of the item to purge failed").toBe(true);
      edgeIds.push(made.data.edge.id);
    }
    const sentinelOf = (events: SseEvent[]) =>
      events.some(
        (e) =>
          e.event === "item.purged" &&
          (e.data as { item?: { id?: string } })?.item?.id === doomedId,
      );

    const eventId = await baselineEventId(apiUrl, apiKey, context.signal);
    const live = await withStreamAtCursor(
      apiUrl,
      apiKey,
      { signal: context.signal },
      async (stream) => {
        expect((await client.deleteItem(doomedId)).ok).toBe(true);
        expect((await client.purgeItem(doomedId)).ok).toBe(true);
        const { events } = await collectUntil(
          stream,
          sentinelOf,
          "the purge of the item to reach the stream",
          context.signal,
        );
        return events;
      },
    );
    const replayed = await withStream(
      apiUrl,
      apiKey,
      { lastEventId: eventId },
      async (stream) => {
        const { events } = await collectUntil(
          stream,
          sentinelOf,
          "the purge of the item to reach the replay",
          context.signal,
        );
        return events;
      },
    );

    for (const [read, events] of [
      ["live", live],
      ["replayed", replayed],
    ] as const) {
      const idOf = (name: string, edge: string): bigint => {
        const frame = events.find(
          (e) =>
            e.event === name &&
            (e.data as { edge?: { id?: string } })?.edge?.id === edge,
        );
        expect(
          frame?.id,
          `the ${read} read carried no ${name} frame for the edge ${edge}`,
        ).toBeDefined();
        return BigInt(frame!.id!);
      };
      const purged = events.find(
        (e) =>
          e.event === "item.purged" &&
          (e.data as { item?: { id?: string } })?.item?.id === doomedId,
      );
      expect(
        purged?.id,
        `the ${read} read carried no item.purged id`,
      ).toBeDefined();
      for (const edge of edgeIds) {
        expect(
          idOf("edge.deleted", edge) < BigInt(purged!.id!),
          `the ${read} read gave the edge ${edge}'s deletion an id past the purge's`,
        ).toBe(true);
      }
    }
    const concerning = (events: SseEvent[]) =>
      events
        .filter((e) => {
          const data = e.data as {
            item?: { id?: string };
            edge?: { id?: string };
          };
          return (
            data.item?.id === doomedId ||
            (data.edge?.id !== undefined && edgeIds.includes(data.edge.id))
          );
        })
        .map((e) => e.event);
    const expected = ["edge.deleted", "edge.deleted", "item.purged"];
    expect(concerning(live).filter((name) => name !== "item.trashed")).toEqual(
      expected,
    );
    expect(
      concerning(replayed).filter((name) => name !== "item.trashed"),
    ).toEqual(expected);
  });
});
