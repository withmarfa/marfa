import { randomBytes } from "node:crypto";
import { connectorOn } from "../../utils/registered-connector.js";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import {
  COLLECTOR_TEST_TIMEOUT_MS,
  expectFixedFailure,
  startFaultSinks,
  type FaultSinks,
} from "../../utils/fault-sinks.js";
import { pollUntil } from "../../utils/wait.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
  serverOutput,
} from "../../utils/fresh-server.js";
import { controlRequest } from "../../utils/control-request.js";
import { idOf, send } from "../../utils/inbound-sender.js";
import { DAY_MS, QUIET_SCHEDULE, quiet } from "../../utils/moved-clock.js";
import { faultFired } from "../../utils/armed-faults.js";

const BOOT_HOOK_MS = 2 * FRESH_SERVER_TIMEOUT_MS;

// The target fails the statement through `fail:inbound-receipt` and `fail:inbound-cleanup`, so the receipt's content is among the bound values.
let server: FreshServer;
let sinks: FaultSinks;
let serial = 0;

beforeAll(async () => {
  const signal = AbortSignal.timeout(BOOT_HOOK_MS);

  sinks = await startFaultSinks();
  server = await bootFreshServer("inbound-faults", {
    ...sinks.serverEnv(),
    ...QUIET_SCHEDULE,
  });
  await quiet(server, ["inbound-delivery-cleanup"], signal);
}, BOOT_HOOK_MS);

afterAll(async () => {
  await server.stop();
  await sinks.close();
}, 2 * FRESH_SERVER_TIMEOUT_MS);

function operator(): MarfaClient {
  return new MarfaClient({
    baseUrl: server.apiUrl,
    apiKey: server.managementKey,
  });
}

const sentinel = (kind: string) => `${kind}-${randomBytes(9).toString("hex")}`;

async function endpoint() {
  serial += 1;
  const label = `inbound-faults-${String(serial)}`;
  const connector = await connectorOn(server, label);
  const made = await connector.client.createInboundEndpoint(connector.id);
  expect(made.status).toBe(201);
  return {
    client: connector.client,
    id: connector.id,
    path: made.data.path,
  };
}

describe("a run of inbound-delivery-cleanup that fails while it removes deliveries", () => {
  it("keeps every delivery it was removing, with its body, and removes them on the run after", async () => {
    const { client, id, path } = await endpoint();
    const bodies = [sentinel("one"), sentinel("two"), sentinel("three")];
    const delivered = await Promise.all(
      bodies.map(async (body) => idOf(await send(server.apiUrl, path, body))),
    );
    const handled = await client.markInboundDeliveriesHandled(id, {
      ids: delivered,
      outcome: "processed",
    });
    expect(handled.status).toBe(200);
    // Past the seven days a handled delivery is kept.
    await server.advanceClock(8 * DAY_MS);

    const kept = async () => {
      const listed = await client.listInboundDeliveries(id, {
        state: "any",
        limit: 200,
      });
      expect(listed.status).toBe(200);
      const found: Record<string, string | undefined> = {};
      for (const row of listed.data.data) {
        const body = await client.getInboundDeliveryBody(id, row.id);
        found[row.id] = body.status === 200 ? await body.text() : undefined;
      }
      return found;
    };
    expect(await kept()).toEqual(
      Object.fromEntries(delivered.map((d, i) => [d, bodies[i]])),
    );

    await server.setFault("fail:inbound-cleanup");
    const failed = await operator().runHousekeeping("inbound-delivery-cleanup");
    // The witness that the fault ended the run after it chose what to remove.
    expect(await faultFired(server, "fail:inbound-cleanup")).toBe(1);
    expect(failed.status).toBe(200);
    expect(failed.data.outcome).toBe("failed");
    expect(await kept()).toEqual(
      Object.fromEntries(delivered.map((d, i) => [d, bodies[i]])),
    );

    // The witness that the run removes them when it does not fail.
    const removed = await operator().runHousekeeping(
      "inbound-delivery-cleanup",
    );
    expect(removed.data.outcome).toBe("succeeded");
    expect(removed.data.result).toMatchObject({ deleted: 3 });
    expect(await kept()).toEqual({});
  });
});

describe("a receipt whose storing fails on a database fault", () => {
  async function receiptFails(
    which: "metadata" | "body",
    reach: "1" | "2",
    signal: AbortSignal,
  ): Promise<void> {
    const { client, id, path } = await endpoint();
    const content = {
      query: sentinel("query"),
      header: sentinel("header"),
      body: sentinel("body"),
    };
    const token = path.split("/").at(-1)!;
    const callerId = sentinel(`receipt-${which}`);
    const trace = randomBytes(16).toString("hex");
    const state = sentinel("tracestate");
    const baggage = sentinel("baggage");
    const headers = [
      "X-Sentinel",
      content.header,
      "X-Request-ID",
      callerId,
      "traceparent",
      `00-${trace}-${randomBytes(8).toString("hex")}-01`,
      "tracestate",
      `vendor=${state}`,
      "baggage",
      `key=${baggage}`,
    ];
    const to = `${path}?q=${content.query}`;

    // The witness: with no fault the same receipt is stored with its
    // headers, its query and its body, which are the values the statements
    // it is stored with are bound to.
    const landed = idOf(
      await send(server.apiUrl, to, content.body, [
        "X-Sentinel",
        content.header,
      ]),
    );
    const row = (
      await client.listInboundDeliveries(id, { state: "any", limit: 200 })
    ).data.data.find((candidate) => candidate.id === landed);
    expect(JSON.stringify(row)).toContain(content.header);
    expect(JSON.stringify(row)).toContain(content.query);
    expect(await (await client.getInboundDeliveryBody(id, landed)).text()).toBe(
      content.body,
    );

    await server.setFault(`fail:inbound-receipt=${reach}`);
    const refused = await send(server.apiUrl, to, content.body, headers);
    expect(refused.status).toBe(500);
    const requestId = String(refused.headers["x-request-id"]);
    expect(requestId).toMatch(/^[A-Za-z0-9_-]{1,128}$/);
    expect(requestId).not.toBe(callerId);
    expect(await faultFired(server, "fail:inbound-receipt")).toBe(1);
    const listed = await client.listInboundDeliveries(id, {
      state: "any",
      limit: 200,
    });
    expect(listed.data.data.map((candidate) => candidate.id)).toEqual([landed]);

    const secrets = [
      content.query,
      content.header,
      content.body,
      token,
      callerId,
      trace,
      state,
      baggage,
    ];
    const holdsNone = (text: string) => {
      for (const secret of secrets) expect(text).not.toContain(secret);
      for (const statement of ["Failed query", "params", "disk I/O error"])
        expect(text).not.toContain(statement);
    };
    const forbidden = ["Failed query", "params", "disk I/O error"];

    const log = await pollUntil(
      "the fault's log line",
      async () =>
        (await serverOutput(server.stateDir))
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
    expectFixedFailure(JSON.stringify(log), "SQLITE_IOERR", forbidden);
    holdsNone(await serverOutput(server.stateDir));

    const attention = await controlRequest(server.controlSocket, "/attention");
    expect(attention.status).toBe(200);
    const faults = (attention.body as { data: { kind: string }[] }).data.filter(
      (entry) => entry.kind === "fault",
    );
    expect(faults.length).toBeGreaterThan(0);
    holdsNone(JSON.stringify(attention.body));

    const record = await pollUntil(
      "the fault's telemetry log record",
      () =>
        sinks
          .sentLogRecords()
          .find(
            (entry) =>
              entry.body === "Unhandled error" &&
              entry.attributes.request_id === requestId,
          ),
      signal,
    );
    expectFixedFailure(JSON.stringify(record), "SQLITE_IOERR", forbidden);
    holdsNone(JSON.stringify(sinks.logRecords));

    const span = await pollUntil(
      "the faulted request's span",
      () =>
        sinks
          .sentSpans()
          .find((entry) => entry.attributes["marfa.request_id"] === requestId),
      signal,
    );
    const exception = span.events.find((event) => event.name === "exception");
    expectFixedFailure(
      JSON.stringify(exception?.attributes),
      "SQLITE_IOERR",
      forbidden,
    );
    holdsNone(JSON.stringify(sinks.traces));

    const tracked = await pollUntil(
      "the exception sent to error tracking",
      () =>
        sinks
          .sentExceptions()
          .find((entry) => entry.properties.request_id === requestId),
      signal,
    );
    expectFixedFailure(
      (tracked.properties.$exception_list ?? [])
        .map((entry) => entry.value)
        .join("\n"),
      "SQLITE_IOERR",
      forbidden,
    );
    holdsNone(JSON.stringify(sinks.trackedErrors));
  }

  it(
    "keeps the address, headers, query and body out of every report when the statement storing its metadata fails",
    ({ signal }) => receiptFails("metadata", "1", signal),
    COLLECTOR_TEST_TIMEOUT_MS,
  );

  it(
    "keeps the address, headers, query and body out of every report when the statement storing its body fails",
    ({ signal }) => receiptFails("body", "2", signal),
    COLLECTOR_TEST_TIMEOUT_MS,
  );
});
