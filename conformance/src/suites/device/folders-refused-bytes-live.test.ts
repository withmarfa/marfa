import {
  chmodSync,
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

describe("a folder whose server refuses a picture's new bytes", () => {
  it.each([
    { refused: "the bytes", code: "blob_too_large", settled: "saved again" },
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
              ? refusal(413, code)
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
        const write = value(await folder.device().queue()).find(
          (row) => row.kind === "update_item" && row.verdict === "refused",
        );
        value(await folder.device().text(["discard", write!.id]));
      } else save("again");
      value(await folder.push());
      expect(shown()).toBe(settled === "discarded" ? "later" : "again");
      expect((await status())?.flag).toBeUndefined();
      await changeElsewhere("last");
      value(await folder.push());
      expect(shown()).toBe("last");
    },
    TIMEOUT,
  );

  it(
    "leaves a picture deleted whose new bytes the server refused, and writes it again, no longer refused, once its item changes",
    async () => {
      const { w, folder, path, save, shown, status, changeElsewhere } =
        await pictureIn("folder-refused-deleted");
      save("mine");
      w.answerInstead((method) =>
        method === "PATCH" ? refusal(422, "validation_error") : undefined,
      );
      value(await folder.push());
      expect((await status())?.flag, "the witness").toBe("refused");
      w.answerInstead(() => undefined);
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
