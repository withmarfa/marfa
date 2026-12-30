import { randomUUID } from "node:crypto";
import { readFileSync, rmSync } from "node:fs";
import { join } from "node:path";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import { controlRequest } from "../../utils/control-request.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import {
  advanceClock,
  bootServer,
  stopServer,
} from "../../../scripts/marfa-server.js";
import { DAY_MS } from "../../utils/moved-clock.js";
import type { OpenEventStreamOptions, SseEvent } from "../../utils/sse.js";
import {
  collectUntil,
  withStream,
  withStreamAtCursor,
} from "../../utils/stream.js";
import { parseEnvFile } from "../../utils/target.js";
import { pollUntil } from "../../utils/wait.js";
import { startReceiver, type Receiver } from "../../utils/webhook-receiver.js";

const HEADER = "X-Marfa-Cursor-Fingerprint";
const COPY: Array<[string, string]> = [
  ["edges", "all"],
  ["copy", "true"],
];
const FINGERPRINT = /^[0-9a-f]{32}$/;
// A request asks for `cursor_fingerprint` on the markers only with the header.
const ASK: Array<[string, string]> = [[HEADER, "none"]];

const TIMEOUT = FRESH_SERVER_TIMEOUT_MS * 2;
const servers: FreshServer[] = [];
const restoredStates: string[] = [];

afterAll(async () => {
  for (const state of restoredStates.splice(0)) {
    await stopServer({ state });
    rmSync(state, { recursive: true, force: true });
  }
  for (const server of servers) await server.stop();
}, FRESH_SERVER_TIMEOUT_MS);

interface World {
  original: FreshServer;
  client(): MarfaClient;
  /** The address of the server this world reaches now, the original or the restored one. */
  upstream(): string;
  image(): Promise<string>;
  /** Stops the original and boots `image` in its place. */
  restore(image: string): Promise<void>;
}

async function world(label: string): Promise<World> {
  const original = await bootFreshServer(label);
  servers.push(original);
  let upstream = original.apiUrl;
  return {
    original,
    client: () =>
      new MarfaClient({ baseUrl: upstream, apiKey: original.workingKey }),
    upstream: () => upstream,
    image: () => original.image(),
    async restore(image) {
      await original.stop();
      restoredStates.push(image);
      await bootServer({ state: image });
      const restored = parseEnvFile(
        readFileSync(join(image, "env"), "utf8"),
      ).MARFA_API_URL;
      if (!restored) throw new Error("the restored boot wrote no address");
      upstream = restored;
    },
  };
}

async function note(
  client: MarfaClient,
  title: string,
): Promise<{ id: string }> {
  const made = await client.createItem({
    type: "core.note",
    tier: "library",
    properties: { title },
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  return { id: made.data.item.id };
}

interface Marker {
  event_type: string;
  cursor: string;
  cursor_fingerprint: string | null;
  reach?: string;
  resume_checked?: boolean;
}

interface Logged {
  id: string;
  fingerprint: string;
}

interface Opened {
  status: number;
  body: { error?: { code?: string; details?: Record<string, unknown> } };
  events: SseEvent[];
}

/** Opens a stream and reads it up to the frame named `until`, or reads the refusal it answered instead. */
async function open(
  url: string,
  key: string,
  options: OpenEventStreamOptions,
  until: string,
  signal: AbortSignal,
): Promise<Opened> {
  return withStream(url, key, options, async (stream) => {
    if (stream.response.status !== 200)
      return {
        status: stream.response.status,
        body: (await stream.response.json()) as Opened["body"],
        events: [],
      };
    const { events } = await collectUntil(
      stream,
      (seen) => seen.some((event) => event.event === until),
      until,
      signal,
    );
    return { status: 200, body: {}, events };
  });
}

function marker(opened: Opened, name: string): Marker {
  const found = opened.events.find((event) => event.event === name);
  expect(found, `no ${name} in ${JSON.stringify(opened.events)}`).toBeDefined();
  return found?.data as Marker;
}

function resumed(
  pair: { cursor: string; cursor_fingerprint: string | null },
  more: OpenEventStreamOptions = {},
): OpenEventStreamOptions {
  return {
    ...more,
    lastEventId: pair.cursor,
    headers: [[HEADER, pair.cursor_fingerprint ?? "none"]],
  };
}

function wentBack(opened: Opened, head: string): void {
  expect(opened.status, JSON.stringify(opened.body)).toBe(409);
  expect(opened.body.error?.code).toBe("log_went_back");
  expect(opened.body.error?.details?.head).toBe(head);
}

/** Writes a note for each title and reads each one's `item.created` frame from a stream opened before the writes. */
async function written(
  url: string,
  client: () => MarfaClient,
  key: string,
  titles: string[],
  signal: AbortSignal,
): Promise<Map<string, Logged>> {
  return withStreamAtCursor(url, key, { signal }, async (stream) => {
    const ids = new Map<string, string>();
    for (const title of titles)
      ids.set((await note(client(), title)).id, title);
    const { events } = await collectUntil(
      stream,
      (seen) =>
        seen.filter(
          (event) =>
            event.event === "item.created" && ids.has(itemOf(event)?.id ?? ""),
        ).length === titles.length,
      `the item.created frames of ${titles.join(", ")}`,
      signal,
    );
    const logged = new Map<string, Logged>();
    for (const event of events) {
      const title = ids.get(itemOf(event)?.id ?? "");
      if (event.event !== "item.created" || title === undefined) continue;
      const fingerprint = (event.data as { event_fingerprint?: unknown })
        .event_fingerprint;
      expect(fingerprint, `${title}: ${JSON.stringify(event.data)}`).toMatch(
        FINGERPRINT,
      );
      logged.set(title, {
        id: event.id ?? "",
        fingerprint: String(fingerprint),
      });
    }
    return logged;
  });
}

function itemOf(event: SseEvent): { id?: string } | undefined {
  return (event.data as { item?: { id?: string } }).item;
}

interface Delivered {
  event_id: string;
  event_fingerprint: string;
  item: { properties: { title: string } };
}

async function delivered(
  receiver: Receiver,
  title: string,
  signal: AbortSignal,
): Promise<Delivered> {
  const found = await receiver.waitFor(
    (arrived) =>
      (JSON.parse(arrived.body) as Delivered).item?.properties?.title === title,
    signal,
  );
  return JSON.parse(found.body) as Delivered;
}

async function headOf(w: World, signal: AbortSignal): Promise<string> {
  return marker(
    await open(
      w.upstream(),
      w.original.workingKey,
      {},
      "stream_cursor",
      signal,
    ),
    "stream_cursor",
  ).cursor;
}

/** Writes notes on the server the world reaches now until its log's head is at or past `cursor`. */
async function writePast(
  w: World,
  cursor: string,
  label: string,
  signal: AbortSignal,
): Promise<string> {
  let head = await headOf(w, signal);
  for (let n = 1; BigInt(head) <= BigInt(cursor); n += 1) {
    await note(w.client(), `${label} ${String(n)}`);
    head = await headOf(w, signal);
  }
  return head;
}

describe("events a restored server writes again at the same ids", () => {
  it(
    "gives an event written after a restore the id of an event the server lost, with another fingerprint, in its frame and in its delivery",
    async ({ signal }) => {
      const w = await world("events-live-ids");
      const receiver = await startReceiver();
      try {
        // The management key reads no type, so its webhook would hear of no note.
        const minted = await controlRequest(w.original.controlSocket, "/keys", {
          method: "POST",
          body: {
            label: "hook maker",
            source: "hook-maker",
            permissions: ["webhooks.manage"],
            type_permissions: { "*": "read" },
          },
        });
        expect(minted.status, JSON.stringify(minted.body)).toBe(201);
        const maker = new MarfaClient({
          baseUrl: w.upstream(),
          apiKey: (minted.body as { key: string }).key,
        });
        const hook = await maker.createWebhook({
          url: receiver.hookUrl("restored"),
          events: ["item.created"],
        });
        expect(hook.ok, JSON.stringify(hook.error)).toBe(true);
        const image = await w.image();
        const run = randomUUID();
        const lostTitles = [`lost one ${run}`, `lost two ${run}`];
        const lost = await written(
          w.upstream(),
          () => w.client(),
          w.original.workingKey,
          lostTitles,
          signal,
        );
        for (const title of lostTitles) {
          const delivery = await delivered(receiver, title, signal);
          expect(delivery.event_id).toBe(lost.get(title)?.id);
          expect(delivery.event_fingerprint).toBe(lost.get(title)?.fingerprint);
        }

        await w.restore(image);
        const keptTitles = [`kept one ${run}`, `kept two ${run}`];
        const kept = await written(
          w.upstream(),
          () => w.client(),
          w.original.workingKey,
          keptTitles,
          signal,
        );

        const ids = (logged: Map<string, Logged>, titles: string[]) =>
          titles.map((title) => logged.get(title)?.id);
        // The witness: the restored server issues the lost events' ids again.
        expect(ids(kept, keptTitles)).toEqual(ids(lost, lostTitles));
        for (const [index, title] of keptTitles.entries()) {
          const before = lost.get(lostTitles[index] ?? "");
          const after = kept.get(title);
          expect(after?.fingerprint).not.toBe(before?.fingerprint);
          const delivery = await delivered(receiver, title, signal);
          expect(delivery.event_id).toBe(before?.id);
          expect(delivery.event_fingerprint).toBe(after?.fingerprint);
        }
      } finally {
        await receiver.close();
      }
    },
    TIMEOUT,
  );

  it(
    "answers 409 log_went_back to a stream resumed with the cursor and fingerprint of an event the restored server lost, and replays from the cursor alone as before",
    async ({ signal }) => {
      const w = await world("events-live-plain");
      const key = w.original.workingKey;
      const image = await w.image();
      await note(w.client(), `lost ${randomUUID()}`);
      const lost = marker(
        await open(
          w.upstream(),
          key,
          { headers: ASK },
          "stream_cursor",
          signal,
        ),
        "stream_cursor",
      );
      expect(lost.cursor_fingerprint).toMatch(FINGERPRINT);

      await w.restore(image);
      const restoredHead = await headOf(w, signal);
      expect(BigInt(restoredHead)).toBeLessThan(BigInt(lost.cursor));
      wentBack(
        await open(w.upstream(), key, resumed(lost), "stream_cursor", signal),
        restoredHead,
      );
      // The witness: the cursor alone is past the head, as it was before.
      const ahead = await open(
        w.upstream(),
        key,
        { lastEventId: lost.cursor },
        "cursor_ahead",
        signal,
      );
      expect(ahead.status).toBe(200);

      const head = await writePast(w, lost.cursor, "kept", signal);
      wentBack(
        await open(w.upstream(), key, resumed(lost), "stream_cursor", signal),
        head,
      );
      // The witness: the cursor alone resumes, and the restored log's event at it reads as the lost one.
      const replayed = await open(
        w.upstream(),
        key,
        { lastEventId: String(BigInt(lost.cursor) - 1n) },
        "stream_live",
        signal,
      );
      const again = replayed.events.find((event) => event.id === lost.cursor);
      expect(again, JSON.stringify(replayed.events)).toBeDefined();
      expect(
        (again?.data as { event_fingerprint?: string }).event_fingerprint,
      ).not.toBe(lost.cursor_fingerprint);
      const alone = await open(
        w.upstream(),
        key,
        { lastEventId: lost.cursor },
        "stream_live",
        signal,
      );
      expect(marker(alone, "stream_cursor").resume_checked).toBeUndefined();
    },
    TIMEOUT,
  );

  // The restored server's clock moves on and its log loses events, which a second run against the same image could not undo.
  it(
    "answers 409 log_went_back to a stream resumed after an event the restored server lost, where retention took the event it wrote at that cursor last",
    { retry: 0, timeout: TIMEOUT },
    async ({ signal }) => {
      const w = await world("events-live-retired");
      const key = w.original.workingKey;
      const opened = (options: OpenEventStreamOptions) =>
        open(w.upstream(), key, options, "stream_cursor", signal);
      const image = await w.image();
      await note(w.client(), `lost ${randomUUID()}`);
      const lost = marker(await opened({ headers: ASK }), "stream_cursor");

      await w.restore(image);
      await note(w.client(), `kept ${randomUUID()}`);
      const kept = marker(await opened({ headers: ASK }), "stream_cursor");
      // The witness: the restored server wrote another event at the lost one's id.
      expect(kept.cursor).toBe(lost.cursor);
      await agedTo(
        w.upstream(),
        w.original,
        (ms) => advanceClock(image, ms),
        kept.cursor,
        signal,
      );

      const compared = marker(await opened(resumed(kept)), "stream_cursor");
      expect(compared.resume_checked).toBe(true);
      wentBack(await opened(resumed(lost)), compared.cursor);
    },
  );

  it(
    "tells a copy stream resumed under a stale reach that the log went back, once the restored server has written past its cursor",
    async ({ signal }) => {
      const w = await world("events-live-copy");
      const key = w.original.workingKey;
      const image = await w.image();
      // A type registered after the image changes the reach, so the restored server's reach is not the copy's.
      const registered = await controlRequest(
        w.original.controlSocket,
        "/types",
        {
          method: "POST",
          body: {
            id: `user.reach-${randomUUID().slice(0, 8)}`,
            fields: { title: { type: "string" } },
          },
        },
      );
      expect(registered.status, JSON.stringify(registered.body)).toBe(201);
      await note(w.client(), `lost ${randomUUID()}`);
      const copy = marker(
        await open(
          w.upstream(),
          key,
          { query: COPY, headers: ASK },
          "stream_live",
          signal,
        ),
        "stream_live",
      );
      expect(copy.cursor_fingerprint).toMatch(FINGERPRINT);

      await w.restore(image);
      const head = await writePast(w, copy.cursor, "kept", signal);
      wentBack(
        await open(
          w.upstream(),
          key,
          resumed(copy, { query: COPY, reach: copy.reach }),
          "stream_cursor",
          signal,
        ),
        head,
      );
      // The witness: without the fingerprint, the reach is all the server judges.
      const stale = await open(
        w.upstream(),
        key,
        { query: COPY, reach: copy.reach, lastEventId: copy.cursor },
        "stream_cursor",
        signal,
      );
      expect(stale.status).toBe(409);
      expect(stale.body.error?.code).toBe("reach_changed");
    },
    TIMEOUT,
  );
});

/** Moves the server's clock past the log's retention, writes two notes and runs the cleanup until the log begins right after `cursor`. */
async function agedTo(
  url: string,
  server: FreshServer,
  advance: (ms: number) => Promise<unknown>,
  cursor: string,
  signal: AbortSignal,
): Promise<void> {
  const client = (apiKey: string) => new MarfaClient({ baseUrl: url, apiKey });
  const operator = client(server.managementKey);
  const set = await operator.patchConfig({ event_log_retention_days: 1 });
  expect(set.status, JSON.stringify(set.error)).toBe(200);
  await advance(2 * DAY_MS);
  for (const title of ["after the retention", "and again"])
    await note(client(server.workingKey), `${title} ${randomUUID()}`);
  // The cleanup keeps an event until the webhook sender has passed it.
  await pollUntil(
    `the log to begin right after ${cursor}`,
    async () => {
      const run = await operator.runHousekeeping("event-log-cleanup");
      expect([200, 409], JSON.stringify(run.error)).toContain(run.status);
      const behind = await withStream(
        url,
        server.workingKey,
        { lastEventId: "0" },
        (stream) =>
          collectUntil(
            stream,
            (seen) => seen.length > 1,
            "the oldest event the log holds",
            signal,
          ),
      );
      const oldest = (
        behind.events[1]?.data as { min_retained_id?: string } | undefined
      )?.min_retained_id;
      return oldest === String(BigInt(cursor) + 1n) || undefined;
    },
    signal,
  );
}

describe("a server that was not restored", () => {
  let server: FreshServer;
  const client = () =>
    new MarfaClient({ baseUrl: server.apiUrl, apiKey: server.workingKey });

  beforeAll(async () => {
    server = await bootFreshServer("events-live-control");
  }, FRESH_SERVER_TIMEOUT_MS);

  afterAll(async () => {
    await server?.stop();
  }, FRESH_SERVER_TIMEOUT_MS);

  it(
    "resumes a stream and a copy stream from their cursor and fingerprint after an ordinary restart, and says it compared them",
    async ({ signal }) => {
      await note(client(), `before the restart ${randomUUID()}`);
      const plain = marker(
        await open(
          server.apiUrl,
          server.workingKey,
          { headers: ASK },
          "stream_cursor",
          signal,
        ),
        "stream_cursor",
      );
      const copy = marker(
        await open(
          server.apiUrl,
          server.workingKey,
          { query: COPY, headers: ASK },
          "stream_live",
          signal,
        ),
        "stream_live",
      );
      const frame = (
        await open(
          server.apiUrl,
          server.workingKey,
          { lastEventId: String(BigInt(plain.cursor) - 1n) },
          "stream_live",
          signal,
        )
      ).events.find((event) => event.id === plain.cursor);
      expect(
        (frame?.data as { event_fingerprint?: string }).event_fingerprint,
      ).toBe(plain.cursor_fingerprint);

      await server.restart();

      const again = await open(
        server.apiUrl,
        server.workingKey,
        resumed(plain),
        "stream_live",
        signal,
      );
      expect(again.status, JSON.stringify(again.body)).toBe(200);
      expect(marker(again, "stream_cursor").resume_checked).toBe(true);
      const copied = await open(
        server.apiUrl,
        server.workingKey,
        resumed(copy, { query: COPY, reach: copy.reach }),
        "stream_live",
        signal,
      );
      expect(copied.status, JSON.stringify(copied.body)).toBe(200);
      expect(marker(copied, "stream_cursor").resume_checked).toBe(true);
    },
    FRESH_SERVER_TIMEOUT_MS,
  );

  it("resumes normally from the stream_live marker of a stream the log grew under while it replayed", async ({
    signal,
  }) => {
    const before = marker(
      await open(server.apiUrl, server.workingKey, {}, "stream_cursor", signal),
      "stream_cursor",
    );
    await note(client(), `replayed ${randomUUID()}`);
    await server.setFault("hold:stream-replay");
    try {
      const live = await withStream(
        server.apiUrl,
        server.workingKey,
        { lastEventId: before.cursor, headers: ASK },
        async (stream) => {
          await server.waitForHold("hold:stream-replay", signal);
          await note(client(), `written while it replayed ${randomUUID()}`);
          await server.clearFault("hold:stream-replay");
          const { events } = await collectUntil(
            stream,
            (seen) => seen.some((event) => event.event === "stream_live"),
            "stream_live",
            signal,
          );
          const opened: Opened = { status: 200, body: {}, events };
          // The witness: the marker announces a cursor past the head the stream opened at.
          expect(BigInt(marker(opened, "stream_live").cursor)).toBeGreaterThan(
            BigInt(marker(opened, "stream_cursor").cursor),
          );
          return marker(opened, "stream_live");
        },
      );
      const again = await open(
        server.apiUrl,
        server.workingKey,
        resumed(live),
        "stream_live",
        signal,
      );
      expect(again.status, JSON.stringify(again.body)).toBe(200);
      expect(marker(again, "stream_cursor").resume_checked).toBe(true);
    } finally {
      await server.clearFault();
    }
  });

  it("sends cursor_fingerprint on the markers only to a request that asks with X-Marfa-Cursor-Fingerprint", async ({
    signal,
  }) => {
    await note(client(), `asked ${randomUUID()}`);
    const opened = (options: OpenEventStreamOptions, until = "stream_live") =>
      open(server.apiUrl, server.workingKey, options, until, signal);
    const keys = (found: Opened, name: string) =>
      Object.keys(marker(found, name)).sort();
    // The witness: the same requests with `none` carry the members.
    for (const query of [[], COPY] as Array<Array<[string, string]>>) {
      const bare = await opened({ query });
      const asked = await opened({ query, headers: ASK });
      for (const name of ["stream_cursor", "stream_live"]) {
        expect(keys(asked, name)).toEqual(
          [...keys(bare, name), "cursor_fingerprint"].sort(),
        );
        expect(marker(asked, name).cursor_fingerprint).toMatch(FINGERPRINT);
      }
      const head = marker(asked, "stream_cursor");
      const from = {
        query,
        lastEventId: head.cursor,
        ...(head.reach === undefined ? {} : { reach: head.reach }),
      };
      const resumedBare = await opened(from);
      expect(keys(resumedBare, "stream_cursor")).toEqual(
        keys(bare, "stream_cursor"),
      );
      const resumedAsked = await opened({ ...from, headers: ASK });
      expect(resumedAsked.status, JSON.stringify(resumedAsked.body)).toBe(200);
      expect(keys(resumedAsked, "stream_cursor")).toEqual(
        [...keys(asked, "stream_cursor"), "resume_checked"].sort(),
      );
      expect(marker(resumedAsked, "stream_cursor").resume_checked).toBe(false);
      expect(marker(resumedAsked, "stream_live").cursor_fingerprint).toMatch(
        FINGERPRINT,
      );
    }
    const ahead = await opened(
      { lastEventId: "9223372036854775807", headers: ASK },
      "cursor_ahead",
    );
    expect(ahead.status, JSON.stringify(ahead.body)).toBe(200);
    expect(ahead.events.map((event) => event.event)).toEqual([
      "stream_cursor",
      "cursor_ahead",
    ]);
  });

  it("refuses a cursor fingerprint that is not 32 lowercase hexadecimal characters, or that comes without Last-Event-ID, with 400", async ({
    signal,
  }) => {
    const head = marker(
      await open(
        server.apiUrl,
        server.workingKey,
        { headers: ASK },
        "stream_cursor",
        signal,
      ),
      "stream_cursor",
    );
    const copy = marker(
      await open(
        server.apiUrl,
        server.workingKey,
        { query: COPY, headers: ASK },
        "stream_live",
        signal,
      ),
      "stream_live",
    );
    const refusals: Array<[string, OpenEventStreamOptions]> = [
      ["upper case", resumed({ ...head, cursor_fingerprint: "A".repeat(32) })],
      ["short", resumed({ ...head, cursor_fingerprint: "a".repeat(31) })],
      ["empty", resumed({ ...head, cursor_fingerprint: "" })],
      ["alone", { headers: [[HEADER, head.cursor_fingerprint ?? ""]] }],
      [
        "copy, short",
        resumed(
          { ...copy, cursor_fingerprint: "a".repeat(31) },
          { query: COPY, reach: copy.reach },
        ),
      ],
      [
        "copy, alone",
        {
          query: COPY,
          headers: [[HEADER, copy.cursor_fingerprint ?? ""]],
        },
      ],
    ];
    for (const [label, options] of refusals) {
      const refused = await open(
        server.apiUrl,
        server.workingKey,
        options,
        "stream_cursor",
        signal,
      );
      expect(refused.status, label).toBe(400);
      expect(refused.body.error?.code, label).toBe("validation_error");
    }
  });

  // The server's clock moves on and its log loses events, which a second run could not undo.
  it(
    "compares a resume with the newest event retention took, and nothing with the one before it",
    { retry: 0, timeout: FRESH_SERVER_TIMEOUT_MS },
    async ({ signal }) => {
      const marked = async (title: string): Promise<Marker> => {
        await note(client(), `${title} ${randomUUID()}`);
        return marker(await opened({ headers: ASK }), "stream_cursor");
      };
      const opened = (options: OpenEventStreamOptions, until = "stream_live") =>
        open(server.apiUrl, server.workingKey, options, until, signal);
      const older = await marked("retired");
      const newest = await marked("retired last");
      expect(BigInt(newest.cursor)).toBe(BigInt(older.cursor) + 1n);
      await agedTo(
        server.apiUrl,
        server,
        (ms) => advanceClock(server.stateDir, ms),
        newest.cursor,
        signal,
      );

      const compared = await opened(resumed(newest));
      expect(marker(compared, "stream_cursor").resume_checked).toBe(true);
      expect(compared.events[1]?.id).toBe(String(BigInt(newest.cursor) + 1n));
      wentBack(
        await opened(resumed({ ...older, cursor: newest.cursor })),
        marker(compared, "stream_cursor").cursor,
      );
      const tooOld = await opened(resumed(older), "catchup_too_old");
      expect(marker(tooOld, "stream_cursor").resume_checked).toBe(false);
    },
  );
});
