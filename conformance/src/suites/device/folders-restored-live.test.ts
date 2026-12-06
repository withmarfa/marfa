import { describe, expect, it } from "vitest";
import { mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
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
