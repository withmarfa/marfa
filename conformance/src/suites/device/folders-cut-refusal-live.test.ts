import { writeFileSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { CliFolder } from "../../device/cli-adapter.js";
import { tempFolder } from "../../utils/temp-folder.js";
import { requireBinary } from "./harness.js";
import { TIMEOUT, value, world } from "./server-restored.shared.js";

const refused = {
  status: 422,
  body: { error: { code: "validation_error", message: "Not taken." } },
};

describe("a folder whose run was killed between an answer and the folder's record of it", () => {
  it.each(["item_not_found", "validation_error"])(
    "keeps an edit the server refused with %s at a pull after another client's edit, and takes that client's edit where the server took this folder's",
    async (code) => {
      const w = await world("folder-cut-refusal");
      const made = await w.client().createFolder({
        title: "folder-cut-refusal",
        query: { types: ["core.note"] },
      });
      expect(made.ok, JSON.stringify(made.error)).toBe(true);
      const base = tempFolder("marfa-cut-refusal-");
      const folder = new CliFolder(join(base, "Home"), {
        binary: requireBinary(),
        url: w.url,
        key: w.original.workingKey,
        registry: join(base, "folders.json"),
      });
      value(await folder.add(made.data.item.id));
      const at = (name: string) => join(folder.dir, `${name}.md`);
      const read = (name: string) => readFileSync(at(name), "utf8");
      // Sent in this order.
      const names = ["Refused", "Taken", "Unsent"];
      for (const name of names)
        writeFileSync(at(name), `---\ntitle: ${name}\n---\nfirst\n`);
      value(await folder.push());
      const [lost, taken, unsent] = names.map(
        (name) => /^marfa_id: (.+)$/m.exec(read(name))?.[1] ?? "",
      ) as [string, string, string];

      if (code === "item_not_found")
        expect((await w.client().deleteItem(lost)).ok).toBe(true);
      for (const name of names)
        writeFileSync(at(name), read(name).replace("first", "mine"));
      w.answerInstead(async (method, path) => {
        if (method !== "PATCH") return undefined;
        if (path === `/items/${unsent}`) await run.stop();
        else if (path !== `/items/${lost}` || code === "item_not_found")
          return undefined;
        return refused;
      });
      const run = folder.device().hold(["folders", "push", folder.dir], "root");
      await run.exited();
      w.answerInstead(() => undefined);
      const queued = value(await folder.device().queue());
      expect(
        [lost, taken].map((id) => {
          const write = queued.find((row) => row.item_id === id);
          return [write?.verdict, write?.reason];
        }),
        "the witness: the run ended after both answers",
      ).toEqual([
        ["refused", code],
        ["accepted", null],
      ]);

      if (code === "item_not_found")
        expect((await w.client().restoreItem(lost)).ok).toBe(true);
      for (const id of [lost, taken]) {
        const held = await w.client().getItem(id);
        const edited = await w.client().updateItem(id, {
          properties: { body: "theirs\n" },
          version: held.data!.item.version,
        });
        expect(edited.ok, JSON.stringify(edited.error)).toBe(true);
      }
      value(await folder.pullCatchingUp());
      expect(read("Taken")).toContain("theirs");
      expect(read("Refused"), "the refused edit was written over").toContain(
        "mine",
      );
      expect(
        value(await folder.status()).files.find(
          (file) => file.path === "Refused.md",
        ),
      ).toMatchObject({
        flag: "refused",
        reason: expect.stringContaining(code) as string,
      });
    },
    TIMEOUT,
  );
});
