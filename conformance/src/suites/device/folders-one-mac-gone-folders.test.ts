import {
  chmodSync,
  cpSync,
  existsSync,
  mkdirSync,
  realpathSync,
  readFileSync,
  renameSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { basename, dirname, join } from "node:path";
import { describe, it, expect, afterEach } from "vitest";
import { tempFolder } from "../../utils/temp-folder.js";
import {
  KEY,
  folderHarness,
  hashOf,
  requireBinary,
  scriptBlob,
  scriptFolderItem,
  type FolderHarness,
  type FolderItem,
} from "./harness.js";
import { CliFolder } from "../../device/cli-adapter.js";
import { type FolderDoor } from "../../device/folder-door.js";
import { ScriptedServer } from "../../device/scripted-server.js";
import {
  EdgeDoor,
  idIn,
  lastReport,
  put,
  read,
  scriptFolderWrites,
  sentTitles,
  sentUpdates,
} from "./folders.shared.js";
import { openBindingFolder } from "./binding-folders.shared.js";
import {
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
  function registryEntries(
    registry: string,
  ): Array<{ dir: string; folder: string; root?: string }> {
    return (
      JSON.parse(readFileSync(registry, "utf8")) as {
        folders: Array<{ dir: string; folder: string; root?: string }>;
      }
    ).folders;
  }

  /** Moves a folder's directory aside and puts an empty one in its place. */
  function replaceWithEmpty(h: FolderHarness): string {
    const away = `${realpathSync(h.dir)}-away`;
    renameSync(h.dir, away);
    mkdirSync(h.dir);
    return away;
  }

  /** Stands an empty directory where the second folder was added, then
   *  reads or writes the registry at `site` and checks the folder stays
   *  listed. */
  async function emptyStandsInPlace(
    site: "list" | "add" | "pass",
  ): Promise<void> {
    const moved = "01a00000-0000-7000-8000-0000000043a1";
    let more: FolderItem | undefined;
    const { a, b } = await onOneMac(
      `root-replaced-${site}`,
      { query: { types: ["core.note"] } },
      { query: { types: ["core.bookmark"] } },
      {
        "core.note": [
          {
            item: { id: moved, properties: { title: "Moved", body: "m\n" } },
          },
        ],
      },
      (server) => {
        more = scriptFolderItem(server, {
          query: { types: ["core.event"] },
        });
      },
    );
    expect((await a.folder.pull()).ok).toBe(true);
    const away = replaceWithEmpty(b);
    const dirs = (): string[] =>
      registryEntries(a.registry)
        .map((entry) => entry.dir)
        .sort();
    const both = [realpathSync(a.dir), realpathSync(b.dir)].sort();

    if (site === "list") {
      const listed = await a.folder.list();
      expect(listed.ok, JSON.stringify(listed)).toBe(true);
      expect(
        listed.ok && listed.value.map((entry) => entry.dir).sort(),
        "an empty directory where a folder was added took it off the list",
      ).toEqual(both);
    } else if (site === "add") {
      const third = await folderHarness(`root-replaced-${site}-c`, {
        sharing: { server: a.server, key: KEY },
        folder: more,
        registry: a.registry,
      });
      try {
        expect(
          dirs(),
          "adding a folder took off the list one whose directory an empty one replaced",
        ).toEqual([...both, realpathSync(third.dir)].sort());
      } finally {
        await third.stop();
      }
    } else {
      renameSync(join(a.dir, "Moved.md"), join(away, "Moved.md"));
      expect((await a.folder.push()).ok).toBe(true);
      await pastTheGrace();
      const held = await a.folder.push();
      expect(held.ok, JSON.stringify(held)).toBe(true);
      if (!held.ok) return;
      expect(
        deletesOf(a.server, moved),
        "a file moved into a folder whose directory an empty one replaced was trashed",
      ).toBe(0);
      expect(held.value.scan.unsure.map((file) => file.path)).toEqual([
        "Moved.md",
      ]);
      expect(dirs()).toEqual(both);
    }

    // The folder is where it was, and the listing never lost it.
    rmSync(b.dir, { recursive: true });
    renameSync(away, b.dir);
    const back = await b.folder.list();
    expect(back.ok && back.value.length).toBe(site === "add" ? 3 : 2);
  }

  it("keeps a folder listed in a listing when an empty directory stands where it was added", () =>
    emptyStandsInPlace("list"));

  it("keeps a folder listed when another folder is added and an empty directory stands where it was added", () =>
    emptyStandsInPlace("add"));

  it("keeps a folder listed, and a delete held, when an empty directory stands where it was added at a pass that looks for a moved file", () =>
    emptyStandsInPlace("pass"));

  it("keeps a folder listed when another folder's state stands where it was added", async () => {
    let more: FolderItem | undefined;
    const { a, b } = await onOneMac(
      "root-replaced-other",
      { query: { types: ["core.note"] } },
      { query: { types: ["core.bookmark"] } },
      {},
      (server) => {
        more = scriptFolderItem(server, { query: { types: ["core.event"] } });
      },
    );
    const third = await folderHarness("root-replaced-other-c", {
      sharing: { server: a.server, key: KEY },
      folder: more,
      registry: a.registry,
    });
    try {
      const here = realpathSync(b.dir);
      const away = `${here}-away`;
      const there = realpathSync(third.dir);
      renameSync(b.dir, away);
      renameSync(third.dir, b.dir);
      const listed = await a.folder.list();
      expect(listed.ok, JSON.stringify(listed)).toBe(true);
      expect(
        listed.ok && listed.value.map((entry) => entry.dir).sort(),
        "a directory holding another folder took the entry of the folder added there off the list",
      ).toEqual([realpathSync(a.dir), here, there].sort());
      expect(
        listed.ok && listed.value.find((entry) => entry.dir === here)?.folder,
        "the entry of the folder added at the path was given to the folder that stands there now",
      ).toBe(b.settings.id);
      renameSync(b.dir, there);
      renameSync(away, b.dir);
    } finally {
      await third.stop();
    }
  });

  it("lists each folder with the identity of the directory it opened, and drops one that records none once its state is removed", async () => {
    const { a, b } = await onOneMac(
      "root-recorded",
      { query: { types: ["core.note"] } },
      { query: { types: ["core.bookmark"] } },
      {},
    );
    const rootOf = new Map(
      registryEntries(a.registry).map((entry) => [entry.folder, entry.root]),
    );
    const roots = [...rootOf.values()];
    expect(
      roots.every((root) => typeof root === "string" && root !== ""),
      "an entry does not record the directory it opened",
    ).toBe(true);
    expect(new Set(roots).size, "two folders share one identity").toBe(2);

    // The identity is in `folders list --json`.
    const shown = await a.folder.list();
    expect(shown.ok, JSON.stringify(shown)).toBe(true);
    expect(
      shown.ok && shown.value.map((entry) => entry.root).sort(),
      "folders list does not show the identity of each directory",
    ).toEqual([...roots].sort());

    // An entry without one is judged by what its path holds: its folder
    // stays while the state is there and goes once the state is removed, so
    // it is not listed forever, and does not hold up the other folders.
    const written = JSON.parse(readFileSync(a.registry, "utf8")) as {
      folders: Array<{ dir: string; folder: string; root?: string }>;
    };
    for (const entry of written.folders) delete entry.root;
    writeFileSync(a.registry, JSON.stringify(written));
    const unidentified = await b.folder.list();
    expect(
      unidentified.ok && unidentified.value.map((entry) => entry.folder).sort(),
      "an entry that records no directory was taken off the list while its state was there",
    ).toEqual([a.settings.id, b.settings.id].sort());
    writeFileSync(a.registry, JSON.stringify(written));
    rmSync(join(a.dir, ".marfa"), { recursive: true, force: true });
    const dropped = await b.folder.list();
    expect(dropped.ok, JSON.stringify(dropped)).toBe(true);
    expect(
      dropped.ok && dropped.value.map((entry) => entry.folder),
      "an entry that records no directory stayed listed after its state was removed",
    ).toEqual([b.settings.id]);

    // A pass records the identity, and a directory that then replaces the
    // folder's is not taken for it.
    expect((await b.folder.push()).ok).toBe(true);
    expect(
      registryEntries(a.registry).find(
        (entry) => entry.folder === b.settings.id,
      )?.root,
      "a folder that passed did not list itself with the directory it opened",
    ).toBe(rootOf.get(b.settings.id));
    const away = replaceWithEmpty(b);
    const replaced = await b.folder.list();
    expect(
      replaced.ok && replaced.value.map((entry) => entry.folder),
      "a folder whose directory an empty one replaced was taken off the list",
    ).toEqual([b.settings.id]);
    rmSync(b.dir, { recursive: true });
    renameSync(away, b.dir);
    rmSync(join(b.dir, ".marfa"), { recursive: true, force: true });
    const last = await b.folder.list();
    expect(
      last.ok && last.value.map((entry) => entry.folder),
      "a folder whose state was removed stayed listed once it recorded the directory it opened",
    ).toEqual([]);
  });

  it("keeps a folder it cannot read listed, and holds a delete meanwhile", async () => {
    const gone = "01a00000-0000-7000-8000-0000000042a1";
    const { a, b } = await onOneMac(
      "unreadable-folder",
      { query: { types: ["core.note"] } },
      { query: { types: ["core.bookmark"] } },
      {
        "core.note": [
          { item: { id: gone, properties: { title: "Gone", body: "g\n" } } },
        ],
      },
    );
    expect((await a.folder.pull()).ok).toBe(true);
    chmodSync(b.dir, 0o000);
    try {
      rmSync(join(a.dir, "Gone.md"));
      expect((await a.folder.push()).ok).toBe(true);
      await pastTheGrace();
      const held = await a.folder.push();
      expect(held.ok, JSON.stringify(held)).toBe(true);
      if (!held.ok) return;
      expect(
        deletesOf(a.server, gone),
        "a folder that could not be read was dropped, and a missing file trashed",
      ).toBe(0);
      expect(held.value.scan.unsure.map((file) => file.path)).toEqual([
        "Gone.md",
      ]);
      const listed = await a.folder.list();
      expect(listed.ok && listed.value.length).toBe(2);
    } finally {
      chmodSync(b.dir, 0o755);
    }
    const swept = await a.folder.push();
    expect(swept.ok && swept.value.scan.trashed).toEqual([]);
    expect(await heldIn(a)).toEqual(["Gone.md"]);
    await trashHeldFiles(a, ["Gone.md"]);
    expect(deletesOf(a.server, gone)).toBe(1);
  });

  /** `a` remembers `b`, which is removed, leaving its directory. */
  async function rememberingGone(
    label: string,
    ids: [string, string],
    before?: (server: ScriptedServer) => void,
  ): Promise<{ a: FolderHarness; b: FolderHarness }> {
    const { a, b } = await remembering(label, ids, before);
    expect((await b.folder.remove()).ok).toBe(true);
    return { a, b };
  }

  /** `a` remembers `b`, still listed. */
  async function remembering(
    label: string,
    ids: [string, string],
    before?: (server: ScriptedServer) => void,
  ): Promise<{ a: FolderHarness; b: FolderHarness }> {
    const [first, held] = ids;
    const { a, b } = await onOneMac(
      label,
      { query: { types: ["core.note"] } },
      { query: { types: ["core.bookmark"] } },
      {
        "core.note": [
          { item: { id: first, properties: { title: "First", body: "f\n" } } },
          { item: { id: held, properties: { title: "Held", body: "h\n" } } },
        ],
      },
      before,
    );
    expect((await a.folder.pull()).ok).toBe(true);
    // Holding this delete for the other folder makes this one remember it.
    rmSync(join(a.dir, "First.md"));
    expect((await a.folder.push()).ok).toBe(true);
    await pastTheGrace();
    expect((await a.folder.push()).ok).toBe(true);
    expect(await heldIn(a)).toEqual(["First.md"]);
    await trashHeldFiles(a, ["First.md"]);
    expect(deletesOf(a.server, first)).toBe(1);
    return { a, b };
  }

  /** Takes `b` off the registry it shares with `a`, leaving its state. */
  function unlist(b: FolderHarness): void {
    const listing = JSON.parse(readFileSync(b.registry, "utf8")) as {
      folders: Array<{ dir: string }>;
    };
    listing.folders = listing.folders.filter((entry) => entry.dir !== b.dir);
    writeFileSync(b.registry, JSON.stringify(listing));
  }

  async function deletedByHand(a: FolderHarness): Promise<void> {
    rmSync(join(a.dir, "Held.md"));
    expect((await a.folder.push()).ok).toBe(true);
    await pastTheGrace();
  }

  async function heldUnsure(a: FolderHarness): Promise<void> {
    const status = await a.folder.status();
    expect(status.ok, JSON.stringify(status)).toBe(true);
    if (!status.ok) return;
    const file = status.value.files.find((entry) => entry.path === "Held.md");
    expect(
      [file?.status, file?.flag],
      "a held delete read as a write waiting to be sent",
    ).toEqual(["held", "unsure"]);
  }

  it("holds a delete as a held file while a folder no longer listed cannot be read or is gone", async () => {
    const held = "01a00000-0000-7000-8000-0000000035b2";
    const { a, b } = await rememberingGone("remembered-gone", [
      "01a00000-0000-7000-8000-0000000035b1",
      held,
    ]);
    const there = realpathSync(b.dir);
    chmodSync(b.dir, 0o000);
    try {
      await deletedByHand(a);
      const kept = await a.folder.push();
      expect(kept.ok, JSON.stringify(kept)).toBe(true);
      if (!kept.ok) return;
      expect(
        deletesOf(a.server, held),
        "a missing file was trashed while a folder it may have moved to could not be read",
      ).toBe(0);
      expect(kept.value.scan.unsure.map((file) => file.path)).toEqual([
        "Held.md",
      ]);
      expect(kept.value.scan.unsure[0]?.reason).toContain(
        `the folder ${there} cannot be reached, and the registry no longer lists it; if its volume is not mounted, mount it, and if it is gone, \`folders forget\` it`,
      );
      await heldUnsure(a);
      expect(lastReport(a).problems).toContainEqual({
        code: "held_file",
        count: 1,
      });
    } finally {
      chmodSync(b.dir, 0o755);
    }

    // Gone from a volume that is mounted reads as a volume that is not.
    rmSync(b.dir, { recursive: true });
    const missing = await a.folder.push();
    expect(
      missing.ok && missing.value.scan.trashed,
      "a delete was sent for a folder whose directory cannot be found",
    ).toEqual([]);
    expect(deletesOf(a.server, held)).toBe(0);
    await heldUnsure(a);
  });

  it("holds a delete for a folder no longer listed while another folder's state stands at its directory, and once its directory holds no state, until the person trashes it", async () => {
    let more: FolderItem | undefined;
    const held = "01a00000-0000-7000-8000-0000000035b4";
    const { a, b } = await rememberingGone(
      "remembered-replaced",
      ["01a00000-0000-7000-8000-0000000035b3", held],
      (server) => {
        more = scriptFolderItem(server, { query: { types: ["core.event"] } });
      },
    );
    const third = await folderHarness("remembered-replaced-c", {
      sharing: { server: a.server, key: KEY },
      folder: more,
      registry: a.registry,
    });
    try {
      rmSync(join(b.dir, ".marfa"), { recursive: true, force: true });
      cpSync(join(third.dir, ".marfa"), join(b.dir, ".marfa"), {
        recursive: true,
      });
      await deletedByHand(a);
      const replaced = await a.folder.push();
      expect(
        replaced.ok && replaced.value.scan.trashed,
        "a delete was sent for a folder whose directory holds another folder's state",
      ).toEqual([]);
      expect(deletesOf(a.server, held)).toBe(0);
      await heldUnsure(a);

      // The directory, now with no folder state, does not settle the hold.
      rmSync(join(b.dir, ".marfa"), { recursive: true, force: true });
      const swept = await a.folder.push();
      expect(swept.ok && swept.value.scan.trashed).toEqual([]);
      await heldUnsure(a);
      // The witness: the person's trash sends the delete the hold kept.
      await trashHeldFiles(a, ["Held.md"]);
      expect(deletesOf(a.server, held)).toBe(1);
    } finally {
      await third.stop();
    }
  });

  it("keeps a delete held for a folder no longer listed once its store is listed at another directory, until the person trashes it", async () => {
    const held = "01a00000-0000-7000-8000-0000000035b6";
    const { a, b } = await remembering("remembered-moved", [
      "01a00000-0000-7000-8000-0000000035b5",
      held,
    ]);
    unlist(b);
    const moved = `${realpathSync(b.dir)}-moved`;
    renameSync(b.dir, moved);
    await deletedByHand(a);
    const kept = await a.folder.push();
    expect(
      kept.ok && kept.value.scan.trashed,
      "a delete was sent for a folder no longer listed whose directory cannot be found",
    ).toEqual([]);
    expect(deletesOf(a.server, held)).toBe(0);
    await heldUnsure(a);

    // A command at its new directory lists the folder there.
    const there = new CliFolder(moved, {
      binary: requireBinary(),
      url: a.server.url,
      key: KEY,
      registry: a.registry,
    });
    expect((await there.push()).ok).toBe(true);
    const listed = await a.folder.list();
    expect(listed.ok && listed.value.map((entry) => entry.dir)).toContain(
      moved,
    );
    const swept = await a.folder.push();
    expect(
      swept.ok && swept.value.scan.trashed,
      "a scan settled a held delete",
    ).toEqual([]);
    await heldUnsure(a);
    // Read at its new directory, the folder holds no file of the item.
    await trashHeldFiles(a, ["Held.md"]);
    expect(deletesOf(a.server, held)).toBe(1);
  });

  /** `a` holds `Held.md` for `b`, a folder no longer listed whose directory is gone. */
  async function heldForGone(
    label: string,
    ids: [string, string],
    before?: (server: ScriptedServer) => void,
  ): Promise<{ a: FolderHarness; there: string }> {
    const { a, b } = await rememberingGone(label, ids, before);
    const there = realpathSync(b.dir);
    rmSync(b.dir, { recursive: true });
    await deletedByHand(a);
    const kept = await a.folder.push();
    expect(
      kept.ok && kept.value.scan.trashed,
      "a delete was sent for a folder no longer listed whose directory is gone",
    ).toEqual([]);
    expect(deletesOf(a.server, ids[1])).toBe(0);
    await heldUnsure(a);
    return { a, there };
  }

  it("holds a delete for a folder no longer listed whose directory is gone until the person forgets that exact directory, then sends it with no other folder on the Mac", async () => {
    const held = "01a00000-0000-7000-8000-0000000035e2";
    const { a, there } = await heldForGone("forget-gone", [
      "01a00000-0000-7000-8000-0000000035e1",
      held,
    ]);
    const self = realpathSync(a.dir);
    const reasons = await a.folder.held();
    expect(reasons.ok && reasons.value.held[0]?.reason).toContain(
      `the folder ${there} cannot be reached, and the registry no longer lists it; if its volume is not mounted, mount it, and if it is gone, \`folders forget\` it`,
    );

    // A path no folder remembers changes nothing and is said so.
    const never = await a.folder.forgetText(`${there}-never`, { yes: true });
    expect(never.ok, JSON.stringify(never)).toBe(true);
    expect(never.ok && never.value.exit).toBe(0);
    expect(never.ok && never.value.text).toContain(
      `no folder on this computer remembers ${there}-never`,
    );
    // Another case in the part that is gone is another path, only pointed out.
    const cased = join(dirname(there), basename(there).toUpperCase());
    const near = await a.folder.forget(cased, { yes: true });
    expect(near.ok, JSON.stringify(near)).toBe(true);
    if (!near.ok) return;
    expect(near.value).toMatchObject({
      folders: [],
      alike: [there],
      forgotten: [],
      declined: false,
      exit: 0,
    });

    // Without --yes and off a terminal, it shows what it would do and does
    // nothing, a trailing slash naming the same directory.
    const shown = await a.folder.forget(`${there}/`);
    expect(shown.ok, JSON.stringify(shown)).toBe(true);
    if (!shown.ok) return;
    expect(shown.value).toMatchObject({
      dir: there,
      listed: false,
      not_read: [],
      declined: true,
      forgotten: [],
      not_changed: [],
      exit: 0,
    });
    expect(
      shown.value.folders.map((folder) => [
        folder.dir,
        folder.held.map((file) => file.path),
      ]),
    ).toEqual([[self, ["Held.md"]]]);
    const said = await a.folder.forgetText(there);
    expect(said.ok && said.value.text).toContain(
      `Folders that remember ${there} or have a deletion on hold for it (1)`,
    );
    expect(said.ok && said.value.text).toContain("    Held.md");
    expect(said.ok && said.value.text).toContain("nothing was forgotten");
    const still = await a.folder.push();
    expect(still.ok && still.value.scan.trashed).toEqual([]);
    expect(deletesOf(a.server, held)).toBe(0);
    await heldUnsure(a);

    const forgotten = await a.folder.forgetText(there, { yes: true });
    expect(forgotten.ok, JSON.stringify(forgotten)).toBe(true);
    if (!forgotten.ok) return;
    expect(forgotten.value.exit).toBe(0);
    expect(forgotten.value.text).toContain(
      `Folders that remember ${there} or have a deletion on hold for it (1)`,
    );
    expect(forgotten.value.text).toContain(
      `${self} no longer remembers ${there}. Its next pass reconsiders these held deletions:\n  Held.md`,
    );
    expect(await heldIn(a)).toEqual([]);
    const queued = await a.folder.device().queue();
    expect(queued.ok, JSON.stringify(queued)).toBe(true);
    expect(
      queued.ok && queued.value.filter((entry) => entry.kind === "delete_item"),
      "the forget queued a delete itself",
    ).toEqual([]);
    const again = await a.folder.forget(there, { yes: true });
    expect(again.ok && again.value.folders).toEqual([]);

    // The next pass decides the file as any missing file: no other folder is
    // on the Mac, so its delete is sent.
    const sent = await a.folder.push();
    expect(sent.ok && sent.value.scan.trashed).toEqual(["Held.md"]);
    expect(deletesOf(a.server, held)).toBe(1);
  });

  it("refuses to forget a directory where something stands that may still be the folder, and forgets it once it holds nothing but what the Mac writes by itself", async () => {
    const held = "01a00000-0000-7000-8000-0000000035ec";
    const { a, there } = await heldForGone("forget-occupied", [
      "01a00000-0000-7000-8000-0000000035eb",
      held,
    ]);
    mkdirSync(there);
    writeFileSync(join(there, "Held.md"), "h\n");
    const occupied = await a.folder.forget(there, { yes: true });
    expect(occupied.ok, JSON.stringify(occupied)).toBe(false);
    expect(!occupied.ok && occupied.refusal.raw).toContain("is not empty");
    expect(!occupied.ok && occupied.refusal.raw).toContain("unmount");
    expect(await heldIn(a)).toEqual(["Held.md"]);

    rmSync(join(there, "Held.md"));
    chmodSync(there, 0o000);
    let sealed: Awaited<ReturnType<typeof a.folder.forget>>;
    try {
      sealed = await a.folder.forget(there, { yes: true });
    } finally {
      chmodSync(there, 0o700);
    }
    expect(sealed.ok, JSON.stringify(sealed)).toBe(false);
    expect(!sealed.ok && sealed.refusal.raw).toContain("cannot be read");
    expect(await heldIn(a)).toEqual(["Held.md"]);
    const kept = await a.folder.push();
    expect(kept.ok && kept.value.scan.trashed).toEqual([]);
    expect(deletesOf(a.server, held)).toBe(0);

    // An empty directory, as an unmounted volume's mount point leaves, but
    // for what the Mac writes there by itself.
    writeFileSync(join(there, ".DS_Store"), "finder\n");
    mkdirSync(join(there, ".Spotlight-V100"));
    const forgotten = await a.folder.forget(there, { yes: true });
    expect(forgotten.ok, JSON.stringify(forgotten)).toBe(true);
    if (!forgotten.ok) return;
    expect(forgotten.value.forgotten.map((folder) => folder.released)).toEqual([
      ["Held.md"],
    ]);
    const sent = await a.folder.push();
    expect(sent.ok && sent.value.scan.trashed).toEqual(["Held.md"]);
    expect(deletesOf(a.server, held)).toBe(1);
  });

  it("keeps a folder remembered while a copy of its saved state is listed at another directory, and sends no delete for a file moved into it once the copy is removed and forgotten", async () => {
    const held = "01a00000-0000-7000-8000-0000000035ee";
    const { a, b } = await remembering("forget-copy", [
      "01a00000-0000-7000-8000-0000000035ed",
      held,
    ]);
    // Listed, the copy takes the place of the folder it was copied from.
    const copy = join(tempFolder("forget-copy-c"), "copy");
    mkdirSync(copy);
    cpSync(join(b.dir, ".marfa"), join(copy, ".marfa"), { recursive: true });
    const copied = new CliFolder(copy, {
      binary: requireBinary(),
      url: a.server.url,
      key: KEY,
      registry: a.registry,
    });
    expect((await copied.scan()).ok).toBe(true);
    const listed = await a.folder.list();
    expect(listed.ok && listed.value.map((entry) => entry.dir)).toContain(
      realpathSync(copy),
    );
    expect(listed.ok && listed.value.map((entry) => entry.dir)).not.toContain(
      realpathSync(b.dir),
    );

    renameSync(join(a.dir, "Held.md"), join(b.dir, "Held.md"));
    expect((await a.folder.push()).ok).toBe(true);
    await pastTheGrace();
    expect((await a.folder.push()).ok).toBe(true);
    expect(deletesOf(a.server, held)).toBe(0);

    expect((await copied.remove()).ok).toBe(true);
    const gone = realpathSync(copy);
    rmSync(copy, { recursive: true });
    const forgotten = await a.folder.forget(gone, { yes: true });
    expect(forgotten.ok, JSON.stringify(forgotten)).toBe(true);
    const after = await a.folder.push();
    expect(after.ok && after.value.scan.trashed).toEqual([]);
    expect(
      deletesOf(a.server, held),
      "a delete was sent for a file moved into a folder whose copy was forgotten",
    ).toBe(0);
    expect(existsSync(join(b.dir, "Held.md"))).toBe(true);
  });

  it("forgets a gone folder in the folders it can read, names one it cannot read and exits 3, and holds the delete it released again while another folder is listed", async () => {
    let more: FolderItem | undefined;
    const held = "01a00000-0000-7000-8000-0000000035e4";
    const ids: [string, string] = [
      "01a00000-0000-7000-8000-0000000035e3",
      held,
    ];
    const { a, b } = await rememberingGone("forget-unread", ids, (server) => {
      more = scriptFolderItem(server, { query: { types: ["core.event"] } });
    });
    const third = await folderHarness("forget-unread-c", {
      sharing: { server: a.server, key: KEY },
      folder: more,
      registry: a.registry,
    });
    try {
      const there = realpathSync(b.dir);
      rmSync(b.dir, { recursive: true });
      await deletedByHand(a);
      expect((await a.folder.push()).ok).toBe(true);
      expect(deletesOf(a.server, held)).toBe(0);
      await heldUnsure(a);

      // Where no folder can be read, each is named and nothing is forgotten.
      const own = join(a.dir, ".marfa");
      const state = join(third.dir, ".marfa");
      chmodSync(own, 0o000);
      chmodSync(state, 0o000);
      let none: Awaited<ReturnType<typeof a.folder.forget>>;
      try {
        none = await a.folder.forget(there, { yes: true });
      } finally {
        chmodSync(own, 0o700);
        chmodSync(state, 0o700);
      }
      expect(none.ok, JSON.stringify(none)).toBe(true);
      if (!none.ok) return;
      expect(none.value.exit).toBe(3);
      expect(none.value.forgotten).toEqual([]);
      expect(none.value.not_changed.map((folder) => folder.dir).sort()).toEqual(
        [realpathSync(a.dir), realpathSync(third.dir)].sort(),
      );
      expect(await heldIn(a)).toEqual(["Held.md"]);

      chmodSync(state, 0o000);
      let forgotten: Awaited<ReturnType<typeof a.folder.forget>>;
      try {
        forgotten = await a.folder.forget(there, { yes: true });
      } finally {
        chmodSync(state, 0o700);
      }
      expect(forgotten.ok, JSON.stringify(forgotten)).toBe(true);
      if (!forgotten.ok) return;
      expect(forgotten.value.exit).toBe(3);
      expect(forgotten.value.not_changed.map((folder) => folder.dir)).toEqual([
        realpathSync(third.dir),
      ]);
      expect(forgotten.value.not_changed[0]?.reason).not.toBe("");
      expect(
        forgotten.value.forgotten.map((folder) => [
          folder.dir,
          folder.released,
        ]),
      ).toEqual([[realpathSync(a.dir), ["Held.md"]]]);

      // Decided again, the file is held while the third folder is listed.
      const again = await a.folder.push();
      expect(
        again.ok && again.value.scan.trashed,
        "a delete was sent while another folder is on the Mac",
      ).toEqual([]);
      expect(deletesOf(a.server, held)).toBe(0);
      expect(again.ok && again.value.scan.unsure[0]?.reason).toContain(
        realpathSync(third.dir),
      );
      await heldUnsure(a);
      await trashHeldFiles(a, ["Held.md"]);
      expect(deletesOf(a.server, held)).toBe(1);
    } finally {
      await third.stop();
    }
  });

  it("keeps a delete held on another gone folder when the person forgets one of the two it waits on, releases none a preview showed as staying held, and sends it once both are forgotten", async () => {
    let more: FolderItem | undefined;
    const held = "01a00000-0000-7000-8000-0000000035f2";
    const { a, b } = await onOneMac(
      "forget-narrow",
      { query: { types: ["core.note"] } },
      { query: { types: ["core.bookmark"] } },
      {
        "core.note": [
          {
            item: {
              id: "01a00000-0000-7000-8000-0000000035f1",
              properties: { title: "First", body: "f\n" },
            },
          },
          { item: { id: held, properties: { title: "Held", body: "h\n" } } },
        ],
      },
      (server) => {
        more = scriptFolderItem(server, { query: { types: ["core.event"] } });
      },
    );
    const third = await folderHarness("forget-narrow-c", {
      sharing: { server: a.server, key: KEY },
      folder: more,
      registry: a.registry,
    });
    try {
      // Holding this delete for both other folders makes this one remember
      // them.
      expect((await a.folder.pull()).ok).toBe(true);
      rmSync(join(a.dir, "First.md"));
      expect((await a.folder.push()).ok).toBe(true);
      await pastTheGrace();
      expect((await a.folder.push()).ok).toBe(true);
      expect(await heldIn(a)).toEqual(["First.md"]);
      await trashHeldFiles(a, ["First.md"]);
    } finally {
      await third.stop();
    }
    expect((await b.folder.remove()).ok).toBe(true);
    expect((await third.folder.remove()).ok).toBe(true);
    const first = realpathSync(b.dir);
    const second = realpathSync(third.dir);
    rmSync(first, { recursive: true });
    rmSync(second, { recursive: true });
    // Neither other folder can be reached, so the delete waits on both.
    await deletedByHand(a);
    expect((await a.folder.push()).ok).toBe(true);
    expect(deletesOf(a.server, held)).toBe(0);
    await heldUnsure(a);

    const shown = await a.folder.forget(first);
    expect(shown.ok, JSON.stringify(shown)).toBe(true);
    if (!shown.ok) return;
    expect(
      shown.value.folders.flatMap((folder) =>
        folder.held.map((file) => [file.path, file.still_waits_on]),
      ),
    ).toEqual([["Held.md", [second]]]);
    const said = await a.folder.forgetText(first);
    expect(said.ok && said.value.text).toContain(
      `would keep 1 held deletion(s), which still wait on other folders:\n    Held.md (still waits on ${second})`,
    );

    const bound = await openBindingFolder(a);
    try {
      // Shown as staying held on the first, before the first is forgotten.
      const staying = await bound.device.remembering(second);
      expect(staying.ok, JSON.stringify(staying)).toBe(true);
      if (!staying.ok) return;
      expect(
        staying.value.folders.flatMap((folder) =>
          folder.held.map((file) => [file.path, file.stillWaitsOn]),
        ),
      ).toEqual([["Held.md", [first]]]);

      const narrowed = await a.folder.forget(first, { yes: true });
      expect(narrowed.ok, JSON.stringify(narrowed)).toBe(true);
      if (!narrowed.ok) return;
      expect(narrowed.value.exit).toBe(0);
      expect(
        narrowed.value.forgotten.map((folder) => [
          folder.released,
          folder.still_held,
        ]),
      ).toEqual([[[], [{ path: "Held.md", still_waits_on: [second] }]]]);
      const reasons = await a.folder.held();
      expect(reasons.ok, JSON.stringify(reasons)).toBe(true);
      if (!reasons.ok) return;
      const reason = reasons.value.held[0]?.reason ?? "";
      expect(reason).toContain(second);
      expect(reason).not.toContain(first);
      expect(reason).not.toContain("2 other folders");
      expect(reason).toContain("`folders forget`");

      const confirmed = await bound.device.forgetRemembered(staying.value);
      expect(confirmed.ok, JSON.stringify(confirmed)).toBe(true);
      if (!confirmed.ok) return;
      expect(
        confirmed.value.forgotten.map((folder) => [
          folder.released,
          folder.notReleased,
        ]),
        "a delete shown as staying held was released",
      ).toEqual([[[], ["Held.md"]]]);
    } finally {
      await bound.device.close();
    }
    expect(await heldIn(a)).toEqual(["Held.md"]);
    const kept = await a.folder.push();
    expect(
      kept.ok && kept.value.scan.trashed,
      "a delete was sent while another folder it waits on may hold the file",
    ).toEqual([]);
    expect(deletesOf(a.server, held)).toBe(0);
    await heldUnsure(a);

    // The witness: forgotten too, the other releases it.
    const released = await a.folder.forget(second, { yes: true });
    expect(released.ok, JSON.stringify(released)).toBe(true);
    if (!released.ok) return;
    expect(
      released.value.forgotten.map((folder) => [
        folder.released,
        folder.still_held,
      ]),
    ).toEqual([[["Held.md"], []]]);
    const sent = await a.folder.push();
    expect(sent.ok && sent.value.scan.trashed).toEqual(["Held.md"]);
    expect(deletesOf(a.server, held)).toBe(1);
  });

  it("changes nothing when forgetting a directory the registry still lists and exits 3, then releases the held delete once the directory is removed and forgotten", async () => {
    const held = "01a00000-0000-7000-8000-0000000035e6";
    const { a, b } = await remembering("forget-listed", [
      "01a00000-0000-7000-8000-0000000035e5",
      held,
    ]);
    const there = realpathSync(b.dir);
    // Listed and mounted, its own files stand there.
    const mounted = await a.folder.forget(there, { yes: true });
    expect(mounted.ok, JSON.stringify(mounted)).toBe(true);
    if (!mounted.ok) return;
    expect([mounted.value.listed, mounted.value.exit]).toEqual([true, 3]);
    expect(mounted.value.forgotten).toEqual([]);
    // Still listed, its volume is not mounted.
    rmSync(b.dir, { recursive: true });
    await deletedByHand(a);
    const kept = await a.folder.push();
    expect(kept.ok && kept.value.scan.trashed).toEqual([]);
    expect(kept.ok && kept.value.scan.unsure[0]?.reason).toContain(
      `the folder ${there} cannot be reached; if it is gone, \`folders remove\` it, then \`folders forget\` it`,
    );
    await heldUnsure(a);
    const forgotten = await a.folder.forget(there, { yes: true });
    expect(forgotten.ok, JSON.stringify(forgotten)).toBe(true);
    if (!forgotten.ok) return;
    expect(forgotten.value.listed).toBe(true);
    expect(forgotten.value.exit).toBe(3);
    expect(forgotten.value.forgotten).toEqual([]);
    expect(
      forgotten.value.not_changed.map((left) => [
        left.dir,
        left.reason.includes("`folders remove` it first"),
      ]),
    ).toEqual([[realpathSync(a.dir), true]]);
    expect(await heldIn(a)).toEqual(["Held.md"]);
    const listed = await a.folder.list();
    expect(listed.ok && listed.value.map((entry) => entry.dir)).toContain(
      there,
    );
    const swept = await a.folder.push();
    expect(swept.ok && swept.value.scan.trashed).toEqual([]);
    expect(deletesOf(a.server, held)).toBe(0);
    await heldUnsure(a);

    // Removed after a preview that read it listed, nothing is changed, and
    // the answer is the registry as the folder was changed.
    const self = realpathSync(a.dir);
    const bound = await openBindingFolder(a);
    try {
      const shown = await bound.device.remembering(there);
      expect(shown.ok, JSON.stringify(shown)).toBe(true);
      if (!shown.ok) return;
      expect(shown.value.listed).toBe(true);
      // As the hold and the refusal advise: remove it, then forget it.
      expect((await b.folder.remove()).ok).toBe(true);
      const stale = await bound.device.forgetRemembered(shown.value);
      expect(stale.ok, JSON.stringify(stale)).toBe(true);
      if (!stale.ok) return;
      expect(stale.value.listed).toBe(false);
      expect(stale.value.forgotten).toEqual([]);
      expect(stale.value.notChanged.map((left) => left.dir)).toEqual([self]);
    } finally {
      await bound.device.close();
    }
    expect(await heldIn(a)).toEqual(["Held.md"]);
    const again = await a.folder.forget(there, { yes: true });
    expect(again.ok, JSON.stringify(again)).toBe(true);
    if (!again.ok) return;
    expect(again.value.listed).toBe(false);
    expect(again.value.exit).toBe(0);
    expect(again.value.forgotten.map((folder) => folder.released)).toEqual([
      ["Held.md"],
    ]);
    const sent = await a.folder.push();
    expect(sent.ok && sent.value.scan.trashed).toEqual(["Held.md"]);
    expect(deletesOf(a.server, held)).toBe(1);

    // Listed and remembered by no folder, it is still not forgotten.
    const unremembered = join(tempFolder("forget-listed-alone"), "gone");
    const listing = JSON.parse(readFileSync(a.registry, "utf8")) as {
      folders: Array<Record<string, unknown>>;
    };
    listing.folders.push({
      dir: unremembered,
      folder: "01a00000-0000-7000-8000-0000000035f3",
    });
    writeFileSync(a.registry, JSON.stringify(listing));
    const alone = await a.folder.forget(unremembered, { yes: true });
    expect(alone.ok, JSON.stringify(alone)).toBe(true);
    if (!alone.ok) return;
    expect(alone.value).toMatchObject({
      listed: true,
      folders: [],
      not_read: [],
      forgotten: [],
      exit: 3,
    });
    const aloneText = await a.folder.forgetText(unremembered, { yes: true });
    expect(aloneText.ok && aloneText.value.exit).toBe(3);
    expect(aloneText.ok && aloneText.value.text).toContain(
      "`folders remove` it first",
    );
  });

  it("names each folder as not changed when a directory removed from the registry after the preview holds a file at the confirm, and forgets it once it holds nothing", async () => {
    const held = "01a00000-0000-7000-8000-0000000036f1";
    const { a, b } = await remembering("forget-removed-occupied", [
      "01a00000-0000-7000-8000-0000000036f0",
      held,
    ]);
    const there = realpathSync(b.dir);
    rmSync(b.dir, { recursive: true });
    await deletedByHand(a);
    expect((await a.folder.push()).ok).toBe(true);
    await heldUnsure(a);
    const self = realpathSync(a.dir);
    const bound = await openBindingFolder(a);
    try {
      const shown = await bound.device.remembering(there);
      expect(shown.ok, JSON.stringify(shown)).toBe(true);
      if (!shown.ok) return;
      expect(shown.value.listed).toBe(true);
      // Removed, and a file left where the folder was.
      expect((await b.folder.remove()).ok).toBe(true);
      mkdirSync(there);
      writeFileSync(join(there, "Held.md"), "moved in\n");
      const stale = await bound.device.forgetRemembered(shown.value);
      expect(stale.ok, JSON.stringify(stale)).toBe(true);
      if (!stale.ok) return;
      expect(stale.value.listed).toBe(false);
      expect(stale.value.forgotten).toEqual([]);
      expect(
        stale.value.notChanged.map((left) => [
          left.dir,
          left.reason.includes("is not empty now"),
        ]),
      ).toEqual([[self, true]]);
      expect(await heldIn(a)).toEqual(["Held.md"]);

      // The witness: with nothing left there, the same folder forgets it.
      rmSync(join(there, "Held.md"));
      const again = await bound.device.remembering(there);
      expect(again.ok, JSON.stringify(again)).toBe(true);
      if (!again.ok) return;
      const done = await bound.device.forgetRemembered(again.value);
      expect(done.ok, JSON.stringify(done)).toBe(true);
      expect(
        done.ok &&
          done.value.forgotten.map((folder) => [folder.dir, folder.released]),
      ).toEqual([[self, ["Held.md"]]]);
    } finally {
      await bound.device.close();
    }
    const kept = await a.folder.push();
    expect(kept.ok && kept.value.scan.trashed).toEqual(["Held.md"]);
    expect(deletesOf(a.server, held)).toBe(1);
  });

  it("forgets through the binding only in a folder whose store is still the one it showed, and the next sync sends the delete it released", async () => {
    const held = "01a00000-0000-7000-8000-0000000035e8";
    const { a, there } = await heldForGone("forget-binding", [
      "01a00000-0000-7000-8000-0000000035e7",
      held,
    ]);
    const self = realpathSync(a.dir);
    const bound = await openBindingFolder(a);
    try {
      const shown = await bound.device.remembering(there);
      expect(shown.ok, JSON.stringify(shown)).toBe(true);
      if (!shown.ok) return;
      expect(
        shown.value.folders.map((folder) => [
          folder.dir,
          folder.held.map((file) => file.path),
        ]),
      ).toEqual([[self, ["Held.md"]]]);

      // The folder's store is replaced by a copy of it since it was shown.
      const state = join(a.dir, ".marfa");
      cpSync(state, `${state}-copy`, { recursive: true });
      rmSync(state, { recursive: true });
      renameSync(`${state}-copy`, state);
      const stale = await bound.device.forgetRemembered(shown.value);
      expect(stale.ok, JSON.stringify(stale)).toBe(true);
      if (!stale.ok) return;
      expect(stale.value.forgotten).toEqual([]);
      expect(stale.value.notChanged.map((folder) => folder.dir)).toEqual([
        self,
      ]);
      const kept = await a.folder.push();
      expect(kept.ok && kept.value.scan.trashed).toEqual([]);
      expect(deletesOf(a.server, held)).toBe(0);
      await heldUnsure(a);

      // The witness: read again, the folder forgets.
      const again = await bound.device.remembering(there);
      expect(again.ok, JSON.stringify(again)).toBe(true);
      if (!again.ok) return;
      const done = await bound.device.forgetRemembered(again.value);
      expect(done.ok, JSON.stringify(done)).toBe(true);
      expect(
        done.ok &&
          done.value.forgotten.map((folder) => [folder.dir, folder.released]),
      ).toEqual([[self, ["Held.md"]]]);
    } finally {
      await bound.device.close();
    }
    const sent = await a.folder.push();
    expect(sent.ok && sent.value.scan.trashed).toEqual(["Held.md"]);
    expect(deletesOf(a.server, held)).toBe(1);
  });

  it("keeps through the binding a hold made after the record it was given was read, and releases none from it", async () => {
    const held = "01a00000-0000-7000-8000-0000000035f0";
    const { a, there } = await heldForGone("forget-stale", [
      "01a00000-0000-7000-8000-0000000035ef",
      held,
    ]);
    const self = realpathSync(a.dir);
    const bound = await openBindingFolder(a);
    try {
      const before = await bound.device.remembering(there);
      expect(before.ok, JSON.stringify(before)).toBe(true);
      if (!before.ok) return;
      expect(
        before.value.folders.map((folder) => folder.held.map((f) => f.path)),
      ).toEqual([["Held.md"]]);
      // Kept, written back and deleted again: held anew, since a later time.
      const written = await a.folder.keepHeld(["Held.md"], { writeBack: true });
      expect(written.ok, JSON.stringify(written)).toBe(true);
      await deletedByHand(a);
      expect((await a.folder.push()).ok).toBe(true);
      await heldUnsure(a);
      const later = await bound.device.forgetRemembered(before.value);
      expect(later.ok, JSON.stringify(later)).toBe(true);
      expect(
        later.ok &&
          later.value.forgotten.map((folder) => [folder.dir, folder.released]),
      ).toEqual([[self, []]]);
      expect(await heldIn(a)).toEqual(["Held.md"]);
    } finally {
      await bound.device.close();
    }
    const kept = await a.folder.push();
    expect(kept.ok && kept.value.scan.trashed).toEqual([]);
    expect(deletesOf(a.server, held)).toBe(0);
    await heldUnsure(a);
  });

  it("keeps a confirmed removal held as unsure while the file's own directory cannot be read", async () => {
    const ids = [0, 1, 2, 3, 4, 5].map(
      (n) => `01a00000-0000-7000-8000-0000000035d${String(n)}`,
    );
    const { a } = await onOneMac(
      "confirm-unread-parent",
      {
        query: { types: ["core.note"] },
        removal_threshold: { files: 2, fraction: 0.25 },
      },
      { query: { types: ["core.bookmark"] } },
      {
        "core.note": ids.map((id, n) => ({
          item: { id, properties: { title: `Note ${String(n)}`, body: "b\n" } },
        })),
      },
    );
    expect((await a.folder.pull()).ok).toBe(true);
    const sub = join(a.dir, "sub");
    mkdirSync(sub);
    for (const n of [4, 5]) {
      renameSync(
        join(a.dir, `Note ${String(n)}.md`),
        join(sub, `Note ${String(n)}.md`),
      );
    }
    expect((await a.folder.scan()).ok).toBe(true);
    const back = readFileSync(join(sub, "Note 5.md"));
    for (const path of ["Note 0.md", "Note 1.md", "sub/Note 4.md"]) {
      rmSync(join(a.dir, path));
    }
    rmSync(join(sub, "Note 5.md"));
    const paused = await a.folder.push();
    expect(paused.ok && paused.value.scan.paused).toBe(4);
    writeFileSync(join(sub, "Note 5.md"), back);
    await pastTheGrace();

    chmodSync(sub, 0o000);
    try {
      const confirmed = await a.folder.confirm();
      expect(confirmed.ok, JSON.stringify(confirmed)).toBe(true);
      if (!confirmed.ok) return;
      // Read in part, the folder proves no file gone.
      expect(confirmed.value.deleted).toBe(0);
      expect(confirmed.value.unsure.map((file) => file.path)).toContain(
        "sub/Note 4.md",
      );
      const unsure = async (): Promise<void> => {
        const status = await a.folder.status();
        expect(status.ok, JSON.stringify(status)).toBe(true);
        if (!status.ok) return;
        const file = status.value.files.find(
          (entry) => entry.path === "sub/Note 4.md",
        );
        expect(
          [file?.status, file?.flag],
          "a confirmed removal held while its own directory could not be read was not shown held",
        ).toEqual(["held", "unsure"]);
      };
      await unsure();
      // A file whose own path can be read stays a removal to confirm again.
      const status = await a.folder.status();
      expect(
        status.ok &&
          status.value.files.find((entry) => entry.path === "Note 0.md")?.flag,
        "a removal the confirm could not decide dropped out of view",
      ).toBe("removal");
      expect((await a.folder.push()).ok).toBe(true);
      await unsure();
      expect(lastReport(a).problems).toContainEqual({
        code: "held_file",
        count: 2,
      });
      expect(
        ids.map((id) => deletesOf(a.server, id)),
        "a confirmed removal was trashed while the folder could not be read whole",
      ).toEqual([0, 0, 0, 0, 0, 0]);
    } finally {
      chmodSync(sub, 0o755);
    }

    // Read whole, the file put back ends its hold. A held file is no part of
    // a removal, so the two files found nowhere stay under the threshold,
    // and past the grace they are held too, since another folder is on the Mac.
    const whole = await a.folder.push();
    expect(whole.ok && whole.value.scan.paused).toBe(0);
    await pastTheGrace();
    const swept = await a.folder.push();
    expect(swept.ok, JSON.stringify(swept)).toBe(true);
    if (!swept.ok) return;
    expect(swept.value.scan.trashed).toEqual([]);
    const held = ["Note 0.md", "Note 1.md", "sub/Note 4.md"];
    expect(await heldIn(a)).toEqual(held);
    // The witness: the person's trash sends the deletes the holds kept.
    await trashHeldFiles(a, held);
    expect(ids.map((id) => deletesOf(a.server, id))).toEqual([
      1, 1, 0, 0, 1, 0,
    ]);
  });

  it("keeps a confirmed removal paused inside the rename grace while the file's own directory cannot be read", async () => {
    const ids = [0, 1, 2, 3, 4, 5].map(
      (n) => `01a00000-0000-7000-8000-0000000035e${String(n)}`,
    );
    const { a } = await onOneMac(
      "confirm-unread-grace",
      {
        query: { types: ["core.note"] },
        removal_threshold: { files: 2, fraction: 0.25 },
      },
      { query: { types: ["core.bookmark"] } },
      {
        "core.note": ids.map((id, n) => ({
          item: { id, properties: { title: `Note ${String(n)}`, body: "b\n" } },
        })),
      },
    );
    expect((await a.folder.pull()).ok).toBe(true);
    const sub = join(a.dir, "sub");
    mkdirSync(sub);
    renameSync(join(a.dir, "Note 4.md"), join(sub, "Note 4.md"));
    expect((await a.folder.scan()).ok).toBe(true);
    const gone = ["Note 0.md", "Note 1.md", "sub/Note 4.md"];
    for (const path of gone) rmSync(join(a.dir, path));
    const paused = await a.folder.push();
    expect(paused.ok && paused.value.scan.paused).toBe(3);

    chmodSync(sub, 0o000);
    try {
      // The second confirm finds no row the first left for the unread path.
      for (const confirm of ["first", "second"]) {
        const confirmed = await a.folder.confirm();
        expect(confirmed.ok, JSON.stringify(confirmed)).toBe(true);
        if (!confirmed.ok) return;
        expect(confirmed.value.deleted, confirm).toBe(0);
        expect(
          confirmed.value.unsure.find((file) => file.path === "sub/Note 4.md")
            ?.reason,
          `the ${confirm} confirm inside the rename grace decided a file whose path it could not read`,
        ).toMatch(/rename grace/);
        expect(await heldIn(a), confirm).toEqual([]);
        const status = await a.folder.status();
        expect(status.ok && status.value.paused.disk, confirm).toBe(3);
      }
      expect(ids.map((id) => deletesOf(a.server, id))).toEqual([
        0, 0, 0, 0, 0, 0,
      ]);
    } finally {
      chmodSync(sub, 0o755);
    }

    // The witness: read whole and past the grace, a confirm decides the
    // files, held since another folder is on the Mac.
    expect((await a.folder.push()).ok).toBe(true);
    await pastTheGrace();
    expect((await a.folder.push()).ok).toBe(true);
    const decided = await a.folder.confirm();
    expect(decided.ok, JSON.stringify(decided)).toBe(true);
    expect(await heldIn(a)).toEqual(gone);
    await trashHeldFiles(a, gone);
    expect(ids.map((id) => deletesOf(a.server, id))).toEqual([
      1, 1, 0, 0, 1, 0,
    ]);
  });

  it("holds a delete while another folder cannot be read whole", async () => {
    const gone = "01a00000-0000-7000-8000-0000000040f1";
    const { a, b } = await onOneMac(
      "partial-walk",
      { query: { types: ["core.note"] } },
      { query: { types: ["core.bookmark"] } },
      {
        "core.note": [
          { item: { id: gone, properties: { title: "Gone", body: "g\n" } } },
        ],
      },
    );
    expect((await a.folder.pull()).ok).toBe(true);
    const shut = join(b.dir, "Shut");
    mkdirSync(shut);
    chmodSync(shut, 0o000);
    try {
      rmSync(join(a.dir, "Gone.md"));
      expect((await a.folder.push()).ok).toBe(true);
      await pastTheGrace();
      const held = await a.folder.push();
      expect(held.ok, JSON.stringify(held)).toBe(true);
      if (!held.ok) return;
      expect(
        deletesOf(a.server, gone),
        "a missing file was trashed while part of another folder could not be read, where it may sit",
      ).toBe(0);
      expect(held.value.scan.unsure.map((file) => file.path)).toEqual([
        "Gone.md",
      ]);
    } finally {
      chmodSync(shut, 0o755);
    }
    const swept = await a.folder.push();
    expect(swept.ok && swept.value.scan.trashed).toEqual([]);
    expect(await heldIn(a)).toEqual(["Gone.md"]);
    await trashHeldFiles(a, ["Gone.md"]);
    expect(deletesOf(a.server, gone)).toBe(1);
  });

  it("holds a delete whose file moved to another folder beside a copy of it", async () => {
    const moved = "01a00000-0000-7000-8000-0000000040f5";
    const copied = "01a00000-0000-7000-8000-0000000040f6";
    const { a, b } = await onOneMac(
      "moved-beside-copy",
      { query: { types: ["core.note"] } },
      { query: { types: ["core.bookmark"] } },
      {
        "core.note": [
          { item: { id: moved, properties: { title: "Moved", body: "m\n" } } },
          {
            item: { id: copied, properties: { title: "Copied", body: "c\n" } },
          },
        ],
      },
    );
    expect((await a.folder.pull()).ok).toBe(true);
    renameSync(join(a.dir, "Moved.md"), join(b.dir, "Moved.md"));
    cpSync(join(a.dir, "Copied.md"), join(b.dir, "Copy.md"));
    renameSync(join(a.dir, "Copied.md"), join(b.dir, "Copied.md"));
    expect((await a.folder.push()).ok).toBe(true);
    await pastTheGrace();
    const swept = await a.folder.push();
    expect(swept.ok, JSON.stringify(swept)).toBe(true);
    if (!swept.ok) return;
    // The witness: the same sweep finds the note moved alone.
    expect(swept.value.scan.moved_away).toBe(1);
    expect(
      swept.value.scan.unsure.map((file) => file.path),
      "a moved file was told from a copy of it in the same folder",
    ).toEqual(["Copied.md"]);
    expect(await heldIn(a)).toEqual(["Copied.md"]);
    expect([moved, copied].map((id) => deletesOf(a.server, id))).toEqual([
      0, 0,
    ]);
  });

  it("holds a delete whose file moved into another folder that cannot be read whole", async () => {
    const gone = "01a00000-0000-7000-8000-0000000040f7";
    const { a, b } = await onOneMac(
      "moved-partial-walk",
      { query: { types: ["core.note"] } },
      { query: { types: ["core.bookmark"] } },
      {
        "core.note": [
          { item: { id: gone, properties: { title: "Gone", body: "g\n" } } },
        ],
      },
    );
    expect((await a.folder.pull()).ok).toBe(true);
    const shut = join(b.dir, "Shut");
    mkdirSync(shut);
    renameSync(join(a.dir, "Gone.md"), join(b.dir, "Gone.md"));
    expect((await a.folder.push()).ok).toBe(true);
    await pastTheGrace();
    chmodSync(shut, 0o000);
    try {
      const held = await a.folder.push();
      expect(held.ok, JSON.stringify(held)).toBe(true);
      if (!held.ok) return;
      expect(
        held.value.scan.moved_away,
        "a move was told from a folder read only in part, which may hold another file with its id",
      ).toBe(0);
      expect(held.value.scan.unsure.map((file) => file.path)).toEqual([
        "Gone.md",
      ]);
    } finally {
      chmodSync(shut, 0o755);
    }
    // The witness: read whole, the other folder shows the file moved.
    const settled = await a.folder.trashHeld(["Gone.md"]);
    expect(settled.ok && settled.value.moved).toEqual(["Gone.md"]);
    expect(deletesOf(a.server, gone)).toBe(0);
  });

  it("keeps a held delete whose file came back and went again while its directory could not be read, until the person trashes it", async () => {
    const gone = "01a00000-0000-7000-8000-0000000040f3";
    const { a, b } = await onOneMac(
      "unread-grace",
      { query: { types: ["core.note"] } },
      { query: { types: ["core.bookmark"] } },
      {
        "core.note": [
          { item: { id: gone, properties: { title: "Gone", body: "g\n" } } },
        ],
      },
    );
    expect((await a.folder.pull()).ok).toBe(true);
    const sub = join(a.dir, "sub");
    mkdirSync(sub);
    const file = join(sub, "Gone.md");
    renameSync(join(a.dir, "Gone.md"), file);
    expect((await a.folder.scan()).ok).toBe(true);
    const bytes = readFileSync(file);
    const shut = join(b.dir, "Shut");
    mkdirSync(shut);
    chmodSync(shut, 0o000);
    try {
      rmSync(file);
      expect((await a.folder.push()).ok).toBe(true);
      await pastTheGrace();
      const held = await a.folder.push();
      expect(held.ok && held.value.scan.unsure.map((it) => it.path)).toEqual([
        "sub/Gone.md",
      ]);
      // Back while its directory cannot be read, and the grace runs out.
      writeFileSync(file, bytes);
      chmodSync(sub, 0o000);
      try {
        const unread = await a.folder.push();
        expect(
          unread.ok && unread.value.scan.directories.map((dir) => dir.path),
        ).toEqual(["sub"]);
        await pastTheGrace();
      } finally {
        chmodSync(sub, 0o755);
      }
    } finally {
      chmodSync(shut, 0o755);
    }
    rmSync(file);
    const again = await a.folder.push();
    expect(again.ok, JSON.stringify(again)).toBe(true);
    expect(
      deletesOf(a.server, gone),
      "a delete was sent at once for a file a pass could not see come back and go again",
    ).toBe(0);
    await pastTheGrace();
    const swept = await a.folder.push();
    expect(swept.ok && swept.value.scan.trashed).toEqual([]);
    expect(await heldIn(a)).toEqual(["sub/Gone.md"]);
    // The witness: the person's trash sends the delete the hold kept.
    await trashHeldFiles(a, ["sub/Gone.md"]);
    expect(deletesOf(a.server, gone)).toBe(1);
  });

  it("keeps two folders' files for one item editable", async () => {
    const shared = {
      id: "01a00000-0000-7000-8000-0000000024a1",
      properties: { title: "Shared", body: "first\n" },
    };
    const { a, b } = await onOneMac(
      "two-files",
      { query: { types: ["core.note"] } },
      { query: { types: ["core.note"] } },
      { "core.note": [{ item: shared }] },
    );
    expect((await a.folder.pull()).ok).toBe(true);
    expect((await b.folder.pull()).ok).toBe(true);
    expect(idIn(a, "Shared.md")).toBe(shared.id);
    expect(idIn(b, "Shared.md")).toBe(shared.id);

    writeFileSync(
      join(a.dir, "Shared.md"),
      read(a, "Shared.md").replace("first\n", "from the first folder\n"),
    );
    expect((await a.folder.push()).ok).toBe(true);
    expect((await b.folder.push()).ok).toBe(true);
    expect(read(b, "Shared.md")).toContain("from the first folder\n");

    writeFileSync(
      join(b.dir, "Shared.md"),
      read(b, "Shared.md").replace(
        "from the first folder\n",
        "from the other folder\n",
      ),
    );
    expect((await b.folder.push()).ok).toBe(true);
    expect((await a.folder.push()).ok).toBe(true);
    expect(read(a, "Shared.md")).toContain("from the other folder\n");
    expect(
      sentUpdates(a)
        .filter((sent) => sent.id === shared.id)
        .map((sent) => (sent.body.properties as { body?: string }).body),
      "an edit in one of the two files did not reach the item",
    ).toEqual(["from the first folder\n", "from the other folder\n"]);

    // Each folder owns its copy before either file disappears.
    rmSync(join(a.dir, "Shared.md"));
    expect((await a.folder.push()).ok).toBe(true);
    await pastTheGrace();
    const swept = await a.folder.push();
    expect(swept.ok, JSON.stringify(swept)).toBe(true);
    if (!swept.ok) return;
    expect(swept.value.scan.moved_away).toBe(0);
    expect(deletesOf(a.server, shared.id)).toBe(0);
    expect(await heldIn(a)).toEqual(["Shared.md"]);
    const trashed = await a.folder.trashHeld(["Shared.md"]);
    expect(trashed.ok, JSON.stringify(trashed)).toBe(true);
    expect(
      trashed.ok && [trashed.value.trashed, trashed.value.moved],
      "the other folder's file of one item two folders hold was taken for this one moved",
    ).toEqual([["Shared.md"], []]);
    expect((await a.folder.push()).ok).toBe(true);
    expect(deletesOf(a.server, shared.id)).toBe(1);
  });

  it("finds a file moved into a dot-led directory the other folder includes", async () => {
    const moved = "01a00000-0000-7000-8000-0000000018b1";
    const deleted = "01a00000-0000-7000-8000-0000000018b2";
    const { a, b } = await onOneMac(
      "move-dot-led",
      { query: { types: ["core.note"] } },
      { query: { types: ["core.bookmark"] }, include: [".notes/"] },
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
    mkdirSync(join(b.dir, ".notes"), { recursive: true });
    renameSync(join(a.dir, "Moved.md"), join(b.dir, ".notes", "Moved.md"));
    rmSync(join(a.dir, "Deleted.md"));
    expect((await a.folder.push()).ok).toBe(true);
    await pastTheGrace();
    const swept = await a.folder.push();
    expect(swept.ok, JSON.stringify(swept)).toBe(true);
    if (!swept.ok) return;
    expect(
      deletesOf(a.server, moved),
      "a file moved into a dot-led directory the other folder includes was read as a delete",
    ).toBe(0);
    expect(swept.value.scan.moved_away).toBe(1);
    // The witness: the same sweep finds no move for the file deleted for real.
    expect(swept.value.scan.unsure.map((file) => file.path)).toEqual([
      "Deleted.md",
    ]);
    expect(deletesOf(a.server, deleted)).toBe(0);
  });

  it("looks for a paused removal's files in the other folders before confirming it", async () => {
    const ids = [0, 1, 2, 3, 4, 5].map(
      (n) => `01a00000-0000-7000-8000-0000000017${String(n).padStart(2, "0")}`,
    );
    const { a, b } = await onOneMac(
      "confirm-looks",
      {
        query: { types: ["core.note"] },
        removal_threshold: { files: 2, fraction: 0.25 },
      },
      { query: { types: ["core.bookmark"] } },
      {
        "core.note": ids.map((id, n) => ({
          item: { id, properties: { title: `Note ${String(n)}`, body: "b\n" } },
        })),
      },
    );
    expect((await a.folder.pull()).ok).toBe(true);
    // Three moved to the other folder and one deleted: a large removal.
    for (const n of [0, 1, 2]) {
      renameSync(
        join(a.dir, `Note ${String(n)}.md`),
        join(b.dir, `Note ${String(n)}.md`),
      );
    }
    rmSync(join(a.dir, "Note 3.md"));
    const paused = await a.folder.push();
    expect(paused.ok && paused.value.scan.paused).toBe(4);
    await pastTheGrace();

    const confirmed = await a.folder.confirm();
    expect(confirmed.ok, JSON.stringify(confirmed)).toBe(true);
    if (!confirmed.ok) return;
    expect(
      [confirmed.value.moved, confirmed.value.deleted],
      "a confirmed removal trashed files another folder on the Mac now holds",
    ).toEqual([3, 0]);
    // The file found nowhere could still have gone where no folder reads.
    expect(confirmed.value.unsure.map((file) => file.path)).toEqual([
      "Note 3.md",
    ]);
    expect((await a.folder.push()).ok).toBe(true);
    expect(await heldIn(a)).toEqual(["Note 3.md"]);
    // The witness: the person's trash sends the delete the moves did not.
    await trashHeldFiles(a, ["Note 3.md"]);
    expect(deletesOf(a.server, ids[3]!)).toBe(1);
    for (const n of [0, 1, 2]) expect(deletesOf(a.server, ids[n]!)).toBe(0);
  });

  it("keeps a removal confirmed inside the rename grace paused, and lets it go once the grace is over", async () => {
    const ids = [0, 1, 2].map(
      (n) => `01a00000-0000-7000-8000-0000000017f${String(n)}`,
    );
    harness = await folderHarness("confirm-in-grace", {
      settings: {
        query: { types: ["core.note"] },
        removal_threshold: { files: 2, fraction: 0.25 },
      },
      items: {
        "core.note": ids.map((id, n) => ({
          item: { id, properties: { title: `Note ${String(n)}`, body: "b\n" } },
        })),
      },
    });
    const a = harness;
    scriptFolderWrites(a);
    expect((await a.folder.pull()).ok).toBe(true);
    for (const n of [0, 1, 2]) rmSync(join(a.dir, `Note ${String(n)}.md`));
    const paused = await a.folder.push();
    expect(paused.ok && paused.value.scan.paused).toBe(3);

    const early = await a.folder.confirm();
    expect(early.ok, JSON.stringify(early)).toBe(true);
    if (!early.ok) return;
    expect(
      early.value.deleted,
      "a confirm inside the rename grace sent deletes a move could still explain",
    ).toBe(0);
    expect(early.value.unsure.map((file) => file.reason)).toEqual(
      ids.map(() => expect.stringMatching(/less than the rename grace ago/)),
    );
    const still = await a.folder.status();
    expect(
      still.ok && still.value.paused.disk,
      "a confirm inside the rename grace ended the pause",
    ).toBe(3);
    expect((await a.folder.push()).ok).toBe(true);
    for (const id of ids) expect(deletesOf(a.server, id)).toBe(0);

    await pastTheGrace();
    const confirmed = await a.folder.confirm();
    expect(confirmed.ok, JSON.stringify(confirmed)).toBe(true);
    expect(confirmed.ok && confirmed.value.deleted).toBe(3);
    expect((await a.folder.push()).ok).toBe(true);
    for (const id of ids) expect(deletesOf(a.server, id)).toBe(1);
  });

  it("trashes no item of a confirmed removal that another device changed since its file went, and writes the file back", async () => {
    const ids = [0, 1, 2, 3, 4, 5].map(
      (n) => `01a00000-0000-7000-8000-0000000043e${String(n)}`,
    );
    // Alone on the Mac, so a removal found nowhere is a delete.
    const edges = new EdgeDoor();
    harness = await folderHarness("confirm-changed-alone", {
      settings: {
        query: { types: ["core.note"] },
        removal_threshold: { files: 2, fraction: 0.25 },
      },
      items: {
        "core.note": ids.map((id, n) => ({
          item: { id, properties: { title: `Note ${String(n)}`, body: "b\n" } },
        })),
      },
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
    for (const n of [0, 1, 2]) rmSync(join(a.dir, `Note ${String(n)}.md`));
    const paused = await a.folder.push();
    expect(paused.ok && paused.value.scan.paused).toBe(3);
    edges.logItem(
      "item.updated",
      door!.update(ids[0]!, {
        properties: { notes: "their annotation" },
        version: 1,
      }),
    );
    const heard = await a.folder.device().catchUp();
    expect(heard.ok && heard.value.applied).toBe(1);
    await pastTheGrace();

    const confirmed = await a.folder.confirm();
    expect(confirmed.ok, JSON.stringify(confirmed)).toBe(true);
    if (!confirmed.ok) return;
    // The witness: the two nobody changed are trashed by the same confirm.
    expect(confirmed.value.deleted).toBe(2);
    const pulled = await a.folder.push();
    expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
    if (!pulled.ok) return;
    for (const n of [1, 2]) expect(deletesOf(a.server, ids[n]!)).toBe(1);
    expect(
      deletesOf(a.server, ids[0]!),
      "a confirmed removal trashed an item another device changed since its file went",
    ).toBe(0);
    expect(pulled.value.pull?.revived).toBe(1);
    expect(read(a, "Note 0.md")).toContain("their annotation");
  });

  it("holds the files of a confirmed removal it cannot tell from a move while another folder is paused, until the person trashes them", async () => {
    const ids = [0, 1, 2, 3].map(
      (n) => `01a00000-0000-7000-8000-0000000043f${String(n)}`,
    );
    const { a, b } = await onOneMac(
      "confirm-peer-paused",
      {
        query: { types: ["core.note"] },
        removal_threshold: { files: 1, fraction: 0.25 },
      },
      { query: { types: ["core.bookmark"] } },
      {
        "core.note": ids.map((id, n) => ({
          item: { id, properties: { title: `Note ${String(n)}`, body: "b\n" } },
        })),
      },
    );
    expect((await a.folder.pull()).ok).toBe(true);
    const names = ["Note 0.md", "Note 1.md"];
    for (const name of names) rmSync(join(a.dir, name));
    const paused = await a.folder.push();
    expect(paused.ok && paused.value.scan.paused).toBe(2);
    await pastTheGrace();
    expect((await b.folder.pause()).ok).toBe(true);

    const confirmed = await a.folder.confirm();
    expect(confirmed.ok, JSON.stringify(confirmed)).toBe(true);
    if (!confirmed.ok) return;
    expect(confirmed.value.deleted).toBe(0);
    expect(confirmed.value.unsure.map((file) => file.path).sort()).toEqual(
      names,
    );
    expect((await a.folder.push()).ok).toBe(true);
    for (const id of ids.slice(0, 2)) {
      expect(
        deletesOf(a.server, id),
        "a confirmed removal trashed a note that may have moved into a paused folder",
      ).toBe(0);
    }
    expect(await heldIn(a)).toEqual(names);

    // The witness: the person's trash sends both deletes.
    expect((await b.folder.resume()).ok).toBe(true);
    await trashHeldFiles(a, names);
    for (const id of ids.slice(0, 2)) expect(deletesOf(a.server, id)).toBe(1);
  });

  it("finds a confirmed removal's moved files while another folder holds files that are not text, and holds the rest", async () => {
    const ids = [0, 1, 2, 3, 4, 5].map(
      (n) => `01a00000-0000-7000-8000-0000000018${String(n).padStart(2, "0")}`,
    );
    const { a, b } = await onOneMac(
      "confirm-not-text",
      {
        query: { types: ["core.note"] },
        removal_threshold: { files: 2, fraction: 0.25 },
      },
      { query: { types: ["core.bookmark"] } },
      {
        "core.note": ids.map((id, n) => ({
          item: { id, properties: { title: `Note ${String(n)}`, body: "b\n" } },
        })),
      },
    );
    expect((await a.folder.pull()).ok).toBe(true);
    // Untidy files in the other folder: UTF-16 with and without a byte-order
    // mark, and Latin-1.
    const wide = "---\nmarfa_id: not-ours\n---\nwide\n";
    writeFileSync(
      join(b.dir, "utf16.md"),
      Buffer.concat([Buffer.from([0xff, 0xfe]), Buffer.from(wide, "utf16le")]),
    );
    writeFileSync(join(b.dir, "bare-utf16.md"), Buffer.from(wide, "utf16le"));
    writeFileSync(
      join(b.dir, "latin1.md"),
      Buffer.from("---\ntitle: Café\n---\nun café\n", "latin1"),
    );
    for (const n of [0, 1]) {
      renameSync(
        join(a.dir, `Note ${String(n)}.md`),
        join(b.dir, `Note ${String(n)}.md`),
      );
    }
    for (const n of [2, 3]) rmSync(join(a.dir, `Note ${String(n)}.md`));
    const paused = await a.folder.push();
    expect(paused.ok && paused.value.scan.paused).toBe(4);
    await pastTheGrace();

    const confirmed = await a.folder.confirm();
    expect(confirmed.ok, JSON.stringify(confirmed)).toBe(true);
    if (!confirmed.ok) return;
    expect(
      [confirmed.value.moved, confirmed.value.deleted],
      "a file in another folder that is not text kept the moves from being found",
    ).toEqual([2, 0]);
    expect(confirmed.value.unsure.map((file) => file.path).sort()).toEqual([
      "Note 2.md",
      "Note 3.md",
    ]);
    for (const held of confirmed.value.unsure) {
      expect(
        held.reason,
        "a file in another folder that is not text was read as an unreadable folder",
      ).toMatch(/^another folder is on this computer, at /);
    }
    expect((await a.folder.push()).ok).toBe(true);
    for (const id of ids) expect(deletesOf(a.server, id)).toBe(0);
  });

  it("trashes an unchanged file item's missing file from a scan with no server, whose bytes it no longer holds", async () => {
    // `folders scan` reaches no server, and a pull keeps no blob it wrote,
    // so only what the binding recorded tells whether the item changed.
    const kept = "01a00000-0000-7000-8000-0000000044b1";
    const gone = "01a00000-0000-7000-8000-0000000044b2";
    const bytesOf = (name: string) => Buffer.from(`the bytes of ${name}\n`);
    const rows = [
      [kept, "kept.png"],
      [gone, "photo.png"],
    ] as const;
    harness = await folderHarness("scan-trashes-file-item", {
      settings: { query: { types: ["core.file.image"] } },
      items: {
        "core.file.image": rows.map(([id, name]) => ({
          item: {
            id,
            type: "core.file.image",
            properties: {
              title: name,
              blob_ref: hashOf(bytesOf(name)),
              mime_type: "image/png",
            },
          },
        })),
      },
    });
    const a = harness;
    scriptFolderWrites(a);
    for (const [, name] of rows) scriptBlob(a.server, bytesOf(name));
    expect((await a.folder.pull()).ok).toBe(true);
    expect(readFileSync(join(a.dir, "photo.png"))).toEqual(
      bytesOf("photo.png"),
    );
    rmSync(join(a.dir, "photo.png"));
    // A push here would fetch the bytes again, so only scans see it go.
    const from = a.server.requests.length;
    const missing = await a.folder.scan();
    expect(missing.ok && missing.value.missing).toBe(1);
    await pastTheGrace();
    const scanned = await a.folder.scan();
    expect(scanned.ok, JSON.stringify(scanned)).toBe(true);
    if (!scanned.ok) return;
    expect(
      a.server.requests.length,
      "a standalone scan reached the server",
    ).toBe(from);
    expect(
      scanned.value.trashed,
      "an unchanged file item's missing file was read as changed elsewhere",
    ).toEqual(["photo.png"]);
    expect((await a.folder.push()).ok).toBe(true);
    expect([deletesOf(a.server, gone), deletesOf(a.server, kept)]).toEqual([
      1, 0,
    ]);
    expect(existsSync(join(a.dir, "photo.png"))).toBe(false);
  });

  it("trashes a deleted file item where the Mac has no other folder, though another file in its folder has its bytes", async () => {
    const kept = "01a00000-0000-7000-8000-0000000044b3";
    const gone = "01a00000-0000-7000-8000-0000000044b4";
    const bytes = Buffer.from("the same bytes\n");
    const rows = [
      [kept, "kept.png"],
      [gone, "photo.png"],
    ] as const;
    harness = await folderHarness("scan-trashes-duplicate-bytes", {
      settings: { query: { types: ["core.file.image"] } },
      items: {
        "core.file.image": rows.map(([id, name]) => ({
          item: {
            id,
            type: "core.file.image",
            properties: {
              title: name,
              blob_ref: hashOf(bytes),
              mime_type: "image/png",
            },
          },
        })),
      },
    });
    const a = harness;
    scriptFolderWrites(a);
    scriptBlob(a.server, bytes);
    expect((await a.folder.pull()).ok).toBe(true);
    expect(readFileSync(join(a.dir, "kept.png"))).toEqual(bytes);
    rmSync(join(a.dir, "photo.png"));
    const missing = await a.folder.scan();
    expect(missing.ok && missing.value.missing).toBe(1);
    await pastTheGrace();
    const scanned = await a.folder.scan();
    expect(scanned.ok, JSON.stringify(scanned)).toBe(true);
    if (!scanned.ok) return;
    expect(
      scanned.value.trashed,
      "a file in the same folder with the missing file's bytes was taken for where it went",
    ).toEqual(["photo.png"]);
    expect((await a.folder.push()).ok).toBe(true);
    expect([deletesOf(a.server, gone), deletesOf(a.server, kept)]).toEqual([
      1, 0,
    ]);
  });

  it("holds a confirmed removal of file items while another folder is on the Mac, and sends their deletes without pausing again once the person trashes them", async () => {
    const files = [0, 1, 2, 3].map(
      (n) =>
        [
          `01a00000-0000-7000-8000-0000000044c${String(n)}`,
          `photo ${String(n)}.png`,
        ] as const,
    );
    const bytesOf = (name: string) => Buffer.from(`the bytes of ${name}\n`);
    const { a, b } = await onOneMac(
      "confirm-file-items",
      {
        query: { types: ["core.file.image"] },
        removal_threshold: { files: 2, fraction: 0.25 },
      },
      { query: { types: ["core.bookmark"] } },
      {
        "core.file.image": files.map(([id, name]) => ({
          item: {
            id,
            type: "core.file.image",
            properties: {
              title: name,
              blob_ref: hashOf(bytesOf(name)),
              mime_type: "image/png",
            },
          },
        })),
      },
    );
    for (const [, name] of files) scriptBlob(a.server, bytesOf(name));
    expect((await a.folder.pull()).ok).toBe(true);
    expect((await b.folder.pull()).ok).toBe(true);
    const removed = files.slice(0, 3);
    const names = removed.map(([, name]) => name);
    for (const name of names) rmSync(join(a.dir, name));
    // Paused by a scan, which fetches nothing, as `folders confirm` does not.
    const from = a.server.requests.length;
    const paused = await a.folder.scan();
    expect(paused.ok && paused.value.paused).toBe(3);
    await pastTheGrace();

    const confirmed = await a.folder.confirm();
    expect(confirmed.ok, JSON.stringify(confirmed)).toBe(true);
    if (!confirmed.ok) return;
    expect(
      confirmed.value.deleted,
      "a confirmed removal of file items that may have moved to the other folder was deleted",
    ).toBe(0);
    expect(confirmed.value.unsure.map((held) => held.path).sort()).toEqual(
      names,
    );
    for (const held of confirmed.value.unsure) {
      expect(held.reason).toMatch(/^another folder is on this computer, at /);
    }
    expect(
      a.server.requests.length,
      "a scan or a confirm reached the server",
    ).toBe(from);
    const pushed = await a.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    if (!pushed.ok) return;
    expect(pushed.value.scan.paused, "the confirmed removal paused again").toBe(
      0,
    );
    expect(files.map(([id]) => deletesOf(a.server, id))).toEqual([0, 0, 0, 0]);
    expect(await heldIn(a)).toEqual(names);

    await trashHeldFiles(a, names);
    expect(files.map(([id]) => deletesOf(a.server, id))).toEqual([1, 1, 1, 0]);
    for (const name of names) {
      expect(existsSync(join(a.dir, name)), `${name} was written back`).toBe(
        false,
      );
    }
  });

  it("holds a file that is not text on its own, and takes it in once it can be read", async () => {
    const gone = "01a00000-0000-7000-8000-000000001841";
    const kept = "01a00000-0000-7000-8000-000000001842";
    const { a, b } = await onOneMac(
      "not-text-alone",
      { query: { types: ["core.note"] } },
      { query: { types: ["core.bookmark"] } },
      {
        "core.note": [
          { item: { id: gone, properties: { title: "Gone", body: "g\n" } } },
          { item: { id: kept, properties: { title: "Kept", body: "k\n" } } },
        ],
      },
    );
    expect((await a.folder.pull()).ok).toBe(true);
    const wide = Buffer.from("---\ntitle: Wide\n---\nwide\n", "utf16le");
    writeFileSync(join(b.dir, "wide.md"), wide);
    writeFileSync(join(a.dir, "wide.md"), wide);
    rmSync(join(a.dir, "Gone.md"));
    writeFileSync(
      join(a.dir, "Kept.md"),
      readFileSync(join(a.dir, "Kept.md"), "utf8").replace("k\n", "edited\n"),
    );
    expect((await a.folder.push()).ok).toBe(true);
    await pastTheGrace();
    const swept = await a.folder.push();
    expect(swept.ok, JSON.stringify(swept)).toBe(true);
    if (!swept.ok) return;
    // Held only because another folder is on the Mac, not for a read error.
    expect(deletesOf(a.server, gone)).toBe(0);
    expect(
      swept.value.scan.unsure.map((file) => [file.path, file.reason]),
      "a file that is not text, in this folder or the other, was read as a folder that cannot be read",
    ).toEqual([
      [
        "Gone.md",
        `another folder is on this computer, at ${realpathSync(b.dir)}, so Marfa cannot tell its delete from a move into it`,
      ],
    ]);
    expect(sentUpdates(a).map((sent) => sent.id)).toEqual([kept]);
    expect(
      swept.value.scan.flagged.filter((file) => file.path === "wide.md"),
      "the file that is not text is reported once",
    ).toHaveLength(1);
    expect(readFileSync(join(a.dir, "wide.md"))).toEqual(wide);
    expect(readFileSync(join(b.dir, "wide.md"))).toEqual(wide);

    // Saved as UTF-8, it is sent as any new file is.
    const before = sentTitles(a).length;
    put(a, "wide.md", "---\ntitle: Wide\n---\nwide\n");
    expect((await a.folder.push()).ok).toBe(true);
    expect(sentTitles(a).slice(before)).toEqual(["Wide"]);
  });

  it("keeps a file moved to another folder and saved again as UTF-16", async () => {
    const moved = "01a00000-0000-7000-8000-000000001851";
    const gone = "01a00000-0000-7000-8000-000000001852";
    const { a, b } = await onOneMac(
      "move-utf16",
      { query: { types: ["core.note"] } },
      { query: { types: ["core.bookmark"] } },
      {
        "core.note": [
          { item: { id: moved, properties: { title: "Moved", body: "m\n" } } },
          { item: { id: gone, properties: { title: "Gone", body: "g\n" } } },
        ],
      },
    );
    expect((await a.folder.pull()).ok).toBe(true);
    // Saved again by an editor, so neither the file's identity nor its bytes
    // are the ones this folder knew; only its id says where it came from.
    const text = readFileSync(join(a.dir, "Moved.md"), "utf8");
    expect(text).toContain(`marfa_id: ${moved}`);
    rmSync(join(a.dir, "Moved.md"));
    rmSync(join(a.dir, "Gone.md"));
    const target = join(b.dir, "Moved.md");
    const wide = Buffer.concat([
      Buffer.from([0xff, 0xfe]),
      Buffer.from(text, "utf16le"),
    ]);
    writeFileSync(target, wide);

    expect((await a.folder.push()).ok).toBe(true);
    await pastTheGrace();
    const swept = await a.folder.push();
    expect(swept.ok, JSON.stringify(swept)).toBe(true);
    if (!swept.ok) return;
    expect(
      [deletesOf(a.server, moved), swept.value.scan.moved_away],
      "a file moved and saved as UTF-16 was taken for deleted",
    ).toEqual([0, 1]);
    // The witness: the file lost for good is no move, and the person's
    // trash sends its delete.
    expect(swept.value.scan.unsure.map((file) => file.path)).toEqual([
      "Gone.md",
    ]);
    await trashHeldFiles(a, ["Gone.md"]);
    expect(deletesOf(a.server, gone)).toBe(1);
    expect(deletesOf(a.server, moved)).toBe(0);

    const held = await b.folder.push();
    expect(held.ok, JSON.stringify(held)).toBe(true);
    if (!held.ok) return;
    expect(
      held.value.scan.flagged.filter((file) => file.path === "Moved.md"),
      "the other folder did not hold the file that is not text on its own",
    ).toHaveLength(1);
    expect(sentTitles(b)).toEqual([]);
    expect(readFileSync(target)).toEqual(wide);
  });
});
