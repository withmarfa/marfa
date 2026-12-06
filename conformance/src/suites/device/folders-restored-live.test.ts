import { describe, expect, it } from "vitest";
import { mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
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
