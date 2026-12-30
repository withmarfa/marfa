import { randomUUID } from "node:crypto";
import { readFileSync, renameSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { afterEach, beforeAll, describe, expect, it } from "vitest";
import { CliFolder, type HeldCommand } from "../../device/cli-adapter.js";
import { pastTheGrace } from "../../utils/core-waits.js";
import { tempFolder } from "../../utils/temp-folder.js";
import { pollUntil, pollWithin } from "../../utils/wait.js";
import { requireBinary } from "./harness.js";
import { TIMEOUT, value, world, type World } from "./server-restored.shared.js";

let w: World;

beforeAll(async () => {
  w = await world("moved-unsent");
}, TIMEOUT);

const watches: HeldCommand[] = [];

afterEach(async () => {
  w.answerInstead(() => undefined);
  await Promise.all(watches.splice(0).map((watch) => watch.stop()));
});

const KINDS = {
  note: { type: "core.note", name: "Note.md" },
  "text file": { type: "core.note", name: "Note.txt" },
  picture: { type: "core.file", name: "Picture.png" },
};
type Kind = keyof typeof KINDS;

/** Two directories on one Mac whose folders hold the same items, or the second none of them. The first has a file in step at version 1, which the second has not seen. */
async function twoFolders(kind: Kind, takerHolds = true) {
  const { type, name } = KINDS[kind];
  const label = `moved-${randomUUID().slice(0, 8)}`;
  const base = tempFolder(`marfa-${label}-`);
  const added = async (dir: string, holds: boolean): Promise<CliFolder> => {
    const tag = holds ? label : `not-${label}`;
    const made = await w.client().createFolder({
      title: `${label} ${dir}`,
      query: { types: [type], filter: `tags contains "${tag}"` },
      defaults: { type, tags: [label] },
    });
    expect(made.ok, JSON.stringify(made.error)).toBe(true);
    const folder = new CliFolder(join(base, dir), {
      binary: requireBinary(),
      url: w.url,
      key: w.original.workingKey,
      registry: join(base, "folders.json"),
    });
    value(await folder.add(made.data.item.id));
    value(await folder.push());
    return folder;
  };
  const left = await added("Left", true);
  const taker = await added("Taker", takerHolds);
  const of = async (folder: CliFolder) =>
    value(await folder.status()).files.find(({ path }) => path === name);
  writeFileSync(join(left.dir, name), "first\n");
  value(await left.push());
  const id = (await of(left))?.item_id ?? "";
  return {
    left,
    taker,
    id,
    of,
    shown: (): string | undefined =>
      readFileSync(join(taker.dir, name), "utf8").split("---\n").at(-1)?.trim(),
    save: (text: string): void => {
      const path = join(left.dir, name);
      const was = readFileSync(path, "utf8").split("---\n").slice(0, -1);
      writeFileSync(path, [...was, `${text}\n`].join("---\n"));
    },
    items: async (): Promise<{ id: string; text: string }[]> => {
      const page = await w.client().listItems({
        type,
        tags: [label],
        limit: 100,
      });
      expect(page.ok, JSON.stringify(page.error)).toBe(true);
      return Promise.all(
        page.data.data.map(async (item) => {
          const { body, blob_ref } = item.properties as Record<string, string>;
          const text = blob_ref
            ? new TextDecoder().decode(
                (await w.client().downloadBlob(blob_ref)).data,
              )
            : (body ?? "");
          return { id: item.id, text: text.trim() };
        }),
      );
    },
    move: (): void => {
      renameSync(join(left.dir, name), join(taker.dir, name));
    },
    changeElsewhere: async (text: string): Promise<void> => {
      const client = w.client();
      const { version } = (await client.getItem(id)).data.item;
      const sent = await client.uploadBlob(
        new TextEncoder().encode(text),
        "image/png",
      );
      const edited = await client.updateItem(id, {
        version,
        properties:
          kind === "picture"
            ? { blob_ref: sent.data!.hash }
            : { body: `${text}\n` },
      });
      expect(edited.ok, JSON.stringify(edited.error)).toBe(true);
    },
    pushAll: async (first: string): Promise<void> => {
      if (first === "the folder it left") {
        value(await left.push());
        await pastTheGrace();
        value(await left.push());
      }
      value(await taker.push());
      value(await taker.push());
      value(await left.push());
      if (first !== "the folder it left") {
        await pastTheGrace();
        value(await left.push());
      }
    },
  };
}

const EACH = (["note", "text file", "picture"] as const).flatMap((kind) =>
  ["the folder it moved to", "the folder it left"].map((first) => ({
    kind,
    first,
  })),
);

describe("a file moved to another folder on the Mac", () => {
  it.for(EACH)(
    "keeps the change of a $kind the server refused, and is flagged there, when $first looks first",
    { timeout: TIMEOUT },
    async ({ kind, first }) => {
      const f = await twoFolders(kind);
      await f.changeElsewhere("theirs");
      w.answerInstead((method, path) =>
        method === "PATCH" && path === `/items/${f.id}`
          ? {
              status: 422,
              body: {
                error: { code: "validation_error", message: "Not taken." },
              },
            }
          : undefined,
      );
      f.save("mine");
      value(await f.left.push());
      expect((await f.of(f.left))?.flag, "the witness").toBe("refused");

      f.move();
      await f.pushAll(first);
      expect(f.shown()).toBe("mine");
      expect(await f.of(f.taker)).toMatchObject({
        status: "held",
        flag: "refused",
        reason: expect.stringContaining(
          "validation_error: Not taken.",
        ) as string,
      });
      expect((await f.of(f.left))?.flag).toBeUndefined();
      expect(await f.items()).toEqual([{ id: f.id, text: "theirs" }]);
    },
  );

  it.for(EACH)(
    "takes a later version in a $kind that moved with nothing unsent, when $first looks first",
    { timeout: TIMEOUT },
    async ({ kind, first }) => {
      const f = await twoFolders(kind);
      await f.changeElsewhere("theirs");
      f.move();
      await f.pushAll(first);
      expect(f.shown()).toBe("theirs");
      expect(await f.items()).toEqual([{ id: f.id, text: "theirs" }]);
    },
  );

  it(
    "is taken by a watch within a minute of the server answering for its item",
    async ({ signal }) => {
      const f = await twoFolders("note", false);
      let asked = false;
      w.answerInstead((method, path) => {
        if (method !== "POST" || path !== "/items/bulk-get") return undefined;
        asked = true;
        return {
          status: 503,
          body: { error: { code: "unavailable", message: "Not now." } },
        };
      });
      f.move();
      watches.push(f.taker.watch());
      await pollUntil(
        "the watch asked for the item",
        async () => asked || undefined,
        signal,
      );
      // Past the pass that asked, so that nothing but the watch's own next look takes the file.
      await pastTheGrace();
      expect((await f.of(f.taker))?.item_id, "the witness").toBeUndefined();
      w.answerInstead(() => undefined);
      await pollWithin(
        60_000,
        "the watch",
        async () => (await f.of(f.taker))?.item_id === f.id || undefined,
        signal,
      );
    },
    TIMEOUT,
  );
});
