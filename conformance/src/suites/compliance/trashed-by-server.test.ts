import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { MarfaItem } from "../../client/types.js";
import { archiveLines, editLineFile, ndjson } from "../../utils/archive.js";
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
  writerOf,
} from "../../utils/moved-clock.js";
import type { SseEvent } from "../../utils/sse.js";
import { collectUntil, withStreamAtCursor } from "../../utils/stream.js";
import { startReceiver, type Receiver } from "../../utils/webhook-receiver.js";

const BOOT_HOOK_MS = 2 * FRESH_SERVER_TIMEOUT_MS;

// Only the server's own job bins an item with no mover, and nothing a request does ages an item, so each case moves the clock of a server of its own.

type NewItem = Parameters<MarfaClient["createItem"]>[0];

let server: FreshServer;
let writer: MarfaClient;
let clock: ReturnType<typeof movedClock>;
let receiver: Receiver;
let partOf: string;
let sequence = 0;

beforeAll(async () => {
  server = await bootFreshServer("trashed-by-server", QUIET_SCHEDULE);
  writer = writerOf(server);
  clock = movedClock(server);
  receiver = await startReceiver();
  await quiet(
    server,
    ["feed-expiry", "trash-purge", "event-log-cleanup"],
    AbortSignal.timeout(BOOT_HOOK_MS),
  );
  partOf = `user.trashed-by-server-part-${String(Date.now())}`;
  const registered = await writer.registerEdgeType({
    id: partOf,
    label: "Part of",
    cardinality: "many-to-many",
    from_type_constraints: ["*"],
    to_type_constraints: ["*"],
    cascade_on_delete: "with-hosts",
  } as Parameters<MarfaClient["registerEdgeType"]>[0]);
  expect(registered.status, JSON.stringify(registered.error)).toBe(201);
}, BOOT_HOOK_MS);

afterAll(async () => {
  await receiver?.close();
  await stopFreshServers();
}, 2 * FRESH_SERVER_TIMEOUT_MS);

async function feedType(): Promise<string> {
  const id = `user.trashed-by-server-${String(Date.now())}-${String(++sequence)}`;
  const registered = await writer.registerType({
    id,
    fields: { title: { type: "string" } },
    retention_policy: { feed_days: 1 },
  } as Parameters<MarfaClient["registerType"]>[0]);
  expect(registered.status, JSON.stringify(registered.error)).toBe(201);
  return id;
}

async function add(
  type: string,
  title: string,
  extra: Partial<NewItem> = {},
): Promise<string> {
  const made = await writer.createItem({
    type,
    tier: "feed",
    properties: { title },
    ...extra,
  } as NewItem);
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  return made.data.item.id;
}

async function link(from_id: string, to_id: string, edge_type: string) {
  const made = await writer.createEdge({ from_id, to_id, edge_type });
  expect(made.status, JSON.stringify(made.error)).toBe(201);
}

async function family(type: string) {
  const host = await add(type, "host");
  const child = await add(type, "child");
  const part = await add(type, "part");
  await link(host, child, "parent-of");
  await link(part, host, partOf);
  return { host, child, part };
}

async function expire(signal: AbortSignal): Promise<void> {
  await clock.advance(3 * DAY_MS);
  const run = await runJob(server, "feed-expiry", signal);
  expect(run.outcome, String(run.error)).toBe("succeeded");
}

async function read(id: string, client = writer): Promise<MarfaItem> {
  const got = await client.getItem(id, "any");
  expect(got.status, JSON.stringify(got.error)).toBe(200);
  return got.data.item;
}

type Framed = { item?: MarfaItem };

const frameOf = (events: SseEvent[], name: string, id: string) =>
  events.find((e) => e.event === name && (e.data as Framed).item?.id === id);

async function framesOf(
  act: () => Promise<void>,
  signal: AbortSignal,
): Promise<[string, SseEvent[]][]> {
  let sentinel = "";
  const ended = (events: SseEvent[]) =>
    frameOf(events, "item.created", sentinel) !== undefined;
  let cursor = "";
  const live = await withStreamAtCursor(
    server.apiUrl,
    server.workingKey,
    { signal },
    async (stream, at) => {
      cursor = at;
      await act();
      sentinel = await add("core.note", "sentinel", {
        tier: "library",
        properties: { body: "sentinel" },
      });
      return (await collectUntil(stream, ended, "the sentinel, live", signal))
        .events;
    },
  );
  const replayed = await withStreamAtCursor(
    server.apiUrl,
    server.workingKey,
    { signal, lastEventId: cursor },
    async (stream) =>
      (await collectUntil(stream, ended, "the sentinel, replayed", signal))
        .events,
  );
  return [
    ["live", live],
    ["replayed", replayed],
  ];
}

describe("an item in the bin that no one moved there", () => {
  it("marks an expired item and what a cascade took with it on every read, to a key that sees no mover, and not what a key moved", async ({
    signal,
  }) => {
    const type = await feedType();
    const expired = await family(type);
    await expire(signal);
    const moved = await family(type);
    expect((await writer.deleteItem(moved.host)).ok).toBe(true);
    const active = await add(type, "active");

    const minted = await writer.createKey({
      label: `trashed-by-server-reader-${String(sequence)}`,
      source: `trashed-by-server-reader-${String(sequence)}`,
      type_permissions: { [type]: "read" },
    });
    expect(minted.status, JSON.stringify(minted.error)).toBe(201);
    const reader = new MarfaClient({
      baseUrl: server.apiUrl,
      apiKey: minted.data.key!,
    });

    const all = [...Object.values(expired), ...Object.values(moved), active];
    const byId = (items: MarfaItem[]) =>
      new Map(items.map((item) => [item.id, item]));
    const listing = await reader.listItems({
      type,
      state: "any",
      tier: "all",
      limit: 100,
    });
    expect(listing.status, JSON.stringify(listing.error)).toBe(200);
    const withMetadata = await reader.rawRequest<{
      data: { item: MarfaItem }[];
    }>(`/items?type=${type}&state=any&tier=all&include=metadata&limit=100`);
    expect(withMetadata.ok).toBe(true);
    const looked = await reader.lookupItems({ type, ids: all });
    expect(looked.status, JSON.stringify(looked.error)).toBe(200);
    const exported = await writer.exportItems({ type, state: "any" });
    expect(exported.ok).toBe(true);
    const lines = exported.data
      .split("\n")
      .filter((line) => line.trim() !== "")
      .map((line) => JSON.parse(line) as { item?: MarfaItem })
      .flatMap((line) => line.item ?? []);
    const answers: [string, Map<string, MarfaItem>][] = [
      [
        "GET /items/{id}",
        byId(await Promise.all(all.map((id) => read(id, reader)))),
      ],
      ["GET /items", byId(listing.data.data)],
      [
        "GET /items with metadata",
        byId(withMetadata.data.data.map(({ item }) => item)),
      ],
      ["POST /items/lookup", byId(looked.data.data)],
      ["GET /export", byId(lines)],
    ];
    for (const [door, items] of answers) {
      for (const [name, id] of Object.entries(expired)) {
        const item = items.get(id);
        expect(item?.state, `${door}: the expired ${name}`).toBe("trashed");
        expect(item?.trashed_by_server, `${door}: the expired ${name}`).toBe(
          true,
        );
      }
      expect(items.get(expired.child)?.trashed_by_cascade, door).toBe(true);
      expect(items.get(expired.part)?.trashed_with, door).toBe(expired.host);
      for (const [name, id] of Object.entries(moved)) {
        const item = items.get(id);
        expect(item?.state, `${door}: the ${name} a key moved`).toBe("trashed");
        expect(
          item?.trashed_by_server,
          `${door}: the ${name} a key moved`,
        ).toBe(false);
      }
      expect(items.get(active)?.state, door).toBe("active");
      expect(items.get(active), door).not.toHaveProperty("trashed_by_server");
    }
  });

  it("marks an expired item that a create repeated under its id answers, and the update that frees its key", async ({
    signal,
  }) => {
    const type = await feedType();
    const source_id = `freed/${String(Date.now())}-${String(++sequence)}`;
    const id = await add(type, "keyed", { source_id });
    await expire(signal);

    const repeated = await writer.createItem({
      type,
      id,
      tier: "feed",
      source_id,
      properties: { title: "keyed" },
    } as NewItem);
    expect(repeated.status, JSON.stringify(repeated.error)).toBe(200);
    expect(repeated.data.acknowledged).toBe(true);
    expect(repeated.data.item.trashed_by_server).toBe(true);

    let fresh = "";
    for (const [path, events] of await framesOf(async () => {
      fresh = await add(type, "raised again", { source_id });
    }, signal)) {
      const freed = frameOf(events, "item.updated", id)?.data as Framed;
      expect(freed?.item?.state, path).toBe("trashed");
      expect(freed?.item?.trashed_by_server, path).toBe(true);
      const created = frameOf(events, "item.created", fresh)?.data as Framed;
      expect(created?.item, path).toBeDefined();
      expect(created.item, path).not.toHaveProperty("trashed_by_server");
    }
    expect((await read(id)).trashed_by_server).toBe(true);
  });

  it("marks the item.trashed of an expired item, of its child and of its part, live, replayed and delivered to a webhook, and answers false on that of an item a key moved", async ({
    signal,
  }) => {
    const label = `trashed-${String(++sequence)}`;
    const hook = await writer.createWebhook({
      url: receiver.hookUrl(label),
      events: ["item.trashed"],
    });
    expect(hook.status, JSON.stringify(hook.error)).toBe(201);
    const type = await feedType();
    const expired = await family(type);
    let moved = "";

    const paths = await framesOf(async () => {
      await expire(signal);
      moved = await add(type, "moved by a key");
      expect((await writer.deleteItem(moved)).ok).toBe(true);
    }, signal);

    const delivered = async (id: string): Promise<MarfaItem> => {
      const itemIn = (body: string) => (JSON.parse(body) as Framed).item;
      const hit = await receiver.waitFor(
        (r) => r.path === `/hook/${label}` && itemIn(r.body)?.id === id,
        signal,
      );
      return itemIn(hit.body)!;
    };
    const carried: [string, (id: string) => Promise<MarfaItem | undefined>][] =
      [
        ...paths.map(
          ([path, events]): [
            string,
            (id: string) => Promise<MarfaItem | undefined>,
          ] => [
            path,
            async (id) =>
              (frameOf(events, "item.trashed", id)?.data as Framed)?.item,
          ],
        ),
        ["delivered", delivered],
      ];
    for (const [path, itemFor] of carried) {
      for (const [name, id] of Object.entries(expired)) {
        expect(
          (await itemFor(id))?.trashed_by_server,
          `${path}: the ${name}`,
        ).toBe(true);
      }
      const own = await itemFor(moved);
      expect(own?.state, path).toBe("trashed");
      expect(own?.trashed_by_server, path).toBe(false);
    }
    expect((await writer.deleteWebhook(hook.data.id)).ok).toBe(true);
  });

  it("marks the item.purged of an expired item that a key purged and of one the sweep purged, and answers false on that of an item a key moved", async ({
    signal,
  }) => {
    const type = await feedType();
    const byKey = await add(type, "purged by a key");
    const bySweep = await family(type);
    await expire(signal);
    const moved = [await add(type, "moved"), await add(type, "moved too")];
    for (const id of moved) expect((await writer.deleteItem(id)).ok).toBe(true);
    const config = (await writer.getConfig()).data as Record<string, unknown>;
    const set = await writer.updateConfig({
      ...config,
      trash_retention_days: 1,
    });
    expect(set.status, JSON.stringify(set.error)).toBe(200);

    const paths = await framesOf(async () => {
      expect((await writer.purgeItem(byKey)).ok).toBe(true);
      expect((await writer.purgeItem(moved[0]!)).ok).toBe(true);
      await clock.advance(3 * DAY_MS);
      const run = await runJob(server, "trash-purge", signal);
      expect(run.outcome, String(run.error)).toBe("succeeded");
    }, signal);
    for (const [path, events] of paths) {
      const purged = (id: string) =>
        (frameOf(events, "item.purged", id)?.data as Framed)?.item;
      for (const id of [byKey, ...Object.values(bySweep)]) {
        expect(purged(id)?.trashed_by_server, `${path}: ${id}`).toBe(true);
      }
      for (const id of moved) {
        expect(purged(id)?.trashed_by_server, `${path}: ${id}`).toBe(false);
      }
    }
    expect((await writer.getItem(byKey, "any")).status).toBe(404);
  });

  it("drops the mark when the item leaves the bin, and answers false when a key moves the item there again", async ({
    signal,
  }) => {
    const type = await feedType();
    const restored = await family(type);
    const transitioned = await add(type, "transitioned");
    await expire(signal);
    const ids = [...Object.values(restored), transitioned];
    for (const id of ids) expect((await read(id)).trashed_by_server).toBe(true);

    const back = await framesOf(async () => {
      const answers = [
        await writer.restoreItem(restored.host),
        await writer.transitionItem(transitioned, "active"),
      ];
      for (const answer of answers) {
        expect(answer.status, JSON.stringify(answer.error)).toBe(200);
        expect(answer.data.item).not.toHaveProperty("trashed_by_server");
      }
    }, signal);
    for (const [path, events] of back) {
      for (const id of ids) {
        const item = (frameOf(events, "item.restored", id)?.data as Framed)
          ?.item;
        expect(item?.state, `${path}: ${id}`).toBe("active");
        expect(item, path).not.toHaveProperty("trashed_by_server");
      }
    }
    for (const id of ids) {
      expect(await read(id)).not.toHaveProperty("trashed_by_server");
    }

    for (const id of [restored.host, transitioned]) {
      expect((await writer.deleteItem(id)).ok).toBe(true);
    }
    for (const id of ids) {
      const again = await read(id);
      expect(again.state).toBe("trashed");
      expect(again.trashed_by_server).toBe(false);
    }
  });

  it("keeps the mark on an expired item that a key then deletes, and answers the delete 404", async ({
    signal,
  }) => {
    const id = await add(await feedType(), "expired");
    await expire(signal);

    const refused = await writer.deleteItem(id);
    expect(refused.status).toBe(404);
    expect(refused.error?.error.code).toBe("item_not_found");
    expect((await read(id)).trashed_by_server).toBe(true);
  });

  it("answers false beside the cascade mark on a part linked to a host already in the bin", async ({
    signal,
  }) => {
    const type = await feedType();
    const host = await add(type, "host");
    const part = await add(type, "late part");
    expect((await writer.deleteItem(host)).ok).toBe(true);

    const marks = { trashed_by_cascade: true, trashed_by_server: false };
    for (const [path, events] of await framesOf(
      () => link(part, host, partOf),
      signal,
    )) {
      const frame = frameOf(events, "item.trashed", part)?.data as Framed;
      expect(frame?.item, path).toMatchObject(marks);
    }
    expect(await read(part)).toMatchObject(marks);
  });
});

describe("an archive of an item in the bin that no one moved there", () => {
  it("keeps the mark through an archive, from the mover each line records and never from a mark a line names", async ({
    signal,
  }) => {
    const type = await feedType();
    const expired = await add(type, "expired");
    await expire(signal);
    const moved = await add(type, "moved by a key");
    expect((await writer.deleteItem(moved)).ok).toBe(true);
    const active = await add(type, "active");
    expect((await read(expired)).trashed_by_server).toBe(true);

    const archive = await writer.exportArchive({ type, state: "any" });
    expect(archive.status, JSON.stringify(archive.error)).toBe(200);
    type Line = {
      item: MarfaItem;
      trashed_by: { kind: string } | null;
    };
    const lines = archiveLines<Line>(archive.data, "items");
    const lineOf = (id: string) => lines.find((line) => line.item.id === id)!;
    expect(lines).toHaveLength(3);
    for (const line of lines) {
      expect(line.item).not.toHaveProperty("trashed_by_server");
    }
    expect(lineOf(expired).item.state).toBe("trashed");
    expect(lineOf(expired).trashed_by).toBeNull();
    expect(lineOf(moved).trashed_by?.kind).toBe("key");

    // Named on the lines it is untrue of: neither may take it from the line.
    const named = editLineFile(archive.data, "items", () =>
      ndjson(
        lines.map((line) =>
          line.item.id === expired
            ? line
            : { ...line, item: { ...line.item, trashed_by_server: true } },
        ),
      ),
    );
    const target = await bootFreshServer(
      "trashed-by-server-restore",
      QUIET_SCHEDULE,
    );
    const owner = new MarfaClient({
      baseUrl: target.apiUrl,
      controlSocket: target.controlSocket,
    });
    const restored = await owner.restoreArchive(named);
    expect(restored.ok, JSON.stringify(restored.error)).toBe(true);
    expect(restored.data.imported).toBe(3);

    const reader = writerOf(target);
    const kept = await read(expired, reader);
    expect(kept.state).toBe("trashed");
    expect(kept.trashed_by_server).toBe(true);
    const own = await read(moved, reader);
    expect(own.state).toBe("trashed");
    expect(own.trashed_by_server).toBe(false);
    expect(await read(active, reader)).not.toHaveProperty("trashed_by_server");
  });
});
