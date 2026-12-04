import { afterAll, beforeAll, describe, expect, it } from "vitest";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { openEventStream } from "../../utils/sse.js";
import { pollUntil } from "../../utils/wait.js";

// A server of its own: the run's server leaves the cap off, and with it on every file that opens a stream would meet it.
let server: FreshServer | undefined;

const COPY_QUERY: Array<[string, string]> = [
  ["edges", "all"],
  ["copy", "true"],
];

beforeAll(async () => {
  server = await bootFreshServer("stream-capacity", {
    MARFA_EVENT_STREAM_MAX_VIEWERS: "1",
  });
}, 2 * FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server?.stop();
}, 2 * FRESH_SERVER_TIMEOUT_MS);

async function refusedStream(
  query: Array<[string, string]>,
): Promise<{ response: Response; body: unknown }> {
  const stream = await openEventStream(server!.apiUrl, server!.workingKey, {
    query,
    connectTimeoutMs: 30_000,
  });
  const body: unknown = await stream.response.json();
  await stream.close();
  return { response: stream.response, body };
}

// A client disconnect reaches the server asynchronously.
function admittedStream(
  signal: AbortSignal,
): Promise<Awaited<ReturnType<typeof openEventStream>>> {
  return pollUntil(
    "the server to admit a viewer after the last left",
    async () => {
      const stream = await openEventStream(server!.apiUrl, server!.workingKey, {
        connectTimeoutMs: 30_000,
      });
      if (stream.response.status === 200) return stream;
      const status = stream.response.status;
      const code = stream.response.headers.get("X-Error-Code");
      await stream.close();
      if (status !== 503 || code !== "stream_capacity_exhausted") {
        throw new Error(
          `a viewer was refused with ${status} ${code ?? "and no error code"}, not by the cap`,
        );
      }
      return undefined;
    },
    signal,
  );
}

describe("GET /events on an instance that caps its live viewers", () => {
  it("answers 503 stream_capacity_exhausted to the viewer past the cap, on either stream, and admits one again once a viewer leaves", async ({
    signal,
  }) => {
    const first = await admittedStream(signal);
    try {
      expect(first.response.status).toBe(200);
      expect(first.response.headers.get("Content-Type")).toContain(
        "text/event-stream",
      );

      for (const query of [[], COPY_QUERY]) {
        const { response, body } = await refusedStream(query);
        expect(response.status).toBe(503);
        expect(response.headers.get("X-Error-Code")).toBe(
          "stream_capacity_exhausted",
        );
        expect(body).toMatchObject({
          error: {
            code: "stream_capacity_exhausted",
            details: { reason: "viewer_cap" },
          },
        });
      }
    } finally {
      await first.close();
    }

    // The witness: the refusal was the cap and not the credential or the
    // door, because the same request is admitted when the viewer has left.
    const admitted = await admittedStream(signal);
    expect(admitted.response.status).toBe(200);
    await admitted.close();
  });
  it("answers the fault in a request ahead of 503, so a viewer past the cap learns of a fault it can fix", async ({
    signal,
  }) => {
    const first = await admittedStream(signal);
    try {
      expect(first.response.status).toBe(200);

      // The witness: a request with no fault is the one the cap refuses.
      const clean = await refusedStream([]);
      expect(clean.response.status).toBe(503);

      const faults: Array<{
        name: string;
        query: Array<[string, string]>;
        header?: Array<[string, string]>;
        credential: string | undefined;
        status: number;
        code: string;
      }> = [
        {
          name: "no credential",
          query: [],
          credential: undefined,
          status: 401,
          code: "unauthorized",
        },
        {
          name: "a credential that reads no type",
          query: [],
          credential: server!.managementKey,
          status: 403,
          code: "type_not_permitted",
        },
        {
          name: "an undeclared query key",
          query: [["typ", "core.note"]],
          credential: server!.workingKey,
          status: 400,
          code: "validation_error",
        },
        {
          name: "a wildcard type",
          query: [["type", "*"]],
          credential: server!.workingKey,
          status: 400,
          code: "validation_error",
        },
        {
          name: "an unregistered type",
          query: [["type", "core.nothing_registers_this"]],
          credential: server!.workingKey,
          status: 400,
          code: "unknown_type",
        },
        {
          name: "an unknown edges value",
          query: [["edges", "bogus"]],
          credential: server!.workingKey,
          status: 400,
          code: "validation_error",
        },
        {
          name: "a cursor that is not an event id",
          query: [],
          header: [["Last-Event-ID", "abc"]],
          credential: server!.workingKey,
          status: 400,
          code: "validation_error",
        },
      ];
      for (const fault of faults) {
        const headers = new Headers(fault.header);
        if (fault.credential !== undefined) {
          headers.set("Authorization", `Bearer ${fault.credential}`);
        }
        const response = await fetch(
          `${server!.apiUrl}/events?${new URLSearchParams(fault.query).toString()}`,
          { headers },
        );
        expect(response.status, fault.name).toBe(fault.status);
        const body = (await response.json()) as { error: { code: string } };
        expect(body.error.code, fault.name).toBe(fault.code);
      }
    } finally {
      await first.close();
    }
  });
});
