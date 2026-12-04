import { randomBytes } from "node:crypto";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import { controlRequest } from "../../utils/control-request.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { expectFixedFailure } from "../../utils/fault-sinks.js";
import { pollUntil } from "../../utils/wait.js";
import { movedClock, DAY_MS } from "../../utils/moved-clock.js";

// The target fails these (`fail:export-read`, `fail:housekeeping:<job>`): no stored file makes them fail without depending on timing.
let server: FreshServer | undefined;

beforeAll(async () => {
  server = await bootFreshServer("fault-reports-detached");
}, 2 * FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server?.stop();
}, 2 * FRESH_SERVER_TIMEOUT_MS);

const CODE = "SQLITE_IOERR";
const FORBIDDEN = ["Failed query", "params", "disk I/O error"];

function serverLog(): Promise<string> {
  return server!.output();
}

async function logged(): Promise<Record<string, unknown>[]> {
  return (await serverLog())
    .split("\n")
    .filter((text) => text.startsWith("{"))
    .map((text) => JSON.parse(text) as Record<string, unknown>);
}

function reportsFailure(entry: Record<string, unknown>): boolean {
  return JSON.stringify(entry).includes("Database operation failed");
}

describe("a fault that ends a response body after the response began", () => {
  it("logs a database failure after the response began with its SQLite code, and none of the statement, the driver's message or the values", async ({
    signal,
  }) => {
    // A filter value that only the statement holds: it is bound to the read.
    const sentinel = `source-${randomBytes(9).toString("hex")}`;
    const minted = await controlRequest(server!.controlSocket, "/keys", {
      method: "POST",
      body: {
        label: "detached writer",
        source: sentinel,
        permissions: [],
        type_permissions: { "*": "write" },
      },
    });
    expect(minted.status, JSON.stringify(minted.body)).toBe(201);
    const writing = new MarfaClient({
      baseUrl: server!.apiUrl,
      apiKey: minted.body.key as string,
    });
    // Enough items for the export to read several pages, so a later page is read once the response has begun.
    for (const first of [0, 500]) {
      const written = await writing.bulkItems({
        atomic: false,
        items: Array.from({ length: 500 }, (_, index) => ({
          type: "core.note",
          properties: { body: `detached ${String(first + index)}` },
        })),
      });
      expect(written.ok, JSON.stringify(written.error)).toBe(true);
      expect(written.data.counts.created).toBe(500);
    }
    const exportOf = () =>
      fetch(`${server!.apiUrl}/export?source=${sentinel}`, {
        headers: { Authorization: `Bearer ${server!.workingKey}` },
      });

    // The witness: with no fault the export is served whole and its log says
    // nothing of a failure.
    const served = await exportOf();
    expect(served.status).toBe(200);
    expect(
      (await served.text())
        .split("\n")
        .filter((text) => text.includes('"item"')).length,
    ).toBe(1_000);
    expect((await logged()).some(reportsFailure)).toBe(false);

    await server!.setFault("fail:export-read=2");
    const response = await exportOf();
    expect(response.status).toBe(200);
    await expect(response.text()).rejects.toThrow();
    const acted = (await server!.faults()).find(
      (fault) => fault.name === "fail:export-read",
    );
    expect(acted?.fired).toBe(1);

    const line = await pollUntil(
      "the export's log line",
      async () => (await logged()).find(reportsFailure),
      signal,
    );
    expect(line.level).toBe("error");
    expectFixedFailure(JSON.stringify(line), CODE, FORBIDDEN);
    const log = await serverLog();
    expect(log).not.toContain(sentinel);
    for (const text of FORBIDDEN) expect(log).not.toContain(text);
  });
});

describe("a fault in work no request waits on", () => {
  it("logs a database failure in a scheduled run with its SQLite code, and none of the statement, the driver's message or the values", async ({
    signal,
  }) => {
    const job = "trash-purge";
    await server!.setFault(`fail:housekeeping:${job}`);
    // The job is due once the clock passes its first run, and the scheduler
    // starts it on its own poll: no request asks for the run or waits on it.
    await movedClock(server!).advance(DAY_MS);
    const line = await pollUntil(
      `the ${job} run's log line`,
      async () =>
        (await logged()).find(
          (entry) => entry.message === `Housekeeping ${job} error`,
        ),
      signal,
    );
    const acted = (await server!.faults()).find(
      (fault) => fault.name === `fail:housekeeping:${job}`,
    );
    expect(acted?.fired).toBe(1);

    expect(line.level).toBe("error");
    expectFixedFailure(String(line.error), CODE, FORBIDDEN);
    expectFixedFailure(JSON.stringify(line), CODE, FORBIDDEN);
    const log = await serverLog();
    for (const text of FORBIDDEN) expect(log).not.toContain(text);
  });
});
