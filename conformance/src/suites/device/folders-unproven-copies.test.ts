import { readFileSync, renameSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { describe, it, expect, afterEach } from "vitest";
import type { FolderDoor } from "../../device/folder-door.js";
import { pollUntil } from "../../utils/wait.js";
import type { FolderHarness } from "./harness.js";
import { put, read, saveAtomically, sentUpdates } from "./folders.shared.js";
import {
  ID,
  anotherDirectory,
  copies,
  filesIn,
  lined,
  restored,
  serveHeld,
} from "./folders-unproven.shared.js";

const harnesses: FolderHarness[] = [];

afterEach(async () => {
  for (const harness of harnesses.splice(0)) await harness.stop();
});

function kept<T extends FolderHarness>(harness: T): T {
  harnesses.push(harness);
  return harness;
}

async function pushed(harness: FolderHarness): Promise<void> {
  const result = await harness.folder.push();
  expect(result.ok, JSON.stringify(result)).toBe(true);
}

describe("conflicted copies of unproven files", () => {
  it("moves the person's file to a numbered path once its copy lands, and writes the original at the path its placement names", async () => {
    const made = await restored("copy-placed-original", lined(2, "mine\n"), {
      placed: "Note.md",
    });
    const harness = kept(made.harness);
    await pushed(harness);
    const [copy] = copies(harness);
    expect(copy).toBeDefined();
    // The push drains again after judging, so the copy has landed and the pull placed both.
    expect(filesIn(harness)).toEqual({
      "Note.md": { id: ID, body: "three\n" },
      "Note (2).md": { id: String(copy!.id), body: "mine\n" },
    });
    await pushed(harness);
    expect(filesIn(harness)).toEqual({
      "Note.md": { id: ID, body: "three\n" },
      "Note (2).md": { id: String(copy!.id), body: "mine\n" },
    });
    expect(sentUpdates(harness), "the original was edited").toEqual([]);
    expect(copies(harness)).toHaveLength(1);
  });

  it("leaves the person's file at its path and writes no original while a copy that never landed is held, though the original's placement names the path", async () => {
    const made = await restored("copy-placed-pending", lined(2, "mine\n"), {
      placed: "Note.md",
      refuseCopies: true,
    });
    const harness = kept(made.harness);
    await pushed(harness);
    await pushed(harness);
    expect(copies(harness)).toHaveLength(1);
    expect(filesIn(harness)).toEqual({ "Note.md": { id: ID, body: "mine\n" } });
    expect(sentUpdates(harness), "the original was edited").toEqual([]);
  });

  it("keeps the person's file at its path once its copy lands where the original has no placement here, and writes the original beside it", async () => {
    const made = await restored("copy-unplaced-original", lined(2, "mine\n"));
    const harness = kept(made.harness);
    await pushed(harness);
    await pushed(harness);
    const [copy] = copies(harness);
    expect(filesIn(harness)).toEqual({
      "Note.md": { id: String(copy!.id), body: "mine\n" },
      "Note (2).md": { id: ID, body: "three\n" },
    });
  });

  it("makes one copy where two directories hold the same differing text", async () => {
    const made = await restored("copy-two-directories", lined(2, "mine\n"), {
      placed: "Note.md",
    });
    const first = kept(made.harness);
    await pushed(first);
    await pushed(first);
    const [copy] = copies(first);
    expect(copy, "the first directory made no copy").toBeDefined();
    const second = kept(
      await anotherDirectory(first, "copy-two-directories-b"),
    );
    serveHeld(first, made);
    expect((await second.folder.hydrate()).ok).toBe(true);
    put(second, "Note.md", lined(2, "mine\n"));
    await pushed(second);
    await pushed(second);
    expect(
      copies(first),
      "the second directory asked for a second copy",
    ).toHaveLength(1);
    expect(sentUpdates(first), "the original was edited").toEqual([]);
    const files = filesIn(second);
    expect(
      Object.values(files)
        .filter((file) => file.body === "mine\n")
        .map((file) => file.id),
      "the second directory's file is not bound to the copy the first made",
    ).toEqual([String(copy!.id)]);
    expect(Object.values(files).filter((file) => file.id === ID)).toEqual([
      { id: ID, body: "three\n" },
    ]);
  });

  it("moves a file it binds to a copy another directory made to the path the copy's placement names, and asks to place the copy nowhere", async () => {
    const made = await restored(
      "copy-two-directories-moved",
      lined(2, "mine\n"),
      {
        placed: "Note.md",
      },
    );
    const first = kept(made.harness);
    await pushed(first);
    await pushed(first);
    const [copy] = copies(first);
    expect(copy, "the first directory made no copy").toBeDefined();
    const copyId = String(copy!.id);
    const standing = (): string[] =>
      [...made.edges.edges.values()]
        .filter(
          (edge) => edge.from_id === copyId && edge.edge_type === "in-folder",
        )
        .map((edge) => String(edge.properties?.path));
    expect(standing(), "where the first directory placed the copy").toEqual([
      "Note (2).md",
    ]);
    // Another Mac renames the copy's file once it is placed.
    made.edges.relocate(copyId, first.settings.id, "Renamed.md");
    const second = kept(
      await anotherDirectory(first, "copy-two-directories-moved-b"),
    );
    serveHeld(first, made);
    expect((await second.folder.hydrate()).ok).toBe(true);
    put(second, "Note.md", lined(2, "mine\n"));
    await pushed(second);
    await pushed(second);
    expect(
      copies(first),
      "the second directory asked for a second copy",
    ).toHaveLength(1);
    expect(filesIn(second), "the files in the second directory").toEqual({
      "Renamed.md": { id: copyId, body: "mine\n" },
      "Note.md": { id: ID, body: "three\n" },
    });
    expect(standing(), "the copy's placements").toEqual(["Renamed.md"]);
  });

  it("makes a copy on each of two Macs whose files at one path differ, keeps every file's text, and asks for no third", async () => {
    const made = await restored("copy-two-macs", lined(2, "first mac\n"), {
      placed: "Note.md",
    });
    const first = kept(made.harness);
    const second = kept(await anotherDirectory(first, "copy-two-macs-b"));
    expect((await second.folder.hydrate()).ok).toBe(true);
    put(second, "Note.md", lined(2, "second mac\n"));
    await pushed(first);
    await pushed(second);
    expect(copies(first).map((copy) => copy.conflicted_copy_of)).toEqual([
      ID,
      ID,
    ]);
    const [fromFirst, fromSecond] = copies(first);
    serveHeld(first, made);
    for (const mac of [first, second]) {
      expect((await mac.folder.hydrate()).ok).toBe(true);
      await pushed(mac);
    }
    for (const mac of [first, second]) {
      const files = filesIn(mac);
      expect(
        Object.values(files)
          .map((file) => [file.id, file.body])
          .sort(),
      ).toEqual(
        [
          [ID, "three\n"],
          [String(fromFirst!.id), "first mac\n"],
          [String(fromSecond!.id), "second mac\n"],
        ].sort(),
      );
      expect(files["Note.md"], "the original lost its path").toEqual({
        id: ID,
        body: "three\n",
      });
    }
    expect(copies(first), "a third copy was asked for").toHaveLength(2);
    expect(sentUpdates(first), "an item was edited").toEqual([]);
  });

  it("holds a file equal to a copy another file here is bound to, binds no second file to it, and asks for no other copy", async () => {
    const made = await restored("copy-already-bound", lined(2, "mine\n"), {
      placed: "Note.md",
      settings: { query: { types: ["core.note"], state: ["active"] } },
    });
    const harness = kept(made.harness);
    await pushed(harness);
    const [copy] = copies(harness);
    expect(read(harness, "Note (2).md")).toContain(
      `marfa_id: ${String(copy!.id)}`,
    );
    // The original is archived elsewhere and leaves the directory, so a file naming it is bound to nothing here.
    made.rows.set(ID, { ...made.rows.get(ID)!, state: "archived" });
    serveHeld(harness, made);
    expect((await harness.folder.hydrate()).ok).toBe(true);
    await pushed(harness);
    expect(Object.keys(filesIn(harness))).toEqual(["Note (2).md"]);
    // The person copies an old file back in: it names the original and holds the copy's text.
    put(harness, "Old.md", lined(2, "mine\n"));
    await pushed(harness);
    await pushed(harness);
    expect(copies(harness), "a second copy was asked for").toHaveLength(1);
    expect(sentUpdates(harness), "an item was edited").toEqual([]);
    expect(filesIn(harness)).toEqual({
      "Note (2).md": { id: String(copy!.id), body: "mine\n" },
      "Old.md": { id: ID, body: "mine\n" },
    });
    const status = await harness.folder.status();
    expect(
      status.ok &&
        status.value.files
          .filter((file) => file.status === "held")
          .map((file) => [file.path, file.reason]),
    ).toEqual([
      [
        "Old.md",
        "it holds the text of a conflicted copy another file here is bound to",
      ],
    ]);
  });

  it("holds a file equal to the file another copy here waits on, and asks for no second copy", async () => {
    const made = await restored("copy-pending-same", lined(2, "mine\n"), {
      refuseCopies: true,
    });
    const harness = kept(made.harness);
    await pushed(harness);
    expect(copies(harness)).toHaveLength(1);
    put(harness, "Old.md", lined(2, "mine\n"));
    await pushed(harness);
    await pushed(harness);
    expect(copies(harness), "a second copy was asked for").toHaveLength(1);
    expect(sentUpdates(harness), "an item was edited").toEqual([]);
    expect(filesIn(harness)).toEqual({
      "Note.md": { id: ID, body: "mine\n" },
      "Old.md": { id: ID, body: "mine\n" },
    });
    // The witness: once its text differs from the copy's, the file is a copy of its own.
    put(harness, "Old.md", lined(2, "mine, then more\n"));
    await pushed(harness);
    expect(copies(harness)).toHaveLength(2);
  });

  it("keeps the last 64 versions a pull wrote into a file, so a buffer of one of them merges and a buffer of an older one is held", async () => {
    let door: FolderDoor | undefined;
    const made = await restored("record-cap", undefined, {
      door: (held) => {
        door = held;
      },
    });
    const harness = kept(made.harness);
    expect((await harness.folder.pull()).ok).toBe(true);
    const buffers = new Map<number, string>([[3, read(harness, "Note.md")]]);
    // 64 pulls past version 3, each written into the file, so version 3 is the first the cap lets go.
    for (let version = 4; version <= 3 + 64; version += 1) {
      const properties = { title: "Note", body: `pull ${String(version)}\n` };
      door!.keepHistory(ID, [made.rows.get(ID)!]);
      made.rows.set(ID, { ...made.rows.get(ID)!, properties, version });
      harness.items["core.note"]![0]!.item = { id: ID, version, properties };
      expect((await harness.folder.hydrate()).ok).toBe(true);
      expect((await harness.folder.pull()).ok).toBe(true);
      buffers.set(version, read(harness, "Note.md"));
    }
    const kept4 = buffers.get(4)!;
    expect(kept4).toContain("marfa_version: 4");
    saveAtomically(
      harness,
      "Note.md",
      kept4.replace("pull 4\n", "pull 4\nmine\n"),
    );
    await pushed(harness);
    // The witness: a buffer the record still holds is a merge on its version.
    expect(
      sentUpdates(harness).map((update) => [update.id, update.body.version]),
    ).toEqual([[ID, 4]]);
    expect(copies(harness)).toEqual([]);
    saveAtomically(
      harness,
      "Note.md",
      buffers.get(3)!.replace("three\n", "three, mine\n"),
    );
    await pushed(harness);
    expect(
      sentUpdates(harness),
      "a buffer older than the record was sent",
    ).toHaveLength(1);
    expect(copies(harness).map((copy) => copy.conflicted_copy_of)).toEqual([
      ID,
    ]);
  }, 120_000);

  it("judges a file while a folder watch runs, and sends the saves that follow as edits of its copy", async (context) => {
    const made = await restored("copy-watched", undefined);
    const harness = kept(made.harness);
    expect((await harness.folder.pull()).ok).toBe(true);
    const watch = harness.folder.watch();
    try {
      // The file another instance wrote arrives while the watch runs.
      saveAtomically(harness, "Note.md", lined(2, "mine\n"));
      const copy = await pollUntil(
        "the watch to ask for a copy",
        () => copies(harness)[0],
        context.signal,
      );
      const id = String(copy.id);
      const moved = await pollUntil(
        "the watch to write the copy's id into the person's file",
        () => {
          try {
            const files = filesIn(harness);
            return Object.keys(files).find(
              (name) =>
                files[name]!.id === id && files[name]!.body === "mine\n",
            );
          } catch {
            // The watch renames the file into place as this reads it.
            return undefined;
          }
        },
        context.signal,
      );
      // The editor follows the file it opened and never reloaded, so it saves its buffer naming the original there.
      saveAtomically(harness, moved, lined(2, "mine, more\n"));
      await pollUntil(
        "the watch to send the save as an edit of the copy",
        () =>
          made.rows.get(id)?.properties.body === "mine, more\n"
            ? true
            : undefined,
        context.signal,
      );
    } finally {
      await watch.stop();
    }
    expect(copies(harness), "a save became a copy of the copy").toHaveLength(1);
    expect(sentUpdates(harness).map((update) => update.id)).not.toContain(ID);
    expect(made.rows.get(ID)?.properties.body).toBe("three\n");
  });

  it("keeps a held file held when it is moved into another directory of the folder on this Mac, and that directory's pull writes nothing over it", async () => {
    const made = await restored("held-carried", lined(2, "mine\n"));
    const first = kept(made.harness);
    const scanned = await first.folder.scan();
    expect(
      scanned.ok && scanned.value.flagged.map((file) => file.flag),
      "the file was not held",
    ).toEqual(["unproven"]);
    const second = kept(
      await anotherDirectory(first, "held-carried-b", { sameMac: true }),
    );
    expect((await second.folder.hydrate()).ok).toBe(true);
    renameSync(join(first.dir, "Note.md"), join(second.dir, "Note.md"));
    expect((await second.folder.scan()).ok).toBe(true);
    const pulled = await second.folder.pull();
    expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
    expect(
      read(second, "Note.md"),
      "the pull wrote the item over the held file",
    ).toContain("mine\n");
    await pushed(second);
    expect(copies(first).map((copy) => copy.conflicted_copy_of)).toEqual([ID]);
    expect(sentUpdates(first), "the original was edited").toEqual([]);
    expect(
      Object.values(filesIn(second))
        .map((file) => file.body)
        .sort(),
    ).toEqual(["mine\n", "three\n"]);
  });

  it("never moves the original on another Mac, whose old buffer of it then saves an edit of the original", async () => {
    const made = await restored("copy-other-mac-buffer", lined(2, "mine\n"), {
      placed: "Note.md",
    });
    const first = kept(made.harness);
    const second = kept(
      await anotherDirectory(first, "copy-other-mac-buffer-b"),
    );
    expect((await second.folder.hydrate()).ok).toBe(true);
    expect((await second.folder.pull()).ok).toBe(true);
    const buffer = readFileSync(join(second.dir, "Note.md"), "utf8");
    expect(buffer).toContain(`marfa_id: ${ID}`);
    await pushed(first);
    await pushed(first);
    const [copy] = copies(first);
    serveHeld(first, made);
    expect((await second.folder.hydrate()).ok).toBe(true);
    await pushed(second);
    expect(filesIn(second)).toEqual({
      "Note.md": { id: ID, body: "three\n" },
      "Note (2).md": { id: String(copy!.id), body: "mine\n" },
    });
    // The editor never reloaded: it saves its old buffer of the original at the original's path.
    writeFileSync(
      join(second.dir, "Note.md"),
      buffer.replace("three", "three, edited"),
    );
    await pushed(second);
    expect(sentUpdates(first).map((update) => update.id)).toEqual([ID]);
    expect(made.rows.get(ID)?.properties.body).toBe("three, edited\n");
    expect(made.rows.get(String(copy!.id))?.properties.body).toBe("mine\n");
    expect(copies(first), "the buffer became a copy").toHaveLength(1);
  });

  it("judges a file put into another directory of the folder on this Mac before its first pull, and neither replaces the item nor removes its tags", async () => {
    const made = await restored("record-by-item-only", undefined, {
      tags: ["kept"],
    });
    const first = kept(made.harness);
    expect((await first.folder.pull()).ok).toBe(true);
    expect(read(first, "Note.md")).toContain("kept");
    const second = kept(
      await anotherDirectory(first, "record-by-item-only-b", { sameMac: true }),
    );
    expect((await second.folder.hydrate()).ok).toBe(true);
    // At the item's version, with other text and no tags line: no record of this directory says what it was read from.
    put(second, "Note.md", lined(3, "mine\n"));
    await pushed(second);
    const tagRemovals = () =>
      first.server.requests.filter(
        (request) =>
          request.method === "DELETE" &&
          request.pathname.startsWith(`/items/${ID}/tags`),
      );
    expect(sentUpdates(first), "the file replaced the item").toEqual([]);
    expect(tagRemovals(), "the file removed the item's tag").toEqual([]);
    expect(copies(first).map((copy) => copy.conflicted_copy_of)).toEqual([ID]);
    expect(made.rows.get(ID)?.properties.body).toBe("three\n");
    // The witness: in the directory whose record proves its file, taking the tags line out removes the tag.
    saveAtomically(
      first,
      "Note.md",
      read(first, "Note.md").replace(/^tags:.*\n(?: {2}- .*\n)*/m, ""),
    );
    await pushed(first);
    expect(tagRemovals()).toHaveLength(1);
  });
});
