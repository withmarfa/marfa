import { describe, expect, it } from "vitest";
import {
  existsSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  renameSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";
import type { UpdateItemInput } from "../../client/api.js";
import { CliFolder } from "../../device/cli-adapter.js";
import { tempFolder } from "../../utils/temp-folder.js";
import { requireBinary } from "./harness.js";
import { TIMEOUT, value, world, writesTo } from "./server-restored.shared.js";
import type { World } from "./server-restored.shared.js";

const note = (title: string, body: string): string =>
  `---\ntitle: ${title}\n---\n${body}\n`;

/** Two directories of one folder on this Mac, over the world's server, with a note each directory holds. */
async function twoDirectories(
  w: World,
  label: string,
): Promise<{ a: CliFolder; b: CliFolder }> {
  const made = await w.client().createFolder({
    title: label,
    query: { types: ["core.note"] },
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  const base = tempFolder(`marfa-${label}-`);
  const registry = join(base, "folders.json");
  const at = (name: string): CliFolder => {
    mkdirSync(join(base, name));
    return new CliFolder(join(base, name), {
      binary: requireBinary(),
      url: w.url,
      key: w.original.workingKey,
      registry,
    });
  };
  const a = at("A");
  const b = at("B");
  value(await a.add(made.data.item.id));
  writeFileSync(join(a.dir, "Lost.md"), note("Lost", "before the backup"));
  value(await a.push());
  value(await b.add(made.data.item.id));
  value(await b.push());
  expect(readFileSync(join(b.dir, "Lost.md"), "utf8")).toContain(
    "before the backup",
  );
  return { a, b };
}

function texts(folder: CliFolder): string[] {
  return readdirSync(folder.dir)
    .filter((name) => name.endsWith(".md"))
    .map((name) => readFileSync(join(folder.dir, name), "utf8"));
}

async function lostBodies(w: World): Promise<string[]> {
  const listed = await w.client().listItems({ type: "core.note" });
  expect(listed.ok, JSON.stringify(listed.error)).toBe(true);
  return listed.data.data
    .filter(
      (item) => (item.properties as Record<string, unknown>).title === "Lost",
    )
    .map((item) => String((item.properties as Record<string, unknown>).body))
    .sort();
}

/** The note edited in directory A after the image, and the edit pulled into B, so the image lacks what both directories hold. */
async function editedAfterTheImage(
  w: World,
  label: string,
): Promise<{ a: CliFolder; b: CliFolder; image: string }> {
  const { a, b } = await twoDirectories(w, label);
  const image = await w.original.image();
  const path = join(a.dir, "Lost.md");
  writeFileSync(
    path,
    readFileSync(path, "utf8").replace("before the backup", "after the backup"),
  );
  value(await a.push());
  value(await b.push());
  expect(readFileSync(join(b.dir, "Lost.md"), "utf8")).toContain(
    "after the backup",
  );
  return { a, b, image };
}

/** A file held to be judged while another writer's edit reaches the copy and never the file, then the server put back to before that edit, which the device keeps blocked. Where the edit holds the file's text, `theirs` reaches the copy by a catch-up, which judges no file. */
async function keptWhileHeld(
  w: World,
  label: string,
  theirs?: UpdateItemInput,
): Promise<{ a: CliFolder; id: string; path: string }> {
  const made = await w.client().createFolder({
    title: label,
    query: { types: ["core.note"] },
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  const dir = join(tempFolder(`marfa-${label}-`), "A");
  mkdirSync(dir);
  const a = new CliFolder(dir, {
    binary: requireBinary(),
    url: w.url,
    key: w.original.workingKey,
    registry: join(dir, "..", "folders.json"),
  });
  value(await a.add(made.data.item.id));
  const path = join(dir, "Lost.md");
  writeFileSync(path, note("Lost", "one"));
  value(await a.push());
  const id = /^marfa_id: (.+)$/m.exec(readFileSync(path, "utf8"))?.[1] ?? "";
  const image = await w.original.image();
  // The history cannot be read, so the file stays held to be judged and no pull writes over it.
  w.answerInstead((method, at) =>
    method === "GET" && at.endsWith(`/items/${id}/versions`)
      ? {
          status: 503,
          body: { error: { code: "unavailable", message: "history is down" } },
        }
      : undefined,
  );
  writeFileSync(
    path,
    readFileSync(path, "utf8")
      .replace(/^marfa_version: \d+$/m, "marfa_version: 9")
      .replace(/^(?:tier|occurred_at): .*\n/gm, "")
      .replace("one", "mine"),
  );
  value(await a.push());
  const edited = await w
    .client()
    .updateItem(id, theirs ?? { properties: { body: "theirs\n" }, version: 1 });
  expect(edited.ok, JSON.stringify(edited.error)).toBe(true);
  if (theirs === undefined) {
    value(await a.push());
    expect(readFileSync(path, "utf8")).not.toContain("theirs");
  } else {
    expect((await a.device().catchUp()).ok).toBe(true);
  }
  expect(readFileSync(path, "utf8")).toContain("mine");
  await w.restore(image);
  expect((await a.device().catchUp()).ok).toBe(false);
  value(await a.hydrate());
  // The witness: the edit the restored server lost is kept, and only here.
  expect(await keptTheirs(a, id)).toHaveLength(1);
  w.answerInstead(() => undefined);
  return { a, id, path };
}

async function keptTheirs(a: CliFolder, id: string): Promise<unknown[]> {
  return value(await a.device().queue()).filter(
    (row) =>
      row.kind === "update_item" &&
      row.item_id === id &&
      row.verdict === "blocked" &&
      row.reason === "server_restored",
  );
}

describe("an edit kept after a restore that the held file never got", () => {
  it(
    "stays blocked for the person when the folder judges the file into a copy",
    async () => {
      const w = await world("folder-kept-judged");
      const { a, id } = await keptWhileHeld(w, "folder-kept-judged");
      value(await a.push());
      expect(
        writesTo(w, "POST /items").filter(
          (write) => write.body.conflicted_copy_of === id,
        ),
        "the file was not judged",
      ).toHaveLength(1);
      expect(
        await keptTheirs(a, id),
        "judging withdrew an edit the file never held",
      ).toHaveLength(1);
    },
    TIMEOUT,
  );

  it(
    "stays blocked for the person when its release would make a copy and the file is held",
    async () => {
      const w = await world("folder-kept-released");
      const { a, id } = await keptWhileHeld(w, "folder-kept-released");
      // Another writer moves the restored item on, so the released edit collides and would become a copy.
      const moved = await w.client().updateItem(id, {
        properties: { body: "moved on\n" },
        version: 1,
      });
      expect(moved.ok, JSON.stringify(moved.error)).toBe(true);
      value(await a.device().release({ reason: "server_restored" }));
      // The witness: the release took the edit out of its hold, so the push decides it afresh.
      expect(await keptTheirs(a, id), "the edit was not released").toEqual([]);
      value(await a.push());
      expect(
        await keptTheirs(a, id),
        "the released edit was withdrawn though the file never held it",
      ).toHaveLength(1);
      expect(
        writesTo(w, "POST /items").filter((write) =>
          JSON.stringify(write.body).includes("theirs"),
        ),
        "a copy was made of the edit, bound to no file",
      ).toEqual([]);
    },
    TIMEOUT,
  );

  it.each([
    ["a time", { occurred_at: "2020-01-02T00:00:00.000Z" }],
    ["a tier", { tier: "feed" }],
  ] as const)(
    "stays blocked for the person when it sets %s the judged file does not state, though the file holds its text",
    async (label, sets) => {
      const name = `folder-kept-unstated-${label.slice(2)}`;
      const w = await world(name);
      const { a, id, path } = await keptWhileHeld(w, name, {
        properties: { body: "mine\n" },
        ...sets,
        version: 1,
      });
      // The witness: the file holds the kept edit's text and states none of the field it sets.
      const held = readFileSync(path, "utf8");
      expect(held).toContain("\nmine\n");
      expect(held).not.toMatch(/^(?:tier|occurred_at):/m);
      value(await a.push());
      expect(
        writesTo(w, "POST /items").filter(
          (write) => write.body.conflicted_copy_of === id,
        ),
        "the file was not judged",
      ).toHaveLength(1);
      expect(
        await keptTheirs(a, id),
        "judging withdrew an edit whose field the file never stated",
      ).toHaveLength(1);
    },
    TIMEOUT,
  );
});

describe("two directories of a folder over a data directory put back", () => {
  it(
    "keeps the text both directories hold that the put-back data directory lost as one conflicted copy, and writes nothing over it",
    async () => {
      const w = await world("folder-image");
      const { a, b, image } = await editedAfterTheImage(w, "folder-image");
      await w.restore(image);
      // The witness: the server is back at the point the image was taken.
      expect(await lostBodies(w)).toEqual(["before the backup\n"]);
      for (const folder of [b, a, b, a]) value(await folder.push());
      expect(
        writesTo(w, "PATCH /items").filter((write) =>
          JSON.stringify(write.body).includes("after the backup"),
        ),
        "the lost text went as an edit over the restored item",
      ).toEqual([]);
      expect(await lostBodies(w)).toEqual([
        "after the backup\n",
        "before the backup\n",
      ]);
      for (const folder of [a, b]) {
        const held = texts(folder);
        expect(held.some((text) => text.includes("after the backup"))).toBe(
          true,
        );
        expect(held.some((text) => text.includes("before the backup"))).toBe(
          true,
        );
      }
    },
    TIMEOUT,
  );

  it(
    "judges the file of a released recovery edit in a folder's store into one conflicted copy bound to the file",
    async () => {
      const w = await world("folder-image-recovery");
      const { a, b } = await twoDirectories(w, "folder-image-recovery");
      const image = await w.original.image();
      // B's edit is another writer's for A, so A's edit after it is made on a version the image lacks.
      const theirs = join(b.dir, "Lost.md");
      writeFileSync(
        theirs,
        readFileSync(theirs, "utf8").replace("before the backup", "from B"),
      );
      value(await b.push());
      value(await a.push());
      const path = join(a.dir, "Lost.md");
      writeFileSync(
        path,
        readFileSync(path, "utf8").replace("from B", "after the backup"),
      );
      value(await a.push());
      await w.restore(image);
      // The catch-up finds the server restored and keeps the edit it lost, blocked until released, before the folder judges the file.
      expect((await a.device().catchUp()).ok).toBe(false);
      value(await a.hydrate());
      const kept = value(await a.device().queue()).filter(
        (row) => row.verdict === "blocked" && row.reason === "server_restored",
      );
      expect(kept.length, "no recovery edit was kept").toBeGreaterThan(0);
      value(await a.device().release({ reason: "server_restored" }));
      value(await a.push());
      // The released edit is judged as the file in the push that sends it, not left blocked for a later pass.
      expect(
        value(await a.device().queue()).filter(
          (row) => row.verdict === "blocked",
        ),
        "the released edit stayed blocked after its push",
      ).toEqual([]);
      expect(await lostBodies(w)).toEqual([
        "after the backup\n",
        "before the backup\n",
      ]);
      value(await a.push());
      expect(await lostBodies(w)).toEqual([
        "after the backup\n",
        "before the backup\n",
      ]);
      expect(
        writesTo(w, "POST /items").filter((write) =>
          JSON.stringify(write.body).includes("conflicted_copy_of"),
        ).length,
      ).toBeGreaterThan(0);
      const copies = new Set(
        writesTo(w, "POST /items")
          .filter((write) =>
            JSON.stringify(write.body).includes("conflicted_copy_of"),
          )
          .map((write) => String(write.body.id)),
      );
      expect(copies.size, "more than one copy was asked for").toBe(1);
      const [copy] = [...copies];
      expect(
        texts(a).some(
          (text) =>
            text.includes(`marfa_id: ${copy!}`) &&
            text.includes("after the backup"),
        ),
        "the copy is bound to no file",
      ).toBe(true);
      expect(
        value(await a.device().queue()).filter(
          (row) => row.verdict === "blocked",
        ),
        "a recovery edit stayed blocked",
      ).toEqual([]);
    },
    TIMEOUT,
  );
});

/** Where each of an item's placements in the folder stands on the server. */
async function placedAt(
  w: World,
  id: string,
  folder: string,
): Promise<string[]> {
  const listed = await w.client().listItemEdges(id, { edge_type: "in-folder" });
  expect(listed.ok, JSON.stringify(listed.error)).toBe(true);
  return listed.data.data
    .filter((edge) => edge.to_id === folder)
    .map((edge) => String((edge.properties as Record<string, unknown>).path));
}

function idOf(text: string): string | undefined {
  return /^marfa_id: (.+)$/m.exec(text)?.[1];
}

/** The device's kept writes of `id`'s placement, blocked after the restore. */
async function keptMoves(a: CliFolder, id: string): Promise<unknown[]> {
  return value(await a.device().queue()).filter(
    (row) =>
      row.kind === "update_edge" &&
      row.item_id === id &&
      row.verdict === "blocked" &&
      row.reason === "server_restored",
  );
}

/** A note at `Lost.md`, the server's image taken, and the note then moved to `Mine.md` and edited here, by this Mac's rename or by another writer's move that this Mac pulled and then a form this Mac sent for the placement there, so the image lacks both and the device keeps its own lost write of the placement. */
async function movedAfterTheImage(
  w: World,
  label: string,
  by: "this Mac" | "another writer",
): Promise<{ a: CliFolder; id: string; folder: string }> {
  const made = await w.client().createFolder({
    title: label,
    query: { types: ["core.note"] },
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  const folder = made.data.item.id;
  const dir = join(tempFolder(`marfa-${label}-`), "A");
  mkdirSync(dir);
  const a = new CliFolder(dir, {
    binary: requireBinary(),
    url: w.url,
    key: w.original.workingKey,
    registry: join(dir, "..", "folders.json"),
  });
  value(await a.add(folder));
  writeFileSync(join(dir, "Lost.md"), note("Lost", "before the backup"));
  value(await a.push());
  const id = idOf(readFileSync(join(dir, "Lost.md"), "utf8")) ?? "";
  const image = await w.original.image();
  if (by === "this Mac") {
    renameSync(join(dir, "Lost.md"), join(dir, "Mine.md"));
  } else {
    const listed = await w
      .client()
      .listItemEdges(id, { edge_type: "in-folder" });
    expect(listed.ok, JSON.stringify(listed.error)).toBe(true);
    const [placed] = listed.data.data;
    const moved = await w.client().updateEdge(placed!.id, {
      properties: { path: "Mine.md" },
      version: placed!.version,
    });
    expect(moved.ok, JSON.stringify(moved.error)).toBe(true);
    value(await a.push());
    expect(
      existsSync(join(dir, "Mine.md")),
      "the pull did not move the file",
    ).toBe(true);
  }
  const path = join(dir, "Mine.md");
  const sentBefore = w.writes.length;
  const edited = readFileSync(path, "utf8").replace(
    "before the backup",
    "after the backup",
  );
  // Quoting the title changes only the placement's form, which the device sends with the path it names once the edit is answered.
  writeFileSync(
    path,
    by === "this Mac" ? edited : edited.replace("title: Lost", 'title: "Lost"'),
  );
  for (let pass = 0; pass < 2; pass += 1) value(await a.push());
  if (by === "another writer") {
    expect(
      w.writes
        .slice(sentBefore)
        .filter(
          (write) =>
            write.line.startsWith("PATCH /edges/") &&
            JSON.stringify(write.body).includes('"form"'),
        ),
      "the device sent no form of the placement after the move",
    ).toHaveLength(1);
  }
  expect(await placedAt(w, id, folder)).toEqual(["Mine.md"]);
  await w.restore(image);
  expect(await placedAt(w, id, folder)).toEqual(["Lost.md"]);
  expect((await a.device().catchUp()).ok).toBe(false);
  value(await a.hydrate());
  // The witness: the device keeps its own lost write of the placement, which names the file's path.
  const kept = await keptMoves(a, id);
  expect(kept.length, "no write of the placement was kept").toBeGreaterThan(0);
  expect(JSON.stringify(kept)).toContain('"path":"Mine.md"');
  return { a, id, folder };
}

describe("a file moved after the image whose server is put back", () => {
  it.each(["this Mac", "another writer"] as const)(
    "keeps the person's file at the path it was moved to by %s as a conflicted copy, and writes the restored original at the path the image holds",
    async (by) => {
      const label = `folder-moved-${by === "this Mac" ? "here" : "there"}`;
      const w = await world(label);
      const { a, id, folder } = await movedAfterTheImage(w, label, by);
      for (let pass = 0; pass < 3; pass += 1) value(await a.push());
      const files = Object.fromEntries(
        readdirSync(a.dir)
          .filter((name) => name.endsWith(".md"))
          .map((name) => {
            const text = readFileSync(join(a.dir, name), "utf8");
            return [
              name,
              { id: idOf(text), mine: text.includes("after the backup") },
            ];
          }),
      );
      const copy = files["Mine.md"]?.id;
      expect(files, "the files in the directory").toEqual({
        "Mine.md": { id: copy, mine: true },
        "Lost.md": { id, mine: false },
      });
      expect(copy).not.toBe(id);
      expect(await placedAt(w, copy!, folder), "the copy's placements").toEqual(
        ["Mine.md"],
      );
      expect(
        await placedAt(w, id, folder),
        "the original's placements",
      ).toEqual(["Lost.md"]);
      expect(await keptMoves(a, id), "a kept move of the original").toEqual([]);
    },
    TIMEOUT,
  );
});

/** The `.md` files in a directory: each one's ID line and whether it holds the text written after the image. */
function filesOf(
  dir: string,
): Record<string, { id: string | undefined; mine: boolean }> {
  return Object.fromEntries(
    readdirSync(dir)
      .filter((name) => name.endsWith(".md"))
      .map((name) => {
        const text = readFileSync(join(dir, name), "utf8");
        return [
          name,
          { id: idOf(text), mine: text.includes("after the backup") },
        ];
      }),
  );
}

/** A folder on this Mac over the world's server, with notes at the paths given, each pushed. Answers each note's ID by its path. */
async function folderWith(
  w: World,
  label: string,
  notes: Record<string, string>,
): Promise<{ a: CliFolder; folder: string; ids: Record<string, string> }> {
  const made = await w.client().createFolder({
    title: label,
    query: { types: ["core.note"] },
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  const folder = made.data.item.id;
  const dir = join(tempFolder(`marfa-${label}-`), "A");
  mkdirSync(dir);
  const a = new CliFolder(dir, {
    binary: requireBinary(),
    url: w.url,
    key: w.original.workingKey,
    registry: join(dir, "..", "folders.json"),
  });
  value(await a.add(folder));
  for (const [path, body] of Object.entries(notes)) {
    writeFileSync(join(dir, path), note(path.replace(/\.md$/, ""), body));
  }
  value(await a.push());
  const ids = Object.fromEntries(
    Object.keys(notes).map((path) => [
      path,
      idOf(readFileSync(join(dir, path), "utf8")) ?? "",
    ]),
  );
  return { a, folder, ids };
}

async function putBack(w: World, a: CliFolder, image: string): Promise<void> {
  await w.restore(image);
  expect((await a.device().catchUp()).ok).toBe(false);
  value(await a.hydrate());
}

describe("a person's file kept as a conflicted copy after a put-back", () => {
  it(
    "keeps the person's file at the path the person renames it to after the put-back, and writes the restored original only at the path the image holds",
    async () => {
      const label = "folder-held-renamed";
      const w = await world(label);
      const { a, id, folder } = await movedAfterTheImage(w, label, "this Mac");
      // The pass holds the file for judging, so the device still keeps its lost move of the original to the path the person renames the file away from.
      value(await a.push());
      expect(filesOf(a.dir)).toEqual({ "Mine.md": { id, mine: true } });
      expect(await keptMoves(a, id)).toHaveLength(1);
      renameSync(join(a.dir, "Mine.md"), join(a.dir, "Other.md"));
      for (let pass = 0; pass < 3; pass += 1) value(await a.push());
      const files = filesOf(a.dir);
      const copy = files["Other.md"]?.id;
      expect(files, "the files in the directory").toEqual({
        "Other.md": { id: copy, mine: true },
        "Lost.md": { id, mine: false },
      });
      expect(copy).not.toBe(id);
      expect(await placedAt(w, copy!, folder), "the copy's placements").toEqual(
        ["Other.md"],
      );
      expect(
        await placedAt(w, id, folder),
        "the original's placements",
      ).toEqual(["Lost.md"]);
      expect(await keptMoves(a, id), "a kept move of the original").toEqual([]);
    },
    TIMEOUT,
  );

  it(
    "keeps the person's file at its path and writes the original at the path the image holds when the server is put back after the file is bound to a copy and before the copy lands, losing this Mac's move of the original to that path",
    async () => {
      const label = "folder-copy-then-put-back";
      const w = await world(label);
      const { a, folder, ids } = await folderWith(w, label, {
        "Lost.md": "before the backup",
      });
      const id = ids["Lost.md"]!;
      const image = await w.original.image();
      renameSync(join(a.dir, "Lost.md"), join(a.dir, "Mine.md"));
      value(await a.push());
      expect(await placedAt(w, id, folder)).toEqual(["Mine.md"]);
      // The copy's create waits unanswered, so the put-back is found after the file is bound to it.
      w.answerInstead((method, at) =>
        method === "POST" && at === "/items"
          ? {
              status: 503,
              body: { error: { code: "unavailable", message: "down" } },
            }
          : undefined,
      );
      const path = join(a.dir, "Mine.md");
      writeFileSync(
        path,
        readFileSync(path, "utf8")
          .replace(/^marfa_version: \d+$/m, "marfa_version: 9")
          .replace("before the backup", "after the backup"),
      );
      value(await a.push());
      const copy = value(await a.device().queue()).find(
        (row) => row.kind === "create_item",
      )?.item_id;
      expect(copy, "no copy was asked for").toBeDefined();
      await putBack(w, a, image);
      // The witness: the device keeps its move of the original to the path of the copy's file, after the file was bound.
      const kept = await keptMoves(a, id);
      expect(JSON.stringify(kept)).toContain('"path":"Mine.md"');
      w.answerInstead(() => undefined);
      for (let pass = 0; pass < 3; pass += 1) value(await a.push());
      expect(filesOf(a.dir), "the files in the directory").toEqual({
        "Mine.md": { id: copy, mine: true },
        "Lost.md": { id, mine: false },
      });
      expect(await placedAt(w, copy!, folder), "the copy's placements").toEqual(
        ["Mine.md"],
      );
      expect(
        await placedAt(w, id, folder),
        "the original's placements",
      ).toEqual(["Lost.md"]);
      expect(await keptMoves(a, id), "a kept move of the original").toEqual([]);
    },
    TIMEOUT,
  );
});

describe("a put-back that places another note at the person's path", () => {
  it(
    "keeps the person's file at its path and writes the note the put-back places there beside it when the person swapped two notes' names",
    async () => {
      const label = "folder-swapped-names";
      const w = await world(label);
      const { a, folder, ids } = await folderWith(w, label, {
        "Lost.md": "before the backup",
        "Other.md": "the other note",
      });
      const [lost, other] = [ids["Lost.md"]!, ids["Other.md"]!];
      const image = await w.original.image();
      renameSync(join(a.dir, "Other.md"), join(a.dir, "Gone.md"));
      value(await a.push());
      renameSync(join(a.dir, "Lost.md"), join(a.dir, "Other.md"));
      const path = join(a.dir, "Other.md");
      writeFileSync(
        path,
        readFileSync(path, "utf8").replace(
          "before the backup",
          "after the backup",
        ),
      );
      for (let pass = 0; pass < 2; pass += 1) value(await a.push());
      expect(await placedAt(w, lost, folder)).toEqual(["Other.md"]);
      await putBack(w, a, image);
      // The witness: the point put back places the other note at the person's path.
      expect(await placedAt(w, other, folder)).toEqual(["Other.md"]);
      for (let pass = 0; pass < 3; pass += 1) value(await a.push());
      const files = filesOf(a.dir);
      const copy = files["Other.md"]?.id;
      // The rename also retitled the other note, which the put-back lost, so its file is kept as a copy of its own.
      const otherCopy = files["Gone.md"]?.id;
      expect(copy, "the file at the person's path").not.toBe(other);
      expect(otherCopy, "the other note's renamed file").not.toBe(other);
      expect(files, "the files in the directory").toEqual({
        "Other.md": { id: copy, mine: true },
        "Gone.md": { id: otherCopy, mine: false },
        "Other (2).md": { id: other, mine: false },
        "Lost.md": { id: lost, mine: false },
      });
      expect(
        await placedAt(w, otherCopy!, folder),
        "the other note's copy's placements",
      ).toEqual(["Gone.md"]);
      expect(await placedAt(w, copy!, folder), "the copy's placements").toEqual(
        ["Other.md"],
      );
      expect(
        await placedAt(w, other, folder),
        "the other note's placements",
      ).toEqual(["Other (2).md"]);
      expect(
        await placedAt(w, lost, folder),
        "the original's placements",
      ).toEqual(["Lost.md"]);
    },
    TIMEOUT,
  );
});

describe("a placement delete a put-back keeps", () => {
  it(
    "asks no placement for a file whose placement delete a restore kept, and places it once the delete is withdrawn",
    async () => {
      const label = "folder-kept-delete";
      const w = await world(label);
      const { a, folder, ids } = await folderWith(w, label, {
        "Note.md": "before the backup",
      });
      const id = ids["Note.md"]!;
      const image = await w.original.image();
      renameSync(join(a.dir, "Note.md"), join(a.dir, "Moved.md"));
      value(await a.push());
      expect(await placedAt(w, id, folder)).toEqual(["Moved.md"]);
      const trashed = await w.client().deleteItem(id);
      expect(trashed.ok, JSON.stringify(trashed.error)).toBe(true);
      for (let pass = 0; pass < 2; pass += 1) value(await a.push());
      expect(existsSync(join(a.dir, "Moved.md"))).toBe(false);
      await putBack(w, a, image);
      const kept = value(await a.device().queue()).filter(
        (row) =>
          row.kind === "delete_edge" &&
          row.verdict === "blocked" &&
          row.reason === "server_restored",
      );
      // The witness: the device keeps its own delete of the placement the point put back holds.
      expect(kept, "the kept delete of the placement").toHaveLength(1);
      expect(await placedAt(w, id, folder)).toEqual(["Note.md"]);
      const creates = () =>
        w.writes.filter(
          (write) =>
            write.line === "POST /edges" &&
            write.body.from_id === id &&
            write.body.edge_type === "in-folder",
        ).length;
      const before = creates();
      for (let pass = 0; pass < 5; pass += 1) value(await a.push());
      expect(
        creates() - before,
        "a placement asked for while its delete is kept",
      ).toBe(0);
      expect(
        value(await a.device().queue()).filter(
          (row) => row.id === kept[0]!.id && row.verdict === "blocked",
        ),
        "the kept delete",
      ).toHaveLength(1);
      value(await a.device().withdraw(kept[0]!.id));
      for (let pass = 0; pass < 2; pass += 1) value(await a.push());
      expect(creates() - before, "creates once the delete is withdrawn").toBe(
        0,
      );
      expect(await placedAt(w, id, folder)).toHaveLength(1);
    },
    TIMEOUT,
  );
});
