import { createServer, type Server } from "node:http";
import { gunzipSync } from "node:zlib";
import { expect } from "vitest";

/** A post that arrived and is not answered. */
export interface HeldPost {
  path: string;
  text: string;
  /** The sender closed the connection, so it waits for no answer and may post again. */
  left: boolean;
}

export interface FaultSinks {
  env(): Record<string, string>;
  serverEnv(): Record<string, string>;
  readonly traces: Record<string, unknown>[];
  readonly logRecords: Record<string, unknown>[];
  readonly metrics: Record<string, unknown>[];
  readonly trackedErrors: Record<string, unknown>[];
  readonly elsewhere: Record<string, unknown>[];
  readonly trackedHeaders: Record<string, string | string[] | undefined>[];
  readonly exports: {
    signal: "traces" | "logs" | "metrics";
    headers: Record<string, string | string[] | undefined>;
    body: Record<string, unknown>;
  }[];
  sentLogRecords(): {
    body: unknown;
    attributes: Record<string, unknown>;
  }[];
  sentSpans(): {
    attributes: Record<string, unknown>;
    events: { name: string; attributes: Record<string, unknown> }[];
  }[];
  sentExceptions(): {
    event: string;
    uuid?: string;
    distinct_id?: string;
    timestamp?: string;
    options?: { process_person_profile?: boolean };
    properties: {
      [property: string]: unknown;
      request_id?: string;
      method?: string;
      path?: string;
      error_code?: string;
      $exception_list?: { type: string; value: string }[];
    };
  }[];
  /** Records what arrives and answers none of it until `release` is called. */
  withhold(): { posts(): HeldPost[]; release(): void };
  close(): Promise<void>;
}

export const COLLECTOR_TEST_TIMEOUT_MS = 75_000;

export const CAPTURE_V1 = "/i/v1/analytics/events";

type OtlpValue = {
  stringValue?: string;
  intValue?: number | string;
  doubleValue?: number;
  boolValue?: boolean;
  kvlistValue?: { values: OtlpAttribute[] };
  arrayValue?: { values: OtlpValue[] };
};
type OtlpAttribute = { key: string; value: OtlpValue };

function plain(value: OtlpValue): unknown {
  if (value.kvlistValue !== undefined)
    return attributesOf(value.kvlistValue.values);
  if (value.arrayValue !== undefined) return value.arrayValue.values.map(plain);
  return (
    value.stringValue ?? value.intValue ?? value.doubleValue ?? value.boolValue
  );
}

function attributesOf(
  list: OtlpAttribute[] | undefined,
): Record<string, unknown> {
  return Object.fromEntries((list ?? []).map((a) => [a.key, plain(a.value)]));
}

export async function startFaultSinks(): Promise<FaultSinks> {
  const traces: Record<string, unknown>[] = [];
  const logRecords: Record<string, unknown>[] = [];
  const metrics: Record<string, unknown>[] = [];
  const trackedErrors: Record<string, unknown>[] = [];
  const elsewhere: Record<string, unknown>[] = [];
  const trackedHeaders: FaultSinks["trackedHeaders"][number][] = [];
  let withheld: { post: HeldPost; answer: () => void }[] | undefined;
  const exports: FaultSinks["exports"][number][] = [];
  const receiver: Server = createServer((request, response) => {
    const chunks: Buffer[] = [];
    request.on("data", (chunk: Buffer) => chunks.push(chunk));
    request.on("end", () => {
      let text = "";
      try {
        let raw = Buffer.concat(chunks);
        if (request.headers["content-encoding"] === "gzip")
          raw = gunzipSync(raw);
        text = raw.toString("utf8");
        const parsed = JSON.parse(text) as Record<string, unknown>;
        const path = request.url ?? "";
        if (path.startsWith("/v1/traces")) {
          traces.push(parsed);
          exports.push({
            signal: "traces",
            headers: { ...request.headers },
            body: parsed,
          });
        } else if (path.startsWith("/v1/metrics")) {
          metrics.push(parsed);
          exports.push({
            signal: "metrics",
            headers: { ...request.headers },
            body: parsed,
          });
        } else if (path.startsWith("/v1/logs")) {
          logRecords.push(parsed);
          exports.push({
            signal: "logs",
            headers: { ...request.headers },
            body: parsed,
          });
        } else if (path.startsWith(CAPTURE_V1)) {
          trackedErrors.push(parsed);
          trackedHeaders.push({ ...request.headers });
        } else elsewhere.push(parsed);
      } finally {
        const answer = () =>
          response
            .writeHead(200, { "Content-Type": "application/json" })
            .end("{}");
        if (withheld) {
          const post = { path: request.url ?? "", text, left: false };
          response.once("close", () => (post.left = true));
          withheld.push({ post, answer });
        } else answer();
      }
    });
  });
  await new Promise<void>((resolve) =>
    receiver.listen(0, "127.0.0.1", resolve),
  );
  const address = receiver.address();
  if (typeof address !== "object" || address === null) {
    throw new Error("the receiver did not bind to a port");
  }
  const origin = `http://127.0.0.1:${String(address.port)}`;
  return {
    env: () => ({
      OTEL_SDK_DISABLED: "false",
      OTEL_EXPORTER_OTLP_ENDPOINT: origin,
      MARFA_POSTHOG_HOST: origin,
      MARFA_POSTHOG_PROJECT_TOKEN: "phc_conformance_fixture",
    }),
    serverEnv: () => ({
      MARFA_OTEL_EXPORTER_OTLP_ENDPOINT: origin,
      MARFA_POSTHOG_HOST: origin,
      MARFA_POSTHOG_PROJECT_TOKEN: "phc_conformance_fixture",
    }),
    traces,
    logRecords,
    metrics,
    trackedErrors,
    elsewhere,
    trackedHeaders,
    exports,
    sentLogRecords() {
      type Batch = {
        resourceLogs: {
          scopeLogs: {
            logRecords: { body: OtlpValue; attributes?: OtlpAttribute[] }[];
          }[];
        }[];
      };
      return (logRecords as unknown as Batch[]).flatMap((batch) =>
        batch.resourceLogs.flatMap((resource) =>
          resource.scopeLogs.flatMap((scope) =>
            scope.logRecords.map((record) => ({
              body: plain(record.body),
              attributes: attributesOf(record.attributes),
            })),
          ),
        ),
      );
    },
    sentSpans() {
      type Batch = {
        resourceSpans: {
          scopeSpans: {
            spans: {
              attributes?: OtlpAttribute[];
              events?: { name: string; attributes?: OtlpAttribute[] }[];
            }[];
          }[];
        }[];
      };
      return (traces as unknown as Batch[]).flatMap((batch) =>
        batch.resourceSpans.flatMap((resource) =>
          resource.scopeSpans.flatMap((scope) =>
            scope.spans.map((span) => ({
              attributes: attributesOf(span.attributes),
              events: (span.events ?? []).map((event) => ({
                name: event.name,
                attributes: attributesOf(event.attributes),
              })),
            })),
          ),
        ),
      );
    },
    sentExceptions() {
      type Event = ReturnType<FaultSinks["sentExceptions"]>[number];
      return (trackedErrors as unknown as { batch: Event[] }[])
        .flatMap((batch) => batch.batch)
        .filter((entry) => entry.event === "$exception");
    },
    withhold() {
      const held: NonNullable<typeof withheld> = [];
      withheld = held;
      return {
        posts: () => held.map(({ post }) => post),
        release: () => {
          withheld = undefined;
          for (const { answer } of held) answer();
        },
      };
    },
    async close() {
      await new Promise<void>((resolve) => {
        receiver.close(() => resolve());
        receiver.closeAllConnections();
      });
    },
  };
}

export function expectFixedFailure(
  reported: string,
  code: string,
  forbidden: readonly string[],
): void {
  expect(reported).toContain("Database operation failed");
  expect(reported).toContain(code);
  for (const text of forbidden) expect(reported).not.toContain(text);
}
