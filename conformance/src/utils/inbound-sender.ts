import { request as httpRequest, type ClientRequest } from "node:http";

export interface RawAnswer {
  status: number;
  headers: Record<string, string | string[] | undefined>;
  body: string;
}

function answerOf(
  res: import("node:http").IncomingMessage,
  done: (answer: RawAnswer) => void,
): void {
  const chunks: Buffer[] = [];
  res.on("data", (chunk: Buffer) => chunks.push(chunk));
  res.on("end", () =>
    done({
      status: res.statusCode ?? 0,
      headers: res.headers,
      body: Buffer.concat(chunks).toString("utf8"),
    }),
  );
}

function target(base: string, path: string) {
  const url = new URL(path, base);
  return {
    hostname: url.hostname,
    port: url.port,
    path: `${url.pathname}${url.search}`,
    host: url.host,
  };
}

/** A sender's request, written by hand: headers go out in the order and case given, repeats kept, and no credential is added. */
export function send(
  base: string,
  path: string,
  body: Buffer | string,
  headers: string[] = [],
): Promise<RawAnswer> {
  const to = target(base, path);
  const bytes = typeof body === "string" ? Buffer.from(body) : body;
  const names = (name: string) =>
    headers.some(
      (header, index) => index % 2 === 0 && header.toLowerCase() === name,
    );
  const named = names("content-length");
  return new Promise((resolve, reject) => {
    const req = httpRequest(
      {
        method: "POST",
        hostname: to.hostname,
        port: to.port,
        path: to.path,
        headers: [
          ...(names("host") ? [] : ["Host", to.host]),
          ...headers,
          ...(named ? [] : ["Content-Length", String(bytes.length)]),
        ],
      },
      (res) => answerOf(res, resolve),
    );
    req.on("error", reject);
    req.end(bytes);
  });
}

export function sendChunked(
  base: string,
  path: string,
  chunks: Buffer[],
): Promise<RawAnswer> {
  const to = target(base, path);
  return new Promise((resolve, reject) => {
    const req = httpRequest(
      {
        method: "POST",
        hostname: to.hostname,
        port: to.port,
        path: to.path,
        headers: ["Host", to.host, "Transfer-Encoding", "chunked"],
      },
      (res) => answerOf(res, resolve),
    );
    req.on("error", reject);
    for (const chunk of chunks) req.write(chunk);
    req.end();
  });
}

export interface OpenBody {
  answer: Promise<RawAnswer>;
  finish(rest: Buffer | string): void;
  abandon(): void;
}

export function openBody(
  base: string,
  path: string,
  declared: number,
  first: Buffer | string,
): OpenBody {
  const to = target(base, path);
  let request: ClientRequest | undefined;
  const answer = new Promise<RawAnswer>((resolve, reject) => {
    request = httpRequest(
      {
        method: "POST",
        hostname: to.hostname,
        port: to.port,
        path: to.path,
        headers: ["Host", to.host, "Content-Length", String(declared)],
      },
      (res) => answerOf(res, resolve),
    );
    request.on("error", (error) => {
      if ((error as NodeJS.ErrnoException).code === "ECONNRESET") {
        resolve({ status: 0, headers: {}, body: "" });
      } else {
        reject(error);
      }
    });
    request.flushHeaders();
    if (first.length > 0) request.write(first);
  });
  return {
    answer,
    finish(rest) {
      request?.end(rest);
    },
    abandon() {
      request?.destroy();
    },
  };
}

export async function answerToUnfinished(
  base: string,
  path: string,
  declared: number,
  first: Buffer | string = "",
): Promise<RawAnswer> {
  const open = openBody(base, path, declared, first);
  try {
    return await open.answer;
  } finally {
    open.abandon();
  }
}

export function codeOf(answer: RawAnswer): string | undefined {
  return (JSON.parse(answer.body) as { error?: { code?: string } }).error?.code;
}

export function idOf(answer: RawAnswer): string {
  if (answer.status !== 202) {
    throw new Error(`a receipt answered ${String(answer.status)}`);
  }
  return (JSON.parse(answer.body) as { id: string }).id;
}

interface Faultable {
  apiUrl: string;
  setFault(spec: string): Promise<void>;
  clearFault(name?: string): Promise<void>;
  waitForHold(name: string, signal: AbortSignal): Promise<void>;
}

export async function openCounted(
  server: Faultable,
  path: string,
  declared: number,
  first: Buffer | string,
  signal: AbortSignal,
): Promise<OpenBody> {
  await server.setFault("hold:inbound-reserved=1");
  const body = openBody(server.apiUrl, path, declared, first);
  const refused = body.answer.then((answer) => {
    throw new Error(
      `the body was answered ${String(answer.status)} before its bytes were counted`,
    );
  });
  const raced = new AbortController();
  try {
    await Promise.race([
      server.waitForHold(
        "hold:inbound-reserved",
        AbortSignal.any([signal, raced.signal]),
      ),
      refused,
    ]);
  } finally {
    raced.abort();
    refused.catch(() => undefined);
    await server.clearFault("hold:inbound-reserved");
  }
  return body;
}
