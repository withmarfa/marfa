import { afterAll, beforeAll, describe, expect, it } from "vitest";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import {
  COLLECTOR_TEST_TIMEOUT_MS,
  expectFixedFailure as expectFixed,
  startFaultSinks,
  type FaultSinks,
} from "../../utils/fault-sinks.js";
import { pollUntil } from "../../utils/wait.js";

// A server of its own, with telemetry settings naming a receiver the fixture runs: its OTLP endpoint takes logs and spans, its PostHog host the exception.
let server: FreshServer | undefined;
let sinks: FaultSinks | undefined;

beforeAll(async () => {
  sinks = await startFaultSinks();
  server = await bootFreshServer("fault-reports", sinks.serverEnv());
}, 2 * FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server?.stop();
  await sinks?.close();
}, 2 * FRESH_SERVER_TIMEOUT_MS);

const STATEMENT = "Failed query";
const DRIVER_MESSAGE = "disk I/O error";
const CODE = "SQLITE_IOERR";

function expectFixedFailure(reported: string): void {
  expectFixed(reported, CODE, [STATEMENT, "params", DRIVER_MESSAGE, keyId]);
}

function serverLog(): Promise<string> {
  return server!.output();
}

function postNote(marker: string, requestId: string): Promise<Response> {
  return fetch(`${server!.apiUrl}/items`, {
    method: "POST",
    headers: {
      Authorization: `Bearer ${server!.workingKey}`,
      "Content-Type": "application/json",
      "X-Request-ID": requestId,
    },
    body: JSON.stringify({
      type: "core.note",
      properties: { body: marker },
      tags: [marker],
    }),
  });
}

interface Fault {
  marker: string;
  requestId: string;
}

let fault: Promise<Fault> | undefined;
let keyId = "";

function faulted(): Promise<Fault> {
  fault ??= (async () => {
    const marker = `marker-${Date.now().toString(36)}`;
    // The witness: with no fault the write lands, and the entry it stores
    // names the key that wrote it, a value the failing statement is bound to.
    const landed = await postNote(marker, "fault-reports-landed");
    expect(landed.status).toBe(201);
    const { item } = (await landed.json()) as { item: { id: string } };
    const recorded = await fetch(
      `${server!.apiUrl}/audit?action=item.create&resource_id=${item.id}`,
      { headers: { Authorization: `Bearer ${server!.workingKey}` } },
    );
    const entries = ((await recorded.json()) as { data: { key_id: string }[] })
      .data;
    expect(entries).toHaveLength(1);
    keyId = entries[0]!.key_id;

    const requestId = "fault-reports-faulted";
    await server!.setFault("fail:audit=item.create");
    const refused = await postNote(marker, requestId);
    expect(refused.status).toBe(500);
    return { marker, requestId };
  })();
  return fault;
}

describe("an unhandled fault in which a statement failed", () => {
  it("is logged as a database failure with its SQLite code, and none of the statement, the driver's message or the values", async ({
    signal,
  }) => {
    const { marker, requestId } = await faulted();
    const line = await pollUntil(
      "the fault's log line",
      async () =>
        (await serverLog())
          .split("\n")
          .filter((text) => text.startsWith("{"))
          .map((text) => JSON.parse(text) as Record<string, unknown>)
          .find(
            (entry) =>
              entry.message === "Unhandled error" &&
              entry.request_id === requestId,
          ),
      signal,
    );

    expect(line.level).toBe("error");
    expect(line.method).toBe("POST");
    expect(line.path).toBe("/items");
    expectFixedFailure(String(line.error));
    expectFixedFailure(JSON.stringify(line));
    const log = await serverLog();
    expect(log).not.toContain(marker);
    expect(log).not.toContain(STATEMENT);
    expect(log).not.toContain(DRIVER_MESSAGE);
  });

  it(
    "is carried by the log record sent to the telemetry collector as a database failure with its SQLite code, and none of the statement, the driver's message or the values",
    async ({ signal }) => {
      const { marker, requestId } = await faulted();
      const record = await pollUntil(
        "the fault's log record",
        () =>
          sinks!
            .sentLogRecords()
            .find(
              (entry) =>
                entry.body === "Unhandled error" &&
                entry.attributes.request_id === requestId,
            ),
        signal,
      );

      expectFixedFailure(String(record.attributes.error));
      expectFixedFailure(JSON.stringify(record));
      expect(JSON.stringify(sinks!.logRecords)).not.toContain(marker);
      expect(JSON.stringify(sinks!.logRecords)).not.toContain(STATEMENT);
      expect(JSON.stringify(sinks!.logRecords)).not.toContain(DRIVER_MESSAGE);
    },
    COLLECTOR_TEST_TIMEOUT_MS,
  );

  it(
    "is carried by the exception event on the request's span as a database failure with its SQLite code, and none of the statement, the driver's message or the values",
    async ({ signal }) => {
      const { marker, requestId } = await faulted();
      const span = await pollUntil(
        "the faulted request's span",
        () =>
          sinks!
            .sentSpans()
            .find(
              (entry) => entry.attributes["marfa.request_id"] === requestId,
            ),
        signal,
      );

      expect(span.attributes["http.response.status_code"]).toBe(500);
      expect(span.attributes["error.code"]).toBe("internal_error");
      const events = span.events.filter((event) => event.name === "exception");
      expect(events).toHaveLength(1);
      const exception = events[0]!.attributes;
      expectFixedFailure(String(exception["exception.message"]));
      expectFixedFailure(JSON.stringify(exception));
      expect(JSON.stringify(sinks!.traces)).not.toContain(marker);
      expect(JSON.stringify(sinks!.traces)).not.toContain(STATEMENT);
      expect(JSON.stringify(sinks!.traces)).not.toContain(DRIVER_MESSAGE);
    },
    COLLECTOR_TEST_TIMEOUT_MS,
  );

  it(
    "is sent to error tracking as a database failure with its SQLite code, and none of the statement, the driver's message or the values",
    async ({ signal }) => {
      const { marker, requestId } = await faulted();
      type Event = {
        event: string;
        properties: {
          request_id?: string;
          method?: string;
          path?: string;
          $exception_list?: { type: string; value: string }[];
        };
      };
      const sent = await pollUntil(
        "the exception sent to error tracking",
        () =>
          (sinks!.trackedErrors as unknown as { batch: Event[] }[])
            .flatMap((batch) => batch.batch)
            .find(
              (entry) =>
                entry.event === "$exception" &&
                entry.properties.request_id === requestId,
            ),
        signal,
      );

      expect(sent.properties.method).toBe("POST");
      expect(sent.properties.path).toBe("/items");
      const reported = (sent.properties.$exception_list ?? [])
        .map((entry) => entry.value)
        .join("\n");
      expectFixedFailure(reported);
      expect(
        (sent.properties.$exception_list ?? []).map((entry) => entry.type),
      ).toEqual(["DatabaseFailure"]);
      // Error tracking also carries the server's own source lines around each
      // frame, which hold its statements' text with no value in them.
      expect(JSON.stringify(sinks!.trackedErrors)).not.toContain(marker);
      expect(JSON.stringify(sinks!.trackedErrors)).not.toContain(
        DRIVER_MESSAGE,
      );
    },
    COLLECTOR_TEST_TIMEOUT_MS,
  );
});

/** A stream re-reads its credential every 30 seconds. */
const HEARTBEAT_BUDGET_MS = 45_000;

describe("a warning about an event stream that cannot be read", () => {
  async function warnings(): Promise<Record<string, unknown>[]> {
    return (await serverLog())
      .split("\n")
      .filter((text) => text.startsWith("{"))
      .map((text) => JSON.parse(text) as Record<string, unknown>)
      .filter((line) => line.level === "warn");
  }

  async function newWarnings(
    what: string,
    before: number,
    signal: AbortSignal,
  ): Promise<void> {
    const added = await pollUntil(
      what,
      async () => {
        const now = (await warnings())
          .slice(before)
          .map((line) => JSON.stringify(line));
        return now.some((text) => text.includes("Database operation failed"))
          ? now
          : undefined;
      },
      signal,
    );
    expectFixedFailure(
      added.find((text) => text.includes("Database operation failed"))!,
    );
    for (const text of added) {
      for (const forbidden of [STATEMENT, "params", DRIVER_MESSAGE, keyId]) {
        expect(text).not.toContain(forbidden);
      }
    }
  }

  function openStream(headers: Record<string, string> = {}): Promise<Response> {
    return fetch(`${server!.apiUrl}/events`, {
      headers: {
        Authorization: `Bearer ${server!.workingKey}`,
        Accept: "text/event-stream",
        ...headers,
      },
    });
  }

  async function readToEnd(
    reader: ReadableStreamDefaultReader<Uint8Array>,
  ): Promise<string> {
    const decoder = new TextDecoder();
    let text = "";
    for (;;) {
      const { value, done } = await reader.read();
      if (done) return text;
      text += decoder.decode(value);
    }
  }

  it(
    "names a database failure with its SQLite code and none of the statement or the credential's values, for the head of the log, a catch-up and the credential",
    async ({ signal }) => {
      // The witness: a stream is served while the log and the keys are there,
      // and says where it is.
      const served = await openStream();
      expect(served.status).toBe(200);
      const reader = served.body!.getReader();
      const first = await reader.read();
      expect(new TextDecoder().decode(first.value)).toContain("stream_cursor");
      await reader.cancel();

      let before = (await warnings()).length;
      await server!.setFault("fail:stream-head");
      const headStream = await readToEnd(
        (await openStream()).body!.getReader(),
      );
      expect(headStream).not.toContain("stream_cursor");
      expect(headStream).toContain('"reason":"read_failed"');
      await newWarnings("the head's warning", before, signal);

      before = (await warnings()).length;
      await server!.setFault("fail:stream-replay");
      const catchUp = await readToEnd(
        (await openStream({ "Last-Event-ID": "0" })).body!.getReader(),
      );
      expect(catchUp).toContain('"reason":"read_failed"');
      await newWarnings("the catch-up's warning", before, signal);

      const current = await fetch(`${server!.apiUrl}/keys/current`, {
        headers: { Authorization: `Bearer ${server!.workingKey}` },
      });
      const { id: currentKey } = (await current.json()) as { id: string };
      const live = await openStream();
      expect(live.status).toBe(200);
      const liveReader = live.body!.getReader();
      await liveReader.read();
      before = (await warnings()).length;
      await server!.setFault("fail:stream-credential");
      const ended = await readToEnd(liveReader);
      expect(ended).toContain('"reason":"read_failed"');
      await newWarnings("the credential's warning", before, signal);
      const credential = JSON.stringify((await warnings()).slice(before));
      expect(credential).not.toContain("api_keys");
      expect(credential).not.toContain(currentKey);
      expect(credential).not.toContain(server!.workingKey);
    },
    HEARTBEAT_BUDGET_MS + 30_000,
  );
});
