import { createServer } from "node:http";
import type { AddressInfo } from "node:net";
import { v7 as uuidv7 } from "uuid";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  stopFreshServers,
  type FreshServer,
} from "../../utils/fresh-server.js";
import type { SseEvent } from "../../utils/sse.js";
import { callTool, connectMcp, toolResult } from "../../utils/mcp.js";
import { localFetch } from "../../utils/control-request.js";
import { collectUntil, withStream } from "../../utils/stream.js";
import {
  DAY_MS,
  movedClock,
  operatorOf,
  QUIET_SCHEDULE,
  quiet,
  runJob,
  writerOf,
} from "../../utils/moved-clock.js";

const BOOT_HOOK_MS = 2 * FRESH_SERVER_TIMEOUT_MS;

// Nothing a request does ages an item, so each case moves the clock and runs the job. The clock only moves forward, so the cases share one server.

afterAll(stopFreshServers, 2 * FRESH_SERVER_TIMEOUT_MS);

let server: FreshServer;
let writer: MarfaClient;
let operator: MarfaClient;
let clock: ReturnType<typeof movedClock>;
let sequence = 0;

beforeAll(async () => {
  const signal = AbortSignal.timeout(BOOT_HOOK_MS);

  server = await bootFreshServer("housekeeping-feed-expiry", QUIET_SCHEDULE);
  writer = writerOf(server);
  operator = operatorOf(server);
  clock = movedClock(server);
  await quiet(server, ["feed-expiry", "event-log-cleanup"], signal);
}, BOOT_HOOK_MS);

type Registration = Parameters<MarfaClient["registerType"]>[0];

async function register(
  retention_policy?: object | null,
  parent?: string,
): Promise<string> {
  sequence += 1;
  const id = `user.feed-expiry-${String(Date.now())}-${String(sequence)}`;
  const registered = await writer.registerType({
    id,
    fields: parent === undefined ? { title: { type: "string" } } : {},
    ...(parent !== undefined && { parent }),
    ...(retention_policy !== undefined && { retention_policy }),
  } as Registration);
  expect(registered.status, JSON.stringify(registered.error)).toBe(201);
  return id;
}

async function add(
  type: string,
  extra: { tier?: "library" | "feed"; source_id?: string } = {},
): Promise<string> {
  const created = await writer.createItem({
    type,
    tier: "feed",
    properties: { title: `item ${String(++sequence)}` },
    ...extra,
  } as Parameters<MarfaClient["createItem"]>[0]);
  expect(created.status, JSON.stringify(created.error)).toBe(201);
  return created.data.item.id;
}

async function statesOf(type: string): Promise<Record<string, string>> {
  const states: Record<string, string> = {};
  let cursor: string | undefined;
  do {
    const page = await writer.listItems({
      type,
      state: "any",
      tier: "all",
      limit: 100,
      ...(cursor !== undefined && { cursor }),
    });
    expect(page.status, JSON.stringify(page.error)).toBe(200);
    for (const item of page.data.data) states[item.id] = item.state;
    cursor = page.data.next_cursor ?? undefined;
  } while (cursor !== undefined);
  return states;
}

async function stateOf(type: string, id: string): Promise<string | undefined> {
  return (await statesOf(type))[id];
}

async function expire(
  signal: AbortSignal,
): Promise<{ moved: number; held: number }> {
  const run = await runJob(server, "feed-expiry", signal);
  expect(run.outcome, String(run.error)).toBe("succeeded");
  return run.result as { moved: number; held: number };
}

async function justBefore(days: number): Promise<void> {
  await clock.advance(days * DAY_MS - 60_000);
}
async function justAfter(): Promise<void> {
  await clock.advance(120_000);
}

describe("the feed-expiry job", () => {
  it("reports the number of items it moved to the bin and the number it held back", async ({
    signal,
  }) => {
    // First, so that only this case's types have a window to act on.
    const type = await register({ feed_days: 2 });
    const ids = [await add(type), await add(type), await add(type)];

    await clock.advance(3 * DAY_MS);
    const result = await expire(signal);
    expect(result.moved).toBe(3);
    expect(result.held).toBe(0);
    const states = await statesOf(type);
    for (const id of ids) expect(states[id]).toBe("trashed");

    const listed = (await operator.listHousekeeping()).data.data.find(
      (row) => row.name === "feed-expiry",
    );
    expect(listed?.last_outcome).toBe("succeeded");
    expect(listed?.last_result).toMatchObject({ moved: 3, held: 0 });

    // The witness: with nothing left to move, the same run reports none.
    expect((await expire(signal)).moved).toBe(0);
  });

  it("moves a feed item to the bin once its type's days have passed since it arrived, and not before", async ({
    signal,
  }) => {
    const type = await register({ feed_days: 10 });
    const id = await add(type);

    await justBefore(10);
    await expire(signal);
    expect(await stateOf(type, id)).toBe("active");

    await justAfter();
    await expire(signal);
    expect(await stateOf(type, id)).toBe("trashed");
  });

  it("counts from arrival, which a natural-key upsert keeps", async ({
    signal,
  }) => {
    const type = await register({ feed_days: 10 });
    const id = await add(type, { source_id: "arrival/entry-1" });

    await clock.advance(8 * DAY_MS);
    const again = await writer.createItem({
      type,
      tier: "feed",
      source_id: "arrival/entry-1",
      properties: { title: "refreshed" },
    } as Parameters<MarfaClient["createItem"]>[0]);
    expect(again.status, JSON.stringify(again.error)).toBeLessThan(300);
    expect(again.data.item.id).toBe(id);
    expect(again.data.item.properties.title).toBe("refreshed");
    expect(again.data.item.created_at).toBe(
      (await writer.getItem(id)).data.item.created_at,
    );

    await clock.advance(3 * DAY_MS);
    await expire(signal);
    expect(await stateOf(type, id)).toBe("trashed");
  });

  it("judges an item moved from the library to the feed by its arrival, at the next run", async ({
    signal,
  }) => {
    const type = await register({ feed_days: 10 });
    const id = await add(type, { tier: "library" });

    await clock.advance(100 * DAY_MS);
    await expire(signal);
    expect(await stateOf(type, id)).toBe("active");

    const moved = await writer.updateItem(id, { tier: "feed", version: 1 });
    expect(moved.status, JSON.stringify(moved.error)).toBe(200);
    await expire(signal);
    expect(await stateOf(type, id)).toBe("trashed");
    expect((await writer.restoreItem(id)).status).toBe(200);
  });

  it("keeps a library item past the window, and the feed item beside it goes", async ({
    signal,
  }) => {
    const type = await register({ feed_days: 2 });
    const library = await add(type, { tier: "library" });
    const feed = await add(type);

    await clock.advance(5 * DAY_MS);
    await expire(signal);
    const states = await statesOf(type);
    expect(states[feed]).toBe("trashed");
    expect(states[library]).toBe("active");
  });

  it("keeps the items of a type whose window is absent or null, and a child's own window applies", async ({
    signal,
  }) => {
    const bare = await register();
    const expiring = await register({ feed_days: 5 });
    const keeping = await register({ feed_days: null }, expiring);
    const below = await register(undefined, keeping);
    const own = await register({ feed_days: 3 }, keeping);
    const kept = [
      [bare, await add(bare)],
      [keeping, await add(keeping)],
      [below, await add(below)],
    ] as const;
    // The witnesses: the parent expires, and a child naming a window under
    // the one that keeps goes by that window.
    const goes = [
      [expiring, await add(expiring)],
      [own, await add(own)],
    ] as const;

    await clock.advance(10 * DAY_MS);
    await expire(signal);
    for (const [type, id] of kept)
      expect(await stateOf(type, id)).toBe("active");
    for (const [type, id] of goes) {
      expect(await stateOf(type, id)).toBe("trashed");
    }
  });

  it("takes a child's window from its parent, and a grandchild's from the chain", async ({
    signal,
  }) => {
    const parent = await register({ feed_days: 10 });
    const child = await register(undefined, parent);
    const grandchild = await register(undefined, child);
    const sooner = await register({ feed_days: 2 }, child);
    const ids = {
      parent: await add(parent),
      child: await add(child),
      grandchild: await add(grandchild),
      sooner: await add(sooner),
    };

    await clock.advance(5 * DAY_MS);
    await expire(signal);
    expect(await stateOf(sooner, ids.sooner)).toBe("trashed");
    expect(await stateOf(parent, ids.parent)).toBe("active");
    expect(await stateOf(child, ids.child)).toBe("active");
    expect(await stateOf(grandchild, ids.grandchild)).toBe("active");

    await clock.advance(6 * DAY_MS);
    await expire(signal);
    expect(await stateOf(parent, ids.parent)).toBe("trashed");
    expect(await stateOf(child, ids.child)).toBe("trashed");
    expect(await stateOf(grandchild, ids.grandchild)).toBe("trashed");
  });

  it("applies the window a type has at the next run when it is changed after the items arrived", async ({
    signal,
  }) => {
    const type = await register({ feed_days: 30 });
    const id = await add(type);

    await clock.advance(5 * DAY_MS);
    await expire(signal);
    expect(await stateOf(type, id)).toBe("active");

    const current = await writer.getType(type);
    const replaced = await writer.replaceType(type, {
      ...current.data,
      retention_policy: { feed_days: 1 },
    });
    expect(replaced.status, JSON.stringify(replaced.error)).toBe(200);
    await expire(signal);
    expect(await stateOf(type, id)).toBe("trashed");
  });

  it("keeps a feed item a person archived, and the active one beside it goes", async ({
    signal,
  }) => {
    const type = await register({ feed_days: 2 });
    const archived = await add(type);
    const active = await add(type);
    expect((await writer.transitionItem(archived, "archived")).status).toBe(
      200,
    );

    await clock.advance(5 * DAY_MS);
    await expire(signal);
    const states = await statesOf(type);
    expect(states[archived]).toBe("archived");
    expect(states[active]).toBe("trashed");
  });

  it("leaves an item already in the bin where it is, with no second announcement", async ({
    signal,
  }) => {
    const type = await register({ feed_days: 2 });
    const binned = await add(type);
    const live = await add(type);
    expect((await writer.deleteItem(binned)).status).toBe(200);
    const cursor = await cursorNow();

    await clock.advance(5 * DAY_MS);
    await expire(signal);
    const states = await statesOf(type);
    expect(states[binned]).toBe("trashed");
    expect(states[live]).toBe("trashed");

    // The live item's announcement closes the read, so the absence of the
    // binned one's is settled by a later frame and not by a quiet window.
    const events = await readFrom(cursor, (seen) =>
      seen.some((e) => e.event === "item.trashed" && itemOf(e) === live),
    );
    expect(events.filter((e) => itemOf(e) === binned)).toEqual([]);
  });

  it("does not move an item again that was brought back from the bin, by restore or by transition", async ({
    signal,
  }) => {
    const type = await register({ feed_days: 2 });
    const viaRestore = await add(type);
    const viaTransition = await add(type);

    await clock.advance(5 * DAY_MS);
    await expire(signal);
    const first = await statesOf(type);
    expect(first[viaRestore]).toBe("trashed");
    expect(first[viaTransition]).toBe("trashed");

    expect((await writer.restoreItem(viaRestore)).status).toBe(200);
    expect((await writer.transitionItem(viaTransition, "active")).status).toBe(
      200,
    );

    await clock.advance(10 * DAY_MS);
    await expire(signal);
    const second = await statesOf(type);
    expect(second[viaRestore]).toBe("active");
    expect(second[viaTransition]).toBe("active");

    // The witness: a fresh item of the type is moved by the same run.
    const fresh = await add(type);
    await clock.advance(5 * DAY_MS);
    await expire(signal);
    expect(await stateOf(type, fresh)).toBe("trashed");
    expect((await statesOf(type))[viaRestore]).toBe("active");
  });

  it("keeps an item brought back from the bin through an archive restored into a new instance", async ({
    signal,
  }) => {
    const type = await register({ feed_days: 2 });
    const restored = await add(type);

    await clock.advance(5 * DAY_MS);
    await expire(signal);
    expect(await stateOf(type, restored)).toBe("trashed");
    const brought = await writer.restoreItem(restored);
    expect(brought.status).toBe(200);
    expect(brought.data.item.restored_at).toEqual(expect.any(String));
    // The witness arrives after the run, so it was never in the bin.
    const never = await add(type);

    const archive = await writer.exportArchive({ type });
    expect(archive.status, JSON.stringify(archive.error)).toBe(200);

    const target = await bootFreshServer(
      "housekeeping-feed-expiry-restore",
      QUIET_SCHEDULE,
    );
    const owner = new MarfaClient({
      baseUrl: target.apiUrl,
      apiKey: "",
      controlSocket: target.controlSocket,
    });
    const imported = await owner.restoreArchive(archive.data);
    expect(imported.ok, JSON.stringify(imported.error)).toBe(true);
    expect(imported.data.imported).toBe(2);
    await quiet(target, ["feed-expiry"], signal);

    // The target's clock is behind the source's; carry it a window past both.
    await target.advanceClock(clock.now() - Date.now() + 5 * DAY_MS);
    const run = await runJob(target, "feed-expiry", signal);
    expect(run.outcome, String(run.error)).toBe("succeeded");
    const read = (id: string) => writerOf(target).getItem(id);
    const kept = (await read(restored)).data.item;
    expect(kept.state).toBe("active");
    expect(kept.restored_at).toBe(brought.data.item.restored_at);
    expect((await read(never)).status).toBe(404);
  });

  it("keeps the items of a type that was force-deleted, and judges them once it is registered again", async ({
    signal,
  }) => {
    const type = await register({ feed_days: 2 });
    const id = await add(type);
    const removed = await writer.deleteType(type, true);
    expect(removed.status, JSON.stringify(removed.error)).toBe(200);

    await clock.advance(5 * DAY_MS);
    await expire(signal);
    const kept = await writer.getItem(id);
    expect(kept.status, JSON.stringify(kept.error)).toBe(200);
    expect(kept.data.item.state).toBe("active");

    const again = await writer.registerType({
      id: type,
      fields: { title: { type: "string" } },
      retention_policy: { feed_days: 2 },
    } as Registration);
    expect(again.status, JSON.stringify(again.error)).toBe(201);
    await expire(signal);
    expect(await stateOf(type, id)).toBe("trashed");
  });

  it("moves every expired item however many there are", async ({ signal }) => {
    const type = await register({ feed_days: 1 });
    const created = await writer.bulkItems({
      items: Array.from({ length: 250 }, (_, n) => ({
        type,
        tier: "feed" as const,
        properties: { title: `bulk ${String(n)}` },
      })),
    });
    expect(created.status, JSON.stringify(created.error)).toBeLessThan(300);

    await clock.advance(3 * DAY_MS);
    const result = await expire(signal);
    expect(result.moved).toBeGreaterThanOrEqual(250);
    const states = Object.values(await statesOf(type));
    expect(states).toHaveLength(250);
    expect(states.every((state) => state === "trashed")).toBe(true);
  });
});

describe("what the move to the bin is", () => {
  async function expiredOne(signal: AbortSignal): Promise<{
    type: string;
    id: string;
    cursor: string;
  }> {
    const type = await register({ feed_days: 1 });
    const id = await add(type);
    const cursor = await cursorNow();
    await clock.advance(3 * DAY_MS);
    await expire(signal);
    expect(await stateOf(type, id)).toBe("trashed");
    return { type, id, cursor };
  }

  it("keeps an expired item in the bin, where a restore brings it back active", async ({
    signal,
  }) => {
    const { type, id } = await expiredOne(signal);
    const restored = await writer.restoreItem(id);
    expect(restored.status, JSON.stringify(restored.error)).toBe(200);
    expect(restored.data.item.state).toBe("active");
    expect(await stateOf(type, id)).toBe("active");
  });

  it("takes an expired item out of search, which matched it before the move", async ({
    signal,
  }) => {
    const type = await register({ feed_days: 1 });
    const word = `expiring${String(Date.now())}`;
    const created = await writer.createItem({
      type,
      tier: "feed",
      properties: { title: `entry ${word}` },
    } as Parameters<MarfaClient["createItem"]>[0]);
    expect(created.status, JSON.stringify(created.error)).toBe(201);
    const matched = async (state: string) => {
      const found = await writer.search(word, { type, state, tier: "all" });
      expect(found.status, JSON.stringify(found.error)).toBe(200);
      return found.data.data.map((hit) => hit.item.id);
    };
    expect(await matched("active")).toEqual([created.data.item.id]);

    await clock.advance(3 * DAY_MS);
    await expire(signal);
    expect(await stateOf(type, created.data.item.id)).toBe("trashed");
    expect(await matched("trashed")).toEqual([]);
    expect(await matched("any")).toEqual([]);
  });

  it("records no mover on an item it moved to the bin, where a key's delete records one", async ({
    signal,
  }) => {
    const { type, id } = await expiredOne(signal);
    const deleted = await add(type);
    expect((await writer.deleteItem(deleted)).status).toBe(200);
    const listed = await localFetch(
      server.controlSocket,
      `${server.apiUrl}/trash?limit=200`,
    );
    expect(listed.status).toBe(200);
    const rows = (
      (await listed.json()) as {
        data: { id: string; trashed_by: { kind: string } | null }[];
      }
    ).data;
    expect(rows.find((row) => row.id === id)?.trashed_by).toBeNull();
    // The witness: a delete by a key records who moved the item.
    expect(rows.find((row) => row.id === deleted)?.trashed_by?.kind).toBe(
      "key",
    );
  });

  it("announces item.trashed for an expired item", async ({ signal }) => {
    const { id, cursor } = await expiredOne(signal);
    const events = await readFrom(cursor, (seen) =>
      seen.some((e) => e.event === "item.trashed" && itemOf(e) === id),
    );
    const frames = events.filter(
      (e) => e.event === "item.trashed" && itemOf(e) === id,
    );
    expect(frames).toHaveLength(1);
    expect(frames[0]!.id).toBeDefined();
  });

  it("records an audit entry naming the type and the items it moved", async ({
    signal,
  }) => {
    const { type, id } = await expiredOne(signal);
    const audit = await operator.listAudit({ action: "items.feed_expired" });
    expect(audit.status, JSON.stringify(audit.error)).toBe(200);
    const entry = audit.data.data.find(
      (row) =>
        row.details.type === type &&
        Array.isArray(row.details.item_ids) &&
        row.details.item_ids.includes(id),
    );
    expect(entry).toBeDefined();
    expect(entry!.details.moved).toBe(1);
  });

  it("leaves a library item linked from a feed item by derived-from active and unchanged", async ({
    signal,
  }) => {
    const type = await register({ feed_days: 1 });
    const feed = await add(type);
    const copy = await writer.createItem({
      type: "core.note",
      tier: "library",
      properties: { body: "a copy a person made" },
    } as Parameters<MarfaClient["createItem"]>[0]);
    expect(copy.status, JSON.stringify(copy.error)).toBe(201);
    const edge = await writer.createEdge({
      from_id: copy.data.item.id,
      to_id: feed,
      edge_type: "derived-from",
    });
    expect(edge.status, JSON.stringify(edge.error)).toBe(201);
    const before = (await writer.getItem(copy.data.item.id)).data.item;

    await clock.advance(3 * DAY_MS);
    await expire(signal);
    expect(await stateOf(type, feed)).toBe("trashed");
    const after = (await writer.getItem(copy.data.item.id)).data.item;
    expect(after).toEqual(before);
    expect(after.state).toBe("active");
    expect(after.tier).toBe("library");
  });
});

describe("what the move to the bin takes with it", () => {
  async function parentOf(
    type: string,
    parent: string,
    child: string,
  ): Promise<void> {
    const edge = await writer.createEdge({
      from_id: parent,
      to_id: child,
      edge_type: "parent-of",
    });
    expect(edge.status, JSON.stringify(edge.error)).toBe(201);
    expect(type).toBeDefined();
  }

  it("takes a parent with its children when all of them are expired feed items", async ({
    signal,
  }) => {
    const type = await register({ feed_days: 3 });
    const parent = await add(type);
    const child = await add(type);
    await parentOf(type, parent, child);

    await clock.advance(5 * DAY_MS);
    expect((await expire(signal)).moved).toBe(2);
    const states = await statesOf(type);
    expect(states[parent]).toBe("trashed");
    expect(states[child]).toBe("trashed");
  });

  it("holds back a parent whose children include an item that has not expired or is in the library", async ({
    signal,
  }) => {
    const type = await register({ feed_days: 10 });
    const parent = await add(type);
    const old = await add(type);
    await parentOf(type, parent, old);

    await clock.advance(6 * DAY_MS);
    const young = await add(type);
    const library = await add(type, { tier: "library" });
    await parentOf(type, parent, young);
    await parentOf(type, parent, library);

    await clock.advance(5 * DAY_MS);
    const first = await expire(signal);
    expect(first.held).toBeGreaterThanOrEqual(1);
    let states = await statesOf(type);
    expect(states[old]).toBe("trashed");
    expect(states[parent]).toBe("active");
    expect(states[young]).toBe("active");
    expect(states[library]).toBe("active");

    // The witness: the young child comes of age, and the library item is the
    // one thing left that holds the parent.
    await clock.advance(6 * DAY_MS);
    await expire(signal);
    states = await statesOf(type);
    expect(states[young]).toBe("trashed");
    expect(states[parent]).toBe("active");
    expect(states[library]).toBe("active");
  });

  it("holds back an item with an excerpt in the library until the excerpt is gone", async ({
    signal,
  }) => {
    const type = await register({ feed_days: 2 });
    const page = await add(type);
    const beside = await add(type);
    const highlight = await writer.createItem({
      type: "core.highlight",
      tier: "library",
      properties: { text: "a passage a person kept" },
      edges: { "excerpt-of": [page] },
    } as Parameters<MarfaClient["createItem"]>[0]);
    expect(highlight.status, JSON.stringify(highlight.error)).toBe(201);
    const { id } = highlight.data.item;

    await clock.advance(5 * DAY_MS);
    expect((await expire(signal)).held).toBeGreaterThanOrEqual(1);
    expect(await stateOf(type, beside)).toBe("trashed");
    expect(await stateOf(type, page)).toBe("active");
    expect((await writer.getItem(id)).data.item.state).toBe("active");

    // The witness: with the excerpt in the bin, nothing holds the page.
    expect((await writer.deleteItem(id)).status).toBe(200);
    await expire(signal);
    expect(await stateOf(type, page)).toBe("trashed");
  });

  it("holds back an item whose delete an edge with cascade_on_delete block refuses", async ({
    signal,
  }) => {
    const type = await register({ feed_days: 1 });
    const edgeType = `user.feed-expiry-block-${String(Date.now())}-${String(++sequence)}`;
    const registered = await writer.registerEdgeType({
      id: edgeType,
      label: "Test edge type",
      cardinality: "many-to-many",
      from_type_constraints: ["*"],
      to_type_constraints: ["*"],
      cascade_on_delete: "block",
    } as Parameters<MarfaClient["registerEdgeType"]>[0]);
    expect(registered.status, JSON.stringify(registered.error)).toBe(201);
    const held = await add(type);
    const free = await add(type);
    const other = await writer.createItem({
      type: "core.note",
      tier: "library",
      properties: { body: "refuses the delete" },
    } as Parameters<MarfaClient["createItem"]>[0]);
    const edge = await writer.createEdge({
      from_id: other.data.item.id,
      to_id: held,
      edge_type: edgeType,
    });
    expect(edge.status, JSON.stringify(edge.error)).toBe(201);

    await clock.advance(3 * DAY_MS);
    const result = await expire(signal);
    expect(result.held).toBeGreaterThanOrEqual(1);
    const states = await statesOf(type);
    expect(states[held]).toBe("active");
    expect(states[free]).toBe("trashed");
  });
});

describe("a natural-key write after the job binned the item", () => {
  const peek = (id: string) => writer.getItem(id, "any");

  type Created = Awaited<ReturnType<MarfaClient["createItem"]>>;

  function keyed(type: string, source_id: string, title: string) {
    return writer.createItem({
      type,
      tier: "feed",
      source_id,
      properties: { title },
    } as Parameters<MarfaClient["createItem"]>[0]);
  }

  async function expiredKeyed(
    signal: AbortSignal,
    days = 1,
  ): Promise<{ type: string; id: string; key: string }> {
    const type = await register({ feed_days: days });
    const key = `nk/${String(Date.now())}-${String(++sequence)}`;
    const id = await add(type, { source_id: key });
    await clock.advance((days + 2) * DAY_MS);
    await expire(signal);
    expect(await stateOf(type, id)).toBe("trashed");
    return { type, id, key };
  }

  function createdAs(made: Created, old: string): string {
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    expect(made.data.acknowledged).toBeUndefined();
    expect(made.data.item.id).not.toBe(old);
    expect(made.data.item.state).toBe("active");
    return made.data.item.id;
  }

  it("creates a new item, moves the key off the binned one and announces both", async ({
    signal,
  }) => {
    const { type, id, key } = await expiredKeyed(signal);
    const before = (await peek(id)).data.item;
    expect(before.source_id).toBe(key);
    const cursor = await cursorNow();

    const made = await keyed(type, key, "raised again");
    const fresh = createdAs(made, id);
    expect(made.data.item.source_id).toBe(key);
    expect(made.data.item.properties.title).toBe("raised again");

    const old = (await peek(id)).data.item;
    expect(old.state).toBe("trashed");
    expect(old.source_id ?? null).toBeNull();
    expect(old.version).toBe(before.version + 1);
    expect(old.properties.title).toBe(before.properties.title);

    const events = await readFrom(cursor, (seen) =>
      seen.some((e) => e.event === "item.created" && itemOf(e) === fresh),
    );
    const moved = events.find(
      (e) => e.event === "item.updated" && itemOf(e) === id,
    );
    expect(
      moved,
      "no event told of the key leaving the binned item",
    ).toBeDefined();
    const announced = (
      moved!.data as { item: { source_id?: string; state: string } }
    ).item;
    expect(announced.state).toBe("trashed");
    expect(announced.source_id).toBeUndefined();
    const order = events.map((e) => itemOf(e));
    expect(order.indexOf(id)).toBeLessThan(order.indexOf(fresh));

    const found = await writer.lookupItems({
      type,
      source_ids: [key],
      source: made.data.item.source ?? undefined,
    });
    expect(found.data.data.map((item) => item.id)).toEqual([fresh]);
  });

  it("answers an item a person trashed as acknowledged and writes nothing, where an expired one beside it is replaced", async ({
    signal,
  }) => {
    const { type, id, key } = await expiredKeyed(signal);
    const mine = `nk/mine-${String(Date.now())}-${String(++sequence)}`;
    const trashedId = await add(type, { source_id: mine });
    expect((await writer.deleteItem(trashedId)).status).toBe(200);
    const held = (await peek(trashedId)).data.item;

    const ack = await keyed(type, mine, "again");
    expect(ack.status, JSON.stringify(ack.error)).toBe(200);
    expect(ack.data.acknowledged).toBe(true);
    expect(ack.data.item.id).toBe(trashedId);
    expect(ack.data.item.state).toBe("trashed");
    const after = (await peek(trashedId)).data.item;
    expect(after.version).toBe(held.version);
    expect(after.source_id).toBe(mine);

    // The witness: the same write by the expired item's key does write.
    createdAs(await keyed(type, key, "again"), id);
  });

  it("creates the item for a bulk entry under upsert, and skips one that a person trashed", async ({
    signal,
  }) => {
    const { type, id, key } = await expiredKeyed(signal);
    const mine = `nk/mine-${String(Date.now())}-${String(++sequence)}`;
    const trashedId = await add(type, { source_id: mine });
    expect((await writer.deleteItem(trashedId)).status).toBe(200);

    const page = await writer.bulkItems({
      mode: "upsert",
      items: [
        { type, tier: "feed", source_id: mine, properties: { title: "p" } },
        { type, tier: "feed", source_id: key, properties: { title: "e" } },
      ],
    });
    expect(page.status, JSON.stringify(page.error)).toBe(200);
    expect(page.data.results[0]).toMatchObject({
      outcome: "skipped",
      reason: "trashed",
      id: trashedId,
    });
    const entry = page.data.results[1]!;
    expect(entry.outcome).toBe("created");
    expect(entry.id).not.toBe(id);
    const old = (await peek(id)).data.item;
    expect(old.state).toBe("trashed");
    expect(old.source_id ?? null).toBeNull();
    const fresh = (await peek(entry.id!)).data.item;
    expect(fresh).toMatchObject({ state: "active", source_id: key });
    expect(fresh.properties.title).toBe("e");
  });

  it("creates the item when the binned item went with its host", async ({
    signal,
  }) => {
    const type = await register({ feed_days: 3 });
    const parent = await add(type);
    const key = `nk/child-${String(Date.now())}-${String(++sequence)}`;
    const child = await add(type, { source_id: key });
    const edge = await writer.createEdge({
      from_id: parent,
      to_id: child,
      edge_type: "parent-of",
    });
    expect(edge.status, JSON.stringify(edge.error)).toBe(201);
    await clock.advance(5 * DAY_MS);
    expect((await expire(signal)).moved).toBeGreaterThanOrEqual(2);
    const binned = (await peek(child)).data.item;
    expect(binned.trashed_with, "the child was not binned with its host").toBe(
      parent,
    );

    const fresh = createdAs(await keyed(type, key, "after"), child);
    const old = (await peek(child)).data.item;
    expect(old.source_id ?? null).toBeNull();
    expect(old.trashed_with).toBe(parent);
    expect((await peek(fresh)).data.item.source_id).toBe(key);
  });

  it("brings the binned item back without the key, and the new item keeps it", async ({
    signal,
  }) => {
    const { type, id, key } = await expiredKeyed(signal);
    const fresh = createdAs(await keyed(type, key, "new"), id);

    const restored = await writer.restoreItem(id);
    expect(restored.status, JSON.stringify(restored.error)).toBe(200);
    expect(restored.data.item.state).toBe("active");
    expect(restored.data.item.source_id ?? null).toBeNull();
    expect((await peek(fresh)).data.item.source_id).toBe(key);
  });

  it("applies a repeat of the write as an upsert onto the new item", async ({
    signal,
  }) => {
    const { type, id, key } = await expiredKeyed(signal);
    const fresh = createdAs(await keyed(type, key, "first"), id);

    const again = await keyed(type, key, "second");
    expect(again.status, JSON.stringify(again.error)).toBe(200);
    expect(again.data.item.id).toBe(fresh);
    expect(again.data.item.properties.title).toBe("second");
    expect(again.data.acknowledged).toBeUndefined();
  });

  it("makes one item of two such writes sent at once", async ({ signal }) => {
    const { type, id, key } = await expiredKeyed(signal);
    const answers = await Promise.all([
      keyed(type, key, "left"),
      keyed(type, key, "right"),
    ]);
    expect(answers.map((made) => made.status).sort()).toEqual([200, 201]);
    expect(answers[0].data.item.id).toBe(answers[1].data.item.id);
    expect(answers[0].data.item.id).not.toBe(id);
    const found = await writer.lookupItems({
      type,
      source_ids: [key],
      source: answers[0].data.item.source ?? undefined,
    });
    expect(found.data.data).toHaveLength(1);
  });

  it("creates the item whatever version and edges the write read of the binned one", async ({
    signal,
  }) => {
    const { type, id, key } = await expiredKeyed(signal);
    const held = (await peek(id)).data.item;
    const made = await writer.createItem({
      type,
      tier: "feed",
      source_id: key,
      version: held.version,
      properties: { title: "read the old one" },
      edges: { "parent-of": [] },
      read_edges: { "parent-of": [{ id, version: 1 }] },
    } as Parameters<MarfaClient["createItem"]>[0]);
    createdAs(made, id);
    expect(made.data.item.version).toBe(1);
  });

  it("creates the item on a save through marfa_create", async ({ signal }) => {
    const { type, id, key } = await expiredKeyed(signal);
    const mcp = await connectMcp(server.apiUrl, server.workingKey);
    try {
      const saved = toolResult(
        await callTool(mcp, "marfa_create", {
          type,
          properties: { title: "saved again" },
          source_id: key,
        }),
      );
      expect(saved).toMatchObject({ created: true, updated: false });
      expect(saved.id).not.toBe(id);
      expect((await peek(saved.id as string)).data.item).toMatchObject({
        state: "active",
        source_id: key,
      });
      expect((await peek(id)).data.item.source_id ?? null).toBeNull();
    } finally {
      await mcp.close();
    }
  });

  it("attaches the file to the new item on a save through marfa_create that names attach_to", async ({
    signal,
  }) => {
    const type = await register({ feed_days: 1 }, "core.file");
    const key = `nk/${String(Date.now())}-${String(++sequence)}`;
    const note = await writer.createItem({
      type: "core.note",
      tier: "library",
      properties: { title: "Receipts" },
    } as Parameters<MarfaClient["createItem"]>[0]);
    expect(note.status, JSON.stringify(note.error)).toBe(201);
    const target = note.data.item.id;

    const host = createServer((_req, res) => {
      res.writeHead(200, { "Content-Type": "application/pdf" });
      res.end("%PDF-1.7 receipt");
    });
    await new Promise<void>((resolve) =>
      host.listen(0, "127.0.0.1", () => {
        resolve();
      }),
    );
    const mcp = await connectMcp(server.apiUrl, server.workingKey);
    try {
      // The file fetch refuses a loopback address, so the name resolves to a public one that reaches this host.
      await server.setFault("resolve:receipts.test=93.184.216.34>127.0.0.1");
      const { port } = host.address() as AddressInfo;
      const save = {
        type,
        tier: "feed",
        source_id: key,
        url: `http://receipts.test:${String(port)}/receipt.pdf`,
      };
      const first = toolResult(await callTool(mcp, "marfa_create", save));
      const id = first.id as string;
      await clock.advance(3 * DAY_MS);
      await expire(signal);
      expect(await stateOf(type, id)).toBe("trashed");

      const saved = toolResult(
        await callTool(mcp, "marfa_create", { ...save, attach_to: target }),
      );
      expect(saved).toMatchObject({ created: true, attached_to: target });
      expect(saved.id).not.toBe(id);
      expect((await peek(id)).data.item.state).toBe("trashed");
      const edges = await writer.listItemBackrefs(target, {
        edge_type: "attached-to",
      });
      expect(edges.status, JSON.stringify(edges.error)).toBe(200);
      expect(edges.data.data.map((edge) => edge.from_id)).toEqual([saved.id]);
    } finally {
      await mcp.close();
      await server.clearFault();
      host.closeAllConnections();
      await new Promise<void>((resolve) =>
        host.close(() => {
          resolve();
        }),
      );
    }
  });

  it("creates the item under an id no item holds", async ({ signal }) => {
    const { type, id, key } = await expiredKeyed(signal);
    const named = uuidv7();
    const made = await writer.createItem({
      type,
      id: named,
      tier: "feed",
      source_id: key,
      properties: { title: "named" },
    } as Parameters<MarfaClient["createItem"]>[0]);
    expect(createdAs(made, id)).toBe(named);
  });

  it("acknowledges a write that names the binned item's own id with its key, and writes nothing", async ({
    signal,
  }) => {
    const { type, id, key } = await expiredKeyed(signal);
    const held = (await peek(id)).data.item;
    const ack = await writer.createItem({
      type,
      id,
      tier: "feed",
      source_id: key,
      properties: { title: "by id" },
    } as Parameters<MarfaClient["createItem"]>[0]);
    expect(ack.status, JSON.stringify(ack.error)).toBe(200);
    expect(ack.data.acknowledged).toBe(true);
    const after = (await peek(id)).data.item;
    expect(after.state).toBe("trashed");
    expect(after.version).toBe(held.version);
    expect(after.source_id).toBe(key);
  });

  async function expiredLinked(
    signal: AbortSignal,
  ): Promise<{ type: string; id: string; key: string; link: string }> {
    sequence += 1;
    const type = `user.feed-expiry-linked-${String(Date.now())}-${String(sequence)}`;
    const registered = await writer.registerType({
      id: type,
      fields: { title: { type: "string" }, url: { type: "string" } },
      link_field: "url",
      retention_policy: { feed_days: 1 },
    } as Registration);
    expect(registered.status, JSON.stringify(registered.error)).toBe(201);
    const key = `nk/linked-${String(Date.now())}-${String(sequence)}`;
    const link = `https://example.test/${key}`;
    const made = await writer.createItem({
      type,
      tier: "feed",
      source_id: key,
      properties: { title: "linked", url: link },
    } as Parameters<MarfaClient["createItem"]>[0]);
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    const id = made.data.item.id;
    await clock.advance(3 * DAY_MS);
    await expire(signal);
    expect(await stateOf(type, id)).toBe("trashed");
    return { type, id, key, link };
  }

  it("takes the link off the binned item with its key, so a create of a type with a link succeeds", async ({
    signal,
  }) => {
    const { type, id, key, link } = await expiredLinked(signal);

    const made = await writer.createItem({
      type,
      tier: "feed",
      source_id: key,
      properties: { title: "raised again", url: link },
    } as Parameters<MarfaClient["createItem"]>[0]);
    const fresh = createdAs(made, id);
    expect(made.data.item.properties.url).toBe(link);

    const old = (await peek(id)).data.item;
    expect(old.state).toBe("trashed");
    expect(old.source_id ?? null).toBeNull();
    expect(old.properties.url).toBeUndefined();
    expect(old.properties.title).toBe("linked");

    const found = await writer.lookupItems({ type, links: [link] });
    expect(found.data.data.map((item) => item.id)).toEqual([fresh]);

    // The witness: a link that another item holds still refuses a write.
    const taken = await writer.createItem({
      type,
      tier: "feed",
      source_id: `${key}/other`,
      properties: { title: "other", url: link },
    } as Parameters<MarfaClient["createItem"]>[0]);
    expect(taken.status).toBe(409);
    expect(taken.error?.error.code).toBe("link_taken");
  });

  it("brings a binned item back without its link, and the new item keeps the link", async ({
    signal,
  }) => {
    const { type, id, key, link } = await expiredLinked(signal);
    const fresh = createdAs(
      await writer.createItem({
        type,
        tier: "feed",
        source_id: key,
        properties: { title: "new", url: link },
      } as Parameters<MarfaClient["createItem"]>[0]),
      id,
    );

    const restored = await writer.restoreItem(id);
    expect(restored.status, JSON.stringify(restored.error)).toBe(200);
    expect(restored.data.item.state).toBe("active");
    expect(restored.data.item.source_id ?? null).toBeNull();
    expect(restored.data.item.properties.url).toBeUndefined();

    const edited = await writer.updateItem(id, {
      version: restored.data.item.version,
      properties: { title: "edited after restore" },
    } as Parameters<MarfaClient["updateItem"]>[1]);
    expect(edited.status, JSON.stringify(edited.error)).toBe(200);
    expect(edited.data.item.properties.url).toBeUndefined();
    const held = await writer.lookupItems({ type, links: [link] });
    expect(held.data.data.map((item) => item.id)).toEqual([fresh]);
  });

  it("brings back a binned item of a type that requires its link without one, and refuses an edit that names none", async ({
    signal,
  }) => {
    sequence += 1;
    const type = `user.feed-expiry-required-link-${String(Date.now())}-${String(sequence)}`;
    const registered = await writer.registerType({
      id: type,
      fields: {
        title: { type: "string" },
        url: { type: "string", required: true },
      },
      link_field: "url",
      retention_policy: { feed_days: 1 },
    } as Registration);
    expect(registered.status, JSON.stringify(registered.error)).toBe(201);
    const key = `nk/required-${String(Date.now())}-${String(sequence)}`;
    const link = `https://example.test/${key}`;
    const made = await writer.createItem({
      type,
      tier: "feed",
      source_id: key,
      properties: { title: "required", url: link },
    } as Parameters<MarfaClient["createItem"]>[0]);
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    const id = made.data.item.id;
    await clock.advance(3 * DAY_MS);
    await expire(signal);
    expect(await stateOf(type, id)).toBe("trashed");

    const fresh = createdAs(
      await writer.createItem({
        type,
        tier: "feed",
        source_id: key,
        properties: { title: "new", url: link },
      } as Parameters<MarfaClient["createItem"]>[0]),
      id,
    );

    const restored = await writer.restoreItem(id);
    expect(restored.status, JSON.stringify(restored.error)).toBe(200);
    expect(restored.data.item.state).toBe("active");
    expect(restored.data.item.properties.url).toBeUndefined();

    const refused = await writer.updateItem(id, {
      version: restored.data.item.version,
      properties: { title: "edited after restore" },
    } as Parameters<MarfaClient["updateItem"]>[1]);
    expect(refused.status, JSON.stringify(refused.error)).toBe(400);
    expect(JSON.stringify(refused.error)).toContain("url");
    expect((await peek(id)).data.item.version).toBe(restored.data.item.version);

    // The witness: an edit that gives the link it requires lands, and the new item keeps its own.
    const given = await writer.updateItem(id, {
      version: restored.data.item.version,
      properties: { title: "edited after restore", url: `${link}/again` },
    } as Parameters<MarfaClient["updateItem"]>[1]);
    expect(given.status, JSON.stringify(given.error)).toBe(200);
    const held = await writer.lookupItems({ type, links: [link] });
    expect(held.data.data.map((item) => item.id)).toEqual([fresh]);
  });

  it("refuses a bulk entry on an expired key that names the id of another live item and a version, and writes nothing", async ({
    signal,
  }) => {
    const { type, id, key } = await expiredKeyed(signal);
    const other = await add(type);
    const before = (await peek(other)).data.item;
    const entry = {
      type,
      id: other,
      version: 3,
      tier: "feed",
      source_id: key,
      properties: { title: "bulk naming another item" },
    };

    const errored = await writer.bulkItems({
      mode: "upsert",
      atomic: false,
      items: [entry],
    } as Parameters<MarfaClient["bulkItems"]>[0]);
    expect(errored.status, JSON.stringify(errored.error)).toBe(200);
    expect(errored.data.results[0]).toMatchObject({
      outcome: "errored",
      error: {
        code: "validation_error",
        details: { field: "id", requested_id: other, existing_id: id },
      },
    });
    const rolled = await writer.bulkItems({
      mode: "upsert",
      items: [entry],
    } as Parameters<MarfaClient["bulkItems"]>[0]);
    expect(rolled.status).toBe(400);
    expect(rolled.error?.error.details?.code).toBe("validation_error");

    const old = (await peek(id)).data.item;
    expect(old.state).toBe("trashed");
    expect(old.source_id).toBe(key);
    const live = (await peek(other)).data.item;
    expect(live.version).toBe(before.version);
    expect(live.source_id ?? null).toBeNull();
    const states = await statesOf(type);
    expect(Object.keys(states).sort()).toEqual([id, other].sort());
  });

  it("creates the item for a bulk entry under upsert that names an id no item holds and a version", async ({
    signal,
  }) => {
    const { type, id, key } = await expiredKeyed(signal);
    const named = uuidv7();
    const page = await writer.bulkItems({
      mode: "upsert",
      items: [
        {
          type,
          id: named,
          version: 3,
          tier: "feed",
          source_id: key,
          properties: { title: "bulk with a version" },
        },
      ],
    } as Parameters<MarfaClient["bulkItems"]>[0]);
    expect(page.status, JSON.stringify(page.error)).toBe(200);
    expect(page.data.results[0]).toMatchObject({
      outcome: "created",
      id: named,
    });
    expect((await peek(id)).data.item.source_id ?? null).toBeNull();
    expect((await peek(named)).data.item).toMatchObject({
      state: "active",
      source_id: key,
      version: 1,
    });
  });

  it("refuses a write that names the key of a binned item and the id of another, and leaves the key", async ({
    signal,
  }) => {
    const { type, id, key } = await expiredKeyed(signal);
    const other = await add(type);
    const refused = await writer.createItem({
      type,
      id: other,
      tier: "feed",
      source_id: key,
      properties: { title: "mismatch" },
    } as Parameters<MarfaClient["createItem"]>[0]);
    expect(refused.status).toBe(400);
    expect((await peek(id)).data.item.source_id).toBe(key);
  });
});

describe("the event log's retention", () => {
  it("is the event log's own, whatever window a type names", async ({
    signal,
  }) => {
    const type = await register({ feed_days: 1 });
    const cursor = await cursorNow();
    const id = await add(type);
    await clock.advance(3 * DAY_MS);
    await expire(signal);
    expect(await stateOf(type, id)).toBe("trashed");

    const cleanup = await runJob(server, "event-log-cleanup", signal);
    expect(cleanup.outcome, String(cleanup.error)).toBe("succeeded");
    const events = await readFrom(cursor, (seen) =>
      seen.some((e) => e.event === "item.trashed" && itemOf(e) === id),
    );
    expect(events.some((e) => e.event === "catchup_too_old")).toBe(false);
    expect(
      events.some((e) => e.event === "item.created" && itemOf(e) === id),
    ).toBe(true);

    // The witness: the log's own window passes, and its cleanup then removes
    // the same events, so the same cursor is too old.
    await clock.advance(30 * DAY_MS);
    const later = await runJob(server, "event-log-cleanup", signal);
    expect(later.outcome, String(later.error)).toBe("succeeded");
    expect((later.result as { deleted: number }).deleted).toBeGreaterThan(0);
    const refused = await readFrom(cursor, (seen) =>
      seen.some((e) => e.event === "catchup_too_old"),
    );
    expect(refused.some((e) => e.event === "catchup_too_old")).toBe(true);
  });
});

const itemOf = (e: SseEvent): string | undefined =>
  (e.data as { item?: { id?: string } }).item?.id;

async function cursorNow(): Promise<string> {
  const marker = await writer.createItem({
    type: "core.note",
    properties: { body: "cursor marker" },
  } as Parameters<MarfaClient["createItem"]>[0]);
  expect(marker.status, JSON.stringify(marker.error)).toBe(201);
  const events = await readFrom("0", (seen) =>
    seen.some(
      (e) => e.event === "item.created" && itemOf(e) === marker.data.item.id,
    ),
  );
  const frame = events.find(
    (e) => e.event === "item.created" && itemOf(e) === marker.data.item.id,
  );
  expect(frame?.id).toBeDefined();
  return frame!.id!;
}

function readFrom(
  cursor: string,
  until: (events: SseEvent[]) => boolean,
): Promise<SseEvent[]> {
  return withStream(
    server.apiUrl,
    server.workingKey,
    { lastEventId: cursor },
    async (stream) =>
      (
        await collectUntil(
          stream,
          until,
          `a frame ending the read from ${cursor}`,
        )
      ).events,
  );
}
