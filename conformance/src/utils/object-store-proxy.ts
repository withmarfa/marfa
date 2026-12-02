import { createServer, request, type IncomingMessage } from "node:http";
import type { AddressInfo } from "node:net";
import { onCleanup } from "./temp-folder.js";

/** What a failed read is answered with: an S3 error, or nothing at all. */
export type ReadFault = { status: number; code: string } | "silent";

/**
 * A pass-through in front of the run's object store that can fail chosen reads, and
 * answer for chosen objects as a store that moved them to another storage class does,
 * until they are written again.
 * It keeps the `Host` it was sent, so the store checks each signature as sent.
 */
export interface ObjectStoreProxy {
  endpoint: string;
  /** From now, a `GET` of an object whose path ends with one of `keys` is answered with `fault`. */
  failReads(keys: string[], fault: ReadFault): void;
  /** From now, a `HEAD` of an object whose path ends with one of `keys` is answered with `fault`. */
  failHeads(keys: string[], fault: ReadFault): void;
  /** From now, a listing and a `HEAD` name the object whose key ends with `key` in the storage class `named`. */
  storageClass(key: string, named: string): void;
  /** From now, a `HEAD` of the object whose path ends with `key` answers the archive tier `tier`. */
  archiveTier(key: string, tier: string): void;
  /**
   * From now, the object whose path ends with `key` is read again as a store reads one it restored
   * from an archive: it keeps its class and a `HEAD` answers `x-amz-restore`.
   */
  restoreFromArchive(key: string): void;
  /** Every request reaches the store again, answered as the store answers it. */
  pass(): void;
  /** Each request taken, as its method and path without the query. */
  requests(): { method: string; path: string; failed: boolean }[];
  close(): Promise<void>;
}

export async function objectStoreProxy(
  store: string,
): Promise<ObjectStoreProxy> {
  const target = new URL(store);
  type Failing = { keys: string[]; fault: ReadFault };
  let failing: Failing | undefined;
  let failingHeads: Failing | undefined;
  const classes = new Map<string, string>();
  const tiers = new Map<string, string>();
  const restores = new Set<string>();
  const matched = <T>(held: Map<string, T>, path: string) =>
    [...held].find(([key]) => path.endsWith(key))?.[1];
  const taken: { method: string; path: string; failed: boolean }[] = [];

  const server = createServer((incoming: IncomingMessage, answer) => {
    const method = incoming.method ?? "GET";
    const url = new URL(incoming.url ?? "/", "http://store");
    const path = decodeURIComponent(url.pathname);
    const set =
      method === "GET" ? failing : method === "HEAD" ? failingHeads : undefined;
    const fault = set?.keys.some(
      (key) =>
        path.endsWith(key) && ![...restores].some((r) => path.endsWith(r)),
    )
      ? set.fault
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
        const status = found.statusCode ?? 502;
        const listing = url.searchParams.get("list-type") === "2";
        if (listing && status === 200 && classes.size > 0) {
          const chunks: Buffer[] = [];
          found.on("data", (chunk: Buffer) => chunks.push(chunk));
          found.on("end", () => {
            const body = Buffer.from(
              classed(Buffer.concat(chunks).toString("utf8"), (key) =>
                matched(classes, key),
              ),
            );
            const headers = { ...found.headers };
            delete headers["transfer-encoding"];
            headers["content-length"] = String(body.length);
            answer.writeHead(status, headers);
            answer.end(body);
          });
          return;
        }
        const written =
          (method === "PUT" && !url.searchParams.has("uploadId")) ||
          (method === "POST" && url.searchParams.has("uploadId"));
        if (written && status === 200) {
          for (const held of [classes, tiers]) {
            for (const key of held.keys()) {
              if (path.endsWith(key)) held.delete(key);
            }
          }
        }
        const tier = method === "HEAD" ? matched(tiers, path) : undefined;
        const named = method === "HEAD" ? matched(classes, path) : undefined;
        answer.writeHead(status, {
          ...found.headers,
          ...(tier === undefined ? {} : { "x-amz-archive-status": tier }),
          ...(method === "HEAD" && [...restores].some((r) => path.endsWith(r))
            ? {
                "x-amz-restore":
                  'ongoing-request="false", expiry-date="Fri, 21 Dec 2040 00:00:00 GMT"',
              }
            : {}),
          ...(named === undefined || named === "STANDARD"
            ? {}
            : { "x-amz-storage-class": named }),
        });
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
    failHeads(keys, fault) {
      failingHeads = { keys, fault };
    },
    storageClass(key, named) {
      classes.set(key, named);
    },
    archiveTier(key, tier) {
      tiers.set(key, tier);
    },
    restoreFromArchive(key) {
      restores.add(key);
    },
    pass() {
      restores.clear();
      failing = undefined;
      failingHeads = undefined;
      classes.clear();
      tiers.clear();
    },
    requests: () => [...taken],
    close,
  };
}

/** A listing's XML with each object `named` answers a class for listed in it. */
function classed(
  listing: string,
  named: (key: string) => string | undefined,
): string {
  return listing.replace(/<Contents>[\s\S]*?<\/Contents>/g, (entry) => {
    const key = /<Key>([\s\S]*?)<\/Key>/.exec(entry)?.[1] ?? "";
    const storageClass = named(key);
    if (storageClass === undefined) return entry;
    return entry
      .replace(/<StorageClass>[\s\S]*?<\/StorageClass>/, "")
      .replace(
        "</Contents>",
        `<StorageClass>${storageClass}</StorageClass></Contents>`,
      );
  });
}
