import { randomUUID } from "node:crypto";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { cleanup, trackItem, trackType, trackView } from "../../utils/setup.js";
import { tempFolder } from "../../utils/temp-folder.js";
import { cliContext, unique } from "./harness.js";
import type { Cli, CliContext, ItemEnvelope } from "./harness.js";
import { transferKit } from "./transfer-support.js";
import type { Exported, Hooks, Kit } from "./transfer-support.js";

/**
 * `marfa items import` and `marfa items export` move the items of one type
 * through files, with made-up data: a shelf of books.
 */

interface Listed {
  data: { id: string; properties: Record<string, unknown> }[];
  next_cursor: string | null;
}

const BOOKS = [
  "ID,Title,Author,Year",
  "1,Dune,Frank Herbert,1965",
  "2,Emma,Jane Austen,1815",
  "",
].join("\n");

let c: CliContext;
let dir: string;
let bookType: string;
let roundType: string;
let k: Kit;

const write = (name: string, text: string | Buffer) => k.write(name, text);
const front = (hooks: Hooks = {}) => k.front(hooks);
const importing = (cli: Cli, args: string[]) => k.importing("items", cli, args);

/** The source an import named `name` writes the books under. */
const sourceOf = (name: string, type = bookType) => `import:${type}/${name}`;

async function held(source: string): Promise<Listed["data"]> {
  const listed = await c.cli.json<Listed>([
    "items",
    "list",
    "--type",
    bookType,
    "--source",
    source,
    "--limit",
    "100",
  ]);
  return listed.data;
}

beforeAll(async () => {
  c = await cliContext("items-transfer");
  dir = tempFolder("marfa-cli-items-transfer-");
  k = transferKit(c, dir);
  bookType = `user.${unique("cli-xfer-book")}`;
  await c.cli.json([
    "types",
    "register",
    "--body",
    JSON.stringify({
      id: bookType,
      fields: {
        title: { type: "string" },
        author: { type: "string" },
        year: { type: "integer" },
      },
    }),
  ]);
  trackType(c.ctx, bookType);
  roundType = `user.${unique("cli-xfer-round")}`;
  await c.cli.json([
    "types",
    "register",
    "--body",
    JSON.stringify({
      id: roundType,
      fields: {
        title: { type: "string" },
        author: { type: "string" },
        year: { type: "integer" },
      },
    }),
  ]);
  trackType(c.ctx, roundType);
});

afterAll(async () => {
  k.close();
  await cleanup(c.ctx);
});

describe("items import under a key and a name", () => {
  it("imports books under a key and a name twice, and the second time changes nothing", async () => {
    const name = unique("books");
    const options = [
      "--type",
      bookType,
      "--as",
      name,
      "--match-key",
      "ID",
      "--yes",
    ];
    const first = await importing(c.cli, [
      ...options,
      write("books.csv", BOOKS),
    ]);
    expect(first.code).toBe(0);
    expect(first.run.report).toMatchObject({
      created: 2,
      updated: 0,
      complete: true,
    });
    expect(first.run.report!.undo.created_items).toHaveLength(2);
    const made = await c.cli.json<ItemEnvelope>([
      "items",
      "get",
      first.run.report!.undo.created_items[0]!,
    ]);
    expect(made.item).toMatchObject({
      source: sourceOf(name),
      type: bookType,
    });
    expect(["1", "2"]).toContain(made.item.source_id);

    const again = await importing(c.cli, [
      ...options,
      write("books.csv", BOOKS),
    ]);
    expect(again.code).toBe(0);
    expect(again.run.preview.counts).toEqual({
      new: 0,
      changed: 0,
      unchanged: 2,
      refused: 0,
    });
    expect(again.run.report).toMatchObject({ created: 0, updated: 0 });
    expect(again.run.report!.undo.created_items).toEqual([]);
    expect(again.run.report!.undo.changed_items).toEqual([]);
    expect(await held(sourceOf(name))).toHaveLength(2);
  });

  it("keeps two files that both have an ID of 1 apart under different names, and finds an item again only under its own name", async () => {
    const shelf = unique("shelf");
    const atlas = unique("atlas");
    const same = (name: string, title: string) => [
      "--type",
      bookType,
      "--as",
      name,
      "--match-key",
      "ID",
      "--yes",
      write("one.csv", `ID,Title\n1,${title}\n`),
    ];
    const one = await importing(c.cli, same(shelf, "Dune"));
    const two = await importing(c.cli, same(atlas, "Atlas Shrugged"));
    expect(one.run.report).toMatchObject({ created: 1 });
    expect(two.run.report).toMatchObject({ created: 1 });
    expect((await held(sourceOf(shelf)))[0]!.properties.title).toBe("Dune");
    expect((await held(sourceOf(atlas)))[0]!.properties.title).toBe(
      "Atlas Shrugged",
    );

    const edited = await importing(c.cli, same(shelf, "Dune Messiah"));
    expect(edited.run.report).toMatchObject({ created: 0, updated: 1 });
    expect(edited.run.report!.undo.changed_items).toMatchObject([
      { version_before: 1, version_after: 2 },
    ]);
    expect((await held(sourceOf(shelf)))[0]!.properties.title).toBe(
      "Dune Messiah",
    );
    expect((await held(sourceOf(atlas)))[0]!.properties.title).toBe(
      "Atlas Shrugged",
    );
  });

  it("refuses a name that cannot be a source, and each record whose key repeats in the file", async () => {
    const bad = await c.cli.refused([
      "items",
      "import",
      "--type",
      bookType,
      "--as",
      "Not A Name",
      "--yes",
      write("books.csv", BOOKS),
    ]);
    expect(bad.code).toBe(1);

    const name = unique("repeat");
    const { code, run } = await importing(c.cli, [
      "--type",
      bookType,
      "--as",
      name,
      "--match-key",
      "ID",
      "--yes",
      write("repeat.csv", "ID,Title\n1,One\n1,Two\n2,Three\n"),
    ]);
    expect(code).toBe(1);
    expect(run.preview.counts).toMatchObject({ new: 1, refused: 2 });
    expect(
      (await held(sourceOf(name))).map((item) => item.properties.title),
    ).toEqual(["Three"]);
  });

  it("saves nothing without a terminal or --yes, and says so", async () => {
    const name = unique("quiet");
    const options = [
      "items",
      "import",
      "--type",
      bookType,
      "--as",
      name,
      "--match-key",
      "ID",
      write("books.csv", BOOKS),
    ];
    const out = await c.cli.run(options);
    expect(out.code).toBe(2);
    expect(out.stderr).toContain("nothing was saved");
    expect(out.stderr).toContain("--yes");
    expect(await held(sourceOf(name))).toEqual([]);
  });

  it("replaces an item's tags with the file's when nobody tagged the item since the preview", async () => {
    const name = unique("tagged");
    const options = [
      "--type",
      bookType,
      "--as",
      name,
      "--match-key",
      "ID",
      "--yes",
    ];
    const made = await importing(c.cli, [
      ...options,
      write("tags.csv", "ID,Title,Tags\n1,Dune,old\n"),
    ]);
    const id = made.run.report!.undo.created_items[0]!;
    const { code, run } = await importing(c.cli, [
      ...options,
      write("tags.csv", 'ID,Title,Tags\n1,Dune,"classic,scifi"\n'),
    ]);
    expect(code).toBe(0);
    expect(run.report).toMatchObject({ updated: 1, complete: true });
    const after = await c.cli.json<ItemEnvelope>(["items", "get", id]);
    expect(after.metadata?.tags.sort()).toEqual(["classic", "scifi"]);
  });

  it("keeps a tag added after the preview, and reports the item as changed since the preview when the file sets its tags", async () => {
    const name = unique("tagged-meanwhile");
    const options = [
      "--type",
      bookType,
      "--as",
      name,
      "--match-key",
      "ID",
      "--yes",
    ];
    const made = await importing(c.cli, [
      ...options,
      write("tags.csv", "ID,Title,Tags\n1,Dune,old\n2,Emma,old\n"),
    ]);
    expect(made.run.report).toMatchObject({ created: 2 });
    const [dune] = (await held(sourceOf(name))).filter(
      (item) => item.properties.title === "Dune",
    );
    let tagged = false;
    const proxy = await front({
      before: async (method, path) => {
        if (method === "POST" && path === "/items/bulk" && !tagged) {
          tagged = true;
          await c.cli.json([
            "items",
            "tags",
            "add",
            dune!.id,
            "added-meanwhile",
          ]);
        }
      },
    });
    const { code, run } = await importing(c.cli.at(proxy), [
      ...options,
      write(
        "tags.csv",
        'ID,Title,Tags\n1,Dune,"classic,scifi"\n2,Emma,"classic,romance"\n',
      ),
    ]);
    expect(tagged).toBe(true);
    expect(code).toBe(1);
    expect(run.report).toMatchObject({
      updated: 1,
      complete: false,
      changed_since_preview: [{ key: "1" }],
    });
    const after = await c.cli.json<ItemEnvelope>(["items", "get", dune!.id]);
    expect(after.metadata?.tags.sort()).toEqual(["added-meanwhile", "old"]);
    const emma = (await held(sourceOf(name))).find(
      (item) => item.properties.title === "Emma",
    )!;
    const emmaAfter = await c.cli.json<ItemEnvelope>(["items", "get", emma.id]);
    expect(emmaAfter.metadata?.tags.sort()).toEqual(["classic", "romance"]);

    const again = await importing(c.cli, [
      ...options,
      write(
        "tags.csv",
        'ID,Title,Tags\n1,Dune,"classic,scifi"\n2,Emma,"classic,romance"\n',
      ),
    ]);
    expect(again.code).toBe(0);
    expect(again.run.report).toMatchObject({ updated: 1, unchanged: 1 });
  });

  it("keeps a tag added after the preview and still writes the file's other fields when the file leaves the item's tags as the preview read them", async () => {
    const name = unique("tagged-same");
    const options = [
      "--type",
      bookType,
      "--as",
      name,
      "--match-key",
      "ID",
      "--yes",
    ];
    const made = await importing(c.cli, [
      ...options,
      write("tags.csv", "ID,Title,Tags\n1,Dune,old\n"),
    ]);
    expect(made.run.report).toMatchObject({ created: 1 });
    const [dune] = await held(sourceOf(name));
    let tagged = false;
    const proxy = await front({
      before: async (method, path) => {
        if (method === "POST" && path === "/items/bulk" && !tagged) {
          tagged = true;
          await c.cli.json([
            "items",
            "tags",
            "add",
            dune!.id,
            "added-meanwhile",
          ]);
        }
      },
    });
    const { code, run } = await importing(c.cli.at(proxy), [
      ...options,
      write("tags.csv", "ID,Title,Tags\n1,Dune Messiah,old\n"),
    ]);
    expect(tagged).toBe(true);
    expect(code).toBe(0);
    expect(run.report).toMatchObject({
      updated: 1,
      complete: true,
      changed_since_preview: [],
    });
    const after = await c.cli.json<ItemEnvelope>(["items", "get", dune!.id]);
    expect(after.item.properties.title).toBe("Dune Messiah");
    expect(after.metadata?.tags.sort()).toEqual(["added-meanwhile", "old"]);
  });

  it("reports an item as updated when its answer was lost and another writer then changed a field the import did not change", async () => {
    const name = unique("lost-answer");
    const options = [
      "--type",
      bookType,
      "--as",
      name,
      "--match-key",
      "ID",
      "--yes",
    ];
    const made = await importing(c.cli, [
      ...options,
      write("lost.csv", "ID,Title,Author\n1,Dune,Frank Herbert\n"),
    ]);
    expect(made.run.report).toMatchObject({ created: 1 });
    const [dune] = await held(sourceOf(name));
    let dropped = 0;
    let edited = false;
    const proxy = await front({
      after: async (method, path) => {
        // The server saves the write and the answer is dropped, so a read settles it.
        if (method === "POST" && path === "/items/bulk" && dropped === 0) {
          dropped += 1;
          return true;
        }
      },
      before: async (method, path) => {
        if (method === "POST" && path === "/items/bulk-get" && !edited) {
          edited = true;
          const now = await c.cli.json<ItemEnvelope>([
            "items",
            "get",
            dune!.id,
          ]);
          await c.cli.json([
            "items",
            "update",
            dune!.id,
            "--version",
            String(now.item.version),
            "--prop",
            "author=F. Herbert",
          ]);
        }
      },
    });
    const { code, run } = await importing(c.cli.at(proxy), [
      ...options,
      write("lost.csv", "ID,Title,Author\n1,Dune Messiah,Frank Herbert\n"),
    ]);
    expect(dropped).toBe(1);
    expect(edited).toBe(true);
    expect(code).toBe(0);
    expect(run.report).toMatchObject({
      updated: 1,
      complete: true,
      changed_since_preview: [],
    });
    const after = await c.cli.json<ItemEnvelope>(["items", "get", dune!.id]);
    expect(after.item.properties).toMatchObject({
      title: "Dune Messiah",
      author: "F. Herbert",
    });
  });

  it("leaves an item another writer made for a key after the preview as it is, and reports the file's record as changed since the preview", async () => {
    const name = unique("taken");
    const options = [
      "--type",
      bookType,
      "--as",
      name,
      "--match-key",
      "ID",
      "--yes",
    ];
    let made = false;
    const proxy = await front({
      before: async (method, path) => {
        if (method === "POST" && path === "/items/bulk" && !made) {
          made = true;
          const other = await c.cli.json<ItemEnvelope>([
            "items",
            "create",
            "--type",
            bookType,
            "--source",
            sourceOf(name),
            "--source-id",
            "1",
            "--prop",
            "title=Dune, from someone else",
          ]);
          trackItem(c.ctx, other.item.id);
        }
      },
    });
    const { code, run } = await importing(c.cli.at(proxy), [
      ...options,
      write("taken.csv", "ID,Title\n1,Dune\n2,Emma\n"),
    ]);
    expect(made).toBe(true);
    expect(code).toBe(1);
    expect(run.report).toMatchObject({
      created: 1,
      complete: false,
      changed_since_preview: [{ key: "1" }],
    });
    const titles = (await held(sourceOf(name)))
      .map((item) => item.properties.title)
      .sort();
    expect(titles).toEqual(["Dune, from someone else", "Emma"]);
  });
});

describe("items export", () => {
  const formats = ["csv", "tsv", "json", "jsonl"] as const;

  it("writes each format and reads each back as nothing to change", async () => {
    const name = unique("roundtrip");
    await importing(c.cli, [
      "--type",
      roundType,
      "--as",
      name,
      "--match-key",
      "ID",
      "--yes",
      write(
        "books.csv",
        'ID,Title,Author,Year,Tags\n1,Dune,Frank Herbert,1965,"classic,scifi"\n2,Emma,Jane Austen,1815,\n',
      ),
    ]);
    const listed = async () =>
      (
        await c.cli.run([
          "items",
          "export",
          "--type",
          roundType,
          "--format",
          "jsonl",
        ])
      ).stdout;
    const before = await listed();
    expect(before.trim().split("\n")).toHaveLength(2);
    expect(before).toContain("classic");
    for (const format of formats) {
      const path = join(dir, `${randomUUID()}.${format}`);
      const written = await c.cli.json<Exported>([
        "items",
        "export",
        "--type",
        roundType,
        "--format",
        format,
        "--output",
        path,
      ]);
      expect(written, format).toMatchObject({
        records: 2,
        format,
        output: path,
      });
      const back = await importing(c.cli, [
        "--type",
        roundType,
        "--as",
        name,
        "--yes",
        path,
      ]);
      expect(back.code, format).toBe(0);
      expect(back.run.preview.counts, format).toEqual({
        new: 0,
        changed: 0,
        unchanged: 2,
        refused: 0,
      });
    }
    expect(await listed()).toEqual(before);
  });

  it("exports the items of a type to standard output, and the same to a file", async () => {
    const name = unique("shown");
    await importing(c.cli, [
      "--type",
      bookType,
      "--as",
      name,
      "--match-key",
      "ID",
      "--yes",
      write("books.csv", BOOKS),
    ]);
    const out = await c.cli.run([
      "items",
      "export",
      "--type",
      bookType,
      "--format",
      "jsonl",
    ]);
    expect(out.code).toBe(0);
    const lines = out.stdout.trim().split("\n");
    expect(lines.length).toBeGreaterThanOrEqual(2);
    expect(JSON.parse(lines[0]!)).toHaveProperty("title");
    expect(out.stderr).toContain("Exported");
    const csv = await c.cli.run(["items", "export", "--type", bookType]);
    expect(csv.stdout.split("\r\n")[0]).toBe("id,title,author,year,tags");
    const path = join(dir, `${randomUUID()}.jsonl`);
    await c.cli.json([
      "items",
      "export",
      "--type",
      bookType,
      "--format",
      "jsonl",
      "--output",
      path,
    ]);
    expect(readFileSync(path, "utf8")).toBe(out.stdout);
  });
});

describe("items export of what a selection holds", () => {
  /** A type of its own, so a selection holds only what a scenario made. */
  async function shelf(): Promise<string> {
    const id = `user.${unique("cli-xfer-shelf")}`;
    await c.cli.json([
      "types",
      "register",
      "--body",
      JSON.stringify({
        id,
        fields: { title: { type: "string" }, year: { type: "integer" } },
      }),
    ]);
    trackType(c.ctx, id);
    return id;
  }

  async function made(
    type: string,
    title: string,
    year: number,
  ): Promise<string> {
    const created = await c.cli.json<ItemEnvelope>([
      "items",
      "create",
      "--type",
      type,
      "--properties",
      JSON.stringify({ title, year }),
    ]);
    trackItem(c.ctx, created.item.id);
    return created.item.id;
  }

  async function viewOf(query: Record<string, unknown>): Promise<string> {
    const created = await c.cli.json<ItemEnvelope>([
      "views",
      "create",
      "--title",
      unique("Shelf"),
      "--query",
      JSON.stringify(query),
      "--sort",
      JSON.stringify([{ by: "title", direction: "desc" }]),
    ]);
    trackView(c.ctx, created.item.id);
    return created.item.id;
  }

  const titles = (jsonl: string): string[] =>
    jsonl
      .trim()
      .split("\n")
      .map((line) => (JSON.parse(line) as { title: string }).title);

  const exported = (args: string[]) =>
    c.cli.run(["items", "export", ...args, "--format", "jsonl"]);

  it("writes archived items with the active ones and leaves out items in the bin", async () => {
    const type = await shelf();
    const mark = unique("Marked");
    await made(type, "Active", 2001);
    const archived = await made(type, "Archived", 2002);
    const binned = await made(type, "Binned", 2003);
    await made(type, mark, 2004);
    const markedArchived = await made(type, mark, 2005);
    const markedBinned = await made(type, mark, 2006);
    const before = await exported(["--type", type]);
    expect(titles(before.stdout).sort()).toEqual(
      ["Active", "Archived", "Binned", mark, mark, mark].sort(),
    );
    for (const [id, state] of [
      [archived, "archived"],
      [binned, "trashed"],
      [markedArchived, "archived"],
      [markedBinned, "trashed"],
    ] as const)
      await c.cli.json(["items", "transition", id, "--state", state]);
    const after = await exported(["--type", type]);
    expect(after.code).toBe(0);
    expect(titles(after.stdout).sort()).toEqual(
      ["Active", "Archived", mark, mark].sort(),
    );
    // A filter without a type is held to the same states.
    const filtered = await exported([
      "--filter",
      `properties.title eq "${mark}"`,
    ]);
    expect(filtered.code).toBe(0);
    expect(titles(filtered.stdout)).toEqual([mark, mark]);
  });

  it("writes the archived items a view lists and leaves out the states its saved query does not list", async () => {
    const type = await shelf();
    await made(type, "Active", 2001);
    const archived = await made(type, "Archived", 2002);
    await c.cli.json(["items", "transition", archived, "--state", "archived"]);
    const both = await exported(["--view", await viewOf({ types: [type] })]);
    expect(both.code).toBe(0);
    expect(titles(both.stdout)).toEqual(["Archived", "Active"]);
    const active = await exported([
      "--view",
      await viewOf({ types: [type], state: ["active"] }),
    ]);
    expect(active.code).toBe(0);
    expect(titles(active.stdout)).toEqual(["Active"]);
    const kept = await exported([
      "--view",
      await viewOf({ types: [type], state: ["archived"] }),
    ]);
    expect(kept.code).toBe(0);
    expect(titles(kept.stdout)).toEqual(["Archived"]);
  });

  it("writes the items a view of one type lists in the view's order, and refuses a view of several types naming them", async () => {
    const one = await shelf();
    const other = await shelf();
    await made(one, "Alpha", 1);
    await made(one, "Beta", 2);
    await made(other, "Gamma", 3);
    const single = await exported(["--view", await viewOf({ types: [one] })]);
    expect(single.code).toBe(0);
    expect(titles(single.stdout)).toEqual(["Beta", "Alpha"]);

    const path = join(dir, `${randomUUID()}.jsonl`);
    const several = await c.cli.run([
      "items",
      "export",
      "--view",
      await viewOf({ types: [one, other] }),
      "--output",
      path,
    ]);
    expect(several.code).toBe(1);
    expect(several.stderr).toContain(one);
    expect(several.stderr).toContain(other);
    expect(existsSync(path)).toBe(false);
  });

  it("writes the items a filter selects, and refuses a filter that reaches several types naming them", async () => {
    const one = await shelf();
    const other = await shelf();
    await made(one, "Same", 1966);
    await made(one, "Different", 1967);
    await made(other, "Same", 1966);
    const narrowed = await exported([
      "--type",
      one,
      "--filter",
      'properties.title eq "Same"',
    ]);
    expect(narrowed.code).toBe(0);
    expect(titles(narrowed.stdout)).toEqual(["Same"]);

    const path = join(dir, `${randomUUID()}.jsonl`);
    const several = await c.cli.run([
      "items",
      "export",
      "--filter",
      'properties.title eq "Same"',
      "--output",
      path,
    ]);
    expect(several.code).toBe(1);
    expect(several.stderr).toContain(one);
    expect(several.stderr).toContain(other);
    expect(existsSync(path)).toBe(false);
  });
});
