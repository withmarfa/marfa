import { randomUUID } from "node:crypto";
import { existsSync, readFileSync, renameSync, writeFileSync } from "node:fs";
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
async function twoFolders(kind: Kind, takerHolds = true, tag?: string) {
  const { type, name } = KINDS[kind];
  const label = `moved-${randomUUID().slice(0, 8)}`;
  const base = tempFolder(`marfa-${label}-`);
  const under = (dir: string, key: string): CliFolder =>
    new CliFolder(join(base, dir), {
      binary: requireBinary(),
      url: w.url,
      key,
      registry: join(base, "folders.json"),
    });
  const added = async (dir: string, holds: boolean): Promise<CliFolder> => {
    const tag = holds ? label : `not-${label}`;
    const made = await w.client().createFolder({
      title: `${label} ${dir}`,
      query: { types: [type], filter: `tags contains "${tag}"` },
      defaults: { type, tags: [label] },
    });
    expect(made.ok, JSON.stringify(made.error)).toBe(true);
    const folder = under(dir, w.original.workingKey);
    value(await folder.add(made.data.item.id));
    value(await folder.push());
    return folder;
  };
  const left = await added("Left", true);
  const taker = await added("Taker", takerHolds);
  const of = async (folder: CliFolder) =>
    value(await folder.status()).files.find(({ path }) => path === name);
  writeFileSync(
    join(left.dir, name),
    tag ? `---\ntags: [${label}, ${tag}]\n---\nfirst\n` : "first\n",
  );
  value(await left.push());
  const id = (await of(left))?.item_id ?? "";
  return {
    left,
    leftUnder: (key: string) => under("Left", key),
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
    pushAll: async (first: string, from = left): Promise<void> => {
      if (first === "the folder it left") {
        value(await from.push());
        await pastTheGrace();
        value(await from.push());
      }
      value(await taker.push());
      value(await taker.push());
      value(await from.push());
      if (first !== "the folder it left") {
        await pastTheGrace();
        value(await from.push());
      }
    },
  };
}

const ORDERS = ["the folder it moved to", "the folder it left"].map(
  (first) => ({ first }),
);
const EACH = (["note", "text file", "picture"] as const).flatMap((kind) =>
  ORDERS.map(({ first }) => ({ kind, first })),
);

const DOWN = {
  status: 503,
  body: { error: { code: "unavailable", message: "Not now." } },
};

/** Answers each edit of the item so, and every other request as the server does. */
const answerEdits = (id: string, status: number, code: string): void => {
  w.answerInstead((method, path) =>
    method === "PATCH" && path === `/items/${id}`
      ? { status, body: { error: { code, message: "Not taken." } } }
      : undefined,
  );
};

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

  it.for(EACH)(
    "keeps both texts where the server refuses a $kind's waiting change after the move, when $first looks first",
    { timeout: TIMEOUT },
    async ({ kind, first }) => {
      const f = await twoFolders(kind);
      answerEdits(f.id, 503, "unavailable");
      f.save("mine");
      value(await f.left.push());
      await f.changeElsewhere("theirs");
      f.move();
      answerEdits(f.id, 422, "validation_error");
      await f.pushAll(first);
      expect(f.shown()).toBe("mine");
      expect((await f.of(f.taker))?.flag).toBe("refused");
      expect(await f.items()).toEqual([{ id: f.id, text: "theirs" }]);
    },
  );

  it.for(ORDERS)(
    "sends a moved note's text and tags where the first folder's key may not write it, when $first looks first",
    { timeout: TIMEOUT },
    async ({ first }) => {
      const f = await twoFolders("note", true, "gone");
      const barred = f.leftUnder(
        await w.keyFor({ "core.note": "read", "system.folder": "read" }),
      );
      f.save("mine");
      const path = join(f.left.dir, KINDS.note.name);
      const text = readFileSync(path, "utf8");
      expect(text).toContain("gone");
      writeFileSync(path, text.replace("gone", "added"));
      await barred.push();
      expect(await f.items(), "the witness").toEqual([
        { id: f.id, text: "first" },
      ]);
      f.move();
      if (first === "the folder it left") await barred.push();
      value(await f.taker.push());
      value(await f.taker.push());
      expect(await f.items()).toEqual([{ id: f.id, text: "mine" }]);
      const { tags } = (await w.client().getItem(f.id)).data.metadata;
      expect(tags).toContain("added");
      expect(tags).not.toContain("gone");
      expect(f.shown()).toBe("mine");
    },
  );

  it.for([
    "the answer to the save was lost",
    "another device wrote while the save waited",
  ])(
    "sends a tag and a tier typed in a note after its move, and adds no tag back, where %s",
    { timeout: TIMEOUT },
    async (why) => {
      const f = await twoFolders("note", true, "gone");
      const lost = why.includes("lost");
      const client = w.client();
      if (lost) w.loseAnswers((method) => method === "PATCH");
      else answerEdits(f.id, 503, "unavailable");
      f.save("mine");
      await f.left.push();
      f.move();
      if (!lost) await f.changeElsewhere("theirs");
      expect((await client.removeTag(f.id, "gone")).ok).toBe(true);
      w.loseAnswers(() => false);
      w.answerInstead(() => undefined);
      const path = join(f.taker.dir, KINDS.note.name);
      const text = readFileSync(path, "utf8");
      const typed = text
        .replace("gone", "gone, added")
        .replace("tier: library", "tier: feed");
      expect(typed).toMatch(
        /gone, added[^]*tier: feed|tier: feed[^]*gone, added/,
      );
      writeFileSync(path, typed);
      await f.pushAll("the folder it moved to");
      const { item, metadata } = (await client.getItem(f.id)).data;
      expect(metadata.tags).toContain("added");
      expect(metadata.tags).not.toContain("gone");
      expect(item.tier).toBe("feed");
      expect((await f.items()).map(({ text }) => text).sort()).toEqual(
        lost ? ["mine"] : ["mine", "theirs"],
      );
    },
  );

  it(
    "goes when its item is put in the bin, where only a tag of the moved note waited",
    async () => {
      const f = await twoFolders("note", true, "kept");
      const client = w.client();
      w.answerInstead((method) => (method === "GET" ? undefined : DOWN));
      const from = join(f.left.dir, KINDS.note.name);
      const text = readFileSync(from, "utf8");
      writeFileSync(from, text.replace("kept", "kept, added"));
      value(await f.left.push());
      f.move();
      w.answerInstead(() => undefined);
      await f.pushAll("the folder it moved to");
      const { tags } = (await client.getItem(f.id)).data.metadata;
      expect(tags, "the witness").toContain("added");
      expect(f.shown(), "the witness").toBe("first");
      expect((await client.deleteItem(f.id)).ok).toBe(true);
      value(await f.taker.push());
      expect(existsSync(join(f.taker.dir, KINDS.note.name))).toBe(false);
    },
    TIMEOUT,
  );

  it.for(ORDERS)(
    "ends with the newest save of a picture saved, moved and saved again before either folder sends, when $first looks first",
    { timeout: TIMEOUT },
    async ({ first }) => {
      const f = await twoFolders("picture");
      w.answerInstead((method) => (method === "GET" ? undefined : DOWN));
      f.save("older");
      value(await f.left.push());
      f.move();
      value(await f.taker.push());
      writeFileSync(join(f.taker.dir, KINDS.picture.name), "newest\n");
      value(await f.taker.push());
      w.answerInstead(() => undefined);
      await f.pushAll(first);
      expect(await f.items()).toEqual([{ id: f.id, text: "newest" }]);
      expect(f.shown()).toBe("newest");
    },
  );

  it(
    "keeps a refused edit of a moved note while a tag of it waits",
    async () => {
      const f = await twoFolders("note", true, "kept");
      answerEdits(f.id, 422, "validation_error");
      f.save("mine");
      value(await f.left.push());
      w.answerInstead((method, path) => {
        if (path === `/items/${f.id}/tags`)
          return { status: 503, body: { error: { code: "unavailable" } } };
        if (method !== "PATCH" || path !== `/items/${f.id}`) return undefined;
        return {
          status: 422,
          body: { error: { code: "validation_error", message: "Not taken." } },
        };
      });
      const path = join(f.left.dir, KINDS.note.name);
      writeFileSync(
        path,
        readFileSync(path, "utf8").replace("kept", "kept, added"),
      );
      value(await f.left.push());
      f.move();
      await f.changeElsewhere("theirs");
      answerEdits(f.id, 422, "validation_error");
      await f.pushAll("the folder it moved to");
      expect(f.shown()).toBe("mine");
      expect((await f.of(f.taker))?.flag).toBe("refused");
      const { tags } = (await w.client().getItem(f.id)).data.metadata;
      expect(tags).toContain("added");
    },
    TIMEOUT,
  );

  it(
    "sends a moved note's edit under one key from both folders, and once another device wrote since",
    async () => {
      const f = await twoFolders("note");
      const edits = () =>
        w.writes.filter(({ line }) => line === `PATCH /items/${f.id}`);
      answerEdits(f.id, 503, "unavailable");
      f.save("mine");
      value(await f.left.push());
      f.move();
      value(await f.taker.push());
      w.answerInstead(() => undefined);
      value(await f.left.push());
      await f.changeElsewhere("theirs");
      const before = edits().length;
      value(await f.taker.push());
      value(await f.taker.push());
      expect(edits().length, "the taker sent it too").toBeGreaterThan(before);
      const sent = edits().map(({ body, key }) => JSON.stringify([body, key]));
      expect(new Set(sent).size).toBe(1);
      expect(await f.items()).toEqual([{ id: f.id, text: "theirs" }]);
      expect(f.shown()).toBe("theirs");
    },
    TIMEOUT,
  );

  it(
    "sends the same requests from both folders where the first of a moved note's two edits conflicts",
    async () => {
      const f = await twoFolders("note", false, "kept");
      value(await f.taker.push());
      await f.changeElsewhere("theirs");
      w.answerInstead((method) => (method === "GET" ? undefined : DOWN));
      f.save("mine");
      value(await f.left.push());
      const path = join(f.left.dir, KINDS.note.name);
      const text = readFileSync(path, "utf8");
      writeFileSync(path, text.replace("kept", "kept, added"));
      value(await f.left.push());
      f.move();
      w.answerInstead(() => undefined);
      value(await f.taker.push());
      value(await f.left.push());
      const waits = async (folder: CliFolder) =>
        value(await folder.device().queue()).filter(
          ({ verdict }) => verdict === null || verdict === "blocked",
        );
      expect([await waits(f.left), await waits(f.taker)]).toEqual([[], []]);
      expect((await f.items()).map(({ text }) => text).sort()).toEqual([
        "mine",
        "theirs",
      ]);
    },
    TIMEOUT,
  );

  it(
    "leaves the edits of a moved note with the first folder while one waits for the person",
    async () => {
      const f = await twoFolders("note");
      answerEdits(f.id, 422, "idempotency_key_reused");
      f.save("mine");
      value(await f.left.push());
      f.save("mine again");
      value(await f.left.push());
      const edits = async (folder: CliFolder) =>
        value(await folder.device().queue()).filter(
          ({ kind }) => kind === "update_item",
        );
      expect((await edits(f.left)).at(0)?.reason).toBe("key_spent");
      f.move();
      await f.pushAll("the folder it moved to");
      expect(await edits(f.taker)).toEqual([]);
      expect((await edits(f.left)).length).toBe(2);
    },
    TIMEOUT,
  );

  it.for(["confirm", "restore"] as const)(
    "asks once about a large move of files without an ID, and not again after a %s",
    { timeout: TIMEOUT },
    async (answer) => {
      const f = await twoFolders("text file");
      const names = Array.from(
        { length: 12 },
        (_, n) => `Move ${String(n)}.txt`,
      );
      for (const name of names)
        writeFileSync(join(f.left.dir, name), `${name}\n`);
      value(await f.left.push());
      const items = await f.items();
      for (const name of names)
        renameSync(join(f.left.dir, name), join(f.taker.dir, name));
      const asked = async (): Promise<number> =>
        value(await f.left.push()).scan.paused;
      await asked();
      await pastTheGrace();
      expect(await asked(), "the witness").toBe(12);
      if (answer === "confirm") value(await f.left.confirm());
      else value(await f.left.restore());
      expect([await asked(), await asked()]).toEqual([0, 0]);
      value(await f.taker.push());
      expect(await asked()).toBe(0);
      const taken = value(await f.taker.status()).files;
      expect(taken.map(({ item_id }) => item_id)).toEqual(
        expect.arrayContaining(
          items.map(({ id }) => id).filter((id) => id !== f.id),
        ),
      );
      expect((await f.items()).length).toBe(items.length);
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
