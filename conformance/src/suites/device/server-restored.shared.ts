import { createServer, type Server } from "node:http";
import type { AddressInfo } from "node:net";
import { randomUUID } from "node:crypto";
import { readFileSync, rmSync } from "node:fs";
import { join } from "node:path";
import { Readable } from "node:stream";
import { afterAll, expect } from "vitest";
import { MarfaClient } from "../../client/api.js";
import { CliDevice, newStore } from "../../device/cli-adapter.js";
import type {
  DrainReport,
  Outcome,
  QueuedWrite,
} from "../../device/protocol.js";
import { controlRequest } from "../../utils/control-request.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { parseEnvFile } from "../../utils/target.js";
import { connectorOn } from "../../utils/registered-connector.js";
import {
  advanceClock,
  bootServer,
  stopServer,
  takeImage,
} from "../../../scripts/marfa-server.js";
import { DAY_MS } from "../../utils/moved-clock.js";
import { collectUntil, withStream } from "../../utils/stream.js";
import { tempFolder } from "../../utils/temp-folder.js";
import { requireBinary } from "./harness.js";

export const TIMEOUT = FRESH_SERVER_TIMEOUT_MS * 2;
export const proxies: Server[] = [];
export const servers: FreshServer[] = [];
export const restoredStates: string[] = [];

afterAll(async () => {
  for (const proxy of proxies) {
    proxy.closeAllConnections();
    await new Promise<void>((resolve) => proxy.close(() => resolve()));
  }
  for (const state of restoredStates.splice(0)) {
    await stopServer({ state });
    rmSync(state, { recursive: true, force: true });
  }
  for (const server of servers) await server.stop();
}, FRESH_SERVER_TIMEOUT_MS);

export function value<T>(answer: Outcome<T>): T {
  expect(answer.ok, JSON.stringify(answer)).toBe(true);
  if (!answer.ok) throw new Error(answer.refusal.raw);
  return answer.value;
}

export interface World {
  original: FreshServer;
  device: CliDevice;
  client(): MarfaClient;
  operator(): MarfaClient;
  socket(): string;
  upstream(): string;
  sent: string[];
  /** The address of this world's proxy, which stays the same across a restore. */
  url: string;
  /** Each row write sent, as `POST <path>`, its body and its key. */
  rowWrites: { line: string; body: unknown; key: string | undefined }[];
  /** Each request other than a read, as `<method> <path>`, with its query, body and key. */
  writes: {
    line: string;
    query: URLSearchParams;
    body: Record<string, unknown>;
    key: string | undefined;
  }[];
  /** A device of its own on this world's proxy, under `key`. */
  deviceWith(key: string, label: string): CliDevice;
  /** A key that may only `write` each type named. */
  keyFor(types: Record<string, string>): Promise<string>;
  /** An image of the server this world's proxy reaches now, the original or a restored one. */
  image(): Promise<string>;
  restore(image: string): Promise<void>;
  /** Answers a request itself where `answer` gives one, and otherwise sends it on once `answer` settles. */
  answerInstead(answer: Instead): void;
  loseAnswers(lose: (method: string, path: string) => boolean): void;
  /** Sends every request on without the header named, as a proxy that drops a header it does not know does; `undefined` sends every header again. */
  dropHeader(name: string | undefined): void;
  /** Sends a resume at `cursor` on without its event fingerprint, so that the server compares nothing, as one that no longer has the fingerprint of the event there. */
  unprovenAt(cursor: string): void;
  /** Sends on the first `events` events of each event stream, then keeps it open and sends no more, as a link too slow for the rest does; `undefined` sends every stream whole again. */
  cutStreams(events: number | undefined): void;
  /** Empties the item of each event of the kind named, which no release can then read; `undefined` sends every event whole again. */
  spoilEvents(name: string | undefined): void;
  /** Changes the JSON body of an answer the server gave, keeping its status; `undefined` leaves it as it was. */
  rewriteAnswers(rewrite: Rewrite): void;
}

export type Rewrite = (method: string, path: string, body: unknown) => unknown;

export type Instead = (
  method: string,
  path: string,
) => Answered | undefined | Promise<Answered | undefined>;

interface Answered {
  status: number;
  body: unknown;
  headers?: Record<string, string>;
}

/** Passes a stream's frames on until `events` of them carried an event of the log, the item of each event of the kind `spoiled` emptied. */
async function* framesOf(
  stream: AsyncIterable<Uint8Array>,
  events: number,
  spoiled: string | undefined,
): AsyncGenerator<string> {
  const decoder = new TextDecoder();
  let held = "";
  let left = events;
  for await (const chunk of stream) {
    held += decoder.decode(chunk, { stream: true });
    const frames = held.split("\n\n");
    held = frames.pop() ?? "";
    for (const frame of frames) {
      if (/^id:/m.test(frame)) {
        if (left === 0) return;
        left -= 1;
      }
      const spoils = frame.split("\n").includes(`event: ${String(spoiled)}`);
      const data = JSON.stringify({ event_type: spoiled, item: {} });
      yield `${spoils ? frame.replace(/^data:.*$/m, `data: ${data}`) : frame}\n\n`;
    }
  }
}

export function asJson(body: Buffer): Record<string, unknown> {
  try {
    return JSON.parse(body.toString("utf8")) as Record<string, unknown>;
  } catch {
    return {};
  }
}

export async function world(
  label: string,
  env: Record<string, string> = {},
  types: string[] = ["core.note"],
): Promise<World> {
  const original = await bootFreshServer(label, env);
  servers.push(original);
  let upstream = original.apiUrl;
  let state = original.stateDir;
  let instead: Instead = () => undefined;
  let lose = (_method: string, _path: string) => false;
  let rewrite: Rewrite = () => undefined;
  let dropped: string | undefined;
  let unproven: string | undefined;
  let cut: number | undefined;
  let spoiled: string | undefined;
  let contract: string | null = null;
  const sent: string[] = [];
  const rowWrites: World["rowWrites"] = [];
  const writes: World["writes"] = [];
  const listener = createServer((request, response) => {
    void (async () => {
      const method = request.method ?? "";
      const path = (request.url ?? "").split("?")[0] ?? "";
      sent.push(`${method} ${path}`);
      const chunks: Buffer[] = [];
      for await (const chunk of request) chunks.push(Buffer.from(chunk));
      const body = Buffer.concat(chunks);
      if (method !== "GET")
        writes.push({
          line: `${method} ${path}`,
          query: new URLSearchParams((request.url ?? "").split("?")[1] ?? ""),
          body: asJson(body),
          key: request.headers["idempotency-key"] as string | undefined,
        });
      if (method === "POST" && path.endsWith("/rows"))
        rowWrites.push({
          line: `${method} ${path}`,
          body: JSON.parse(body.toString("utf8")) as unknown,
          key: request.headers["idempotency-key"] as string | undefined,
        });
      const given = await instead(method, path);
      if (given !== undefined) {
        response.writeHead(given.status, {
          "content-type": "application/json",
          ...given.headers,
          ...(contract === null ? {} : { "x-marfa-contract": contract }),
        });
        response.end(JSON.stringify(given.body));
        return;
      }
      const headers = new Headers();
      for (const [name, held] of Object.entries(request.headers)) {
        if (
          held !== undefined &&
          ![
            "host",
            "connection",
            "content-length",
            "transfer-encoding",
            "expect",
            dropped,
          ].includes(name)
        )
          headers.set(name, Array.isArray(held) ? held.join(", ") : held);
      }
      if (
        headers.has("x-marfa-cursor-fingerprint") &&
        headers.get("last-event-id") === unproven
      )
        headers.set("x-marfa-cursor-fingerprint", "none");
      const answer = await fetch(
        `${upstream.replace(/\/$/, "")}${request.url ?? ""}`,
        {
          method: request.method,
          headers,
          ...(body.length === 0 ? {} : { body }),
          redirect: "manual",
        },
      );
      contract = answer.headers.get("x-marfa-contract") ?? contract;
      if (lose(method, path)) {
        await answer.arrayBuffer();
        response.destroy();
        return;
      }
      const returned: Record<string, string> = {};
      answer.headers.forEach((kept, name) => {
        if (
          !["content-length", "content-encoding", "transfer-encoding"].includes(
            name,
          )
        )
          returned[name] = kept;
      });
      if ((answer.headers.get("content-type") ?? "").includes("json")) {
        const text = await answer.text();
        const changed = rewrite(method, path, JSON.parse(text) as unknown);
        response.writeHead(answer.status, returned);
        response.end(changed === undefined ? text : JSON.stringify(changed));
        return;
      }
      response.writeHead(answer.status, returned);
      if (answer.body === null) {
        response.end();
        return;
      }
      if (path === "/events" && (cut ?? spoiled) !== undefined) {
        const frames = framesOf(answer.body as never, cut ?? Infinity, spoiled);
        for await (const frame of frames) response.write(frame);
        if (cut === undefined) response.end();
        return;
      }
      const stream = Readable.fromWeb(answer.body as never);
      stream.on("error", () => response.destroy());
      response.on("close", () => stream.destroy());
      stream.pipe(response);
    })().catch(() => response.destroy());
  });
  await new Promise<void>((resolve) =>
    listener.listen(0, "127.0.0.1", resolve),
  );
  proxies.push(listener);
  const { port } = listener.address() as AddressInfo;
  const url = `http://127.0.0.1:${String(port)}`;
  const device = new CliDevice({
    binary: requireBinary(),
    store: newStore(label),
    url,
    key: original.workingKey,
  });
  value(await device.hydrate(types, "library"));
  return {
    original,
    device,
    url,
    sent,
    rowWrites,
    writes,
    deviceWith: (key, named) =>
      new CliDevice({
        binary: requireBinary(),
        store: newStore(named),
        url,
        key,
      }),
    async keyFor(typePermissions) {
      const minted = await new MarfaClient({
        baseUrl: upstream,
        controlSocket: original.controlSocket,
      }).createKey({
        label: `${label} narrow`,
        source: `${label}-narrow-${randomUUID()}`,
        type_permissions: typePermissions,
      });
      expect(minted.status, JSON.stringify(minted.error)).toBe(201);
      return minted.data.key;
    },
    client: () =>
      new MarfaClient({ baseUrl: upstream, apiKey: original.workingKey }),
    operator: () =>
      new MarfaClient({ baseUrl: upstream, apiKey: original.managementKey }),
    socket: () =>
      parseEnvFile(readFileSync(join(state, "env"), "utf8"))
        .MARFA_CONTROL_SOCKET ?? "",
    upstream: () => upstream,
    async image() {
      if (state === original.stateDir) return original.image();
      const to = tempFolder("marfa-image-");
      takeImage(state, to);
      return to;
    },
    async restore(image) {
      if (state === original.stateDir) await original.stop();
      else await stopServer({ state });
      restoredStates.push(image);
      await bootServer({ state: image, env });
      const restored = parseEnvFile(
        readFileSync(join(image, "env"), "utf8"),
      ).MARFA_API_URL;
      if (!restored) throw new Error("the restored boot wrote no address");
      upstream = restored;
      state = image;
    },
    answerInstead(answer) {
      instead = answer;
    },
    rewriteAnswers(changing) {
      rewrite = changing;
    },
    loseAnswers(losing) {
      lose = losing;
    },
    cutStreams(events) {
      cut = events;
    },
    spoilEvents(name) {
      spoiled = name;
    },
    unprovenAt(cursor) {
      unproven = cursor;
    },
    dropHeader(name) {
      dropped = name?.toLowerCase();
    },
  };
}

export async function note(
  client: MarfaClient,
  title: string,
): Promise<{ id: string; version: number }> {
  const made = await client.createItem({
    type: "core.note",
    tier: "library",
    properties: { title },
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  return { id: made.data.item.id, version: made.data.item.version };
}

export async function parentOf(
  client: MarfaClient,
  from_id: string,
  to_id: string,
): Promise<void> {
  const linked = await client.createEdge({
    from_id,
    to_id,
    edge_type: "parent-of",
  });
  expect(linked.ok, JSON.stringify(linked.error)).toBe(true);
}

export async function sent(device: CliDevice): Promise<DrainReport> {
  const report = value(await device.drain());
  value(await device.forget());
  return report;
}

export async function made(device: CliDevice, title: string): Promise<string> {
  const queued = value(
    await device.create({ type: "core.note", properties: { title } }),
  );
  return queued.item_id ?? "";
}

export async function queue(device: CliDevice): Promise<QueuedWrite[]> {
  return value(await device.queue());
}

export async function keptBlocked(
  device: CliDevice,
): Promise<Array<[string, string]>> {
  const queued = await queue(device);
  for (const write of queued)
    expect(
      [write.verdict, write.reason],
      `${write.kind} of ${String(write.edge_id ?? write.item_id)} was not held for the person`,
    ).toEqual(["blocked", "server_restored"]);
  return queued
    .map((write): [string, string] => [
      write.kind,
      write.edge_id ?? write.item_id ?? "",
    ])
    .sort((left, right) => left.join(" ").localeCompare(right.join(" ")));
}

export function expired(answer: Outcome<unknown>): string {
  return answer.ok ? "caught up" : answer.refusal.code;
}

export async function title(client: MarfaClient, id: string): Promise<unknown> {
  const read = await client.getItem(id);
  expect(read.ok, `${id}: ${JSON.stringify(read.error)}`).toBe(true);
  return read.data.item.properties.title;
}

/** A client whose items every key reads as read only: a connector holding `core.note` so. */
export async function readOnlyWriter(w: World): Promise<MarfaClient> {
  const connector = await connectorOn(w.original, "read only notes", {
    keyChanges: { type_permissions: { "core.note": "write" } },
    register: { read_only_types: ["core.note"] },
  });
  // Installing the connector's plugin changes the catalog, so the copy is built again.
  value(await w.device.hydrate(["core.note"], "library"));
  return connector.client;
}

export async function readOnlyNote(
  writer: MarfaClient,
  title: string,
): Promise<string> {
  const made = await writer.createItem({
    type: "core.note",
    tier: "library",
    properties: { title },
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  expect(made.data.item.read_only).toBe(true);
  return made.data.item.id;
}

export function writesTo(w: World, line: string): World["writes"] {
  return w.writes.filter((write) => write.line === line);
}

export async function keyed(
  w: World,
  title: string,
  source: string,
  sourceId: string,
): Promise<string> {
  value(
    await w.device.create({
      type: "core.note",
      properties: { title },
      source,
      sourceId,
    }),
  );
  expect((await sent(w.device)).answered).toBe(1);
  const held = value(await w.device.list()).find(
    (item) => item.source === source && item.source_id === sourceId,
  );
  expect(
    held,
    "the copy holds no item under the key it was made with",
  ).toBeDefined();
  const id = held?.id ?? "";
  expect((await w.client().getItem(id)).status).toBe(200);
  return id;
}

export async function claim(w: World, source: string): Promise<string> {
  const current = await w.client().getCurrentKey();
  expect(current.ok, JSON.stringify(current.error)).toBe(true);
  const granted = await controlRequest(w.socket(), `/keys/${current.data.id}`, {
    method: "PATCH",
    body: { sources: [source] },
  });
  expect(granted.status, JSON.stringify(granted.body)).toBe(200);
  expect(granted.body.sources).toEqual([source]);
  return current.data.source ?? "";
}

export type Operation = Record<string, unknown>;

export async function steps(
  client: MarfaClient,
  label: string,
  items: Operation[][],
  more: Record<string, { type: string }> = {},
): Promise<{ type: string; items: string[] }> {
  const type = `user.${label}`;
  const registered = await client.registerType({
    id: type,
    fields: { title: { type: "string" } },
    tables: {
      steps: {
        columns: {
          count: { type: "integer" },
          note: { type: "string" },
          ...more,
        },
      },
    },
  } as never);
  expect(registered.status, JSON.stringify(registered.error)).toBe(201);
  const made: string[] = [];
  for (const operations of items) {
    const item = await client.createItem({
      type,
      tier: "library",
      properties: { title: "Steps" },
    } as never);
    expect(item.ok, JSON.stringify(item.error)).toBe(true);
    const written = await client.writeRows(item.data.item.id, "steps", {
      operations,
    });
    expect(written.status, JSON.stringify(written.error)).toBe(200);
    made.push(item.data.item.id);
  }
  return { type, items: made };
}

export async function serverSteps(
  client: MarfaClient,
  item: string,
): Promise<Record<string, unknown>> {
  const read = await client.rawRequest<{
    data: { id: string; values: Record<string, unknown> }[];
  }>(`/items/${item}/tables/steps/rows?limit=1000`);
  expect(read.status, JSON.stringify(read.error)).toBe(200);
  return Object.fromEntries(
    read.data.data.map((row) => [row.id, row.values.count]),
  );
}

export async function copySteps(
  device: CliDevice,
  item: string,
): Promise<Record<string, unknown>> {
  const page = value(
    await device.tableRead<{
      data: { id: string; values: Record<string, unknown> }[];
    }>(["list", item, "steps", "--limit", "1000"]),
  );
  expect(page.held, "the copy does not hold the table whole").toBe(true);
  return Object.fromEntries(page.data.map((row) => [row.id, row.values.count]));
}

export function put(id: string, count: number): Operation {
  return { op: "put", id, values: { count } };
}

export interface ServerRow {
  values: Record<string, unknown>;
  version: number;
  fingerprint: string | null;
}

export async function serverRows(
  client: MarfaClient,
  item: string,
): Promise<Record<string, ServerRow>> {
  const read = await client.rawRequest<{
    data: ({ id: string } & ServerRow)[];
  }>(`/items/${item}/tables/steps/rows?limit=1000`);
  expect(read.status, JSON.stringify(read.error)).toBe(200);
  return Object.fromEntries(
    read.data.data.map(({ id, values, version, fingerprint }) => [
      id,
      { values, version, fingerprint },
    ]),
  );
}

/** The operations of each row write to `item` sent from `from` on, in order. */
export function rowWritesTo(w: World, item: string, from = 0): Operation[][] {
  return w.rowWrites
    .slice(from)
    .filter(({ line }) => line === `POST /items/${item}/tables/steps/rows`)
    .map(({ body }) => (body as { operations: Operation[] }).operations);
}

export function byId(operations: Operation[]): Operation[] {
  return [...operations].sort((left, right) =>
    String(left.id).localeCompare(String(right.id)),
  );
}

/** The base a released kept operation names, from the row the restored server held. */
export function named(row: ServerRow | undefined): Operation {
  return row === undefined
    ? { version: 0 }
    : { version: row.version, fingerprint: row.fingerprint };
}

export async function batchOf(device: CliDevice, id: string): Promise<string> {
  const write = (await queue(device)).find((one) => one.id === id);
  const answer = JSON.parse(write?.answer ?? "{}") as { batch?: string };
  expect(answer.batch, `${id} was answered with no batch`).toBeDefined();
  return answer.batch ?? "";
}

/** The earlier rows-only event forces this drain to re-read the rows. */

/** Moves the server's clock and sweeps its log until a replay from `cursor` says it aged out. */
export async function ageLogPast(
  w: World,
  state: string,
  cursor: string,
  signal: AbortSignal,
): Promise<void> {
  const config = (await w.operator().getConfig()).data as Record<
    string,
    unknown
  >;
  const set = await w.operator().updateConfig({
    ...config,
    event_log_retention_days: 1,
  });
  expect(set.status, JSON.stringify(set.error)).toBe(200);
  for (const n of [1, 2, 3]) {
    await note(w.client(), `written before the log ages ${String(n)}`);
  }
  await advanceClock(state, 2 * DAY_MS);
  await note(w.client(), "written a day past the retention");
  await note(w.client(), "and again");
  // Until the sweep retires the events after the copy's cursor, and with
  // them the event the copy took last.
  for (;;) {
    const run = await w.operator().runHousekeeping("event-log-cleanup");
    expect(
      [200, 409],
      `event-log-cleanup: ${JSON.stringify(run.error)}`,
    ).toContain(run.status);
    const ending = await withStream(
      w.upstream(),
      w.original.workingKey,
      { lastEventId: cursor },
      async (stream) => {
        const { events } = await collectUntil(
          stream,
          (seen) =>
            seen.some((e) =>
              ["catchup_too_old", "stream_live", "cursor_ahead"].includes(
                e.event,
              ),
            ),
          `the end of a replay from ${cursor}`,
          signal,
        );
        return events.find((e) => e.event !== "stream_cursor")?.event;
      },
    );
    expect(ending, "the log ends behind the copy's cursor").not.toBe(
      "cursor_ahead",
    );
    if (ending === "catchup_too_old") break;
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
}

export async function edgeKeptAfterRestore(label: string): Promise<{
  w: World;
  from: { id: string; version: number };
  to: { id: string; version: number };
  edgeId: string;
}> {
  const w = await world(label);
  const from = await note(w.client(), "from");
  const to = await note(w.client(), "to");
  const made = await w.client().createEdge({
    from_id: from.id,
    to_id: to.id,
    edge_type: "references",
    properties: { weight: 1 },
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  const edgeId = made.data.edge.id;
  value(await w.device.catchUp());
  const image = await w.original.image();
  value(
    await w.device.updateEdge(edgeId, {
      properties: { weight: 2 },
      version: made.data.edge.version,
    }),
  );
  expect((await sent(w.device)).answered).toBe(1);

  await w.restore(image);
  expect(expired(await w.device.catchUp())).toBe("copy_expired");
  value(await w.device.hydrate(["core.note"], "library"));
  expect(await keptBlocked(w.device)).toEqual([["update_edge", edgeId]]);
  // Only what the release sends counts below, not the update the backup lacks.
  w.writes.splice(0);
  return { w, from, to, edgeId };
}

// `reach/moves-type-topology`: every key's reach moves.
export async function reachMoved(client: MarfaClient): Promise<void> {
  const registered = await client.registerType({
    id: `user.reach-${randomUUID().slice(0, 8)}`,
    fields: { title: { type: "string" } },
  } as never);
  expect(registered.status, JSON.stringify(registered.error)).toBe(201);
}
