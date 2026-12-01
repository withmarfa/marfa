import { createServer, request, type IncomingMessage } from "node:http";
import type { AddressInfo } from "node:net";
import { onCleanup } from "./temp-folder.js";

/** What a failed read is answered with: an S3 error, or nothing at all. */
export type ReadFault = { status: number; code: string } | "silent";

/**
 * A pass-through in front of the run's object store that can fail chosen reads.
 * It keeps the `Host` it was sent, so the store checks each signature as sent.
 */
export interface ObjectStoreProxy {
  endpoint: string;
  /** From now, a `GET` of an object whose path ends with one of `keys` is answered with `fault`. */
  failReads(keys: string[], fault: ReadFault): void;
  /** Every request reaches the store again. */
  pass(): void;
  /** Each request taken, as its method and path without the query. */
  requests(): { method: string; path: string; failed: boolean }[];
  close(): Promise<void>;
}

export async function objectStoreProxy(
  store: string,
): Promise<ObjectStoreProxy> {
  const target = new URL(store);
  let failing: { keys: string[]; fault: ReadFault } | undefined;
  const taken: { method: string; path: string; failed: boolean }[] = [];

  const server = createServer((incoming: IncomingMessage, answer) => {
    const method = incoming.method ?? "GET";
    const path = decodeURIComponent(
      new URL(incoming.url ?? "/", "http://store").pathname,
    );
    const fault =
      method === "GET" && failing?.keys.some((key) => path.endsWith(key))
        ? failing.fault
        : undefined;
    taken.push({ method, path, failed: fault !== undefined });
    if (fault !== undefined) {
      incoming.resume();
      if (fault === "silent") return;
      answer.writeHead(fault.status, { "content-type": "application/xml" });
      answer.end(
        `<?xml version="1.0" encoding="UTF-8"?><Error><Code>${fault.code}</Code><Message>failed by the fixture</Message></Error>`,
      );
      return;
    }
    const onward = request(
      {
        host: target.hostname,
        port: target.port,
        method,
        path: incoming.url,
        headers: incoming.headers,
      },
      (found) => {
        answer.writeHead(found.statusCode ?? 502, found.headers);
        found.pipe(answer);
      },
    );
    onward.on("error", () => answer.destroy());
    incoming.pipe(onward);
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const close = () =>
    new Promise<void>((resolve) => {
      server.closeAllConnections();
      server.close(() => resolve());
    });
  onCleanup(() => {
    server.closeAllConnections();
    server.close();
  });

  const { port } = server.address() as AddressInfo;
  return {
    endpoint: `http://127.0.0.1:${port}`,
    failReads(keys, fault) {
      failing = { keys, fault };
    },
    pass() {
      failing = undefined;
    },
    requests: () => [...taken],
    close,
  };
}
