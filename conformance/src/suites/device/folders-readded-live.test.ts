import { afterAll, describe, expect, it } from "vitest";
import {
  cpSync,
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  renameSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { basename, join } from "node:path";
import { MarfaClient } from "../../client/api.js";
import { CliFolder } from "../../device/cli-adapter.js";
import { ownerOf } from "../../utils/backups.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { DISK_ONLY } from "../../utils/own-blob-server.js";
import { tempFolder } from "../../utils/temp-folder.js";
import { pollUntil } from "../../utils/wait.js";
import { requireBinary } from "./harness.js";
import { value } from "./server-restored.shared.js";

const servers: FreshServer[] = [];
const TYPES = ["core.note", "core.file"];
const BYTES = Buffer.from([0x00, 0x01, 0x02, 0xfe, 0xff, 0x0a]);

afterAll(async () => {
  for (const server of servers) await server.stop();
}, FRESH_SERVER_TIMEOUT_MS);

const note = (title: string, body: string): string =>
  `---\ntitle: ${title}\n---\n${body}\n`;

interface Held {
  title: string;
  body: string;
  version: number;
  tags: string[];
}

/** Every note and file item the server holds outside the bin, by ID. */
async function items(client: MarfaClient): Promise<Map<string, Held>> {
  const held = new Map<string, Held>();
  const listed = [];
  for (const type of TYPES) {
    const page = await client.listItems({ type, limit: 100 });
    expect(page.ok, JSON.stringify(page.error)).toBe(true);
    listed.push(...page.data.data);
  }
  for (const { id } of listed) {
    const got = await client.getItem(id);
    expect(got.ok, JSON.stringify(got.error)).toBe(true);
    const properties = got.data.item.properties as Record<string, unknown>;
    held.set(id, {
      title: String(properties.title),
      body: String(properties.body),
      version: got.data.item.version,
      tags: [...got.data.metadata.tags].sort(),
    });
  }
  return held;
}

/** Every Markdown file under `dir` but the folder's own, by path. */
function files(dir: string): Record<string, string> {
  return Object.fromEntries(
    readdirSync(dir, { recursive: true, encoding: "utf8" })
      .filter((name) => name.endsWith(".md") && !name.startsWith(".marfa"))
      .sort()
      .map((name) => [name, readFileSync(join(dir, name), "utf8")]),
  );
}

const idOf = (text: string | undefined): string =>
  /^marfa_id: (.+)$/m.exec(text ?? "")?.[1] ?? "";

const edited = (dir: string, name: string, from: string, to: string): void =>
  writeFileSync(
    join(dir, name),
    readFileSync(join(dir, name), "utf8").replace(from, to),
  );

describe("a directory added back after a backup was restored into another instance, with a folder watch running", () => {
  it(
    "overwrites no item and removes no tag, keeps each text the instance lacks as a conflicted copy, and adopts each file the instance holds the same",
    async (context) => {
      const binary = requireBinary();
      const root = tempFolder("marfa-readded-live-");
      const registry = join(root, "folders.json");
      const dir = join(root, "Home");
      const aside = join(root, "Home.before-restore");
      mkdirSync(dir);
      const origin = await bootFreshServer("readded-live-origin", DISK_ONLY);
      servers.push(origin);
      const before = new MarfaClient({
        baseUrl: origin.apiUrl,
        apiKey: origin.workingKey,
      });
      const made = await before.createFolder({
        title: "Home",
        query: { types: TYPES },
      });
      expect(made.ok, JSON.stringify(made.error)).toBe(true);
      const folder = made.data.item.id;
      const home = new CliFolder(dir, {
        binary,
        url: origin.apiUrl,
        key: origin.workingKey,
        registry,
      });
      value(await home.add(folder));
      for (const [name, body] of [
        ["Packing list", "socks"],
        ["Plan", "first"],
        ["Unchanged", "as it was"],
        ["Behind", "behind"],
        ["Late", "in the backup"],
        ["Route", "north"],
        ["Dropped", "not wanted"],
      ] as const) {
        writeFileSync(join(dir, `${name}.md`), note(name, body));
      }
      // Neither a text note nor a file item holds an ID line.
      writeFileSync(join(dir, "Shopping.txt"), "eggs\n");
      writeFileSync(join(dir, "data.bin"), BYTES);
      value(await home.push());
      const ids: Record<string, string> = Object.fromEntries(
        Object.entries(files(dir)).map(([name, text]) => [name, idOf(text)]),
      );
      for (const [id, item] of await items(before)) {
        if (item.body === "eggs\n") ids["Shopping.txt"] = id;
        if (item.title === "data.bin") ids["data.bin"] = id;
      }
      expect(ids["Shopping.txt"], "the text note was not sent").toBeDefined();
      expect(ids["data.bin"], "the file item was not sent").toBeDefined();
      const archive = await before.exportArchive();
      expect(archive.ok, JSON.stringify(archive.error)).toBe(true);

      // Sent by the watch after the backup was made, so no queue holds it and the backup lacks it.
      const sending = home.watch();
      try {
        edited(dir, "Late.md", "in the backup", "sent after the backup");
        await pollUntil(
          "the watch to send the edit made after the backup",
          async () =>
            (await items(before)).get(ids["Late.md"]!)?.body ===
            "sent after the backup\n"
              ? true
              : undefined,
          context.signal,
        );
      } finally {
        await sending.stop();
      }

      const port = new URL(origin.apiUrl).port;
      await origin.stop();
      edited(dir, "Packing list.md", "socks", "socks\nboots");
      edited(dir, "Plan.md", "first", "first\nand second");
      writeFileSync(join(dir, "New idea.md"), note("New idea", "brand new"));
      writeFileSync(join(dir, "Fresh.txt"), "fresh\n");
      rmSync(join(dir, "Dropped.md"));
      // Moved under its own name, so its text stays the item's.
      mkdirSync(join(dir, "Trips"));
      renameSync(join(dir, "Route.md"), join(dir, "Trips", "Route.md"));
      // The server is down, so these wait unsent.
      await home.push();

      const target = await bootFreshServer("readded-live-target", {
        ...DISK_ONLY,
        MARFA_PORT: port,
      });
      servers.push(target);
      expect(target.apiUrl).toBe(origin.apiUrl);
      const restored = await ownerOf(target).restoreArchive(archive.data);
      expect(restored.status, JSON.stringify(restored.error)).toBe(200);
      const after = new MarfaClient({
        baseUrl: target.apiUrl,
        apiKey: target.workingKey,
      });
      // Another writer on the new instance: the late note's version 2 holds other text than the file's version 2, the behind note moves past the file's version, and two notes take a tag no file holds.
      for (const [name, body] of [
        ["Late.md", "theirs on the new instance"],
        ["Behind.md", "behind, then theirs"],
      ] as const) {
        const changed = await after.updateItem(ids[name]!, {
          properties: { body },
          version: 1,
        });
        expect(changed.ok, JSON.stringify(changed.error)).toBe(true);
      }
      for (const name of ["Packing list.md", "Unchanged.md"]) {
        const tagged = await after.addTags(ids[name]!, ["theirs"]);
        expect(tagged.ok, JSON.stringify(tagged.error)).toBe(true);
      }

      const readded = new CliFolder(dir, {
        binary,
        url: target.apiUrl,
        key: target.workingKey,
        registry,
      });
      const stopped = await readded.push();
      expect(JSON.stringify(stopped)).toContain("instance_changed");
      const removal = value(await readded.remove());
      expect(removal.removed).toBe(true);
      // The route the removal names: every file is copied back into an empty directory before the folder is added.
      renameSync(dir, aside);
      cpSync(aside, dir, {
        recursive: true,
        filter: (source) => basename(source) !== ".marfa",
      });
      const copiedBack = files(dir);
      // The witness: each change the new instance lacks is in the files.
      expect(copiedBack["Packing list.md"]).toContain("boots");
      expect(copiedBack["Plan.md"]).toContain("and second");
      expect(copiedBack["Late.md"]).toContain("sent after the backup");
      expect(copiedBack["New idea.md"]).toContain("brand new");
      expect(copiedBack["Trips/Route.md"]).toContain("north");
      expect(copiedBack["Dropped.md"]).toBeUndefined();
      expect(readFileSync(join(dir, "Shopping.txt"), "utf8")).toBe("eggs\n");
      expect(readFileSync(join(dir, "data.bin"))).toEqual(BYTES);
      expect(readFileSync(join(dir, "Fresh.txt"), "utf8")).toBe("fresh\n");
      const held = await items(after);
      expect(held.get(ids["Late.md"]!)?.body).toBe(
        "theirs on the new instance",
      );
      expect(held.get(ids["Unchanged.md"]!)?.tags).toContain("theirs");

      value(await readded.add(folder));
      const watch = readded.watch();
      let now: Map<string, Held>;
      try {
        now = await pollUntil(
          "the watch to keep every text the new instance lacks",
          async () => {
            const listed = await items(after);
            const bodies = [...listed.values()].map((item) => item.body);
            return [
              "socks\nboots\n",
              "first\nand second\n",
              "sent after the backup\n",
              "brand new\n",
              "fresh\n",
            ].every((body) => bodies.includes(body))
              ? listed
              : undefined;
          },
          context.signal,
        );
        const written = [
          ids["Dropped.md"]!,
          ...[...now]
            .filter(([, item]) => item.tags.includes("conflicted-copy"))
            .map(([id]) => id),
        ];
        await pollUntil(
          "the watch to write each copy, and the deleted file's item, into the directory",
          () => {
            const texts = Object.values(files(dir));
            return written.every((id) =>
              texts.some((text) => idOf(text) === id),
            )
              ? true
              : undefined;
          },
          context.signal,
        );
      } finally {
        await watch.stop();
      }

      // No item is overwritten and no tag removed.
      for (const [id, item] of held) {
        const kept = now.get(id);
        expect(kept, `${item.title} left the instance`).toBeDefined();
        expect(kept!.body, `${item.title} was overwritten`).toBe(item.body);
        expect(kept!.version, `${item.title} was edited`).toBe(item.version);
        expect(
          item.tags.filter((tag) => !kept!.tags.includes(tag)),
          `${item.title} lost a tag`,
        ).toEqual([]);
      }
      // Each text the new instance lacks is a conflicted copy, and the new file a new item.
      const added = [...now].filter(([id]) => !held.has(id));
      expect(
        added
          .map(([, item]) => [
            item.title,
            item.body,
            item.tags.includes("conflicted-copy"),
          ])
          .sort(),
      ).toEqual(
        [
          ["Fresh", "fresh\n", false],
          ["Late", "sent after the backup\n", true],
          ["New idea", "brand new\n", false],
          ["Packing list", "socks\nboots\n", true],
          ["Plan", "first\nand second\n", true],
        ].sort(),
      );
      // The file only moved, the file the instance holds the same, the file behind it, and the text note and file item matched by their bytes and path are adopted: no copy or second item of them.
      for (const title of [
        "Route",
        "Unchanged",
        "Behind",
        now.get(ids["Shopping.txt"]!)!.title,
        "data.bin",
      ]) {
        expect(
          [...now.values()].filter((item) => item.title === title),
          `${title} was copied`,
        ).toHaveLength(1);
      }
      const written = files(dir);
      expect(
        Object.values(written).filter((text) => text.includes("north")),
        "the moved file was written twice",
      ).toHaveLength(1);
      expect(
        Object.values(written).filter(
          (text) => idOf(text) === ids["Behind.md"],
        ),
      ).toEqual([expect.stringContaining("behind, then theirs")]);
      // The deleted file's item stays, and the folder writes it back.
      expect(now.get(ids["Dropped.md"]!)?.body).toBe("not wanted\n");
      expect(existsSync(join(dir, "Dropped.md"))).toBe(true);
    },
    FRESH_SERVER_TIMEOUT_MS * 3,
  );
});
