import { expect, vi } from "vitest";
import type {
  BindingDevice,
  Subscription,
} from "../../device/binding-adapter.js";
import {
  answers,
  connected,
  copyItemEvent,
  copyLiveReplay,
  copyStreamCursor,
  refusal,
  wireItem,
} from "../../device/marfa-answers.js";
import type {
  Answer,
  RecordedRequest,
  Responder,
  SseFrame,
  StreamFeed,
} from "../../device/scripted-server.js";
import {
  scriptHydration,
  scriptWrites,
  startBindingHarness,
  type BindingHarness,
} from "./harness.js";

export const HELD: Answer = { kind: "sse", frames: [connected], hold: true };

export const LIVE: Responder = (request) =>
  copyLiveReplay(request.headers["last-event-id"] ?? "10", []);

/** A held stream that names the cursor it was asked from as its own, as a server at that head does. */
export function heldBy(feed: StreamFeed, ...frames: SseFrame[]): Responder {
  return (request) => ({
    kind: "sse",
    frames: [
      connected,
      copyStreamCursor(request.headers["last-event-id"] ?? "10"),
      ...frames,
    ],
    hold: true,
    feed,
  });
}

/** A copy that has taken an event asks from the one before it, and a server holding that event names no head below it. */
export function heldAt(
  head: string,
  feed: StreamFeed,
  ...frames: SseFrame[]
): Responder {
  return () => ({
    kind: "sse",
    frames: [connected, copyStreamCursor(head), ...frames],
    hold: true,
    feed,
  });
}

export function noteMade(id: string, cursor: string): SseFrame {
  return copyItemEvent(
    cursor,
    "item.created",
    wireItem({ id, properties: { title: id, body: id } }),
  );
}

export const BUSY = refusal(503, "unavailable", "busy");

/** Set by the fixture as it goes: an answer set after a hydration has been through the door queues behind the one still repeating. */
export interface Streams {
  set: (...next: Responder[]) => void;
}

export interface Followed extends BindingHarness {
  events: Streams;
}

export async function bindingHarness(
  label: string,
  options: {
    head?: string;
    /** Scripted beside the hydration's, before it, for a door the fixture changes as it goes. */
    setup?: (harness: BindingHarness) => void;
    instance?: () => string;
    streams?: Responder[];
    log?: Responder[];
    hydrate?: boolean;
    items?: Parameters<typeof scriptHydration>[1]["items"];
    catalog?: Answer;
  } = {},
): Promise<Followed> {
  const started = await startBindingHarness(label);
  try {
    if (options.log !== undefined) {
      started.server.copyAnswer("GET", "/events", ...options.log);
    }
    scriptHydration(started.server, {
      head: options.head ?? "10",
      instance: options.instance,
      items: options.items,
      catalog: options.catalog,
    });
    options.setup?.(started);
    let next: Responder[] = options.streams ?? [HELD];
    // After the hydration's own two reads of the log, which the queue gives
    // first.
    started.server.copyAnswer("GET", "/events", (request) => {
      const one = next.length > 1 ? next.shift()! : next[0]!;
      return typeof one === "function" ? one(request) : one;
    });
    if (options.hydrate !== false) {
      const hydration = await started.device.hydrate(["core.note"], "library");
      expect(hydration.ok, JSON.stringify(hydration)).toBe(true);
    }
    return {
      ...started,
      events: {
        set: (...answers) => {
          next = answers;
        },
      },
    };
  } catch (error) {
    await started.stop();
    throw error;
  }
}

export function streamsAsked(
  server: BindingHarness["server"],
): RecordedRequest[] {
  return server.requests.filter((request) => request.pathname === "/events");
}

export async function untilTold(
  follow: Subscription,
  kinds: string[],
  why: string,
): Promise<void> {
  await vi.waitFor(
    () => {
      expect(follow.kinds, why).toEqual(kinds);
    },
    { timeout: 10_000, interval: 20 },
  );
}

export async function nextWait(device: BindingDevice): Promise<number> {
  let asked = 0;
  await vi.waitFor(
    async () => {
      const waits = await device.clock.waits();
      expect(waits, "the follow asked for no wait").toHaveLength(1);
      asked = waits[0]!.askedMs;
    },
    { timeout: 10_000, interval: 20 },
  );
  return asked;
}

export async function untilReached(
  device: BindingDevice,
  point: string,
  count = 1,
): Promise<void> {
  await vi.waitFor(
    async () => {
      expect(
        await device.hooks.reached(point),
        `the engine did not reach ${point}`,
      ).toBeGreaterThanOrEqual(count);
    },
    { timeout: 10_000, interval: 20 },
  );
}

export function takeCreates(
  server: BindingHarness["server"],
  ahead: (take: (request: RecordedRequest) => Answer) => Responder[] = () => [],
): (request: RecordedRequest) => Answer {
  const rows = new Map<string, Record<string, unknown>>();
  const take = (request: { body: string }): Answer => {
    const sent = JSON.parse(request.body) as {
      id: string;
      properties: Record<string, unknown>;
    };
    const row = wireItem({ id: sent.id, properties: sent.properties });
    rows.set(sent.id, row);
    return answers.created(row);
  };
  scriptWrites(server, {
    create: [...ahead(take), take],
    read: [
      (request) => {
        const row = rows.get(request.pathname.split("/").at(-1) ?? "");
        return row
          ? answers.updated(row)
          : refusal(404, "item_not_found", "no such item");
      },
    ],
  });
  return take;
}

export function createsSent(server: BindingHarness["server"]): string[] {
  return server.requests
    .filter(
      (request) => request.method === "POST" && request.pathname === "/items",
    )
    .map((request) => (JSON.parse(request.body) as { id: string }).id);
}

export async function queueNotes(
  device: BindingDevice,
  ...titles: string[]
): Promise<string[]> {
  const ids: string[] = [];
  for (const title of titles) {
    const queued = await device.createItem({
      type: "core.note",
      properties: { title, body: title },
    });
    expect(queued.ok, JSON.stringify(queued)).toBe(true);
    if (queued.ok) ids.push(queued.value.itemId ?? "");
  }
  return ids;
}

export async function untilHeld(
  device: BindingDevice,
  point: string,
): Promise<void> {
  await vi.waitFor(
    async () => {
      expect(
        await device.hooks.waiting(point),
        `no call was held at ${point}`,
      ).toBeGreaterThanOrEqual(1);
    },
    { timeout: 10_000, interval: 20 },
  );
}

export function servedBy(instance: string, answer: Answer): Answer {
  if (answer.kind !== "sse") return answer;
  return {
    ...answer,
    frames: answer.frames.map((frame) =>
      frame.event === "stream_cursor" || frame.event === "stream_live"
        ? {
            ...frame,
            data: {
              ...(frame.data as Record<string, unknown>),
              instance_id: instance,
            },
          }
        : frame,
    ),
  };
}

export async function untilOpen(feed: StreamFeed, open = 1): Promise<void> {
  await vi.waitFor(
    () => {
      expect(feed.open, "the engine held no stream").toBe(open);
    },
    { timeout: 10_000, interval: 20 },
  );
}

/** Waits a while for something that should not happen, so its absence means something. */
export async function quietly(ms = 400): Promise<void> {
  await new Promise((resolve) => setTimeout(resolve, ms));
}

export async function untilOpened(
  feed: StreamFeed,
  count: number,
): Promise<void> {
  await vi.waitFor(
    () => {
      expect(feed.opened, "the engine did not hold a stream again").toBe(count);
    },
    { timeout: 10_000, interval: 20 },
  );
}
