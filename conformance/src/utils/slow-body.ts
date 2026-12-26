import { type IncomingHttpHeaders, request } from "node:http";

export type Door = { apiUrl: string } | { socketPath: string };

export interface SlowUpload {
  write(part: Uint8Array): Promise<void>;
  end(): void;
  answered: Promise<{
    status: number;
    headers: IncomingHttpHeaders;
    body: string;
  }>;
}

/** The body has no declared length, so the server cannot judge it before the last part. */
export function slowPost(
  door: Door,
  path: string,
  headers: Record<string, string>,
): SlowUpload {
  const target =
    "socketPath" in door
      ? { socketPath: door.socketPath, path }
      : { ...urlOptions(door.apiUrl), path };
  const req = request({
    ...target,
    method: "POST",
    agent: false,
    headers: { ...headers, "transfer-encoding": "chunked" },
  });
  const answered = new Promise<{
    status: number;
    headers: IncomingHttpHeaders;
    body: string;
  }>((resolve, reject) => {
    req.on("response", (response) => {
      let body = "";
      response.setEncoding("utf8");
      response.on("data", (text: string) => (body += text));
      response.once("error", reject);
      response.once("end", () => {
        resolve({
          status: response.statusCode ?? 0,
          headers: response.headers,
          body,
        });
        req.destroy();
      });
    });
    req.on("error", reject);
  });
  // A fixture that stops waiting for the answer must not leave it unhandled.
  answered.catch(() => undefined);
  return {
    write: (part) =>
      new Promise<void>((resolve, reject) => {
        req.write(part, (error) => {
          if (error) reject(error);
          else resolve();
        });
      }),
    end: () => {
      req.end();
    },
    answered,
  };
}

export interface HeldRequest {
  asked: Promise<boolean>;
  send(): void;
  breakOff(): void;
  answered: Promise<{
    status: number;
    headers: IncomingHttpHeaders;
    body: string;
  }>;
}

export function heldRequest(
  apiUrl: string,
  method: string,
  path: string,
  headers: Record<string, string>,
  body: string | Uint8Array,
): HeldRequest {
  const req = request({
    ...urlOptions(apiUrl),
    path,
    method,
    agent: false,
    headers: {
      ...headers,
      "content-length": String(Buffer.byteLength(body)),
      expect: "100-continue",
    },
  });
  let ask: (asked: boolean) => void = () => undefined;
  const asked = new Promise<boolean>((resolve) => (ask = resolve));
  req.on("continue", () => ask(true));
  const answered = new Promise<{
    status: number;
    headers: IncomingHttpHeaders;
    body: string;
  }>((resolve, reject) => {
    req.on("response", (response) => {
      ask(false);
      let text = "";
      response.setEncoding("utf8");
      response.on("data", (part: string) => (text += part));
      response.once("error", reject);
      response.once("end", () => {
        resolve({
          status: response.statusCode ?? 0,
          headers: response.headers,
          body: text,
        });
        req.destroy();
      });
    });
    req.on("error", reject);
  });
  answered.catch(() => undefined);
  req.flushHeaders();
  return {
    asked,
    send: () => req.end(body),
    breakOff: () => req.destroy(),
    answered,
  };
}

function urlOptions(apiUrl: string): { hostname: string; port: string } {
  const url = new URL(apiUrl);
  return { hostname: url.hostname, port: url.port };
}

export function inParts(body: Uint8Array, count: number): Uint8Array[] {
  const size = Math.ceil(body.length / count);
  return Array.from({ length: count }, (_, index) =>
    body.subarray(index * size, (index + 1) * size),
  ).filter((part) => part.length > 0);
}

export function pause(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}
