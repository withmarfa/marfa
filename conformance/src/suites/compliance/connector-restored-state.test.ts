import { randomUUID } from "node:crypto";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import {
  archiveLines,
  editLineFile,
  itemsArchive,
} from "../../utils/archive.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  stopFreshServers,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { expectMatchesSchema } from "../../utils/openapi.js";
import {
  clientsFor,
  DISK_ONLY,
  everythingClient,
} from "../../utils/own-blob-server.js";
import { connectorOn } from "../../utils/registered-connector.js";
import { collectToSentinel, writeSentinel } from "../../utils/sentinel.js";
import type { SseEvent } from "../../utils/sse.js";
import { baselineEventId, withStream } from "../../utils/stream.js";

// Servers of their own, since each test reads a whole log and restores a whole archive.
let archive: Uint8Array;
let source: string;
let items: string[];
let edge: string;
let conversation: string;

const ISO = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}Z$/;
const EVENT_ID = /^(0|[1-9]\d*)$/;
const NO_MARK = { restored_at: null, restored_event_id: null };

interface Connector {
  client: MarfaClient;
  key: string;
  id: string;
}

const PROCESS = "restored-state";

async function connector(on: FreshServer, of?: string): Promise<Connector> {
  const { client, key, id } = await connectorOn(on, "restored-state", {
    ...(of !== undefined && { source: of }),
  });
  const taken = await client.takeConnectorHold(id, PROCESS);
  expect(taken.status, JSON.stringify(taken.error)).toBe(200);
  return { client, key, id };
}

async function read({ client, id }: Pick<Connector, "client" | "id">) {
  const held = await client.getConnectorState(id);
  expect(held.status, JSON.stringify(held.error)).toBe(200);
  await expectMatchesSchema("GET", "/connectors/{id}/state", 200, held.data);
  return held.data;
}

async function write(
  { client, id }: Pick<Connector, "client" | "id">,
  cursor: string,
) {
  const held = await client.replaceConnectorState(id, {
    process: PROCESS,
    state: { cursor },
  });
  expect(held.status, JSON.stringify(held.error)).toBe(200);
  await expectMatchesSchema("PUT", "/connectors/{id}/state", 200, held.data);
  return held.data;
}

const markOf = (held: {
  restored_at: string | null;
  restored_event_id: string | null;
}) => ({
  restored_at: held.restored_at,
  restored_event_id: held.restored_event_id,
});

async function note(by: MarfaClient, title: string): Promise<string> {
  const made = await by.createItem({
    type: "core.note",
    properties: { title },
  });
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  return made.data.item.id;
}

async function about(by: MarfaClient, from: string, to: string) {
  const made = await by.createEdge({
    from_id: from,
    to_id: to,
    edge_type: "about",
  });
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  return made.data.edge.id;
}

async function restore(on: FreshServer, given: Uint8Array) {
  const restored = await clientsFor(on).local.restoreArchive(given);
  expect(restored.status, JSON.stringify(restored.error)).toBe(200);
  return restored.data;
}

/** Every event of the owner's after `cursor`, up to a note written once this is called. */
async function after(
  on: FreshServer,
  key: string,
  cursor: string,
  signal: AbortSignal,
): Promise<SseEvent[]> {
  const last = await writeSentinel(on.apiUrl, key);
  const { events } = await withStream(
    on.apiUrl,
    key,
    { lastEventId: cursor },
    (stream) => collectToSentinel(stream, last, signal),
  );
  return events.filter(({ id }) => id !== undefined).slice(0, -1);
}

const named = ({ event, data }: SseEvent): string => {
  const { edge, item } = data as {
    edge?: { id: string };
    item?: { id: string };
  };
  return `${event} ${String(edge?.id ?? item?.id)}`;
};

beforeAll(async () => {
  const origin = await bootFreshServer("restored-state-origin", DISK_ONLY);
  const owner = await everythingClient(origin);
  items = [await note(owner, "first"), await note(owner, "second")];
  edge = await about(owner, items[0]!, items[1]!);
  const talk = await owner.createItem({
    type: "core.conversation",
    properties: { title: "talk" },
  });
  expect(talk.status, JSON.stringify(talk.error)).toBe(201);
  conversation = talk.data.item.id;
  const said = await owner.writeRows(conversation, "messages", {
    operations: [
      {
        op: "put",
        values: {
          author: "alice",
          sent_at: "2026-01-02T03:04:05.678Z",
          text: "hello",
        },
      },
    ],
  });
  expect(said.status, JSON.stringify(said.error)).toBe(200);
  const held = await connectorOn(origin, "restored-state");
  source = held.source;
  await held.client.takeConnectorHold(held.id, PROCESS);
  await write(held, "archived");
  // Its source is then free for the connector another instance is given.
  await held.remove();
  const exported = await owner.exportArchive();
  expect(exported.status).toBe(200);
  archive = exported.data;
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(stopFreshServers, 4 * FRESH_SERVER_TIMEOUT_MS);

describe("where the restore that brought a state document ended", () => {
  it(
    "answers the restore's time and an event ID that every event of the restore is at or before and every later one after",
    async ({ signal }) => {
      const copy = await bootFreshServer("restored-state-mark", DISK_ONLY);
      const from = Date.now();
      expect((await restore(copy, archive)).connector_states_added).toBe(1);
      const until = Date.now();
      const owner = await everythingClient(copy);
      const made = await note(owner, "made since");
      const drawn = await about(owner, made, items[0]!);
      const changed = await owner.updateItem(items[1]!, {
        version: 1,
        properties: { title: "changed since" },
      });
      expect(changed.status, JSON.stringify(changed.error)).toBe(200);

      const held = await read(await connector(copy, source));
      expect(held).toMatchObject({
        state: { cursor: "archived" },
        restored_at: expect.stringMatching(ISO),
        restored_event_id: expect.stringMatching(EVENT_ID),
      });
      const at = Date.parse(held.restored_at!);
      expect(at).toBeGreaterThanOrEqual(from - 1000);
      expect(at).toBeLessThanOrEqual(until + 1000);

      const since = (
        await after(copy, copy.workingKey, held.restored_event_id!, signal)
      ).map(named);
      expect(since).toEqual([
        `item.created ${made}`,
        `edge.created ${drawn}`,
        `item.updated ${items[1]!}`,
      ]);
      // The witness: the whole log holds the restore's own events, and all of them come before.
      const whole = (await after(copy, copy.workingKey, "0", signal)).filter(
        ({ id }) => BigInt(id!) <= BigInt(held.restored_event_id!),
      );
      expect(whole.map(named).sort()).toEqual(
        [
          ...[...items, conversation].map((id) => `item.created ${id}`),
          `edge.created ${edge}`,
          `rows.changed ${conversation}`,
        ].sort(),
      );
    },
    2 * FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "keeps the mark through a write of the state, a restart and a restore that skips the source, and ends it with a clear",
    async () => {
      const copy = await bootFreshServer("restored-state-kept", DISK_ONLY);
      await restore(copy, archive);
      const mine = await connector(copy, source);
      const mark = markOf(await read(mine));
      expect(mark.restored_event_id).toMatch(EVENT_ID);

      expect(await write(mine, "since")).toMatchObject({
        state: { cursor: "since" },
        ...mark,
      });
      expect(markOf(await read(mine))).toEqual(mark);
      await copy.restart();
      mine.client = new MarfaClient({ baseUrl: copy.apiUrl, apiKey: mine.key });
      expect(markOf(await read(mine))).toEqual(mark);
      expect(await restore(copy, archive)).toMatchObject({
        connector_states_added: 0,
        connector_states_skipped: 1,
      });
      expect(await read(mine)).toMatchObject({
        state: { cursor: "since" },
        ...mark,
      });

      const cleared = await mine.client.deleteConnectorState(mine.id);
      expect(cleared.status, JSON.stringify(cleared.error)).toBe(200);
      expect(await read(mine)).toMatchObject({ state: {}, ...NO_MARK });
      expect(await write(mine, "anew")).toMatchObject(NO_MARK);
      expect(await read(mine)).toMatchObject({
        state: { cursor: "anew" },
        ...NO_MARK,
      });
    },
    2 * FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "carries no mark in an archive, and answers a restore of a restored instance's archive with its own",
    async ({ signal }) => {
      const first = await bootFreshServer("restored-state-first", DISK_ONLY);
      await restore(first, archive);
      const mine = await connectorOn(first, "restored-state", { source });
      const older = markOf(await read(mine));
      expect(older.restored_event_id).toMatch(EVENT_ID);
      await mine.remove();
      const again = await (await everythingClient(first)).exportArchive();
      expect(again.status).toBe(200);
      expect(
        archiveLines(again.data, "instance").filter(
          (line) => line["connector_state"] !== undefined,
        ),
      ).toEqual([
        { connector_state: { source, state: { cursor: "archived" } } },
      ]);

      const second = await bootFreshServer("restored-state-second", DISK_ONLY);
      const owner = await everythingClient(second);
      for (let n = 0; n < 3; n += 1) await note(owner, `before ${String(n)}`);
      const before = await baselineEventId(
        second.apiUrl,
        second.workingKey,
        signal,
      );
      await restore(second, again.data);
      const own = markOf(await read(await connector(second, source)));
      expect(Date.parse(own.restored_at!)).toBeGreaterThan(
        Date.parse(older.restored_at!),
      );
      expect(BigInt(own.restored_event_id!)).toBeGreaterThan(BigInt(before));
      expect(own.restored_event_id).not.toBe(older.restored_event_id);
    },
    3 * FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "answers null for both where no restore brought the state, whether or not one was written",
    async () => {
      const copy = await bootFreshServer("restored-state-none", DISK_ONLY);
      const mine = await connector(copy);
      expect(await read(mine)).toMatchObject({ state: {}, ...NO_MARK });
      expect(await write(mine, "own")).toMatchObject(NO_MARK);
      // The witness: this instance marks the state a restore does bring.
      await restore(copy, archive);
      expect(
        (await read(await connector(copy, source))).restored_event_id,
      ).toMatch(EVENT_ID);
      expect(await read(mine)).toMatchObject({
        state: { cursor: "own" },
        ...NO_MARK,
      });
    },
    2 * FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "marks a restore that brings a state and no items, and a stream resumed there sends what follows",
    async ({ signal }) => {
      const copy = await bootFreshServer("restored-state-bare", DISK_ONLY);
      const lone = `lone-${randomUUID()}`;
      const head = async () =>
        BigInt(await baselineEventId(copy.apiUrl, copy.workingKey, signal));
      const before = await head();
      const restored = await restore(
        copy,
        editLineFile(
          itemsArchive([]),
          "instance",
          (text) =>
            `${text}${JSON.stringify({ connector_state: { source: lone, state: { cursor: "lone" } } })}\n`,
        ),
      );
      expect(restored).toMatchObject({
        imported: 0,
        connector_states_added: 1,
      });
      const ended = await head();
      const made = await note(await everythingClient(copy), "the first");
      const held = await read(await connector(copy, lone));
      expect(held).toMatchObject({
        restored_at: expect.stringMatching(ISO),
        restored_event_id: expect.stringMatching(EVENT_ID),
      });
      const mark = BigInt(held.restored_event_id!);
      expect(mark).toBeGreaterThanOrEqual(before);
      expect(mark).toBeLessThanOrEqual(ended);
      expect(
        (
          await after(copy, copy.workingKey, held.restored_event_id!, signal)
        ).map(named),
      ).toEqual([`item.created ${made}`]);
    },
    2 * FRESH_SERVER_TIMEOUT_MS,
  );
});
