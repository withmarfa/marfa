import { randomUUID } from "node:crypto";
import { connect } from "node:net";
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest";
import type { MarfaClient } from "../../client/api.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
  stopFreshServers,
} from "../../utils/fresh-server.js";
import { clientsFor, DISK_ONLY } from "../../utils/own-blob-server.js";
import { ENDED, settled, start } from "../../utils/transfers.js";
import { pollUntil } from "../../utils/wait.js";

const HELD_PAGE = "hold:bulk-page";

// A server of its own: a held write holds every other write, and any other work would wake what a test waits for.
let server: FreshServer;
let client: MarfaClient;

beforeAll(async () => {
  server = await bootFreshServer("caller-gone", DISK_ONLY);
  ({ working: client } = clientsFor(server));
}, FRESH_SERVER_TIMEOUT_MS);

// A failed try leaves the writer held, and a retry would wait behind it.
afterEach(() => server.clearFault(HELD_PAGE));
afterAll(stopFreshServers, FRESH_SERVER_TIMEOUT_MS);

const note = (title: string) => ({
  type: "core.note",
  properties: { title, body: title },
});

/** Sends a request, closes its connection while the write it asks for waits behind another, and then lets both writes go. */
async function sentAndLeft(
  [method, path, body]: [string, string, unknown],
  action: string,
  signal: AbortSignal,
): Promise<void> {
  await server.setFault(HELD_PAGE);
  const holding = client.bulkItems({
    items: [note(`holds ${action}`)],
    mode: "create_only",
  });
  await server.waitForHold(HELD_PAGE, signal);

  const { hostname, port, host } = new URL(server.apiUrl);
  const text = JSON.stringify(body);
  const socket = connect({ host: hostname, port: Number(port) });
  let answered = false;
  socket.on("data", () => (answered = true));
  socket.write(
    `${method} ${path} HTTP/1.1\r\nHost: ${host}\r\n` +
      `Authorization: Bearer ${server.workingKey}\r\n` +
      `Content-Type: application/json\r\n` +
      `Content-Length: ${String(Buffer.byteLength(text))}\r\n\r\n${text}`,
  );
  await server.waitForQueuedWrite(action, signal);
  const closed = new Promise((resolve) => socket.once("close", resolve));
  socket.destroy();
  await closed;
  expect(answered).toBe(false);
  // Answered after the close, so the server has had the close to read.
  expect((await fetch(`${server.apiUrl}/health`)).status).toBe(200);

  await server.clearFault(HELD_PAGE);
  expect((await holding).status).toBe(200);
}

const importing = () => ({
  content: "ID,Title\n1,Dune\n2,Emma\n",
  format: "csv",
  type: "core.note",
  name: `gone-${randomUUID().slice(0, 8)}`,
  match_key: "ID",
});

describe("work whose caller closed the connection before the answer", () => {
  it("reads an import to its preview", async ({ signal }) => {
    await sentAndLeft(
      ["POST", "/transfers", { import: importing() }],
      "transfers.start",
      signal,
    );
    const id = await pollUntil(
      "the import to be listed",
      async () => (await client.listTransfers()).data.data[0]?.id,
      signal,
    );
    const ended = await settled(client, id, ["previewed", ...ENDED], signal);
    expect(ended.phase).toBe("previewed");
    expect((await client.cancelTransfer(id)).status).toBe(200);
  });

  it("writes a confirmed import", async ({ signal }) => {
    const { id } = await start(client, importing());
    await settled(client, id, ["previewed"], signal);
    await sentAndLeft(
      ["POST", `/transfers/${id}/confirm`, {}],
      "transfers.confirm",
      signal,
    );
    const ended = await settled(client, id, ENDED, signal);
    expect(ended).toMatchObject({
      phase: "completed",
      report: { created: 2, complete: true },
    });
  });

  it("runs a bulk action", async ({ signal }) => {
    const made = await client.createItem(note("archived in the end"));
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    const { id } = made.data.item;
    await sentAndLeft(
      [
        "POST",
        "/items/bulk-actions",
        {
          action: "transition",
          state: "archived",
          filter: { filter: `id eq "${id}"` },
        },
      ],
      "items.bulk_action",
      signal,
    );
    await pollUntil(
      "the item to be archived",
      async () => {
        const read = await client.getItem(id);
        return read.data.item.state === "archived" ? true : undefined;
      },
      signal,
    );
  });

  it("makes every item of a type searchable by a field a change made searchable", async ({
    signal,
  }) => {
    const id = `user.gone-${randomUUID().slice(0, 8)}`;
    const schema = (searchable: boolean) => ({
      id,
      fields: { word: { type: "string" as const, searchable } },
    });
    const registered = await client.registerType(schema(false));
    expect(registered.status, JSON.stringify(registered.error)).toBe(201);
    // More items than a change indexes before it answers.
    const written = await client.bulkItems({
      items: Array.from({ length: 1_500 }, (_, at) => ({
        type: id,
        properties: { word: at === 1_499 ? "lastword" : "plain" },
      })),
      mode: "create_only",
    });
    expect(written.status, JSON.stringify(written.error)).toBe(200);
    const found = async () => {
      const page = await client.search("lastword", { type: id });
      expect(page.status, JSON.stringify(page.error)).toBe(200);
      return page.data.data.length;
    };
    expect(await found()).toBe(0);

    const { revision } = (await client.getType(id)).data;
    await sentAndLeft(
      ["PUT", `/types/${id}`, { ...schema(true), revision }],
      "type.replace",
      signal,
    );
    await pollUntil(
      "the last item to be found by its word",
      async () => ((await found()) === 1 ? true : undefined),
      signal,
    );
  });
});
