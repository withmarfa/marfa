import { randomUUID } from "node:crypto";
import { expect } from "vitest";
import type { EventStream } from "./sse.js";
import { collectUntil, type CollectResult } from "./stream.js";
import { announces } from "./stream-tap.js";

/** Writes a note after the thing under test, and answers its id. */
export async function writeSentinel(
  apiUrl: string,
  key: string,
): Promise<string> {
  const response = await fetch(`${apiUrl}/items`, {
    method: "POST",
    headers: {
      authorization: `Bearer ${key}`,
      "content-type": "application/json",
    },
    body: JSON.stringify({
      type: "core.note",
      properties: { title: `sentinel ${randomUUID()}` },
    }),
  });
  expect(response.status).toBe(201);
  return ((await response.json()) as { item: { id: string } }).item.id;
}

/** Reads a stream up to the sentinel's own frame, so what the frames lack by then is absent. */
export function collectToSentinel(
  stream: EventStream,
  id: string,
  signal: AbortSignal,
): Promise<CollectResult> {
  return collectUntil(
    stream,
    (events) =>
      events.some(
        (event) => event.event === "item.created" && announces(id)(event),
      ),
    "the sentinel note",
    signal,
  );
}
