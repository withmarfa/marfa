import {
  openEventStream,
  parseSse,
  type EventStream,
  type OpenEventStreamOptions,
  type SseEvent,
} from "./sse.js";

export interface StreamTap {
  readonly events: SseEvent[];
  readonly status: number;
  readonly closed: boolean;
  until(
    done: (events: SseEvent[]) => boolean,
    waitingFor: string,
    timeoutMs?: number,
  ): Promise<SseEvent[]>;
  untilClosed(timeoutMs?: number): Promise<void>;
  close(): Promise<void>;
}

const DEFAULT_WAIT_MS = 30_000;

function names(events: SseEvent[]): string {
  return events.length === 0
    ? "no frames"
    : events.map((event) => event.event).join(", ");
}

export async function tapStream(
  apiUrl: string,
  apiKey: string,
  options: OpenEventStreamOptions = {},
): Promise<StreamTap> {
  const stream: EventStream = await openEventStream(apiUrl, apiKey, {
    connectTimeoutMs: DEFAULT_WAIT_MS,
    ...options,
  });
  const events: SseEvent[] = [];
  const state = { closed: false };
  const listeners = new Set<() => void>();
  const wake = () => {
    for (const listener of [...listeners]) listener();
  };

  void (async () => {
    const body = stream.response.body;
    if (!body) {
      state.closed = true;
      wake();
      return;
    }
    const reader = body.getReader();
    const decoder = new TextDecoder();
    let pending = "";
    try {
      for (;;) {
        const { done, value } = await reader.read();
        if (value) {
          pending += decoder.decode(value, { stream: true });
          const end = pending.lastIndexOf("\n\n");
          if (end >= 0) {
            events.push(...parseSse(pending.slice(0, end + 2)));
            pending = pending.slice(end + 2);
            wake();
          }
        }
        if (done) break;
      }
    } catch {
    } finally {
      state.closed = true;
      wake();
    }
  })();

  const waitUntil = (
    ready: () => boolean,
    describeWait: string,
    timeoutMs: number,
  ): Promise<void> =>
    new Promise((resolve, reject) => {
      let timer: ReturnType<typeof setTimeout> | undefined;
      const check = () => {
        if (ready()) {
          finish();
          resolve();
        } else if (state.closed) {
          finish();
          reject(
            new Error(
              `the stream closed before ${describeWait}; it carried ${names(events)}`,
            ),
          );
        }
      };
      const finish = () => {
        listeners.delete(check);
        if (timer !== undefined) clearTimeout(timer);
      };
      timer = setTimeout(() => {
        finish();
        reject(
          new Error(
            `timed out after ${String(timeoutMs)}ms waiting for ${describeWait}; the stream carried ${names(events)}`,
          ),
        );
      }, timeoutMs);
      listeners.add(check);
      check();
    });

  return {
    events,
    status: stream.response.status,
    get closed() {
      return state.closed;
    },
    async until(done, waitingFor, timeoutMs = DEFAULT_WAIT_MS) {
      await waitUntil(() => done(events), waitingFor, timeoutMs);
      return events;
    },
    async untilClosed(timeoutMs = DEFAULT_WAIT_MS) {
      await waitUntil(() => state.closed, "the stream to close", timeoutMs);
    },
    close: () => stream.close(),
  };
}

export const itemIdOf = (event: SseEvent): string | undefined =>
  (event.data as { item?: { id?: string } }).item?.id;

export const announces =
  (id: string) =>
  (event: SseEvent): boolean =>
    itemIdOf(event) === id;

export async function streamHead(
  apiUrl: string,
  apiKey: string,
): Promise<string> {
  const tap = await tapStream(apiUrl, apiKey);
  try {
    const events = await tap.until(
      (seen) => seen.some((event) => event.event === "stream_cursor"),
      "the frame announcing the stream's position",
    );
    return (
      events.find((event) => event.event === "stream_cursor")!.data as {
        cursor: string;
      }
    ).cursor;
  } finally {
    await tap.close();
  }
}
