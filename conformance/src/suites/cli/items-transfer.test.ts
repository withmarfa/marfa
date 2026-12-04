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

describe("items import when an answer is lost", () => {
  async function dune(name: string) {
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
      write("dune.csv", "ID,Title,Year\n1,Dune,1965\n"),
    ]);
    expect(first.code).toBe(0);
    return { options, id: first.run.report!.undo.created_items[0]! };
  }

  const set = (id: string, version: number, prop: string) =>
    c.cli.json([
      "items",
      "update",
      id,
      "--version",
      String(version),
      "--prop",
      prop,
    ]);

  it("reports an item saved when its answer was lost, though another writer then changed a field the import left alone", async () => {
    const { options, id } = await dune(unique("lost-saved"));
    let dropped = 0;
    const proxy = await front({
      after: async (method, path) => {
        if (method !== "POST" || path !== "/items/bulk" || dropped > 0) return;
        dropped += 1;
        await set(id, 2, "year=1966");
        return true;
      },
    });
    // The file holds the year too, as the import read it, so it changes the title alone.
    const { code, run } = await importing(c.cli.at(proxy), [
      ...options,
      write("dune.csv", "ID,Title,Year\n1,Dune Messiah,1965\n"),
    ]);
    expect(dropped).toBe(1);
    expect(code).toBe(0);
    expect(run.report).toMatchObject({
      updated: 1,
      changed_since_preview: [],
      unsettled: [],
      complete: true,
    });
    const held = await c.cli.json<ItemEnvelope>(["items", "get", id]);
    expect(held.item.properties).toMatchObject({
      title: "Dune Messiah",
      year: 1966,
    });
    expect(held.item.version).toBe(3);
  });

  it("reports an item changed since the preview when its lost write was not saved and another writer set the file's values", async () => {
    const { options, id } = await dune(unique("lost-unsaved"));
    let dropped = 0;
    const proxy = await front({
      before: async (method, path) => {
        if (method !== "POST" || path !== "/items/bulk" || dropped > 0) return;
        dropped += 1;
        await set(id, 1, "title=Dune Messiah");
        return true;
      },
    });
    const { code, run } = await importing(c.cli.at(proxy), [
      ...options,
      write("dune.csv", "ID,Title\n1,Dune Messiah\n"),
    ]);
    expect(dropped).toBe(1);
    expect(code).toBe(1);
    expect(run.report).toMatchObject({
      updated: 0,
      changed_since_preview: [{ key: "1" }],
    });
    expect(run.report!.undo.changed_items).toEqual([]);
    const held = await c.cli.json<ItemEnvelope>(["items", "get", id]);
    expect(held.item.version).toBe(2);
  });
});

describe("items import of an item's own time", () => {
  const options = (name: string, extra: string[] = []) => [
    "--type",
    bookType,
    "--as",
    name,
    "--match-key",
    "ID",
    "--yes",
    ...extra,
  ];

  const itemOf = async (id: string) =>
    (await c.cli.json<ItemEnvelope>(["items", "get", id])).item;

  async function made(name: string, csv: string, extra: string[] = []) {
    const out = await importing(c.cli, [
      ...options(name, extra),
      write("when.csv", csv),
    ]);
    expect(out.code, out.stderr).toBe(0);
    return out.run.report!.undo.created_items[0]!;
  }

  const reasons = (run: Awaited<ReturnType<typeof importing>>["run"]) =>
    run.preview.records.flatMap((record) => record.reasons ?? []).join(" ");

  it("reads a column headed occurred_at, or sent there with --map, as the item's own time in UTC and not as a property", async () => {
    const name = unique("time-column");
    const first = await importing(c.cli, [
      ...options(name),
      write(
        "when.csv",
        "ID,Title,occurred_at\n1,Dune,2026-03-14T09:30:00+01:00\n",
      ),
    ]);
    expect(first.code).toBe(0);
    expect(first.run.preview.columns).toContainEqual({
      header: "occurred_at",
      to: "occurred_at",
    });
    const dune = await itemOf(first.run.report!.undo.created_items[0]!);
    expect(dune.occurred_at).toBe("2026-03-14T08:30:00.000Z");
    expect(dune.properties).not.toHaveProperty("occurred_at");

    const mapped = await made(
      unique("time-mapped"),
      "ID,Title,When\n1,Emma,2026-03-15T09:30:00Z\n",
      ["--map", "When=occurred_at"],
    );
    expect((await itemOf(mapped)).occurred_at).toBe("2026-03-15T09:30:00.000Z");
  });

  it("reads a date alone and a time with no offset in the zone --time-zone names, and refuses them when no zone is named", async () => {
    const dated = await made(
      unique("time-date"),
      "ID,Title,occurred_at\n1,Dune,2026-06-14\n",
      ["--time-zone", "Europe/London"],
    );
    expect((await itemOf(dated)).occurred_at).toBe("2026-06-13T23:00:00.000Z");
    const local = await made(
      unique("time-local"),
      "ID,Title,occurred_at\n1,Emma,2026-06-14 09:30:00\n",
      ["--time-zone", "America/New_York"],
    );
    expect((await itemOf(local)).occurred_at).toBe("2026-06-14T13:30:00.000Z");

    for (const cell of ["2026-06-14", "2026-06-14 09:30:00"]) {
      const name = unique("time-no-zone");
      const out = await importing(c.cli, [
        ...options(name),
        write("when.csv", `ID,Title,occurred_at\n1,Dune,${cell}\n`),
      ]);
      expect(out.code, cell).toBe(1);
      expect(out.run.preview.counts, cell).toMatchObject({ refused: 1 });
      expect(reasons(out.run), cell).toContain("time zone");
      expect(await held(sourceOf(name)), cell).toEqual([]);
    }
  });

  it("reads a date alone under --date-format and the zone, and refuses an occurred_at that reads no way", async () => {
    const name = unique("time-format");
    const out = await importing(c.cli, [
      ...options(name, [
        "--date-format",
        "occurred_at=DD/MM/YYYY",
        "--time-zone",
        "Europe/London",
      ]),
      write(
        "when.csv",
        "ID,Title,occurred_at\n1,Dune,14/06/2026\n2,Emma,last Tuesday\n",
      ),
    ]);
    expect(out.code).toBe(1);
    expect(out.run.preview.counts).toMatchObject({ new: 1, refused: 1 });
    expect(reasons(out.run)).toContain("occurred_at");
    const saved = await held(sourceOf(name));
    expect(saved).toHaveLength(1);
    expect(
      (await itemOf(out.run.report!.undo.created_items[0]!)).occurred_at,
    ).toBe("2026-06-13T23:00:00.000Z");
  });

  it("reads an Excel date as the item's own time in the zone --time-zone names", async () => {
    const file = k.workbook({
      Shelf: [
        ["ID", "Title", "occurred_at"],
        ["1", "Dune", { date: 46188.5 }],
      ],
    });
    const name = unique("time-workbook");
    const zoned = await importing(c.cli, [
      ...options(name, ["--time-zone", "Europe/London"]),
      file,
    ]);
    expect(zoned.code).toBe(0);
    expect(
      (await itemOf(zoned.run.report!.undo.created_items[0]!)).occurred_at,
    ).toBe("2026-06-15T11:00:00.000Z");

    const bare = await importing(c.cli, [
      ...options(unique("time-bare")),
      file,
    ]);
    expect(bare.code).toBe(1);
    expect(reasons(bare.run)).toContain("time zone");
  });

  it("leaves an item's own time as it is when its cell is blank, under --blanks skip and --blanks clear", async () => {
    const name = unique("time-blank");
    const id = await made(
      name,
      "ID,Title,Year,occurred_at\n1,Dune,1965,2026-03-14T09:30:00Z\n",
    );
    const blank = write("blank.csv", "ID,Title,Year,occurred_at\n1,Dune,,\n");

    const skipped = await importing(c.cli, [...options(name), blank]);
    expect(skipped.code).toBe(0);
    expect(skipped.run.preview.counts).toMatchObject({ unchanged: 1 });
    const kept = await itemOf(id);
    expect(kept.occurred_at).toBe("2026-03-14T09:30:00.000Z");
    expect(kept.properties).toMatchObject({ year: 1965 });

    const cleared = await importing(c.cli, [
      ...options(name, ["--blanks", "clear"]),
      blank,
    ]);
    expect(cleared.code).toBe(0);
    expect(cleared.run.preview.counts).toMatchObject({ changed: 1 });
    const after = await itemOf(id);
    expect(after.occurred_at).toBe("2026-03-14T09:30:00.000Z");
    expect(after.properties).not.toHaveProperty("year");
  });

  it("compares an item's own time as an instant, so one written another way is unchanged and a different one is changed", async () => {
    const name = unique("time-compare");
    const id = await made(
      name,
      "ID,Title,occurred_at\n1,Dune,2026-03-14T09:30:00Z\n",
    );
    for (const same of [
      "2026-03-14T09:30:00.000+00:00",
      "2026-03-14T10:30:00+01:00",
      "2026-03-14T09:30:00Z",
    ]) {
      const out = await importing(c.cli, [
        ...options(name),
        write("same.csv", `ID,Title,occurred_at\n1,Dune,${same}\n`),
      ]);
      expect(out.code, same).toBe(0);
      expect(out.run.preview.counts, same).toEqual({
        new: 0,
        changed: 0,
        unchanged: 1,
        refused: 0,
      });
    }
    expect((await itemOf(id)).occurred_at).toBe("2026-03-14T09:30:00.000Z");

    const other = await importing(c.cli, [
      ...options(name),
      write("other.csv", "ID,Title,occurred_at\n1,Dune,2026-03-15T09:30:00Z\n"),
    ]);
    expect(other.code).toBe(0);
    expect(other.run.preview.counts).toMatchObject({
      changed: 1,
      unchanged: 0,
    });
    expect(other.run.preview.records[0]!.changes).toEqual([
      {
        field: "occurred_at",
        in_marfa: "2026-03-14T09:30:00.000Z",
        from_file: "2026-03-15T09:30:00.000Z",
      },
    ]);
    expect((await itemOf(id)).occurred_at).toBe("2026-03-15T09:30:00.000Z");
  });

  async function importingWhileRetimed(
    name: string,
    id: string,
    first: string,
    csv: string,
  ) {
    let retimed = false;
    const proxy = await front({
      before: async (method, path) => {
        if (method === "POST" && path === "/items/bulk" && !retimed) {
          retimed = true;
          const held = await itemOf(id);
          await c.cli.json([
            "items",
            "update",
            id,
            "--version",
            String(held.version),
            "--occurred-at",
            "2026-05-01T00:00:00Z",
          ]);
        }
      },
    });
    const out = await importing(c.cli.at(proxy), [
      ...options(name),
      write("meanwhile.csv", csv),
    ]);
    expect(retimed).toBe(true);
    expect((await itemOf(id)).occurred_at).not.toBe(first);
    return out;
  }

  it("keeps an own time set after the preview, and reports the item as changed since the preview when the file sets another time", async () => {
    const name = unique("time-meanwhile");
    const first = "2026-03-14T09:30:00.000Z";
    const id = await made(name, `ID,Title,occurred_at\n1,Dune,${first}\n`);
    const { code, run } = await importingWhileRetimed(
      name,
      id,
      first,
      "ID,Title,occurred_at\n1,Dune,2026-06-01T00:00:00Z\n",
    );
    expect(code).toBe(1);
    expect(run.report).toMatchObject({
      updated: 0,
      complete: false,
      changed_since_preview: [{ key: "1" }],
    });
    expect((await itemOf(id)).occurred_at).toBe("2026-05-01T00:00:00.000Z");
  });

  it("keeps an own time set after the preview and still writes the file's other fields when the file leaves the time as the preview read it", async () => {
    const name = unique("time-meanwhile-same");
    const first = "2026-03-14T09:30:00.000Z";
    const id = await made(name, `ID,Title,occurred_at\n1,Dune,${first}\n`);
    const { code, run } = await importingWhileRetimed(
      name,
      id,
      first,
      `ID,Title,occurred_at\n1,Dune Messiah,${first}\n`,
    );
    expect(code).toBe(0);
    expect(run.report).toMatchObject({
      updated: 1,
      complete: true,
      changed_since_preview: [],
    });
    const after = await itemOf(id);
    expect(after.properties.title).toBe("Dune Messiah");
    expect(after.occurred_at).toBe("2026-05-01T00:00:00.000Z");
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
        'ID,Title,Author,Year,Tags,occurred_at\n1,Dune,Frank Herbert,1965,"classic,scifi",2026-03-14T09:30:00+01:00\n2,Emma,Jane Austen,1815,,2024-02-29T23:59:59.999Z\n',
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
    expect(before).toContain('"occurred_at":"2026-03-14T08:30:00.000Z"');
    expect(before).toContain('"occurred_at":"2024-02-29T23:59:59.999Z"');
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
      const text = readFileSync(path, "utf8");
      expect(text, format).toContain("2026-03-14T08:30:00.000Z");
      expect(text, format).toContain("2024-02-29T23:59:59.999Z");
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
    expect(JSON.parse(lines[0]!).occurred_at).toMatch(
      /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}Z$/,
    );
    expect(out.stderr).toContain("Exported");
    const csv = await c.cli.run(["items", "export", "--type", bookType]);
    expect(csv.stdout.split("\r\n")[0]).toBe(
      "id,title,author,year,tags,occurred_at",
    );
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
