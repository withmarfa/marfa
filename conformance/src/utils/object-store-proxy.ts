import { createServer, request, type IncomingMessage } from "node:http";
import type { AddressInfo } from "node:net";
import { onCleanup } from "./temp-folder.js";

export type ReadFault = { status: number; code: string } | "silent";

export interface ObjectStoreProxy {
  endpoint: string;
  failReads(keys: string[], fault: ReadFault): void;
  failHeads(keys: string[], fault: ReadFault): void;
  storageClass(key: string, named: string): void;
  archiveTier(key: string, tier: string): void;
  restoreFromArchive(key: string): void;
  pass(): void;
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
