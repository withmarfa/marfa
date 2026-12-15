import { afterEach, describe, expect, it } from "vitest";
import {
  closeSync,
  existsSync,
  mkdirSync,
  openSync,
  readFileSync,
  readdirSync,
  renameSync,
  statSync,
  writeFileSync,
  writeSync,
} from "node:fs";
import { randomUUID } from "node:crypto";
import { DatabaseSync } from "node:sqlite";
import { join, relative } from "node:path";
import { copyLiveReplay } from "../../device/marfa-answers.js";
import type { FlaggedFile } from "../../device/cli-adapter.js";
import { tempFolder } from "../../utils/temp-folder.js";
import { withFault } from "../../utils/device-faults.js";
import { openBindingFolder } from "./binding-folders.shared.js";
import { scriptFolderWrites } from "./folders.shared.js";
import { folderHarness, type FolderHarness } from "./harness.js";

let harness: FolderHarness | undefined;
let program: number | undefined;
afterEach(async () => {
  if (program !== undefined) closeSync(program);
  program = undefined;
  await harness?.stop();
  harness = undefined;
});

const NOTE = "01a00000-0000-7000-8000-0000000000e1";
const SAVE = "as the server has it\nthe person's edit\n";
const OUTSIDE = "outside the folder";

/** A folder holding `Note.md`, written by a pull and pushed so that no write waits unsent. */
async function noteFolder(name: string): Promise<FolderHarness> {
  harness = await folderHarness(name, {
    items: {
      "core.note": [
        {
          item: {
            id: NOTE,
            version: 1,
            properties: { title: "Note", body: "as read\n" },
          },
        },
      ],
    },
    events: [copyLiveReplay("1", [])],
  });
  scriptFolderWrites(harness);
  expect((await harness.folder.pull()).ok).toBe(true);
  const pushed = await harness.folder.push();
  expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
  return harness;
}

const pair = (path: string) => {
  const found = statSync(path, { bigint: true });
  return `[${found.dev},${found.ino}]`;
};

const reserved = (id: string) => `.marfa-kept-${id}.tmp`;

/** A record of a take-in that stopped with the person's save under its reserved name in `dir`, which the record names as `place`, as releases before this one could write it. Answers the save's path. */
function stoppedTakeIn(harness: FolderHarness, dir: string, place: string) {
  const id = randomUUID().replaceAll("-", "");
  const kept = join(dir, reserved(id));
  writeFileSync(kept, SAVE);
  const found = statSync(kept, { bigint: true });
  // The hash of no bytes the file holds, so the file reads as the person's save.
  const value =
    `{"dir":${JSON.stringify(place)},"dir_at":${pair(dir)},` +
    `"aside":${JSON.stringify(place)},"aside_at":${pair(dir)},` +
    `"displacement":{"id":"${id}","kind":"withdraw","target":"Recovery.md",` +
    `"kept":"${reserved(id)}",` +
    `"read":{"device":${found.dev},"inode":${found.ino},"hash":"0000000000000000"}}}`;
  const db = new DatabaseSync(harness.folder.store);
  try {
    db.prepare("INSERT INTO meta (key, value) VALUES (?, ?)").run(
      `folder_displaced:${id}`,
      value,
    );
  } finally {
    db.close();
  }
  return kept;
}

/** Every file under `dir` but the folder's own store, by path and bytes. */
function files(dir: string): Record<string, string> {
  const found: Record<string, string> = {};
  for (const entry of readdirSync(dir, {
    recursive: true,
    withFileTypes: true,
  })) {
    const path = join(entry.parentPath, entry.name);
    const named = relative(dir, path);
    if (named === ".marfa" || named.startsWith(".marfa/")) continue;
    if (entry.isFile()) found[named] = readFileSync(path, "base64");
  }
  return found;
}

/** The folder's records of files it set aside, by key and value. */
function records(harness: FolderHarness): string {
  const db = new DatabaseSync(harness.folder.store);
  try {
    return JSON.stringify(
      db
        .prepare(
          "SELECT key, value FROM meta WHERE key LIKE 'folder_displaced:%' OR key LIKE 'folder_retained:%' OR key LIKE 'folder_discarding:%' ORDER BY key",
        )
        .all(),
    );
  } finally {
    db.close();
  }
}

function expectReported(flagged: FlaggedFile[], path: string, pass: string) {
  const found = flagged.find((file) => file.path === path);
  expect(found, `${pass}: ${JSON.stringify(flagged)}`).toBeDefined();
  expect(found?.flag, pass).toBe("kept");
  expect(found?.reason, pass).toContain(OUTSIDE);
  expect(found?.reason, pass).toContain(path);
}

async function scanned(harness: FolderHarness): Promise<FlaggedFile[]> {
  const scan = await harness.folder.scan();
  expect(scan.ok, JSON.stringify(scan)).toBe(true);
  return scan.ok ? scan.value.flagged : [];
}

const keptNames = (dir: string) =>
  readdirSync(dir).filter((name) => name.startsWith(".marfa-kept-"));

/** Sets `Note.md` aside under its reserved name while Marfa cannot tell whether a program writes to it. Answers the name. */
async function setAside(harness: FolderHarness): Promise<string> {
  program = openSync(join(harness.dir, "Note.md"), "a");
  writeSync(program, "first half\n");
  const pushed = await withFault("writers-unknown", () =>
    harness.folder.push(),
  );
  expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
  closeSync(program);
  program = undefined;
  const [name] = keptNames(harness.dir);
  expect(name).toBeDefined();
  return name!;
}

describe("a record that names a place outside the folder", () => {
  it("leaves a file a record keeps outside the folder, and reports it at every scan and pull", async () => {
    const harness = await noteFolder("outside-records-displaced");
    const source = join(tempFolder("marfa-outside-"), "Source");
    mkdirSync(source);
    const kept = stoppedTakeIn(harness, source, source);
    const outside = files(source);
    const held = records(harness);

    expectReported(await scanned(harness), kept, "scan");
    const pulled = await harness.folder.pull();
    expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
    if (pulled.ok) expectReported(pulled.value.flagged, kept, "pull");
    const sent = await harness.folder.pushSendOnly();
    expect(sent.ok, JSON.stringify(sent)).toBe(true);
    expectReported(await scanned(harness), kept, "scan after a push");

    expect(files(source)).toEqual(outside);
    expect(
      existsSync(join(source, "Recovery.md")),
      "a file was put back outside the folder",
    ).toBe(false);
    expect(records(harness)).toBe(held);
  });

  it("settles the same record when it names a place in the folder, the witness", async () => {
    const harness = await noteFolder("outside-records-witness");
    mkdirSync(join(harness.dir, "Source"));
    const kept = stoppedTakeIn(harness, join(harness.dir, "Source"), "Source");

    await scanned(harness);

    expect(existsSync(kept), "the record in the folder did not settle").toBe(
      false,
    );
    // Admitted as a note, so it gains its ID lines above the save.
    expect(
      readFileSync(join(harness.dir, "Source/Recovery.md"), "utf8"),
    ).toMatch(new RegExp(`\\n${SAVE}$`));
    expect(records(harness)).toBe("[]");
  });

  it("lists a kept file outside the folder with no date, and leaves it through folders kept --discard and a binding", async () => {
    const harness = await noteFolder("outside-records-kept");
    const name = await setAside(harness);
    const source = join(tempFolder("marfa-outside-"), "Source");
    mkdirSync(source);
    renameSync(join(harness.dir, name), join(source, name));
    const db = new DatabaseSync(harness.folder.store);
    try {
      const moved = db
        .prepare(
          "UPDATE meta SET value = json_set(value, '$.dir', ?1, '$.aside', ?1, '$.dir_at', json(?2), '$.aside_at', json(?2)) WHERE key LIKE 'folder_retained:%'",
        )
        .run(source, pair(source));
      expect(moved.changes).toBe(1);
    } finally {
      db.close();
    }
    const path = join(source, name);
    const outside = files(source);
    const held = records(harness);

    const kept = await harness.folder.kept();
    expect(kept.ok, JSON.stringify(kept)).toBe(true);
    if (!kept.ok) return;
    expect(kept.value.kept).toEqual([
      expect.objectContaining({
        path,
        from: join(source, "Note.md"),
        writers: "none",
        stopped_discard: false,
      }),
    ]);
    expect(kept.value.kept[0]).not.toHaveProperty("until");
    expect(kept.value.kept[0]?.reason).toContain(OUTSIDE);
    expectReported(await scanned(harness), path, "scan");
    const discarded = await harness.folder.discardKept();
    expect(discarded.ok, JSON.stringify(discarded)).toBe(true);
    if (!discarded.ok) return;
    expect(discarded.value.discarded).toEqual([]);
    expect(discarded.value.kept.map((file) => file.path)).toEqual([path]);
    const bound = await openBindingFolder(harness);
    try {
      const listed = await bound.bound.kept();
      expect(listed.ok, JSON.stringify(listed)).toBe(true);
      if (!listed.ok) return;
      expect(listed.value).toEqual([
        expect.objectContaining({ path, writers: "not_looked" }),
      ]);
      expect(listed.value[0]?.until ?? null).toBeNull();
      const done = await bound.bound.discardKept();
      expect(done.ok, JSON.stringify(done)).toBe(true);
      if (!done.ok) return;
      expect(done.value.discarded).toEqual([]);
    } finally {
      await bound.device.close();
    }
    expectReported(await scanned(harness), path, "scan after the discards");

    expect(files(source)).toEqual(outside);
    expect(records(harness)).toBe(held);
  });

  it("deletes the same kept file at folders kept --discard where its record names a place in the folder, the witness", async () => {
    const harness = await noteFolder("outside-records-kept-witness");
    const name = await setAside(harness);

    const kept = await harness.folder.kept();
    expect(kept.ok, JSON.stringify(kept)).toBe(true);
    if (!kept.ok) return;
    expect(kept.value.kept).toEqual([
      expect.objectContaining({
        path: name,
        until: expect.stringMatching(/^\d{4}-\d{2}-\d{2}$/),
      }),
    ]);
    const discarded = await harness.folder.discardKept();
    expect(discarded.ok, JSON.stringify(discarded)).toBe(true);
    if (!discarded.ok) return;
    expect(discarded.value.discarded).toEqual([name]);
    expect(keptNames(harness.dir)).toEqual([]);
  });
});
