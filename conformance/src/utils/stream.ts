import {
  openEventStream,
  parseSse,
  type EventStream,
  type OpenEventStreamOptions,
} from "./sse.js";
import type { SseEvent } from "./sse.js";

/** A server's new mutation event must be added here, or the announced-cursor probe reports `present` against a server that announces nothing: other files write to the same server, so a typed frame alone proves nothing. */
export const MUTATION_EVENT_NAMES = new Set([
  "item.created",
  "item.updated",
  "item.trashed",
  "item.purged",
  "item.restored",
  "item.state_changed",
  "edge.created",
  "edge.updated",
  "edge.deleted",
  "metadata.changed",
]);

export interface CollectResult {
  events: SseEvent[];
  raw: string;
}

const unread = new WeakMap<
  EventStream,
  { text: string; decoder: TextDecoder }
>();

export async function collectUntil(
  stream: EventStream,
  done: (events: SseEvent[]) => boolean,
  waitingFor: string,
  signal?: AbortSignal,
): Promise<CollectResult> {
  const body = stream.response.body;
  if (!body) {
    throw new Error(
      `event stream for "${waitingFor}" returned no body (status ${stream.response.status})`,
    );
  }
  const reader = body.getReader();
  const left = unread.get(stream);
  unread.delete(stream);
  const decoder = left?.decoder ?? new TextDecoder();
  const carried = left?.text ?? "";
  const chunks: string[] = carried ? [carried] : [];
  // Parsed as frames complete, not from the start on every chunk: a replay can carry megabytes.
  const events: SseEvent[] = [];
  let pending = carried;
  const carriedEnd = pending.lastIndexOf("\n\n");
  if (carriedEnd >= 0) {
    events.push(...parseSse(pending.slice(0, carriedEnd + 2)));
    pending = pending.slice(carriedEnd + 2);
  }
  const onAbort = () => void reader.cancel().catch(() => undefined);
  signal?.addEventListener("abort", onAbort, { once: true });
  if (signal?.aborted) onAbort();

  const finish = (): CollectResult => {
    unread.set(stream, { text: pending, decoder });
    return { events, raw: chunks.join("") };
  };

  try {
    if (carried && done(events)) return finish();
    for (;;) {
      const { done: finished, value } = await reader.read();
      if (value) {
        const text = decoder.decode(value, { stream: true });
        chunks.push(text);
        pending += text;
        const end = pending.lastIndexOf("\n\n");
        if (end >= 0) {
          events.push(...parseSse(pending.slice(0, end + 2)));
          pending = pending.slice(end + 2);
        }
      }
      if (done(events)) return finish();
      if (finished) {
        throw new Error(
          `event stream closed before ${waitingFor}; saw ${describe(events)}`,
        );
      }
    }
  } catch (err) {
    // Never swallow this: a stream that ends before the predicate is met is a diagnosis.
    const events = parseSse(chunks.join(""));
    if (signal?.aborted) {
      throw new Error(
        `timed out waiting for ${waitingFor}; saw ${describe(events)}`,
        { cause: err },
      );
    }
    throw err instanceof Error
      ? new Error(`${err.message} (while waiting for ${waitingFor})`, {
          cause: err,
        })
      : new Error(`event stream failed while waiting for ${waitingFor}`, {
          cause: err,
        });
  } finally {
    signal?.removeEventListener("abort", onAbort);
    reader.releaseLock();
  }
}

function describe(events: SseEvent[]): string {
  if (events.length === 0) return "no typed events";
  const counts = new Map<string, number>();
  for (const e of events) counts.set(e.event, (counts.get(e.event) ?? 0) + 1);
  return [...counts].map(([name, n]) => `${name} x${n}`).join(", ");
}

/** The frame is consumed; anything read past it stays for the next `collectUntil` on the same stream. */
export async function awaitStreamCursor(
  stream: EventStream,
  signal?: AbortSignal,
): Promise<string> {
  const body = stream.response.body;
  if (!body) {
    throw new Error(
      `event stream returned no body (status ${stream.response.status})`,
    );
  }
  const reader = body.getReader();
  const left = unread.get(stream);
  unread.delete(stream);
  const decoder = left?.decoder ?? new TextDecoder();
  let text = left?.text ?? "";
  const seen: SseEvent[] = [];
  const onAbort = () => void reader.cancel().catch(() => undefined);
  signal?.addEventListener("abort", onAbort, { once: true });
  if (signal?.aborted) onAbort();
  try {
    for (;;) {
      for (
        let end = text.indexOf("\n\n");
        end >= 0;
        end = text.indexOf("\n\n")
      ) {
        const frame = parseSse(text.slice(0, end + 2))[0];
        text = text.slice(end + 2);
        if (frame && frame.event !== "stream_cursor") seen.push(frame);
        if (frame?.event === "stream_cursor") {
          const cursor = (frame.data as { cursor?: unknown }).cursor;
          if (typeof cursor !== "string") {
            throw new Error(
              `stream_cursor carried no cursor: ${JSON.stringify(frame.data)}`,
            );
          }
          unread.set(stream, { text, decoder });
          return cursor;
        }
      }
      const { done, value } = await reader.read();
      if (value) text += decoder.decode(value, { stream: true });
      if (done) {
        throw new Error(
          `event stream closed before its stream_cursor; saw ${describe([...seen, ...parseSse(text)])}`,
        );
      }
    }
  } catch (err) {
    if (signal?.aborted) {
      throw new Error("timed out waiting for the stream's stream_cursor", {
        cause: err,
      });
    }
    throw err;
  } finally {
    signal?.removeEventListener("abort", onAbort);
    reader.releaseLock();
  }
}

/** `openEventStream` gives each stream a connection pool of its own, and an abandoned one keeps a socket open for the life of the process. */
export async function withStream<T>(
  apiUrl: string,
  apiKey: string,
  options: OpenEventStreamOptions,
  body: (stream: EventStream) => Promise<T>,
): Promise<T> {
  const stream = await openEventStream(apiUrl, apiKey, {
    connectTimeoutMs: 30_000,
    ...options,
  });
  try {
    return await body(stream);
  } finally {
    await stream.close();
  }
}

export interface StreamAtCursorOptions extends OpenEventStreamOptions {
  signal?: AbortSignal;
}

export async function withStreamAtCursor<T>(
  apiUrl: string,
  apiKey: string,
  { signal, ...options }: StreamAtCursorOptions,
  body: (stream: EventStream, cursor: string) => Promise<T>,
): Promise<T> {
  return withStream(apiUrl, apiKey, options, async (stream) =>
    body(stream, await awaitStreamCursor(stream, signal)),
  );
}

export async function baselineEventId(
  apiUrl: string,
  apiKey: string,
  signal?: AbortSignal,
): Promise<string> {
  return withStreamAtCursor(
    apiUrl,
    apiKey,
    { signal },
    async (_stream, cursor) => cursor,
  );
}
