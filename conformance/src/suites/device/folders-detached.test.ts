import { spawnSync } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  readdirSync,
  renameSync,
  rmSync,
  symlinkSync,
  utimesSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import {
  copyItemEvent,
  wireItem,
  type WireItemOptions,
} from "../../device/marfa-answers.js";
import { pastTheGrace } from "../../utils/core-waits.js";
import { ON_MACOS } from "../../utils/platform.js";
import { detachImage, detachImageAtCleanup } from "../../utils/temp-folder.js";
import {
  createsSince,
  deletesOf,
  heldIn,
  oneMacKeeping,
} from "./folders-one-mac.shared.js";
import {
  EdgeDoor,
  idIn,
  lastReport,
  scriptFolderWrites,
} from "./folders.shared.js";
import { folderHarness, type FolderHarness } from "./harness.js";

let harness: FolderHarness | undefined;
let second: FolderHarness | undefined;
let edges: EdgeDoor;

afterEach(async () => {
  await harness?.stop();
  await second?.stop();
  harness = undefined;
  second = undefined;
});

const NOTES: WireItemOptions[] = ["Kept", "Archived", "Older"].map(
  (title, at) => ({
    id: `01a00000-0000-7000-8000-00000000d0${at}1`,
    properties: { title, body: `${title} words\n` },
  }),
);
const ARCHIVED = ["Archive/Archived.md", "Archive/Older.md"];

async function synced(
  label: string,
  settings: Record<string, unknown> = {},
): Promise<FolderHarness> {
  edges = new EdgeDoor();
  harness = await folderHarness(label, {
    settings: { query: { types: ["core.note"] }, ...settings },
    items: { "core.note": NOTES.map((item) => ({ item })) },
    events: [edges.stream()],
  });
  scriptFolderWrites(harness, { edges });
  expect((await harness.folder.pull()).ok).toBe(true);
  return harness;
}

function archive(h: FolderHarness): void {
  mkdirSync(join(h.dir, "Archive"), { recursive: true });
  for (const path of ARCHIVED) {
    renameSync(join(h.dir, path.split("/")[1]!), join(h.dir, path));
  }
}

async function pushed(h: FolderHarness) {
  const push = await h.folder.push();
  expect(push.ok, JSON.stringify(push)).toBe(true);
  if (!push.ok) throw new Error("the push failed");
  return push.value.scan;
}

async function sweptTwice(h: FolderHarness) {
  await pushed(h);
  await pastTheGrace();
  return pushed(h);
}

interface Disk {
  attach(at?: string, disk?: string): void;
  detach(at?: string): void;
  mount: string;
}

// With the archived notes moved onto it.
function diskAtArchive(h: FolderHarness): Disk {
  const mount = join(h.dir, "Archive");
  const image = (disk: string) => `${h.dir}-${disk}.sparseimage`;
  const hdiutil = (...args: string[]) => {
    const ran = spawnSync("hdiutil", args);
    expect(ran.status, String(ran.stderr)).toBe(0);
  };
  const attach = (at = mount, disk = "own") => {
    if (!existsSync(image(disk))) {
      hdiutil(
        ...["create", "-size", "64m", "-type", "SPARSE", "-fs", "APFS"],
        ...["-volname", `conformance-${disk}`, image(disk)],
      );
    }
    mkdirSync(at, { recursive: true });
    hdiutil("attach", image(disk), "-mountpoint", at, "-nobrowse");
    detachImageAtCleanup(at);
  };
  attach();
  for (const path of ARCHIVED) {
    const [, name] = path.split("/");
    spawnSync("mv", [join(h.dir, name!), join(h.dir, path)]);
  }
  return { attach, detach: (at = mount) => detachImage(at), mount };
}

async function expectHeld(h: FolderHarness): Promise<void> {
  const scan = await sweptTwice(h);
  expect(scan.trashed).toEqual([]);
  const listed = [["Archive", "away"]];
  expect(scan.directories.map((dir) => [dir.path, dir.flag])).toEqual(listed);
  const named = ARCHIVED.map((path) => [path, "Archive"]);
  expect(scan.unsure.map((file) => [file.path, file.directory])).toEqual(named);
  const held = await h.folder.held();
  expect(
    held.ok && held.value.held.map((file) => [file.path, file.directory]),
  ).toEqual(named);
  const status = await h.folder.status();
  if (!status.ok) throw new Error(JSON.stringify(status));
  expect(status.value.directories.map((dir) => [dir.path, dir.flag])).toEqual(
    listed,
  );
  expect(
    status.value.files
      .filter((file) => file.status === "held")
      .map((file) => [file.path, file.directory]),
  ).toEqual(named);
}

function linked(h: FolderHarness): { inside: string; outside: string } {
  const inside = join(h.dir, "Archive");
  const outside = `${h.dir}-moved`;
  renameSync(inside, outside);
  symlinkSync(outside, inside);
  return { inside, outside };
}

async function expectBack(h: FolderHarness, sent: number): Promise<void> {
  expect((await sweptTwice(h)).directories).toEqual([]);
  expect(await heldIn(h)).toEqual([]);
  expect(createsSince(h.server, sent)).toEqual([]);
  expect(ARCHIVED.map((path) => idIn(h, path))).toEqual(
    NOTES.slice(1).map((note) => note.id),
  );
}

describe("files missing from their paths", () => {
  it("holds the notes of a directory replaced by a symbolic link until the directory is back", async () => {
    const h = await synced("detached-link");
    archive(h);
    await pushed(h);
    const sent = h.server.requests.length;
    const { inside, outside } = linked(h);
    await expectHeld(h);

    rmSync(inside);
    expect((await sweptTwice(h)).trashed).toEqual([]);
    expect(await heldIn(h)).toEqual(ARCHIVED);
    renameSync(outside, inside);
    await expectBack(h, sent);

    // The witness: the same directory removed for real.
    rmSync(inside, { recursive: true });
    expect((await sweptTwice(h)).trashed).toEqual(ARCHIVED);
    expect(deletesOf(h.server, NOTES[1]!.id)).toBe(1);
  });

  it("holds a note replaced by a symbolic link until the note is back", async () => {
    const h = await synced("detached-file-link");
    const sent = h.server.requests.length;
    const [inside, outside] = [join(h.dir, "Kept.md"), `${h.dir}-moved.md`];
    renameSync(inside, outside);
    symlinkSync(outside, inside);
    const scan = await sweptTwice(h);
    expect(scan.directories.map((dir) => [dir.path, dir.flag])).toEqual([
      ["", "away"],
    ]);
    rmSync(inside);
    expect((await sweptTwice(h)).trashed).toEqual([]);
    expect(await heldIn(h)).toEqual(["Kept.md"]);

    renameSync(outside, inside);
    expect((await sweptTwice(h)).unsure).toEqual([]);
    expect(createsSince(h.server, sent)).toEqual([]);

    // The witness: a directory in the note's place.
    rmSync(inside);
    mkdirSync(inside);
    expect((await sweptTwice(h)).trashed).toEqual(["Kept.md"]);
  });

  it(
    "holds the notes on a volume mounted in the directory until the volume is back",
    ON_MACOS,
    async () => {
      const h = await synced("detached-volume");
      const { attach, detach, mount } = diskAtArchive(h);
      await pushed(h);
      const sent = h.server.requests.length;

      detach();
      expect(!existsSync(mount) || readdirSync(mount).length === 0).toBe(true);
      await expectHeld(h);
      rmSync(mount, { recursive: true, force: true });
      await expectHeld(h);
      attach();
      await expectBack(h, sent);

      // The witness: a note deleted on the volume while it is mounted, whose top directory a sync tool gave other dates.
      utimesSync(mount, 1_000_000_000, 1_000_000_000);
      rmSync(join(h.dir, ARCHIVED[0]!));
      expect((await sweptTwice(h)).trashed).toEqual([ARCHIVED[0]]);
      detach();
    },
  );

  it(
    "trashes the notes deleted from a volume before and while it was away once the volume is back",
    ON_MACOS,
    async () => {
      const h = await synced("detached-deleted");
      const { attach, detach } = diskAtArchive(h);
      await pushed(h);
      rmSync(join(h.dir, ARCHIVED[0]!));
      expect((await pushed(h)).missing).toBe(1);
      detach();
      expect((await sweptTwice(h)).trashed).toEqual([]);
      expect(await heldIn(h)).toEqual([ARCHIVED[1]]);

      const elsewhere = `${h.dir}-elsewhere`;
      attach(elsewhere);
      rmSync(join(elsewhere, ARCHIVED[1]!.split("/")[1]!));
      detach(elsewhere);
      attach();
      expect((await pushed(h)).trashed).toEqual([ARCHIVED[0]]);
      expect(await heldIn(h)).toEqual([]);
      await pastTheGrace();
      expect((await pushed(h)).trashed).toEqual([ARCHIVED[1]]);
      detach();
    },
  );

  it.each([
    ["their volume", "own"],
    ["another volume", "other"],
  ])(
    "writes the notes of a restored removal back only once %s is mounted at the place of theirs",
    ON_MACOS,
    async (_, disk) => {
      const h = await synced("detached-restored", {
        removal_threshold: { files: 1, fraction: 0.1 },
      });
      const { attach, detach, mount } = diskAtArchive(h);
      await pushed(h);
      for (const path of ARCHIVED) rmSync(join(h.dir, path));
      expect((await pushed(h)).paused).toBe(2);
      detach();
      mkdirSync(mount, { recursive: true });

      const away = await h.folder.restore();
      expect(
        away.ok && away.value.not_written_back.map((file) => file.path),
        JSON.stringify(away),
      ).toEqual(ARCHIVED);
      await sweptTwice(h);
      expect(readdirSync(mount), "a note was written below the volume").toEqual(
        [],
      );

      attach(mount, disk);
      await pushed(h);
      expect(readdirSync(mount)).toEqual(
        expect.arrayContaining(ARCHIVED.map((path) => path.split("/")[1])),
      );
      expect(deletesOf(h.server, idIn(h, ARCHIVED[0]!)!)).toBe(0);
      detach();
    },
  );

  it(
    "writes the notes kept with write_back again while their volume is away",
    ON_MACOS,
    async () => {
      const h = await synced("detached-written-back");
      const { attach, detach, mount } = diskAtArchive(h);
      await pushed(h);
      const sent = h.server.requests.length;
      detach();
      await expectHeld(h);

      const kept = await h.folder.keepHeld(["Archive"], { writeBack: true });
      expect(kept.ok && kept.value.written_back, JSON.stringify(kept)).toEqual(
        ARCHIVED,
      );
      expect(ARCHIVED.map((path) => existsSync(join(h.dir, path)))).toEqual([
        true,
        true,
      ]);
      expect((await sweptTwice(h)).unchanged).toBe(NOTES.length);

      // The volume covers what was written with its own files.
      attach(mount);
      await expectBack(h, sent);
      detach();
    },
  );

  it(
    "holds a note gone from a volume mounted above its old directory until the volume is back there",
    ON_MACOS,
    async () => {
      const h = await synced("detached-above");
      const { attach, detach, mount } = diskAtArchive(h);
      await pushed(h);
      const below = join(mount, "Below");
      detach();
      attach(below);
      expect((await pushed(h)).trashed).toEqual([]);
      const note = "Archive/Below/Archived.md";
      rmSync(join(h.dir, note));
      detach(below);

      attach();
      expect((await sweptTwice(h)).trashed).toEqual([]);
      expect(await heldIn(h)).toEqual([note]);
      detach();
      attach(below);
      expect((await sweptTwice(h)).trashed).toEqual([note]);
      detach(below);
    },
  );

  it("leaves the notes kept for a symbolic link in place and names them only as held until the directory is back", async () => {
    const h = await synced("detached-kept");
    archive(h);
    await pushed(h);
    const sent = h.server.requests.length;
    const { inside, outside } = linked(h);
    await sweptTwice(h);
    const said = await h.folder.pushText();
    const lines = said.ok ? said.value.split("\n") : [];
    const told = lines.filter((line) => line.includes("on hold"));
    expect(told).toHaveLength(1);
    expect(told[0]).toContain("Deletion of 2 file(s) in Archive is on hold");
    expect(said.ok && said.value).not.toContain(ARCHIVED[0]);
    // The witness: the notes count until the person keeps them.
    expect(lastReport(h).problems).toEqual([{ code: "held_file", count: 2 }]);

    const written = await h.folder.keepHeld(["Archive"], { writeBack: true });
    expect(
      written.ok && written.value.not_settled.map((file) => file.path),
    ).toEqual(ARCHIVED);
    const kept = await h.folder.keepHeld(["."]);
    expect(kept.ok && kept.value.left_in_place).toEqual(ARCHIVED);
    for (let pass = 0; pass < 2; pass++) {
      const push = await h.folder.push();
      if (!push.ok) throw new Error(JSON.stringify(push));
      const { scan, pull } = push.value;
      expect([scan.unsure, scan.directories, scan.trashed]).toEqual([
        [],
        [],
        [],
      ]);
      expect([pull?.flagged, pull?.written]).toEqual([[], 0]);
    }
    const status = await h.folder.status();
    expect(
      status.ok && status.value.files.flatMap((file) => file.flag ?? []),
    ).toEqual(["left_in_place", "left_in_place"]);
    expect(lastReport(h).problems).toEqual([]);
    const listed = await h.folder.held();
    expect(
      listed.ok && listed.value.held.map((file) => [file.path, file.kept]),
    ).toEqual(ARCHIVED.map((path) => [path, true]));
    const ended = h.server.requests
      .slice(sent)
      .filter((r) => r.method !== "GET" && r.pathname.startsWith("/edges"));
    expect(ended).toEqual([]);

    rmSync(inside);
    renameSync(outside, inside);
    await expectBack(h, sent);

    // The witness: the same notes held again, and trashed by their directory.
    linked(h);
    await sweptTwice(h);
    const trashed = await h.folder.trashHeld(["Archive/"]);
    expect(trashed.ok && trashed.value.trashed).toEqual(ARCHIVED);
  });

  it("makes no new item of a note whose item went to the bin while its file was away", async () => {
    const h = await synced("detached-binned");
    archive(h);
    await pushed(h);
    const sent = h.server.requests.length;
    const { inside, outside } = linked(h);
    await sweptTwice(h);
    edges.events.push(
      copyItemEvent(
        String(edges.events.length + 2),
        "item.trashed",
        wireItem({ ...NOTES[1]!, state: "trashed" }),
      ),
    );
    await sweptTwice(h);
    rmSync(inside);
    renameSync(outside, inside);
    await sweptTwice(h);
    expect(createsSince(h.server, sent)).toEqual([]);
    const status = await h.folder.status();
    const file = status.ok
      ? status.value.files.find((found) => found.path === ARCHIVED[0])
      : undefined;
    expect(file?.item_id).toBe(NOTES[1]!.id);
  });

  it("lets go of a note held for a symbolic link once another folder has its file", async () => {
    const onOneMac = oneMacKeeping((made, which) => {
      if (which === "first") harness = made;
      else second = made;
    });
    const query = { query: { types: ["core.note"] } };
    const { a, b } = await onOneMac("detached-moved", query, query, {
      "core.note": NOTES.map((item) => ({ item })),
    });
    expect((await a.folder.pull()).ok).toBe(true);
    archive(a);
    await pushed(a);
    const inside = join(a.dir, "Archive");
    const between = `${a.dir}-moving`;
    renameSync(inside, between);
    symlinkSync(join(b.dir, "Archive"), inside);
    await expectHeld(a);

    renameSync(between, join(b.dir, "Archive"));
    expect((await pushed(a)).moved_away).toBe(ARCHIVED.length);
    expect(await heldIn(a)).toEqual([]);
    expect(deletesOf(a.server, NOTES[1]!.id)).toBe(0);
  });

  it.each([
    ["letter case", "Plan.md", "plan.md"],
    ["Unicode form", "Café.md", "Café.md"],
  ])(
    "keeps the item of a file made again under another %s of its name",
    ON_MACOS,
    async (_, old, name) => {
      const h = await synced("made-again");
      const item = NOTES[0]!.id;
      renameSync(join(h.dir, "Kept.md"), join(h.dir, old));
      await pushed(h);
      const sent = h.server.requests.length;
      rmSync(join(h.dir, old));
      writeFileSync(join(h.dir, name), "words made again\n");
      const scan = await sweptTwice(h);
      expect([scan.created, scan.trashed]).toEqual([0, []]);
      expect(createsSince(h.server, sent)).toEqual([]);
      expect(idIn(h, name)).toBe(item);
      expect(readdirSync(h.dir)).toContain(name);
      const edges = h.server.requests
        .slice(sent)
        .filter((r) => r.method !== "GET" && r.pathname.startsWith("/edges"));
      expect(edges).toEqual([]);
    },
  );
});
