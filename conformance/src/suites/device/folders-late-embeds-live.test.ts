import { randomUUID } from "node:crypto";
import { existsSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { afterAll, afterEach, beforeAll, expect, it } from "vitest";
import type { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import { CliFolder, type HeldCommand } from "../../device/cli-adapter.js";
import type { Outcome } from "../../device/protocol.js";
import { withFault } from "../../utils/device-faults.js";
import {
  cleanup,
  createTestContext,
  trackFolder,
  trackItem,
} from "../../utils/setup.js";
import { tempFolder } from "../../utils/temp-folder.js";
import { pollUntil } from "../../utils/wait.js";
import { requireBinary } from "./harness.js";

let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;
let apiKey: string;
const watches: HeldCommand[] = [];

beforeAll(async () => {
  ({ client, ctx, apiUrl, apiKey } = await createTestContext(
    "device",
    "late-embeds",
  ));
});
afterEach(async () => {
  await Promise.all(watches.splice(0).map((watch) => watch.stop()));
});
afterAll(async () => {
  if (!ctx) return;
  const made = await client.listItems({ source: ctx.source, limit: 100 });
  for (const item of made.data?.data ?? []) trackItem(ctx, item.id);
  await cleanup(ctx);
});

function value<T>(outcome: Outcome<T>): T {
  expect(outcome.ok, JSON.stringify(outcome)).toBe(true);
  if (!outcome.ok) throw new Error(outcome.refusal.raw);
  return outcome.value;
}

const png = (text: string): Buffer =>
  Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    Buffer.from(text),
  ]);

/** Two directories, each with its own copy, that follow one folder of notes. */
async function twoCopies() {
  const label = `late-${randomUUID().slice(0, 8)}`;
  const made = await client.createFolder({
    title: label,
    query: { types: ["core.note"], filter: `tags contains "${label}"` },
    defaults: { tags: [label] },
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  trackFolder(ctx, made.data.item.id);
  const root = tempFolder(`marfa-${label}-`);
  const copy = async (name: string): Promise<CliFolder> => {
    const folder = new CliFolder(join(root, name), {
      binary: requireBinary(),
      url: apiUrl,
      key: apiKey,
      registry: join(root, `${name}.json`),
    });
    value(await folder.add(made.data.item.id));
    value(await folder.push());
    return folder;
  };
  const here = await copy("here");
  const there = await copy("there");
  const itemAt = async (path: string): Promise<string | undefined> =>
    value(await here.status()).files.find((file) => file.path === path)
      ?.item_id;
  const onServer = async (path: string): Promise<string | undefined> => {
    const id = await itemAt(path);
    return id !== undefined && (await client.getItem(id)).ok ? id : undefined;
  };
  /** The edges between the note and the file at `path`, `undefined` while either has no item. */
  const joined = async (path: string, note = "Note.md") => {
    const [host, file] = [await itemAt(note), await itemAt(path)];
    if (host === undefined || file === undefined) return undefined;
    const found = [
      ...((await client.listItemEdges(host)).data?.data ?? []),
      ...((await client.listItemEdges(file)).data?.data ?? []),
    ].filter(
      (edge) =>
        (edge.from_id === host && edge.to_id === file) ||
        (edge.from_id === file && edge.to_id === host),
    );
    return [...new Map(found.map((edge) => [edge.id, edge])).values()].sort(
      (a, b) => a.edge_type.localeCompare(b.edge_type),
    );
  };
  return {
    here,
    there,
    itemAt,
    onServer,
    joined,
    save: (path: string, content: string | Buffer): void => {
      writeFileSync(join(here.dir, path), content);
    },
    watch: (folder: CliFolder): void => {
      watches.push(folder.watch());
    },
    /** Both edges of the file at `path` to the note. */
    bothEdges: (path: string, signal: AbortSignal) =>
      pollUntil(
        `both edges of ${path}`,
        async () => {
          const edges = await joined(path);
          return edges?.length === 2 ? edges : undefined;
        },
        signal,
      ),
    received: (path: string, signal: AbortSignal) =>
      pollUntil(
        `${path} in the second copy`,
        () => {
          const at = join(there.dir, path);
          return existsSync(at) ? readFileSync(at) : undefined;
        },
        signal,
      ),
  };
}

const types = (edges: { edge_type: string }[] | undefined) =>
  edges?.map((edge) => edge.edge_type);

it("joins a picture saved with its note to it under a watch, and a second copy of the folder receives it", async ({
  signal,
}) => {
  const { here, there, save, watch, onServer, bothEdges, received, joined } =
    await twoCopies();
  watch(here);
  watch(there);
  save("First.md", "the watch runs\n");
  await received("First.md", signal);

  save("Note.md", "one ![[one.png]] and two ![](two.png)\n");
  save("two.png", png("two"));
  // The app is still writing the picture when the watch sends the note.
  await pollUntil(
    "the note's item",
    async () => {
      save("one.png", png("one"));
      return onServer("Note.md");
    },
    signal,
  );
  const one = await bothEdges("one.png", signal);
  const two = await bothEdges("two.png", signal);
  expect(types(one)).toEqual(["attached-to", "references"]);
  expect(await received("one.png", signal)).toEqual(png("one"));
  expect(await received("two.png", signal)).toEqual(png("two"));

  // Two more passes of each watch, so an edge either would write again is written.
  for (const name of ["Second.md", "Third.md"]) {
    save(name, "a later note\n");
    await received(name, signal);
  }
  expect(await joined("one.png")).toEqual(one);
  expect(await joined("two.png")).toEqual(two);
  expect(
    value(await there.status()).files.filter(
      (file) => file.item_id === one[0]?.from_id,
    ),
  ).toHaveLength(1);
});

it("joins a picture written after its note was sent to it under a watch", async ({
  signal,
}) => {
  const { here, save, watch, onServer, bothEdges, joined } = await twoCopies();
  watch(here);
  save("Note.md", "late ![[late.png]] and never ![[never.png]]\n");
  await pollUntil("the note's item", () => onServer("Note.md"), signal);
  save("late.png", png("late"));
  expect(types(await bothEdges("late.png", signal))).toEqual([
    "attached-to",
    "references",
  ]);
  expect(await joined("never.png")).toBeUndefined();
});

it("joins the pictures that come between separate scans and pushes, and leaves an attachment taken away elsewhere", async () => {
  const { here, there, save, joined, itemAt } = await twoCopies();
  save("Note.md", "![[one.png]] ![[two.png]] ![[never.png]]\n");
  value(await here.scan());
  value(await here.push());
  save("one.png", png("one"));
  value(await here.scan());
  value(await here.push());
  const one = await joined("one.png");
  expect(types(one)).toEqual(["attached-to", "references"]);

  const attachment = one?.find((edge) => edge.edge_type === "attached-to");
  expect((await client.deleteEdge(String(attachment?.id))).ok).toBe(true);
  value(await here.push());
  save("two.png", png("two"));
  value(await here.push());
  expect(types(await joined("two.png"))).toEqual(["attached-to", "references"]);
  expect(types(await joined("one.png"))).toEqual(["references"]);

  value(await there.push());
  expect(readFileSync(join(there.dir, "two.png"))).toEqual(png("two"));
  expect(await itemAt("never.png")).toBeUndefined();
});

it("leaves an attachment taken away before a second copy read the embed, and joins the picture that comes later", async () => {
  const { here, there, save, joined } = await twoCopies();
  save("Note.md", "![[one.png]] ![[two.png]]\n");
  save("Linked.md", "![[linked.png]] and [[linked.png]]\n");
  value(await here.push());
  value(await there.push());
  save("one.png", png("one"));
  save("linked.png", png("linked"));
  value(await here.push());
  // The second copy receives the pictures, and reads no note after them.
  value(await there.pullCatchingUp());
  expect(readFileSync(join(there.dir, "one.png"))).toEqual(png("one"));

  for (const [path, note] of [
    ["one.png", "Note.md"],
    ["linked.png", "Linked.md"],
  ] as const) {
    const attachment = (await joined(path, note))?.find(
      (edge) => edge.edge_type === "attached-to",
    );
    expect((await client.deleteEdge(String(attachment?.id))).ok).toBe(true);
  }
  value(await here.push());
  save("two.png", png("two"));
  value(await here.push());

  value(await there.pullCatchingUp());
  value(await there.push());
  value(await there.push());
  expect(types(await joined("two.png"))).toEqual(["attached-to", "references"]);
  // The witness: the second copy read its notes again, and a link's reference says nothing of an embed.
  expect(types(await joined("linked.png", "Linked.md"))).toEqual([
    "attached-to",
    "references",
  ]);
  expect(types(await joined("one.png"))).toEqual(["references"]);
  expect(readFileSync(join(there.dir, "two.png"))).toEqual(png("two"));
});

it.each([
  ["the note", "Note.md"],
  ["the picture", "one.png"],
])(
  "joins a picture to its note in the push after one that stopped once it took in %s",
  async (_, taken) => {
    const { here, there, save, joined } = await twoCopies();
    save("Note.md", "![[one.png]]\n");
    save("one.png", png("one"));
    await expect(
      withFault(`crash-after-item-made=${taken}`, () => here.push()),
    ).rejects.toThrow(/could not be run/);
    value(await here.push());
    expect(types(await joined("one.png"))).toEqual([
      "attached-to",
      "references",
    ]);

    value(await there.push());
    expect(readFileSync(join(there.dir, "one.png"))).toEqual(png("one"));
    expect(existsSync(join(there.dir, "Note.md"))).toBe(true);
  },
);

it("makes the edges of a note's link and edge line in the push after one that stopped once it took in the note", async () => {
  const { here, save, joined } = await twoCopies();
  save("Real.md", "real\n");
  value(await here.push());
  save("Note.md", '---\nabout: "[[Real]]"\n---\n[[Real]]\n');
  await expect(
    withFault("crash-after-item-made=Note.md", () => here.push()),
  ).rejects.toThrow(/could not be run/);
  value(await here.push());
  expect(types(await joined("Real.md"))).toEqual(["about", "references"]);
});

it("keeps a note to its own picture, renamed twice, where another folder has a picture of the first new name", async () => {
  const name = `cover-${randomUUID().slice(0, 8)}.png`;
  const other = await twoCopies();
  other.save("Else.md", `![](${name})\n`);
  other.save(name, png("other"));
  value(await other.here.push());

  const { here, save, joined, itemAt } = await twoCopies();
  const rename = (from: string, to: string): void =>
    renameSync(join(here.dir, from), join(here.dir, to));
  save("Note.md", "![](photo.png)\n");
  save("photo.png", png("own"));
  value(await here.push());
  rename("photo.png", name);
  value(await here.push());
  const note = readFileSync(join(here.dir, "Note.md"), "utf8");
  expect(note, "the witness").toContain(`has-attachment: ["[[${name}]]"]`);
  rename(name, "bridge.png");
  save("Note.md", `${note}more\n`);
  value(await here.push());
  value(await here.push());
  expect(types(await joined("bridge.png"))).toEqual([
    "attached-to",
    "references",
  ]);
  const host = String(await itemAt("Note.md"));
  const edges = (await client.listItemEdges(host)).data?.data ?? [];
  expect(edges.filter((edge) => edge.edge_type === "references")).toHaveLength(
    1,
  );
  expect(existsSync(join(here.dir, name))).toBe(false);
});
