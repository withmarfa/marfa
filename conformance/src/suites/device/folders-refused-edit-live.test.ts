import {
  existsSync,
  readFileSync,
  readdirSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { CliFolder } from "../../device/cli-adapter.js";
import { tempFolder } from "../../utils/temp-folder.js";
import { requireBinary } from "./harness.js";
import { TIMEOUT, value, world } from "./server-restored.shared.js";

const refusal = (status: number, code: string) => ({
  status,
  body: { error: { code, message: "Not taken." } },
});

/** A synced note, and a server that refuses each edit whose body `refuses` names. */
async function noteIn(
  label: string,
  refuses: (body: Record<string, unknown>) => boolean,
) {
  const w = await world(label);
  const client = w.client();
  const made = await client.createFolder({
    title: label,
    query: { types: ["core.note", "core.bookmark", "core.task"] },
    defaults: { type: "core.note" },
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  const base = tempFolder(`marfa-${label}-`);
  const folder = new CliFolder(join(base, "Home"), {
    binary: requireBinary(),
    url: w.url,
    key: w.original.workingKey,
    registry: join(base, "folders.json"),
  });
  value(await folder.add(made.data.item.id));
  const path = join(folder.dir, "Note.md");
  const shown = () => readFileSync(path, "utf8");
  const replace = (from: string, to: string) => {
    expect(shown()).toContain(from);
    writeFileSync(path, shown().replace(from, to));
  };
  const status = async () =>
    value(await folder.status()).files.find((file) => file.path === "Note.md");
  writeFileSync(path, "---\ntitle: Note\ntype: core.note\n---\none\n");
  value(await folder.push());
  const id = (await status())?.item_id ?? "";
  const edits = () => w.writes.filter((w) => w.line === `PATCH /items/${id}`);
  return {
    folder,
    path,
    shown,
    replace,
    status,
    edits,
    connect: (connected: boolean) => {
      w.answerInstead((method) => {
        if (method === "GET") return undefined;
        if (!connected) return refusal(503, "service_unavailable");
        return method === "PATCH" && refuses(w.writes.at(-1)!.body)
          ? refusal(422, "validation_error")
          : undefined;
      });
    },
    changeElsewhere: async (properties: Record<string, unknown>) => {
      const held = await client.getItem(id);
      const edited = await client.updateItem(id, {
        properties,
        version: held.data!.item.version,
      });
      expect(edited.ok, JSON.stringify(edited.error)).toBe(true);
    },
    item: async () => (await client.getItem(id)).data!.item,
    files: () =>
      readdirSync(folder.dir, { withFileTypes: true })
        .filter((file) => file.isFile())
        .map((file) => readFileSync(join(folder.dir, file.name), "utf8")),
  };
}

const VALUE = {
  field: "value",
  from: "title: Note\n",
  to: "title: Note\nkind: bad\n",
  refuses: (body: Record<string, unknown>) =>
    (body.properties as Record<string, unknown> | undefined)?.kind === "bad",
};
const TYPE = {
  field: "type",
  from: "type: core.note\n",
  to: "type: core.bookmark\n",
  corrected: "type: core.task\n",
  refuses: (body: Record<string, unknown>) => body.type === "core.bookmark",
};
const TIME = {
  field: "time",
  from: "title: Note\n",
  to: "title: Note\noccurred_at: 2026-01-01T00:00:00.000Z\n",
  corrected: "title: Note\noccurred_at: 2026-02-01T00:00:00.000Z\n",
  refuses: (body: Record<string, unknown>) =>
    body.occurred_at === "2026-01-01T00:00:00.000Z",
};
const TIER = {
  field: "tier",
  from: "tier: library\n",
  to: "tier: feed\n",
  refuses: (body: Record<string, unknown>) => body.tier === "feed",
};

describe("a note that shows what the server refused", () => {
  it.each([
    { ...VALUE, settled: "corrected" },
    { ...VALUE, settled: "taken out" },
    { ...VALUE, settled: "taken out over a value it never showed" },
    { ...VALUE, settled: "given to the item by another client" },
    { ...TYPE, settled: "taken out" },
  ])(
    "keeps a refused $field in the file, and says so, until it is $settled",
    async ({ from, to, refuses, settled }) => {
      const note = await noteIn("folder-refused-edit", refuses);
      await note.changeElsewhere({ body: "theirs one\n" });
      note.connect(true);
      note.replace(from, to);
      value(await note.folder.push());
      expect(await note.status(), "the witness").toMatchObject({
        status: "held",
        flag: "refused",
      });

      note.connect(false);
      for (const text of ["mine one\n", "mine two\n"]) {
        writeFileSync(
          join(note.folder.dir, "Note.md"),
          `${note.shown()}${text}`,
        );
        value(await note.folder.push());
      }
      await note.changeElsewhere({ body: "theirs two\n" });
      note.connect(true);
      value(await note.folder.push());
      value(await note.folder.push());
      expect(
        note.files().filter((text) => text.includes("mine two")),
        "the later save never landed, so nothing here could end the refusal",
      ).not.toEqual([]);
      expect(note.shown(), "the refused change left the file").toContain(to);
      expect(await note.status()).toMatchObject({
        status: "held",
        flag: "refused",
        reason: expect.stringContaining("validation_error: ") as string,
      });

      if (settled === "corrected") note.replace("kind: bad", "kind: good");
      else if (settled.startsWith("given"))
        await note.changeElsewhere({ kind: "bad" });
      else {
        if (settled.endsWith("showed"))
          await note.changeElsewhere({ kind: "theirs" });
        note.replace(to, from);
      }
      value(await note.folder.push());
      value(await note.folder.push());
      expect((await note.status())?.status).toBe("in_step");
      expect((await note.status())?.flag).toBeUndefined();
      await note.changeElsewhere({ body: "last\n" });
      value(await note.folder.push());
      expect(note.shown()).toContain("last");
    },
    TIMEOUT,
  );

  it.each([TYPE, TIME, TIER])(
    "sends a refused $field again in an edit of its own with a save that changes the frontmatter, and not with a save of the text alone",
    async ({ from, to, refuses }) => {
      let lacks = true;
      const note = await noteIn("folder-refused-line", (body) => {
        const { url } = (body.properties ?? {}) as Record<string, unknown>;
        if (url !== undefined) lacks = false;
        return refuses(body) && lacks;
      });
      const refusedAlone = async (text: string, tries: number) => {
        const before = note.edits().length;
        value(await note.folder.push());
        const sent = note.edits().slice(before);
        expect(sent.filter((edit) => refuses(edit.body)).length).toBe(tries);
        expect((await note.item()).properties.body).toBe(text);
        expect(await note.status()).toMatchObject({
          status: "held",
          flag: "refused",
        });
      };
      note.connect(true);
      note.replace(from, to);
      await refusedAlone("one\n", 1);
      note.replace("one\n", "one\ntwo\n");
      await refusedAlone("one\ntwo\n", 0);
      note.replace("two\n", "two\nthree\n");
      note.replace("title: Note\n", "title: Note\nsaved: today\n");
      await refusedAlone("one\ntwo\nthree\n", 1);

      note.replace("saved: today\n", "url: https://example.com\n");
      value(await note.folder.push());
      const item = await note.item();
      expect(refuses({ ...item }), "the line never landed").toBe(true);
      expect(item.properties).toMatchObject({ url: "https://example.com" });
      expect((await note.status())?.flag).toBeUndefined();
    },
    TIMEOUT,
  );

  it.each([TYPE, TIME])(
    "sends a corrected $field from a file whose item another client changed since",
    async ({ from, to, corrected, refuses }) => {
      const note = await noteIn("folder-refused-behind", refuses);
      note.connect(true);
      note.replace(from, to);
      value(await note.folder.push());
      await note.changeElsewhere({ body: "theirs\n" });
      value(await note.folder.push());
      expect(note.shown(), "the witness: it is behind").not.toContain("theirs");
      expect((await note.status())?.flag).toBe("refused");

      note.replace(to, corrected);
      value(await note.folder.push());
      expect(await note.status()).toMatchObject({ status: "in_step" });
      expect(note.shown()).toContain(corrected.split("\n").at(-2));
      expect(note.shown()).toContain("theirs");
    },
    TIMEOUT,
  );

  it(
    "sends a refused type together with a property that only the new type takes",
    async () => {
      let refuses = true;
      const note = await noteIn(
        "folder-refused-together",
        (body) => refuses && TYPE.refuses(body),
      );
      note.connect(true);
      note.replace(TYPE.from, "type: core.task\n");
      value(await note.folder.push());
      note.replace("type: core.task\n", TYPE.to);
      value(await note.folder.push());
      expect((await note.status())?.flag, "the witness").toBe("refused");

      refuses = false;
      note.replace("title: Note\n", "title: Note\npriority: someday\n");
      value(await note.folder.push());
      expect(await note.item()).toMatchObject({
        type: "core.bookmark",
        properties: { priority: "someday" },
      });
      expect((await note.status())?.flag).toBeUndefined();
    },
    TIMEOUT,
  );

  it(
    "leaves a note deleted whose type the server refused, after a later save of its text landed",
    async () => {
      const note = await noteIn("folder-refused-deleted", TYPE.refuses);
      note.connect(true);
      note.replace(TYPE.from, TYPE.to);
      value(await note.folder.push());
      note.replace("one\n", "one\ntwo\n");
      value(await note.folder.push());
      expect((await note.item()).properties.body).toBe("one\ntwo\n");
      expect((await note.status())?.flag, "the witness").toBe("refused");

      rmSync(note.path);
      value(await note.folder.push());
      expect(existsSync(note.path), "the deleted note came back").toBe(false);
      await note.changeElsewhere({ body: "theirs\n" });
      value(await note.folder.push());
      expect(note.shown(), "the witness of a change made elsewhere").toContain(
        "theirs",
      );
      expect((await note.status())?.flag).toBeUndefined();
    },
    TIMEOUT,
  );
});
