import { Agent, fetch as undiciFetch } from "undici";

export interface EventStream {
  response: Response;
  close(): Promise<void>;
}

export interface OpenEventStreamOptions {
  socketPath?: string;
  lastEventId?: string;
  reach?: string;
  headers?: Array<[string, string]>;
  connectTimeoutMs?: number;
  query?: Array<[string, string]>;
}

/** A pool of its own with HTTP/2 off, so a subscription never shares a session with other requests. */
export async function openEventStream(
  apiUrl: string,
  apiKey: string,
  options: OpenEventStreamOptions = {},
): Promise<EventStream> {
  const agent = new Agent({
    allowH2: false,
    connect: { timeout: 30_000, socketPath: options.socketPath },
  });
  const controller = new AbortController();
  const headers: Array<[string, string]> = [
    ["Authorization", `Bearer ${apiKey}`],
  ];
  if (options.lastEventId !== undefined) {
    headers.push(["Last-Event-ID", options.lastEventId]);
  }
  if (options.reach !== undefined) {
    headers.push(["X-Marfa-Reach", options.reach]);
  }
  headers.push(...(options.headers ?? []));
  const connectGuard =
    options.connectTimeoutMs === undefined
      ? undefined
      : setTimeout(() => controller.abort(), options.connectTimeoutMs);
  const search = new URLSearchParams();
  for (const [key, value] of options.query ?? []) search.append(key, value);
  const url = search.size
    ? `${apiUrl}/events?${search.toString()}`
    : `${apiUrl}/events`;
  let response: Response;
  try {
    response = (await undiciFetch(url, {
      headers,
      dispatcher: agent,
      signal: controller.signal,
    })) as unknown as Response;
  } catch (err) {
    await agent.close().catch(() => {});
    throw err;
  } finally {
    clearTimeout(connectGuard);
  }

  // Resolves at the response headers, before the server reads the log head: wait for the `stream_cursor` frame before writing.
  return {
    response,
    async close() {
      controller.abort();
      // destroy(), not close(): close() waits for in-flight requests to
      // settle, and the abort above may not have landed yet.
      await agent.destroy().catch(() => {});
    },
  };
}

export interface SseEvent {
  id?: string;
  event: string;
  data: unknown;
}

export function parseSse(raw: string): SseEvent[] {
  const events: SseEvent[] = [];
  for (const block of raw.split(/\n\n/)) {
    const lines = block.split("\n");
    const id = (lines.find((l) => l.startsWith("id:")) ?? "")
      .replace("id:", "")
      .trim();
    const event = (lines.find((l) => l.startsWith("event:")) ?? "")
      .replace("event:", "")
      .trim();
    const data = (lines.find((l) => l.startsWith("data:")) ?? "")
      .replace("data:", "")
      .trim();
    if (!event) continue;
    let parsed: unknown = data;
    try {
      parsed = JSON.parse(data);
    } catch {}
    const out: SseEvent = { event, data: parsed };
    if (id) out.id = id;
    events.push(out);
  }
  return events;
}
