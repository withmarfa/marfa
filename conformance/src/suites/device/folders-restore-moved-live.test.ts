import { randomUUID } from "node:crypto";
import { existsSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { beforeAll, describe, expect, it } from "vitest";
import { CliFolder } from "../../device/cli-adapter.js";
import { pastTheGrace } from "../../utils/core-waits.js";
import { tempFolder } from "../../utils/temp-folder.js";
import { requireBinary } from "./harness.js";
import { TIMEOUT, value, world, type World } from "./server-restored.shared.js";

let w: World;

beforeAll(async () => {
  w = await world("restore-moved");
}, TIMEOUT);

describe("a restore of a large removal whose files moved to another folder on the Mac", () => {
  it(
    "writes back only what is in no folder, asks nothing again and makes no second item",
    async () => {
      const label = `moved-${randomUUID().slice(0, 8)}`;
      const base = tempFolder(`marfa-${label}-`);
      const added = async (name: string, tag: string): Promise<CliFolder> => {
        const made = await w.client().createFolder({
          title: `${label} ${name}`,
          query: { types: ["core.note"], filter: `tags contains "${tag}"` },
          defaults: { type: "core.note", tags: [label] },
        });
        expect(made.ok, JSON.stringify(made.error)).toBe(true);
        const folder = new CliFolder(join(base, name), {
          binary: requireBinary(),
          url: w.url,
          key: w.original.workingKey,
          registry: join(base, "folders.json"),
        });
        value(await folder.add(made.data.item.id));
        value(await folder.push());
        return folder;
      };
      const left = await added("Left", label);
      const taker = await added("Taker", `not-${label}`);
      // Two carry no ID, few enough that the record kept of them pauses nothing by itself.
      const names = Array.from(
        { length: 30 },
        (_, at) => `Note ${at}.${at < 28 ? "md" : "txt"}`,
      );
      const [gone, ...moved] = names;
      for (const name of names) writeFileSync(join(left.dir, name), name);
      value(await left.pushConfirmingAdditions());
      rmSync(join(left.dir, gone!));
      for (const name of moved)
        renameSync(join(left.dir, name), join(taker.dir, name));
      expect(value(await left.push()).scan.paused, "the witness").toBe(30);

      expect(value(await left.restore())).toMatchObject({
        put_back: 1,
        not_written_back: [],
      });
      expect(existsSync(join(left.dir, gone!))).toBe(true);
      expect(moved.filter((name) => existsSync(join(left.dir, name)))).toEqual(
        [],
      );
      await pastTheGrace();
      expect(
        value(await left.push()).scan.paused,
        "the person was asked again about files that moved",
      ).toBe(0);
      value(await taker.push());
      value(await left.push());
      const items = await w.client().listItems({
        type: "core.note",
        tags: [label],
        limit: 100,
      });
      expect(items.ok, JSON.stringify(items.error)).toBe(true);
      expect(items.data.data).toHaveLength(30);
    },
    TIMEOUT,
  );
});
