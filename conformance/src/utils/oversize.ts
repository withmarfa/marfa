import { request, type IncomingHttpHeaders } from "node:http";

/** Declaring the length and sending nothing leaves the server to answer on the header alone: a request whose whole body is sent usually gets reset before it reads the status. */
export function declareOversizeBody(
  url: string,
  options: {
    method: string;
    headers: Record<string, string>;
    bytes: number;
    socketPath?: string;
  },
): Promise<{ status: number; headers: IncomingHttpHeaders; body: string }> {
  return new Promise((resolve, reject) => {
    const req = request(
      url,
      {
        method: options.method,
        ...(options.socketPath === undefined
          ? {}
          : { socketPath: options.socketPath }),
        headers: {
          ...options.headers,
          "content-length": String(options.bytes),
          connection: "close",
        },
      },
      (res) => {
        let body = "";
        res.setEncoding("utf8").on("data", (chunk: string) => {
          body += chunk;
        });
        res.once("end", () => {
          resolve({
            status: res.statusCode ?? 0,
            headers: res.headers,
            body,
          });
        });
        res.once("error", reject);
      },
    );
    req.once("error", reject);
    req.flushHeaders();
  });
}
