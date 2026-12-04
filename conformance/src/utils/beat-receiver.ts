import { createServer } from "node:http";
import { pollUntil } from "./wait.js";

export interface BeatReceiver {
  url: string;
  count(): number;
  more(more: number, what: string, signal: AbortSignal): Promise<void>;
  close(): Promise<void>;
}

export async function beatReceiver(): Promise<BeatReceiver> {
  let received = 0;
  const server = createServer((_request, response) => {
    received += 1;
    response.writeHead(204).end();
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  if (typeof address !== "object" || address === null) {
    throw new Error("the heartbeat receiver did not bind to a port");
  }
  return {
    url: `http://127.0.0.1:${String(address.port)}/beat`,
    count: () => received,
    async more(more, what, signal) {
      const target = received + more;
      await pollUntil(
        what,
        async () => (received >= target ? true : undefined),
        signal,
      );
    },
    close: () =>
      new Promise<void>((resolve) => {
        server.closeAllConnections();
        server.close(() => resolve());
      }),
  };
}
