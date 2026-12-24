import { spawnSync } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  readdirSync,
  renameSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { type WireItemOptions } from "../../device/marfa-answers.js";
import { pastTheGrace } from "../../utils/core-waits.js";
import { ON_MACOS } from "../../utils/platform.js";
import { detachImage, detachImageAtCleanup } from "../../utils/temp-folder.js";
import {
  createsSince,
  deletesOf,
  heldIn,
  oneMacKeeping,
} from "./folders-one-mac.shared.js";
import { EdgeDoor, idIn, scriptFolderWrites } from "./folders.shared.js";
import { folderHarness, type FolderHarness } from "./harness.js";

let harness: FolderHarness | undefined;
let second: FolderHarness | undefined;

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

async function synced(label: string): Promise<FolderHarness> {
  harness = await folderHarness(label, {
    settings: { query: { types: ["core.note"] } },
    items: { "core.note": NOTES.map((item) => ({ item })) },
  });
  scriptFolderWrites(harness, { edges: new EdgeDoor() });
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

async function expectHeld(h: FolderHarness, flag: string): Promise<void> {
  const scan = await sweptTwice(h);
  expect(scan.trashed).toEqual([]);
  expect(scan.directories.map((dir) => [dir.path, dir.flag])).toEqual([
    ["Archive", flag],
  ]);
  expect(await heldIn(h)).toEqual(ARCHIVED);
  const status = await h.folder.status();
  expect(
    status.ok && status.value.directories.map((dir) => [dir.path, dir.flag]),
  ).toEqual([["Archive", flag]]);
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
    const inside = join(h.dir, "Archive");
    const outside = `${h.dir}-moved`;
    renameSync(inside, outside);
    symlinkSync(outside, inside);
    await expectHeld(h, "link");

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

  it(
    "holds the notes on a volume mounted in the directory until the volume is back",
    ON_MACOS,
    async () => {
      const h = await synced("detached-volume");
      const mount = join(h.dir, "Archive");
      const image = `${h.dir}.sparseimage`;
      const hdiutil = (...args: string[]) => {
        const ran = spawnSync("hdiutil", args);
        expect(ran.status, String(ran.stderr)).toBe(0);
      };
      const attach = () => {
        mkdirSync(mount, { recursive: true });
        hdiutil("attach", image, "-mountpoint", mount, "-nobrowse");
        detachImageAtCleanup(mount);
      };
      hdiutil(
        ...["create", "-size", "64m", "-type", "SPARSE", "-fs", "APFS"],
        ...["-volname", "conformance", image],
      );
      attach();
      for (const path of ARCHIVED) {
        const [, name] = path.split("/");
        spawnSync("mv", [join(h.dir, name!), join(h.dir, path)]);
      }
      await pushed(h);
      const sent = h.server.requests.length;

      detachImage(mount);
      expect(!existsSync(mount) || readdirSync(mount).length === 0).toBe(true);
      await expectHeld(h, "volume");
      rmSync(mount, { recursive: true, force: true });
      await expectHeld(h, "volume");
      attach();
      await expectBack(h, sent);

      // The witness: a note deleted on the volume while it is mounted.
      rmSync(join(h.dir, ARCHIVED[0]!));
      expect((await sweptTwice(h)).trashed).toEqual([ARCHIVED[0]]);
      detachImage(mount);
    },
  );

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
    await expectHeld(a, "link");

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
