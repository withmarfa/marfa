import { connect, type Socket } from "node:net";
import { pollUntil } from "./wait.js";

/** Asks on a raw socket and waits for the answer to start; past what Node takes ahead, nothing is read until the caller reads. */
export function askRaw(
  apiUrl: string,
  path: string,
  key: string,
): Promise<Socket> {
  const { hostname, port, host } = new URL(apiUrl);
  return new Promise((resolve, reject) => {
    const socket = connect({ host: hostname, port: Number(port) });
    socket.once("error", reject);
    socket.once("readable", () => {
      socket.off("error", reject);
      resolve(socket);
    });
    socket.write(
      `GET ${path} HTTP/1.1\r\nHost: ${host}\r\n` +
        `Authorization: Bearer ${key}\r\nConnection: close\r\n\r\n`,
    );
  });
}

/** Waits for the server to end a connection this end reads nothing from, which shows only when a byte sent on it fails. */
export async function endedUnread(
  socket: Socket,
  signal: AbortSignal,
): Promise<void> {
  let ended = false;
  socket.once("error", () => {
    ended = true;
  });
  await pollUntil(
    "the server to end a connection nobody reads from",
    () => {
      if (ended) return true;
      socket.write("\r\n");
      return undefined;
    },
    signal,
    250,
  );
}
