import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { randomUUID } from "node:crypto";
import { readFileSync, renameSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { CliFolder } from "../../device/cli-adapter.js";
import { runJob } from "../../utils/own-blob-server.js";
import { tempFolder } from "../../utils/temp-folder.js";
import {
  queue,
  TIMEOUT,
  value,
  world,
  type World,
} from "./server-restored.shared.js";
import { asStoreBeforeFieldBases, requireBinary } from "./harness.js";

interface Held {
  body?: unknown;
  notes?: unknown;
  extra?: unknown;
  title?: unknown;
  tier: unknown;
}

interface Followed {
  folder: CliFolder;
  id: string;
  text(): string;
  rename(name: string): void;
  /** Saves the file with each `from` changed to its `to`. */
  save(...changes: [from: string, to: string][]): void;
  push(sendOnly?: boolean): Promise<string>;
  theirs(properties: Record<string, unknown>): Promise<void>;
  /** Another writer's edit of the conflicted copy. */
  inCopy(properties: Record<string, unknown>): Promise<void>;
  item(): Promise<Held>;
  /** The problems the folder's last report counts. */
  problems(): Promise<unknown>;
  /** The body and notes of each conflicted copy. */
  copies(): Promise<[body: unknown, notes: unknown][]>;
  dropCopy(purged: boolean): Promise<void>;
  /** Adds the file `name` beside this one. */
  beside(name: string): void;
  /** The titles the item and each conflicted copy link to. */
  links(): Promise<{ item: unknown[]; copies: unknown[][] }>;
}

let w: World;

beforeAll(async () => {
  w = await world("second-save");
}, TIMEOUT);

afterEach(() => {
  w.answerInstead(() => undefined);
  w.loseAnswers(() => false);
});

const fresh = (name: string): string => `${name}-${randomUUID().slice(0, 8)}`;

/** A directory with one file in step at version 1, of a type that keeps both copies of a conflict, or with `linked` of one whose required link no copy can share. */
async function followed(
  named: string,
  {
    linked = false,
    name = "Note.md",
    pull = true,
    front = true,
    titleBy = "keep_both_copies",
    extraBy = "keep_both_copies",
    titleMax = 500,
    defaults = {},
  } = {},
): Promise<Followed> {
  const client = w.client();
  const label = fresh(named);
  const type = `user.${label}`;
  const registered = await client.registerType({
    id: type,
    fields: {
      url: { type: "string", required: linked },
      title: { type: "string", max_length: titleMax },
      body: { type: "string" },
      notes: { type: "string" },
      extra: { type: "string" },
    },
    ...(linked ? { link_field: "url" } : {}),
    merge_policy: {
      default: "keep_both_copies",
      fields: { title: titleBy, extra: extraBy },
    },
  } as never);
  expect(registered.ok, JSON.stringify(registered.error)).toBe(true);
  const made = await client.createFolder({
    title: label,
    query: { types: [type] },
    defaults: { type, properties: defaults },
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  const root = tempFolder(`marfa-${label}-`);
  const dir = join(root, "Home");
  const folder = new CliFolder(dir, {
    binary: requireBinary(),
    url: w.url,
    key: w.original.workingKey,
    registry: join(root, "folders.json"),
  });
  value(await folder.add(made.data.item.id));
  let path = join(dir, name);
  writeFileSync(
    path,
    name.endsWith(".md") && front
      ? `---\nurl: https://${label}.example\nnotes: as read\n---\none\n`
      : "one\n",
  );
  if (pull) value(await folder.push());
  else value(await folder.pushSendOnly());
  const all = async (): Promise<(Held & { id: string; copy: boolean })[]> => {
    const page = await client.listItems({ type, limit: 100 });
    expect(page.ok, JSON.stringify(page.error)).toBe(true);
    return Promise.all(
      page.data.data.map(async ({ id }) => {
        const got = (await client.getItem(id)).data;
        return {
          ...(got.item.properties as Omit<Held, "tier">),
          tier: got.item.tier,
          id,
          copy: got.metadata.tags.includes("conflicted-copy"),
        };
      }),
    );
  };
  const id = (await all())[0]?.id ?? "";
  const copy = async (): Promise<string> =>
    (await all()).find((item) => item.copy)?.id ?? "";
  const text = (): string => readFileSync(path, "utf8");
  return {
    folder,
    id,
    text,
    rename: (to) => {
      renameSync(path, join(dir, to));
      path = join(dir, to);
    },
    save: (...changes) => {
      const next = changes.reduce((now, [from, to]) => {
        expect(now).toContain(from);
        return now.replace(from, to);
      }, text());
      writeFileSync(path, next);
    },
    push: async (sendOnly = true) => {
      const said = await (sendOnly
        ? folder.pushSendOnlyText()
        : folder.pushText());
      return value(said);
    },
    theirs: async (properties) => {
      const { version } = (await client.getItem(id)).data.item;
      const edited = await client.updateItem(id, { version, properties });
      expect(edited.ok, JSON.stringify(edited.error)).toBe(true);
    },
    inCopy: async (properties) => {
      const held = await copy();
      const { version } = (await client.getItem(held)).data.item;
      const edited = await client.updateItem(held, { version, properties });
      expect(edited.ok, JSON.stringify(edited.error)).toBe(true);
    },
    item: async () =>
      (await all()).find((item) => item.id === id) ?? { tier: undefined },
    problems: async () => {
      const health = await folder
        .device()
        .rootReport<{ totals: { problems: unknown } }>([
          "folders",
          "health",
          made.data.item.id,
        ]);
      return value(health).totals.problems;
    },
    copies: async () =>
      (await all())
        .filter((item) => item.copy)
        .map(({ body, notes }): [unknown, unknown] => [body, notes])
        .sort(),
    dropCopy: async (purged) => {
      const held = await copy();
      expect((await client.deleteItem(held)).ok).toBe(true);
      if (purged) expect((await client.purgeItem(held)).ok).toBe(true);
    },
    beside: (other) => {
      writeFileSync(join(dir, other), "beside\n");
    },
    links: async () => {
      const items = await all();
      const of = async (from: string): Promise<unknown[]> => {
        const edges = await client.listItemEdges(from, {
          edge_type: "references",
        });
        return edges.data.data
          .filter(({ from_id }) => from_id === from)
          .map(({ to_id }) => items.find((item) => item.id === to_id)?.title);
      };
      const copies = items.filter((item) => item.copy);
      return {
        item: await of(id),
        copies: await Promise.all(copies.map((item) => of(item.id))),
      };
    },
  };
}

async function edits(f: Followed): Promise<unknown[]> {
  return (await queue(f.folder.device()))
    .filter((write) => write.kind === "update_item")
    .filter((write) => write.verdict !== "accepted")
    .map((write) => [write.verdict, write.reason, write.base_version]);
}

function refuseEdits(): void {
  w.answerInstead((method) =>
    method === "PATCH"
      ? {
          status: 503,
          body: { error: { code: "service_unavailable", message: "No" } },
        }
      : undefined,
  );
}

describe("a later save of a file another writer's change met", () => {
  const files: [string, Parameters<typeof followed>[1]][] = [
    ["note", {}],
    ["text", { name: "Note.txt" }],
    ["bare", { front: false, pull: false }],
  ];
  it.each(files)(
    "goes to a conflicted copy, never over the other writer's text: %s",
    async (label, options) => {
      const f = await followed(`later-${label}`, options);
      await f.theirs({ body: "their text\n", extra: "theirs" });
      f.save(["one\n", "mine\n"]);
      await f.push();
      for (const [from, to] of [
        ["mine\n", "mine, later\n"],
        ["mine, later\n", "mine, last\n"],
      ] as const) {
        f.save([from, to]);
        expect(await f.push()).toMatch(
          /^Note\.(md|txt): .* a conflicted copy keeps your text/m,
        );
      }
      const [file] = value(await f.folder.status()).files;
      expect(file).toMatchObject({ status: "in_step", flag: "copied" });
      expect(file?.reason).toContain(`marfa folders push ${f.folder.dir}`);
      expect(await f.problems()).toEqual([{ code: "conflict", count: 1 }]);
      const notes = label === "note" ? "as read" : undefined;
      expect(await f.item()).toMatchObject({
        title: "Note",
        body: "their text\n",
        extra: "theirs",
        ...(notes === undefined ? {} : { notes }),
      });
      expect(await f.copies()).toEqual([["mine, last\n", notes]]);

      f.save(["mine, last\n", "their text\n"]);
      await f.push();
      expect(value(await f.folder.status()).files[0]?.flag).toBeUndefined();
    },
    TIMEOUT,
  );

  it.each([[true], [false]])(
    "goes to the one copy with every save made before the server answered, send-only: %s",
    async (sendOnly) => {
      const f = await followed(`later-queued-${String(sendOnly)}`);
      await f.theirs({ body: "their text\n" });
      refuseEdits();
      for (const change of [
        ["one\n", "mine\n"],
        ["mine\n", "mine, later\n"],
        ["mine, later\n", "mine, last\n"],
      ] as const) {
        f.save([...change]);
        await f.push(sendOnly);
      }
      w.answerInstead(() => undefined);
      await f.push(sendOnly);
      await f.push(sendOnly);
      expect(await f.item()).toMatchObject({ body: "their text\n" });
      expect(await f.copies()).toEqual([["mine, last\n", "as read"]]);
    },
    TIMEOUT,
  );

  it(
    "keeps what another writer put in the copy, and what the file shows in a copy of its own",
    async () => {
      const f = await followed("later-copy-changed");
      const named = fresh("Named");
      f.beside(`${named}.md`);
      await f.theirs({ body: "their text\n" });
      f.save(["one\n", "mine\n"]);
      await f.push();
      f.save(["mine\n", "mine, later\n"]);
      await f.push();
      await f.inCopy({ body: "their words in the copy\n" });
      f.save(["mine, later\n", `mine, last [[${named}]]\n`]);
      await f.push();
      f.save(["mine, last", "mine, end"]);
      await f.push();
      expect(await f.item()).toMatchObject({ body: "their text\n" });
      expect(await f.copies()).toEqual([
        [`mine, end [[${named}]]\n`, "as read"],
        ["their words in the copy\n", "as read"],
      ]);
      const links = await f.links();
      expect(links.item).toEqual([]);
      expect(links.copies.sort()).toEqual([[], [named]]);
    },
    TIMEOUT,
  );

  it(
    "is judged on the version the file showed after a save that merged, and sends a property of its own on the newest",
    async () => {
      const f = await followed("later-merged");
      await f.theirs({ body: "their text\n" });
      f.save(["notes: as read", "notes: mine"]);
      await f.push();
      // The witness: the first save merged beside the other writer's text, which the file does not show.
      expect(await f.item()).toMatchObject({
        body: "their text\n",
        notes: "mine",
      });
      expect(f.text()).toMatch(/one\n$/);

      f.save(["notes: mine", "notes: mine, later"], ["one\n", "one, more\n"]);
      await f.push();
      expect(await f.item()).toMatchObject({
        body: "their text\n",
        notes: "mine, later",
      });
      expect(await f.copies()).toEqual([["one, more\n", "mine, later"]]);
    },
    TIMEOUT,
  );

  it(
    "keeps its property on the item and its text in the one copy, where saves of both waited for the server",
    async () => {
      const f = await followed("later-both");
      await f.theirs({ body: "their text\n" });
      f.save(["notes: as read", "notes: first"]);
      await f.push();
      refuseEdits();
      for (const [from, to] of [
        ["first", "second"],
        ["second", "third"],
      ] as const) {
        f.save([`notes: ${from}`, `notes: ${to}`], ["one\n", `one\n${to}\n`]);
        await f.push();
      }
      w.answerInstead(() => undefined);
      await f.push();
      f.save(["one\n", "one, last\n"]);
      await f.push();
      expect(await f.item()).toMatchObject({
        body: "their text\n",
        notes: "third",
      });
      expect((await f.copies()).map(([body]) => body)).toEqual([
        "one, last\nthird\nsecond\n",
      ]);
    },
    TIMEOUT,
  );

  it(
    "makes no copy where the only other edit is one of its own that is stuck",
    async () => {
      const f = await followed("later-stuck");
      w.answerInstead((method, path) =>
        method === "PATCH" && path === `/items/${f.id}`
          ? {
              status: 422,
              body: {
                error: { code: "idempotency_key_reused", message: "No" },
              },
            }
          : undefined,
      );
      f.save(["one\n", "mine\n"]);
      await f.push();
      expect(await edits(f)).toEqual([["blocked", "key_spent", 1]]);
      w.answerInstead(() => undefined);
      for (const [from, to] of [
        ["mine\n", "mine, later\n"],
        ["mine, later\n", "mine, last\n"],
      ] as const) {
        f.save([from, to]);
        await f.push(false);
      }
      expect(await f.item()).toMatchObject({ body: "mine, last\n" });
      expect(await f.copies()).toEqual([]);
    },
    TIMEOUT,
  );

  it(
    "takes each new name of the file as the title, with no copy",
    async () => {
      const f = await followed("later-renamed");
      for (const [name, title] of [
        ["Second.md", "Second"],
        ["Third.md", "Third"],
      ] as const) {
        f.save(["one\n", "one\nmore\n"]);
        await f.push();
        f.rename(name);
        await f.push();
        expect(await f.item()).toMatchObject({ title });
      }
      expect(await f.copies()).toEqual([]);
    },
    TIMEOUT,
  );

  it(
    "keeps a new name and what another writer added, once the save that carried the name met the person's own earlier one",
    async () => {
      const f = await followed("later-own", {
        titleBy: "last_writer_wins",
      });
      refuseEdits();
      f.save(["one\n", "mine\n"]);
      await f.push();
      f.rename("Plan.md");
      f.save(["mine\n", "mine, later\n"]);
      await f.push();
      w.answerInstead(() => undefined);
      await f.theirs({ title: "Theirs", extra: "theirs" });
      for (const _ of [1, 2, 3]) await f.push();
      expect(await f.item()).toMatchObject({
        title: "Plan",
        body: "mine, later\n",
        extra: "theirs",
      });
    },
    TIMEOUT,
  );

  it(
    "leaves another writer's property on the item, where the save after the one that met it met the person's own earlier text",
    async () => {
      const f = await followed("later-own-property");
      w.loseAnswers((method) => method === "PATCH");
      f.save(["one\n", "one\ntwo\n"]);
      await f.push(false);
      w.loseAnswers(() => false);
      await f.theirs({ notes: "theirs" });
      refuseEdits();
      f.save(["notes: as read", "notes: mine"], ["two\n", "two\nthree\n"]);
      await f.push(false);
      w.answerInstead(() => undefined);
      f.save(["three\n", "three\nfour\n"]);
      for (const _ of [1, 2]) await f.push(false);
      expect(await f.item()).toMatchObject({
        body: "one\ntwo\nthree\nfour\n",
        notes: "theirs",
      });
      expect((await f.copies()).map(([, notes]) => notes)).toContain("mine");
    },
    TIMEOUT,
  );
});

describe("a later save, after what came between it and the one before", () => {
  it(
    "goes to the copy, after a push that stopped between two writes of the save before it",
    async () => {
      const f = await followed("later-stopped");
      await f.theirs({ body: "their text\n" });
      f.save(["notes: as read", "notes: first"]);
      await f.push();

      let reached = (): void => undefined;
      let release = (): void => undefined;
      const sent = new Promise<void>((resolve) => (reached = resolve));
      const free = new Promise<void>((resolve) => (release = resolve));
      let edits = 0;
      w.answerInstead(async (method) => {
        if (method !== "PATCH" || (edits += 1) < 2) return undefined;
        reached();
        await free;
        return undefined;
      });
      f.save(["notes: first", "notes: second"], ["one\n", "mine\n"]);
      const push = f.folder.hold([
        "folders",
        "push",
        "--send-only",
        f.folder.dir,
      ]);
      await sent;
      await push.stop();
      release();
      w.answerInstead(() => undefined);

      await f.push();
      f.save(["notes: second", "notes: third"], ["mine\n", "mine, later\n"]);
      await f.push();
      expect(await f.item()).toMatchObject({
        body: "their text\n",
        notes: "third",
      });
      expect((await f.copies()).map(([body]) => body)).toEqual([
        "mine, later\n",
      ]);
    },
    TIMEOUT,
  );

  it(
    "carries again what the device refused of the save before it, once the required link is back in the file",
    async () => {
      const f = await followed("later-refused", { linked: true });
      const [link = ""] = /^url: .*\n/m.exec(f.text()) ?? [];
      await f.theirs({
        body: "their text\n",
        url: `https://${fresh("other")}.example`,
      });
      f.save(["notes: as read", "notes: first"]);
      await f.push();
      f.save(
        ["notes: first", "notes: second"],
        ["one\n", "mine\n"],
        [link, ""],
      );
      await f.push();
      // The witness: the save went in two edits, and the device refused the one with no link.
      expect(await f.item()).toMatchObject({
        body: "their text\n",
        notes: "second",
      });
      expect(value(await f.folder.status()).files[0]?.flag).toBe("refused");
      expect(await edits(f)).toEqual([]);

      f.save(["---\n", `---\n${link}`]);
      await f.push(false);
      expect(await edits(f)).toEqual([["blocked", "conflict_unresolved", 1]]);
      expect(f.text()).toMatch(/mine\n$/);
    },
    TIMEOUT,
  );

  it(
    "carries again what the device refused of a save made while the save before it waited for the server",
    async () => {
      const f = await followed("later-refused-waiting", { linked: true });
      const [link = ""] = /^url: .*\n/m.exec(f.text()) ?? [];
      refuseEdits();
      f.save(["notes: as read", "notes: first"]);
      await f.push();
      f.save(["one\n", "mine\n"], [link, ""]);
      await f.push();
      expect(value(await f.folder.status()).files[0]?.flag).toBe("refused");
      w.answerInstead(() => undefined);
      await f.push();
      expect(await f.item()).toMatchObject({ body: "one\n", notes: "first" });

      f.save(["---\n", `---\n${link}`]);
      await f.push(false);
      expect(await f.item()).toMatchObject({ body: "mine\n", notes: "first" });
      expect(f.text()).toMatch(/mine\n$/);
    },
    TIMEOUT,
  );

  it(
    "queues the edit of a save that the device refuses in part once, however often the file is read",
    async () => {
      const f = await followed("later-refused-reread", { linked: true });
      const [link = ""] = /^url: .*\n/m.exec(f.text()) ?? [];
      await f.theirs({
        body: "their text\n",
        url: `https://${fresh("other")}.example`,
      });
      f.save(["notes: as read", "notes: first"]);
      await f.push();
      refuseEdits();
      f.save(
        ["notes: first", "notes: second"],
        ["one\n", "mine\n"],
        [link, ""],
      );
      await f.push();
      const queued = await edits(f);
      // The witness: the save queued one edit, and the device refused the other.
      expect(queued).toHaveLength(1);
      expect(value(await f.folder.status()).files[0]?.flag).toBe("refused");
      await f.push();
      await f.push();
      expect(await edits(f)).toEqual(queued);
    },
    TIMEOUT,
  );

  it(
    "sends a corrected name while the device still refuses another part of the save",
    async () => {
      const f = await followed("later-refused-name", {
        linked: true,
        titleMax: 9,
      });
      const [link = ""] = /^url: .*\n/m.exec(f.text()) ?? [];
      await f.theirs({
        body: "their text\n",
        url: `https://${fresh("other")}.example`,
      });
      f.save(["notes: as read", "notes: first"]);
      await f.push();
      f.save(["one\n", "mine\n"], [link, ""]);
      f.rename("A name too long.md");
      await f.push();
      expect(await f.item()).toMatchObject({ title: "Note" });

      f.rename("Next.md");
      await f.push();
      expect(await f.item()).toMatchObject({
        title: "Next",
        body: "their text\n",
      });
      expect(value(await f.folder.status()).files[0]?.flag).toBe("refused");
    },
    TIMEOUT,
  );

  it(
    "goes to a conflicted copy of its own, after an upgrade of a store that held no record of what the save before it met",
    async () => {
      const f = await followed("later-upgraded");
      await f.theirs({ body: "their text\n" });
      f.save(["one\n", "mine\n"]);
      await f.push();
      asStoreBeforeFieldBases(join(f.folder.dir, ".marfa", "core.sqlite"));
      f.save(["mine\n", "mine, later\n"]);
      await f.push();
      await f.push();
      expect(await f.item()).toMatchObject({ body: "their text\n" });
      expect((await f.copies()).map(([body]) => body)).toEqual([
        "mine\n",
        "mine, later\n",
      ]);
    },
    TIMEOUT,
  );

  const unseen: [string, Parameters<typeof followed>[1]][] = [
    [
      "a default of the folder",
      { pull: false, defaults: { extra: "by default" } },
    ],
    [
      "a property the newest edit wins",
      { pull: false, extraBy: "last_writer_wins" },
    ],
  ];
  it.each(unseen)(
    "makes no copy where it adds what the file never showed and the older versions are thinned: %s",
    async (label, options) => {
      const f = await followed(
        `later-thinned-${String(options?.defaults === undefined)}`,
        options,
      );
      if (options?.defaults === undefined) await f.theirs({ extra: "theirs" });
      const saves = ["one\n", "two\n", "three\n", "four\n", "five\n"];
      for (const [at, from] of saves.slice(0, -1).entries()) {
        f.save([from, saves[at + 1] ?? ""]);
        await f.push();
      }
      const config = (await w.operator().getConfig()).data as Record<
        string,
        unknown
      >;
      const thin = await w
        .operator()
        .updateConfig({ ...config, version_max_versions: 1 });
      expect(thin.ok, JSON.stringify(thin.error)).toBe(true);
      await runJob(
        w.operator(),
        "version-thinning",
        AbortSignal.timeout(30_000),
      );
      const { extra } = await f.item();
      expect(extra, label).toBeDefined();
      f.save(["notes: as read\n", "notes: as read\nextra: mine\n"]);
      await f.push();
      expect(await f.item()).toMatchObject({ body: "five\n", extra: "mine" });
      expect(await f.copies()).toEqual([]);
    },
    TIMEOUT,
  );

  it.each([[false], [true]])(
    "goes to a new copy before the item's text takes its place, once its copy is gone from the server for good: %s",
    async (purged) => {
      const f = await followed(`copy-gone-${String(purged)}`);
      await f.theirs({ body: "their text\n" });
      f.save(["one\n", "mine\n"]);
      await f.push();
      const flag = async (): Promise<[unknown, string]> => {
        const [file] = value(await f.folder.status()).files;
        return [file?.flag, file?.reason ?? ""];
      };
      expect((await flag())[0]).toBe("copied");

      await f.dropCopy(purged);
      const said = await f.push();
      const [gone, reason] = await flag();
      expect(gone).toBe("uncopied");
      expect(reason).toContain("is in the bin or purged");
      expect(reason).not.toContain("a conflicted copy keeps your text");
      expect(said).toContain(`Note.md: ${reason}`);
      expect(await f.problems()).toEqual([{ code: "held_file", count: 1 }]);

      await f.push(false);
      expect(f.text()).toMatch(/their text\n$/);
      expect(await f.item()).toMatchObject({ body: "their text\n" });
      expect(await f.copies()).toEqual([["mine\n", "as read"]]);
      expect((await flag())[0]).toBeUndefined();
    },
    TIMEOUT,
  );

  it.each([[false], [true]])(
    "links the copy to what its text names and leaves the item's links alone, with both saves made before the server answered: %s",
    async (waited) => {
      const f = await followed(`copy-links-${String(waited)}`);
      // A name of its own: one that another folder's item has too names neither.
      const [first, second] = [fresh("First"), fresh("Then")];
      f.beside(`${first}.md`);
      f.beside(`${second}.md`);
      f.save(["one\n", `one [[${first}]]\n`]);
      await f.push();
      expect(await f.links()).toEqual({ item: [first], copies: [] });
      await f.theirs({ body: "their text\n" });
      if (waited) refuseEdits();
      f.save([`one [[${first}]]\n`, "mine\n"]);
      await f.push();
      f.save(["mine\n", `mine [[${second}]]\n`]);
      await f.push();
      w.answerInstead(() => undefined);
      await f.push(false);
      await f.push(false);
      expect(await f.copies()).toEqual([[`mine [[${second}]]\n`, "as read"]]);
      expect(await f.links()).toEqual({
        item: [first],
        copies: [[second]],
      });
    },
    TIMEOUT,
  );

  it(
    "links the copy to what its text names where a pull follows a run killed once the copy was made",
    async () => {
      const f = await followed("copy-links-killed");
      const second = fresh("Then");
      f.beside(`${second}.md`);
      await f.push();
      await f.theirs({ body: "their text\n" });
      refuseEdits();
      f.save(["one\n", "mine\n"]);
      await f.push();
      f.save(["mine\n", `mine [[${second}]]\n`]);
      await f.push();
      let edits = 0;
      w.answerInstead(async (method) => {
        if (method !== "PATCH" || (edits += 1) < 2) return undefined;
        await run.stop();
        return { status: 503, body: {} };
      });
      const run = f.folder
        .device()
        .hold(["folders", "push", f.folder.dir, "--send-only"], "root");
      await run.exited();
      w.answerInstead(() => undefined);
      expect(
        (await f.copies()).map(([body]) => body),
        "the witness: the run ended after the answer that made the copy",
      ).toEqual(["mine\n"]);
      value(await f.folder.pullCatchingUp());
      await f.push(false);
      await f.push(false);
      expect(await f.copies()).toEqual([[`mine [[${second}]]\n`, "as read"]]);
      expect(await f.links()).toEqual({ item: [], copies: [[second]] });
    },
    TIMEOUT,
  );
});

describe("a file in conflict that no copy can settle", () => {
  const held = (saves: number): unknown[] =>
    Array.from({ length: saves }, () => ["blocked", "conflict_unresolved", 1]);

  const met: [string, Record<string, string>, string, string][] = [
    ["body", { body: "their text\n" }, "one", "mine"],
    ["front", { notes: "theirs" }, "notes: as read", "notes: mine"],
    // A pull writes the other writer's notes and version into the file around the held text.
    ["over", { body: "their text\n", notes: "theirs" }, "one", "mine"],
  ];
  it.each(met)(
    "holds each later save on the version the file showed, one made after the held ones are withdrawn too: %s",
    async (label, theirs, was, mine) => {
      const f = await followed(`held-${label}`, { linked: true });
      await f.theirs(theirs);
      const server = await f.item();
      f.save([was, mine]);
      await f.push(false);
      expect(await edits(f)).toEqual(held(1));
      f.save([mine, `${mine}, later`]);
      await f.push(false);
      expect(await edits(f)).toEqual(held(2));
      for (const { id } of await queue(f.folder.device()))
        value(await f.folder.device().withdraw(id));
      f.save([", later", ", last"]);
      await f.push(false);
      expect(await edits(f)).toEqual(held(1));
      expect(await f.item()).toEqual(server);
    },
    TIMEOUT,
  );

  it(
    "sends with the next save what of a held edit met no other change",
    async () => {
      const f = await followed("held-rest", { linked: true });
      await f.theirs({ body: "their text\n" });
      f.save(["notes: as read\n", ""], ["one\n", "mine\n"]);
      await f.push(false);
      expect(await f.item()).toMatchObject({ notes: "as read" });
      f.save(["mine\n", "mine, later\n"]);
      await f.push(false);
      const item = await f.item();
      expect(item).toMatchObject({ body: "their text\n" });
      expect(item.notes).toBeUndefined();
    },
    TIMEOUT,
  );

  it.each([[false], [true]])(
    "is named with the commands that settle it, which do, with a watch running: %s",
    async (watched) => {
      const f = await followed(`settle-${String(watched)}`, { linked: true });
      await f.theirs({ body: "their text\n" });
      f.save(["one\n", "mine\n"]);
      await f.push(false);
      f.save(["mine\n", "mine, later\n"]);
      const said = await f.push(false);
      const [file] = value(await f.folder.status()).files;
      expect(file).toMatchObject({ path: "Note.md", flag: "conflict" });
      const reason = file?.reason ?? "";
      expect(said).toContain(`Note.md is held, not sent: ${reason}`);
      const watch = watched ? f.folder.watchText() : undefined;
      if (watch !== undefined)
        await vi.waitFor(() => expect(watch.stdout).toContain(reason), 30_000);

      const [pause, withdraw, ...after] = [
        ...reason.matchAll(/`marfa ([^`]+)`/g),
      ].map(([, command]) => (command ?? "").split(" "));
      const again = /again for (\S+),/.exec(reason)?.[1] ?? "";
      for (const command of [
        pause ?? [],
        withdraw ?? [],
        [...(withdraw ?? []).slice(0, -1), again],
        ...after,
      ])
        value(await f.folder.device().rootReportText(command));
      expect(f.text()).toMatch(/their text\n$/);
      expect(await edits(f)).toEqual([]);
      await watch?.stop();
      f.save(["their text\n", "their text, and mine\n"]);
      await f.push(false);
      expect(await f.item()).toMatchObject({ body: "their text, and mine\n" });
    },
    TIMEOUT,
  );
});
