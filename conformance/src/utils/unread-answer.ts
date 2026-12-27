import { request, type IncomingMessage } from "node:http";

/** Resolves with the head: the rest is left with the server and the sockets until it is read. */
export function askUnread(
  apiUrl: string,
  method: string,
  path: string,
  key: string,
  body?: unknown,
): Promise<IncomingMessage> {
  const text = body === undefined ? undefined : JSON.stringify(body);
  return new Promise((resolve, reject) => {
    const req = request(
      `${apiUrl}${path}`,
      {
        method,
        agent: false,
        headers: {
          authorization: `Bearer ${key}`,
          ...(text === undefined ? {} : { "content-type": "application/json" }),
        },
      },
      resolve,
    );
    req.once("error", reject);
    req.end(text);
  });
}

/** What came of the answer, and whether it came whole. */
export async function readAnswer(
  answer: IncomingMessage,
): Promise<{ text: string; whole: boolean }> {
  const parts: Buffer[] = [];
  try {
    for await (const part of answer) parts.push(part as Buffer);
  } catch {
    return { text: Buffer.concat(parts).toString("utf8"), whole: false };
  }
  return {
    text: Buffer.concat(parts).toString("utf8"),
    whole: answer.complete,
  };
}
