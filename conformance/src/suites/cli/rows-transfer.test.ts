import { randomUUID } from "node:crypto";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { v7 as uuidv7 } from "uuid";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { cleanup, trackItem, trackType } from "../../utils/setup.js";
import { tempFolder } from "../../utils/temp-folder.js";
import { cliContext, once, unique } from "./harness.js";
import type { Cli, CliContext, ItemEnvelope } from "./harness.js";
import { STOP_FAULT, interrupter, transferKit } from "./transfer-support.js";
import type { Exported, Hooks, Kit, Run } from "./transfer-support.js";

interface Row {
  id: string;
  values: Record<string, unknown>;
}

const WINES = [
  "Name,Region,Price,Vintage",
  "Rioja Reserva,Spain,14.5,2019",
  "Chianti,Italy,11,2021",
  "Riesling,Germany,9.75,2022",
  "",
].join("\n");

let c: CliContext;
let dir: string;
let ledgerType: string;
let k: Kit;

const write = (name: string, text: string | Buffer) => k.write(name, text);
const front = (hooks: Hooks = {}) => k.front(hooks);
const importing = (cli: Cli, args: string[]) => k.importing("rows", cli, args);

async function rowsOf(item: string, table: string): Promise<Row[]> {
  const listed = await c.cli.json<{ data: Row[] }>([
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
  const made = await c.cli.json<ItemEnvelope>([
    "items",
    "create",
    "--type",
    ledgerType,
    "--prop",
    `title=${unique("ledger")}`,
  ]);
  trackItem(c.ctx, made.item.id);
  return made.item.id;
}

async function wineTable(): Promise<string> {
  const { code, run } = await importing(c.cli, [
    "--new-table",
    unique("Wine list"),
    write("wines.csv", WINES),
    "--yes",
  ]);
  expect(code).toBe(0);
  const table = run.report!.table!;
  return table;
}

beforeAll(async () => {
  c = await cliContext("rows-transfer");
  dir = tempFolder("marfa-cli-rows-transfer-");
  k = transferKit(c, dir);
  ledgerType = `user.${unique("cli-xfer-ledger")}`;
  await c.cli.json([
    "types",
    "register",
    "--body",
    JSON.stringify({
      id: ledgerType,
      fields: { title: { type: "string" } },
      tables: {
        lines: {
          label: "Lines",
          columns: {
            code: { type: "string" },
            name: { type: "string" },
            day: { type: "date" },
            amount: { type: "number" },
            note: { type: "string" },
          },
        },
      },
    }),
  ]);
  trackType(c.ctx, ledgerType);
});

afterAll(async () => {
  k.close();
  await cleanup(c.ctx);
});

describe("rows import into a new table", () => {
  it("imports a made-up wine list into a new table, and says what it saved and how to undo it", async () => {
    const { code, run } = await importing(c.cli, [
      "--new-table",
      unique("Wine list"),
      write("wines.csv", WINES),
      "--yes",
    ]);
    expect(code).toBe(0);
    expect(run.saved).toBe(true);
    expect(run.preview.counts).toEqual({
      new: 3,
      changed: 0,
      unchanged: 0,
      refused: 0,
    });
    expect(run.preview.new_table?.columns).toEqual([
      "name (string)",
      "region (string)",
      "price (number)",
      "vintage (integer)",
    ]);
    const report = run.report!;
    expect(report).toMatchObject({
      complete: true,
      created: 3,
      updated: 0,
      unchanged: 0,
    });
    const table = report.table!;
    expect(report.undo.row_batches).toHaveLength(1);
    const rows = await rowsOf(table, "table");
    expect(rows.map((row) => row.values).sort()).toEqual(
      [
        { name: "Rioja Reserva", region: "Spain", price: 14.5, vintage: 2019 },
        { name: "Chianti", region: "Italy", price: 11, vintage: 2021 },
        { name: "Riesling", region: "Germany", price: 9.75, vintage: 2022 },
      ].sort(),
    );
    const undone = await c.cli.json<{ results: { outcome: string }[] }>([
      "rows",
      "undo",
      table,
      "table",
      report.undo.row_batches[0]!,
    ]);
    expect(undone.results.every((result) => result.outcome === "deleted")).toBe(
      true,
    );
    expect(await rowsOf(table, "table")).toEqual([]);
  });

  it("imports the same file again and changes nothing", async () => {
    const table = await wineTable();
    const before = await rowsOf(table, "table");
    const again = await importing(c.cli, [
      table,
      "table",
      write("wines.csv", WINES),
      "--match-key",
      "Name",
      "--yes",
    ]);
    expect(again.code).toBe(0);
    expect(again.run.preview.counts).toEqual({
      new: 0,
      changed: 0,
      unchanged: 3,
      refused: 0,
    });
    expect(again.run.report).toMatchObject({
      created: 0,
      updated: 0,
      unchanged: 3,
      complete: true,
    });
    expect(again.run.report!.undo.row_batches).toEqual([]);
    expect(await rowsOf(table, "table")).toEqual(before);
    const quiet = await c.cli.run([
      "rows",
      "import",
      table,
      "table",
      write("wines.csv", WINES),
      "--match-key",
      "Name",
    ]);
    expect(quiet.code).toBe(0);
    expect(quiet.stderr).not.toContain("nothing was saved");
  });

  it("asks nothing of a terminal when the file holds nothing to save", async () => {
    const table = await wineTable();
    const args = [
      "rows",
      "import",
      table,
      "table",
      write("wines.csv", WINES),
      "--match-key",
      "Name",
    ];
    // The witness: a file with something to save asks at the same terminal.
    const changed = await c.cli.runAtTerminal(
      [
        ...args.slice(0, 4),
        write("more.csv", `${WINES}Cava,Spain,7,2020\n`),
        ...args.slice(5),
      ],
      "n",
    );
    expect(changed.stdout).toContain("[y/N]");
    const out = await c.cli.runAtTerminal(args, "n");
    expect(out.code).toBe(0);
    expect(out.stdout).not.toContain("[y/N]");
    expect(await rowsOf(table, "table")).toHaveLength(3);
  });
});

describe("rows import into a table that holds rows", () => {
  it("previews an edit made in Marfa, saves it only with --yes, and shows each change as Marfa holds it and as the file says it", async () => {
    const table = await wineTable();
    const rioja = (await rowsOf(table, "table")).find(
      (row) => row.values.name === "Rioja Reserva",
    )!;
    await c.cli.json([
      "rows",
      "patch",
      table,
      "table",
      rioja.id,
      "--values",
      JSON.stringify({ price: 16 }),
    ]);
    const file = write("wines.csv", WINES);
    const options = [table, "table", file, "--match-key", "Name"];

    const previewed = await importing(c.cli, [...options, "--preview"]);
    expect(previewed.code).toBe(0);
    expect(previewed.run.saved).toBe(false);
    expect(previewed.run.preview.counts).toMatchObject({
      changed: 1,
      unchanged: 2,
    });
    const changed = previewed.run.preview.records.find(
      (record) => record.outcome === "changed",
    )!;
    expect(changed.key).toBe("Rioja Reserva");
    expect(changed.changes).toEqual([
      { field: "price", in_marfa: 16, from_file: 14.5 },
    ]);
    const held = await c.cli.json<Row>([
      "rows",
      "get",
      table,
      "table",
      rioja.id,
    ]);
    expect(held.values.price).toBe(16);

    const saved = await importing(c.cli, [...options, "--yes"]);
    expect(saved.code).toBe(0);
    expect(saved.run.report).toMatchObject({ updated: 1, unchanged: 2 });
    const after = await c.cli.json<Row>([
      "rows",
      "get",
      table,
      "table",
      rioja.id,
    ]);
    expect(after.values.price).toBe(14.5);
  });

  it("leaves a row edited after the preview as it is, and reports it as changed since the preview", async () => {
    const table = await wineTable();
    const rows = await rowsOf(table, "table");
    const chianti = rows.find((row) => row.values.name === "Chianti")!;
    await c.cli.json([
      "rows",
      "patch",
      table,
      "table",
      chianti.id,
      "--values",
      JSON.stringify({ price: 12 }),
    ]);
    const proxy = await front({
      before: async (method, path) => {
        if (method === "POST" && path.endsWith("/tables/table/rows")) {
          hooked.count += 1;
          if (hooked.count === 1) {
            await c.cli.json([
              "rows",
              "patch",
              table,
              "table",
              chianti.id,
              "--values",
              JSON.stringify({ price: 13 }),
            ]);
          }
        }
      },
    });
    const hooked = { count: 0 };
    const { code, run } = await importing(c.cli.at(proxy), [
      table,
      "table",
      write("wines.csv", WINES),
      "--match-key",
      "Name",
      "--yes",
    ]);
    expect(hooked.count).toBeGreaterThan(0);
    expect(code).toBe(1);
    expect(run.preview.counts.changed).toBe(1);
    expect(run.report!.updated).toBe(0);
    expect(run.report!.complete).toBe(false);
    expect(run.report!.changed_since_preview).toMatchObject([
      { key: "Chianti" },
    ]);
    const kept = await c.cli.json<Row>([
      "rows",
      "get",
      table,
      "table",
      chianti.id,
    ]);
    expect(kept.values.price).toBe(13);
  });

  it("keeps an edit to a column the import does not write, and does not report it", async () => {
    const table = await wineTable();
    const rows = await rowsOf(table, "table");
    const chianti = rows.find((row) => row.values.name === "Chianti")!;
    await c.cli.json([
      "rows",
      "patch",
      table,
      "table",
      chianti.id,
      "--values",
      JSON.stringify({ price: 12 }),
    ]);
    const edited = { done: false };
    const proxy = await front({
      before: async (method, path) => {
        if (method === "POST" && path.endsWith("/tables/table/rows")) {
          edited.done = true;
          await c.cli.json([
            "rows",
            "patch",
            table,
            "table",
            chianti.id,
            "--values",
            JSON.stringify({ region: "Tuscany" }),
          ]);
        }
      },
    });
    const { code, run } = await importing(c.cli.at(proxy), [
      table,
      "table",
      write("wines.csv", WINES),
      "--match-key",
      "Name",
      "--yes",
    ]);
    expect(edited.done).toBe(true);
    expect(code).toBe(0);
    expect(run.report).toMatchObject({
      updated: 1,
      changed_since_preview: [],
      complete: true,
    });
    const held = await c.cli.json<Row>([
      "rows",
      "get",
      table,
      "table",
      chianti.id,
    ]);
    expect(held.values).toMatchObject({ price: 11, region: "Tuscany" });
  });

  it("adds a second row for a key that another writer added after the preview", async () => {
    const item = await ledger();
    const proxy = await front({
      before: async (method, path) => {
        if (method === "POST" && path.endsWith("/tables/lines/rows")) {
          await c.cli.json([
            "rows",
            "put",
            item,
            "lines",
            "--values",
            JSON.stringify({ code: "K1", name: "From another writer" }),
          ]);
        }
      },
    });
    const { code, run } = await importing(c.cli.at(proxy), [
      item,
      "lines",
      write("k1.csv", "Code,Name\nK1,From the file\n"),
      "--match-key",
      "Code",
      "--yes",
    ]);
    expect(code).toBe(0);
    expect(run.report).toMatchObject({ created: 1, complete: true });
    const same = (await rowsOf(item, "lines")).filter(
      (row) => row.values.code === "K1",
    );
    expect(same.map((row) => row.values.name).sort()).toEqual([
      "From another writer",
      "From the file",
    ]);
  });

  it("refuses a date that reads two ways, then reads it under a date format", async () => {
    const item = await ledger();
    const file = write("days.csv", "Code,Day\nD1,03/04/2026\n");
    const refused = await importing(c.cli, [
      item,
      "lines",
      file,
      "--match-key",
      "Code",
      "--yes",
    ]);
    expect(refused.code).toBe(1);
    expect(refused.run.preview.counts).toMatchObject({ new: 0, refused: 1 });
    expect(refused.run.report).toMatchObject({ created: 0, complete: false });
    expect(refused.run.report!.refused[0]!.reasons.join(" ")).toContain("Day");
    expect(await rowsOf(item, "lines")).toEqual([]);

    const read = await importing(c.cli, [
      item,
      "lines",
      file,
      "--match-key",
      "Code",
      "--date-format",
      "Day=DD/MM/YYYY",
      "--yes",
    ]);
    expect(read.code).toBe(0);
    expect((await rowsOf(item, "lines")).map((row) => row.values)).toEqual([
      { code: "D1", day: "2026-04-03" },
    ]);
  });

  it("refuses every record whose key repeats in the file, and saves nothing for them", async () => {
    const item = await ledger();
    const { code, run } = await importing(c.cli, [
      item,
      "lines",
      write("twice.csv", "Code,Name\nK1,One\nK1,Two\nK2,Three\n"),
      "--match-key",
      "Code",
      "--yes",
    ]);
    expect(code).toBe(1);
    expect(run.preview.counts).toMatchObject({ new: 1, refused: 2 });
    expect(run.report).toMatchObject({ created: 1, complete: false });
    expect(run.report!.refused).toHaveLength(2);
    expect((await rowsOf(item, "lines")).map((row) => row.values.code)).toEqual(
      ["K2"],
    );
  });

  it("refuses a key and a column of ids together, and a column of ids for a new table, and saves nothing", async () => {
    const item = await ledger();
    const file = write("k.csv", "Code,Name\nK1,One\n");
    const writes: string[] = [];
    const proxy = await front({
      before: async (method, path) => {
        if (method !== "GET") writes.push(`${method} ${path}`);
      },
    });
    const both = await c.cli
      .at(proxy)
      .refused([
        "rows",
        "import",
        item,
        "lines",
        file,
        "--match-key",
        "Code",
        "--match-id",
        "Code",
        "--yes",
      ]);
    expect(both.code).toBe(1);
    const fresh = await c.cli
      .at(proxy)
      .refused([
        "rows",
        "import",
        "--new-table",
        unique("Ids"),
        file,
        "--match-id",
        "Code",
        "--yes",
      ]);
    expect(fresh.code).toBe(2);
    expect(writes).toEqual([]);
    expect(await rowsOf(item, "lines")).toEqual([]);
  });

  it("makes a new table under a key, and a second run against that table finds its rows by the key", async () => {
    const file = write("keyed.csv", WINES);
    const first = await importing(c.cli, [
      "--new-table",
      unique("Keyed"),
      file,
      "--match-key",
      "Name",
      "--yes",
    ]);
    expect(first.code).toBe(0);
    expect(first.run.report).toMatchObject({ created: 3, complete: true });
    const table = first.run.report!.table!;
    const again = await importing(c.cli, [
      table,
      "table",
      file,
      "--match-key",
      "Name",
      "--yes",
    ]);
    expect(again.code).toBe(0);
    expect(again.run.preview.counts).toEqual({
      new: 0,
      changed: 0,
      unchanged: 3,
      refused: 0,
    });
    expect(await rowsOf(table, "table")).toHaveLength(3);
    const repeated = await importing(c.cli, [
      "--new-table",
      unique("Repeated"),
      write(
        "repeated.csv",
        "Name,Region\nRioja,Spain\nRioja,Chile\nCava,Spain\n",
      ),
      "--match-key",
      "Name",
      "--yes",
    ]);
    expect(repeated.code).toBe(1);
    expect(repeated.run.preview.counts).toMatchObject({ new: 1, refused: 2 });
  });

  it("previews up to five new records with the values the file gives, and exits 1 for a preview that holds a refused record", async () => {
    const wines = await importing(c.cli, [
      "--new-table",
      unique("Samples"),
      write("wines.csv", WINES),
      "--preview",
    ]);
    expect(wines.code).toBe(0);
    expect(wines.run.saved).toBe(false);
    expect(wines.run.preview.samples).toHaveLength(3);
    expect(wines.run.preview.samples[0]).toMatchObject({
      position: "line 2",
      values: { name: "Rioja Reserva", region: "Spain", price: 14.5 },
    });
    const many = ["Code,Name"];
    for (let n = 1; n <= 8; n++) many.push(`M${String(n)},Row ${String(n)}`);
    const eight = await importing(c.cli, [
      "--new-table",
      unique("Samples"),
      write("eight.csv", `${many.join("\n")}\n`),
      "--preview",
    ]);
    expect(eight.run.preview.counts.new).toBe(8);
    expect(eight.run.preview.samples).toHaveLength(5);

    const item = await ledger();
    const file = write("days.csv", "Code,Day\nD1,03/04/2026\n");
    const refused = await importing(c.cli, [
      item,
      "lines",
      file,
      "--match-key",
      "Code",
      "--preview",
    ]);
    expect(refused.code).toBe(1);
    expect(refused.run.preview.counts).toMatchObject({ new: 0, refused: 1 });
    const clean = await importing(c.cli, [
      item,
      "lines",
      file,
      "--match-key",
      "Code",
      "--date-format",
      "Day=DD/MM/YYYY",
      "--preview",
    ]);
    expect(clean.code).toBe(0);
    expect(await rowsOf(item, "lines")).toEqual([]);
  });
});

describe("rows import without a person at the keys", () => {
  it("saves nothing without a terminal or --yes, and says so", async () => {
    const item = await ledger();
    const file = write("k.csv", "Code,Name\nK1,One\n");
    const options = [item, "lines", file, "--match-key", "Code"];

    const plain = await c.cli.run(["rows", "import", ...options]);
    expect(plain.code).toBe(2);
    expect(plain.stderr).toContain("nothing was saved");
    expect(plain.stderr).toContain("--yes");
    expect(await rowsOf(item, "lines")).toEqual([]);

    const json = await importing(c.cli, options);
    expect(json.code).toBe(2);
    expect(json.run.saved).toBe(false);
    expect(json.run.preview.counts.new).toBe(1);
    expect(await rowsOf(item, "lines")).toEqual([]);

    const yes = await importing(c.cli, [...options, "--yes"]);
    expect(yes.code).toBe(0);
    expect(await rowsOf(item, "lines")).toHaveLength(1);
  });

  it("never asks under --json, even at a terminal, and saves nothing without --yes", async () => {
    const item = await ledger();
    const file = write("k.csv", "Code,Name\nK1,One\n");
    const args = ["rows", "import", item, "lines", file, "--match-key", "Code"];
    // The witness: the same command at a terminal without --json asks.
    const asked = await c.cli.runAtTerminal(args, "n");
    expect(asked.stdout).toContain("[y/N]");
    const out = await c.cli.runAtTerminal(["--json", ...args], "y");
    expect(out.code).toBe(2);
    expect(out.stdout).not.toContain("[y/N]");
    expect(out.stdout).toContain("nothing was saved");
    expect(out.stdout).toContain("--yes");
    expect(await rowsOf(item, "lines")).toEqual([]);
  });

  it("asks on a terminal, and saves only on a yes", async () => {
    const item = await ledger();
    const file = write("k.csv", "Code,Name\nK1,One\n");
    const args = ["rows", "import", item, "lines", file, "--match-key", "Code"];
    const declined = await c.cli.runAtTerminal(args, "n");
    expect(declined.code).toBe(0);
    expect(declined.stdout).toContain("[y/N]");
    expect(declined.stdout).toContain("Nothing was saved");
    expect(await rowsOf(item, "lines")).toEqual([]);
    const agreed = await c.cli.runAtTerminal(args, "y");
    expect(agreed.code).toBe(0);
    expect(agreed.stdout).toContain("Saved 1 new");
    expect(await rowsOf(item, "lines")).toHaveLength(1);
  });
});

describe("rows import when an answer is lost", () => {
  it("sends a batch whose answer never came again under its key, and adds no row twice", async () => {
    const item = await ledger();
    let dropped = 0;
    const proxy = await front({
      after: async (method, path) => {
        if (
          method === "POST" &&
          path.endsWith("/tables/lines/rows") &&
          dropped === 0
        ) {
          dropped += 1;
          return true;
        }
      },
    });
    const { code, run } = await importing(c.cli.at(proxy), [
      item,
      "lines",
      write("k.csv", "Code,Name\nK1,One\nK2,Two\nK3,Three\n"),
      "--match-key",
      "Code",
      "--yes",
    ]);
    expect(dropped).toBe(1);
    expect(code).toBe(0);
    expect(run.report).toMatchObject({ complete: true, failed: [] });
    const held = await rowsOf(item, "lines");
    expect(held.map((row) => row.values.code).sort()).toEqual([
      "K1",
      "K2",
      "K3",
    ]);
  });
});

describe("rows import when an answer is lost and none of the write was saved", () => {
  it("sends a write again under the same key and body when its answer was lost and none of it was saved", async () => {
    const item = await ledger();
    const posts: { key: string | undefined; body: string }[] = [];
    const proxy = await front({
      before: async (method, path, sent) => {
        if (method !== "POST" || !path.endsWith("/tables/lines/rows")) return;
        posts.push({
          key: sent.headers["idempotency-key"] as string | undefined,
          body: sent.body,
        });
        // The first send goes nowhere, so Marfa keeps no answer for its key.
        return posts.length === 1;
      },
    });
    const { code, run } = await importing(c.cli.at(proxy), [
      item,
      "lines",
      write("lost.csv", "Code,Name\nK1,One\nK2,Two\nK3,Three\n"),
      "--match-key",
      "Code",
      "--yes",
    ]);
    expect(code).toBe(0);
    expect(posts).toHaveLength(2);
    expect(posts[0]!.key).toBeTruthy();
    expect(posts[1]).toEqual(posts[0]);
    expect(run.report).toMatchObject({ created: 3, failed: [], unsettled: [] });
    expect(await rowsOf(item, "lines")).toHaveLength(3);
  });
});

describe("rows import when the key is refused", () => {
  it("records the rows of a write the key may not make as failed, sends no more, and saves nothing", async () => {
    const item = await ledger();
    const lines = ["Code,Name"];
    for (let n = 1; n <= 1100; n++)
      lines.push(`C${String(n)},Row ${String(n)}`);
    let posts = 0;
    const proxy = await front({
      reply: async (method, path) => {
        if (method !== "POST" || !path.endsWith("/tables/lines/rows")) return;
        posts += 1;
        return {
          status: 403,
          body: {
            error: { code: "forbidden", message: "This key may not write." },
          },
        };
      },
    });
    const out = await c.cli
      .at(proxy)
      .run([
        "--json",
        "rows",
        "import",
        item,
        "lines",
        write("many.csv", `${lines.join("\n")}\n`),
        "--match-key",
        "Code",
        "--yes",
      ]);
    expect(posts).toBe(1);
    expect(out.code).toBe(1);
    expect(out.stderr).toContain("This key may not write.");
    const run = JSON.parse(out.stdout) as Run;
    expect(run.report!.failed).toHaveLength(1000);
    expect(run.report!.unsettled).toEqual([]);
    expect(run.report).toMatchObject({
      created: 0,
      not_attempted: 100,
      complete: false,
    });
    expect(await rowsOf(item, "lines")).toEqual([]);
  });
});

describe("rows import when the resend of a lost write is refused", () => {
  it("leaves the rows of a saved write unsettled where its resend is refused for the credential, the contract or the key", async () => {
    for (const [status, refusal] of [
      [401, "unauthorized"],
      [403, "forbidden"],
      [412, "contract_mismatch"],
      [422, "idempotency_key_reused"],
    ] as const) {
      const item = await ledger();
      let sent = 0;
      let answered = 0;
      const rows = (method: string, path: string) =>
        method === "POST" && path.endsWith("/tables/lines/rows");
      const proxy = await front({
        // The first send is saved and its answer dropped.
        after: async (method, path) => {
          if (!rows(method, path)) return;
          answered += 1;
          return answered === 1;
        },
        reply: async (method, path) => {
          if (!rows(method, path)) return;
          sent += 1;
          if (sent === 1) return;
          return {
            status,
            body: { error: { code: refusal, message: "Refused." } },
          };
        },
      });
      const out = await c.cli
        .at(proxy)
        .run([
          "--json",
          "rows",
          "import",
          item,
          "lines",
          write("resent.csv", "Code,Name\nK1,One\nK2,Two\n"),
          "--match-key",
          "Code",
          "--yes",
        ]);
      expect(sent, refusal).toBe(2);
      expect(out.code, refusal).not.toBe(0);
      const run = JSON.parse(out.stdout) as Run;
      expect(run.report!.unsettled, refusal).toHaveLength(2);
      expect(run.report!.failed, refusal).toEqual([]);
      // The witness: the write the refusal followed had been saved.
      expect(await rowsOf(item, "lines"), refusal).toHaveLength(2);
    }
  });
});

describe("rows import when Marfa asks it to wait", () => {
  const limited = (seconds: number, times: number): Hooks => {
    let sent = 0;
    return {
      reply: async (method, path) => {
        if (method !== "POST" || !path.endsWith("/tables/lines/rows")) return;
        if (sent >= times) return;
        sent += 1;
        return {
          status: 429,
          headers: { "retry-after": String(seconds) },
          body: { error: { code: "rate_limited", message: "Slow down." } },
        };
      },
    };
  };
  const options = (item: string, file: string) => [
    "rows",
    "import",
    item,
    "lines",
    file,
    "--match-key",
    "Code",
    "--yes",
  ];

  it("prints each wait, and sends the batch again after it", async () => {
    const item = await ledger();
    const proxy = await front(limited(1, 1));
    const out = await c.cli
      .at(proxy)
      .run(["--json", ...options(item, write("k.csv", "Code,Name\nK1,One\n"))]);
    expect(out.code).toBe(0);
    expect(out.stderr).toContain("Waiting 1 s before sending again.");
    expect(await rowsOf(item, "lines")).toHaveLength(1);
  });

  it("stops when Marfa asks it to wait more than 5 minutes, and says what it asked", async () => {
    const item = await ledger();
    const proxy = await front(limited(301, 1));
    const started = Date.now();
    const out = await c.cli
      .at(proxy)
      .run(["--json", ...options(item, write("k.csv", "Code,Name\nK1,One\n"))]);
    expect(Date.now() - started).toBeLessThan(60_000);
    expect(out.code).toBe(1);
    expect(out.stderr).not.toContain("Waiting");
    const run = JSON.parse(out.stdout) as Run;
    expect(run.report!.stopped).toContain("301 s");
    expect(run.report).toMatchObject({ created: 0, not_attempted: 1 });
    expect(await rowsOf(item, "lines")).toEqual([]);
  });

  it("ends a wait at Ctrl-C, and sends no more", async () => {
    const item = await ledger();
    const proxy = await front(limited(120, 1));
    const child = c.cli
      .at(proxy)
      .hold(options(item, write("k.csv", "Code,Name\nK1,One\n")));
    let stdout = "";
    child.stdout!.on("data", (chunk: Buffer) => {
      stdout += chunk.toString();
    });
    await new Promise<void>((resolve, reject) => {
      const limit = setTimeout(() => {
        reject(new Error("the import never said it was waiting"));
      }, 30_000);
      child.stderr!.on("data", (chunk: Buffer) => {
        if (chunk.toString().includes("Waiting 120 s")) {
          clearTimeout(limit);
          resolve();
        }
      });
    });
    child.kill("SIGINT");
    const code = await once(child, "close");
    expect(code).toBe(130);
    const run = JSON.parse(stdout) as Run;
    expect(run.report!.stopped).toContain("Ctrl-C");
    expect(run.report).toMatchObject({ created: 0, not_attempted: 1 });
    expect(await rowsOf(item, "lines")).toEqual([]);
  });
});

describe("rows import stopped while the preview is read", () => {
  it("ends a wait while the preview is read at Ctrl-C, and says nothing was saved", async () => {
    const item = await ledger();
    let waits = 0;
    const proxy = await front({
      reply: async (method, path) => {
        if (method !== "GET" || !path.includes("/tables/lines/rows")) return;
        waits += 1;
        return {
          status: 429,
          headers: { "retry-after": "120" },
          body: { error: { code: "rate_limited", message: "Slow down." } },
        };
      },
    });
    const child = c.cli
      .at(proxy)
      .hold([
        "rows",
        "import",
        item,
        "lines",
        write("k.csv", "Code,Name\nK1,One\n"),
        "--match-key",
        "Code",
        "--yes",
      ]);
    let stdout = "";
    child.stdout!.on("data", (chunk: Buffer) => {
      stdout += chunk.toString();
    });
    await new Promise<void>((resolve, reject) => {
      const limit = setTimeout(() => {
        reject(new Error("the import never said it was waiting"));
      }, 30_000);
      child.stderr!.on("data", (chunk: Buffer) => {
        if (chunk.toString().includes("Waiting 120 s")) {
          clearTimeout(limit);
          resolve();
        }
      });
    });
    child.kill("SIGINT");
    const code = await once(child, "close");
    expect(code).toBe(130);
    expect(waits).toBe(1);
    const run = JSON.parse(stdout) as Run;
    expect(run.saved).toBe(false);
    expect(run.report!.stopped).toContain("Ctrl-C");
    expect(run.report!.stopped).toContain("Nothing was saved");
    expect(run.report).toMatchObject({
      created: 0,
      updated: 0,
      not_attempted: 1,
    });
    expect(await rowsOf(item, "lines")).toEqual([]);
  });
});

describe("rows import of a large file that stops", () => {
  const manyRows = (): string => {
    const lines = ["Code,Name"];
    for (let n = 1; n <= 1100; n++)
      lines.push(`C${String(n)},Row ${String(n)}`);
    return `${lines.join("\n")}\n`;
  };

  async function stoppedAfterFirstWrite(args: string[], json = true) {
    let interrupt: (() => Promise<void>) | undefined;
    let posts = 0;
    const proxy = await front({
      after: async (method, path) => {
        if (method !== "POST" || !/\/tables\/(lines|table)\/rows$/.test(path))
          return;
        posts += 1;
        // The answer goes back only once the command has its stop set.
        if (posts === 1) await interrupt!();
      },
    });
    let stdout = "";
    const child = c.cli
      .withEnv(STOP_FAULT)
      .at(proxy)
      .hold(["rows", "import", ...args, "--yes"], { json });
    interrupt = interrupter(child);
    child.stdout!.on("data", (chunk: Buffer) => {
      stdout += chunk.toString();
    });
    const code = await once(child, "close");
    expect(posts).toBe(1);
    return { code, stdout };
  }

  it("stops at Ctrl-C after the first batch, reports what was saved, and a rerun completes it with no duplicates", async () => {
    const item = await ledger();
    const file = write("many.csv", manyRows());
    const options = [item, "lines", file, "--match-key", "Code"];

    const { code, stdout } = await stoppedAfterFirstWrite(options);
    expect(code).toBe(130);
    const stopped = JSON.parse(stdout) as Run;
    expect(stopped.report).toMatchObject({
      created: 1000,
      not_attempted: 100,
      complete: false,
    });
    expect(stopped.report!.stopped).toContain("Ctrl-C");
    expect(stopped.report!.undo.row_batches).toHaveLength(1);
    expect(await rowsOf(item, "lines")).toHaveLength(1000);

    const rerun = await importing(c.cli, [...options, "--yes"]);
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

  it("prints the command that runs a stopped import again when it holds a key, as text and as the report's finish", async () => {
    const item = await ledger();
    const file = write("many.csv", manyRows());
    const options = [item, "lines", file, "--match-key", "Code"];

    const asJson = await stoppedAfterFirstWrite(options);
    const finish = (JSON.parse(asJson.stdout) as Run).report!.finish!;
    expect(finish.command).toBe(
      `marfa rows import ${item} lines ${file} --match-key Code --yes`,
    );
    expect(finish.note).toContain("found again by the key");

    const other = await ledger();
    const asText = await stoppedAfterFirstWrite(
      [other, "lines", write("more.csv", manyRows()), "--match-key", "Code"],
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

  it("says that a stopped import with no key would add the saved rows again, and prints no command", async () => {
    const item = await ledger();
    const { code, stdout } = await stoppedAfterFirstWrite([
      item,
      "lines",
      write("many.csv", manyRows()),
    ]);
    expect(code).toBe(130);
    const stopped = JSON.parse(stdout) as Run;
    expect(stopped.report).toMatchObject({ created: 1000, not_attempted: 100 });
    expect(stopped.report!.finish!.command).toBeNull();
    expect(stopped.report!.finish!.note).toContain("would add them again");
    expect(stopped.report!.finish!.note).toContain("--match-key");
  });

  it("prints the command that runs a stopped import into a new table against the table it made, and a rerun finds the columns by header", async () => {
    const file = write("many.csv", manyRows());
    const { code, stdout } = await stoppedAfterFirstWrite([
      "--new-table",
      unique("Stopped"),
      file,
      "--match-key",
      "Code",
    ]);
    expect(code).toBe(130);
    const stopped = JSON.parse(stdout) as Run;
    const table = stopped.report!.table!;
    trackItem(c.ctx, table);
    expect(stopped.report).toMatchObject({ created: 1000, not_attempted: 100 });
    expect(stopped.report!.finish!.command).toBe(
      `marfa rows import ${table} table ${file} --match-key Code --yes`,
    );

    const rerun = await importing(c.cli, [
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

  it("says to start again, and prints no command, when a stopped new table takes its row ids from the file's id column", async () => {
    const lines = ["id,Name"];
    for (let n = 1; n <= 1100; n++) lines.push(`${uuidv7()},Row ${String(n)}`);
    const { code, stdout } = await stoppedAfterFirstWrite([
      "--new-table",
      unique("Ids"),
      write("ids.csv", `${lines.join("\n")}\n`),
    ]);
    expect(code).toBe(130);
    const stopped = JSON.parse(stdout) as Run;
    trackItem(c.ctx, stopped.report!.table!);
    expect(stopped.report).toMatchObject({ created: 1000, not_attempted: 100 });
    expect(stopped.report!.finish!.command).toBeNull();
    expect(stopped.report!.finish!.note).toContain("commands above");
    expect(stopped.report!.finish!.note).toContain(
      `marfa items trash ${stopped.report!.table!}`,
    );
    expect(stopped.report!.finish!.note).toContain("same command");
  });

  it("names a header too long to be found by its label, so a rerun against the table it made completes the import", async () => {
    const long = `${"Quarterly ".repeat(12)}total`;
    const lines = [`Code,${long}`];
    for (let n = 1; n <= 1100; n++) lines.push(`C${String(n)},${String(n)}`);
    const file = write("long.csv", `${lines.join("\n")}\n`);
    const { code, stdout } = await stoppedAfterFirstWrite([
      "--new-table",
      unique("Long header"),
      file,
      "--match-key",
      "Code",
    ]);
    expect(code).toBe(130);
    const stopped = JSON.parse(stdout) as Run;
    const table = stopped.report!.table!;
    trackItem(c.ctx, table);
    const command = stopped.report!.finish!.command!;
    const named = /--map '([^']+)'/.exec(command);
    expect(named).not.toBeNull();
    expect(named![1]!.startsWith(long)).toBe(true);

    const without = await importing(c.cli, [
      table,
      "table",
      file,
      "--match-key",
      "Code",
      "--yes",
    ]);
    expect(without.code).not.toBe(0);
    expect(without.run.report).toBeUndefined();

    const rerun = await importing(c.cli, [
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

describe("rows import when the table's make has no answer, or is refused", () => {
  const FILE = "Code,Name\nK1,One\nK2,Two\n";

  it("names the table as maybe made and says to check it, and prints no command, when no answer says whether it was", async () => {
    let made = false;
    const proxy = await front({
      after: async (method, path) => {
        if (method === "POST" && path === "/items" && !made) {
          made = true;
          return true;
        }
      },
      before: async (method, path) => {
        // Every read after the lost answer is lost too, so nothing settles it.
        if (made && method === "GET" && path.startsWith("/items/")) return true;
      },
    });
    const { code, run } = await importing(c.cli.at(proxy), [
      "--new-table",
      unique("Maybe"),
      write("maybe.csv", FILE),
      "--match-key",
      "Code",
      "--yes",
    ]);
    expect(made).toBe(true);
    expect(code).toBe(1);
    const report = run.report!;
    expect(report.table).toBeNull();
    expect(report.table_maybe).not.toBeNull();
    expect(report.finish!.command).toBeNull();
    expect(report.finish!.note).toContain(
      `marfa items get ${report.table_maybe!}`,
    );
    // The witness: the table the CLI could not confirm was made.
    const held = await c.cli.json<ItemEnvelope>([
      "items",
      "get",
      report.table_maybe!,
    ]);
    expect(held.item.id).toBe(report.table_maybe);
  });

  it("prints the command that makes the table again when Marfa refused to make it", async () => {
    const proxy = await front({
      reply: async (method, path) => {
        if (method === "POST" && path === "/items")
          return {
            status: 422,
            body: { error: { code: "validation_error", message: "Not now." } },
          };
      },
    });
    const file = write("refused.csv", FILE);
    const { code, run } = await importing(c.cli.at(proxy), [
      "--new-table",
      "Refused list",
      file,
      "--match-key",
      "Code",
      "--yes",
    ]);
    expect(code).toBe(1);
    const report = run.report!;
    expect(report.table).toBeNull();
    expect(report.table_maybe).toBeNull();
    expect(report.finish!.command).toBe(
      `marfa rows import --new-table 'Refused list' ${file} --match-key Code --yes`,
    );
    expect(report.finish!.note).toContain("No table was made");
  });
});

describe("rows export", () => {
  const formats = ["csv", "tsv", "json", "jsonl"] as const;

  it("writes each format and reads each back as nothing to change", async () => {
    const table = await wineTable();
    const original = await rowsOf(table, "table");
    for (const format of formats) {
      const path = join(dir, `${randomUUID()}.${format}`);
      const written = await c.cli.json<Exported>([
        "rows",
        "export",
        table,
        "table",
        "--format",
        format,
        "--output",
        path,
      ]);
      expect(written).toMatchObject({ records: 3, format, output: path });
      const back = await importing(c.cli, [table, "table", path, "--yes"]);
      expect(back.code, format).toBe(0);
      expect(back.run.preview.counts, format).toEqual({
        new: 0,
        changed: 0,
        unchanged: 3,
        refused: 0,
      });
      expect(back.run.report!.undo.row_batches, format).toEqual([]);
    }
    expect(await rowsOf(table, "table")).toEqual(original);
  });

  it("writes to standard output when no file is named, and the report to standard error", async () => {
    const table = await wineTable();
    const path = join(dir, `${randomUUID()}.csv`);
    await c.cli.json(["rows", "export", table, "table", "--output", path]);
    const out = await c.cli.run(["rows", "export", table, "table"]);
    expect(out.code).toBe(0);
    expect(out.stdout).toBe(readFileSync(path, "utf8"));
    expect(out.stdout.split("\r\n")[0]).toBe("id,name,region,price,vintage");
    expect(out.stderr).toContain("Exported 3 rows");
  });

  it("counts the cells a spreadsheet may run as formulas, and guards them on request", async () => {
    const item = await ledger();
    await c.cli.json([
      "rows",
      "put",
      item,
      "lines",
      "--values",
      JSON.stringify({ code: "F1", name: "=1+1" }),
    ]);
    const plain = join(dir, `${randomUUID()}.csv`);
    const guarded = join(dir, `${randomUUID()}.csv`);
    const open = await c.cli.json<Exported>([
      "rows",
      "export",
      item,
      "lines",
      "--output",
      plain,
    ]);
    expect(open).toMatchObject({ formula_cells: 1, guarded_cells: 0 });
    expect(readFileSync(plain, "utf8")).toContain(",=1+1,");
    const safe = await c.cli.json<Exported>([
      "rows",
      "export",
      item,
      "lines",
      "--output",
      guarded,
      "--guard-formulas",
    ]);
    expect(safe).toMatchObject({ guarded_cells: 1 });
    expect(readFileSync(guarded, "utf8")).toContain(",'=1+1,");
    const asJson = await c.cli.json<Exported>([
      "rows",
      "export",
      item,
      "lines",
      "--format",
      "json",
      "--output",
      join(dir, `${randomUUID()}.json`),
    ]);
    expect(asJson.formula_cells).toBe(1);
  });

  it("refuses --guard-formulas for JSON and JSON Lines, and writes nothing", async () => {
    const item = await ledger();
    // The witness: the same options write a guarded CSV file.
    const csv = join(dir, `${randomUUID()}.csv`);
    await c.cli.json([
      "rows",
      "export",
      item,
      "lines",
      "--output",
      csv,
      "--guard-formulas",
    ]);
    expect(existsSync(csv)).toBe(true);
    for (const format of ["json", "jsonl"]) {
      const path = join(dir, `${randomUUID()}.${format}`);
      const refused = await c.cli.refused([
        "rows",
        "export",
        item,
        "lines",
        "--format",
        format,
        "--output",
        path,
        "--guard-formulas",
      ]);
      expect(refused.code, format).toBe(1);
      expect(existsSync(path), format).toBe(false);
    }
  });

  it("leaves the file it was asked to write as it was when a page of rows cannot be read", async () => {
    const item = await ledger();
    const lines = ["Code,Name"];
    for (let n = 1; n <= 1100; n++)
      lines.push(`C${String(n)},Row ${String(n)}`);
    const made = await importing(c.cli, [
      item,
      "lines",
      write("many.csv", `${lines.join("\n")}\n`),
      "--match-key",
      "Code",
      "--yes",
    ]);
    expect(made.run.report).toMatchObject({ created: 1100, complete: true });
    const path = join(dir, `${randomUUID()}.csv`);
    writeFileSync(path, "kept");

    const whole = await c.cli.run([
      "rows",
      "export",
      item,
      "lines",
      "--output",
      path,
    ]);
    expect(whole.code).toBe(0);
    expect(readFileSync(path, "utf8").split("\r\n")).toHaveLength(1102);

    writeFileSync(path, "kept");
    const proxy = await front({
      before: async (method, url) =>
        method === "GET" && url.includes("/rows") && url.includes("cursor="),
    });
    const broken = await c.cli
      .at(proxy)
      .run(["rows", "export", item, "lines", "--output", path]);
    expect(broken.code).not.toBe(0);
    expect(readFileSync(path, "utf8")).toBe("kept");
  });
});
