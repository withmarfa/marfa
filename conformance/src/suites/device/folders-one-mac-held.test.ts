import {
  chmodSync,
  copyFileSync,
  existsSync,
  linkSync,
  mkdirSync,
  realpathSync,
  readFileSync,
  readdirSync,
  renameSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { DatabaseSync } from "node:sqlite";
import { join } from "node:path";
import { describe, it, expect, afterEach, vi } from "vitest";
import {
  answers,
  copyItemEvent,
  wireItem,
  writeAnswers,
} from "../../device/marfa-answers.js";
import { tempFolder } from "../../utils/temp-folder.js";
import {
  KEY,
  acceptUploads,
  folderHarness,
  folderItem,
  hashOf,
  requireBinary,
  scriptBlob,
  scriptFolderItem,
  scriptWrites,
  type FolderHarness,
  type FolderItem,
} from "./harness.js";
import { CliFolder } from "../../device/cli-adapter.js";
import { type FolderDoor } from "../../device/folder-door.js";
import {
  EdgeDoor,
  idIn,
  put,
  read,
  saveAtomically,
  scriptFolderWrites,
  sentCreates,
  sentTitles,
} from "./folders.shared.js";
import {
  archive,
  createsSince,
  deletesOf,
  heldAfterMove,
  heldIn,
  keptHeld,
  trashHeldFiles,
  oneMacKeeping,
} from "./folders-one-mac.shared.js";
import { pastTheGrace } from "../../utils/core-waits.js";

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
  it("writes back a note deleted past the grace whose item another device changed, where the Mac has no other folder", async () => {
    const changed = {
      id: "01a00000-0000-7000-8000-0000000043d4",
      properties: { title: "Changed", body: "the person's words\n" },
    };
    const plain = {
      id: "01a00000-0000-7000-8000-0000000043d5",
      properties: { title: "Plain", body: "p\n" },
    };
    const edges = new EdgeDoor();
    harness = await folderHarness("delete-past-grace-changed-alone", {
      settings: { query: { types: ["core.note"] } },
      items: { "core.note": [{ item: changed }, { item: plain }] },
      events: [edges.stream()],
    });
    const a = harness;
    let door: FolderDoor | undefined;
    scriptFolderWrites(a, {
      edges,
      door: (made) => {
        door = made;
      },
    });
    expect((await a.folder.pull()).ok).toBe(true);
    rmSync(join(a.dir, "Changed.md"));
    rmSync(join(a.dir, "Plain.md"));
    const journaled = await a.folder.scan();
    expect(journaled.ok && journaled.value.missing).toBe(2);
    edges.logItem(
      "item.updated",
      door!.update(changed.id, {
        properties: { notes: "their annotation" },
        version: 1,
      }),
    );
    const heard = await a.folder.device().catchUp();
    expect(heard.ok && heard.value.applied).toBe(1);

    await pastTheGrace();
    const swept = await a.folder.scan();
    expect(swept.ok, JSON.stringify(swept)).toBe(true);
    if (!swept.ok) return;
    // The witness: the note nobody changed is trashed by the same sweep.
    expect(swept.value.trashed).toEqual(["Plain.md"]);
    expect(swept.value.unsure).toEqual([]);
    const pulled = await a.folder.push();
    expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
    if (!pulled.ok) return;
    expect(deletesOf(a.server, plain.id)).toBe(1);
    expect(
      deletesOf(a.server, changed.id),
      "a sweep trashed an item another device changed since its file went",
    ).toBe(0);
    expect(pulled.value.pull?.revived).toBe(1);
    expect(read(a, "Changed.md")).toContain("their annotation");
    expect(idIn(a, "Changed.md")).toBe(changed.id);
  });

  it("refuses a folder inside another, and walks past a folder inside it", async () => {
    harness = await folderHarness("nested-outer", {
      settings: {
        query: { types: ["core.note"] },
        first_placement: { "core.note": "inner/" },
      },
      items: {
        "core.note": [
          {
            item: {
              id: "01a00000-0000-7000-8000-0000000043a1",
              properties: { title: "Placed", body: "from elsewhere\n" },
            },
          },
        ],
      },
    });
    // Before the item doors, whose read would answer for any id.
    const innerRow = scriptFolderItem(harness.server, {
      query: { types: ["core.note"] },
    });
    scriptFolderWrites(harness);
    const inside = (dir: string): CliFolder =>
      new CliFolder(dir, {
        binary: requireBinary(),
        url: harness?.server.url ?? "",
        key: KEY,
        registry: harness?.registry,
      });
    mkdirSync(join(harness.dir, "inner"));
    const refused = await inside(join(harness.dir, "inner")).add(innerRow.id);
    expect(
      refused.ok,
      "a folder was added inside another, so the outer one's walk takes its files too",
    ).toBe(false);
    expect(refused.ok || refused.refusal.raw).toContain(
      "a folder cannot sit inside another",
    );
    expect(
      existsSync(join(harness.dir, "inner", ".marfa", "core.sqlite")),
    ).toBe(false);
    const holding = await inside(join(harness.dir, "..")).add(innerRow.id);
    expect(holding.ok || holding.refusal.raw).toContain(
      "a folder cannot sit inside another",
    );

    mkdirSync(join(harness.dir, "inner", ".marfa"), { recursive: true });
    copyFileSync(
      join(harness.dir, ".marfa", "core.sqlite"),
      join(harness.dir, "inner", ".marfa", "core.sqlite"),
    );
    put(harness, "inner/theirs.md", "---\ntitle: Theirs\n---\nnot ours\n");
    put(harness, "ours.md", "---\ntitle: Ours\n---\nours\n");
    const pushed = await harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(
      sentTitles(harness),
      "the walk went into a folder inside this one",
    ).toEqual(["Ours"]);
    expect(
      existsSync(join(harness.dir, "inner", "Placed.md")),
      "a pull wrote into a folder inside this one",
    ).toBe(false);
    expect(pushed.value.pull?.outside).toBe(1);
    // The witness: with no folder there, the pull writes it.
    rmSync(join(harness.dir, "inner", ".marfa"), { recursive: true });
    expect((await harness.folder.pull()).ok).toBe(true);
    expect(existsSync(join(harness.dir, "inner", "Placed.md"))).toBe(true);
  });

  it("holds a bound file whose directory becomes a folder inside this one, and trashes nothing", async () => {
    harness = await folderHarness("nested-later");
    scriptFolderWrites(harness);
    put(harness, "inner/kept.md", "---\ntitle: Kept\n---\nbound here\n");
    put(harness, "gone.md", "---\ntitle: Gone\n---\ndeleted outright\n");
    expect((await harness.folder.push()).ok).toBe(true);
    const id = (title: string): string =>
      String(
        sentCreates(harness!).find(
          (sent) =>
            (sent.properties as Record<string, unknown>).title === title,
        )?.id,
      );

    mkdirSync(join(harness.dir, "inner", ".marfa"), { recursive: true });
    copyFileSync(
      join(harness.dir, ".marfa", "core.sqlite"),
      join(harness.dir, "inner", ".marfa", "core.sqlite"),
    );
    rmSync(join(harness.dir, "gone.md"));
    const first = await harness.folder.push();
    expect(first.ok, JSON.stringify(first)).toBe(true);
    if (!first.ok) return;
    expect([first.value.scan.unreached, first.value.scan.missing]).toEqual([
      1, 1,
    ]);
    await pastTheGrace();
    const swept = await harness.folder.push();
    expect(swept.ok, JSON.stringify(swept)).toBe(true);
    if (!swept.ok) return;
    // The witness: the file deleted outright in the same pass is trashed.
    expect(swept.value.scan.trashed).toEqual(["gone.md"]);
    expect(deletesOf(harness.server, id("Gone"))).toBe(1);
    expect(
      deletesOf(harness.server, id("Kept")),
      "a file bound under a directory that became a folder was trashed",
    ).toBe(0);
    expect(swept.value.scan.unreached).toBe(1);
  });

  it("admits parent components without skipping a preceding symlink", async () => {
    harness = await folderHarness("parent-components");
    mkdirSync(join(harness.dir, "child"));
    const at = (path: string) =>
      new CliFolder(path, {
        binary: requireBinary(),
        url: harness!.server.url,
        key: KEY,
      });
    // Keep the raw spelling: path.join would erase the component under test.
    const admitted = await at(`${harness.dir}/child/..`).add(
      harness.settings.id,
    );
    expect(admitted.ok, JSON.stringify(admitted)).toBe(true);
    symlinkSync(join(harness.dir, "child"), join(harness.dir, "link"));
    const refused = await at(`${harness.dir}/link/..`).add(harness.settings.id);
    expect(refused.ok, JSON.stringify(refused)).toBe(false);
    expect((await harness.folder.status()).ok).toBe(true);
  });

  it("refuses a folder reached through a symlink and preserves its registry identity", async () => {
    harness = await folderHarness("renamed-folder");
    const root = harness.dir;
    const away = `${root}-renamed`;
    renameSync(root, away);
    symlinkSync(away, root);
    try {
      expect((await harness.folder.push()).ok).toBe(false);
      const listed = await harness.folder.list();
      expect(listed.ok && listed.value.map((entry) => entry.dir)).toEqual([
        root,
      ]);
    } finally {
      rmSync(root);
      renameSync(away, root);
    }
    expect((await harness.folder.pull()).ok).toBe(true);
  });

  it("follows a move by copy and delete, by id and by bytes", async () => {
    const moved = "01a00000-0000-7000-8000-0000000040c1";
    const { a, b } = await onOneMac(
      "copy-and-delete",
      { query: { types: ["core.note"] } },
      { query: { types: ["core.bookmark"] } },
      {
        "core.note": [
          { item: { id: moved, properties: { title: "Moved", body: "m\n" } } },
        ],
      },
    );
    expect((await a.folder.pull()).ok).toBe(true);
    put(a, "Loose.txt", "loose only here\n");
    expect((await a.folder.push()).ok).toBe(true);
    const loose = String(sentCreates(a)[0]?.id);
    for (const name of ["Moved.md", "Loose.txt"]) {
      copyFileSync(join(a.dir, name), join(b.dir, name));
      rmSync(join(a.dir, name));
    }
    expect((await a.folder.push()).ok).toBe(true);
    await pastTheGrace();
    const swept = await a.folder.push();
    expect(swept.ok, JSON.stringify(swept)).toBe(true);
    if (!swept.ok) return;
    expect(
      [moved, loose].map((id) => deletesOf(a.server, id)),
      "a file moved by copy and delete was trashed: its id or its bytes were not looked for",
    ).toEqual([0, 0]);
    const from = b.server.requests.length;
    expect((await b.folder.push()).ok).toBe(true);
    expect(
      createsSince(b.server, from),
      "a file moved by copy and delete became a new item where it went",
    ).toEqual([]);
    expect(idIn(b, "Moved.md")).toBe(moved);
    expect(swept.value.scan.moved_away).toBe(1);
    expect(swept.value.pull?.elsewhere).toBe(2);
    const released = await a.folder.push();
    expect(released.ok, JSON.stringify(released)).toBe(true);
    if (!released.ok) return;
    expect(released.value.scan.moved_away).toBe(1);
    expect([moved, loose].map((id) => deletesOf(a.server, id))).toEqual([0, 0]);
  });

  it("takes a file moved in by copy and delete by the bytes the folder it left bound", async () => {
    const { a, b } = await onOneMac(
      "bytes-follow",
      { query: { types: ["core.note"] } },
      { query: { types: ["core.bookmark"] } },
      {},
    );
    put(a, "Early.txt", "scanned there first\n");
    expect((await a.folder.push()).ok).toBe(true);
    const early = String(sentCreates(a)[0]?.id);
    copyFileSync(join(a.dir, "Early.txt"), join(b.dir, "Early.txt"));
    rmSync(join(a.dir, "Early.txt"));
    const from = b.server.requests.length;
    const taken = await b.folder.push();
    expect(taken.ok, JSON.stringify(taken)).toBe(true);
    expect(
      createsSince(b.server, from),
      "a file moved by copy and delete became a new item where it went",
    ).toEqual([]);
    const placed = b.server.requests
      .slice(from)
      .filter(
        (request) => request.method === "POST" && request.pathname === "/edges",
      )
      .map((request) => JSON.parse(request.body) as Record<string, unknown>);
    expect(placed.map((edge) => [edge.from_id, edge.properties])).toEqual([
      [early, { path: "Early.txt" }],
    ]);
  });

  it("takes a file item at a document name moved to another folder as that item, and trashes one found in no folder", async () => {
    const files = {
      moved: ["01a00000-0000-7000-8000-0000000042a1", "notes.md"],
      copied: ["01a00000-0000-7000-8000-0000000042a2", "copied.markdown"],
      logged: ["01a00000-0000-7000-8000-0000000042a3", "log.txt"],
      gone: ["01a00000-0000-7000-8000-0000000042a4", "gone.md"],
    } as const;
    const bytesOf = (name: string) => Buffer.from(`the bytes of ${name}\n`);
    const { a, b, edges } = await onOneMac(
      "file-item-document-name",
      { query: { types: ["core.file"] } },
      { query: { types: ["core.bookmark"] } },
      {
        "core.file": Object.values(files).map(([id, name]) => ({
          item: {
            id,
            type: "core.file",
            properties: {
              title: name,
              blob_ref: hashOf(bytesOf(name)),
            },
          },
        })),
      },
    );
    for (const [, name] of Object.values(files)) {
      scriptBlob(a.server, bytesOf(name));
    }
    expect((await a.folder.pull()).ok).toBe(true);
    for (const [, name] of Object.values(files)) {
      expect(readFileSync(join(a.dir, name))).toEqual(bytesOf(name));
    }
    renameSync(join(a.dir, files.moved[1]), join(b.dir, files.moved[1]));
    for (const [, name] of [files.copied, files.logged]) {
      copyFileSync(join(a.dir, name), join(b.dir, name));
      rmSync(join(a.dir, name));
    }
    rmSync(join(a.dir, files.gone[1]));

    const from = b.server.requests.length;
    const taken = await b.folder.push();
    expect(taken.ok, JSON.stringify(taken)).toBe(true);
    expect(
      createsSince(b.server, from).map(
        (sent) => (sent.properties as { title?: string }).title,
      ),
      "a file item's file moved to another folder became a new item there",
    ).toEqual([]);
    const placements = edges.placements(b.settings.id);
    for (const [id, name] of [files.moved, files.copied, files.logged]) {
      expect(placements.get(id), `${name} is not its item's file`).toBe(name);
      expect(readFileSync(join(b.dir, name))).toEqual(bytesOf(name));
    }

    expect((await a.folder.push()).ok).toBe(true);
    await pastTheGrace();
    const swept = await a.folder.push();
    expect(swept.ok, JSON.stringify(swept)).toBe(true);
    if (!swept.ok) return;
    expect(
      [files.moved, files.copied, files.logged].map(([id]) =>
        deletesOf(a.server, id),
      ),
      "a file item moved to another folder was read as a delete, and trashed",
    ).toEqual([0, 0, 0]);
    expect(swept.value.scan.moved_away).toBe(3);
    expect(swept.value.scan.trashed).toEqual([files.gone[1]]);
    expect(await heldIn(a)).toEqual([]);
    expect(deletesOf(a.server, files.gone[0])).toBe(1);
  });

  it.each(["leaving", "arriving"])(
    "keeps one item when a file item both folders hold moves between them and the %s folder scans first",
    async (first) => {
      const files = {
        photo: ["01a00000-0000-7000-8000-0000000043a1", "photo.bin"],
        notes: ["01a00000-0000-7000-8000-0000000043a2", "notes.md"],
        skipped: ["01a00000-0000-7000-8000-0000000043a3", "skip.dat"],
        gone: ["01a00000-0000-7000-8000-0000000043a4", "gone.bin"],
      } as const;
      const taken = [files.photo, files.notes];
      const plan = "01a00000-0000-7000-8000-0000000043a5";
      const bytesOf = (name: string) => Buffer.from(`the bytes of ${name}\n`);
      const both = { types: ["core.file", "core.note"] };
      const { a, b, edges } = await onOneMac(
        `both-hold-${first}`,
        { query: both },
        { query: both, ignore: ["*.dat"] },
        {
          "core.file": Object.values(files).map(([id, name]) => ({
            item: {
              id,
              type: "core.file",
              properties: { title: name, blob_ref: hashOf(bytesOf(name)) },
            },
          })),
          "core.note": [
            { item: { id: plan, properties: { title: "Plan", body: "p\n" } } },
          ],
        },
      );
      for (const [, name] of Object.values(files)) {
        scriptBlob(a.server, bytesOf(name));
      }
      acceptUploads(a.server);
      expect((await a.folder.pull()).ok).toBe(true);
      for (const name of ["photo.bin", "notes.md", "Plan.md", "skip.dat"]) {
        renameSync(join(a.dir, name), join(b.dir, name));
      }
      rmSync(join(a.dir, files.gone[1]));

      const leaving = async () => {
        expect((await a.folder.push()).ok).toBe(true);
        await pastTheGrace();
        const swept = await a.folder.push();
        expect(swept.ok, JSON.stringify(swept)).toBe(true);
        if (!swept.ok) return;
        // The other folder holds nothing before its first sync.
        const synced = first === "arriving";
        expect(swept.value.scan.trashed).toEqual(synced ? [] : [files.gone[1]]);
        expect(swept.value.scan.unsure.map((file) => file.path)).toEqual(
          synced ? [files.gone[1]] : [],
        );
        if (first === "arriving") {
          expect(swept.value.scan.moved_away).toBe(4);
          return;
        }
        expect(swept.value.scan.moved_away).toBe(2);
        expect(swept.value.pull?.elsewhere).toBe(3);
        for (const name of ["photo.bin", "notes.md", "Plan.md"]) {
          expect(
            existsSync(join(a.dir, name)),
            `${name} was written again before the other folder took it`,
          ).toBe(false);
        }
        expect(readFileSync(join(a.dir, "skip.dat"))).toEqual(
          bytesOf("skip.dat"),
        );
      };
      const arriving = async () => {
        const pushed = await b.folder.push();
        expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
      };
      if (first === "leaving") {
        await leaving();
        await arriving();
      } else {
        await arriving();
        await leaving();
      }
      const settled = await a.folder.push();
      expect(settled.ok, JSON.stringify(settled)).toBe(true);
      expect((await b.folder.push()).ok).toBe(true);
      // The witness that deletes are sent.
      if (first === "arriving") await trashHeldFiles(a, [files.gone[1]]);
      expect(await heldIn(a)).toEqual([]);

      expect(
        sentCreates(a).map(
          (sent) => (sent.properties as { title?: string }).title,
        ),
        "a file item moved between two folders that both hold it became a new item",
      ).toEqual([]);
      expect(
        [files.photo, files.notes, files.skipped].map(([id]) =>
          deletesOf(a.server, id),
        ),
        "a file item moved between two folders that both hold it was trashed",
      ).toEqual([0, 0, 0]);
      expect(deletesOf(a.server, files.gone[0])).toBe(1);
      expect(deletesOf(a.server, plan)).toBe(0);
      const placements = edges.placements(b.settings.id);
      for (const [id, name] of taken) {
        expect(placements.get(id), `${name} is not its item's file`).toBe(name);
        expect(readFileSync(join(b.dir, name))).toEqual(bytesOf(name));
        expect(readFileSync(join(a.dir, name))).toEqual(bytesOf(name));
      }
      expect(placements.get(plan)).toBe("Plan.md");
      expect(idIn(b, "Plan.md")).toBe(plan);
      expect(idIn(a, "Plan.md")).toBe(plan);
      expect(
        readdirSync(b.dir).filter((name) => name.includes(" (2)")),
        "the item's file was written beside a new item's",
      ).toEqual([]);
    },
  );

  it("gives a fresh id to a moved file whose item the server will not show, and pins one it shows", async () => {
    const shown = "01a00000-0000-7000-8000-0000000039d1";
    const unseen = "01a00000-0000-7000-8000-0000000039d2";
    const note = (id: string, title: string) => ({
      item: { id, properties: { title, body: `${title}\n` } },
    });
    const { a, b } = await onOneMac(
      "moved-unseen",
      { query: { types: ["core.note"] } },
      { query: { types: ["core.bookmark"] } },
      {
        "core.note": [note(shown, "Shown"), note(unseen, "Unseen")],
      },
      (server) => {
        server.copyAnswer("GET", `/items/${unseen}`, answers.itemNotFound());
      },
    );
    expect((await a.folder.pull()).ok).toBe(true);
    for (const name of ["Shown.md", "Unseen.md"]) {
      renameSync(join(a.dir, name), join(b.dir, name));
    }
    const from = b.server.requests.length;
    expect((await b.folder.push()).ok).toBe(true);
    const creates = createsSince(b.server, from);
    expect(
      creates
        .map((sent) => (sent.properties as { title?: string }).title)
        .sort(),
      "a moved file whose item the server will not show kept an id this folder cannot write to",
    ).toEqual(["Unseen"]);
    expect(creates.map((sent) => sent.id)).not.toContain(unseen);
    expect(idIn(b, "Shown.md")).toBe(shown);
    const status = await b.folder.device().status();
    expect(status.ok && status.value.pinned).toContain(shown);
  });

  it("keeps its registry under the home by default", async () => {
    const home = tempFolder("marfa-home-");
    harness = await folderHarness("home-registry", { home });
    const registry =
      process.platform === "darwin"
        ? join(home, "Library", "Application Support", "Marfa", "folders.json")
        : join(home, ".local", "share", "marfa", "folders.json");
    expect(
      existsSync(registry),
      "with no registry named, the folder was not listed in the machine's own",
    ).toBe(true);
    expect(readFileSync(registry, "utf8")).toContain(harness.settings.id);
    expect(existsSync(harness.registry)).toBe(false);
  });

  it("lists a folder again where the registry lost it, a watch included", async () => {
    harness = await folderHarness("listed-again");
    scriptFolderWrites(harness);
    rmSync(harness.registry);
    expect((await harness.folder.push()).ok).toBe(true);
    const pushed = await harness.folder.list();
    expect(pushed.ok && pushed.value.map((entry) => entry.folder)).toEqual([
      harness.settings.id,
    ]);

    const watch = harness.folder.watch();
    try {
      await vi.waitFor(() => {
        expect(watch.stderr).toContain("watching");
      });
      rmSync(harness.registry);
      await vi.waitFor(
        () => {
          expect(
            existsSync(harness?.registry ?? "") &&
              readFileSync(harness?.registry ?? "", "utf8"),
            "a running watch never listed its folder again",
          ).toContain(harness?.settings.id);
        },
        { timeout: 10_000, interval: 500 },
      );
    } finally {
      await watch.stop();
    }
  });

  it("does not trash a file moved to another folder and saved there anew", async () => {
    const kept = "01a00000-0000-7000-8000-0000000040e1";
    const { a, b } = await onOneMac(
      "moved-then-saved",
      { query: { types: ["core.note"] } },
      { query: { types: ["core.bookmark"] } },
      {
        "core.note": [
          { item: { id: kept, properties: { title: "Kept", body: "k\n" } } },
        ],
      },
    );
    expect((await a.folder.pull()).ok).toBe(true);
    renameSync(join(a.dir, "Kept.md"), join(b.dir, "Kept.md"));
    expect((await b.folder.push()).ok).toBe(true);
    saveAtomically(b, "Kept.md", read(b, "Kept.md"));
    expect((await b.folder.push()).ok).toBe(true);

    expect((await a.folder.push()).ok).toBe(true);
    await pastTheGrace();
    const swept = await a.folder.push();
    expect(swept.ok, JSON.stringify(swept)).toBe(true);
    if (!swept.ok) return;
    expect(
      deletesOf(a.server, kept),
      "a file moved to a folder that does not hold its item, and saved there, was read as another folder's own file and its item trashed",
    ).toBe(0);
    expect(swept.value.scan.moved_away).toBe(1);
  });

  it("does not trash an unmatched file moved by copy and delete into a folder that holds its item", async () => {
    const plan = {
      id: "01a00000-0000-7000-8000-0000000041a1",
      properties: { title: "Plan", body: "the plan\n" },
    };
    const { a, b, edges } = await onOneMac(
      "unmatched-copied-across",
      { query: { types: ["core.note"], filter: 'tags contains "a"' } },
      { query: { types: ["core.note"], filter: 'tags contains "b"' } },
      { "core.note": [{ item: plan, tags: ["a"] }] },
    );
    expect((await a.folder.pull()).ok).toBe(true);
    edges.events.push(
      copyItemEvent(
        String(edges.events.length + 2),
        "metadata.changed",
        wireItem(plan),
        { tags: ["b"] },
      ),
    );
    const left = await a.folder.push();
    expect(left.ok && left.value.pull?.unmatched).toBe(1);
    copyFileSync(join(a.dir, "Plan.md"), join(b.dir, "Plan.md"));
    rmSync(join(a.dir, "Plan.md"));
    expect((await b.folder.push()).ok).toBe(true);
    expect(sentCreates(b)).toEqual([]);

    expect((await a.folder.push()).ok).toBe(true);
    await pastTheGrace();
    const swept = await a.folder.push();
    expect(swept.ok, JSON.stringify(swept)).toBe(true);
    if (!swept.ok) return;
    expect(
      deletesOf(a.server, plan.id),
      "a file of an item this folder no longer holds, moved to the folder that does, was read as that folder's own and trashed",
    ).toBe(0);
    expect(swept.value.scan.moved_away).toBe(1);
  });

  it("trashes a deleted note's item where the Mac has no other folder, and says so", async () => {
    const gone = {
      id: "01a00000-0000-7000-8000-000000004603",
      properties: { title: "Gone", body: "deleted for real\n" },
    };
    const alsoGone = {
      id: "01a00000-0000-7000-8000-000000004604",
      properties: { title: "Also gone", body: "deleted too\n" },
    };
    harness = await folderHarness("alone-deleted", {
      settings: { query: { types: ["core.note"] } },
      items: { "core.note": [{ item: gone }, { item: alsoGone }] },
    });
    const a = harness;
    scriptFolderWrites(a);
    expect((await a.folder.pull()).ok).toBe(true);
    rmSync(join(a.dir, "Gone.md"));
    expect((await a.folder.push()).ok).toBe(true);
    await pastTheGrace();
    const swept = await a.folder.push();
    expect(swept.ok, JSON.stringify(swept)).toBe(true);
    expect(swept.ok && swept.value.scan.trashed).toEqual(["Gone.md"]);
    expect(deletesOf(a.server, gone.id)).toBe(1);
    expect(await heldIn(a)).toEqual([]);

    rmSync(join(a.dir, "Also gone.md"));
    expect((await a.folder.push()).ok).toBe(true);
    await pastTheGrace();
    const said = await a.folder.pushText();
    expect(said.ok, JSON.stringify(said)).toBe(true);
    expect(said.ok && said.value).toContain(
      "Also gone.md was found in no directory on this machine, so its item was trashed",
    );
    expect(deletesOf(a.server, alsoGone.id)).toBe(1);
  });

  it("holds a file moved to another folder that lets it go when its item is archived, until the person keeps its item", async () => {
    const plan = {
      id: "01a00000-0000-7000-8000-0000000045a1",
      properties: { title: "Plan", body: "the plan\n" },
    };
    const gone = {
      id: "01a00000-0000-7000-8000-0000000045a2",
      properties: { title: "Gone", body: "deleted for real\n" },
    };
    const { a, b, door, edges } = await onOneMac(
      "moved-then-archived",
      { query: { types: ["core.note"] } },
      {
        query: {
          types: ["core.note"],
          filter: 'tags contains "b"',
          state: ["active"],
        },
      },
      { "core.note": [{ item: plan, tags: ["b"] }, { item: gone }] },
    );
    expect((await a.folder.pull()).ok).toBe(true);
    renameSync(join(a.dir, "Plan.md"), join(b.dir, "Plan.md"));
    rmSync(join(a.dir, "Gone.md"));
    expect((await b.folder.push()).ok).toBe(true);
    expect(idIn(b, "Plan.md")).toBe(plan.id);
    expect(edges.placements(b.settings.id).get(plan.id)).toBe("Plan.md");
    // The source sweeps before its pull can see the archive.
    expect((await a.folder.push()).ok).toBe(true);

    archive(door, edges, plan, ["b"]);
    const dropped = await b.folder.push();
    expect(dropped.ok, JSON.stringify(dropped)).toBe(true);
    expect(dropped.ok && dropped.value.pull?.removed).toBe(1);
    expect(existsSync(join(b.dir, "Plan.md"))).toBe(false);

    await heldAfterMove(a, { id: plan.id, path: "Plan.md" }, gone.id, {
      seen: true,
    });
    await keptHeld(a, { id: plan.id, path: "Plan.md" });
    expect(door.rows.get(plan.id)?.state).toBe("archived");
  });

  it("holds a file moved to another folder whose unmatched files are then removed, until the person keeps its item and writes it back", async () => {
    const plan = {
      id: "01a00000-0000-7000-8000-0000000045b1",
      properties: { title: "Plan", body: "the plan\n" },
    };
    const gone = {
      id: "01a00000-0000-7000-8000-0000000045b2",
      properties: { title: "Gone", body: "deleted for real\n" },
    };
    const { a, b, door } = await onOneMac(
      "moved-then-unmatched-removed",
      { query: { types: ["core.note"] } },
      { query: { types: ["core.note"], filter: 'tags contains "b"' } },
      { "core.note": [{ item: plan }, { item: gone }] },
    );
    expect((await a.folder.pull()).ok).toBe(true);
    renameSync(join(a.dir, "Plan.md"), join(b.dir, "Plan.md"));
    rmSync(join(a.dir, "Gone.md"));
    const kept = await b.folder.push();
    expect(kept.ok && kept.value.pull?.unmatched).toBe(1);
    const removed = await b.folder.removeUnmatched({ yes: true });
    expect(removed.ok, JSON.stringify(removed)).toBe(true);
    expect(existsSync(join(b.dir, "Plan.md"))).toBe(false);

    await heldAfterMove(a, { id: plan.id, path: "Plan.md" }, gone.id);
    expect(existsSync(join(a.dir, "Plan.md"))).toBe(false);
    await keptHeld(a, { id: plan.id, path: "Plan.md" }, true);
    expect(idIn(a, "Plan.md")).toBe(plan.id);
    expect(read(a, "Plan.md")).toContain("the plan\n");
    expect(door.rows.get(plan.id)?.properties.body).toBe("the plan\n");
  });

  it("holds a file moved to another folder that is then removed from the Mac, and trashes a file deleted for real only once the person says so", async () => {
    const plan = {
      id: "01a00000-0000-7000-8000-0000000045c1",
      properties: { title: "Plan", body: "the plan\n" },
    };
    const gone = {
      id: "01a00000-0000-7000-8000-0000000045c2",
      properties: { title: "Gone", body: "deleted for real\n" },
    };
    const { a, b } = await onOneMac(
      "moved-then-folder-removed",
      { query: { types: ["core.note"], filter: 'tags contains "a"' } },
      { query: { types: ["core.note"], filter: 'tags contains "b"' } },
      {
        "core.note": [
          { item: plan, tags: ["a"] },
          { item: gone, tags: ["a"] },
        ],
      },
    );
    expect((await a.folder.pull()).ok).toBe(true);
    renameSync(join(a.dir, "Plan.md"), join(b.dir, "Plan.md"));
    rmSync(join(a.dir, "Gone.md"));
    const kept = await b.folder.push();
    expect(kept.ok && kept.value.pull?.unmatched).toBe(1);
    expect((await a.folder.push()).ok).toBe(true);
    const removed = await b.folder.remove();
    expect(removed.ok, JSON.stringify(removed)).toBe(true);
    expect(idIn(b, "Plan.md")).toBe(plan.id);

    await heldAfterMove(a, { id: plan.id, path: "Plan.md" }, gone.id, {
      seen: true,
      goneHeld: true,
    });
    await keptHeld(a, { id: plan.id, path: "Plan.md" });
    expect(idIn(b, "Plan.md")).toBe(plan.id);
  });

  it("holds a file item moved to another folder that then saves new bytes over it, until the person keeps its item", async () => {
    const photo = "01a00000-0000-7000-8000-0000000045d1";
    const gone = "01a00000-0000-7000-8000-0000000045d2";
    const bytesOf = (name: string) => Buffer.from(`the bytes of ${name}\n`);
    const { a, b, edges } = await onOneMac(
      "moved-then-rewritten",
      { query: { types: ["core.file"] } },
      { query: { types: ["core.file"], filter: 'tags contains "b"' } },
      {
        "core.file": [
          [photo, "photo.bin"],
          [gone, "Gone.md"],
        ].map(([id, name]) => ({
          item: {
            id,
            type: "core.file",
            properties: { title: name, blob_ref: hashOf(bytesOf(name)) },
          },
        })),
      },
    );
    for (const name of ["photo.bin", "Gone.md"]) {
      scriptBlob(a.server, bytesOf(name));
    }
    acceptUploads(a.server);
    expect((await a.folder.pull()).ok).toBe(true);
    renameSync(join(a.dir, "photo.bin"), join(b.dir, "photo.bin"));
    rmSync(join(a.dir, "Gone.md"));
    expect((await b.folder.push()).ok).toBe(true);
    expect(edges.placements(b.settings.id).get(photo)).toBe("photo.bin");
    expect((await a.folder.push()).ok).toBe(true);
    saveAtomically(b, "photo.bin", Buffer.from("edited photo bytes\n"));
    const sent = await b.folder.push();
    expect(sent.ok, JSON.stringify(sent)).toBe(true);
    expect(edges.placements(b.settings.id).get(photo)).toBe("photo.bin");

    await heldAfterMove(a, { id: photo, path: "photo.bin" }, gone, {
      seen: true,
    });
    await keptHeld(a, { id: photo, path: "photo.bin" });
    expect(edges.placements(b.settings.id).get(photo)).toBe("photo.bin");
  });

  it("holds a note moved to another folder by copy and delete when that folder's query comes to hold it, until the person keeps its item", async () => {
    const plan = {
      id: "01a00000-0000-7000-8000-0000000045e1",
      properties: { title: "Plan", body: "the plan\n" },
    };
    const gone = {
      id: "01a00000-0000-7000-8000-0000000045e2",
      properties: { title: "Gone", body: "deleted for real\n" },
    };
    const { a, b, edges } = await onOneMac(
      "copied-then-widened",
      { query: { types: ["core.note"] } },
      { query: { types: ["core.note"], filter: 'tags contains "b"' } },
      { "core.note": [{ item: plan }, { item: gone }] },
    );
    expect((await a.folder.pull()).ok).toBe(true);
    copyFileSync(join(a.dir, "Plan.md"), join(b.dir, "Plan.md"));
    rmSync(join(a.dir, "Plan.md"));
    rmSync(join(a.dir, "Gone.md"));
    const kept = await b.folder.push();
    expect(kept.ok && kept.value.pull?.unmatched).toBe(1);
    b.settings.settings = { query: { types: ["core.note"] } };
    b.settings.version += 1;
    edges.events.push(
      copyItemEvent(
        String(edges.events.length + 2),
        "item.updated",
        folderItem(b.settings),
      ),
    );
    const widened = await b.folder.push();
    expect(widened.ok, JSON.stringify(widened)).toBe(true);
    expect(idIn(b, "Plan.md")).toBe(plan.id);
    expect(idIn(b, "Gone.md")).toBe(gone.id);

    await heldAfterMove(a, { id: plan.id, path: "Plan.md" }, gone.id, {
      goneHeld: true,
    });
    await keptHeld(a, { id: plan.id, path: "Plan.md" });
    expect(idIn(b, "Plan.md")).toBe(plan.id);
  });

  it("holds a file an earlier release took into another folder that then takes it away when its item is archived, until the person keeps its item", async () => {
    const plan = {
      id: "01a00000-0000-7000-8000-0000000045f1",
      properties: { title: "Plan", body: "the plan\n" },
    };
    const gone = {
      id: "01a00000-0000-7000-8000-0000000045f2",
      properties: { title: "Gone", body: "deleted for real\n" },
    };
    const { a, b, door, edges } = await onOneMac(
      "taken-in-then-archived",
      { query: { types: ["core.note"], filter: 'tags contains "a"' } },
      {
        query: {
          types: ["core.note"],
          filter: 'tags contains "b"',
          state: ["active"],
        },
      },
      {
        "core.note": [
          { item: plan, tags: ["a"] },
          { item: gone, tags: ["a"] },
        ],
      },
    );
    expect((await a.folder.push()).ok).toBe(true);
    expect((await b.folder.push()).ok).toBe(true);
    edges.events.push(
      copyItemEvent(
        String(edges.events.length + 2),
        "metadata.changed",
        wireItem(plan),
        { tags: ["b"] },
      ),
    );
    const left = await a.folder.push();
    expect(left.ok && left.value.pull?.unmatched).toBe(1);
    renameSync(join(a.dir, "Plan.md"), join(b.dir, "Plan.md"));
    rmSync(join(a.dir, "Gone.md"));
    expect((await b.folder.push()).ok).toBe(true);
    expect(idIn(b, "Plan.md")).toBe(plan.id);
    const store = new DatabaseSync(join(b.dir, ".marfa", "core.sqlite"));
    try {
      store.exec("UPDATE folder_files SET written_hash = content_hash");
    } finally {
      store.close();
    }

    archive(door, edges, plan, ["b"]);
    const dropped = await b.folder.push();
    expect(dropped.ok, JSON.stringify(dropped)).toBe(true);
    expect(dropped.ok && dropped.value.pull?.removed).toBe(1);
    expect(existsSync(join(b.dir, "Plan.md"))).toBe(false);

    await heldAfterMove(a, { id: plan.id, path: "Plan.md" }, gone.id);
    await keptHeld(a, { id: plan.id, path: "Plan.md" });
    expect(door.rows.get(plan.id)?.state).toBe("archived");
  });

  it("holds a delete where several files in another folder have its bytes", async () => {
    const { a, b } = await onOneMac(
      "bytes-many",
      { query: { types: ["core.note"] } },
      { query: { types: ["core.bookmark"] } },
      {},
    );
    put(a, "Loose.txt", "shared words\n");
    expect((await a.folder.push()).ok).toBe(true);
    const loose = String(sentCreates(a)[0]?.id);
    put(b, "One.txt", "shared words\n");
    put(b, "Two.txt", "shared words\n");
    rmSync(join(a.dir, "Loose.txt"));
    expect((await a.folder.push()).ok).toBe(true);
    await pastTheGrace();
    const held = await a.folder.push();
    expect(held.ok, JSON.stringify(held)).toBe(true);
    if (!held.ok) return;
    expect(
      deletesOf(a.server, loose),
      "a missing file with two same-bytes candidates elsewhere was trashed, where it may be either",
    ).toBe(0);
    expect(held.value.scan.unsure.map((file) => file.path)).toEqual([
      "Loose.txt",
    ]);
  });

  it("holds a missing note copied into two other folders until the person trashes it, and trashes one found in neither", async () => {
    const gone = "01a00000-0000-7000-8000-0000000016f1";
    const copied = "01a00000-0000-7000-8000-0000000016f2";
    let third: FolderItem | undefined;
    const { a, b } = await onOneMac(
      "held-several",
      { query: { types: ["core.note"] } },
      { query: { types: ["core.bookmark"] } },
      {
        "core.note": [
          { item: { id: gone, properties: { title: "Gone", body: "g\n" } } },
          {
            item: { id: copied, properties: { title: "Copied", body: "c\n" } },
          },
        ],
      },
      (server) => {
        third = scriptFolderItem(server, {
          query: { types: ["core.bookmark"] },
        });
      },
    );
    const c = await folderHarness("held-several-c", {
      sharing: { server: a.server, key: KEY },
      folder: third,
      registry: a.registry,
    });
    try {
      expect((await a.folder.pull()).ok).toBe(true);
      for (const to of [b, c]) {
        copyFileSync(join(a.dir, "Copied.md"), join(to.dir, "Copied.md"));
      }
      rmSync(join(a.dir, "Gone.md"));
      rmSync(join(a.dir, "Copied.md"));
      expect((await a.folder.push()).ok).toBe(true);
      await pastTheGrace();
      const swept = await a.folder.push();
      expect(swept.ok, JSON.stringify(swept)).toBe(true);
      if (!swept.ok) return;
      expect([swept.value.scan.trashed, swept.value.scan.moved_away]).toEqual([
        ["Gone.md"],
        0,
      ]);
      const reasons = Object.fromEntries(
        swept.value.scan.unsure.map((file) => [file.path, file.reason]),
      );
      expect(
        reasons["Copied.md"],
        "a note found in two other folders was taken for a move into one of them",
      ).toMatch(/^2 files in other folders carry its id/);
      expect([deletesOf(a.server, gone), deletesOf(a.server, copied)]).toEqual([
        1, 0,
      ]);
      await trashHeldFiles(a, ["Copied.md"]);
      expect([deletesOf(a.server, gone), deletesOf(a.server, copied)]).toEqual([
        1, 1,
      ]);
    } finally {
      await c.stop();
    }
  });

  it("holds a note whose copy in another folder has a new ID and the same name and text", async () => {
    const plan = "01a00000-0000-7000-8000-0000000460a1";
    const { a, b } = await onOneMac(
      "copied-with-a-new-id",
      { query: { types: ["core.note"] } },
      { query: { types: ["core.note"], filter: 'tags contains "b"' } },
      {
        "core.note": [
          { item: { id: plan, properties: { title: "Plan", body: "p\n" } } },
        ],
      },
    );
    expect((await a.folder.pull()).ok).toBe(true);
    const copy = read(a, "Plan.md").replace(/^marfa_id: .*\n/m, "");
    mkdirSync(join(b.dir, "Work"));
    put(b, "Work/Plan.md", copy);
    expect((await b.folder.push()).ok).toBe(true);
    expect(sentCreates(b)).toHaveLength(1);
    rmSync(join(a.dir, "Plan.md"));
    expect((await a.folder.push()).ok).toBe(true);
    await pastTheGrace();
    const swept = await a.folder.push();
    expect(swept.ok, JSON.stringify(swept)).toBe(true);
    if (!swept.ok) return;
    expect(
      deletesOf(a.server, plan),
      "a note was trashed while another folder has its text under its name",
    ).toBe(0);
    expect(await heldIn(a)).toEqual(["Plan.md"]);
    const copied = join(realpathSync(b.dir), "Work", "Plan.md");
    expect(swept.value.scan.unsure[0]?.reason).toContain(copied);
    const said = await a.folder.pushText();
    expect(said.ok, JSON.stringify(said)).toBe(true);
    expect(said.ok && said.value).toContain(
      `Deletion of Plan.md is on hold because ${copied}`,
    );
  });

  it.each([
    ["two levels beneath it", "parent-of"],
    ["attached to a note beneath it", "attached-to"],
  ])(
    "holds a deleted note while an item %s has its file in another folder",
    async (_, type) => {
      const [project, section, leaf] = [1, 2, 3].map(
        (n) => `01a00000-0000-7000-8000-0000000460b${String(n)}`,
      ) as [string, string, string];
      const titled = (id: string, title: string) => ({
        id,
        properties: { title, body: `${title}\n` },
      });
      const { a, b } = await onOneMac(
        `parent-deleted-${type}`,
        { query: { types: ["core.note"], filter: 'tags contains "a"' } },
        { query: { types: ["core.note"], filter: 'tags contains "b"' } },
        {
          "core.note": [
            { item: titled(project, "Project"), tags: ["a"] },
            { item: titled(section, "Section") },
            { item: titled(leaf, "Leaf"), tags: ["b"] },
          ],
        },
        undefined,
        [
          [project, section, "parent-of"] as const,
          type === "parent-of"
            ? ([section, leaf, type] as const)
            : ([leaf, section, type] as const),
        ].map(([from_id, to_id, edge_type], n) => ({
          id: `01a00000-0000-7000-8000-0000000460c${String(n)}`,
          from_id,
          to_id,
          edge_type,
        })),
      );
      expect((await a.folder.pull()).ok).toBe(true);
      expect((await b.folder.pull()).ok).toBe(true);
      expect(existsSync(join(b.dir, "Leaf.md"))).toBe(true);
      rmSync(join(a.dir, "Project.md"));
      expect((await a.folder.push()).ok).toBe(true);
      await pastTheGrace();
      const swept = await a.folder.push();
      expect(swept.ok, JSON.stringify(swept)).toBe(true);
      if (!swept.ok) return;
      expect(
        deletesOf(a.server, project),
        "a delete was sent that takes a note's file out of another folder",
      ).toBe(0);
      expect(await heldIn(a)).toEqual(["Project.md"]);
      expect(swept.value.scan.unsure[0]?.reason).toContain(realpathSync(b.dir));
    },
  );

  it("keeps a missing note undecided while the server does not answer, and trashes it once it does", async () => {
    const gone = "01a00000-0000-7000-8000-0000000460d1";
    const { a } = await onOneMac(
      "deleted-offline",
      { query: { types: ["core.note"] } },
      { query: { types: ["core.bookmark"] } },
      {
        "core.note": [
          { item: { id: gone, properties: { title: "Gone", body: "g\n" } } },
        ],
      },
    );
    expect((await a.folder.pull()).ok).toBe(true);
    rmSync(join(a.dir, "Gone.md"));
    expect((await a.folder.push()).ok).toBe(true);
    await pastTheGrace();
    await a.server.offline();
    try {
      await a.folder.push();
      const scanned = await a.folder.scan();
      expect(scanned.ok, JSON.stringify(scanned)).toBe(true);
      expect(scanned.ok && scanned.value.trashed).toEqual([]);
      const queued = await a.folder.device().queue();
      expect(
        queued.ok && queued.value.map((row) => row.kind),
        "a delete was queued with no server to take it",
      ).toEqual([]);
      expect(await heldIn(a)).toEqual(["Gone.md"]);
    } finally {
      await a.server.online();
    }
    const swept = await a.folder.push();
    expect(swept.ok && swept.value.scan.trashed).toEqual(["Gone.md"]);
    expect(deletesOf(a.server, gone)).toBe(1);
  });

  it("holds a delete whose file another folder holds as its own through a hard link", async () => {
    const plan = "01a00000-0000-7000-8000-0000000016f3";
    const { a, b } = await onOneMac(
      "held-hard-link",
      { query: { types: ["core.note"] } },
      { query: { types: ["core.note"] } },
      {
        "core.note": [
          { item: { id: plan, properties: { title: "Plan", body: "p\n" } } },
        ],
      },
    );
    expect((await a.folder.pull()).ok).toBe(true);
    expect((await b.folder.pull()).ok).toBe(true);
    rmSync(join(b.dir, "Plan.md"));
    linkSync(join(a.dir, "Plan.md"), join(b.dir, "Plan.md"));
    expect((await b.folder.push()).ok).toBe(true);

    rmSync(join(a.dir, "Plan.md"));
    expect((await a.folder.push()).ok).toBe(true);
    await pastTheGrace();
    const swept = await a.folder.push();
    expect(swept.ok, JSON.stringify(swept)).toBe(true);
    if (!swept.ok) return;
    expect(
      swept.value.scan.moved_away,
      "the other folder's own file of the item, a hard link of this one, was taken for this file moved",
    ).toBe(0);
    expect(deletesOf(a.server, plan)).toBe(0);
    expect(await heldIn(a)).toEqual(["Plan.md"]);
    expect(existsSync(join(b.dir, "Plan.md"))).toBe(true);
  });

  it("holds both deletes of two files with the same bytes when another folder has one file with them", async () => {
    const { a, b } = await onOneMac(
      "held-two-sources",
      { query: { types: ["core.note"] } },
      { query: { types: ["core.bookmark"] } },
      {},
    );
    put(a, "One.txt", "twin words\n");
    put(a, "Two.txt", "twin words\n");
    expect((await a.folder.push()).ok).toBe(true);
    const ids = sentCreates(a).map((sent) => String(sent.id));
    expect(ids).toHaveLength(2);
    copyFileSync(join(a.dir, "One.txt"), join(b.dir, "Three.txt"));
    rmSync(join(a.dir, "One.txt"));
    rmSync(join(a.dir, "Two.txt"));
    expect((await a.folder.push()).ok).toBe(true);
    await pastTheGrace();
    const swept = await a.folder.push();
    expect(swept.ok, JSON.stringify(swept)).toBe(true);
    if (!swept.ok) return;
    expect(
      swept.value.scan.moved_away,
      "one file with the bytes two missing files had was taken for a move of one of them",
    ).toBe(0);
    expect(
      swept.value.scan.unsure.map((file) => [file.path, file.reason]),
    ).toEqual(
      ["One.txt", "Two.txt"].map((path) => [
        path,
        expect.stringMatching(/^2 files in this folder have its bytes/),
      ]),
    );
    for (const id of ids) expect(deletesOf(a.server, id)).toBe(0);
    // The witness: the person's trash sends the delete.
    await trashHeldFiles(a, ["One.txt"]);
    expect(ids.map((id) => deletesOf(a.server, id))).toEqual([1, 0]);
    expect(await heldIn(a)).toEqual(["Two.txt"]);
  });

  it("keeps a held delete through a scan that cannot read its directory", async () => {
    const { a, b } = await onOneMac(
      "held-unreadable-pass",
      { query: { types: ["core.note"] } },
      { query: { types: ["core.bookmark"] } },
      {},
    );
    const sub = join(a.dir, "sub");
    mkdirSync(sub);
    put(a, "sub/Gone.txt", "gone words\n");
    put(a, "sub/Stays.txt", "stays\n");
    expect((await a.folder.push()).ok).toBe(true);
    const gone = String(
      sentCreates(a).find((sent) => JSON.stringify(sent).includes("gone words"))
        ?.id,
    );
    // Two files with its bytes, so its delete cannot be told from a move.
    put(b, "One.txt", "gone words\n");
    put(b, "Two.txt", "gone words\n");
    rmSync(join(sub, "Gone.txt"));
    expect((await a.folder.push()).ok).toBe(true);
    await pastTheGrace();
    expect((await a.folder.push()).ok).toBe(true);
    expect(await heldIn(a)).toEqual(["sub/Gone.txt"]);

    chmodSync(sub, 0o000);
    try {
      const sealed = await a.folder.push();
      expect(sealed.ok, JSON.stringify(sealed)).toBe(true);
    } finally {
      chmodSync(sub, 0o755);
    }
    expect(
      await heldIn(a),
      "a scan that could not read the held file's directory ended its hold",
    ).toEqual(["sub/Gone.txt"]);
    expect((await a.folder.push()).ok).toBe(true);
    expect(deletesOf(a.server, gone)).toBe(0);
    await trashHeldFiles(a, ["sub/Gone.txt"]);
    expect(deletesOf(a.server, gone)).toBe(1);
  });

  it("answers moved for a held delete whose path another note's file took once another folder holds its file, and keeps that note's file", async () => {
    const gone = "01a00000-0000-7000-8000-0000000016f4";
    const { a, b } = await onOneMac(
      "held-trash-rebound",
      { query: { types: ["core.note"] } },
      { query: { types: ["core.bookmark"] } },
      {
        "core.note": [
          { item: { id: gone, properties: { title: "Gone", body: "g\n" } } },
        ],
      },
    );
    expect((await a.folder.pull()).ok).toBe(true);
    const saved = readFileSync(join(a.dir, "Gone.md"));
    // A copy with no ID line, so its delete cannot be told from a move.
    put(b, "Gone.md", "g\n");
    rmSync(join(a.dir, "Gone.md"));
    expect((await a.folder.push()).ok).toBe(true);
    await pastTheGrace();
    expect((await a.folder.push()).ok).toBe(true);
    expect(await heldIn(a)).toEqual(["Gone.md"]);

    put(a, "Other.md", "other words\n");
    expect((await a.folder.push()).ok).toBe(true);
    const other = String(sentCreates(a)[0]?.id);
    renameSync(join(a.dir, "Other.md"), join(a.dir, "Gone.md"));
    const rebound = await a.folder.push();
    expect(rebound.ok, JSON.stringify(rebound)).toBe(true);
    expect(
      rebound.ok && rebound.value.pull?.written,
      "a pull wrote a held file's item again once another file took its path",
    ).toBe(0);
    writeFileSync(join(b.dir, "Recovered.md"), saved);

    const settled = await a.folder.trashHeld(["Gone.md"]);
    expect(settled.ok, JSON.stringify(settled)).toBe(true);
    if (!settled.ok) return;
    expect([settled.value.moved, settled.value.trashed]).toEqual([
      ["Gone.md"],
      [],
    ]);
    expect(await heldIn(a)).toEqual([]);
    expect((await a.folder.push()).ok).toBe(true);
    expect([deletesOf(a.server, gone), deletesOf(a.server, other)]).toEqual([
      0, 0,
    ]);
    const status = await a.folder.status();
    expect(status.ok, JSON.stringify(status)).toBe(true);
    expect(
      status.ok &&
        status.value.files
          .filter((file) => file.path === "Gone.md")
          .map((file) => file.item_id),
      "trashing the held file let go of the other note's file at its path",
    ).toEqual([other]);
    expect(readFileSync(join(a.dir, "Gone.md"), "utf8")).toContain(
      "other words",
    );
  });

  it("follows identical files moved by identity, and makes identical copies new items", async () => {
    const { a, b } = await onOneMac(
      "identical-files",
      { query: { types: ["core.note"] } },
      { query: { types: ["core.bookmark"] } },
      {},
    );
    for (const name of ["One.txt", "Two.txt"]) put(a, name, "twins\n");
    for (const name of ["Three.txt", "Four.txt"]) put(a, name, "copies\n");
    expect((await a.folder.push()).ok).toBe(true);
    for (const name of ["One.txt", "Two.txt"]) {
      renameSync(join(a.dir, name), join(b.dir, name));
    }
    for (const name of ["Three.txt", "Four.txt"]) {
      copyFileSync(join(a.dir, name), join(b.dir, name));
      rmSync(join(a.dir, name));
    }
    const from = b.server.requests.length;
    expect((await b.folder.push()).ok).toBe(true);
    expect(
      createsSince(b.server, from)
        .map((sent) => (sent.properties as { title?: string }).title)
        .sort(),
      "identical files moved kept their items by identity, and identical copies, which bytes cannot tell apart, became new items",
    ).toEqual(["Four", "Three"]);
  });

  it("holds a file item deleted where both folders hold it, and trashes it once the person says so", async () => {
    const bytes = Buffer.from([
      0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 2,
    ]);
    const photo = "01a00000-0000-7000-8000-0000000041b1";
    const { a, b } = await onOneMac(
      "file-item-both",
      { query: { types: ["core.note", "core.file"] } },
      { query: { types: ["core.file"] } },
      {
        "core.file": [
          {
            item: {
              id: photo,
              type: "core.file.image",
              properties: {
                title: "photo.png",
                blob_ref: hashOf(bytes),
                mime_type: "image/png",
              },
            },
          },
        ],
      },
    );
    scriptBlob(a.server, bytes);
    expect((await a.folder.pull()).ok).toBe(true);
    expect((await b.folder.pull()).ok).toBe(true);
    expect(existsSync(join(b.dir, "photo.png"))).toBe(true);

    rmSync(join(a.dir, "photo.png"));
    expect((await a.folder.push()).ok).toBe(true);
    await pastTheGrace();
    const swept = await a.folder.push();
    expect(swept.ok, JSON.stringify(swept)).toBe(true);
    if (!swept.ok) return;
    expect(swept.value.scan.moved_away).toBe(0);
    expect(deletesOf(a.server, photo)).toBe(0);
    expect(await heldIn(a)).toEqual(["photo.png"]);
    const trashed = await a.folder.trashHeld(["photo.png"]);
    expect(trashed.ok, JSON.stringify(trashed)).toBe(true);
    expect(
      trashed.ok && [trashed.value.trashed, trashed.value.moved],
      "the other folder's own file of an item both hold was taken for this one moved, by its bytes",
    ).toEqual([["photo.png"], []]);
    expect((await a.folder.push()).ok).toBe(true);
    expect(deletesOf(a.server, photo)).toBe(1);
  });

  it("restores a note another folder has only where its lists leave it out, and leaves one that folder could take", async () => {
    const { a, b } = await onOneMac(
      "restore-ignored",
      {
        query: { types: ["core.note"] },
        removal_threshold: { files: 2, fraction: 0.25 },
      },
      { query: { types: ["core.bookmark"] }, ignore: ["Backup/"] },
      {
        "core.note": [0, 1, 2, 3, 4, 5].map((n) => ({
          item: {
            id: `01a00000-0000-7000-8000-0000000041d${String(n)}`,
            properties: { title: `Note ${String(n)}`, body: "n\n" },
          },
        })),
      },
    );
    expect((await a.folder.pull()).ok).toBe(true);
    mkdirSync(join(b.dir, "Backup"));
    const left = ["Note 0.md", "Note 1.md", "Note 2.md"];
    for (const name of left)
      renameSync(join(a.dir, name), join(b.dir, "Backup", name));
    renameSync(join(a.dir, "Note 3.md"), join(b.dir, "Note 3.md"));
    expect(await a.folder.scan()).toMatchObject({ value: { paused: 4 } });

    const restored = await a.folder.restore();
    expect(restored).toMatchObject({
      ok: true,
      value: { put_back: 3, unsure: [], moved: [{ path: "Note 3.md" }] },
    });
    expect(restored.ok && restored.value.moved[0]!.reason).toContain(
      realpathSync(b.dir),
    );
    for (const name of left) expect(existsSync(join(a.dir, name))).toBe(true);
    expect(existsSync(join(a.dir, "Note 3.md"))).toBe(false);

    // The witness: once the other folder has the file, a pull writes it here too.
    expect((await b.folder.push()).ok).toBe(true);
    expect((await a.folder.push()).ok).toBe(true);
    expect(existsSync(join(a.dir, "Note 3.md"))).toBe(true);
    expect(sentCreates(a)).toEqual([]);
  });

  it("takes a copy into a folder that holds the item and has no file of it as the item's file", async () => {
    const shared = "01a00000-0000-7000-8000-0000000041c1";
    const { a, b } = await onOneMac(
      "copy-into-holder",
      { query: { types: ["core.note"] } },
      { query: { types: ["core.note"] } },
      {
        "core.note": [
          {
            item: { id: shared, properties: { title: "Shared", body: "s\n" } },
          },
        ],
      },
    );
    expect((await a.folder.pull()).ok).toBe(true);
    copyFileSync(join(a.dir, "Shared.md"), join(b.dir, "Filed here.md"));
    const from = b.server.requests.length;
    expect((await b.folder.push()).ok).toBe(true);
    expect(
      createsSince(b.server, from),
      "a copy into a folder that holds its item, where that folder has no file of it, became a new item",
    ).toEqual([]);
    expect(idIn(b, "Filed here.md")).toBe(shared);
  });

  it.each(["its state", "a tag"])(
    "keeps a file in the folder an item left by a tag when the folder that wrote its own file drops the item by %s, and sends no delete",
    async (dropped) => {
      const plan = {
        id: "01a00000-0000-7000-8000-00000000035a",
        properties: { title: "Plan", body: "the plan\n" },
      };
      const gone = {
        id: "01a00000-0000-7000-8000-00000000035b",
        properties: { title: "Gone", body: "deleted for real\n" },
      };
      const byState = dropped === "its state";
      const { a, b, door, edges } = await onOneMac(
        `archived-elsewhere-${byState ? "state" : "tag"}`,
        {
          query: {
            types: ["core.note"],
            filter: 'tags contains "a"',
            state: ["active", "archived"],
          },
        },
        {
          query: {
            types: ["core.note"],
            filter: 'tags contains "b"',
            state: ["active"],
          },
        },
        {
          "core.note": [
            { item: plan, tags: ["a"] },
            { item: gone, tags: ["a"] },
          ],
        },
      );
      expect((await a.folder.push()).ok).toBe(true);
      expect((await b.folder.push()).ok).toBe(true);

      edges.events.push(
        copyItemEvent(
          String(edges.events.length + 2),
          "metadata.changed",
          wireItem(plan),
          { tags: ["b"] },
        ),
      );
      const left = await a.folder.push();
      expect(left.ok && left.value.pull?.unmatched).toBe(1);
      const wrote = await b.folder.push();
      expect(wrote.ok && wrote.value.pull?.written).toBe(1);
      expect(idIn(b, "Plan.md")).toBe(plan.id);

      if (byState) {
        door.transition(plan.id, "archived");
        edges.events.push(
          copyItemEvent(
            String(edges.events.length + 2),
            "item.updated",
            wireItem({ ...plan, version: 2, state: "archived" }),
            { tags: ["b"] },
          ),
        );
      } else {
        edges.events.push(
          copyItemEvent(
            String(edges.events.length + 2),
            "metadata.changed",
            wireItem(plan),
            { tags: [] },
          ),
        );
      }
      const caught = await b.folder.push();
      expect(caught.ok, JSON.stringify(caught)).toBe(true);
      if (!caught.ok) return;
      expect([
        caught.value.pull?.removed,
        caught.value.pull?.unmatched,
      ]).toEqual(byState ? [1, 0] : [0, 1]);

      // Gone.md is the witness: the same deletion sweep holds it while another folder is on the Mac.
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
        read(a, "Plan.md"),
        "the folder the item left lost or changed its file",
      ).toContain("the plan\n");
      expect(idIn(a, "Plan.md")).toBe(plan.id);
      expect(door.rows.get(plan.id)?.state).toBe(
        byState ? "archived" : undefined,
      );
      expect(door.rows.get(plan.id)?.properties.body).toBe("the plan\n");
    },
  );

  it("writes the server's bytes, and leaves an edit the folder an item left has not read in its file, when another folder comes to hold the item", async () => {
    const plan = {
      id: "01a00000-0000-7000-8000-0000000041d1",
      properties: { title: "Plan", body: "the plan\n" },
    };
    const brief = {
      id: "01a00000-0000-7000-8000-0000000041d3",
      properties: { title: "Brief", body: "the brief\n" },
    };
    const picture = Buffer.from("a picture fetched in the brief's pull\n");
    const image = {
      id: "01a00000-0000-7000-8000-0000000041d4",
      type: "core.file.image",
      created_at: "2026-09-19T00:00:00.000Z",
      properties: {
        title: "picture.png",
        blob_ref: hashOf(picture),
        mime_type: "image/png",
      },
    };
    const { a, b, edges } = await onOneMac(
      "unsent-edit-elsewhere",
      { query: { types: ["core.note"], filter: 'tags contains "a"' } },
      {
        query: {
          types: ["core.note", "core.file"],
          filter: 'tags contains "b"',
        },
      },
      {
        "core.note": [
          { item: plan, tags: ["a"] },
          { item: brief, tags: ["a"] },
        ],
        "core.file": [{ item: image }],
      },
      (server) => {
        const hex = hashOf(picture).slice("sha256:".length);
        server.copyAnswer(
          "GET",
          `/blobs/${hashOf(picture)}/url`,
          writeAnswers.link(`${server.url}/links/${hex}`),
        );
        server.copyAnswer("GET", `/links/${hex}`, () => {
          const path = join(harness!.dir, "Brief.md");
          writeFileSync(
            path,
            readFileSync(path, "utf8").replace(
              "the brief\n",
              "edited mid-pull\n",
            ),
          );
          return { kind: "bytes", status: 200, body: picture };
        });
      },
    );
    expect((await a.folder.pull()).ok).toBe(true);
    edges.events.push(
      copyItemEvent(
        String(edges.events.length + 2),
        "metadata.changed",
        wireItem(plan),
        { tags: ["b"] },
      ),
    );
    expect((await a.folder.push()).ok).toBe(true);
    writeFileSync(
      join(a.dir, "Plan.md"),
      read(a, "Plan.md").replace("the plan\n", "edited, not yet read\n"),
    );
    const wrote = await b.folder.push();
    expect(wrote.ok, JSON.stringify(wrote)).toBe(true);
    if (!wrote.ok) return;
    expect(wrote.value.pull?.written).toBe(1);
    expect(idIn(b, "Plan.md")).toBe(plan.id);
    expect(
      read(b, "Plan.md"),
      "the receiving folder copied an edit the other folder had not read",
    ).not.toContain("edited, not yet read\n");
    expect(read(b, "Plan.md")).toContain("the plan\n");
    expect(read(a, "Plan.md")).toContain("edited, not yet read\n");

    for (const item of [brief, image]) {
      edges.events.push(
        copyItemEvent(
          String(edges.events.length + 2),
          "metadata.changed",
          wireItem(item),
          { tags: ["b"] },
        ),
      );
    }
    expect((await a.folder.push()).ok).toBe(true);
    expect(read(a, "Brief.md")).toContain("the brief\n");
    const racing = await b.folder.push();
    expect(racing.ok, JSON.stringify(racing)).toBe(true);
    if (!racing.ok) return;
    expect(
      existsSync(join(b.dir, "picture.png")),
      "the picture was not fetched, so nothing edited the brief mid-pull",
    ).toBe(true);
    expect(racing.value.pull?.written).toBe(2);
    expect(read(a, "Brief.md")).toContain("edited mid-pull\n");
    expect(
      read(b, "Brief.md"),
      "the receiving folder copied an edit made in the other folder during its pull",
    ).not.toContain("edited mid-pull\n");
    expect(read(b, "Brief.md")).toContain("the brief\n");
  });

  it("sends an edit queued in the folder an item left, and keeps it on disk, when the folder holding the item writes its own file", async () => {
    const plan = {
      id: "01a00000-0000-7000-8000-00000000035c",
      properties: { title: "Plan", body: "the plan\n" },
    };
    const { a, b, door, edges } = await onOneMac(
      "queued-edit-kept",
      { query: { types: ["core.note"], filter: 'tags contains "a"' } },
      { query: { types: ["core.note"], filter: 'tags contains "b"' } },
      { "core.note": [{ item: plan, tags: ["a"] }] },
    );
    expect((await a.folder.push()).ok).toBe(true);
    expect((await b.folder.push()).ok).toBe(true);
    edges.events.push(
      copyItemEvent(
        String(edges.events.length + 2),
        "metadata.changed",
        wireItem(plan),
        { tags: ["b"] },
      ),
    );
    expect((await a.folder.device().catchUp()).ok).toBe(true);
    const left = await a.folder.pull();
    expect(left.ok && left.value.unmatched, JSON.stringify(left)).toBe(1);

    writeFileSync(
      join(a.dir, "Plan.md"),
      read(a, "Plan.md").replace("the plan\n", "the plan, edited\n"),
    );
    const queued = await a.folder.scan();
    expect(queued.ok && queued.value.updated, JSON.stringify(queued)).toBe(1);
    edges.events.push(
      copyItemEvent(
        String(edges.events.length + 2),
        "metadata.changed",
        wireItem(plan),
        { tags: ["b", "later"] },
      ),
    );
    expect((await a.folder.device().catchUp()).ok).toBe(true);
    const rewrote = await a.folder.pull();
    expect(rewrote.ok, JSON.stringify(rewrote)).toBe(true);
    expect(read(a, "Plan.md")).toContain("the plan, edited\n");
    expect(read(a, "Plan.md")).toContain("later");

    const wrote = await b.folder.push();
    expect(wrote.ok && wrote.value.pull?.written).toBe(1);
    expect(idIn(b, "Plan.md")).toBe(plan.id);
    expect(
      read(a, "Plan.md"),
      "the file holding the queued edit left its folder",
    ).toContain("the plan, edited\n");

    const sent = await a.folder.push();
    expect(sent.ok, JSON.stringify(sent)).toBe(true);
    expect(door.rows.get(plan.id)?.properties.body).toBe("the plan, edited\n");
    expect(read(a, "Plan.md")).toContain("the plan, edited\n");
    expect((await b.folder.push()).ok).toBe(true);
    expect(read(b, "Plan.md")).toContain("the plan, edited\n");
    expect(read(a, "Plan.md")).toContain("the plan, edited\n");
  });

  it("moves no file out of a paused directory when another folder comes to hold its item", async () => {
    const plan = {
      id: "01a00000-0000-7000-8000-00000000035d",
      properties: { title: "Plan", body: "the plan\n" },
    };
    const { a, b, edges } = await onOneMac(
      "paused-source",
      { query: { types: ["core.note"], filter: 'tags contains "a"' } },
      { query: { types: ["core.note"], filter: 'tags contains "b"' } },
      { "core.note": [{ item: plan, tags: ["a"] }] },
    );
    expect((await a.folder.push()).ok).toBe(true);
    expect((await b.folder.push()).ok).toBe(true);
    edges.events.push(
      copyItemEvent(
        String(edges.events.length + 2),
        "metadata.changed",
        wireItem(plan),
        { tags: ["b"] },
      ),
    );
    const left = await a.folder.push();
    expect(left.ok && left.value.pull?.unmatched).toBe(1);
    const held = read(a, "Plan.md");
    const paused = await a.folder.pause();
    expect(paused.ok && paused.value.paused).toBe(true);

    expect((await b.folder.device().catchUp()).ok).toBe(true);
    const pulled = await b.folder.pull();
    expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
    if (!pulled.ok) return;
    expect(pulled.value.written).toBe(1);
    expect(idIn(b, "Plan.md")).toBe(plan.id);
    expect(
      read(a, "Plan.md"),
      "a file was moved or changed in a paused directory",
    ).toBe(held);
    expect(readdirSync(a.dir).filter((name) => name.endsWith(".md"))).toEqual([
      "Plan.md",
    ]);
  });

  it("refuses to remove a folder with a blocked write", async () => {
    harness = await folderHarness("remove-blocked");
    scriptWrites(harness.server, { create: [answers.unauthorized()] });
    put(harness, "note.md", "---\ntitle: Note\n---\nblocked\n");
    expect((await harness.folder.scan()).ok).toBe(true);
    await harness.folder.device().drain();
    const queued = await harness.folder.device().queue();
    expect(
      queued.ok && queued.value.map((row) => row.verdict),
      "the write was not blocked, so nothing here is about a blocked write",
    ).toContain("blocked");
    const refused = await harness.folder.remove();
    expect(
      refused.ok,
      "a folder was removed with a blocked write, which is lost with it",
    ).toBe(false);
    expect(existsSync(join(harness.dir, ".marfa"))).toBe(true);
  });

  it("lists a folder under the folder it follows now, once, and drops one whose state was removed", async () => {
    harness = await folderHarness("registry-entries");
    const other = scriptFolderItem(harness.server, {
      query: { types: ["core.note"] },
    });
    rmSync(join(harness.dir, ".marfa"), { recursive: true, force: true });
    const again = await harness.folder.add(other.id);
    expect(again.ok, JSON.stringify(again)).toBe(true);
    const listed = await harness.folder.list();
    expect(
      listed.ok && listed.value.map((entry) => entry.folder),
      "the registry kept the folder the directory followed before",
    ).toEqual([other.id]);

    const written = JSON.parse(readFileSync(harness.registry, "utf8")) as {
      folders: Array<{ dir: string; folder: string }>;
    };
    const [entry] = written.folders;
    if (entry === undefined) throw new Error("the registry lists nothing");
    written.folders.push(entry, { dir: harness.dir, folder: entry.folder });
    writeFileSync(harness.registry, JSON.stringify(written));
    const once = await harness.folder.list();
    expect(once.ok && once.value.length, "an entry was listed twice").toBe(1);

    rmSync(join(harness.dir, ".marfa"), { recursive: true, force: true });
    const dropped = await harness.folder.list();
    expect(
      dropped.ok && dropped.value,
      "a directory whose state was removed is still listed as a folder",
    ).toEqual([]);
  });

  it("holds a delete when the registry it was listed in is gone, lists itself again, and finds the file moved when the person settles it", async () => {
    const moved = "01a00000-0000-7000-8000-0000000041e1";
    const { a, b } = await onOneMac(
      "registry-lost",
      { query: { types: ["core.note"] } },
      { query: { types: ["core.bookmark"] } },
      {
        "core.note": [
          { item: { id: moved, properties: { title: "Moved", body: "m\n" } } },
        ],
      },
    );
    expect((await a.folder.pull()).ok).toBe(true);
    renameSync(join(a.dir, "Moved.md"), join(b.dir, "Moved.md"));
    expect((await a.folder.push()).ok).toBe(true);
    await pastTheGrace();
    rmSync(a.registry);

    const held = await a.folder.push();
    expect(held.ok, JSON.stringify(held)).toBe(true);
    if (!held.ok) return;
    expect(
      deletesOf(a.server, moved),
      "with its registry gone, the folder took the missing file for deleted, where it moved to a folder the registry had listed",
    ).toBe(0);
    expect(held.value.scan.unsure.map((file) => file.path)).toEqual([
      "Moved.md",
    ]);
    expect(held.value.scan.registry).toMatch(/was gone/);
    const listed = await a.folder.list();
    expect(listed.ok && listed.value.map((entry) => entry.folder)).toEqual([
      a.settings.id,
    ]);

    expect((await a.folder.push()).ok).toBe(true);
    expect(await heldIn(a)).toEqual(["Moved.md"]);
    const settled = await a.folder.trashHeld(["Moved.md"]);
    expect(settled.ok, JSON.stringify(settled)).toBe(true);
    expect(settled.ok && [settled.value.moved, settled.value.trashed]).toEqual([
      ["Moved.md"],
      [],
    ]);
    expect((await a.folder.push()).ok).toBe(true);
    expect(deletesOf(a.server, moved)).toBe(0);
    expect(await heldIn(a)).toEqual([]);
  });

  it("holds a delete while a listed folder is missing, and finds the file moved there when the person settles it once the folder lists itself again", async () => {
    const moved = "01a00000-0000-7000-8000-0000000041f1";
    const { a, b } = await onOneMac(
      "folder-renamed",
      { query: { types: ["core.note"] } },
      { query: { types: ["core.bookmark"] } },
      {
        "core.note": [
          { item: { id: moved, properties: { title: "Moved", body: "m\n" } } },
        ],
      },
    );
    expect((await a.folder.pull()).ok).toBe(true);
    const renamed = `${realpathSync(b.dir)}-renamed`;
    renameSync(b.dir, renamed);
    renameSync(join(a.dir, "Moved.md"), join(renamed, "Moved.md"));
    expect((await a.folder.push()).ok).toBe(true);
    await pastTheGrace();
    const held = await a.folder.push();
    expect(held.ok, JSON.stringify(held)).toBe(true);
    if (!held.ok) return;
    expect(
      deletesOf(a.server, moved),
      "a file moved into a folder renamed on disk was trashed, the folder's old entry read as gone",
    ).toBe(0);
    expect(held.value.scan.unsure.map((file) => file.path)).toEqual([
      "Moved.md",
    ]);
    const listed = await a.folder.list();
    expect(listed.ok && listed.value.length).toBe(2);

    const there = new CliFolder(renamed, {
      binary: requireBinary(),
      url: a.server.url,
      key: KEY,
      registry: a.registry,
    });
    expect((await there.push()).ok).toBe(true);
    const relisted = await a.folder.list();
    expect(
      relisted.ok && relisted.value.map((entry) => entry.dir).sort(),
    ).toEqual([realpathSync(a.dir), renamed].sort());
    expect(await heldIn(a)).toEqual(["Moved.md"]);
    const settled = await a.folder.trashHeld(["Moved.md"]);
    expect(settled.ok, JSON.stringify(settled)).toBe(true);
    expect(settled.ok && [settled.value.moved, settled.value.trashed]).toEqual([
      ["Moved.md"],
      [],
    ]);
    expect((await a.folder.push()).ok).toBe(true);
    expect(deletesOf(a.server, moved)).toBe(0);
  });
});
