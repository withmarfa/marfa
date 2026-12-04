import { afterAll, beforeAll, describe, expect, it } from "vitest";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { tapStream } from "../../utils/stream-tap.js";

// A server of its own for each case, because the stop ends it: the server releases its faults as the stop starts, so a request held at the door is let through only after it has begun.
let plain: FreshServer;
let copy: FreshServer;

beforeAll(async () => {
  plain = await bootFreshServer("stream-late-stop");
  copy = await bootFreshServer("stream-late-stop-copy");
}, 2 * FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await Promise.all([plain.stop(), copy.stop()]);
}, 2 * FRESH_SERVER_TIMEOUT_MS);

async function answerAfterStop(
  server: FreshServer,
  query: Array<[string, string]>,
  signal: AbortSignal,
): Promise<void> {
  await server.setFault("hold:stream-open");
  const opening = tapStream(server.apiUrl, server.workingKey, { query });
  await server.waitForHold("hold:stream-open", signal);

  server.signal("SIGTERM");
  const tap = await opening;
  await tap.untilClosed();
  expect(tap.status).toBe(200);

  const frames = tap.events.filter(
    (event) => event.event === "stream_incomplete",
  );
  expect(frames).toHaveLength(1);
  expect(frames[0]!.data).toEqual({
    event_type: "stream_incomplete",
    reason: "server_stopping",
    cursor: null,
  });
  expect(frames[0]!.id).toBeUndefined();
  expect(
    tap.events.some((event) => event.event === "stream_live"),
    "a stream opened after the stop began went live",
  ).toBe(false);
  expect(await server.exit()).toMatchObject({ code: 0, signal: null });
  await tap.close();
}

describe("an event stream opened after the stop has begun", () => {
  it(
    "is answered with stream_incomplete and server_stopping, and closed",
    ({ signal }) => answerAfterStop(plain, [], signal),
    FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "is answered the same way when it is a copy stream",
    ({ signal }) =>
      answerAfterStop(
        copy,
        [
          ["edges", "all"],
          ["copy", "true"],
        ],
        signal,
      ),
    FRESH_SERVER_TIMEOUT_MS,
  );
});
