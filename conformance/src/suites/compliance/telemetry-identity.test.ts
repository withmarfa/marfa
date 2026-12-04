import { createServer, type Server } from "node:http";
import { gunzipSync } from "node:zlib";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { CAPTURE_V1 } from "../../utils/fault-sinks.js";
import { pollUntil } from "../../utils/wait.js";

// A server of its own, with a receiver the fixture runs as the OTLP collector and the PostHog host at once.
let server: FreshServer | undefined;
let receiver: Server | undefined;
let base = "";

const traces: Record<string, unknown>[] = [];
const logRecords: Record<string, unknown>[] = [];
const trackedErrors: Record<string, unknown>[] = [];

const ENVIRONMENT = "rehearsal";
const SERVICE = "marfa-fixture";
const TEAM = "a b";

beforeAll(async () => {
  receiver = createServer((request, response) => {
    const chunks: Buffer[] = [];
    request.on("data", (chunk: Buffer) => chunks.push(chunk));
    request.on("end", () => {
      try {
        let raw = Buffer.concat(chunks);
        if (request.headers["content-encoding"] === "gzip")
          raw = gunzipSync(raw);
        const parsed = JSON.parse(raw.toString("utf8")) as Record<
          string,
          unknown
        >;
        const path = request.url ?? "";
        if (path.startsWith("/v1/traces")) traces.push(parsed);
        else if (path.startsWith("/v1/logs")) logRecords.push(parsed);
        else if (path.startsWith(CAPTURE_V1)) trackedErrors.push(parsed);
      } finally {
        response
          .writeHead(200, { "Content-Type": "application/json" })
          .end("{}");
      }
    });
  });
  await new Promise<void>((resolve) =>
    receiver!.listen(0, "127.0.0.1", resolve),
  );
  const address = receiver.address();
  if (typeof address !== "object" || address === null) {
    throw new Error("the receiver did not bind to a port");
  }
  base = `http://127.0.0.1:${String(address.port)}`;
  server = await bootFreshServer("telemetry-identity", {
    ...reporting(),
    MARFA_OTEL_SERVICE_NAME: SERVICE,
    MARFA_OTEL_RESOURCE_ATTRIBUTES: `deployment.environment=${ENVIRONMENT},team=a%20b`,
  });
}, 2 * FRESH_SERVER_TIMEOUT_MS);

function reporting(): Record<string, string> {
  return {
    MARFA_OTEL_EXPORTER_OTLP_ENDPOINT: base,
    MARFA_POSTHOG_HOST: base,
    MARFA_POSTHOG_PROJECT_TOKEN: "phc_conformance_fixture",
    // Every trace, so a request that succeeds is exported too.
    MARFA_OTEL_SAMPLE_RATIO: "1",
  };
}

afterAll(async () => {
  await server?.stop();
  await new Promise<void>((resolve) => {
    if (receiver === undefined) resolve();
    else receiver.close(() => resolve());
    receiver?.closeAllConnections();
  });
}, 2 * FRESH_SERVER_TIMEOUT_MS);

/** Spans leave on a few seconds' delay and exceptions on a longer one. */
const COLLECTOR_BUDGET_MS = 60_000;
const COLLECTOR_TEST_TIMEOUT_MS = COLLECTOR_BUDGET_MS + 15_000;

function until<T>(
  what: string,
  signal: AbortSignal,
  read: () => T | undefined,
): Promise<T> {
  return pollUntil(what, read, signal);
}

type OtlpAttribute = { key: string; value: { stringValue?: string } };
type Batches = {
  resource: { attributes?: OtlpAttribute[] };
}[];

function plainAttributes(
  list: OtlpAttribute[] | undefined,
): Record<string, string | undefined> {
  return Object.fromEntries(
    (list ?? []).map((a) => [a.key, a.value.stringValue]),
  );
}

function resourcesOf(
  sent: Record<string, unknown>[],
  field: "resourceLogs" | "resourceSpans",
): Record<string, string | undefined>[] {
  return sent.flatMap((batch) =>
    (batch[field] as Batches).map((entry) =>
      plainAttributes(entry.resource.attributes),
    ),
  );
}

function loggedRequestIds(): (string | undefined)[] {
  type Logs = {
    scopeLogs: { logRecords: { attributes?: OtlpAttribute[] }[] }[];
  }[];
  return logRecords.flatMap((batch) =>
    (batch.resourceLogs as Logs).flatMap((resource) =>
      resource.scopeLogs.flatMap((scope) =>
        scope.logRecords.map(
          (record) => plainAttributes(record.attributes).request_id,
        ),
      ),
    ),
  );
}

type Event = {
  event: string;
  properties: Record<string, string | undefined>;
};

function exceptionOf(requestId: string, signal: AbortSignal): Promise<Event> {
  return until("the exception sent to error tracking", signal, () =>
    (trackedErrors as unknown as { batch: Event[] }[])
      .flatMap((batch) => batch.batch)
      .find(
        (entry) =>
          entry.event === "$exception" &&
          entry.properties.request_id === requestId,
      ),
  );
}

function resourcesFrom(
  id: string,
): { field: string; resource: Record<string, string | undefined> }[] {
  return (["resourceSpans", "resourceLogs"] as const).flatMap((field) =>
    resourcesOf(field === "resourceSpans" ? traces : logRecords, field)
      .filter((resource) => resource["service.instance.id"] === id)
      .map((resource) => ({ field, resource })),
  );
}

async function faulted(target: FreshServer, requestId: string): Promise<void> {
  const post = (request: string) =>
    fetch(`${target.apiUrl}/items`, {
      method: "POST",
      headers: {
        Authorization: `Bearer ${target.workingKey}`,
        "Content-Type": "application/json",
        "X-Request-ID": request,
      },
      body: JSON.stringify({
        type: "core.note",
        properties: { body: "telemetry identity" },
      }),
    });
  // The witness: with no fault the write lands.
  expect((await post(`${requestId}-landed`)).status).toBe(201);
  await target.setFault("fail:audit=item.create");
  expect((await post(requestId)).status).toBe(500);
}

async function described(
  target: FreshServer = server!,
): Promise<{ instance_id: string; version: string }> {
  const response = await fetch(`${target.apiUrl}/`, {
    headers: { Accept: "application/json" },
  });
  return (await response.json()) as { instance_id: string; version: string };
}

async function instanceId(): Promise<string> {
  return (await described()).instance_id;
}

describe("what a server's telemetry says of where it came from", () => {
  it(
    "names the instance's id on every log record and span it exports",
    async ({ signal }) => {
      const id = await instanceId();
      expect((await fetch(`${server!.apiUrl}/items`)).status).toBe(401);
      await until("an exported span", signal, () =>
        traces.length > 0 ? true : undefined,
      );
      await until("an exported log record", signal, () =>
        logRecords.length > 0 ? true : undefined,
      );

      for (const [field, sent] of [
        ["resourceSpans", traces],
        ["resourceLogs", logRecords],
      ] as const) {
        const resources = resourcesOf(sent, field);
        expect(resources.length, field).toBeGreaterThan(0);
        for (const resource of resources) {
          expect(resource["service.instance.id"], field).toBe(id);
        }
      }
    },
    COLLECTOR_TEST_TIMEOUT_MS,
  );

  it(
    "names the attributes and the service name the operator set, in place of its own",
    async ({ signal }) => {
      await until("an exported log record", signal, () =>
        logRecords.length > 0 ? true : undefined,
      );
      for (const [field, sent] of [
        ["resourceSpans", traces],
        ["resourceLogs", logRecords],
      ] as const) {
        for (const resource of resourcesOf(sent, field)) {
          expect(resource["service.name"], field).toBe(SERVICE);
          expect(resource["deployment.environment"], field).toBe(ENVIRONMENT);
          expect(resource.team, field).toBe(TEAM);
        }
      }
    },
    COLLECTOR_TEST_TIMEOUT_MS,
  );

  it(
    "names the instance and the environment in an exception",
    async ({ signal }) => {
      const id = await instanceId();
      const requestId = "telemetry-identity-faulted";
      await faulted(server!, requestId);

      const exception = await exceptionOf(requestId, signal);
      expect(exception.properties["service.instance.id"]).toBe(id);
      expect(exception.properties["deployment.environment"]).toBe(ENVIRONMENT);
      expect(exception.properties["service.name"]).toBe(SERVICE);
    },
    COLLECTOR_TEST_TIMEOUT_MS,
  );

  it(
    "names its version on every log record, span and exception, unless the operator names one",
    async ({ signal }) => {
      const { instance_id: id, version } = await described();
      const requestId = "telemetry-identity-version";
      await faulted(server!, requestId);
      expect(
        (await exceptionOf(requestId, signal)).properties["service.version"],
      ).toBe(version);
      const own = await until("this server's exports", signal, () => {
        const found = resourcesFrom(id);
        return found.some(({ field }) => field === "resourceSpans") &&
          found.some(({ field }) => field === "resourceLogs")
          ? found
          : undefined;
      });
      for (const { field, resource } of own) {
        expect(resource["service.version"], field).toBe(version);
      }

      const named = await bootFreshServer("telemetry-identity-version", {
        ...reporting(),
        MARFA_OTEL_RESOURCE_ATTRIBUTES: "service.version=9.8.7",
      });
      try {
        const namedId = (await described(named)).instance_id;
        const namedRequest = "telemetry-identity-named-version";
        await faulted(named, namedRequest);
        expect(
          (await exceptionOf(namedRequest, signal)).properties[
            "service.version"
          ],
        ).toBe("9.8.7");
        const theirs = await until("the named server's exports", signal, () => {
          const found = resourcesFrom(namedId);
          return found.some(({ field }) => field === "resourceSpans") &&
            found.some(({ field }) => field === "resourceLogs")
            ? found
            : undefined;
        });
        for (const { field, resource } of theirs) {
          expect(resource["service.version"], field).toBe("9.8.7");
        }
      } finally {
        await named.stop();
      }
    },
    COLLECTOR_TEST_TIMEOUT_MS + FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "names no environment of its own when the operator names none",
    async ({ signal }) => {
      // The witness: this fixture's own server names the environment it was
      // given, on what it exports and on the exception.
      const witness = "telemetry-identity-environment-witness";
      await faulted(server!, witness);
      expect(
        (await exceptionOf(witness, signal)).properties[
          "deployment.environment"
        ],
      ).toBe(ENVIRONMENT);

      const unnamed = await bootFreshServer("telemetry-identity-unnamed", {
        ...reporting(),
        MARFA_OTEL_RESOURCE_ATTRIBUTES: "",
      });
      try {
        const id = (await described(unnamed)).instance_id;
        const requestId = "telemetry-identity-unnamed";
        await faulted(unnamed, requestId);
        const exception = await exceptionOf(requestId, signal);
        expect(exception.properties).not.toHaveProperty(
          "deployment.environment",
        );
        expect(exception.properties).not.toHaveProperty(
          "deployment.environment.name",
        );
        const exported = await until(
          "the unnamed server's exports",
          signal,
          () => {
            const found = resourcesFrom(id);
            return found.some(({ field }) => field === "resourceSpans") &&
              found.some(({ field }) => field === "resourceLogs")
              ? found
              : undefined;
          },
        );
        for (const { field, resource } of exported) {
          expect(resource, field).not.toHaveProperty("deployment.environment");
          expect(resource, field).not.toHaveProperty(
            "deployment.environment.name",
          );
        }
      } finally {
        await unnamed.stop();
      }
    },
    COLLECTOR_TEST_TIMEOUT_MS + FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "exports no log record of a health check or a quick read that went well, and does of a failed read and a write",
    async ({ signal }) => {
      const ask = (
        path: string,
        requestId: string,
        init: RequestInit = {},
      ): Promise<Response> =>
        fetch(`${server!.apiUrl}${path}`, {
          ...init,
          headers: {
            Authorization: `Bearer ${server!.workingKey}`,
            "Content-Type": "application/json",
            "X-Request-ID": requestId,
          },
        });
      const quiet = ["quiet-health", "quiet-list", "quiet-head"];
      expect((await ask("/health", quiet[0]!)).status).toBe(200);
      expect((await ask("/items?limit=1", quiet[1]!)).status).toBe(200);
      expect(
        (await ask("/items?limit=1", quiet[2]!, { method: "HEAD" })).status,
      ).toBe(200);
      // The witnesses, sent after: a read that failed and a write.
      const failed = await ask("/items/no-such-item", "loud-missing");
      expect(failed.ok, String(failed.status)).toBe(false);
      const write = await ask("/items", "loud-write", {
        method: "POST",
        body: JSON.stringify({
          type: "core.note",
          properties: { body: "telemetry identity" },
        }),
      });
      expect(write.status).toBe(201);

      await until("the witnesses' log records", signal, () =>
        ["loud-missing", "loud-write"].every((id) =>
          loggedRequestIds().includes(id),
        )
          ? true
          : undefined,
      );
      const logged = loggedRequestIds();
      for (const id of quiet) expect(logged, id).not.toContain(id);

      const output = await server!.output();
      for (const id of [...quiet, "loud-missing", "loud-write"]) {
        expect(output, id).toContain(`"request_id":"${id}"`);
      }
    },
    COLLECTOR_TEST_TIMEOUT_MS,
  );
});
