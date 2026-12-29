import { randomUUID } from "node:crypto";
import { createServer } from "node:https";
import type { FreshServer } from "./fresh-server.js";
import { selfSigned } from "./self-signed.js";

const PUBLIC_ADDRESS = "93.184.216.34";

export interface ClientDocuments {
  /** Serves `members` as a new client ID metadata document, and returns its client ID. */
  publish(members: Record<string, unknown>): string;
  /** Serves `members` in place of the document at `clientId`. */
  replace(clientId: string, members: Record<string, unknown>): void;
  close(): Promise<void>;
}

/**
 * Serves client ID metadata documents over HTTPS at `host`, which the server
 * resolves to a public address and reaches on loopback, trusting the
 * certificate made here.
 */
export async function serveClientDocuments(
  server: Pick<FreshServer, "setFault">,
  host: string,
): Promise<ClientDocuments> {
  const certified = selfSigned(host);
  const documents = new Map<string, string>();
  const published = createServer(certified, (request, response) => {
    const body = documents.get(request.url ?? "");
    response.writeHead(body === undefined ? 404 : 200, {
      "content-type": "application/json",
    });
    response.end(body ?? "{}");
  });
  await new Promise<void>((resolve) => {
    published.listen(0, "127.0.0.1", resolve);
  });
  const port = (published.address() as { port: number }).port;
  await server.setFault(`resolve:${host}=${PUBLIC_ADDRESS}>127.0.0.1`);
  await server.setFault(`trust:${host}=${certified.cert}`);
  const write = (clientId: string, members: Record<string, unknown>) => {
    documents.set(
      new URL(clientId).pathname,
      JSON.stringify({ client_id: clientId, ...members }),
    );
  };
  return {
    publish(members) {
      const clientId = `https://${host}:${String(port)}/clients/${randomUUID()}.json`;
      write(clientId, members);
      return clientId;
    },
    replace: write,
    close: () =>
      new Promise<void>((resolve) => {
        published.close(() => {
          resolve();
        });
        published.closeAllConnections();
      }),
  };
}
