import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { randomUUID } from "node:crypto";
import {
  cpSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  renameSync,
  rmSync,
  unlinkSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";
import { BindingDevice } from "../../device/binding-adapter.js";
import { CliFolder } from "../../device/cli-adapter.js";
import { withFault } from "../../utils/device-faults.js";
import { runJob } from "../../utils/own-blob-server.js";
import { pastTheGrace } from "../../utils/core-waits.js";
import { tempFolder } from "../../utils/temp-folder.js";
import {
  queue,
  TIMEOUT,
  value,
  world,
  type Instead,
  type World,
} from "./server-restored.shared.js";
import {
  asStoreBeforeFieldBases,
  requireBinary,
  requireModule,
} from "./harness.js";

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

/** A directory with one file in step at version 1, of a type that keeps both copies of a conflict, or with `linked` of one whose required link no copy can share. With `lost`, the answer to the file's create never came. */
async function followed(
  named: string,
  {
    linked = false,
    name = "Note.md",
    pull = true,
    lost = false,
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
  w.loseAnswers((method, asked) => lost && isCreate(method, asked));
  if (pull) value(await folder.push());
  else value(await folder.pushSendOnly());
  w.loseAnswers(() => false);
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

const isCreate = (method: string, path: string): boolean =>
  method === "POST" && path === "/items";

async function edits(f: Followed): Promise<unknown[][]> {
  return (await queue(f.folder.device()))
    .filter((write) => write.kind === "update_item")
    .filter((write) => write.verdict !== "accepted")
    .map((write) => [write.verdict, write.reason, write.base_version]);
}

const UNAVAILABLE = {
  status: 503,
  body: { error: { code: "service_unavailable", message: "No" } },
};

function refuseEdits(creates = false): void {
  w.answerInstead((method, asked) =>
    method === "PATCH" || (creates && isCreate(method, asked))
      ? UNAVAILABLE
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

it(
  "writes a file deleted while its save waited, where that save then goes to a conflicted copy",
  async () => {
    const f = await followed("deleted-save");
    refuseEdits();
    f.save(["one\n", "mine\n"]);
    await f.push(false);
    await f.theirs({ body: "their text\n" });
    unlinkSync(join(f.folder.dir, "Note.md"));
    await f.push(false);
    w.answerInstead(() => undefined);
    await f.push(false);
    expect(await f.copies()).toEqual([["mine\n", "as read"]]);
    expect(f.text()).toContain("their text\n");
    expect(value(await f.folder.status()).files).toEqual(
      ["Note (2).md", "Note.md"].map((path) =>
        expect.objectContaining({ path, status: "in_step" }),
      ),
    );
  },
  TIMEOUT,
);

const waited: [
  string,
  {
    theirs: Record<string, string>;
    saves: [from: string, to: string][];
    item: Record<string, unknown>;
    copy: [body: string, notes: string | undefined];
  },
][] = [
  [
    "text and a property in turn",
    {
      theirs: { body: "their text\n" },
      saves: [
        ["one\n", "one\nfirst\n"],
        ["notes: as read", "notes: first"],
        ["one\nfirst\n", "one\nfirst\nsecond\n"],
        ["notes: first", "notes: second"],
      ],
      item: { body: "their text\n", notes: "second" },
      copy: ["one\nfirst\nsecond\n", "as read"],
    },
  ],
  [
    "a property, text, and the property again",
    {
      theirs: { body: "their text\n" },
      saves: [
        ["notes: as read", "notes: first"],
        ["one\n", "mine\n"],
        ["notes: first", "notes: second"],
      ],
      item: { body: "their text\n", notes: "second" },
      copy: ["mine\n", "first"],
    },
  ],
  [
    "a property removed, then text",
    {
      theirs: { notes: "theirs" },
      saves: [
        ["notes: as read\n", ""],
        ["one\n", "mine\n"],
      ],
      item: { body: "mine\n", notes: "theirs" },
      copy: ["one\n", undefined],
    },
  ],
];

it.each(waited)(
  "leaves one conflicted copy of saves made with no connection: %s",
  async (_, { theirs, saves, item, copy }) => {
    const f = await followed("no-connection");
    await f.theirs(theirs);
    w.answerInstead(() => UNAVAILABLE);
    for (const change of saves) {
      f.save(change);
      await f.push(false);
    }
    w.answerInstead(() => undefined);
    await f.push(false);
    await f.push(false);
    expect(await f.copies()).toEqual([copy]);
    expect(await f.item()).toMatchObject(item);
    expect(await edits(f)).toEqual([]);
  },
  TIMEOUT,
);

describe("a save of a new file, where the answer to its create was lost and another writer changed the item", () => {
  const text: [string, string] = ["one\n", "mine\n"];
  const saves: [
    string,
    Parameters<typeof followed>[1],
    [from: string, to: string],
    notes: string | undefined,
    copies: [string, string | undefined][],
  ][] = [
    ["the same text", {}, text, "as read", [["mine\n", "as read"]]],
    ["another property", {}, ["notes: as read", "notes: mine"], "mine", []],
    [
      "a file that no pull had read",
      { name: "Note.txt", pull: false },
      text,
      undefined,
      [["mine\n", undefined]],
    ],
  ];
  it.each(saves)(
    "keeps the other writer's changes and the person's, after a pull: %s",
    async (_, options, change, notes, copies) => {
      const f = await followed("later-unanswered", { ...options, lost: true });
      await f.theirs({ title: "Theirs", body: "their text\n" });
      w.loseAnswers(isCreate);
      await f.push(false);
      w.loseAnswers(() => false);
      const waiting = value(await f.folder.device().queue())
        .filter(({ verdict }) => verdict === null)
        .map(({ kind }) => kind);
      expect(waiting, "the witness: the create has no answer").toContain(
        "create_item",
      );

      f.save(change);
      await f.push(false);
      expect(await f.item()).toMatchObject({
        title: "Theirs",
        body: "their text\n",
        ...(notes === undefined ? {} : { notes }),
      });
      expect(await f.copies()).toEqual(copies);
      expect(await edits(f)).toEqual([]);
    },
    TIMEOUT,
  );

  it.each([["create"], ["edit"]])(
    "makes no more than two copies, with six saves of text and a property made before the %s was answered",
    async (unanswered) => {
      const f = await followed(`later-unanswered-${unanswered}`, {
        lost: unanswered === "create",
      });
      const lose = (method: string, asked: string): boolean =>
        method === "PATCH" || isCreate(method, asked);
      if (unanswered === "edit") {
        f.save(["one\n", "one\ntwo\n"]);
        w.loseAnswers(lose);
        await f.push();
      }
      await f.theirs({ title: "Theirs", body: "their text\n" });
      w.loseAnswers(lose);
      await f.push(false);
      w.loseAnswers(() => false);
      refuseEdits(true);
      const words = ["as read", "first", "second", "third"];
      for (const [n, word] of words.slice(1).entries()) {
        f.save(["one\n", `one\n${word}\n`]);
        await f.push(false);
        f.save([`notes: ${words[n]}`, `notes: ${word}`]);
        await f.push(false);
      }
      w.answerInstead(() => undefined);
      await f.push(false);
      await f.push(false);
      const item = await f.item();
      expect(item).toMatchObject({ title: "Theirs", body: "their text\n" });
      const copies = await f.copies();
      expect(copies.length).toBeLessThanOrEqual(2);
      expect(copies.map(([body]) => body)).toContainEqual(
        expect.stringContaining("one\nthird\nsecond\nfirst\n"),
      );
      expect([item.notes, ...copies.map(([, notes]) => notes)]).toContain(
        "third",
      );
    },
    TIMEOUT,
  );

  it(
    "makes one version more and no copy where the other writer changed nothing",
    async () => {
      const f = await followed("later-unanswered-alone", { lost: true });
      w.loseAnswers(isCreate);
      await f.push(false);
      w.loseAnswers(() => false);
      f.save(["one\n", "mine\n"]);
      await f.push(false);
      expect(await f.item()).toMatchObject({
        body: "mine\n",
        notes: "as read",
      });
      expect((await w.client().getItem(f.id)).data.item.version).toBe(2);
      expect(await f.copies()).toEqual([]);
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

  const choices: ("item" | "file")[] = ["item", "file"];
  const watching: ["item" | "file", boolean][] = [
    ["item", false],
    ["item", true],
    ["file", false],
    ["file", true],
  ];

  /** A file held in conflict twice over the other writer's body, whose notes the other writer changed too. */
  async function inConflict(label: string): Promise<Followed> {
    const f = await followed(label, { linked: true });
    await f.theirs({ body: "their text\n", notes: "theirs" });
    f.save(["one\n", "mine\n"]);
    await f.push();
    f.save(["mine\n", "mine, later\n"]);
    await f.push();
    expect(await edits(f)).toEqual(held(2));
    return f;
  }

  /** Another writer's new item, which the next pull writes into the directory. */
  async function another(f: Followed, title: string): Promise<void> {
    const client = w.client();
    const { type } = (await client.getItem(f.id)).data.item;
    const url = `https://${title}.example`;
    const made = await client.createItem({ type, properties: { title, url } });
    expect(made.ok, JSON.stringify(made.error)).toBe(true);
  }

  /** The body of each text the folder keeps. */
  const kept = (f: Followed): (string | undefined)[] =>
    readdirSync(f.folder.dir)
      .filter((name) => name.startsWith(".marfa-kept-"))
      .map((name) => readFileSync(join(f.folder.dir, name), "utf8"))
      .map((text) => text.split("---\n").at(-1));

  /** What each choice leaves: the item, and the file once a push has brought it the rest of the item. */
  async function settledAs(
    f: Followed,
    text: "item" | "file",
    mine = "mine, later\n",
  ): Promise<void> {
    const body = text === "item" ? "their text\n" : mine;
    expect(value(await f.folder.conflicts()).conflicts).toEqual([]);
    expect(kept(f)).toEqual(text === "item" ? [mine] : []);
    await f.push(false);
    const waiting = (await edits(f)).filter((edit) => edit[0] !== "refused");
    expect(waiting).toEqual([]);
    expect(await f.item()).toMatchObject({ body });
    expect(f.text().split("---\n").at(-1)).toBe(body);
    expect(value(await f.folder.status()).files).toEqual(
      expect.arrayContaining([
        expect.objectContaining({ item_id: f.id, status: "in_step" }),
      ]),
    );
  }

  it.each(watching)(
    "settles with the text the person chose, by the command the push gives, and changes no other file: the %s's, with a watch running: %s",
    async (text, watched) => {
      const f = await inConflict(`settle-${text}-${String(watched)}`);
      const said = await f.push(watched ? false : true);
      const [file] = value(await f.folder.status()).files;
      expect(file).toMatchObject({ path: "Note.md", flag: "conflict" });
      const reason = file?.reason ?? "";
      expect(said).toContain(`Note.md is held, not sent: ${reason}`);
      expect(value(await f.folder.conflicts()).conflicts).toEqual([
        { path: "Note.md", item: f.id, reason },
      ]);
      const watch = watched ? f.folder.watchText() : undefined;
      if (watch !== undefined)
        await vi.waitFor(() => expect(watch.stdout).toContain(reason), 30_000);
      else await another(f, "Other");
      const files = (): string[] =>
        readdirSync(f.folder.dir).filter((name) => name.endsWith(".md"));

      const command = [...reason.matchAll(/`marfa ([^`]+)`/g)]
        .map(([, one]) => (one ?? "").split(" "))
        .find((one) => one.some((word) => word.startsWith(`--use-${text}=`)));
      const { text: done } = value(
        await f.folder.device().rootReportText(command ?? []),
      );
      expect(done).toContain("Note.md is settled");
      expect(files()).toEqual(["Note.md"]);
      await watch?.stop();
      await settledAs(f, text);
      if (!watched) expect(files()).toContain("Other.md");
      expect(await f.item()).toMatchObject({ notes: "theirs" });
      const now = text === "item" ? "their text\n" : "mine, later\n";
      f.save([now, `${now}and more\n`]);
      await f.push(false);
      expect(await f.item()).toMatchObject({ body: `${now}and more\n` });
      expect(kept(f)).toEqual(text === "item" ? ["mine, later\n"] : []);
    },
    TIMEOUT,
  );

  /** A file saved from a buffer that shows no version the device knows, whose conflicted copy the server refused. */
  async function uncopied(
    label: string,
  ): Promise<{ f: Followed; first: string; path: string }> {
    const f = await followed(label, { linked: true });
    const first = f.text();
    f.save(["one\n", "one\ntwo\n"]);
    await f.push(false);
    const second = f.text();
    const path = join(f.folder.dir, "Note.md");
    writeFileSync(path, first.replace("one\n", "their text\n"));
    await f.push();
    writeFileSync(path, `${second}mine\n`);
    await f.push(false);
    return { f, first, path };
  }

  it.each(choices)(
    "settles a file whose conflicted copy the server refused: %s",
    async (text) => {
      const { f, first, path } = await uncopied(`refused-copy-${text}`);
      const said = await f.push(false);
      const [file] = value(await f.folder.status()).files;
      expect(file).toMatchObject({ path: "Note.md", flag: "conflict" });
      expect(file?.reason).toContain("url: Required");
      expect(said).toContain(
        `Note.md is held, not sent: ${file?.reason ?? ""}`,
      );
      writeFileSync(path, first.replace("one\n", "older text, and mine\n"));
      await f.push(false);
      const copies = (await queue(f.folder.device())).filter(
        (write) => write.kind === "create_item",
      );
      expect(copies).toHaveLength(1);
      await f.theirs({ notes: "theirs" });
      const done = value(await f.folder.settleConflicts(text, "Note.md"));
      expect(done).toMatchObject({ not_settled: [], exit: 0 });
      await settledAs(f, text, "older text, and mine\n");
      const notes = text === "item" ? "theirs" : "as read";
      expect(await f.item()).toMatchObject({ notes });
    },
    TIMEOUT,
  );

  it(
    "asks no more for a conflicted copy the server refused once its file is deleted, and writes the item's file again",
    async () => {
      const { f, path } = await uncopied("refused-copy-deleted");
      const [file] = value(await f.folder.status()).files;
      expect(file, "the witness").toMatchObject({ flag: "conflict" });
      unlinkSync(path);
      await f.push(false);
      expect(f.text()).toMatch(/their text\n$/);
      expect(await f.item()).toMatchObject({ body: "their text\n" });
      const waits = (await queue(f.folder.device())).filter(
        ({ verdict }) => verdict !== "accepted" && verdict !== "merged",
      );
      expect(waits).toEqual([]);
      expect(value(await f.folder.conflicts()).conflicts).toEqual([]);
    },
    TIMEOUT,
  );

  it(
    "says that the file stays where its item was purged after the server refused its conflicted copy",
    async () => {
      const { f } = await uncopied("refused-copy-purged");
      const client = w.client();
      expect((await client.deleteItem(f.id)).ok).toBe(true);
      expect((await client.purgeItem(f.id)).ok).toBe(true);
      const done = value(await f.folder.settleConflicts("item", "Note.md"));
      expect(done.exit).toBe(3);
      expect(done.settled[0]?.waits).toContain("still holds its own text");
      await f.push(false);
      expect(f.text()).toMatch(/mine\n$/);
      expect(kept(f)).toEqual(["one\ntwo\nmine\n"]);
    },
    TIMEOUT,
  );

  it.each(choices)(
    "settles a file once another app has added a type: %s",
    async (text) => {
      const f = await inConflict(`type-added-${text}`);
      const type = { id: `user.${fresh("added")}`, fields: {} };
      const added = await w.client().registerType(type as never);
      expect(added.ok, JSON.stringify(added.error)).toBe(true);
      const done = value(await f.folder.settleConflicts(text, "Note.md"));
      expect(done).toMatchObject({ not_settled: [], exit: 0 });
      await settledAs(f, text);
    },
    TIMEOUT,
  );

  it.each(choices)(
    "changes nothing where the server drops out as the copy is rebuilt for an added type, and settles once it answers: %s",
    async (text) => {
      const f = await inConflict(`cut-${text}`);
      const type = { id: `user.${fresh("added")}`, fields: {} };
      const added = await w.client().registerType(type as never);
      expect(added.ok, JSON.stringify(added.error)).toBe(true);
      // The listing is read only while the copy is built again.
      w.answerInstead((method, path) =>
        method === "GET" && path === "/items"
          ? {
              status: 503,
              body: { error: { code: "service_unavailable", message: "No" } },
            }
          : undefined,
      );
      const cut = await f.folder.settleConflicts(text, "Note.md");
      expect(cut).toMatchObject({
        ok: false,
        refusal: { code: "hydration_incomplete" },
      });
      expect(await edits(f)).toEqual(held(2));
      expect(kept(f)).toEqual([]);
      w.answerInstead(() => undefined);
      value(await f.folder.settleConflicts(text, "Note.md"));
      await settledAs(f, text);
    },
    TIMEOUT,
  );

  it.each(choices)(
    "settles a file moved since the last push by the path it had, and lets go of nothing for one that is gone: %s",
    async (text) => {
      const f = await inConflict(`moved-${text}`);
      f.rename("Moved.md");
      const place = join(f.folder.dir, "Note.md");
      const other = `---\nurl: https://${randomUUID()}.example\n---\nnew\n`;
      writeFileSync(place, other);
      const done = value(
        await f.folder.settleConflicts(text, "Note.md", "Other.md"),
      );
      expect(done.settled).toMatchObject([{ path: "Moved.md" }]);
      expect(done.not_settled).toMatchObject([{ path: "Other.md" }]);
      expect(done.exit).toBe(3);
      expect(readFileSync(place, "utf8")).toBe(other);
      await settledAs(f, text);

      const gone = await inConflict(`gone-${text}`);
      unlinkSync(join(gone.folder.dir, "Note.md"));
      const left = value(await gone.folder.settleConflicts(text, "Note.md"));
      expect(left.settled).toEqual([]);
      expect(left.not_settled).toMatchObject([{ path: "Note.md" }]);
      expect(await edits(gone)).toEqual(held(2));
    },
    TIMEOUT,
  );

  it(
    "sends a save made since the last push with the file's text, where it met the other writer's change too",
    async () => {
      const f = await inConflict("since");
      f.save(["notes: as read", "notes: mine"]);
      const done = value(await f.folder.settleConflicts("file", "Note.md"));
      expect(done.not_settled).toEqual([]);
      await settledAs(f, "file");
      expect(await f.item()).toMatchObject({ notes: "mine" });
    },
    TIMEOUT,
  );

  it(
    "sends the tier the person changed with the text",
    async () => {
      const f = await inConflict("tier");
      f.save(["tier: library", "tier: feed"], ["later", "last"]);
      await f.push();
      const done = value(await f.folder.settleConflicts("file", "Note.md"));
      expect(done.not_settled).toEqual([]);
      expect(await f.item()).toMatchObject({
        body: "mine, last\n",
        notes: "theirs",
        tier: "feed",
      });
    },
    TIMEOUT,
  );

  it.each(["device", "server"])(
    "says what the person can do where the %s refuses the file's text, and then takes the item's",
    async (by) => {
      const f = await inConflict(`refused-by-${by}`);
      const link = /url: .*\n/.exec(f.text())?.[0] ?? "";
      const taken = `https://${randomUUID()}.example`;
      const client = w.client();
      const { type } = (await client.getItem(f.id)).data.item;
      await client.createItem({ type, properties: { url: taken } });
      f.save([link, by === "device" ? "" : `url: ${taken}\n`]);
      await f.push();
      const [held] = value(await f.folder.status()).files;
      expect(held).toMatchObject({ flag: "conflict" });
      if (by === "device") expect(held?.reason).toContain("url: Required");

      const left = value(await f.folder.settleConflicts("file", "Note.md"));
      expect(left).toMatchObject({ settled: [], exit: 3 });
      const [file] = value(await f.folder.status()).files;
      expect(file).toMatchObject({ status: "held", flag: "refused" });
      expect(file?.reason).toContain("--use-item=Note.md");
      expect(file?.reason?.includes("--use-file=")).toBe(by === "server");
      expect(left.not_settled[0]?.reason).toContain(file?.reason);
      expect(f.text()).toContain("mine, later\n");
      const done = value(await f.folder.settleConflicts("item", "Note.md"));
      expect(done).toMatchObject({ not_settled: [], exit: 0 });
      await settledAs(f, "item");
    },
    TIMEOUT,
  );

  it.each([
    [2, true],
    [4, false],
  ])(
    "sends the text on the item's newer version where another writer changes it %s times as it is sent: settled %s",
    async (times, settled) => {
      const f = await inConflict(`again-${String(times)}`);
      let left = times;
      const changing: Instead = async (method, path) => {
        const sent = method === "PATCH" && path.startsWith("/items/");
        if (!sent || left === 0) return undefined;
        left -= 1;
        w.answerInstead(() => undefined);
        await f.theirs({ body: `their text ${String(left)}\n` });
        w.answerInstead(changing);
        return undefined;
      };
      w.answerInstead(changing);
      const done = value(await f.folder.settleConflicts("file", "Note.md"));
      expect(done.settled.map(({ path }) => path)).toEqual(
        settled ? ["Note.md"] : [],
      );
      expect(done.exit).toBe(settled ? 0 : 3);
      w.answerInstead(() => undefined);
      if (settled) return settledAs(f, "file");
      expect(await edits(f)).toHaveLength(1);
      expect(value(await f.folder.conflicts()).conflicts).toHaveLength(1);
      expect(await f.item()).toMatchObject({ body: "their text 1\n" });
      expect(f.text()).toContain("mine, later\n");
    },
    TIMEOUT,
  );

  it.each(["taken out", "taken out at once", "restored"])(
    "names the changes of a note deleted while it was in conflict, until they are %s",
    async (end) => {
      const f = await inConflict(`deleted-${end.replaceAll(" ", "-")}`);
      await f.push(false);
      rmSync(join(f.folder.dir, "Note.md"));
      if (end !== "taken out at once") {
        await f.push(false);
        await pastTheGrace();
        await f.push(false);
        const { left } = value(await f.folder.status());
        expect(left.map(({ item }) => item)).toEqual([f.id, f.id]);
      }
      const refused = await f.folder.remove();
      expect(refused.ok).toBe(false);
      expect(JSON.stringify(refused)).toContain(`--use-item=${f.id}`);
      if (end === "restored") {
        const restored = await w.client().restoreItem(f.id);
        expect(restored.ok, JSON.stringify(restored.error)).toBe(true);
        await f.push(false);
        expect(f.text()).toContain("mine, later\n");
        expect(value(await f.folder.conflicts())).toMatchObject({
          conflicts: [{ path: "Note.md" }],
          left: [],
        });
        return;
      }
      const done = value(await f.folder.settleConflicts("item", f.id));
      expect(done).toMatchObject({ not_settled: [], exit: 0 });
      expect(kept(f).sort()).toEqual(["mine\n", "mine, later\n"]);
      expect(value(await f.folder.status()).left).toEqual([]);
      value(await f.folder.remove());
    },
    TIMEOUT,
  );

  it.each(["link", "text", "notes", "title"])(
    "keeps a new note's refused save only where more than its link changed: %s",
    async (end) => {
      // A title no other item has, so that the link below is one.
      const name = `${fresh(end)}.md`;
      const { folder, id } = await followed(`new-${end}`, {
        linked: true,
        name,
        // The create sets it, and no file shows it.
        defaults: { extra: "set by the folder" },
      });
      const client = w.client();
      const { type } = (await client.getItem(id)).data.item;
      const url = `https://${randomUUID()}.example`;
      await client.createItem({ type, properties: { url } });
      const path = join(folder.dir, "Shop.md");
      const text = `my words [[${name.replace(".md", "")}]]`;
      const title = end === "title" ? "title: mine\n" : "";
      const front = `url: ${url}\n${title}notes: mine`;
      writeFileSync(path, `---\n${front}\n---\n${text}\n`);
      value(await folder.pushSendOnly());
      const shop = async () =>
        value(await folder.status()).files.find((f) => f.path === "Shop.md");
      const refused = (await shop())?.item_id;
      expect((await shop())?.reason, "the witness").toContain("was refused");

      let saved = readFileSync(path, "utf8").replace(url, `${url}/mine`);
      if (end !== "link") {
        const was = end === "text" ? "my words" : `${end}: mine`;
        expect(saved).toContain(was);
        saved = saved.replace(
          was,
          end === "text" ? "others" : `${end}: theirs`,
        );
      }
      writeFileSync(path, saved);
      value(await folder.push());
      expect(await shop()).toMatchObject({ status: "in_step" });
      const { left } = value(await folder.status());
      expect(left.map(({ item }) => item)).toEqual(
        end === "link" ? [] : [refused],
      );
      expect((await folder.remove()).ok).toBe(end === "link");
    },
    TIMEOUT,
  );

  it(
    "takes the change of a file in conflict that moved to another folder out of the one it left",
    async () => {
      const f = await inConflict("moved-away");
      const client = w.client();
      const { type } = (await client.getItem(f.id)).data.item;
      const made = await client.createFolder({
        title: fresh("other"),
        query: { types: [type] },
        defaults: { type },
      });
      const root = join(f.folder.dir, "..");
      const other = new CliFolder(join(root, "Other"), {
        binary: requireBinary(),
        url: w.url,
        key: w.original.workingKey,
        registry: join(root, "folders.json"),
      });
      value(await other.add(made.data!.item.id));
      value(await other.push());
      const moved = join(other.dir, "Note.md");
      renameSync(join(f.folder.dir, "Note.md"), moved);
      await f.push(false);
      value(await other.push());
      await pastTheGrace();
      await f.push(false);
      const before = readFileSync(moved, "utf8");
      const { left } = value(await f.folder.status());
      expect(left.map(({ item }) => item)).toEqual([f.id, f.id]);
      expect(value(await f.folder.conflicts())).toMatchObject({
        conflicts: [],
        left,
      });
      const done = value(await f.folder.settleConflicts("item", "Note.md"));
      expect(done).toMatchObject({ not_settled: [], exit: 0 });
      expect(kept(f).sort()).toEqual(["mine\n", "mine, later\n"]);
      expect(value(await f.folder.status()).left).toEqual([]);
      expect(readFileSync(moved, "utf8")).toBe(before);
      value(await f.folder.remove());
    },
    TIMEOUT,
  );

  it(
    "keeps no copy of the text while an earlier save has no answer",
    async () => {
      const f = await inConflict("unanswered");
      f.save(["later", "last"]);
      w.loseAnswers((method) => method === "PATCH");
      await f.push();
      const left = value(await f.folder.settleConflicts("item", "Note.md"));
      expect(left).toMatchObject({ settled: [], exit: 3 });
      expect(kept(f)).toEqual([]);
      w.loseAnswers(() => false);
      value(await f.folder.settleConflicts("item", "Note.md"));
      await settledAs(f, "item", "mine, last\n");
    },
    TIMEOUT,
  );

  it(
    "lists the text it kept where the file's directory was renamed, until the person discards it",
    async () => {
      const f = await inConflict("kept-moved");
      const at = (name: string): string => join(f.folder.dir, name);
      mkdirSync(at("Work"));
      f.rename("Work/Note.md");
      value(await f.folder.settleConflicts("item", "Work/Note.md"));
      renameSync(at("Work"), at("Archive"));
      await f.push(false);
      const [text] = value(await f.folder.kept()).kept;
      expect(text?.path).toMatch(/^Archive\/\.marfa-kept-/);
      const { discarded } = value(await f.folder.discardKept());
      expect(discarded).toEqual([text?.path]);
      expect(readdirSync(at("Archive"))).toEqual(["Note.md"]);
    },
    TIMEOUT,
  );

  it(
    "goes on listing the text it kept where it is when the file's directory is copied",
    async () => {
      const f = await inConflict("kept-copied");
      const at = (name: string): string => join(f.folder.dir, name);
      mkdirSync(at("Work"));
      f.rename("Work/Note.md");
      value(await f.folder.settleConflicts("item", "Work/Note.md"));
      const [before] = value(await f.folder.kept()).kept;
      // The walk meets the copy first.
      cpSync(at("Work"), at("A copy"), { recursive: true });
      await f.push(false);
      const listed = value(await f.folder.kept()).kept;
      expect(listed.map(({ path }) => path)).toEqual([before?.path]);
      const { discarded } = value(await f.folder.discardKept());
      expect(discarded).toEqual([before?.path]);
      expect(readdirSync(at("Work"))).toEqual(["Note.md"]);
    },
    TIMEOUT,
  );

  it.each([
    ["item", "crash-after-text-kept"],
    ["item", "crash-after-edits-let-go"],
    ["file", "crash-after-edits-let-go"],
  ] as const)(
    "keeps the person's text where a settle stops, and settles when it is run again: the %s's, at %s",
    async (text, at) => {
      const f = await inConflict(`stopped-${text}-${at}`);
      const stopped = await withFault(`${at}=Note.md`, () =>
        f.folder.settleConflicts(text, "Note.md").catch(() => undefined),
      );
      expect(stopped?.ok ?? false).toBe(false);
      expect(f.text()).toContain("mine, later\n");
      const lets = at === "crash-after-edits-let-go";
      expect(await edits(f)).toEqual(lets ? [] : held(2));
      value(await f.folder.settleConflicts(text, "Note.md"));
      await f.push(false);
      expect(value(await f.folder.conflicts()).conflicts).toEqual([]);
      expect([f.text(), ...kept(f)].join("\n")).toContain("mine, later\n");
      expect(await f.item()).toMatchObject({
        body: text === "item" ? "their text\n" : "mine, later\n",
        notes: "theirs",
      });
    },
    TIMEOUT,
  );

  it.each(choices)(
    "is listed and settled through a binding: %s",
    async (text) => {
      const f = await inConflict(`bound-${text}`);
      const device = await BindingDevice.start({
        module: requireModule(),
        store: join(f.folder.dir, "..", "binding.sqlite"),
        url: w.url,
        key: w.original.workingKey,
        registry: join(f.folder.dir, "..", "folders.json"),
      });
      try {
        const bound = device.folder(f.folder.dir);
        expect(value(await bound.conflicts())).toMatchObject([
          { path: "Note.md", item: f.id },
        ]);
        const done = value(await bound.settleConflicts(["Note.md"], text));
        expect(done.notSettled).toEqual([]);
        expect(done.settled).toMatchObject([{ path: "Note.md" }]);
        const listed = value(await bound.kept()).map((file) => file.path);
        expect(listed).toEqual(done.settled.flatMap((file) => file.kept ?? []));
      } finally {
        await device.close();
      }
      await settledAs(f, text);
    },
    TIMEOUT,
  );
});

it.each([
  ["body, kept in a conflicted copy", "body", "theirs\n", ["newest\n"]],
  ["extra, merged into the item", "extra", "newest", []],
] as const)(
  "shows a later save over an older dead one once the server takes it: %s",
  async (_, field, item, copies) => {
    const f = await followed("over-dead", { extraBy: "last_writer_wins" });
    const line = (text: string): string =>
      field === "body" ? `---\n${text}\n` : `extra: ${text}\n`;
    await f.theirs({ [field]: field === "body" ? "as read\n" : "as read" });
    await f.push(false);
    w.answerInstead((method, path) =>
      method === "PATCH" && path.startsWith("/items/")
        ? { status: 200, body: "unreadable" }
        : undefined,
    );
    f.save([line("as read"), line("older")]);
    for (let pass = 0; pass < 5; pass += 1) await f.push(false);
    w.answerInstead(() => undefined);
    await f.theirs({ [field]: field === "body" ? "theirs\n" : "theirs" });
    await f.push(false);
    const verdicts = async (): Promise<unknown[]> =>
      (await edits(f)).map(([verdict]) => verdict);
    expect(await verdicts()).toEqual(["dead"]);
    expect(f.text()).toContain(line("older"));

    f.save([line("older"), line("newest")]);
    await f.push(false);
    expect(f.text()).toContain(line(item.trimEnd()));
    expect((await f.item())[field]).toBe(item);
    expect((await f.copies()).map(([body]) => body)).toEqual(copies);
    expect(await verdicts()).toContain("dead");
  },
  TIMEOUT,
);
