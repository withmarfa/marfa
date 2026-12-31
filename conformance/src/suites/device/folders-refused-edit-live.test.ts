import { readFileSync, readdirSync, writeFileSync } from "node:fs";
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
    query: { types: ["core.note"] },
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

describe("a note that shows what the server refused", () => {
  it.each([
    { ...VALUE, settled: "corrected" },
    { ...VALUE, settled: "taken out" },
    { ...VALUE, settled: "taken out over a value it never showed" },
    { ...VALUE, settled: "given to the item by another client" },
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
});
