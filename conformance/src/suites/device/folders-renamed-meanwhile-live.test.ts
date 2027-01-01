import { afterAll, beforeAll, expect, it } from "vitest";
import { randomUUID } from "node:crypto";
import {
  mkdirSync,
  readFileSync,
  readdirSync,
  renameSync,
  writeFileSync,
} from "node:fs";
import { dirname, join } from "node:path";
import { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import { CliFolder } from "../../device/cli-adapter.js";
import { Gate, withFault } from "../../utils/device-faults.js";
import {
  cleanup,
  createTestContext,
  trackFolder,
  trackItem,
} from "../../utils/setup.js";
import { tempFolder } from "../../utils/temp-folder.js";
import { pollUntil } from "../../utils/wait.js";
import { requireBinary } from "./harness.js";
import { value } from "./server-restored.shared.js";

let client: MarfaClient;
let ctx: TestContext;
let apiUrl: string;
let apiKey: string;

beforeAll(async () => {
  ({ client, ctx, apiUrl, apiKey } = await createTestContext(
    "device",
    "folders-renamed-meanwhile",
  ));
});
afterAll(async () => {
  if (ctx) await cleanup(ctx);
});

async function notesFolder(): Promise<string> {
  const tag = randomUUID();
  const made = await client.createFolder({
    title: tag,
    query: { types: ["core.note"], filter: `tags contains "${tag}"` },
    defaults: { type: "core.note", tags: [tag] },
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  trackFolder(ctx, made.data.item.id);
  return made.data.item.id;
}

async function placed(folder: string) {
  const held = await client.listItemBackrefs(folder, {
    edge_type: "in-folder",
  });
  expect(held.data.data).toHaveLength(1);
  return held.data.data[0]!;
}

async function directory(
  id: string,
  files: Record<string, string> = {},
): Promise<CliFolder> {
  const base = tempFolder("marfa-renamed-meanwhile-");
  const folder = new CliFolder(join(base, "folder"), {
    binary: requireBinary(),
    url: apiUrl,
    key: apiKey,
    registry: join(base, "folders.json"),
  });
  mkdirSync(folder.dir);
  for (const [path, text] of Object.entries(files)) {
    mkdirSync(dirname(join(folder.dir, path)), { recursive: true });
    writeFileSync(join(folder.dir, path), text);
  }
  value(await folder.add(id));
  value(await folder.push());
  return folder;
}

const filesIn = ({ dir }: CliFolder): string[] =>
  readdirSync(dir, { recursive: true, encoding: "utf8" }).filter((path) =>
    /^[^.].*\.(md|txt)$/.test(path),
  );

it.for([
  ["a renamed note", "Plan.md", "Roadmap.md"],
  ["a renamed text file", "Plan.txt", "Roadmap.txt"],
  ["a moved note", "Trips/Plan.md", "Work/Old/Plan.md"],
] as const)(
  "keeps the new place of %s that reaches a watch while its pull runs",
  { timeout: 60_000 },
  async ([, from, to], { signal }) => {
    const folder = await notesFolder();
    const mine = await directory(folder, { [from]: "The plan.\n" });
    const theirs = await directory(folder);
    expect(filesIn(theirs)).toEqual([from]);
    const { id, from_id } = await placed(folder);
    trackItem(ctx, from_id);

    const gate = new Gate(dirname(theirs.dir), "gate-folder-pull-read");
    const watch = theirs.hold(["folders", "watch", theirs.dir], gate.env);
    try {
      await pollUntil(
        "the watch's pull to have read the placement",
        () => (gate.reached() === 1 ? true : undefined),
        signal,
      );
      mkdirSync(dirname(join(mine.dir, to)), { recursive: true });
      renameSync(join(mine.dir, from), join(mine.dir, to));
      value(await mine.push());
      await pollUntil(
        "the new placement to reach the watch's copy",
        async () =>
          value(await theirs.device().edge(id)).properties.path === to
            ? true
            : undefined,
        signal,
      );
      expect(filesIn(theirs)).toEqual([from]);
      gate.release("all");
      await pollUntil(
        "the watch to follow the new placement",
        () => (filesIn(theirs).join() === to ? true : undefined),
        signal,
      );
    } finally {
      gate.release("all");
      await watch.stop();
    }
    value(await theirs.push());
    // Version 2 is the move itself: a path written back and then put right would raise it.
    expect(await placed(folder)).toMatchObject({
      version: 2,
      properties: { path: to },
    });
    value(await mine.push());
    expect(filesIn(mine)).toEqual([to]);
  },
);

it("keeps the directory a note was moved to when another device syncs before the push that renames it ends", async ({
  signal,
}) => {
  const folder = await notesFolder();
  const mine = await directory(folder, { "Trips/Plan.md": "The plan.\n" });
  const theirs = await directory(folder);
  trackItem(ctx, (await placed(folder)).from_id);

  mkdirSync(join(mine.dir, "Work"));
  renameSync(
    join(mine.dir, "Trips/Plan.md"),
    join(mine.dir, "Work/Roadmap.md"),
  );
  const gate = new Gate(dirname(mine.dir), "gate-drain-receipt");
  const pushing = mine.hold(["folders", "push", mine.dir], gate.env);
  try {
    await pollUntil(
      "the server to have the first write of the push",
      () => (gate.reached() === 1 ? true : undefined),
      signal,
    );
    value(await theirs.push());
  } finally {
    gate.release("all");
  }
  await pushing.exited();
  expect(pushing.exitCode(), pushing.stderr).toBe(0);

  for (const at of [theirs, mine, theirs]) value(await at.push());
  expect((await placed(folder)).properties?.path).toBe("Work/Roadmap.md");
  for (const at of [mine, theirs])
    expect(filesIn(at)).toEqual(["Work/Roadmap.md"]);
});

it.for([
  ["a rename", { Plan: "Roadmap" }],
  ["an exchange of names", { Plan: "Roadmap", Roadmap: "Plan" }],
] as const)(
  "ends %s that a stopped push began",
  async ([, renamed]: readonly [string, Record<string, string>]) => {
    const names = Object.keys(renamed);
    const folder = await notesFolder();
    const mine = await directory(
      folder,
      Object.fromEntries(
        names.map((name) => [`${name}.md`, `${name} words\n`]),
      ),
    );
    const notes = async () =>
      (
        await client.listItemBackrefs(folder, { edge_type: "in-folder" })
      ).data.data.map((edge) => [edge.from_id, edge.properties?.path]);
    const before = await notes();
    for (const [id] of before) trackItem(ctx, id as string);

    for (const name of names)
      renameSync(join(mine.dir, `${name}.md`), join(mine.dir, name));
    for (const name of names)
      renameSync(join(mine.dir, name), join(mine.dir, `${renamed[name]}.md`));
    await expect(
      withFault("crash-after-exchange=Roadmap.md", () => mine.push()),
    ).rejects.toThrow(/could not be run/);
    value(await mine.pull());
    value(await mine.push());

    const renames = Object.entries(renamed);
    expect(filesIn(mine).sort()).toEqual(
      renames.map(([, to]) => `${to}.md`).sort(),
    );
    for (const [from, to] of renames) {
      const [id] = before.find(([, path]) => path === `${from}.md`)!;
      expect(await notes()).toContainEqual([id, `${to}.md`]);
      const { data } = await client.getItem(id as string);
      expect(data.item.properties).toMatchObject({
        title: to,
        body: `${from} words\n`,
      });
    }
    expect(await notes()).toHaveLength(names.length);
  },
);

const MOVES = [
  ["renamed", "![](image.png)", "Trips/bridge.png"],
  ["moved to another directory", "![](image.png)", "Pictures/image.png"],
  ["moved and renamed", "![](image.png)", "Pictures/bridge.png"],
  ["renamed and embedded by name", "![[image.png]]", "Trips/bridge.png"],
] as const;

it.for(MOVES)(
  "keeps a picture %s where a person put it, on each directory",
  async ([, embed, to]) => {
    const folder = await notesFolder();
    const mine = await directory(folder, {
      "Trips/Lisbon.md": `${embed}\n`,
      "Trips/image.png": "the bridge",
    });
    const theirs = await directory(folder);
    const placements = async () =>
      (await client.listItemBackrefs(folder, { edge_type: "in-folder" })).data
        .data;
    const first = await placements();
    const [note, picture] = ["Trips/Lisbon.md", "Trips/image.png"].map((path) =>
      first.find((edge) => edge.properties?.path === path),
    );
    for (const edge of [note!, picture!]) trackItem(ctx, edge.from_id);
    const pictures = ({ dir }: CliFolder) =>
      readdirSync(dir, { recursive: true, encoding: "utf8" }).filter((path) =>
        path.endsWith(".png"),
      );
    expect(pictures(theirs)).toEqual(["Trips/image.png"]);

    mkdirSync(dirname(join(mine.dir, to)), { recursive: true });
    renameSync(join(mine.dir, "Trips/image.png"), join(mine.dir, to));
    value(await mine.push());
    for (const at of [theirs, mine, theirs, mine]) {
      const { pull } = value(await at.push());
      expect(pictures(at)).toEqual([to]);
      expect(pull?.embeds).toEqual([
        expect.objectContaining({ path: "Trips/Lisbon.md", flag: "embed" }),
      ]);
    }
    const stays = async (directories: CliFolder[]) => {
      for (const at of directories) {
        value(await at.push());
        expect(pictures(at)).toEqual([to]);
      }
      // Version 2 is the move itself: a path written back and then put right would raise it.
      expect(await placements()).toContainEqual(
        expect.objectContaining({
          from_id: picture!.from_id,
          version: 2,
          properties: expect.objectContaining({ path: to }) as unknown,
        }),
      );
    };
    await stays([theirs, mine]);

    const path = join(theirs.dir, "Trips/Lisbon.md");
    const again = await directory(folder, {
      "Trips/Lisbon.md": readFileSync(path, "utf8"),
      [to]: "the bridge",
    });
    await stays([again, mine]);

    expect((await client.deleteItem(note!.from_id)).ok).toBe(true);
    value(await mine.push());
    expect(pictures(mine)).toEqual([]);
    expect((await client.restoreItem(note!.from_id)).ok).toBe(true);
    await stays([mine, theirs, mine]);

    writeFileSync(path, `${readFileSync(path, "utf8")}More words.\n`);
    await stays([theirs, mine]);
    const { data } = (
      await client.listItemEdges(note!.from_id, { edge_type: "references" })
    ).data;
    expect(data.map((edge) => edge.to_id)).toEqual([picture!.from_id]);
  },
);

it("keeps a picture that two notes show until neither names its place", async () => {
  const folder = await notesFolder();
  const mine = await directory(folder, {
    "Trips/Lisbon.md": "![](image.png)\n",
    "Trips/Porto.md": "![](image.png)\n",
    "Trips/image.png": "the bridge",
  });
  const theirs = await directory(folder);
  const { data: placements } = (
    await client.listItemBackrefs(folder, { edge_type: "in-folder" })
  ).data;
  for (const edge of placements) trackItem(ctx, edge.from_id);
  const porto = placements.find(
    (edge) => edge.properties?.path === "Trips/Porto.md",
  )!.from_id;
  const rests = async (at: string, broken: string[]) => {
    for (const each of [mine, theirs, mine, theirs]) {
      const { pull } = value(await each.push());
      expect(
        readdirSync(each.dir, { recursive: true, encoding: "utf8" }).filter(
          (path) => path.endsWith(".png"),
        ),
      ).toEqual([at]);
      expect((pull?.embeds ?? []).map(({ path }) => path)).toEqual(broken);
    }
  };
  const says = async (body: string) => {
    const { version } = (await client.getItem(porto)).data.item;
    const answer = await client.updateItem(porto, {
      version,
      properties: { body },
    });
    expect(answer.ok).toBe(true);
  };

  mkdirSync(join(mine.dir, "Zeta"));
  renameSync(
    join(mine.dir, "Trips/Lisbon.md"),
    join(mine.dir, "Zeta/Lisbon.md"),
  );
  await rests("Trips/image.png", ["Zeta/Lisbon.md"]);

  renameSync(
    join(mine.dir, "Zeta/Lisbon.md"),
    join(mine.dir, "Trips/Lisbon.md"),
  );
  await rests("Trips/image.png", []);
  await says("![](photos/image.png)\n");
  await rests("Trips/image.png", ["Trips/Porto.md"]);

  const path = join(mine.dir, "Trips/Lisbon.md");
  writeFileSync(
    path,
    readFileSync(path, "utf8").replace("image.png", "photos/image.png"),
  );
  await rests("Trips/photos/image.png", []);
});

it("writes the has-attachment line of a picture that another directory renamed", async () => {
  const folder = await notesFolder();
  const mine = await directory(folder, {
    "Trips/Lisbon.md": "![](image.png)\n",
    "Trips/image.png": "the bridge",
  });
  const theirs = await directory(folder);
  const { data } = (
    await client.listItemBackrefs(folder, { edge_type: "in-folder" })
  ).data;
  for (const edge of data) trackItem(ctx, edge.from_id);
  const note = () => readFileSync(join(theirs.dir, "Trips/Lisbon.md"), "utf8");
  expect(note()).not.toContain("has-attachment");

  renameSync(
    join(mine.dir, "Trips/image.png"),
    join(mine.dir, "Trips/bridge.png"),
  );
  for (const each of [mine, theirs]) value(await each.push());
  expect(note()).toContain('has-attachment: ["[[bridge.png]]"]');
});
