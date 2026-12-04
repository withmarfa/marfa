import { createHmac } from "node:crypto";
import { createServer, type Server } from "node:http";
import { expect } from "vitest";
import { pollUntil } from "./wait.js";

export interface Received {
  at: number;
  method: string;
  path: string;
  headers: Record<string, string | string[] | undefined>;
  body: string;
}

export interface Receiver {
  url: string;
  hookUrl: (label: string) => string;
  received: Received[];
  waitFor: (
    matches: (r: Received) => boolean,
    signal: AbortSignal,
  ) => Promise<Received>;
  close: () => Promise<void>;
}

export type ReceiverStatus = number | ((received: Received) => number);

export async function startReceiver(
  options: {
    status?: ReceiverStatus;
    now?: () => number;
    headers?: (received: Received) => Record<string, string>;
  } = {},
): Promise<Receiver> {
  const received: Received[] = [];
  const server: Server = createServer((req, res) => {
    let body = "";
    req.on("data", (chunk: Buffer) => {
      body += chunk.toString("utf8");
    });
    req.on("end", () => {
      const arrived: Received = {
        at: (options.now ?? Date.now)(),
        method: req.method ?? "",
        path: req.url ?? "",
        headers: req.headers,
        body,
      };
      received.push(arrived);
      const status = options.status ?? 200;
      res.writeHead(
        typeof status === "function" ? status(arrived) : status,
        options.headers?.(arrived),
      );
      res.end("ok");
    });
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  if (typeof address !== "object" || address === null) {
    throw new Error("the receiver did not bind to a port");
  }
  const url = `http://127.0.0.1:${String(address.port)}/hook`;
  return {
    url,
    hookUrl: (label) => `${url}/${label}`,
    received,
    waitFor: (matches, signal) =>
      pollUntil(
        () => {
          const arrived = received
            .map((r) => `${r.path} ${r.body.slice(0, 120)}`)
            .join("\n  ");
          return (
            `a delivery that matches; ${String(received.length)} arrived` +
            (arrived ? `:\n  ${arrived}` : "")
          );
        },
        () => received.find(matches),
        signal,
        50,
      ),
    close: () => new Promise<void>((resolve) => server.close(() => resolve())),
  };
}

export function expectSignedBy(delivery: Received, secret: string): void {
  const signature = String(delivery.headers["x-marfa-signature"]);
  const match = /^t=(\d+),v1=([0-9a-f]{64})$/.exec(signature);
  expect(match).not.toBeNull();
  const [, t, v1] = match as RegExpExecArray;
  const expected = createHmac("sha256", secret)
    .update(`${t}.${delivery.body}`)
    .digest("hex");
  expect(v1).toBe(expected);
}
