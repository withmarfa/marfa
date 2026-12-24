import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { existsSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { BindingDevice } from "../../device/binding-adapter.js";
import { CliFolder } from "../../device/cli-adapter.js";
import { tempFolder } from "../../utils/temp-folder.js";
import {
  queue,
  TIMEOUT,
  value,
  world,
  type World,
} from "./server-restored.shared.js";
import { requireBinary, requireModule } from "./harness.js";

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
  path: string;
  text(): string;
  /** Saves the file with each `from` changed to its `to`. */
  save(...changes: [from: string, to: string][]): void;
  push(sendOnly?: boolean): Promise<string>;
  theirs(properties: Record<string, unknown>): Promise<void>;
  item(): Promise<Held>;
  /** The body and notes of each conflicted copy. */
  copies(): Promise<unknown[]>;
}

let w: World;

beforeAll(async () => {
  w = await world("second-save");
}, TIMEOUT);

afterEach(() => {
  w.answerInstead(() => undefined);
});

/** A directory with one file in step at version 1, of a type that keeps both copies of a conflict, or with `linked` of one whose required link no copy can share. */
async function followed(
  label: string,
  { linked = false, name = "Note.md", pull = true, front = true } = {},
): Promise<Followed> {
  const client = w.client();
  const type = `user.${label}`;
  const registered = await client.registerType({
    id: type,
    fields: {
      url: { type: "string", required: linked },
      title: { type: "string" },
      body: { type: "string" },
      notes: { type: "string" },
      extra: { type: "string" },
    },
    ...(linked ? { link_field: "url" } : {}),
    merge_policy: { default: "keep_both_copies" },
  } as never);
  expect(registered.ok, JSON.stringify(registered.error)).toBe(true);
  const made = await client.createFolder({
    title: label,
    query: { types: [type] },
    defaults: { type },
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
  const path = join(dir, name);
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
  const text = (): string => readFileSync(path, "utf8");
  return {
    folder,
    id,
    path,
    text,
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
    item: async () =>
      (await all()).find((item) => item.id === id) ?? { tier: undefined },
    copies: async () =>
      (await all())
        .filter((item) => item.copy)
        .map(({ body, notes }) => [body, notes])
        .sort(),
  };
}

async function edits(f: Followed): Promise<unknown[]> {
  return (await queue(f.folder.device()))
    .filter((write) => write.kind === "update_item")
    .filter((write) => write.verdict !== "accepted")
    .map((write) => [write.verdict, write.reason, write.base_version]);
}

const HELD = [["blocked", "conflict_unresolved", 1]];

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
        expect(await f.push()).toContain(
          `Note.${options?.name === undefined ? "md" : "txt"} changed in two places`,
        );
      }
      const notes = label === "note" ? "as read" : undefined;
      expect(await f.item()).toMatchObject({
        title: "Note",
        body: "their text\n",
        extra: "theirs",
        ...(notes === undefined ? {} : { notes }),
      });
      expect(await f.copies()).toEqual([
        ["mine\n", notes],
        ["mine, last\n", notes],
        ["mine, later\n", notes],
      ]);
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
});

describe("a file in conflict that no copy can settle", () => {
  /** A file whose edit the server refused beside another writer's, saved again since. */
  async function inConflict(label: string): Promise<Followed> {
    const f = await followed(label, { linked: true });
    await f.theirs({ body: "their text\n" });
    f.save(
      ["notes: as read\n", ""],
      ["tier: library", "tier: feed"],
      ["one\n", "mine\n"],
    );
    await f.push(false);
    expect(await edits(f)).toEqual(HELD);
    return f;
  }

  const met: [string, Record<string, string>, [string, string][]][] = [
    [
      "body",
      { body: "their text\n" },
      [
        ["one\n", "mine\n"],
        ["mine\n", "mine, later\n"],
      ],
    ],
    [
      "front",
      { notes: "theirs" },
      [
        ["notes: as read", "notes: mine"],
        ["notes: mine", "notes: mine, later"],
      ],
    ],
    // A pull writes the other writer's notes and version into the file around the held text.
    [
      "over",
      { body: "their text\n", notes: "theirs" },
      [
        ["one\n", "mine\n"],
        ["mine\n", "mine, later\n"],
      ],
    ],
  ];
  it.each(met)(
    "holds each later save in one edit, and a save made after that edit is withdrawn: %s",
    async (label, theirs, saves) => {
      const f = await followed(`held-${label}`, { linked: true });
      await f.theirs(theirs);
      const server = await f.item();
      for (const change of saves) {
        f.save(change);
        await f.push(false);
        expect(await edits(f)).toEqual(HELD);
      }
      const [write] = await queue(f.folder.device());
      value(await f.folder.device().withdraw(write?.id ?? ""));
      f.save([", later", ", last"]);
      await f.push(false);
      expect(await edits(f)).toEqual(HELD);
      expect(await f.item()).toEqual(server);
    },
    TIMEOUT,
  );

  it.each([
    ["the text it had", "one\n"],
    ["the item's text", "their text\n"],
  ])(
    "sends the rest of what the held edit changed once the file shows %s",
    async (_, text) => {
      const f = await inConflict(`rest-${String(text.length)}`);
      f.save(["mine\n", "mine, later\n"]);
      await f.push(false);
      f.save(["mine, later\n", text]);
      await f.push(false);
      expect(await edits(f)).toEqual([]);
      const item = await f.item();
      expect(item).toMatchObject({ body: "their text\n", tier: "feed" });
      expect(item.notes).toBeUndefined();
      expect(value(await f.folder.conflicts()).conflicts).toEqual([]);
    },
    TIMEOUT,
  );

  it.each([[false], [true]])(
    "says how to settle it, and settles as the person chooses, with a watch running: %s",
    async (watched) => {
      for (const choice of ["--use-item", "--use-file"] as const) {
        const f = await inConflict(`settle${choice}-${String(watched)}`);
        const [file] = value(await f.folder.status()).files;
        expect(file).toMatchObject({
          path: "Note.md",
          status: "waiting",
          flag: "conflict",
        });
        const command = `marfa folders conflicts ${f.folder.dir} ${choice} Note.md`;
        expect(file?.reason).toContain(command);
        expect(await f.push(false)).toContain(command);
        expect(value(await f.folder.conflicts()).conflicts).toMatchObject([
          { path: "Note.md", item: f.id, reason: file?.reason },
        ]);
        const mine = f.text();

        const watch = watched ? f.folder.watchText() : undefined;
        if (watch !== undefined)
          await vi.waitFor(
            () => expect(watch.stdout).toContain(command),
            30_000,
          );
        const settled = value(
          await f.folder.settleConflicts(choice, "Note.md"),
        );
        if (choice === "--use-item") {
          const kept = settled.took_item[0]?.kept ?? "";
          expect(readFileSync(join(f.folder.dir, kept), "utf8")).toBe(mine);
          expect(f.text()).toMatch(/their text\n$/);
          expect(value(await f.folder.kept()).kept).toMatchObject([
            { path: kept, from: "Note.md" },
          ]);
        } else {
          expect(settled.took_file).toEqual(["Note.md"]);
        }
        const again = value(
          await f.folder.settleConflicts(choice, "Absent.md"),
        );
        expect(again.not_settled).toEqual([
          { path: "Absent.md", reason: "it isn't in conflict" },
        ]);
        await watch?.stop();
        await f.push(false);
        expect(await edits(f)).toEqual([]);
        expect(await f.item()).toMatchObject(
          choice === "--use-item"
            ? { body: "their text\n", tier: "library", notes: "as read" }
            : { body: "mine\n", tier: "feed" },
        );
        f.save([
          choice === "--use-item" ? "their text\n" : "mine\n",
          "after\n",
        ]);
        await f.push(false);
        expect(await f.item()).toMatchObject({ body: "after\n" });

        // Kept through every pass until the person lets it go.
        const kept = (): string[] =>
          readdirSync(f.folder.dir).filter((name) =>
            name.startsWith(".marfa-kept-"),
          );
        expect(kept()).toHaveLength(choice === "--use-item" ? 1 : 0);
        value(await f.folder.discardKept());
        expect(kept()).toEqual([]);
        expect(existsSync(f.path)).toBe(true);
      }
    },
    TIMEOUT,
  );

  it.each(["item", "file"] as const)(
    "is listed and settled through a binding, which takes the text of the %s",
    async (take) => {
      const f = await inConflict(`bound-${take}`);
      const mine = f.text();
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
        const settled = value(await bound.settleConflicts(["Note.md"], take));
        expect(settled.notSettled).toEqual([]);
        if (take === "item") {
          const [took] = settled.tookItem;
          expect(took).toMatchObject({ path: "Note.md", written: true });
          expect(
            readFileSync(join(f.folder.dir, took?.kept ?? ""), "utf8"),
          ).toBe(mine);
        } else {
          expect(settled.tookFile).toEqual(["Note.md"]);
        }
        value(await bound.sync());
        expect(value(await bound.conflicts())).toEqual([]);
      } finally {
        await device.close();
      }
      expect(await f.item()).toMatchObject({
        body: take === "item" ? "their text\n" : "mine\n",
      });
    },
    TIMEOUT,
  );
});
