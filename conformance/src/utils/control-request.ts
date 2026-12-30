import {
  Agent,
  fetch as undiciFetch,
  type RequestInit as UndiciInit,
} from "undici";
import { request } from "node:http";

export function controlRequest(
  socketPath: string,
  path: string,
  init: {
    method?: string;
    body?: unknown;
    headers?: Record<string, string>;
  } = {},
): Promise<{ status: number; body: Record<string, unknown> }> {
  return new Promise((resolve, reject) => {
    const raw = init.body instanceof Uint8Array;
    const body: string | Uint8Array | undefined =
      init.body === undefined
        ? undefined
        : init.body instanceof Uint8Array
          ? init.body
          : JSON.stringify(init.body);
    const req = request(
      {
        socketPath,
        path,
        method: init.method ?? "GET",
        headers: {
          ...init.headers,
          ...(body === undefined
            ? {}
            : {
                "content-type": raw
                  ? "application/octet-stream"
                  : "application/json",
                "content-length": Buffer.byteLength(body),
              }),
        },
      },
      (res) => {
        let text = "";
        res.setEncoding("utf8");
        res.on("data", (part: string) => {
          text += part;
        });
        res.on("end", () => {
          try {
            resolve({
              status: res.statusCode ?? 0,
              body: JSON.parse(text) as Record<string, unknown>,
            });
          } catch {
            reject(
              new Error(
                `Local control answered invalid JSON (${res.statusCode})`,
              ),
            );
          }
        });
        res.on("error", reject);
      },
    );
    req.setTimeout(30_000, () =>
      req.destroy(new Error("Local control request timed out")),
    );
    req.on("error", reject);
    req.end(body);
  });
}

const agents = new Map<string, Agent>();

export function localFetch(
  socketPath: string,
  url: string,
  init: RequestInit = {},
): Promise<Response> {
  let agent = agents.get(socketPath);
  if (agent === undefined) {
    agent = new Agent({ connect: { socketPath } });
    agents.set(socketPath, agent);
  }
  // An `Agent` works only with the `fetch` of its own `undici` major, and Node's built-in one is whichever Node bundles.
  return undiciFetch(url, {
    ...(init as UndiciInit),
    dispatcher: agent,
  }) as unknown as Promise<Response>;
}
