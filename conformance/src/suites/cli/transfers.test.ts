import { afterAll, beforeAll, describe, expect, it } from "vitest";
import type { MarfaClient } from "../../client/api.js";
import type { Transfer } from "../../client/types.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { pollUntil } from "../../utils/wait.js";
import { BOOKS, bookType, clientOf, itemsOf } from "../../utils/transfers.js";
import { Cli, requireBinary } from "./harness.js";

// A server of its own: a transfer is queued behind every other one on the instance.
let server: FreshServer;
let client: MarfaClient;
let cli: Cli;
let book: string;

beforeAll(async () => {
  server = await bootFreshServer("cli-transfers");
  client = clientOf(server);
  cli = new Cli(requireBinary(), server.apiUrl, server.workingKey);
  book = await bookType(client, "cli-xfer-book");
}, 2 * FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server.stop();
}, 2 * FRESH_SERVER_TIMEOUT_MS);

const body = (name: string) =>
  JSON.stringify({
    import: {
      content: BOOKS,
      format: "csv",
      type: book,
      name,
      match_key: "ID",
    },
  });

const settled = (
  id: string,
  phases: Transfer["phase"][],
  signal: AbortSignal,
): Promise<Transfer> =>
  pollUntil(
    `transfer ${id} to reach ${phases.join(" or ")}`,
    async () => {
      const read = await cli.json<Transfer>(["transfers", "show", id]);
      return phases.includes(read.phase) ? read : undefined;
    },
    signal,
    100,
  );

describe("marfa transfers", () => {
  it("starts an import with a body, shows its preview, confirms it and reads its report", async ({
    signal,
  }) => {
    const name = "confirmed";
    const started = await cli.json<Transfer>([
      "transfers",
      "start",
      "--body",
      body(name),
    ]);
    expect(started.id).toMatch(/^[0-9a-f-]{36}$/);

    const previewed = await settled(started.id, ["previewed"], signal);
    expect(previewed.preview?.counts.new).toBe(2);
    expect(await itemsOf(client, book, `import:${book}/${name}`)).toEqual([]);

    await cli.json<Transfer>(["transfers", "confirm", started.id]);
    const done = await settled(started.id, ["completed"], signal);
    expect(done.report?.created).toBe(2);
    expect(done.report?.undo.created_items).toHaveLength(2);
    expect(await itemsOf(client, book, `import:${book}/${name}`)).toHaveLength(
      2,
    );
  });

  it("cancels a previewed import and saves nothing", async ({ signal }) => {
    const name = "canceled";
    const started = await cli.json<Transfer>([
      "transfers",
      "start",
      "--body",
      body(name),
    ]);
    await settled(started.id, ["previewed"], signal);

    await cli.json<Transfer>(["transfers", "cancel", started.id]);
    const ended = await settled(started.id, ["canceled"], signal);
    expect(ended.report?.created ?? 0).toBe(0);
    expect(await itemsOf(client, book, `import:${book}/${name}`)).toEqual([]);
  });
});
