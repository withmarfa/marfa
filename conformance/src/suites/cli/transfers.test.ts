import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import type { MarfaClient } from "../../client/api.js";
import type { Transfer } from "../../client/types.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { tempFolder } from "../../utils/temp-folder.js";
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
    expect(done.report?.undo!.created_items).toHaveLength(2);
    expect(await itemsOf(client, book, `import:${book}/${name}`)).toHaveLength(
      2,
    );
  });

  it("lists the open transfers, as a table and as JSON", async ({ signal }) => {
    const started = await cli.json<Transfer>([
      "transfers",
      "start",
      "--body",
      body("listed"),
    ]);
    await settled(started.id, ["previewed"], signal);

    const listed = await cli.json<{
      data: { id: string; phase: string; yours: boolean }[];
    }>(["transfers", "list"]);
    expect(listed.data).toContainEqual(
      expect.objectContaining({
        id: started.id,
        phase: "previewed",
        yours: true,
      }),
    );
    const table = await cli.run(["transfers", "list"]);
    expect(table.code).toBe(0);
    expect(table.stdout).toMatch(
      /^id\s+kind\s+phase\s+holder\s+yours\s+created\s+updated$/m,
    );
    expect(table.stdout).toContain(started.id);

    await cli.json<Transfer>(["transfers", "cancel", started.id]);
    await settled(started.id, ["canceled"], signal);
    const after = await cli.json<{ data: { id: string }[] }>([
      "transfers",
      "list",
    ]);
    expect(after.data.map((open) => open.id)).not.toContain(started.id);
  });

  it("prints a transfer as a table of keys and values, and as the API answered it under --json", async ({
    signal,
  }) => {
    const text = async (args: string[]) => {
      const out = await cli.run(args);
      expect(out.code, out.stderr).toBe(0);
      return out.stdout;
    };
    const started = await text(["transfers", "start", "--body", body("shown")]);
    const id = /^id\s+([0-9a-f-]{36})$/m.exec(started)?.[1];
    expect(id, started).toBeDefined();
    expect(() => JSON.parse(started)).toThrow();
    expect(started).toMatch(/^phase\s+\S+$/m);

    const previewed = await settled(id!, ["previewed"], signal);
    const shown = await text(["transfers", "show", id!]);
    expect(shown).toMatch(/^phase\s+previewed$/m);
    expect(shown).toMatch(
      new RegExp(
        `^preview\\.counts\\.new\\s+${String(previewed.preview?.counts.new)}$`,
        "m",
      ),
    );
    expect(shown).not.toContain("{");

    expect(await text(["transfers", "confirm", id!])).toMatch(
      new RegExp(`^id\\s+${id!}$`, "m"),
    );
    await settled(id!, ["completed"], signal);

    const second = await cli.json<Transfer>([
      "transfers",
      "start",
      "--body",
      body("shown-again"),
    ]);
    await settled(second.id, ["previewed"], signal);
    expect(await text(["transfers", "cancel", second.id])).toMatch(
      new RegExp(`^id\\s+${second.id}$`, "m"),
    );
    await settled(second.id, ["canceled"], signal);
    expect(await cli.json<Transfer>(["transfers", "show", id!])).toEqual(
      expect.objectContaining({ id, phase: "completed" }),
    );
  });

  it("says no transfers are open when none is, and prints a row for each one that is", async ({
    signal,
  }) => {
    const open = await cli.json<{ data: { id: string }[] }>([
      "transfers",
      "list",
    ]);
    for (const transfer of open.data) {
      await cli.json(["transfers", "cancel", transfer.id]);
      await settled(transfer.id, ["canceled", "completed"], signal);
    }
    const empty = await cli.run(["transfers", "list"]);
    expect(empty.code).toBe(0);
    expect(empty.stdout.trim()).toBe("no transfers are open");

    const started = await cli.json<Transfer>([
      "transfers",
      "start",
      "--body",
      body("listed-alone"),
    ]);
    await settled(started.id, ["previewed"], signal);
    const one = await cli.run(["transfers", "list"]);
    expect(one.stdout).not.toContain("no transfers are open");
    expect(
      one.stdout.split("\n").filter((line) => line.includes(started.id)),
    ).toHaveLength(1);
    await cli.json(["transfers", "cancel", started.id]);
    await settled(started.id, ["canceled"], signal);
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

  it("starts an export, then writes its file to a path, or to standard output, and leaves no file for a refusal", async ({
    signal,
  }) => {
    const started = await cli.json<Transfer>([
      "transfers",
      "start",
      "--body",
      JSON.stringify({ export: { format: "csv", type: book } }),
    ]);
    await settled(started.id, ["completed"], signal);

    const folder = tempFolder("marfa-transfer-file-");
    const path = join(folder, "books.csv");
    const written = await cli.json<{
      id: string;
      size_bytes: number;
      path: string;
      mime_type: string;
    }>(["transfers", "file", started.id, "--output", path]);
    const bytes = readFileSync(path, "utf8");
    expect(bytes.split("\n")[0]).toContain("title");
    expect(written.size_bytes).toBe(Buffer.byteLength(bytes));

    const streamed = await cli.run(["transfers", "file", started.id]);
    expect(streamed.code).toBe(0);
    expect(streamed.stdout).toBe(bytes);
    expect(written).toMatchObject({
      id: started.id,
      path,
      mime_type: expect.stringMatching(/^text\/csv/) as unknown,
    });
    const told = await cli.run([
      "transfers",
      "file",
      started.id,
      "--output",
      path,
    ]);
    expect(told.stdout.trim()).toBe(
      `${String(Buffer.byteLength(bytes))} byte(s) of ${String(written.mime_type)} into ${path}`,
    );
    const streamedJson = await cli.run([
      "--json",
      "transfers",
      "file",
      started.id,
    ]);
    expect(streamedJson.stdout).toBe(bytes);

    const missing = join(folder, "missing.csv");
    const refused = await cli.refused([
      "transfers",
      "file",
      "00000000-0000-7000-8000-000000000000",
      "--output",
      missing,
    ]);
    expect(refused.envelope.error.server?.status).toBe(404);
    expect(existsSync(missing)).toBe(false);
  });
});
