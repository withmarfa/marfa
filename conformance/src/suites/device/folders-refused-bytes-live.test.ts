import {
  chmodSync,
  existsSync,
  readFileSync,
  readdirSync,
  renameSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { CliFolder } from "../../device/cli-adapter.js";
import { tempFolder } from "../../utils/temp-folder.js";
import { requireBinary } from "./harness.js";
import { TIMEOUT, value, world } from "./server-restored.shared.js";

/** A folder with one picture, whose accepted change let another client's later bytes be written. */
async function pictureIn(label: string) {
  const w = await world(label);
  const made = await w.client().createFolder({
    title: label,
    query: { types: ["core.file"] },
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
  const path = join(folder.dir, "Picture.png");
  const save = (bytes: string) => {
    writeFileSync(path, bytes);
  };
  const shown = () => readFileSync(path, "utf8");
  const status = async () =>
    value(await folder.status()).files.find(
      (file) => file.path === "Picture.png",
    );
  save("first");
  value(await folder.push());
  const id = (await status())?.item_id ?? "";
  const changeElsewhere = async (bytes: string) => {
    const sent = await w
      .client()
      .uploadBlob(new TextEncoder().encode(bytes), "image/png");
    expect(sent.ok, JSON.stringify(sent.error)).toBe(true);
    const held = await w.client().getItem(id);
    const edited = await w.client().updateItem(id, {
      properties: { blob_ref: sent.data!.hash },
      version: held.data!.item.version,
    });
    expect(edited.ok, JSON.stringify(edited.error)).toBe(true);
  };
  save("taken");
  value(await folder.push());
  await changeElsewhere("theirs");
  value(await folder.push());
  expect(shown(), "the witness: an accepted change holds nothing").toBe(
    "theirs",
  );
  return { w, folder, path, id, save, shown, status, changeElsewhere };
}

const refusal = (status: number, code: string) => ({
  status,
  body: { error: { code, message: "Not taken." } },
});

/** An answer the device cannot read, the fifth of which sets a write aside as dead. */
const unreadable = { status: 200, body: { hello: "portal" } };

/** Pushes until the write of `kind` is dead, then releases it. */
async function releaseOnceDead(folder: CliFolder, kind: string) {
  const dead = async () =>
    value(await folder.device().queue()).find(
      (row) => row.kind === kind && row.verdict === "dead",
    );
  for (let pushes = 0; pushes < 6 && !(await dead()); pushes++) {
    value(await folder.push());
  }
  const write = await dead();
  expect(write, `the witness: the ${kind} is dead`).toBeDefined();
  return async () => {
    value(await folder.device().text(["release", write!.id]));
  };
}

describe("a folder whose server refuses a picture's new bytes", () => {
  it.each([
    // Scripted: no real answer is known that refuses a changed file's upload for good.
    { refused: "the bytes", code: "validation_error", settled: "saved again" },
    { refused: "the bytes", code: "validation_error", settled: "discarded" },
    { refused: "the change", code: "validation_error", settled: "discarded" },
    {
      refused: "the change of an item in the bin",
      code: "item_not_found",
      settled: "saved again",
    },
  ])(
    "keeps the bytes a person saved where the server refuses $refused, until the file is $settled",
    async ({ refused, code, settled }) => {
      const { w, folder, path, id, save, shown, status, changeElsewhere } =
        await pictureIn("folder-refused-bytes");
      save("mine");
      chmodSync(path, 0o755);
      if (code === "item_not_found") {
        expect((await w.client().deleteItem(id)).ok).toBe(true);
        value(await folder.pushSendOnly());
        expect((await w.client().restoreItem(id)).ok).toBe(true);
      } else {
        w.answerInstead((method, asked) =>
          refused === "the bytes"
            ? method === "POST" && asked === "/blobs"
              ? refusal(400, code)
              : undefined
            : method === "PATCH" && asked === `/items/${id}`
              ? refusal(422, code)
              : undefined,
        );
        value(await folder.push());
        w.answerInstead(() => undefined);
      }
      await changeElsewhere("later");
      const sent = w.writes.length;
      value(await folder.pullCatchingUp());
      value(await folder.push());
      expect(shown(), "the refused bytes were written over").toBe("mine");
      expect(await status()).toMatchObject({
        status: "held",
        flag: "refused",
        reason: expect.stringContaining(`${code}: `) as string,
      });
      expect(
        w.writes.slice(sent).filter((write) => write.line.includes(id)),
        "the refused change was sent again",
      ).toEqual([]);

      if (settled === "discarded") {
        const kind = refused === "the bytes" ? "upload_blob" : "update_item";
        const write = value(await folder.device().queue()).find(
          (row) => row.kind === kind && row.verdict === "refused",
        );
        value(await folder.device().text(["discard", write!.id]));
      } else save("again");
      value(await folder.push());
      expect(shown()).toBe(settled === "discarded" ? "later" : "again");
      expect((await status())?.flag).toBeUndefined();
      expect(
        (await w.client().getItem(id)).data!.item.properties.executable,
        "the permission held back with the refused bytes was never sent",
      ).toBe(true);
      await changeElsewhere("last");
      value(await folder.push());
      expect(shown()).toBe("last");
    },
    TIMEOUT,
  );

  it.each([{ name: "as it was" }, { name: "renamed" }])(
    "leaves a picture, $name, deleted whose new bytes the server refused, and writes it again, no longer refused, once its item changes",
    async ({ name }) => {
      const picture = await pictureIn("folder-refused-deleted");
      const { w, folder, save, changeElsewhere } = picture;
      let { path } = picture;
      const shown = () => readFileSync(path, "utf8");
      const status = async () =>
        value(await folder.status()).files.find((file) =>
          path.endsWith(file.path),
        );
      save("mine");
      w.answerInstead((method) =>
        method === "PATCH" ? refusal(422, "validation_error") : undefined,
      );
      value(await folder.push());
      expect((await status())?.flag, "the witness").toBe("refused");
      w.answerInstead(() => undefined);
      if (name === "renamed") {
        renameSync(path, (path = join(folder.dir, "Renamed.png")));
        value(await folder.push());
      }
      rmSync(path);
      value(await folder.push());
      expect(existsSync(path), "the deleted picture came back").toBe(false);

      await changeElsewhere("later");
      value(await folder.push());
      expect(shown()).toBe("later");
      expect(await status()).toMatchObject({ status: "in_step" });
      expect((await status())?.flag).toBeUndefined();
    },
    TIMEOUT,
  );

  it.each([{ answer: "takes" }, { answer: "refuses" }])(
    "settles a picture by the answer the server gives once its dead upload is released, which $answer the change",
    async ({ answer }) => {
      const { w, folder, save, shown, status, changeElsewhere } =
        await pictureIn("folder-released-bytes");
      save("mine");
      w.answerInstead((method, asked) =>
        method === "POST" && asked === "/blobs" ? unreadable : undefined,
      );
      const release = await releaseOnceDead(folder, "upload_blob");
      expect((await status())?.flag, "the witness").toBe("refused");
      w.answerInstead((method) =>
        answer === "refuses" && method === "PATCH"
          ? refusal(422, "validation_error")
          : undefined,
      );
      await release();
      value(await folder.push());
      w.answerInstead(() => undefined);

      if (answer === "refuses") {
        expect(await status()).toMatchObject({
          status: "held",
          flag: "refused",
          reason: expect.stringContaining("validation_error: ") as string,
        });
        return;
      }
      expect((await status())?.flag).toBeUndefined();
      await changeElsewhere("last");
      value(await folder.push());
      expect(shown()).toBe("last");
    },
    TIMEOUT,
  );

  it(
    "settles a note by the answers once its dead create and the edit behind it are released",
    async () => {
      const w = await world("folder-released-note");
      const made = await w.client().createFolder({
        title: "released-note",
        query: { types: ["core.note"] },
      });
      expect(made.ok, JSON.stringify(made.error)).toBe(true);
      const base = tempFolder("marfa-released-note-");
      const folder = new CliFolder(join(base, "Home"), {
        binary: requireBinary(),
        url: w.url,
        key: w.original.workingKey,
        registry: join(base, "folders.json"),
      });
      value(await folder.add(made.data.item.id));
      const path = join(folder.dir, "Note.md");
      const status = async () =>
        value(await folder.status()).files.find(
          (file) => file.path === "Note.md",
        );
      w.answerInstead((method, asked) =>
        method === "POST" && asked === "/items" ? unreadable : undefined,
      );
      writeFileSync(path, "one\n");
      value(await folder.push());
      writeFileSync(path, `${readFileSync(path, "utf8")}mine\n`);
      const release = await releaseOnceDead(folder, "create_item");
      expect((await status())?.flag, "the witness").toBe("refused");
      w.answerInstead(() => undefined);
      await release();
      value(await folder.push());

      expect((await status())?.flag).toBeUndefined();
      const id = (await status())!.item_id!;
      const held = (await w.client().getItem(id)).data!.item;
      expect(held.properties.body).toContain("mine");
      const edited = await w.client().updateItem(id, {
        properties: { body: "theirs\n" },
        version: held.version,
      });
      expect(edited.ok, JSON.stringify(edited.error)).toBe(true);
      value(await folder.push());
      expect(readFileSync(path, "utf8")).toContain("theirs");
    },
    TIMEOUT,
  );

  it(
    "keeps a picture's new bytes as a conflicted copy once the server no longer holds the version they were saved over",
    async () => {
      const { w, folder, save, shown } = await pictureIn(
        "folder-bytes-ancestor",
      );
      save("mine");
      w.answerInstead((method) =>
        method === "PATCH" ? refusal(409, "ancestor_unavailable") : undefined,
      );
      value(await folder.push());
      w.answerInstead(() => undefined);
      value(await folder.push());
      value(await folder.push());
      expect(shown()).toBe("theirs");
      const beside = readdirSync(folder.dir).filter(
        (name) => name.endsWith(".png") && name !== "Picture.png",
      );
      expect(
        beside.map((name) => readFileSync(join(folder.dir, name), "utf8")),
      ).toEqual(["mine"]);
    },
    TIMEOUT,
  );
});

/** A file whose edit was refused and whose item another device then changed, in a type that keeps both copies. */
async function heldAndChanged(kind: "picture" | "note") {
  const w = await world(`folder-held-${kind}`);
  const client = w.client();
  let type = "core.note";
  if (kind === "picture") {
    type = "user.kept-picture";
    const registered = await client.registerType({
      id: type,
      parent: "core.file.image",
      fields: {},
      merge_policy: { default: "keep_both_copies" },
    });
    expect(registered.ok, JSON.stringify(registered.error)).toBe(true);
  }
  const made = await client.createFolder({
    title: kind,
    query: { types: [type] },
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  const upload = async (words: string) => {
    const sent = await client.uploadBlob(
      new TextEncoder().encode(words),
      "image/png",
    );
    expect(sent.ok, JSON.stringify(sent.error)).toBe(true);
    return sent.data!.hash;
  };
  const property = kind === "picture" ? "blob_ref" : "body";
  const held = async (words: string) =>
    kind === "picture" ? await upload(words) : `${words}\n`;
  const title = kind === "picture" ? "Picture.png" : "Note";
  const created = await client.createItem({
    type,
    properties: {
      title,
      [property]: await held("first"),
      ...(kind === "picture" ? { mime_type: "image/png" } : {}),
    },
  });
  expect(created.ok, JSON.stringify(created.error)).toBe(true);
  const id = created.data!.item.id;
  const base = tempFolder(`marfa-held-${kind}-`);
  const folder = new CliFolder(join(base, "Home"), {
    binary: requireBinary(),
    url: w.url,
    key: w.original.workingKey,
    registry: join(base, "folders.json"),
  });
  value(await folder.add(made.data.item.id));
  value(await folder.push());
  const name = kind === "picture" ? title : `${title}.md`;
  let path = join(folder.dir, name);
  const words = (of: string) => {
    const text = readFileSync(of, "utf8");
    return kind === "picture" ? text : text.split("---\n").at(-1)!.trim();
  };
  const save = (saved: string) => {
    const text = readFileSync(path, "utf8");
    writeFileSync(
      path,
      kind === "picture"
        ? saved
        : `${text.slice(0, text.lastIndexOf("---\n") + 4)}${saved}\n`,
    );
  };
  const changeElsewhere = async (changed: string) => {
    const item = await client.getItem(id);
    const edited = await client.updateItem(id, {
      properties: { [property]: await held(changed) },
      version: item.data!.item.version,
    });
    expect(edited.ok, JSON.stringify(edited.error)).toBe(true);
  };
  save("mine");
  w.answerInstead((method) =>
    method === "PATCH" ? refusal(422, "validation_error") : undefined,
  );
  value(await folder.push());
  w.answerInstead(() => undefined);
  await changeElsewhere("theirs");
  value(await folder.pullCatchingUp());
  expect(words(path), "the witness").toBe("mine");
  return {
    folder,
    save,
    changeElsewhere,
    shown: () => words(path),
    rename: () => {
      renameSync(path, (path = join(folder.dir, `Renamed ${name}`)));
    },
    remove: () => {
      rmSync(path);
    },
    status: async () =>
      value(await folder.status()).files.find((file) =>
        path.endsWith(file.path),
      ),
    /** What the files beside this one hold. */
    beside: () =>
      readdirSync(folder.dir, { withFileTypes: true })
        .filter((file) => file.isFile() && join(folder.dir, file.name) !== path)
        .map((file) => words(join(folder.dir, file.name))),
    onServer: async () => {
      const item = (await client.getItem(id)).data!.item;
      expect(item.state).not.toBe("trashed");
      return item.properties[property];
    },
    held,
  };
}

describe("a file that holds a refused edit while another device changes its item", () => {
  it.each([
    { kind: "picture" as const, renamed: false },
    { kind: "picture" as const, renamed: true },
    { kind: "note" as const, renamed: false },
  ])(
    "keeps the next save of a $kind as a conflicted copy and lets the file go, renamed first: $renamed",
    async ({ kind, renamed }) => {
      const file = await heldAndChanged(kind);
      if (renamed) {
        file.rename();
        value(await file.folder.push());
      }
      file.save("again");
      value(await file.folder.push());
      value(await file.folder.push());
      expect(await file.onServer(), "their words were replaced").toBe(
        await file.held("theirs"),
      );
      expect(file.beside()).toContain("again");
      expect(file.shown()).toBe("theirs");
      expect((await file.status())?.flag).toBeUndefined();
      await file.changeElsewhere("last");
      value(await file.folder.push());
      expect(file.shown()).toBe("last");
    },
    TIMEOUT,
  );

  it(
    "writes back a picture renamed and then deleted, rather than trash bytes it never showed",
    async () => {
      const file = await heldAndChanged("picture");
      file.rename();
      value(await file.folder.push());
      file.remove();
      value(await file.folder.push());
      expect(await file.onServer()).toBe(await file.held("theirs"));
      expect(file.shown()).toBe("theirs");
    },
    TIMEOUT,
  );
});
