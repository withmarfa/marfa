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
  front = "",
) {
  const w = await world(label);
  const client = w.client();
  const made = await client.createFolder({
    title: label,
    query: {
      types: ["core.note", "core.bookmark", "core.task", "core.file"],
    },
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
  writeFileSync(path, `---\ntitle: Note\ntype: core.note\n${front}---\none\n`);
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
    id,
    client,
    disconnect: () =>
      w.answerInstead(() => refusal(503, "service_unavailable")),
    writes: () =>
      w.writes.filter(({ line }) => line.includes(`/items/${id}`)).length,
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

describe("a change refused because its item was in the bin", () => {
  const KEPT = ".marfa-kept-";

  const withTag = (label: string) =>
    noteIn(label, () => false, "tags: [old]\n");

  const inBin = async (note: Awaited<ReturnType<typeof noteIn>>) => {
    const binned = await note.client.deleteItem(note.id);
    expect(binned.ok, JSON.stringify(binned.error)).toBe(true);
  };

  it.each([
    { what: "text", from: "one\n", to: "two\n" },
    { what: "tier", from: "tier: library", to: "tier: feed" },
    { what: "added tag", from: "tags: [old]", to: "tags: [old, new]" },
    { what: "removed tag", from: "tags: [old]", to: "tags: []" },
  ])(
    "sends the $what again as the file shows it, once the item is restored and the person asks",
    async ({ what, from, to }) => {
      const note = await withTag(`folder-again-${what.replace(" ", "-")}`);
      await inBin(note);
      note.replace(from, to);
      value(await note.folder.push());
      const shown = note.shown();
      const early = value(await note.folder.settleConflicts("file", "Note.md"));
      expect(early).toMatchObject({ settled: [], exit: 3 });
      expect(early.not_settled[0]?.reason).toContain("restore the item first");
      expect(note.shown()).toBe(shown);

      expect((await note.client.restoreItem(note.id)).ok).toBe(true);
      await note.changeElsewhere({ priority: "someday" });
      const before = note.writes();
      value(await note.folder.push());
      expect(note.writes(), "a push sent it unasked").toBe(before);
      const held = await note.status();
      expect(held?.flag).toBe("refused");
      expect(held?.reason).toContain("--use-file=Note.md");
      expect(held?.reason).toContain("--use-item=Note.md");

      const done = value(await note.folder.settleConflicts("file", "Note.md"));
      expect(done).toMatchObject({ not_settled: [], exit: 0 });
      expect(note.writes()).toBe(before + 1);
      const item = await note.item();
      expect(item.tier).toBe(what === "tier" ? "feed" : "library");
      expect(item.properties).toMatchObject({
        body: what === "text" ? "two\n" : "one\n",
        priority: "someday",
      });
      const { metadata } = (await note.client.getItem(note.id)).data!;
      expect([...metadata.tags].sort()).toEqual(
        { "added tag": ["new", "old"], "removed tag": [] }[what] ?? ["old"],
      );
      expect((await note.status())?.status).toBe("in_step");
      value(await note.folder.push());
      expect(note.writes(), "it was sent twice").toBe(before + 1);
      rmSync(note.path);
      value(await note.folder.remove());
    },
    TIMEOUT,
  );

  it(
    "shows the item's tags once the person takes its text for a refused tag",
    async () => {
      const note = await withTag("folder-tag-back");
      await inBin(note);
      note.replace("tags: [old]", "tags: [old, new]");
      value(await note.folder.push());
      expect((await note.client.restoreItem(note.id)).ok).toBe(true);
      value(await note.folder.push());
      const done = value(await note.folder.settleConflicts("item", "Note.md"));
      expect(done).toMatchObject({ not_settled: [], exit: 0 });
      expect(note.shown()).not.toContain("new");
      expect(note.files().some((text) => text.includes("new"))).toBe(true);
      expect((await note.status())?.status).toBe("in_step");
    },
    TIMEOUT,
  );

  it.each([
    { what: "note", name: "Note.md" },
    { what: "picture", name: "Picture.bin" },
  ])(
    "lists the change of a $what whose file became another item, and takes it out with a copy kept",
    async ({ name }) => {
      const { folder, client, connect, disconnect } = await noteIn(
        `folder-left-${name}`,
        () => false,
      );
      const path = join(folder.dir, name);
      const saved = (words: string) =>
        name === "Note.md" ? `---\ntitle: Note\n---\n${words}\n` : words;
      const save = async (words: string) => {
        const now = existsSync(path) ? readFileSync(path, "utf8") : "";
        const front = name === "Note.md" && now.split("---\n")[1];
        writeFileSync(
          path,
          front ? `---\n${front}---\n${words}\n` : saved(words),
        );
        value(await folder.push());
      };
      await save("first");
      const file = async () =>
        value(await folder.status()).files.find((file) => file.path === name);
      const item = (await file())?.item_id ?? "";
      expect(value(await folder.status()).left).toEqual([]);
      expect((await client.deleteItem(item)).ok).toBe(true);
      await save("second");
      expect((await file())?.flag, "the witness").toBe("refused");
      await save("third");
      expect(await file()).toMatchObject({ status: "in_step" });
      expect((await file())?.item_id).not.toBe(item);

      const { left } = value(await folder.status());
      expect(left).toEqual([expect.objectContaining({ item, path: name })]);
      expect(left[0]?.reason).toContain(`--use-item=${item}`);
      expect(value(await folder.conflicts()).left).toEqual(left);
      const refused = await folder.remove();
      expect(refused.ok).toBe(false);
      expect(JSON.stringify(refused)).toContain(`--use-item=${item}`);

      disconnect();
      const offline = value(await folder.settleConflicts("item", item));
      expect(offline).toMatchObject({ settled: [], exit: 3 });
      expect(value(await folder.status()).left).toEqual(left);
      expect(readdirSync(folder.dir).filter((n) => n.startsWith(KEPT))).toEqual(
        [],
      );
      connect(true);

      const done = value(await folder.settleConflicts("item", item));
      expect(done).toMatchObject({ not_settled: [], exit: 0 });
      const kept = readFileSync(
        join(folder.dir, done.settled[0]?.kept ?? ""),
        "utf8",
      );
      expect(kept).toBe(saved("second"));
      expect(Buffer.byteLength(kept)).toBe(left[0]?.bytes);
      expect(readFileSync(path, "utf8")).toContain("third");
      expect(value(await folder.status()).left).toEqual([]);
      value(await folder.remove());
      expect(
        readdirSync(folder.dir).filter((n) => n.startsWith(KEPT)),
      ).toHaveLength(1);
    },
    TIMEOUT,
  );

  it(
    "doesn't remove a folder that has the only copy of a deleted note's change",
    async () => {
      const note = await noteIn("folder-only-copy", () => false);
      await inBin(note);
      note.replace("one\n", "only here\n");
      value(await note.folder.push());
      rmSync(note.path);
      const refused = await note.folder.remove();
      expect(refused.ok).toBe(false);
      expect(JSON.stringify(refused)).toContain(`--use-item=${note.id}`);
      value(await note.folder.settleConflicts("item", note.id));
      value(await note.folder.remove());
      expect(note.files().some((text) => text.includes("only here"))).toBe(
        true,
      );
    },
    TIMEOUT,
  );
});
