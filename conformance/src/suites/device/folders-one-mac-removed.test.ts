import { chmodSync, realpathSync, renameSync, rmSync } from "node:fs";
import { join } from "node:path";
import { describe, it, expect, afterEach } from "vitest";
import { pastTheGrace } from "../../utils/core-waits.js";
import {
  KEY,
  folderHarness,
  scriptFolderItem,
  type FolderHarness,
  type FolderItem,
} from "./harness.js";
import { put } from "./folders.shared.js";
import { deletesOf, heldIn, oneMacKeeping } from "./folders-one-mac.shared.js";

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

const NOTES = { query: { types: ["core.note"] } };
const BOOKMARKS = { query: { types: ["core.bookmark"] } };

const note = (id: string, title: string) => ({
  item: { id, properties: { title, body: `${title}\n` } },
});

async function pushed(h: FolderHarness) {
  const push = await h.folder.push();
  expect(push.ok, JSON.stringify(push)).toBe(true);
  if (!push.ok) throw new Error("the push failed");
  return push.value.scan;
}

async function deletedByHand(h: FolderHarness, path: string) {
  rmSync(join(h.dir, path));
  await pushed(h);
  await pastTheGrace();
  return pushed(h);
}

async function removedByCommand(h: FolderHarness): Promise<string> {
  const said = await h.folder.device().rootText(["folders", "remove", h.dir]);
  expect(said.ok, JSON.stringify(said)).toBe(true);
  return said.ok ? said.value : "";
}

describe("a folder removed from a Mac that has another", () => {
  it("holds the files missing by the first whole pass after a removal, and sends a later delete", async () => {
    const [old, moved, late] = [1, 2, 3].map(
      (n) => `01a00000-0000-7000-8000-00000046640${String(n)}`,
    ) as [string, string, string];
    const { a, b } = await onOneMac(
      "removed-stops-counting",
      NOTES,
      BOOKMARKS,
      {
        "core.note": [
          note(old, "Old"),
          note(moved, "Moved"),
          note(late, "Late"),
        ],
      },
    );
    expect((await a.folder.pull()).ok).toBe(true);
    // The witness: beside another folder a delete waits.
    expect((await deletedByHand(a, "Old.md")).trashed).toEqual([]);

    const [here, there] = [realpathSync(a.dir), realpathSync(b.dir)];
    renameSync(join(a.dir, "Moved.md"), join(b.dir, "Moved.md"));
    const said = await removedByCommand(b);
    expect(said).toContain(`${here} no longer waits for ${there}`);
    expect(said).toContain("1 held file(s)");
    expect(said).toContain(`marfa folders held ${here}`);

    const first = await pushed(a);
    expect(first.unsure.map((file) => file.path).sort()).toEqual([
      "Moved.md",
      "Old.md",
    ]);
    expect(
      first.unsure.find((file) => file.path === "Moved.md")?.reason,
    ).toContain(`marfa folders remove ${there}`);

    expect((await deletedByHand(a, "Late.md")).trashed).toEqual(["Late.md"]);
    expect(deletesOf(a.server, late)).toBe(1);
    expect(deletesOf(a.server, moved) + deletesOf(a.server, old)).toBe(0);
    expect(await heldIn(a)).toEqual(["Moved.md", "Old.md"]);
  });

  it("waits only for the folders left once a removed one stops counting", async () => {
    const [old, moved, gone] = [
      "01a00000-0000-7000-8000-000000466413",
      "01a00000-0000-7000-8000-000000466411",
      "01a00000-0000-7000-8000-000000466412",
    ];
    let more: FolderItem | undefined;
    const { a, b } = await onOneMac(
      "removed-others-left",
      NOTES,
      BOOKMARKS,
      {
        "core.note": [
          note(old, "Old"),
          note(moved, "Moved"),
          note(gone, "Gone"),
        ],
      },
      (server) => {
        more = scriptFolderItem(server, { query: { types: ["core.event"] } });
      },
    );
    const third = await folderHarness("removed-others-left-c", {
      sharing: { server: a.server, key: KEY },
      folder: more,
      registry: a.registry,
    });
    try {
      expect((await a.folder.pull()).ok).toBe(true);
      await deletedByHand(a, "Old.md");
      put(b, "left.md", "left\n");
      await removedByCommand(b);
      await pushed(a);

      renameSync(join(a.dir, "Moved.md"), join(third.dir, "Moved.md"));
      const swept = await deletedByHand(a, "Gone.md");
      expect(swept.trashed).toEqual([]);
      expect(swept.moved_away).toBe(1);
      expect(
        swept.unsure.find((file) => file.path === "Gone.md")?.reason,
      ).toContain(`at ${realpathSync(third.dir)}`);
      expect(deletesOf(a.server, moved) + deletesOf(a.server, gone)).toBe(0);
    } finally {
      await third.stop();
    }
  });

  it("names a folder it could not tell of a removal, and settles it when the command runs again", async () => {
    const [old, kept, late] = [
      "01a00000-0000-7000-8000-000000466421",
      "01a00000-0000-7000-8000-000000466423",
      "01a00000-0000-7000-8000-000000466422",
    ];
    const { a, b } = await onOneMac("removed-while-away", NOTES, BOOKMARKS, {
      "core.note": [note(old, "Old"), note(kept, "Kept"), note(late, "Late")],
    });
    expect((await a.folder.pull()).ok).toBe(true);
    await deletedByHand(a, "Old.md");
    const [here, there] = [realpathSync(a.dir), realpathSync(b.dir)];
    put(b, "left.md", "left\n");
    chmodSync(a.dir, 0o000);
    try {
      const said = await removedByCommand(b);
      expect(said).toContain(`${here} may still wait for ${there}`);
      expect(said).toContain(`marfa folders remove ${there}`);
    } finally {
      chmodSync(a.dir, 0o755);
    }
    await pushed(a);
    // The witness: the folder that was away goes on counting the removed one.
    expect((await deletedByHand(a, "Kept.md")).trashed).toEqual([]);

    expect(await removedByCommand(b)).toContain(
      `${here} no longer waits for ${there}`,
    );
    await pushed(a);
    expect((await deletedByHand(a, "Late.md")).trashed).toEqual(["Late.md"]);
    expect(deletesOf(a.server, late)).toBe(1);
  });
});
