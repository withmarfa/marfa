import { spawnSync } from "node:child_process";
import { randomUUID } from "node:crypto";
import { existsSync } from "node:fs";
import { join } from "node:path";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { cleanup, trackItem, trackType } from "../../utils/setup.js";
import { tempFolder } from "../../utils/temp-folder.js";
import { cliContext, unique } from "./harness.js";
import type { CliContext, ItemEnvelope } from "./harness.js";
import { transferKit } from "./transfer-support.js";
import type { Kit } from "./transfer-support.js";

/**
 * What `marfa rows import` reads from a file and what it refuses, with
 * made-up data: the file's format, encoding, headers and size, how a value
 * becomes a column's value, and what a blank cell does.
 */

interface Row {
  id: string;
  values: Record<string, unknown>;
}

/**
 * A workbook of the sheets given, each a list of rows. A cell is a text or a
 * number, or one of `{ date: serial }` (a number the date format shows),
 * `{ formula, result }` (a formula with the result the file saved, or none) and
 * `{ error }` (an error cell).
 */
const WORKBOOK = `
import sys, json, zipfile
path, sheets = sys.argv[1], json.loads(sys.argv[2])
def cell(ref, value):
    if isinstance(value, dict):
        if "date" in value:
            return '<c r="%s" s="1"><v>%s</v></c>' % (ref, value["date"])
        if "formula" in value:
            saved = "" if value.get("result") is None else "<v>%s</v>" % value["result"]
            return '<c r="%s"><f>%s</f>%s</c>' % (ref, value["formula"], saved)
        return '<c r="%s" t="e"><v>%s</v></c>' % (ref, value["error"])
    if isinstance(value, (int, float)):
        return '<c r="%s"><v>%s</v></c>' % (ref, value)
    return '<c r="%s" t="inlineStr"><is><t>%s</t></is></c>' % (ref, value)
def sheet(rows):
    body = ""
    for r, row in enumerate(rows, 1):
        body += '<row r="%d">' % r + "".join(cell(chr(65 + c) + str(r), v) for c, v in enumerate(row)) + "</row>"
    return '<?xml version="1.0"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>' + body + "</sheetData></worksheet>"
names = list(sheets)
with zipfile.ZipFile(path, "w") as z:
    z.writestr("[Content_Types].xml", '<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/>' + "".join('<Override PartName="/xl/worksheets/sheet%d.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>' % (i + 1) for i in range(len(names))) + "</Types>")
    z.writestr("_rels/.rels", '<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>')
    z.writestr("xl/workbook.xml", '<?xml version="1.0"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets>' + "".join('<sheet name="%s" sheetId="%d" r:id="rId%d"/>' % (n, i + 1, i + 1) for i, n in enumerate(names)) + "</sheets></workbook>")
    z.writestr("xl/_rels/workbook.xml.rels", '<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">' + "".join('<Relationship Id="rId%d" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet%d.xml"/>' % (i + 1, i + 1) for i in range(len(names))) + '<Relationship Id="rId99" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/></Relationships>')
    z.writestr("xl/styles.xml", '<?xml version="1.0"?><styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><cellXfs count="2"><xf numFmtId="0"/><xf numFmtId="14" applyNumberFormat="1"/></cellXfs></styleSheet>')
    for i, n in enumerate(names):
        z.writestr("xl/worksheets/sheet%d.xml" % (i + 1), sheet(sheets[n]))
`;

let c: CliContext;
let dir: string;
let ledgerType: string;
let k: Kit;

const write = (name: string, text: string | Buffer) => k.write(name, text);
const importing = (args: string[]) => k.importing("rows", c.cli, args);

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

async function rowsOf(item: string): Promise<Record<string, unknown>[]> {
  const listed = await c.cli.json<{ data: Row[] }>([
    "rows",
    "list",
    item,
    "lines",
    "--limit",
    "1000",
    "--all",
  ]);
  return listed.data.map((row) => row.values);
}

type Cell =
  | string
  | number
  | { date: number }
  | { formula: string; result?: number }
  | { error: string };

function workbook(sheets: Record<string, Cell[][]>): string {
  const path = join(dir, `${randomUUID()}.xlsx`);
  const made = spawnSync("python3", [
    "-I",
    "-c",
    WORKBOOK,
    path,
    JSON.stringify(sheets),
  ]);
  expect(made.status, String(made.stderr)).toBe(0);
  return path;
}

beforeAll(async () => {
  c = await cliContext("transfer-files");
  dir = tempFolder("marfa-cli-transfer-files-");
  k = transferKit(c, dir);
  ledgerType = `user.${unique("cli-files-ledger")}`;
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
            qty: { type: "integer" },
            amount: { type: "number" },
            day: { type: "date" },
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

describe("rows import reads a file", () => {
  it("reads TSV, JSON and JSON Lines files by their extension, and a format that is named over a name that says none", async () => {
    const item = await ledger();
    const options = [item, "lines", "--match-key", "Code", "--yes"];
    const files = [
      write("a.tsv", "Code\tName\nT1\tFrom tsv\n"),
      write("b.json", JSON.stringify([{ Code: "J1", Name: "From json" }])),
      write("c.jsonl", '{"Code":"L1","Name":"From lines"}\n'),
    ];
    for (const file of files) {
      const { code } = await importing([...options, file]);
      expect(code, file).toBe(0);
    }
    const named = write("d.txt", "Code\tName\nN1\tFrom a named format\n");
    const unnamed = await importing([...options, named]);
    expect(unnamed.code).toBe(2);
    expect(await rowsOf(item)).toHaveLength(3);
    const given = await importing([...options, named, "--format", "tsv"]);
    expect(given.code).toBe(0);
    expect((await rowsOf(item)).map((row) => row.code).sort()).toEqual([
      "J1",
      "L1",
      "N1",
      "T1",
    ]);
  });

  it("reads a workbook, asks for its sheet when it has several, and keeps a number and a text as they are", async () => {
    const item = await ledger();
    const file = workbook({
      Lines: [
        ["Code", "Name", "Qty", "Amount"],
        ["W1", "Bolts", 12, 2.5],
      ],
      Spare: [["Code"], ["W2"]],
    });
    const options = [item, "lines", file, "--yes"];
    const unnamed = await importing(options);
    expect(unnamed.code).toBe(1);
    expect(await rowsOf(item)).toEqual([]);
    const { code } = await importing([...options, "--sheet", "Lines"]);
    expect(code).toBe(0);
    expect(await rowsOf(item)).toEqual([
      { code: "W1", name: "Bolts", qty: 12, amount: 2.5 },
    ]);
  });

  it("reads an Excel date and a formula's saved result, and refuses an error cell with its reason while it saves the other record", async () => {
    const item = await ledger();
    const file = workbook({
      Lines: [
        ["Code", "Name", "Qty", "Amount", "Day"],
        ["X1", "Bolts", 12, { formula: "C2*2.5", result: 30 }, { date: 46023 }],
        ["X2", "Nuts", 4, { error: "#DIV/0!" }, { date: 46024 }],
        ["X3", "Washers", 2, { formula: "C4*2.5" }, { date: 46025 }],
      ],
    });
    const { code, run } = await importing([
      item,
      "lines",
      "--match-key",
      "Code",
      file,
      "--yes",
    ]);
    expect(code).toBe(1);
    expect(run.preview.counts).toEqual({
      new: 1,
      changed: 0,
      unchanged: 0,
      refused: 2,
    });
    expect(run.report).toMatchObject({ created: 1 });
    const reasons = run.report!.refused.map((one) => one.reasons.join(" "));
    expect(reasons[0]).toContain("Amount");
    expect(reasons[0]).toContain("#DIV/0!");
    expect(reasons[1]).toContain("Amount");
    expect(reasons[1]).toContain("never saved its result");
    expect(await rowsOf(item)).toEqual([
      { code: "X1", name: "Bolts", qty: 12, amount: 30, day: "2026-01-01" },
    ]);
  });

  it("reads a file in the encoding it is named in, ignores a byte order mark, and refuses a file that is not in the encoding it is read as", async () => {
    const item = await ledger();
    const latin = Buffer.concat([
      Buffer.from("Code,Name\nE1,Caf"),
      Buffer.from([0xe9]),
      Buffer.from("\n"),
    ]);
    const options = [item, "lines", "--match-key", "Code", "--yes"];
    const refused = await importing([...options, write("latin.csv", latin)]);
    expect(refused.code).toBe(1);
    expect(await rowsOf(item)).toEqual([]);
    const named = await importing([
      ...options,
      write("latin.csv", latin),
      "--encoding",
      "windows-1252",
    ]);
    expect(named.code).toBe(0);
    const marked = await importing([
      ...options,
      write(
        "bom.csv",
        Buffer.concat([
          Buffer.from([0xef, 0xbb, 0xbf]),
          Buffer.from("Code,Name\nB1,With a mark\n"),
        ]),
      ),
    ]);
    expect(marked.code).toBe(0);
    expect(await rowsOf(item)).toEqual(
      expect.arrayContaining([
        { code: "E1", name: "Café" },
        { code: "B1", name: "With a mark" },
      ]),
    );
  });

  it("refuses --sheet for a file that is not a workbook and --encoding for a workbook, as a usage error that saves nothing", async () => {
    const item = await ledger();
    const options = [item, "lines", "--match-key", "Code", "--yes"];
    const text = write("one.csv", "Code,Name\nS1,Text\n");
    const book = workbook({
      Lines: [
        ["Code", "Name"],
        ["S2", "Book"],
      ],
    });
    const sheet = await importing([...options, text, "--sheet", "Lines"]);
    expect(sheet.code).toBe(2);
    expect(sheet.stderr).toContain("--sheet");
    const encoding = await importing([
      ...options,
      book,
      "--encoding",
      "windows-1252",
    ]);
    expect(encoding.code).toBe(2);
    expect(encoding.stderr).toContain("--encoding");
    expect(await rowsOf(item)).toEqual([]);
    // The witnesses: each flag fits the kind of file it names.
    const sheeted = await importing([...options, book, "--sheet", "Lines"]);
    expect(sheeted.code).toBe(0);
    const encoded = await importing([
      ...options,
      text,
      "--encoding",
      "windows-1252",
    ]);
    expect(encoded.code).toBe(0);
    expect(await rowsOf(item)).toHaveLength(2);
  });

  it("refuses a header row that leaves a column unnamed or names one twice, and saves nothing", async () => {
    const item = await ledger();
    const empty = await importing([
      item,
      "lines",
      "--yes",
      write("empty.csv", "Code,,Name\nH1,x,Empty header\n"),
    ]);
    expect(empty.code).toBe(1);
    const twice = await importing([
      item,
      "lines",
      "--yes",
      write("twice.csv", "Code,Name,Name\nH2,One,Two\n"),
    ]);
    expect(twice.code).toBe(1);
    expect(await rowsOf(item)).toEqual([]);
  });

  it("refuses a file with no key for a table that already holds rows, rather than add every record again", async () => {
    const item = await ledger();
    const file = write("again.csv", "Code,Name\nA1,One\n");
    const first = await importing([item, "lines", file, "--yes"]);
    expect(first.code).toBe(0);
    const again = await importing([item, "lines", file, "--yes"]);
    expect(again.code).toBe(1);
    expect(again.stderr).toContain("add");
    expect(await rowsOf(item)).toEqual([{ code: "A1", name: "One" }]);
  });

  it("refuses a column that matches no column of the table until it is mapped or skipped, and names it", async () => {
    const item = await ledger();
    const file = write("extra.csv", "Code,Name,Remark\nM1,One,Hello\n");
    const options = [item, "lines", file, "--yes"];
    const refused = await importing(options);
    expect(refused.code).toBe(1);
    expect(refused.stderr).toContain("Remark");
    expect(await rowsOf(item)).toEqual([]);

    const skipped = await importing([...options, "--skip", "Remark"]);
    expect(skipped.code).toBe(0);
    expect(skipped.run.preview.columns).toContainEqual({
      header: "Remark",
      to: null,
    });
    const mapped = await importing([
      item,
      "lines",
      write("extra.csv", "Code,Name,Remark\nM2,Two,Mapped\n"),
      "--map",
      "Remark=note",
      "--match-key",
      "Code",
      "--yes",
    ]);
    expect(mapped.code).toBe(0);
    expect(await rowsOf(item)).toEqual(
      expect.arrayContaining([
        { code: "M1", name: "One" },
        { code: "M2", name: "Two", note: "Mapped" },
      ]),
    );
  });

  it("refuses each record whose value does not fit its column, and says which, while it saves the others", async () => {
    const item = await ledger();
    const { code, run } = await importing([
      item,
      "lines",
      "--yes",
      write(
        "values.csv",
        [
          "Code,Qty,Amount,Day",
          "V1,2,3.5,2026-02-28",
          "V2,2.5,1,2026-02-28",
          "V3,1,twelve,2026-02-28",
          "V4,1,1,2026-02-30",
          "",
        ].join("\n"),
      ),
    ]);
    expect(code).toBe(1);
    expect(run.preview.counts).toMatchObject({ new: 1, refused: 3 });
    const reasons = run.report!.refused.map((record) =>
      record.reasons.join(" "),
    );
    expect(reasons[0]).toContain("Qty");
    expect(reasons[1]).toContain("Amount");
    expect(reasons[2]).toContain("Day");
    expect(await rowsOf(item)).toEqual([
      { code: "V1", qty: 2, amount: 3.5, day: "2026-02-28" },
    ]);
  });

  it("refuses a file of more than 100,000 records before it saves any", async () => {
    const item = await ledger();
    const lines = ["Code"];
    for (let n = 0; n <= 100_000; n++) lines.push(`R${String(n)}`);
    const { code } = await importing([
      item,
      "lines",
      "--yes",
      write("big.csv", `${lines.join("\n")}\n`),
    ]);
    expect(code).toBe(1);
    expect(await rowsOf(item)).toEqual([]);
  });

  it("refuses a file of more than 64 MiB, and saves nothing", async () => {
    const item = await ledger();
    const { code, stderr } = await importing([
      item,
      "lines",
      "--yes",
      write("huge.csv", Buffer.alloc(64 * 1024 * 1024 + 1, 0x61)),
    ]);
    expect(code).toBe(1);
    expect(stderr).toContain("bytes");
    expect(await rowsOf(item)).toEqual([]);
  });

  it("leaves a value a blank cell would clear as it is, unless --blanks clear says to clear it", async () => {
    const item = await ledger();
    const options = [item, "lines", "--match-key", "Code", "--yes"];
    await importing([
      ...options,
      write("full.csv", "Code,Name,Note\nB1,Kept,Old note\n"),
    ]);
    const blank = write("blank.csv", "Code,Name,Note\nB1,Kept,\n");
    const skipped = await importing([...options, blank]);
    expect(skipped.code).toBe(0);
    expect(skipped.run.report).toMatchObject({ updated: 0, unchanged: 1 });
    expect(await rowsOf(item)).toEqual([
      { code: "B1", name: "Kept", note: "Old note" },
    ]);
    const cleared = await importing([...options, blank, "--blanks", "clear"]);
    expect(cleared.run.report).toMatchObject({ updated: 1 });
    expect(await rowsOf(item)).toEqual([{ code: "B1", name: "Kept" }]);
  });
});

describe("rows import into a new table", () => {
  it("makes each column of the kind its values fit, or the kind --kind names, and keeps a leading zero", async () => {
    const file = write(
      "kinds.csv",
      "Name,Count,Price,Opened,Code\nAlpha,3,2.5,2026-01-31,007\nBeta,4,3,2026-02-01,008\n",
    );
    const inferred = await importing([
      "--new-table",
      unique("Kinds"),
      file,
      "--preview",
    ]);
    expect(inferred.code).toBe(0);
    expect(inferred.run.preview.new_table?.columns).toEqual([
      "name (string)",
      "count (integer)",
      "price (number)",
      "opened (date)",
      "code (string)",
    ]);
    const named = await importing([
      "--new-table",
      unique("Kinds"),
      file,
      "--kind",
      "Count=number",
      "--yes",
    ]);
    expect(named.code).toBe(0);
    expect(named.run.preview.new_table?.columns).toContain("count (number)");
    const rows = await c.cli.json<{ data: Row[] }>([
      "rows",
      "list",
      named.run.report!.table!,
      "table",
      "--all",
    ]);
    expect(rows.data.map((row) => row.values.code).sort()).toEqual([
      "007",
      "008",
    ]);
  });
});

describe("rows import into a new table with dates", () => {
  it("says how to make a text column that reads as dates a date column, and makes one under --kind and --date-format", async () => {
    const file = write(
      "dates.csv",
      "Name,Due,Seen\nAlpha,25/04/2026,03/04/2026\nBeta,03/05/2026,04/03/2026\n",
    );
    const preview = await importing([
      "--new-table",
      unique("Dates"),
      file,
      "--preview",
    ]);
    expect(preview.code).toBe(0);
    expect(preview.run.preview.new_table?.columns).toEqual([
      "name (string)",
      "due (string)",
      "seen (string)",
    ]);
    expect(preview.run.preview.column_hints).toEqual([
      { header: "Due", column: "due", date_layouts: ["DD/MM/YYYY"] },
      {
        header: "Seen",
        column: "seen",
        date_layouts: ["DD/MM/YYYY", "MM/DD/YYYY"],
      },
    ]);
    const text = await c.cli.run([
      "rows",
      "import",
      "--new-table",
      unique("Dates"),
      file,
      "--preview",
    ]);
    expect(text.stdout).toContain(
      "Due looks like dates (DD/MM/YYYY): add --kind Due=date --date-format Due=DD/MM/YYYY to make it a date column.",
    );
    expect(text.stdout).toContain(
      "Seen looks like dates, but the file does not say whether they are DD/MM/YYYY or MM/DD/YYYY",
    );

    const made = await importing([
      "--new-table",
      unique("Dates"),
      file,
      "--kind",
      "Due=date",
      "--date-format",
      "Due=DD/MM/YYYY",
      "--preview",
    ]);
    expect(made.run.preview.new_table?.columns).toContain("due (date)");
    expect(made.run.preview.column_hints.map((hint) => hint.header)).toEqual([
      "Seen",
    ]);
  });
});

describe("rows export", () => {
  it("refuses to write a workbook, whether the format or the file name asks for one, and writes nothing", async () => {
    const item = await ledger();
    const path = join(dir, `${randomUUID()}.xlsx`);
    const refused = await c.cli.refused([
      "rows",
      "export",
      item,
      "lines",
      "--output",
      path,
    ]);
    expect(refused.code).toBe(1);
    expect(existsSync(path)).toBe(false);
    const named = await c.cli.refused([
      "rows",
      "export",
      item,
      "lines",
      "--format",
      "xlsx",
    ]);
    expect(named.code).toBe(2);
  });
});
