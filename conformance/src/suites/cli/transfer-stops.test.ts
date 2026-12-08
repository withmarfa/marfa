import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { v7 as uuidv7 } from "uuid";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { tempFolder } from "../../utils/temp-folder.js";
import { clientOf, HOLD } from "../../utils/transfers.js";
import { pollUntil } from "../../utils/wait.js";
import { Cli, once, requireBinary, unique } from "./harness.js";
import type { ItemEnvelope } from "./harness.js";
import { STOP_FAULT, interrupter, transferKit } from "./transfer-support.js";
import type { Kit, Run } from "./transfer-support.js";

interface Row {
  id: string;
  values: Record<string, unknown>;
}

// A server of its own: a held runner holds every transfer on the instance.
let server: FreshServer;
let client: MarfaClient;
let audit: MarfaClient;
let cli: Cli;
let k: Kit;
let ledgerType: string;
let dir: string;

const write = (name: string, text: string) => k.write(name, text);
const importing = (args: string[]) => k.importing("rows", cli, args);

async function rowsOf(item: string, table: string): Promise<Row[]> {
  const listed = await cli.json<{ data: Row[] }>([
    "rows",
    "list",
    item,
    table,
    "--limit",
    "1000",
    "--all",
  ]);
  return listed.data;
}

async function ledger(): Promise<string> {
  const made = await cli.json<ItemEnvelope>([
    "items",
    "create",
    "--type",
    ledgerType,
    "--prop",
    `title=${unique("ledger")}`,
  ]);
  return made.item.id;
}

// The server writes rows 1000 at a time, so a file of 1100 takes two writes.
const manyRows = (): string => {
  const lines = ["Code,Name"];
  for (let n = 1; n <= 1100; n++) lines.push(`C${String(n)},Row ${String(n)}`);
  return `${lines.join("\n")}\n`;
};

/**
 * Runs a command while the server holds its transfer at `hold`, sends Ctrl-C once the command is
 * waiting there, and releases the hold once the server shows the command's cancel recorded.
 */
async function stoppedAt(
  hold: string,
  command: string[],
  signal: AbortSignal,
  json = true,
) {
  const name = hold.split("=")[0]!;
  await server.setFault(hold);
  let canceled: string | undefined;
  let released: Promise<void> | undefined;
  const proxy = await k.front({
    before: async (method, path) => {
      const asked = /^\/transfers\/([^/]+)\/cancel$/.exec(path);
      if (method !== "POST" || asked === null || released !== undefined) return;
      const id = asked[1]!;
      canceled = id;
      // The server answers a cancel only once the transfer ends, so the hold is released once the
      // cancel's audit entry, written with the cancel, shows it recorded, or the held write would go first.
      released = (async () => {
        await pollUntil(
          `the cancel of ${id} recorded`,
          async () => {
            const page = await audit.listAudit({
              action: "transfers.cancel",
              resource_id: id,
            });
            return page.data.data.length > 0 ? true : undefined;
          },
          signal,
        );
        await server.clearFault(name);
      })();
    },
  });
  const child = cli.at(proxy).withEnv(STOP_FAULT).hold(command, { json });
  const interrupt = interrupter(child);
  let stdout = "";
  let stderr = "";
  child.stdout!.on("data", (chunk: Buffer) => {
    stdout += chunk.toString();
  });
  child.stderr!.on("data", (chunk: Buffer) => {
    stderr += chunk.toString();
  });
  await server.waitForHold(name, signal);
  await interrupt();
  const code = await once(child, "close");
  expect(canceled).toBeDefined();
  await released;
  const transfer = await client.getTransfer(canceled!);
  return { code, stdout, stderr, transfer: transfer.data };
}

// A new table's first write makes the table, so its first batch of rows is its second write.
const afterFirstWrite = (args: string[], signal: AbortSignal, json = true) =>
  stoppedAt(
    `${HOLD.betweenWrites}=${args.includes("--new-table") ? "3" : "2"}`,
    ["rows", "import", ...args, "--yes"],
    signal,
    json,
  );

beforeAll(async () => {
  server = await bootFreshServer("cli-transfer-stops");
  client = clientOf(server);
  audit = new MarfaClient({
    baseUrl: server.apiUrl,
    apiKey: server.managementKey,
  });
  cli = new Cli(requireBinary(), server.apiUrl, server.workingKey);
  dir = tempFolder("marfa-cli-transfer-stops-");
  k = transferKit({ apiUrl: server.apiUrl }, dir);
  ledgerType = `user.${unique("cli-stop-ledger")}`;
  await cli.json([
    "types",
    "register",
    "--body",
    JSON.stringify({
      id: ledgerType,
      fields: { title: { type: "string" } },
      tables: {
        lines: {
          label: "Lines",
          columns: { code: { type: "string" }, name: { type: "string" } },
        },
      },
    }),
  ]);
}, 2 * FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  k.close();
  await server.stop();
}, 2 * FRESH_SERVER_TIMEOUT_MS);

describe("rows import stopped while the file is read", () => {
  it("cancels the transfer at Ctrl-C while the file is read, says nothing was saved and exits 130", async ({
    signal,
  }) => {
    const item = await ledger();
    const { code, stdout, stderr, transfer } = await stoppedAt(
      HOLD.claimed,
      [
        "rows",
        "import",
        item,
        "lines",
        write("k.csv", "Code,Name\nK1,One\n"),
        "--match-key",
        "Code",
        "--yes",
      ],
      signal,
    );
    expect(code).toBe(130);
    expect(transfer.phase).toBe("canceled");
    expect(stderr).toContain("Stopped by Ctrl-C");
    expect(stderr).toContain("Nothing was saved");
    expect((JSON.parse(stdout) as Run).saved).toBe(false);
    expect(await rowsOf(item, "lines")).toEqual([]);
  });
});

describe("rows import stopped while it writes", () => {
  it("cancels the transfer at Ctrl-C after the first write, reports what was saved, and a rerun completes it with no duplicates", async ({
    signal,
  }) => {
    const item = await ledger();
    const file = write("many.csv", manyRows());
    const options = [item, "lines", file, "--match-key", "Code"];

    const { code, stdout, transfer } = await afterFirstWrite(options, signal);
    expect(code).toBe(130);
    expect(transfer.phase).toBe("canceled");
    const stopped = JSON.parse(stdout) as Run;
    expect(stopped.report).toMatchObject({
      created: 1000,
      not_attempted: 100,
      complete: false,
    });
    expect(stopped.report!.stopped).toEqual(expect.any(String));
    expect(stopped.report!.undo.row_batches).toHaveLength(1);
    expect(await rowsOf(item, "lines")).toHaveLength(1000);

    const rerun = await importing([...options, "--yes"]);
    expect(rerun.code).toBe(0);
    expect(rerun.run.report).toMatchObject({
      created: 100,
      unchanged: 1000,
      complete: true,
    });
    const held = await rowsOf(item, "lines");
    expect(held).toHaveLength(1100);
    expect(new Set(held.map((row) => row.values.code)).size).toBe(1100);
  });

  it("prints the command that runs a stopped import again when it holds a key, as text and as the report's finish", async ({
    signal,
  }) => {
    const item = await ledger();
    const file = write("many.csv", manyRows());
    const options = [item, "lines", file, "--match-key", "Code"];

    const asJson = await afterFirstWrite(options, signal);
    const finish = (JSON.parse(asJson.stdout) as Run).report!.finish!;
    expect(finish.command).toBe(
      `marfa rows import ${item} lines ${file} --match-key Code --yes`,
    );
    expect(finish.note).toContain("found again by the key");

    const other = await ledger();
    const asText = await afterFirstWrite(
      [other, "lines", write("more.csv", manyRows()), "--match-key", "Code"],
      signal,
      false,
    );
    expect(asText.code).toBe(130);
    expect(asText.stdout).toContain("Stopped:");
    expect(asText.stdout).toMatch(
      new RegExp(
        `^  marfa rows import ${other} lines \\S+ --match-key Code --yes$`,
        "m",
      ),
    );
  });

  it("says that a stopped import with no key would add the saved rows again, and prints no command", async ({
    signal,
  }) => {
    const item = await ledger();
    const { code, stdout } = await afterFirstWrite(
      [item, "lines", write("many.csv", manyRows())],
      signal,
    );
    expect(code).toBe(130);
    const stopped = JSON.parse(stdout) as Run;
    expect(stopped.report).toMatchObject({ created: 1000, not_attempted: 100 });
    expect(stopped.report!.finish!.command).toBeNull();
    expect(stopped.report!.finish!.note).toContain("would add them again");
    expect(stopped.report!.finish!.note).toContain("--match-key");
  });

  it("prints the command that runs a stopped import into a new table against the table it made, and a rerun finds the columns by header", async ({
    signal,
  }) => {
    const file = write("many.csv", manyRows());
    const { code, stdout } = await afterFirstWrite(
      ["--new-table", unique("Stopped"), file, "--match-key", "Code"],
      signal,
    );
    expect(code).toBe(130);
    const stopped = JSON.parse(stdout) as Run;
    const table = stopped.report!.table!;
    expect(stopped.report).toMatchObject({ created: 1000, not_attempted: 100 });
    expect(stopped.report!.finish!.command).toBe(
      `marfa rows import ${table} table ${file} --match-key Code --yes`,
    );

    const rerun = await importing([
      table,
      "table",
      file,
      "--match-key",
      "Code",
      "--yes",
    ]);
    expect(rerun.code).toBe(0);
    expect(rerun.run.report).toMatchObject({
      created: 100,
      unchanged: 1000,
      complete: true,
    });
    expect(await rowsOf(table, "table")).toHaveLength(1100);
  });

  it("says to start again, and prints no command, when a stopped new table takes its row ids from the file's id column", async ({
    signal,
  }) => {
    const lines = ["id,Name"];
    for (let n = 1; n <= 1100; n++) lines.push(`${uuidv7()},Row ${String(n)}`);
    const { code, stdout } = await afterFirstWrite(
      ["--new-table", unique("Ids"), write("ids.csv", `${lines.join("\n")}\n`)],
      signal,
    );
    expect(code).toBe(130);
    const stopped = JSON.parse(stdout) as Run;
    expect(stopped.report).toMatchObject({ created: 1000, not_attempted: 100 });
    expect(stopped.report!.finish!.command).toBeNull();
    expect(stopped.report!.finish!.note).toContain("commands above");
    expect(stopped.report!.finish!.note).toContain(
      `marfa items trash ${stopped.report!.table!}`,
    );
    expect(stopped.report!.finish!.note).toContain("same command");
  });

  it("names a header too long to be found by its label, so a rerun against the table it made completes the import", async ({
    signal,
  }) => {
    const long = `${"Quarterly ".repeat(12)}total`;
    const lines = [`Code,${long}`];
    for (let n = 1; n <= 1100; n++) lines.push(`C${String(n)},${String(n)}`);
    const file = write("long.csv", `${lines.join("\n")}\n`);
    const { code, stdout } = await afterFirstWrite(
      ["--new-table", unique("Long header"), file, "--match-key", "Code"],
      signal,
    );
    expect(code).toBe(130);
    const stopped = JSON.parse(stdout) as Run;
    const table = stopped.report!.table!;
    const command = stopped.report!.finish!.command!;
    const named = /--map '([^']+)'/.exec(command);
    expect(named).not.toBeNull();
    expect(named![1]!.startsWith(long)).toBe(true);

    const without = await importing([
      table,
      "table",
      file,
      "--match-key",
      "Code",
      "--yes",
    ]);
    expect(without.code).not.toBe(0);
    expect(without.run.report).toBeUndefined();

    const rerun = await importing([
      table,
      "table",
      file,
      "--match-key",
      "Code",
      "--map",
      named![1]!,
      "--yes",
    ]);
    expect(rerun.code).toBe(0);
    expect(rerun.run.report).toMatchObject({
      created: 100,
      unchanged: 1000,
      complete: true,
    });
  });
});

describe("rows import into a new table whose make goes unanswered", () => {
  // The fault fails the audit entry of every item made, so the table's make ends with no answer the import can trust.
  const UNANSWERED = "fail:audit=item.create@always";

  it("names the table as maybe made and says to check it, and prints no command, when no answer says whether it was", async () => {
    const args = [
      "--new-table",
      unique("Unanswered"),
      write("unanswered.csv", "Code,Name\nM1,One\nM2,Two\n"),
      "--match-key",
      "Code",
      "--yes",
    ];
    await server.setFault(UNANSWERED);
    try {
      const { code, run } = await importing(args);
      expect(code).toBe(1);
      const maybe = run.report!.table_maybe;
      expect(maybe).toEqual(expect.any(String));
      expect(run.report).toMatchObject({ table: null, created: 0 });
      expect(run.report!.finish?.command).toBeNull();
      expect(run.report!.finish?.note).toContain(`marfa items get ${maybe!}`);

      const text = await cli.run(["rows", "import", ...args]);
      expect(text.code).toBe(1);
      const said = `${text.stdout}${text.stderr}`;
      expect(said).toContain("marfa items get");
      expect(said).not.toContain("marfa rows import");
    } finally {
      await server.clearFault(UNANSWERED.split("=")[0]);
    }
  });
});

describe("rows export stopped while it reads", () => {
  it("cancels the export at Ctrl-C, leaves the file it was asked to write as it was and exits 130", async ({
    signal,
  }) => {
    const item = await ledger();
    const made = await importing([
      item,
      "lines",
      write("many.csv", manyRows()),
      "--match-key",
      "Code",
      "--yes",
    ]);
    expect(made.run.report).toMatchObject({ created: 1100, complete: true });
    const path = join(dir, "kept.csv");
    writeFileSync(path, "kept");

    // The server reads rows 1000 at a time, so the second page is read after the first.
    const { code, stderr, transfer } = await stoppedAt(
      `${HOLD.betweenPages}=2`,
      ["rows", "export", item, "lines", "--output", path],
      signal,
    );
    expect(code).toBe(130);
    expect(transfer.phase).toBe("canceled");
    expect(stderr).toContain("Nothing was written");
    expect(readFileSync(path, "utf8")).toBe("kept");
  });
});
