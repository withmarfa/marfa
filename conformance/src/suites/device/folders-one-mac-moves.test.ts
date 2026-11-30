import {
  chmodSync,
  copyFileSync,
  existsSync,
  mkdirSync,
  realpathSync,
  readFileSync,
  readdirSync,
  renameSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { execFileSync } from "node:child_process";
import { join } from "node:path";
import { describe, it, expect, afterEach } from "vitest";
import { copyItemEvent, wireItem } from "../../device/marfa-answers.js";
import {
  KEY,
  acceptUploads,
  folderHarness,
  folderItem,
  hashOf,
  scriptBlob,
  scriptFolderItem,
  type FolderHarness,
  type FolderItem,
} from "./harness.js";
import {
  idIn,
  put,
  read,
  scriptFolderWrites,
  sentCreates,
  sentUpdates,
  withFault,
} from "./folders.shared.js";
import { ON_MACOS } from "../../utils/platform.js";
import {
  SAME_FOLDER,
  createsSince,
  deletesOf,
  heldIn,
  pastTheGrace,
  trashHeldFiles,
  oneMacKeeping,
} from "./folders-one-mac.shared.js";

let harness: FolderHarness | undefined;
let second: FolderHarness | undefined;

afterEach(async () => {
  await harness?.stop();
  await second?.stop();
  harness = undefined;
  second = undefined;
});

const onOneMac = oneMacKeeping((made, which) => {
  if (which === "first") harness = made;
  else second = made;
});

describe("folders on one Mac", () => {
  describe(
    "unidentified cross-directory moves and older deletions",
    ON_MACOS,
    () => {
      it.each(["directory", "file", "unreadable file"])(
        "holds cross-directory moves and older deletions behind an unidentified %s",
        async (kind) => {
          const moved = "01a00000-0000-7000-8000-000000000ae1";
          const missing = "01a00000-0000-7000-8000-000000000ae2";
          harness = await folderHarness(`contract-unidentified-${kind}`, {
            items: {
              "core.note": [
                {
                  item: {
                    id: moved,
                    properties: { title: "Moved", body: "moved body\n" },
                  },
                },
                {
                  item: {
                    id: missing,
                    properties: { title: "Missing", body: "missing body\n" },
                  },
                },
                {
                  item: {
                    id: "01a00000-0000-7000-8000-000000000ae3",
                    properties: { title: "Stable", body: "stable body\n" },
                  },
                },
              ],
            },
          });
          expect((await harness.folder.pull()).ok).toBe(true);
          rmSync(join(harness.dir, "Missing.md"));
          const complete = await harness.folder.scan();
          expect(complete.ok && complete.value.missing).toBe(1);
          const child = join(harness.dir, "child");
          mkdirSync(child);
          const target = join(child, "Moved.md");
          renameSync(join(harness.dir, "Moved.md"), target);
          const bytes = readFileSync(target);
          const affected = kind === "directory" ? child : target;
          const originalBirth = statSync(affected, {
            bigint: true,
          }).birthtimeNs;
          const setBirth = (birth: bigint) =>
            execFileSync("python3", [
              "-c",
              `
import ctypes, os, sys
class AttrList(ctypes.Structure):
    _fields_ = [("count", ctypes.c_uint16), ("reserved", ctypes.c_uint16), ("common", ctypes.c_uint32), ("volume", ctypes.c_uint32), ("dir", ctypes.c_uint32), ("file", ctypes.c_uint32), ("fork", ctypes.c_uint32)]
class Timespec(ctypes.Structure):
    _fields_ = [("seconds", ctypes.c_long), ("nanos", ctypes.c_long)]
attrs = AttrList(5, 0, 0x200, 0, 0, 0, 0)
stamp = Timespec(*divmod(int(sys.argv[2]), 1000000000))
lib = ctypes.CDLL(None, use_errno=True)
if lib.setattrlist(os.fsencode(sys.argv[1]), ctypes.byref(attrs), ctypes.byref(stamp), ctypes.sizeof(stamp), 0) != 0:
    raise OSError(ctypes.get_errno(), "setattrlist creation time")
`,
              affected,
              birth.toString(),
            ]);
          setBirth(0n);
          expect(statSync(affected).birthtimeMs).toBe(0);
          expect(statSync(harness.dir).birthtimeMs).toBeGreaterThan(0);
          if (kind === "unreadable file") chmodSync(target, 0o000);
          const stable = join(harness.dir, "Stable.md");
          writeFileSync(
            stable,
            readFileSync(stable, "utf8").replace(
              "stable body",
              "edited stable body",
            ),
          );
          try {
            const first = await harness.folder.scan();
            expect(first.ok && first.value.updated).toBe(1);
            await new Promise((resolve) => setTimeout(resolve, 6000));
            const held = await harness.folder.scan();
            const queued = await harness.folder.device().queue();
            expect(held.ok, JSON.stringify(held)).toBe(true);
            expect(queued.ok, JSON.stringify(queued)).toBe(true);
            expect(held.ok && held.value.deleted, JSON.stringify(queued)).toBe(
              0,
            );
            expect(
              queued.ok &&
                queued.value.filter((entry) => entry.kind === "delete_item"),
            ).toEqual([]);
            expect(first.ok && first.value.missing).toBe(0);
          } finally {
            if (kind === "unreadable file") chmodSync(target, 0o600);
            setBirth(originalBirth);
          }
          expect(readFileSync(target)).toEqual(bytes);
          const resumed = await harness.folder.scan();
          expect(resumed.ok && resumed.value.deleted).toBe(1);
          const queued = await harness.folder.device().queue();
          expect(
            queued.ok &&
              queued.value
                .filter((entry) => entry.kind === "delete_item")
                .map((entry) => entry.item_id),
          ).toEqual([missing]);
        },
      );
    },
  );

  it("lists the folders on the Mac in one registry", async () => {
    harness = await folderHarness("registry-one");
    second = await folderHarness("registry-two", {
      registry: harness.registry,
    });
    const listed = await harness.folder.list();
    expect(listed.ok, JSON.stringify(listed)).toBe(true);
    if (!listed.ok) return;
    const entry = (h: FolderHarness): string =>
      `${realpathSync(h.dir)} ${h.settings.id}`;
    expect(
      listed.value.map((folder) => `${folder.dir} ${folder.folder}`).sort(),
      "the registry does not list every folder added on this Mac, so a move between two of them reads as a delete",
    ).toEqual([entry(harness), entry(second)].sort());
    const fromTheOther = await second.folder.list();
    expect(fromTheOther.ok && fromTheOther.value.length).toBe(2);

    // Another registry is another Mac: a folder there is not listed here.
    const elsewhere = await folderHarness("registry-other-mac", {
      sharing: { server: harness.server, key: KEY },
    });
    try {
      const there = await elsewhere.folder.list();
      expect(there.ok && there.value.map((folder) => folder.folder)).toEqual([
        elsewhere.settings.id,
      ]);
      const here = await harness.folder.list();
      expect(here.ok && here.value.length).toBe(2);

      // A folder whose directory is missing stays listed, since it cannot
      // be told from one renamed or unmounted, until it is removed.
      const gone = await folderHarness("registry-gone", {
        sharing: { server: harness.server, key: KEY },
        registry: harness.registry,
      });
      const three = await harness.folder.list();
      expect(three.ok && three.value.length).toBe(3);
      rmSync(join(gone.dir, ".."), { recursive: true, force: true });
      const kept = await harness.folder.list();
      expect(kept.ok && kept.value.length).toBe(3);
      expect((await gone.folder.remove()).ok).toBe(true);
      const dropped = await harness.folder.list();
      expect(
        dropped.ok && dropped.value.map((folder) => folder.folder).sort(),
        "a folder removed while its directory is missing is still listed",
      ).toEqual([harness.settings.id, second.settings.id].sort());
      expect(readFileSync(harness.registry, "utf8")).not.toContain(
        gone.settings.id,
      );
      await gone.stop();
    } finally {
      await elsewhere.stop();
    }

    // Removing one takes it off the list and leaves its files, and is
    // refused while a write waits, which would be lost with it.
    scriptFolderWrites(second);
    put(second, "kept.md", "---\ntitle: Kept\n---\nstays\n");
    expect((await second.folder.scan()).ok).toBe(true);
    const refused = await second.folder.remove();
    expect(
      refused.ok,
      "a folder was removed with a write waiting in its queue, which is lost with it",
    ).toBe(false);
    expect((await second.folder.push()).ok).toBe(true);
    const removed = await second.folder.remove();
    expect(removed.ok, JSON.stringify(removed)).toBe(true);
    const after = await harness.folder.list();
    expect(after.ok && after.value.map((folder) => folder.folder)).toEqual([
      harness.settings.id,
    ]);
    expect(existsSync(join(second.dir, "kept.md"))).toBe(true);
    expect(existsSync(join(second.dir, ".marfa", "core.sqlite"))).toBe(false);
  });

  it("tells a copy into another folder from a move", async () => {
    const kept = "01a00000-0000-7000-8000-0000000015c1";
    const moving = "01a00000-0000-7000-8000-0000000015c2";
    const { a, b, edges } = await onOneMac(
      "copy-or-move",
      { query: { types: ["core.note"] } },
      // Its copy holds every note, and its query none of these.
      { query: { types: ["core.note"], filter: 'tags contains "b"' } },
      {
        "core.note": [
          { item: { id: kept, properties: { title: "Kept", body: "k\n" } } },
          {
            item: { id: moving, properties: { title: "Moving", body: "m\n" } },
          },
        ],
      },
    );
    expect((await a.folder.pull()).ok).toBe(true);
    // A file that cannot carry an id moves by its identity.
    put(a, "Loose.txt", "loose words\n");
    expect((await a.folder.push()).ok).toBe(true);
    const loose = String(sentCreates(a)[0]?.id);
    copyFileSync(join(a.dir, "Kept.md"), join(b.dir, "Kept copy.md"));
    renameSync(join(a.dir, "Moving.md"), join(b.dir, "Moving.md"));
    renameSync(join(a.dir, "Loose.txt"), join(b.dir, "Loose.txt"));

    const from = b.server.requests.length;
    const pushed = await b.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    const creates = createsSince(b.server, from);
    expect(
      creates.map((sent) => (sent.properties as { title?: string }).title),
      "a file moved from another folder became a new item, or a copy did not",
    ).toEqual(["Kept"]);
    expect(creates[0]?.id).not.toBe(kept);
    expect(
      idIn(b, "Kept copy.md"),
      "the copy kept the id of the file it was copied from, so two files edit one item",
    ).toBe(creates[0]?.id);
    expect(idIn(b, "Moving.md")).toBe(moving);
    expect(
      edges.placements(b.settings.id).get(moving),
      "the moved file is not its item's file in the folder it moved to",
    ).toBe("Moving.md");
    expect(edges.placements(b.settings.id).get(loose)).toBe("Loose.txt");

    // The folder it left finds both moved, and trashes nothing.
    expect((await a.folder.push()).ok).toBe(true);
    await pastTheGrace();
    const swept = await a.folder.push();
    expect(swept.ok, JSON.stringify(swept)).toBe(true);
    if (!swept.ok) return;
    expect(swept.value.scan.moved_away).toBe(2);
    expect(deletesOf(a.server, moving)).toBe(0);
    expect(deletesOf(a.server, loose)).toBe(0);
    expect(deletesOf(a.server, kept)).toBe(0);
  });

  it("makes a new item of a text note moved to another folder as Markdown, and keeps its words", async () => {
    const { a, b } = await onOneMac(
      "move-text-as-markdown",
      { query: { types: ["core.note"] } },
      { query: { types: ["core.note"] } },
      { "core.note": [] },
    );
    put(a, "Loose.txt", "loose words\n");
    put(a, "Copied.txt", "copied words\n");
    expect((await a.folder.push()).ok).toBe(true);
    const notes = sentCreates(a).map((sent) => String(sent.id));
    expect(notes).toHaveLength(2);
    // Moved, the file keeps its identity; copied and deleted, its bytes.
    renameSync(join(a.dir, "Loose.txt"), join(b.dir, "Loose.md"));
    copyFileSync(join(a.dir, "Copied.txt"), join(b.dir, "Copied.md"));
    rmSync(join(a.dir, "Copied.txt"));

    const from = b.server.requests.length;
    const pushed = await b.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    const creates = createsSince(b.server, from).sort((x, y) =>
      String((x.properties as { title?: string }).title).localeCompare(
        String((y.properties as { title?: string }).title),
      ),
    );
    expect(
      creates.map((sent) => [
        (sent.properties as { title?: string }).title,
        (sent.properties as { body?: string }).body,
      ]),
      "a file at a document name was taken for the note of the folder it left",
    ).toEqual([
      ["Copied", "copied words\n"],
      ["Loose", "loose words\n"],
    ]);
    for (const sent of creates) expect(notes).not.toContain(sent.id);

    // The folder it left sweeps its missing files: the words live on in the
    // new items, and a new item is never the one trashed.
    expect((await a.folder.push()).ok).toBe(true);
    await pastTheGrace();
    expect((await a.folder.push()).ok).toBe(true);
    for (const sent of creates) {
      expect(deletesOf(a.server, String(sent.id))).toBe(0);
    }
    expect(readFileSync(join(b.dir, "Loose.md"), "utf8")).toContain(
      "loose words\n",
    );
    expect(readFileSync(join(b.dir, "Copied.md"), "utf8")).toContain(
      "copied words\n",
    );
  });

  it("keeps an unreadable file moved to another folder before its next scan", async () => {
    const moved = "01a00000-0000-7000-8000-0000000016f1";
    const gone = "01a00000-0000-7000-8000-0000000016f2";
    const { a, b } = await onOneMac(
      "unreadable-move",
      { query: { types: ["core.note"] } },
      { query: { types: ["core.bookmark"] } },
      {
        "core.note": [
          {
            item: {
              id: moved,
              properties: { title: "Moved", body: "original\n" },
            },
          },
          {
            item: {
              id: gone,
              properties: { title: "Gone", body: "deleted\n" },
            },
          },
        ],
      },
    );
    expect((await a.folder.pull()).ok).toBe(true);
    const target = join(b.dir, "Moved.md");
    renameSync(join(a.dir, "Moved.md"), target);
    const before = readFileSync(target);
    rmSync(join(a.dir, "Gone.md"));
    chmodSync(target, 0o000);
    try {
      expect((await a.folder.push()).ok).toBe(true);
      await pastTheGrace();
      const held = await a.folder.push();
      expect(held.ok, JSON.stringify(held)).toBe(true);
      if (!held.ok) return;
      expect(deletesOf(a.server, moved)).toBe(0);
      expect(held.value.scan.trashed).toEqual([]);
      expect(held.value.scan.moved_away).toBe(1);
      expect(deletesOf(a.server, gone)).toBe(0);
      expect(held.value.scan.unsure.map((file) => file.path)).toEqual([
        "Gone.md",
      ]);
    } finally {
      chmodSync(target, 0o600);
    }
    expect(readFileSync(target)).toEqual(before);
    const readable = await a.folder.push();
    expect(readable.ok, JSON.stringify(readable)).toBe(true);
    expect(deletesOf(a.server, gone)).toBe(0);
    expect(await heldIn(a)).toEqual(["Gone.md"]);
    await trashHeldFiles(a, ["Gone.md"]);
    expect(deletesOf(a.server, moved)).toBe(0);
    expect(deletesOf(a.server, gone)).toBe(1);
  });

  it("does not trash a file moved to another folder", async () => {
    const moved = "01a00000-0000-7000-8000-0000000016d1";
    const deleted = "01a00000-0000-7000-8000-0000000016d2";
    const { a, b } = await onOneMac(
      "move-not-trash",
      { query: { types: ["core.note"] } },
      { query: { types: ["core.bookmark"] } },
      {
        "core.note": [
          { item: { id: moved, properties: { title: "Moved", body: "m\n" } } },
          {
            item: {
              id: deleted,
              properties: { title: "Deleted", body: "d\n" },
            },
          },
        ],
      },
    );
    expect((await a.folder.pull()).ok).toBe(true);
    renameSync(join(a.dir, "Moved.md"), join(b.dir, "Moved.md"));
    rmSync(join(a.dir, "Deleted.md"));

    // With no server to read its item from, the moved file waits rather
    // than becoming a new item.
    const early = await b.folder.scan();
    expect(early.ok, JSON.stringify(early)).toBe(true);
    if (!early.ok) return;
    expect(early.value.created).toBe(0);
    expect(early.value.flagged.map((file) => [file.path, file.flag])).toEqual([
      ["Moved.md", "waiting"],
    ]);

    // The folder it left looks on the disk, and does not wait for the
    // folder it went to to scan it.
    expect((await a.folder.push()).ok).toBe(true);
    await pastTheGrace();
    const swept = await a.folder.push();
    expect(swept.ok, JSON.stringify(swept)).toBe(true);
    if (!swept.ok) return;
    expect(
      deletesOf(a.server, moved),
      "a file moved to another folder on the Mac was read as a delete, and its item trashed",
    ).toBe(0);
    expect(swept.value.scan.moved_away).toBe(1);
    // The witness: the same sweep decides a file found nowhere, which it
    // holds, since the other folder may have let it go.
    expect(deletesOf(a.server, deleted)).toBe(0);
    expect(swept.value.scan.unsure.map((file) => file.path)).toEqual([
      "Deleted.md",
    ]);
    // Written anew here before the other folder takes it, the moved file
    // would read there as a copy.
    expect(swept.value.pull?.elsewhere).toBe(1);
    expect(
      swept.value.pull?.flagged.filter((file) => file.item === moved),
      "an item whose file is on its way to another folder was flagged as held back",
    ).toEqual([]);
    expect(existsSync(join(a.dir, "Moved.md"))).toBe(false);

    // Where it went, it is the same item.
    const taken = await b.folder.push();
    expect(taken.ok, JSON.stringify(taken)).toBe(true);
    expect(sentCreates(b)).toEqual([]);
    writeFileSync(
      join(b.dir, "Moved.md"),
      read(b, "Moved.md").replace("m\n", "moved and edited\n"),
    );
    expect((await b.folder.push()).ok).toBe(true);
    const edits = sentUpdates(b).filter((sent) => sent.id === moved);
    expect(
      edits.map((sent) => (sent.body.properties as { body?: string }).body),
      "an edit of the moved file did not reach its item",
    ).toEqual(["moved and edited\n"]);
  });

  it("does not write back a file moved to another folder between a pass's scan and its pull", async () => {
    const { a, b } = await onOneMac(
      "pass-moved-away",
      { query: { types: ["core.note"] } },
      { query: { types: ["core.bookmark"] } },
      {},
    );
    put(a, "Moved.md", "---\ntitle: Moved\n---\nwords\n");
    expect((await a.folder.scan()).ok).toBe(true);
    expect((await a.folder.device().drain()).ok).toBe(true);
    const id = String(sentCreates(a)[0]?.id);
    renameSync(join(a.dir, "Moved.md"), join(b.dir, "Moved.md"));

    const pulled = await a.folder.pull();
    expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
    if (!pulled.ok) return;
    expect(
      existsSync(join(a.dir, "Moved.md")),
      "the pull wrote a file moved to another folder back where it was, so the note is on the Mac twice",
    ).toBe(false);
    expect(pulled.value.unwritten).toBe(1);

    // The next pass journals it and writes nothing back. The file never
    // carried its id, so the folder it went to makes it a new item, and the
    // grace sweep settles the old one (`folder-files/delete-grace`).
    const left = await a.folder.push();
    expect(left.ok, JSON.stringify(left)).toBe(true);
    if (!left.ok) return;
    expect(left.value.scan.missing).toBe(1);
    expect(left.value.pull?.revived).toBe(0);
    expect(existsSync(join(a.dir, "Moved.md"))).toBe(false);
    expect((await b.folder.push()).ok).toBe(true);
    expect((await a.folder.push()).ok).toBe(true);
    expect(readdirSync(a.dir).filter((name) => name !== ".marfa")).toEqual([]);
    expect(readdirSync(b.dir).filter((name) => name !== ".marfa")).toEqual([
      "Moved.md",
    ]);
    expect(deletesOf(a.server, id)).toBe(0);
  });

  it("holds a missing note found in no folder on the Mac while another folder is on it, and says why", async () => {
    const gone = "01a00000-0000-7000-8000-0000000016e1";
    const alsoGone = "01a00000-0000-7000-8000-0000000016e2";
    const namesake = "01a00000-0000-7000-8000-0000000016e3";
    const { a, b } = await onOneMac(
      "trash-found-nowhere",
      { query: { types: ["core.note"] } },
      { query: { types: ["core.bookmark"] } },
      {
        "core.note": [
          { item: { id: gone, properties: { title: "Gone", body: "g\n" } } },
          {
            item: {
              id: alsoGone,
              properties: { title: "Also gone", body: "a\n" },
            },
          },
        ],
        // Another folder's file of the same name is not the missing one.
        "core.bookmark": [
          {
            item: {
              id: namesake,
              type: "core.bookmark",
              properties: { title: "Gone", body: "g\n" },
            },
          },
        ],
      },
    );
    expect((await a.folder.pull()).ok).toBe(true);
    expect((await b.folder.pull()).ok).toBe(true);
    expect(existsSync(join(b.dir, "Gone.md"))).toBe(true);

    rmSync(join(a.dir, "Gone.md"));
    expect((await a.folder.push()).ok).toBe(true);
    await pastTheGrace();
    const swept = await a.folder.scan();
    expect(swept.ok, JSON.stringify(swept)).toBe(true);
    if (!swept.ok) return;
    expect(swept.value.trashed).toEqual([]);
    expect(swept.value.moved_away).toBe(0);
    expect(swept.value.unsure.map((file) => file.path)).toEqual(["Gone.md"]);
    expect(swept.value.unsure[0]?.reason).toMatch(
      /^another folder is on this computer, at .+, so Marfa cannot tell its delete from a move into it$/,
    );
    expect((await a.folder.push()).ok).toBe(true);
    expect(deletesOf(a.server, gone)).toBe(0);

    rmSync(join(a.dir, "Also gone.md"));
    expect((await a.folder.push()).ok).toBe(true);
    await pastTheGrace();
    const said = await a.folder.pushText();
    expect(said.ok, JSON.stringify(said)).toBe(true);
    expect(said.ok && said.value).toContain(
      "Deletion of Also gone.md is on hold because another folder is on this computer",
    );
    expect(deletesOf(a.server, alsoGone)).toBe(0);
    expect(await heldIn(a)).toEqual(["Also gone.md", "Gone.md"]);
  });

  it.each(["the folder it left", "the folder that holds it"])(
    "writes its own file of an item another folder keeps unmatched, and leaves that folder's file where it is, %s hearing first",
    async (first) => {
      const plan = {
        id: "01a00000-0000-7000-8000-0000000023a1",
        properties: { title: "Plan", body: "the plan\n" },
      };
      const gone = {
        id: "01a00000-0000-7000-8000-0000000023a2",
        properties: { title: "Gone", body: "deleted for real\n" },
      };
      const { a, b, edges } = await onOneMac(
        `kept-where-it-is-${first.split(" ").at(-1)!}`,
        { query: { types: ["core.note"], filter: 'tags contains "a"' } },
        { query: { types: ["core.note"], filter: 'tags contains "b"' } },
        {
          "core.note": [
            { item: plan, tags: ["a"] },
            { item: gone, tags: ["a"] },
          ],
        },
      );
      expect((await a.folder.push()).ok).toBe(true);
      expect((await b.folder.push()).ok).toBe(true);
      expect(existsSync(join(b.dir, "Plan.md"))).toBe(false);

      edges.events.push(
        copyItemEvent(
          String(edges.events.length + 2),
          "metadata.changed",
          wireItem(plan),
          { tags: ["b"] },
        ),
      );
      const leftFirst = first === "the folder it left";
      if (leftFirst) {
        const left = await a.folder.push();
        expect(left.ok && left.value.pull?.unmatched).toBe(1);
      }
      const holds = await b.folder.push();
      expect(holds.ok, JSON.stringify(holds)).toBe(true);
      if (!holds.ok) return;
      expect(
        holds.value.pull?.written,
        "the folder that holds the item wrote no file of its own",
      ).toBe(1);
      expect(idIn(b, "Plan.md")).toBe(plan.id);
      expect(sentCreates(b)).toEqual([]);
      expect(
        read(a, "Plan.md"),
        "the file of the folder the item left was moved or changed",
      ).toContain("the plan\n");
      expect(idIn(a, "Plan.md")).toBe(plan.id);

      edges.events.push(
        copyItemEvent(
          String(edges.events.length + 2),
          "item.updated",
          wireItem({
            ...plan,
            version: 2,
            properties: { title: "Plan", body: "changed elsewhere\n" },
          }),
          { tags: ["b"] },
        ),
      );
      const current = await b.folder.push();
      expect(current.ok && current.value.pull?.rewritten).toBe(1);
      expect(read(b, "Plan.md")).toContain("changed elsewhere\n");
      expect(edges.placements(b.settings.id).get(plan.id)).toBe("Plan.md");

      // Gone.md exercises the same deletion sweep, which holds it while
      // another folder is on the Mac.
      rmSync(join(a.dir, "Gone.md"));
      expect((await a.folder.push()).ok).toBe(true);
      await pastTheGrace();
      const swept = await a.folder.push();
      expect(swept.ok, JSON.stringify(swept)).toBe(true);
      if (!swept.ok) return;
      expect(swept.value.scan.unsure.map((file) => file.path)).toEqual([
        "Gone.md",
      ]);
      expect(
        deletesOf(a.server, plan.id),
        "the folder the item left sent a delete for it",
      ).toBe(0);
      expect(
        existsSync(join(a.dir, "Plan.md")),
        "the folder the item left lost its file",
      ).toBe(true);
      expect(idIn(a, "Plan.md")).toBe(plan.id);
      const unmatched = await a.folder.unmatched();
      expect(
        unmatched.ok && unmatched.value.unmatched.map((file) => file.path),
      ).toEqual(["Plan.md"]);
      expect(edges.placements(a.settings.id).get(plan.id)).toBe("Plan.md");
      expect(read(b, "Plan.md")).toContain("changed elsewhere\n");
    },
  );

  it.each(["the first folder", "the second folder"])(
    "keeps both folders' files as unmatched when one change drops the item from both, %s pulling first",
    async (first) => {
      const plan = {
        id: "01a00000-0000-7000-8000-0000000023a8",
        properties: { title: "Plan", body: "the plan\n" },
      };
      const both = { types: ["core.note"], filter: 'tags contains "x"' };
      const { a, b, edges } = await onOneMac(
        `dropped-by-both-${first.split(" ")[1]!}`,
        { query: both },
        { query: both },
        { "core.note": [{ item: plan, tags: ["x"] }] },
      );
      expect((await a.folder.push()).ok).toBe(true);
      expect((await b.folder.push()).ok).toBe(true);

      edges.events.push(
        copyItemEvent(
          String(edges.events.length + 2),
          "metadata.changed",
          wireItem(plan),
          { tags: [] },
        ),
      );
      const order = first === "the first folder" ? [a, b] : [b, a];
      for (const folder of order) {
        const pushed = await folder.folder.push();
        expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
        if (!pushed.ok) return;
        expect(pushed.value.pull?.unmatched).toBe(1);
      }
      for (const folder of [a, b]) {
        expect(
          existsSync(join(folder.dir, "Plan.md")),
          "a folder removed its file because the other folder's copy still held the item",
        ).toBe(true);
        expect(read(folder, "Plan.md")).toContain("the plan");
        expect(idIn(folder, "Plan.md")).toBe(plan.id);
        const listed = await folder.folder.unmatched();
        expect(
          listed.ok && listed.value.unmatched.map((file) => file.path),
        ).toEqual(["Plan.md"]);
      }
      expect(deletesOf(a.server, plan.id)).toBe(0);
    },
  );

  it("keeps a departing file as unmatched beside another folder's file of the item until the person removes it", async () => {
    const brief = {
      id: "01a00000-0000-7000-8000-0000000023a9",
      properties: { title: "Brief", body: "the brief\n" },
    };
    const { a, b, edges } = await onOneMac(
      "kept-beside-other",
      { query: { types: ["core.note"], filter: 'tags contains "a"' } },
      { query: { types: ["core.note"], filter: 'tags contains "b"' } },
      { "core.note": [{ item: brief, tags: ["a"] }] },
    );
    expect((await a.folder.push()).ok).toBe(true);
    expect((await b.folder.push()).ok).toBe(true);
    edges.events.push(
      copyItemEvent(
        String(edges.events.length + 2),
        "metadata.changed",
        wireItem(brief),
        { tags: ["b"] },
      ),
    );
    const held = await b.folder.push();
    expect(held.ok && held.value.pull?.written).toBe(1);
    for (const pass of ["first", "second"]) {
      const left = await a.folder.push();
      expect(left.ok, JSON.stringify(left)).toBe(true);
      if (!left.ok) return;
      expect(
        existsSync(join(a.dir, "Brief.md")),
        `the ${pass} push removed the file because another folder holds the item`,
      ).toBe(true);
      expect(left.value.pull?.unmatched).toBe(1);
    }
    expect(read(a, "Brief.md")).toContain("the brief");
    expect(idIn(a, "Brief.md")).toBe(brief.id);
    expect(edges.placements(a.settings.id).get(brief.id)).toBe("Brief.md");

    const removed = await a.folder.removeUnmatched({ yes: true });
    expect(removed.ok, JSON.stringify(removed)).toBe(true);
    if (!removed.ok) return;
    expect(removed.value.removed.map((file) => file.path)).toEqual([
      "Brief.md",
    ]);
    expect(existsSync(join(a.dir, "Brief.md"))).toBe(false);
    expect(read(b, "Brief.md")).toContain("the brief");
    expect(deletesOf(a.server, brief.id)).toBe(0);
  });

  it("ends a folder's placement of an item whose file the person moved to the folder that holds it, and keeps it for a file it keeps", async () => {
    const plan = {
      id: "01a00000-0000-7000-8000-0000000023e1",
      properties: { title: "Plan", body: "the plan\n" },
    };
    const brief = {
      id: "01a00000-0000-7000-8000-0000000023e2",
      properties: { title: "Brief", body: "the brief\n" },
    };
    const { a, b, edges } = await onOneMac(
      "placement-ends",
      { query: { types: ["core.note"], filter: 'tags contains "a"' } },
      { query: { types: ["core.note"], filter: 'tags contains "b"' } },
      {
        "core.note": [
          { item: plan, tags: ["a"] },
          { item: brief, tags: ["a"] },
        ],
      },
    );
    const retag = (item: typeof plan) =>
      edges.events.push(
        copyItemEvent(
          String(edges.events.length + 2),
          "metadata.changed",
          wireItem(item),
          { tags: ["b"] },
        ),
      );
    expect((await a.folder.push()).ok).toBe(true);
    expect((await b.folder.push()).ok).toBe(true);
    expect(edges.placements(a.settings.id)).toEqual(
      new Map([
        [plan.id, "Plan.md"],
        [brief.id, "Brief.md"],
      ]),
    );

    retag(plan);
    expect((await a.folder.push()).ok).toBe(true);
    expect(
      edges.placements(a.settings.id).has(plan.id),
      "the placement ended while the file still sat in the folder",
    ).toBe(true);
    const heard = await b.folder.device().catchUp();
    expect(heard.ok, JSON.stringify(heard)).toBe(true);
    renameSync(join(a.dir, "Plan.md"), join(b.dir, "Plan.md"));
    const moved = await b.folder.push();
    expect(moved.ok, JSON.stringify(moved)).toBe(true);
    if (!moved.ok) return;
    expect([moved.value.scan.created, moved.value.pull?.written]).toEqual([
      0, 0,
    ]);
    expect(idIn(b, "Plan.md")).toBe(plan.id);
    expect((await a.folder.push()).ok).toBe(true);
    await pastTheGrace();
    const swept = await a.folder.push();
    expect(swept.ok, JSON.stringify(swept)).toBe(true);
    if (!swept.ok) return;
    expect(swept.value.scan.moved_away).toBe(1);
    expect(
      edges.placements(a.settings.id).has(plan.id),
      "a folder went on placing an item whose file was moved to another folder",
    ).toBe(false);
    expect(edges.placements(b.settings.id).get(plan.id)).toBe("Plan.md");

    // The other way round: the folder holding the item writes its own file
    // first, and the folder it left keeps its file, and so its placement.
    retag(brief);
    expect((await b.folder.push()).ok).toBe(true);
    const stayed = await a.folder.push();
    expect(stayed.ok, JSON.stringify(stayed)).toBe(true);
    if (!stayed.ok) return;
    expect(stayed.value.pull?.ended).toBe(0);
    expect(
      edges.placements(a.settings.id),
      "a folder ended its placement of an item whose file it keeps",
    ).toEqual(new Map([[brief.id, "Brief.md"]]));
    expect(edges.placements(b.settings.id)).toEqual(
      new Map([
        [plan.id, "Plan.md"],
        [brief.id, "Brief.md"],
      ]),
    );
    expect(deletesOf(a.server, plan.id) + deletesOf(a.server, brief.id)).toBe(
      0,
    );
  });

  /** Two directories of one folder on the Mac, each with a file of `kept`
   *  and of `left`, which a narrowing to `vkeep` leaves out. */
  async function sameFolderTwice(label: string) {
    const kept = {
      id: "01a00000-0000-7000-8000-0000000023c1",
      properties: { title: "VA", body: "Keep me.\n" },
    };
    const left = {
      id: "01a00000-0000-7000-8000-0000000023c2",
      properties: { title: "VB", body: "Other.\n" },
    };
    const held = await onOneMac(
      label,
      { query: { types: ["core.note"], filter: 'tags contains "v1"' } },
      SAME_FOLDER,
      {
        "core.note": [
          { item: kept, tags: ["v1", "vkeep"] },
          { item: left, tags: ["v1"] },
        ],
      },
    );
    const { a, b, edges } = held;
    expect((await a.folder.push()).ok).toBe(true);
    expect((await b.folder.push()).ok).toBe(true);
    for (const dir of [a.dir, b.dir]) {
      expect(existsSync(join(dir, "VA.md"))).toBe(true);
      expect(existsSync(join(dir, "VB.md"))).toBe(true);
    }
    const query = (filter: string) => {
      a.settings.settings = { query: { types: ["core.note"], filter } };
      a.settings.version += 1;
      edges.events.push(
        copyItemEvent(
          String(edges.events.length + 2),
          "item.updated",
          folderItem(a.settings),
        ),
      );
    };
    return { ...held, kept, left, query };
  }

  /** Pushes `folder` and asserts it kept `VB.md` as unmatched. */
  async function keptUnmatched(folder: FolderHarness, why: string) {
    const before = read(folder, "VB.md");
    const pushed = await folder.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(existsSync(join(folder.dir, "VB.md")), why).toBe(true);
    expect(read(folder, "VB.md")).toBe(before);
    expect(pushed.value.pull?.unmatched).toBe(1);
    const listed = await folder.folder.unmatched();
    expect(
      listed.ok && listed.value.unmatched.map((file) => file.path),
    ).toEqual(["VB.md"]);
  }

  it("keeps a file as unmatched in both directories of one folder when its query narrows", async () => {
    const { a, b, left, edges, query } = await sameFolderTwice(
      "same-folder-narrowed",
    );
    query('tags contains "vkeep"');
    await keptUnmatched(
      a,
      "the first directory to push took the file away, as if the other directory of the same folder were another folder taking it",
    );
    await keptUnmatched(b, "the second directory took the file away");
    await keptUnmatched(a, "a later push took the file away");
    expect(edges.placements(a.settings.id).get(left.id)).toBe("VB.md");
    expect(deletesOf(a.server, left.id)).toBe(0);
  });

  it("keeps a file as unmatched when its query narrows while the other directory of the folder cannot be read, and once it can", async () => {
    const { a, b, left, query } = await sameFolderTwice(
      "same-folder-unreadable",
    );
    query('tags contains "vkeep"');
    chmodSync(a.dir, 0o000);
    try {
      await keptUnmatched(
        b,
        "a directory took the file away while the other directory of its folder could not be read",
      );
    } finally {
      chmodSync(a.dir, 0o755);
    }
    // Readable again, the other directory has not read the narrowing yet.
    await keptUnmatched(
      b,
      "a directory took the file away once the other directory of its folder, not yet narrowed, could be read",
    );
    await keptUnmatched(a, "the other directory took the file away");
    expect(deletesOf(a.server, left.id)).toBe(0);
  });

  it("writes its own file, and leaves the other directory of the folder its file, when a widened query brings an item back", async () => {
    const { a, b, left, query } = await sameFolderTwice("same-folder-widened");
    query('tags contains "vkeep"');
    chmodSync(a.dir, 0o000);
    try {
      await keptUnmatched(b, "the directory took the file away");
    } finally {
      chmodSync(a.dir, 0o755);
    }
    await keptUnmatched(a, "the other directory took the file away");
    const removed = await a.folder.removeUnmatched({ yes: true });
    expect(removed.ok, JSON.stringify(removed)).toBe(true);
    expect(existsSync(join(a.dir, "VB.md"))).toBe(false);
    const theirs = read(b, "VB.md");

    query('tags contains "v1"');
    const widened = await a.folder.push();
    expect(widened.ok, JSON.stringify(widened)).toBe(true);
    if (!widened.ok) return;
    expect(widened.value.pull?.written).toBe(1);
    expect(idIn(a, "VB.md")).toBe(left.id);
    expect(
      existsSync(join(b.dir, "VB.md")),
      "the other directory of the same folder lost its file",
    ).toBe(true);
    expect(read(b, "VB.md")).toBe(theirs);
    const after = await b.folder.push();
    expect(after.ok, JSON.stringify(after)).toBe(true);
    expect(after.ok && after.value.pull?.unmatched).toBe(0);
    expect(idIn(b, "VB.md")).toBe(left.id);
    expect(sentCreates(a)).toEqual([]);
  });

  it.each([
    ["the same folder", SAME_FOLDER],
    ["another folder", "another"],
  ] as const)(
    "reads a file returned to a narrowed directory while a directory of %s has the item's file",
    async (_, kind) => {
      const kept = {
        id: "01a00000-0000-7000-8000-0000000023f5",
        properties: { title: "VA", body: "Keep me.\n" },
      };
      const left = {
        id: "01a00000-0000-7000-8000-0000000023f6",
        properties: { title: "VB", body: "Other.\n" },
      };
      const wide = { types: ["core.note"], filter: 'tags contains "v1"' };
      const { a, b, edges } = await onOneMac(
        `returned-${kind === SAME_FOLDER ? "same" : "other"}`,
        { query: wide },
        kind === SAME_FOLDER ? SAME_FOLDER : { query: wide },
        {
          "core.note": [
            { item: kept, tags: ["v1", "vkeep"] },
            { item: left, tags: ["v1"] },
          ],
        },
      );
      expect((await a.folder.push()).ok).toBe(true);
      expect((await b.folder.push()).ok).toBe(true);
      a.settings.settings = {
        query: { types: ["core.note"], filter: 'tags contains "vkeep"' },
      };
      a.settings.version += 1;
      edges.events.push(
        copyItemEvent(
          String(edges.events.length + 2),
          "item.updated",
          folderItem(a.settings),
        ),
      );
      expect((await a.folder.push()).ok).toBe(true);
      if (existsSync(join(a.dir, "VB.md"))) {
        const removed = await a.folder.removeUnmatched({ yes: true });
        expect(removed.ok, JSON.stringify(removed)).toBe(true);
      }
      expect(existsSync(join(a.dir, "VB.md"))).toBe(false);
      expect(idIn(b, "VB.md")).toBe(left.id);

      put(a, "VB.md", read(b, "VB.md").replace("Other.", "Other, returned."));
      const returned = await a.folder.push();
      expect(returned.ok, JSON.stringify(returned)).toBe(true);
      const titles = sentCreates(a).map(
        (sent) => (sent.properties as Record<string, unknown>).title,
      );
      if (kind === SAME_FOLDER) {
        expect(
          titles,
          "a file returned to a directory was made a second item because another directory of its folder had the item's file",
        ).not.toContain("VB");
        expect(sentUpdates(a).map((sent) => sent.id)).toContain(left.id);
        expect(idIn(a, "VB.md")).toBe(left.id);
      } else {
        expect(titles).toContain("VB");
        expect(idIn(a, "VB.md")).not.toBe(left.id);
      }
      expect(idIn(b, "VB.md")).toBe(left.id);
    },
  );

  it("keeps a file moved to a folder that does not hold its item there, unmatched, and the folder it left writes its file again and keeps its placement", async () => {
    const plan = {
      id: "01a00000-0000-7000-8000-0000000023f1",
      properties: { title: "Plan", body: "the plan\n" },
    };
    const gone = {
      id: "01a00000-0000-7000-8000-0000000023f2",
      properties: { title: "Gone", body: "deleted for real\n" },
    };
    const { a, b, door, edges } = await onOneMac(
      "placement-kept-on-move",
      { query: { types: ["core.note"], filter: 'tags contains "a"' } },
      { query: { types: ["core.note"], filter: 'tags contains "b"' } },
      {
        "core.note": [
          { item: plan, tags: ["a"] },
          { item: gone, tags: ["a"] },
        ],
      },
    );
    expect((await a.folder.push()).ok).toBe(true);
    expect((await b.folder.push()).ok).toBe(true);
    const moved = read(a, "Plan.md");
    renameSync(join(a.dir, "Plan.md"), join(b.dir, "Plan.md"));
    // Gone.md exercises the same deletion sweep, which holds it while
    // another folder is on the Mac.
    rmSync(join(a.dir, "Gone.md"));
    const kept = await b.folder.push();
    expect(kept.ok && kept.value.pull?.unmatched).toBe(1);
    expect((await a.folder.push()).ok).toBe(true);
    await pastTheGrace();
    const swept = await a.folder.push();
    expect(swept.ok, JSON.stringify(swept)).toBe(true);
    if (!swept.ok) return;
    expect(swept.value.scan.moved_away).toBe(1);
    expect(swept.value.scan.unsure.map((file) => file.path)).toEqual([
      "Gone.md",
    ]);
    expect(
      swept.value.pull?.written,
      "the folder the file left wrote no file of the item it holds",
    ).toBe(1);
    expect(idIn(a, "Plan.md")).toBe(plan.id);
    expect(read(a, "Plan.md")).toContain("the plan\n");
    expect(
      edges.placements(a.settings.id).get(plan.id),
      "a folder ended its placement of an item its own query still holds",
    ).toBe("Plan.md");

    // The file stays where the person put it, unmatched there.
    const again = await b.folder.push();
    expect(again.ok && again.value.pull?.unmatched).toBe(1);
    expect(
      read(b, "Plan.md"),
      "the file the person moved was moved back, changed or removed",
    ).toBe(moved);
    const unmatched = await b.folder.unmatched();
    expect(
      unmatched.ok && unmatched.value.unmatched.map((file) => file.path),
    ).toEqual(["Plan.md"]);
    expect(
      deletesOf(a.server, plan.id) + deletesOf(b.server, plan.id),
      "a folder sent a delete of the item whose file the person moved",
    ).toBe(0);
    // The scripted server drops an item it is sent a delete of.
    await trashHeldFiles(a, ["Gone.md"]);
    expect(door.rows.has(gone.id)).toBe(false);
    expect(door.rows.get(plan.id)?.properties.body).toBe("the plan\n");
  });

  it("takes no file back by its bytes for an item another folder on the Mac holds a file of", async () => {
    const bytes = Buffer.from([
      0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x23, 0xc1,
    ]);
    const photo = {
      id: "01a00000-0000-7000-8000-0000000023c1",
      type: "core.file.image",
      properties: {
        title: "photo.png",
        blob_ref: hashOf(bytes),
        mime_type: "image/png",
      },
    };
    const { a, b, edges } = await onOneMac(
      "bytes-moved",
      { query: { types: ["core.file.image"], filter: 'tags contains "a"' } },
      { query: { types: ["core.file.image"], filter: 'tags contains "b"' } },
      { "core.file.image": [{ item: photo, tags: ["a"] }] },
      (server) => {
        scriptBlob(server, bytes);
        acceptUploads(server);
      },
    );
    expect((await a.folder.pull()).ok).toBe(true);
    expect(readFileSync(join(a.dir, "photo.png"))).toEqual(bytes);
    expect((await a.folder.push()).ok).toBe(true);
    expect(edges.placements(a.settings.id).get(photo.id)).toBe("photo.png");

    edges.events.push(
      copyItemEvent(
        String(edges.events.length + 2),
        "metadata.changed",
        wireItem(photo),
        { tags: ["b"] },
      ),
    );
    expect((await a.folder.push()).ok).toBe(true);
    const wrote = await b.folder.push();
    expect(wrote.ok && wrote.value.pull?.written, JSON.stringify(wrote)).toBe(
      1,
    );
    rmSync(join(a.dir, "photo.png"));
    expect((await a.folder.push()).ok).toBe(true);
    await pastTheGrace();
    const swept = await a.folder.push();
    expect(swept.ok && swept.value.scan.moved_away).toBe(1);
    expect(
      edges.placements(a.settings.id).has(photo.id),
      "the first folder went on placing an item whose file it no longer has",
    ).toBe(false);
    const creates = sentCreates(a).length;

    copyFileSync(join(b.dir, "photo.png"), join(a.dir, "photo.png"));
    const copied = await a.folder.push();
    expect(copied.ok, JSON.stringify(copied)).toBe(true);
    if (!copied.ok) return;
    expect(
      sentCreates(a).length - creates,
      "a copy of another folder's file was taken as that item's file here",
    ).toBe(1);
  });

  it.each([
    { mode: "already-present", previous: false },
    { mode: "already-present", previous: true },
    { mode: "appearing", previous: false },
    { mode: "appearing", previous: true },
  ])(
    "adopts the item's own bytes at its path, and holds a previous file's delete for the person, while another folder keeps its file ($mode, previous file $previous)",
    async ({ mode, previous }) => {
      // The bytes the fault `create-before-rename` writes.
      const bytes = Buffer.from("appeared meanwhile\n");
      const photo = {
        id: "01a00000-0000-7000-8000-0000000023e1",
        type: "core.file.image",
        properties: {
          title: "photo.png",
          blob_ref: hashOf(bytes),
          mime_type: "image/png",
        },
      };
      const gone = { ...photo, id: "01a00000-0000-7000-8000-0000000023e2" };
      const { a, b, edges } = await onOneMac(
        "identical-destination",
        { query: { types: ["core.file.image"], filter: 'tags contains "a"' } },
        {
          query: {
            types: ["core.file.image"],
            filter: 'tags contains "b"',
            state: ["active"],
          },
        },
        {
          "core.file.image": [
            { item: photo, tags: ["a"] },
            ...(previous ? [{ item: gone, tags: ["b"] }] : []),
          ],
        },
        (server) => {
          scriptBlob(server, bytes);
          acceptUploads(server);
        },
      );
      expect((await a.folder.pull()).ok).toBe(true);
      expect((await b.folder.pull()).ok).toBe(true);
      if (previous) {
        expect(readFileSync(join(b.dir, "photo.png"))).toEqual(bytes);
        rmSync(join(b.dir, "photo.png"));
        const journaled = await b.folder.scan();
        expect(journaled.ok && journaled.value.missing).toBe(1);
        edges.events.push(
          copyItemEvent(
            String(edges.events.length + 2),
            "item.state_changed",
            wireItem({ ...gone, state: "archived" }),
            { tags: ["b"] },
          ),
        );
      }
      edges.events.push(
        copyItemEvent(
          String(edges.events.length + 2),
          "metadata.changed",
          wireItem(photo),
          { tags: ["b"] },
        ),
      );
      expect((await a.folder.push()).ok).toBe(true);
      expect((await b.folder.device().catchUp()).ok).toBe(true);
      if (mode === "already-present")
        writeFileSync(join(b.dir, "photo.png"), bytes);
      if (mode === "appearing") {
        const raced = await withFault("create-before-rename=photo.png", () =>
          b.folder.pull(),
        );
        expect(raced.ok, JSON.stringify(raced)).toBe(true);
        expect(
          raced.ok && [raced.value.unwritten, raced.value.unchanged],
        ).toEqual([1, 0]);
        const failed = await b.folder.status();
        expect(
          failed.ok &&
            failed.value.files.find((file) => file.path === "photo.png")
              ?.item_id,
        ).toBe(previous ? gone.id : undefined);
      }
      const pulled = await b.folder.pull();
      expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
      expect(
        pulled.ok && [pulled.value.unwritten, pulled.value.unchanged],
      ).toEqual([0, 1]);
      expect(readFileSync(join(a.dir, "photo.png"))).toEqual(bytes);
      expect(readFileSync(join(b.dir, "photo.png"))).toEqual(bytes);
      const status = await b.folder.status();
      expect(
        status.ok &&
          status.value.files.find((file) => file.path === "photo.png")?.item_id,
      ).toBe(photo.id);
      await pastTheGrace();
      expect((await b.folder.scan()).ok).toBe(true);
      const deletes = async () => {
        const queued = await b.folder.device().queue();
        return (
          queued.ok &&
          queued.value
            .filter((row) => row.kind === "delete_item")
            .map((row) => row.item_id)
        );
      };
      expect(await deletes()).toEqual([]);
      // The replacement at this path belongs to a different item.
      expect(await heldIn(b)).toEqual(previous ? ["photo.png"] : []);
      if (previous) {
        const trashed = await b.folder.trashHeld(["photo.png"]);
        expect(trashed.ok && trashed.value.trashed).toEqual(["photo.png"]);
        expect(await deletes()).toEqual([gone.id]);
        expect(readFileSync(join(b.dir, "photo.png"))).toEqual(bytes);
      }
    },
  );

  it.each(["attached to", "embedded in"])(
    "keeps a file %s a note while another folder on the Mac holds the file, and writes nothing again",
    async (kind) => {
      const bytes = Buffer.from([
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x23, 0xd1,
      ]);
      const host = {
        id: "01a00000-0000-7000-8000-0000000023d1",
        properties: {
          title: "Host",
          body: kind === "embedded in" ? "![](scan.png)\n" : "no picture\n",
        },
      };
      const scan = {
        id: "01a00000-0000-7000-8000-0000000023d2",
        type: "core.file.image",
        properties: {
          title: "scan.png",
          blob_ref: hashOf(bytes),
          mime_type: "image/png",
        },
      };
      const { a, b } = await onOneMac(
        `attachment-held-elsewhere-${kind.split(" ")[0]!}`,
        { query: { types: ["core.note"] } },
        { query: { types: ["core.file"] } },
        { "core.note": [{ item: host }], "core.file": [{ item: scan }] },
        (server) => scriptBlob(server, bytes),
        [
          {
            id: "01a00000-0000-7000-8000-0000000023d3",
            from_id: scan.id,
            to_id: host.id,
            edge_type: "attached-to",
          },
        ],
      );
      expect((await a.folder.pull()).ok).toBe(true);
      const other = await b.folder.pull();
      expect(other.ok, JSON.stringify(other)).toBe(true);
      if (!other.ok) return;
      expect(other.value.written).toBe(1);
      for (const made of [a, b]) {
        expect(readFileSync(join(made.dir, "scan.png"))).toEqual(bytes);
      }
      for (const pass of ["second", "third"]) {
        const again = await a.folder.pull();
        expect(again.ok, JSON.stringify(again)).toBe(true);
        if (!again.ok) return;
        expect(
          [again.value.ended, again.value.written],
          `the ${pass} pull ended a placement or wrote a file again`,
        ).toEqual([0, 0]);
      }
      expect(readFileSync(join(a.dir, "scan.png"))).toEqual(bytes);
    },
  );

  it.each(["the folder it left", "the folder it moved to"])(
    "writes a note and its attachment of its own when the note moves to another notes folder, and the folder it left keeps both, %s hearing first",
    async (first) => {
      const bytes = Buffer.from([
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x23, 0xd4,
      ]);
      const plan = {
        id: "01a00000-0000-7000-8000-0000000023d4",
        properties: { title: "Plan", body: "the plan\n" },
      };
      const scan = {
        id: "01a00000-0000-7000-8000-0000000023d5",
        type: "core.file.image",
        properties: {
          title: "scan.png",
          blob_ref: hashOf(bytes),
          mime_type: "image/png",
        },
      };
      const { a, b, edges } = await onOneMac(
        `attachment-moves-with-note-${first.split(" ").at(-1)!}`,
        { query: { types: ["core.note"], filter: 'tags contains "a"' } },
        { query: { types: ["core.note"], filter: 'tags contains "b"' } },
        {
          "core.note": [{ item: plan, tags: ["a"] }],
          "core.file": [{ item: scan }],
        },
        (server) => scriptBlob(server, bytes),
        [
          {
            id: "01a00000-0000-7000-8000-0000000023d6",
            from_id: scan.id,
            to_id: plan.id,
            edge_type: "attached-to",
          },
        ],
      );
      expect((await a.folder.pull()).ok).toBe(true);
      expect((await b.folder.pull()).ok).toBe(true);
      expect(readFileSync(join(a.dir, "scan.png"))).toEqual(bytes);

      edges.events.push(
        copyItemEvent(
          String(edges.events.length + 2),
          "metadata.changed",
          wireItem(plan),
          { tags: ["b"] },
        ),
      );
      const leftFirst = first === "the folder it left";
      if (leftFirst) expect((await a.folder.push()).ok).toBe(true);
      const wrote = await b.folder.push();
      expect(wrote.ok, JSON.stringify(wrote)).toBe(true);
      if (!wrote.ok) return;
      expect(
        wrote.value.pull?.written,
        "the folder the note moved to wrote the note without its attachment",
      ).toBe(2);
      expect(readFileSync(join(b.dir, "scan.png"))).toEqual(bytes);
      expect(idIn(b, "Plan.md")).toBe(plan.id);
      expect((await a.folder.push()).ok).toBe(true);
      await pastTheGrace();
      for (const pass of ["first", "second"]) {
        const left = await a.folder.push();
        expect(left.ok, JSON.stringify(left)).toBe(true);
        if (!left.ok) return;
        expect(
          [left.value.pull?.unmatched, left.value.pull?.written],
          `past the grace, the ${pass} pass of the folder the note left`,
        ).toEqual([1, 0]);
      }
      expect(readFileSync(join(a.dir, "scan.png"))).toEqual(bytes);
      expect(idIn(a, "Plan.md")).toBe(plan.id);
    },
  );

  it("keeps a file saved back where the person moved the item's file to another folder from as the item's while its binding lasts", async () => {
    const plan = {
      id: "01a00000-0000-7000-8000-0000000023b1",
      properties: { title: "Plan", body: "the plan\n" },
    };
    const { a, b, edges } = await onOneMac(
      "saved-back",
      { query: { types: ["core.note"], filter: 'tags contains "a"' } },
      { query: { types: ["core.note"], filter: 'tags contains "b"' } },
      { "core.note": [{ item: plan, tags: ["a"] }] },
    );
    expect((await a.folder.pull()).ok).toBe(true);
    const held = read(a, "Plan.md");
    edges.events.push(
      copyItemEvent(
        String(edges.events.length + 2),
        "metadata.changed",
        wireItem(plan),
        { tags: ["b"] },
      ),
    );
    expect((await a.folder.push()).ok).toBe(true);
    const heard = await b.folder.device().catchUp();
    expect(heard.ok, JSON.stringify(heard)).toBe(true);
    renameSync(join(a.dir, "Plan.md"), join(b.dir, "Plan.md"));
    const moved = await b.folder.push();
    expect(moved.ok && moved.value.scan.created).toBe(0);
    expect(idIn(b, "Plan.md")).toBe(plan.id);

    // An editor that held the file saves it back, inside the grace: the
    // binding of that path still names the item.
    const scanned = await a.folder.scan();
    expect(scanned.ok && scanned.value.missing).toBe(1);
    writeFileSync(
      join(a.dir, "Plan.md"),
      held.replace("the plan\n", "saved back\n"),
    );
    const creates = sentCreates(a).length;
    const pushed = await a.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(
      pushed.value.scan.created,
      "a file saved back while its binding lasted was read as a copy",
    ).toBe(0);
    expect(sentCreates(a)).toHaveLength(creates);
    expect(
      sentUpdates(a).map((sent) => sent.id),
      "the saved-back file's edit did not reach the item",
    ).toContain(plan.id);
  });

  it("does not take another folder's file with the same bytes for a moved one", async () => {
    const { a, b } = await onOneMac(
      "same-bytes",
      { query: { types: ["core.note"] } },
      { query: { types: ["core.bookmark"] } },
      {},
    );
    put(a, "Loose.txt", "shared words\n");
    expect((await a.folder.push()).ok).toBe(true);
    const loose = String(sentCreates(a)[0]?.id);
    // Its own item in the other folder, with the same bytes.
    put(b, "Unrelated.txt", "shared words\n");
    expect((await b.folder.push()).ok).toBe(true);
    expect(sentCreates(a)).toHaveLength(2);

    // And a copy of that one it has not scanned: bytes it knows as another item.
    put(b, "Unrelated copy.txt", "shared words\n");

    rmSync(join(a.dir, "Loose.txt"));
    expect((await a.folder.push()).ok).toBe(true);
    await pastTheGrace();
    const swept = await a.folder.push();
    expect(swept.ok, JSON.stringify(swept)).toBe(true);
    if (!swept.ok) return;
    // A text file carries no id line, so its delete waits for the person.
    expect(swept.value.scan.moved_away).toBe(0);
    expect(deletesOf(a.server, loose)).toBe(0);
    expect(await heldIn(a)).toEqual(["Loose.txt"]);
    const trashed = await a.folder.trashHeld(["Loose.txt"]);
    expect(trashed.ok, JSON.stringify(trashed)).toBe(true);
    expect(
      trashed.ok && [trashed.value.trashed, trashed.value.moved],
      "a file with the same bytes that another folder holds as its own item was taken for the deleted one moved",
    ).toEqual([["Loose.txt"], []]);
    expect((await a.folder.push()).ok).toBe(true);
    expect(deletesOf(a.server, loose)).toBe(1);
    expect(existsSync(join(a.dir, "Loose.txt"))).toBe(false);
  });

  it("holds a delete while the registry cannot be read, and an add writes it afresh", async () => {
    const gone = "01a00000-0000-7000-8000-0000000038b1";
    let third: FolderItem | undefined;
    const { a } = await onOneMac(
      "unreadable-registry",
      { query: { types: ["core.note"] } },
      { query: { types: ["core.bookmark"] } },
      {
        "core.note": [
          { item: { id: gone, properties: { title: "Gone", body: "g\n" } } },
        ],
      },
      (server) => {
        third = scriptFolderItem(server, { query: { types: ["core.note"] } });
      },
    );
    expect((await a.folder.pull()).ok).toBe(true);
    writeFileSync(a.registry, "");

    const plain = await a.folder.push();
    expect(
      plain.ok,
      `a registry that cannot be read stopped the folder: ${JSON.stringify(plain)}`,
    ).toBe(true);
    if (!plain.ok) return;
    expect(plain.value.scan.registry).toMatch(/cannot be read/);
    rmSync(join(a.dir, "Gone.md"));
    expect((await a.folder.push()).ok).toBe(true);
    await pastTheGrace();
    const held = await a.folder.push();
    expect(held.ok, JSON.stringify(held)).toBe(true);
    if (!held.ok) return;
    expect(
      deletesOf(a.server, gone),
      "with no other folder to look in, a missing file was trashed, where it may have moved to one",
    ).toBe(0);
    expect(held.value.scan.unsure.map((file) => file.path)).toEqual([
      "Gone.md",
    ]);
    const said = await a.folder.pushText();
    expect(said.ok && said.value).toContain(
      "this directory stands alone, since the folder registry cannot be read",
    );

    // Adding a folder rebuilds the registry before the other folders list themselves.
    const added = await folderHarness("unreadable-registry-c", {
      sharing: { server: a.server, key: KEY },
      folder: third,
      registry: a.registry,
    });
    try {
      const listed = await added.folder.list();
      expect(listed.ok && listed.value.map((entry) => entry.folder)).toEqual([
        added.settings.id,
      ]);
      const swept = await a.folder.push();
      expect(swept.ok, JSON.stringify(swept)).toBe(true);
      if (!swept.ok) return;
      expect(swept.value.scan.registry).toBeNull();
      expect(swept.value.scan.trashed).toEqual([]);
      expect(deletesOf(a.server, gone)).toBe(0);
      expect(await heldIn(a)).toEqual(["Gone.md"]);
      await trashHeldFiles(a, ["Gone.md"]);
      expect(deletesOf(a.server, gone)).toBe(1);
    } finally {
      await added.stop();
    }
  });

  it("writes no file back for a held delete when another device changes its item", async () => {
    const held = {
      id: "01a00000-0000-7000-8000-0000000038c1",
      properties: { title: "Held", body: "h\n" },
    };
    const graced = {
      id: "01a00000-0000-7000-8000-0000000038c2",
      properties: { title: "Graced", body: "g\n" },
    };
    const restored = {
      id: "01a00000-0000-7000-8000-0000000038c3",
      properties: { title: "Restored", body: "r\n" },
    };
    const { a, edges } = await onOneMac(
      "held-no-write",
      { query: { types: ["core.note"] } },
      { query: { types: ["core.bookmark"] } },
      { "core.note": [{ item: held }, { item: graced }, { item: restored }] },
    );
    const changeElsewhere = (...items: Array<typeof held>): void => {
      for (const item of items) {
        edges.events.push(
          copyItemEvent(
            String(edges.events.length + 2),
            "item.updated",
            wireItem({
              ...item,
              version: 2,
              properties: { ...item.properties, body: "their edit\n" },
            }),
          ),
        );
      }
    };
    expect((await a.folder.pull()).ok).toBe(true);

    // The witness: where the move can be told, the same change writes a
    // file deleted inside the grace back (`folder-files/delete-remote-revives`).
    rmSync(join(a.dir, "Restored.md"));
    expect((await a.folder.push()).ok).toBe(true);
    changeElsewhere(restored);
    const told = await a.folder.device().catchUp();
    expect(told.ok && told.value.applied).toBe(1);
    expect((await a.folder.push()).ok).toBe(true);
    expect(read(a, "Restored.md")).toContain("their edit");

    writeFileSync(a.registry, "");
    expect((await a.folder.push()).ok).toBe(true);
    rmSync(join(a.dir, "Held.md"));
    expect((await a.folder.push()).ok).toBe(true);
    await pastTheGrace();
    const holding = await a.folder.push();
    expect(holding.ok, JSON.stringify(holding)).toBe(true);
    if (!holding.ok) return;
    expect(holding.value.scan.unsure.map((file) => file.path)).toEqual([
      "Held.md",
    ]);

    // Inside the grace, the move cannot be told either.
    rmSync(join(a.dir, "Graced.md"));
    expect((await a.folder.push()).ok).toBe(true);
    changeElsewhere(held, graced);
    const heard = await a.folder.device().catchUp();
    expect(heard.ok && heard.value.applied).toBe(2);
    const pulled = await a.folder.push();
    expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
    if (!pulled.ok) return;
    expect(pulled.value.scan.unsure.map((file) => file.path)).toEqual([
      "Held.md",
    ]);
    for (const name of ["Held.md", "Graced.md"]) {
      expect(
        existsSync(join(a.dir, name)),
        `${name}, whose move cannot be told, was written back, so a folder it may have moved to reads it as a copy`,
      ).toBe(false);
    }
    expect(pulled.value.pull?.revived).toBe(0);
    expect(deletesOf(a.server, held.id)).toBe(0);
  });

  it("makes no second item when another device changes a moved file's item inside the grace", async () => {
    const moved = {
      id: "01a00000-0000-7000-8000-0000000043a1",
      properties: { title: "Moved", body: "the person's words\n" },
    };
    const { a, b, door, edges } = await onOneMac(
      "move-changed-elsewhere",
      { query: { types: ["core.note"] } },
      // Its copy holds the note, and its query does not.
      { query: { types: ["core.bookmark"] } },
      { "core.note": [{ item: moved }] },
    );
    expect((await a.folder.pull()).ok).toBe(true);
    renameSync(join(a.dir, "Moved.md"), join(b.dir, "Moved.md"));
    const journaled = await a.folder.push();
    expect(journaled.ok, JSON.stringify(journaled)).toBe(true);
    if (!journaled.ok) return;
    expect(journaled.value.scan.missing).toBe(1);

    edges.logItem(
      "item.updated",
      door.update(moved.id, {
        properties: { notes: "their annotation" },
        version: 1,
      }),
    );
    const heard = await a.folder.device().catchUp();
    expect(heard.ok && heard.value.applied).toBe(1);
    const pulled = await a.folder.push();
    expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
    if (!pulled.ok) return;
    expect(
      existsSync(join(a.dir, "Moved.md")),
      "the folder a file moved out of wrote it back from another device's change, so the moved file reads as a copy where it went",
    ).toBe(false);
    expect(pulled.value.pull?.revived).toBe(0);
    expect(pulled.value.pull?.elsewhere).toBe(1);

    writeFileSync(
      join(b.dir, "Moved.md"),
      read(b, "Moved.md").replace(
        "the person's words\n",
        "the person's words, edited where they went\n",
      ),
    );
    const from = b.server.requests.length;
    const taken = await b.folder.push();
    expect(taken.ok, JSON.stringify(taken)).toBe(true);
    expect(
      createsSince(b.server, from),
      "the moved file became a second item",
    ).toEqual([]);
    expect(idIn(b, "Moved.md")).toBe(moved.id);
    expect(
      door.rows.get(moved.id)?.properties,
      "the item lost the person's edit or the other device's change",
    ).toMatchObject({
      body: "the person's words, edited where they went\n",
      notes: "their annotation",
    });

    // Past the grace, the folder it left finds it moved and trashes nothing,
    // and neither folder makes another item of it.
    await pastTheGrace();
    const swept = await a.folder.push();
    expect(swept.ok, JSON.stringify(swept)).toBe(true);
    if (!swept.ok) return;
    expect(swept.value.scan.moved_away).toBe(1);
    expect(deletesOf(a.server, moved.id)).toBe(0);
    expect((await a.folder.push()).ok).toBe(true);
    expect((await b.folder.push()).ok).toBe(true);
    expect(createsSince(a.server, from)).toEqual([]);
    expect(
      [...door.rows.values()].filter((row) => row.type === "core.note"),
    ).toHaveLength(1);
  });

  it("keeps one item, and every edit made before and after the move, of a bound file moved to another folder", async () => {
    const note = {
      id: "01a00000-0000-7000-8000-0000000043c1",
      properties: { title: "Moved", body: "the person's words\n" },
    };
    const { a, b, door } = await onOneMac(
      "move-keeps-edits",
      { query: { types: ["core.note"] } },
      { query: { types: ["core.bookmark"] } },
      { "core.note": [{ item: note }] },
    );
    expect((await a.folder.pull()).ok).toBe(true);
    // A note at a name that cannot carry an id follows by its identity.
    put(a, "Loose.txt", "loose words\n");
    expect((await a.folder.push()).ok).toBe(true);
    const loose = String(sentCreates(a)[0]?.id);

    // Edited, not yet scanned or sent, and then moved.
    writeFileSync(
      join(a.dir, "Moved.md"),
      read(a, "Moved.md").replace("words\n", "words, edited before the move\n"),
    );
    writeFileSync(join(a.dir, "Loose.txt"), "loose words, edited before\n");
    renameSync(join(a.dir, "Moved.md"), join(b.dir, "Moved.md"));
    renameSync(join(a.dir, "Loose.txt"), join(b.dir, "Loose.txt"));

    const from = b.server.requests.length;
    const taken = await b.folder.push();
    expect(taken.ok, JSON.stringify(taken)).toBe(true);
    expect(
      createsSince(b.server, from),
      "a bound file moved to another folder became a second item",
    ).toEqual([]);
    expect(idIn(b, "Moved.md")).toBe(note.id);
    expect(door.rows.get(note.id)?.properties.body).toBe(
      "the person's words, edited before the move\n",
    );
    expect(door.rows.get(loose)?.properties.body).toBe(
      "loose words, edited before\n",
    );

    // Edited again where it went.
    writeFileSync(
      join(b.dir, "Moved.md"),
      read(b, "Moved.md").replace(
        "before the move",
        "before the move and after",
      ),
    );
    writeFileSync(join(b.dir, "Loose.txt"), "loose words, edited after\n");
    expect((await b.folder.push()).ok).toBe(true);
    expect(door.rows.get(note.id)?.properties.body).toBe(
      "the person's words, edited before the move and after\n",
    );
    expect(door.rows.get(loose)?.properties.body).toBe(
      "loose words, edited after\n",
    );

    // Past the grace the folder it left trashes nothing and makes nothing.
    expect((await a.folder.push()).ok).toBe(true);
    await pastTheGrace();
    const swept = await a.folder.push();
    expect(swept.ok, JSON.stringify(swept)).toBe(true);
    if (!swept.ok) return;
    expect(swept.value.scan.moved_away).toBe(2);
    expect(deletesOf(a.server, note.id)).toBe(0);
    expect(deletesOf(a.server, loose)).toBe(0);
    expect((await b.folder.push()).ok).toBe(true);
    expect(createsSince(a.server, from)).toEqual([]);
    expect(
      [...door.rows.values()].filter((row) => row.type === "core.note"),
    ).toHaveLength(2);
  });

  it("keeps an edit already queued in the folder a bound file left, and makes no item for the move", async () => {
    const note = {
      id: "01a00000-0000-7000-8000-0000000043c2",
      properties: { title: "Queued", body: "the person's words\n" },
    };
    const { a, b, door } = await onOneMac(
      "move-keeps-queued-edit",
      { query: { types: ["core.note"] } },
      { query: { types: ["core.bookmark"] } },
      { "core.note": [{ item: note }] },
    );
    expect((await a.folder.pull()).ok).toBe(true);
    // The scan reads the edit and queues it; nothing sends it before the move.
    writeFileSync(
      join(a.dir, "Queued.md"),
      read(a, "Queued.md").replace("words\n", "words, edited and queued\n"),
    );
    expect((await a.folder.scan()).ok).toBe(true);
    renameSync(join(a.dir, "Queued.md"), join(b.dir, "Queued.md"));

    const from = b.server.requests.length;
    expect((await b.folder.push()).ok).toBe(true);
    expect((await a.folder.push()).ok).toBe(true);
    await pastTheGrace();
    expect((await a.folder.push()).ok).toBe(true);
    expect((await b.folder.push()).ok).toBe(true);
    expect(
      createsSince(b.server, from),
      "a bound file moved to another folder became a second item",
    ).toEqual([]);
    expect(deletesOf(a.server, note.id)).toBe(0);
    expect(
      door.rows.get(note.id)?.properties.body,
      "the edit the folder had queued when the file moved was lost",
    ).toBe("the person's words, edited and queued\n");
    // The edit queued in the folder it left is sent beside the receiving
    // folder's own copy of it, from the same version, so the server keeps
    // the later of the two as a conflicted copy of the item. The move itself
    // makes no item.
    const others = [...door.rows.entries()].filter(
      ([id, row]) => row.type === "core.note" && id !== note.id,
    );
    for (const [, row] of others) {
      expect(row.tags).toEqual(["conflicted-copy"]);
      expect(row.derivedFrom?.target).toBe(note.id);
    }
  });

  it("makes a second item of a new note moved before its id line is written, and keeps its edits", async () => {
    const { a, b } = await onOneMac(
      "move-new-note",
      { query: { types: ["core.note"] } },
      { query: { types: ["core.bookmark"] } },
      {},
    );
    put(a, "Fresh.md", "---\ntitle: Fresh\n---\nfresh words\n");
    expect((await a.folder.scan()).ok).toBe(true);
    expect((await a.folder.device().drain()).ok).toBe(true);
    const original = String(sentCreates(a)[0]?.id);
    expect(
      /marfa_id/.test(read(a, "Fresh.md")),
      "the id line was written before the move, so the file is no longer new",
    ).toBe(false);
    renameSync(join(a.dir, "Fresh.md"), join(b.dir, "Fresh.md"));
    writeFileSync(
      join(b.dir, "Fresh.md"),
      "---\ntitle: Fresh\n---\nfresh words, edited after the move\n",
    );

    const from = b.server.requests.length;
    expect((await b.folder.push()).ok).toBe(true);
    const creates = createsSince(b.server, from);
    expect(
      creates.map((sent) => (sent.properties as { body?: string }).body),
      "the edit was not kept in the item the receiving folder made",
    ).toEqual(["fresh words, edited after the move\n"]);
    expect(creates[0]?.id).not.toBe(original);

    await pastTheGrace();
    expect((await a.folder.push()).ok).toBe(true);
    expect(
      deletesOf(a.server, original),
      "the note the person moved was trashed with its edits",
    ).toBe(0);
    expect(
      createsSince(a.server, 0).map((sent) => sent.id),
      "the moved note did not end as two items",
    ).toEqual([original, creates[0]?.id]);
    expect(readFileSync(join(b.dir, "Fresh.md"), "utf8")).toContain(
      "fresh words, edited after the move\n",
    );
  });

  it("still writes back a file deleted where both folders hold its item when another device changes it", async () => {
    const shared = {
      id: "01a00000-0000-7000-8000-0000000043b1",
      properties: { title: "Shared", body: "both folders' words\n" },
    };
    const { a, b, door, edges } = await onOneMac(
      "two-files-changed-elsewhere",
      { query: { types: ["core.note"] } },
      { query: { types: ["core.note"] } },
      { "core.note": [{ item: shared }] },
    );
    expect((await a.folder.pull()).ok).toBe(true);
    expect((await b.folder.pull()).ok).toBe(true);
    expect(idIn(b, "Shared.md")).toBe(shared.id);
    rmSync(join(a.dir, "Shared.md"));
    const journaled = await a.folder.push();
    expect(journaled.ok && journaled.value.scan.missing).toBe(1);

    edges.logItem(
      "item.updated",
      door.update(shared.id, {
        properties: { notes: "their annotation" },
        version: 1,
      }),
    );
    const heard = await a.folder.device().catchUp();
    expect(heard.ok && heard.value.applied).toBe(1);
    const from = a.server.requests.length;
    const pulled = await a.folder.push();
    expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
    if (!pulled.ok) return;
    // The other folder's file of the item is its own, not this one moved.
    expect(
      pulled.value.pull?.revived,
      "a file deleted where both folders hold its item was not written back from another device's change",
    ).toBe(1);
    expect(read(a, "Shared.md")).toContain("their annotation");
    expect(idIn(a, "Shared.md")).toBe(shared.id);

    await pastTheGrace();
    expect((await a.folder.push()).ok).toBe(true);
    expect((await b.folder.push()).ok).toBe(true);
    expect(deletesOf(a.server, shared.id)).toBe(0);
    expect(createsSince(a.server, from)).toEqual([]);
  });

  it("writes back no file moved to a folder it cannot read when another device changes its item inside the grace", async () => {
    const moved = {
      id: "01a00000-0000-7000-8000-0000000043c1",
      properties: { title: "Moved", body: "the person's words\n" },
    };
    const { a, b, door, edges } = await onOneMac(
      "move-unreadable-changed-elsewhere",
      { query: { types: ["core.note"] } },
      { query: { types: ["core.bookmark"] } },
      { "core.note": [{ item: moved }] },
    );
    expect((await a.folder.pull()).ok).toBe(true);
    renameSync(join(a.dir, "Moved.md"), join(b.dir, "Moved.md"));
    chmodSync(b.dir, 0o000);
    try {
      const journaled = await a.folder.push();
      expect(journaled.ok && journaled.value.scan.missing).toBe(1);
      edges.logItem(
        "item.updated",
        door.update(moved.id, {
          properties: { notes: "their annotation" },
          version: 1,
        }),
      );
      const heard = await a.folder.device().catchUp();
      expect(heard.ok && heard.value.applied).toBe(1);
      const pulled = await a.folder.push();
      expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
      if (!pulled.ok) return;
      expect(
        existsSync(join(a.dir, "Moved.md")),
        "a missing file was written back while the folder it may have moved to could not be read",
      ).toBe(false);
      expect(pulled.value.pull?.revived).toBe(0);
    } finally {
      chmodSync(b.dir, 0o755);
    }

    // Readable again, the folder it went to takes it as the item.
    const from = b.server.requests.length;
    expect((await a.folder.push()).ok).toBe(true);
    expect(existsSync(join(a.dir, "Moved.md"))).toBe(false);
    const taken = await b.folder.push();
    expect(taken.ok, JSON.stringify(taken)).toBe(true);
    expect(createsSince(b.server, from)).toEqual([]);
    expect(idIn(b, "Moved.md")).toBe(moved.id);
    expect(door.rows.get(moved.id)?.properties).toMatchObject({
      body: "the person's words\n",
      notes: "their annotation",
    });
  });

  it("holds files deleted while another folder could not be read, and writes back the items another device changed once the person keeps them", async () => {
    const changed = {
      id: "01a00000-0000-7000-8000-0000000043d1",
      properties: { title: "Changed", body: "the person's words\n" },
    };
    const plain = {
      id: "01a00000-0000-7000-8000-0000000043d2",
      properties: { title: "Plain", body: "p\n" },
    };
    const before = Buffer.from([
      0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 3,
    ]);
    const after = Buffer.from([
      0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 4,
    ]);
    const photo = "01a00000-0000-7000-8000-0000000043d3";
    const { a, b, door, edges } = await onOneMac(
      "delete-unreadable-changed-elsewhere",
      { query: { types: ["core.note", "core.file"] } },
      { query: { types: ["core.bookmark"] } },
      {
        "core.note": [{ item: changed }, { item: plain }],
        "core.file": [
          {
            item: {
              id: photo,
              type: "core.file.image",
              properties: {
                title: "photo.png",
                blob_ref: hashOf(before),
                mime_type: "image/png",
              },
            },
          },
        ],
      },
    );
    scriptBlob(a.server, before);
    scriptBlob(a.server, after);
    expect((await a.folder.pull()).ok).toBe(true);
    const names = ["Changed.md", "Plain.md", "photo.png"];
    for (const name of names) {
      rmSync(join(a.dir, name));
    }
    chmodSync(b.dir, 0o000);
    try {
      const journaled = await a.folder.push();
      expect(journaled.ok && journaled.value.scan.missing).toBe(3);
      edges.logItem(
        "item.updated",
        door.update(changed.id, {
          properties: { notes: "their annotation" },
          version: 1,
        }),
      );
      edges.logItem(
        "item.updated",
        door.update(photo, {
          properties: { blob_ref: hashOf(after) },
          version: 1,
        }),
      );
      const heard = await a.folder.device().catchUp();
      expect(heard.ok && heard.value.applied).toBe(2);
      const pulled = await a.folder.push();
      expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
      if (!pulled.ok) return;
      expect(existsSync(join(a.dir, "Changed.md"))).toBe(false);
      expect(existsSync(join(a.dir, "photo.png"))).toBe(false);

      await pastTheGrace();
      const held = await a.folder.push();
      expect(held.ok, JSON.stringify(held)).toBe(true);
      if (!held.ok) return;
      expect(held.value.scan.unsure.map((file) => file.path).sort()).toEqual(
        names,
      );
    } finally {
      chmodSync(b.dir, 0o755);
    }

    const swept = await a.folder.push();
    expect(swept.ok, JSON.stringify(swept)).toBe(true);
    if (!swept.ok) return;
    expect(swept.value.scan.trashed).toEqual([]);
    expect(swept.value.pull?.revived).toBe(0);
    expect(await heldIn(a)).toEqual(names);
    for (const name of ["Changed.md", "photo.png"]) {
      expect(existsSync(join(a.dir, name))).toBe(false);
    }

    await trashHeldFiles(a, ["Plain.md"]);
    expect(deletesOf(a.server, plain.id)).toBe(1);
    const kept = await a.folder.keepHeld(["Changed.md", "photo.png"], {
      writeBack: true,
    });
    expect(kept.ok, JSON.stringify(kept)).toBe(true);
    expect(kept.ok && kept.value.written_back.sort()).toEqual([
      "Changed.md",
      "photo.png",
    ]);
    for (const id of [changed.id, photo]) {
      expect(
        deletesOf(a.server, id),
        "an item another device changed inside the grace went to the bin",
      ).toBe(0);
    }
    expect(read(a, "Changed.md")).toContain("their annotation");
    expect(idIn(a, "Changed.md")).toBe(changed.id);
    expect(readFileSync(join(a.dir, "photo.png"))).toEqual(after);

    expect((await a.folder.push()).ok).toBe(true);
    expect(deletesOf(a.server, changed.id)).toBe(0);
    expect(deletesOf(a.server, photo)).toBe(0);
    expect(read(a, "Changed.md")).toContain("their annotation");
  });
});
