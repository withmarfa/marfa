import { createServer, type Server } from "node:http";
import type { AddressInfo } from "node:net";
import { Readable } from "node:stream";

export interface SentCreate {
  body: string;
  replayed: boolean;
  code: string | null;
}

/** What becomes of one request: `lose` drops the answer once the server has taken it, and `drop` the request itself. */
export type Fate = "pass" | "lose" | "drop";

export interface CreateProxy {
  url: string;
  /** Each create the server was sent, in order. */
  sent: SentCreate[];
  stop: () => Promise<void>;
}

/** A way to `target` that asks `fateOf` about each create of one item, `fateOfEdit` about each edit of one, and `fateOfRead` about each read of one, before it passes it on. */
export async function createProxy(
  target: string,
  fateOf: (body: Record<string, unknown>) => Fate | Promise<Fate>,
  fateOfEdit: () => Fate = () => "pass",
  fateOfRead: () => Fate = () => "pass",
): Promise<CreateProxy> {
  const sent: SentCreate[] = [];
  const listener: Server = createServer((request, response) => {
    void (async () => {
      const chunks: Buffer[] = [];
      for await (const chunk of request) chunks.push(Buffer.from(chunk));
      const body = Buffer.concat(chunks);
      const path = request.url ?? "/";
      const create = request.method === "POST" && path === "/items";
      const fate = create
        ? await fateOf(JSON.parse(body.toString()) as Record<string, unknown>)
        : request.method === "PATCH"
          ? fateOfEdit()
          : request.method === "GET" && /^\/items\/[^/?]+(\?|$)/.test(path)
            ? fateOfRead()
            : "pass";
      if (fate === "drop") {
        request.socket.destroy();
        return;
      }
      const headers = new Headers();
      for (const [name, held] of Object.entries(request.headers))
        if (
          held !== undefined &&
          !["host", "connection", "content-length"].includes(name)
        )
          headers.set(name, Array.isArray(held) ? held.join(", ") : held);
      const upstream = await fetch(`${target}${path}`, {
        method: request.method,
        headers,
        ...(body.length === 0 ? {} : { body }),
        redirect: "manual",
      });
      if (create)
        sent.push({
          body: body.toString(),
          replayed: upstream.headers.get("idempotency-replayed") === "true",
          code: upstream.headers.get("x-error-code"),
        });
      if (fate === "lose") {
        await upstream.arrayBuffer();
        request.socket.destroy();
        return;
      }
      const returned: Record<string, string> = {};
      upstream.headers.forEach((kept, name) => {
        if (
          !["content-length", "content-encoding", "transfer-encoding"].includes(
            name,
          )
        )
          returned[name] = kept;
      });
      response.writeHead(upstream.status, returned);
      if (upstream.body === null) {
        response.end();
        return;
      }
      const stream = Readable.fromWeb(upstream.body as never);
      stream.on("error", () => response.destroy());
      response.on("close", () => stream.destroy());
      stream.pipe(response);
    })().catch(() => response.destroy());
  });
  await new Promise<void>((resolve) =>
    listener.listen(0, "127.0.0.1", resolve),
  );
  const { port } = listener.address() as AddressInfo;
  return {
    url: `http://127.0.0.1:${String(port)}`,
    sent,
    stop: async () => {
      listener.closeAllConnections();
      await new Promise<void>((resolve) => listener.close(() => resolve()));
    },
  };
}
