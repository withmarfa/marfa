import { afterEach, describe, expect, it } from "vitest";
import {
  chmodSync,
  closeSync,
  existsSync,
  mkdirSync,
  openSync,
  readFileSync,
  readdirSync,
  renameSync,
  rmSync,
  statSync,
  symlinkSync,
  utimesSync,
  writeFileSync,
  writeSync,
} from "node:fs";
import { DatabaseSync } from "node:sqlite";
import { join } from "node:path";
import { copyLiveReplay } from "../../device/marfa-answers.js";
import type { PushReport } from "../../device/cli-adapter.js";
import type { FolderDoor } from "../../device/folder-door.js";
import { openBindingFolder } from "./binding-folders.shared.js";
import {
  acceptUploads,
  folderHarness,
  hashOf,
  scriptBlob,
  type FolderHarness,
} from "./harness.js";
import {
  EdgeDoor,
  idIn,
  put,
  read,
  scriptFolderWrites,
  sentCreates,
  sentUpdates,
} from "./folders.shared.js";
import { withFault } from "../../utils/device-faults.js";

let harness: FolderHarness | undefined;
let program: number | undefined;
afterEach(async () => {
  if (program !== undefined) closeSync(program);
  program = undefined;
  delete process.env.MARFA_TEST_FAULT;
  await harness?.stop();
  harness = undefined;
});

const id = "01a00000-0000-7000-8000-0000000000c1";

async function noteFolder(name: string): Promise<FolderHarness> {
  harness = await folderHarness(name, {
    items: {
      "core.note": [
        {
          item: {
            id,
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
  expect(read(harness, "Note.md")).toContain("marfa_version: 1\n");
  return harness;
}

async function noteFolderEditedElsewhere(name: string): Promise<{
  harness: FolderHarness;
  door: () => FolderDoor;
  editElsewhere: (body: string) => void;
}> {
  const edges = new EdgeDoor();
  harness = await folderHarness(name, {
    items: {
      "core.note": [
        {
          item: {
            id,
            version: 1,
            properties: { title: "Note", body: "as read\n" },
          },
        },
      ],
    },
    events: [edges.stream()],
  });
  let door: FolderDoor | undefined;
  scriptFolderWrites(harness, { edges, door: (made) => (door = made) });
  expect((await harness.folder.pull()).ok).toBe(true);
  expect(read(harness, "Note.md")).toContain("marfa_version: 1\n");
  const editElsewhere = (body: string) => {
    const version = door!.rows.get(id)!.version;
    edges.logItem(
      "item.updated",
      door!.update(id, { properties: { body }, version }),
    );
  };
  return { harness, door: () => door!, editElsewhere };
}

/** A `.txt` note the device made, at version 1 on the scripted server. */
async function textNoteEditedElsewhere(name: string): Promise<{
  harness: FolderHarness;
  door: () => FolderDoor;
  noteId: string;
  editElsewhere: (body: string) => void;
}> {
  const edges = new EdgeDoor();
  harness = await folderHarness(name, { events: [edges.stream()] });
  let door: FolderDoor | undefined;
  scriptFolderWrites(harness, { edges, door: (made) => (door = made) });
  put(harness, "Note.txt", "as read\n");
  await push(harness);
  const noteId = String(sentCreates(harness)[0]?.id);
  expect(door!.rows.get(noteId)?.version).toBe(1);
  const editElsewhere = (body: string) => {
    const version = door!.rows.get(noteId)!.version;
    edges.logItem(
      "item.updated",
      door!.update(noteId, { properties: { body }, version }),
    );
  };
  return { harness, door: () => door!, noteId, editElsewhere };
}

const fileId = "01a00000-0000-7000-8000-0000000000c2";
const bytesA = Buffer.from("bytes the program read\n");
const bytesB = Buffer.from("bytes another machine wrote\n");

/** A file item at version 1 holding `bytesA`, pulled into the directory. */
async function fileItemEditedElsewhere(name: string): Promise<{
  harness: FolderHarness;
  door: () => FolderDoor;
  editElsewhere: (bytes: Buffer) => void;
}> {
  const edges = new EdgeDoor();
  harness = await folderHarness(name, {
    items: {
      "core.file": [
        {
          item: {
            id: fileId,
            type: "core.file",
            version: 1,
            properties: {
              title: "photo.bin",
              blob_ref: hashOf(bytesA),
              mime_type: "application/octet-stream",
            },
          },
        },
      ],
    },
    events: [edges.stream()],
    settings: { query: { types: ["core.file"] } },
  });
  scriptBlob(harness.server, bytesA);
  acceptUploads(harness.server);
  let door: FolderDoor | undefined;
  scriptFolderWrites(harness, { edges, door: (made) => (door = made) });
  expect((await harness.folder.pull()).ok).toBe(true);
  expect(readFileSync(join(harness.dir, "photo.bin"))).toEqual(bytesA);
  const editElsewhere = (bytes: Buffer) => {
    scriptBlob(harness!.server, bytes);
    const version = door!.rows.get(fileId)!.version;
    edges.logItem(
      "item.updated",
      door!.update(fileId, {
        properties: { blob_ref: hashOf(bytes) },
        version,
      }),
    );
  };
  return { harness, door: () => door!, editElsewhere };
}

function holdOpen(harness: FolderHarness, name = "Note.md"): void {
  program = openSync(join(harness.dir, name), "a");
}

/** Pulls another machine's edit while it cannot tell whether a program writes to the file, so the file is kept aside. */
async function pullAside(harness: FolderHarness): Promise<void> {
  expect((await harness.folder.device().catchUp()).ok).toBe(true);
  const pulled = await withFault("writers-unknown", () =>
    harness.folder.pull(),
  );
  expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
  expect(keptNames(harness)).toHaveLength(1);
}

/** Removes the base a folder keeps with a kept file, as a store an earlier release wrote holds none. */
function keptWithNoBase(harness: FolderHarness): void {
  const db = new DatabaseSync(harness.folder.store);
  try {
    const changed = db
      .prepare(
        "UPDATE meta SET value = json_remove(value, '$.base') WHERE key LIKE 'folder_retained:%' AND json_extract(value, '$.base') IS NOT NULL",
      )
      .run();
    expect(changed.changes, "the kept file's record held no base").toBe(1);
  } finally {
    db.close();
  }
}

const copiedBodies = (door: FolderDoor) =>
  door.conflictedCopies().map(([, copy]) => copy.properties.body);

function write(text: string): void {
  writeSync(program!, text);
}

function close(): void {
  closeSync(program!);
  program = undefined;
}

async function push(harness: FolderHarness): Promise<PushReport> {
  const pushed = await harness.folder.push();
  expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
  if (!pushed.ok) throw new Error(pushed.refusal.raw);
  return pushed.value;
}

async function setAsideUnknown(harness: FolderHarness): Promise<PushReport> {
  return withFault("writers-unknown", () => push(harness));
}

function unreadRecord(harness: FolderHarness): void {
  const db = new DatabaseSync(harness.folder.store);
  try {
    db.prepare(
      "UPDATE meta SET value = json_set(value, '$.retained.since', 'soon') WHERE key LIKE 'folder_retained:%'",
    ).run();
  } finally {
    db.close();
  }
}

const keptNames = (harness: FolderHarness) =>
  readdirSync(harness.dir).filter((name) => name.startsWith(".marfa-kept-"));

const lastSentBody = (harness: FolderHarness) =>
  JSON.stringify(sentUpdates(harness).at(-1)?.body ?? {});

/** A `.txt` note in `dir` set aside while Marfa could not tell whether a program writes to it, then a discard of it stopped after it moved the file to a private name. */
async function stoppedDiscardIn(
  name: string,
  dir: string,
): Promise<{ harness: FolderHarness; left: string }> {
  const edges = new EdgeDoor();
  harness = await folderHarness(name, { events: [edges.stream()] });
  let door: FolderDoor | undefined;
  scriptFolderWrites(harness, { edges, door: (made) => (door = made) });
  put(harness, join(dir, "Note.txt"), "as read\n");
  await push(harness);
  const noteId = String(sentCreates(harness)[0]?.id);
  edges.logItem(
    "item.updated",
    door!.update(noteId, {
      properties: { body: "changed elsewhere\n" },
      version: door!.rows.get(noteId)!.version,
    }),
  );
  expect((await harness.folder.device().catchUp()).ok).toBe(true);
  const pulled = await withFault("writers-unknown", () =>
    harness!.folder.pull(),
  );
  expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
  const kept = keptIn(harness, dir);
  expect(kept, "nothing was set aside").toHaveLength(1);
  await expect(
    withFault(`crash-after-private-rename=${kept[0]!}`, () =>
      harness!.folder.discardKept(),
    ),
    "the discard did not stop where the fault asks",
  ).rejects.toThrow(/crashing at/);
  const left = keptIn(harness, dir);
  expect(left, "the file is not under one name").toHaveLength(1);
  expect(left[0], "the witness: the discard moved the file").not.toBe(kept[0]);
  return { harness, left: join(dir, left[0]!) };
}

const keptIn = (harness: FolderHarness, dir: string) =>
  readdirSync(join(harness.dir, dir)).filter((name) =>
    name.startsWith(".marfa-kept-"),
  );

async function keptList(
  harness: FolderHarness,
): Promise<Array<{ path: string; reason: string }>> {
  const kept = await harness.folder.kept();
  expect(kept.ok, JSON.stringify(kept)).toBe(true);
  if (!kept.ok) return [];
  return kept.value.kept.map((file) => ({
    path: file.path,
    reason: file.reason,
  }));
}

async function forgotten(
  harness: FolderHarness,
  paths: string[],
): Promise<{ forgotten: string[]; refused: string[] }> {
  const done = await harness.folder.forgetKept(paths);
  expect(done.ok, JSON.stringify(done)).toBe(true);
  if (!done.ok) return { forgotten: [], refused: [] };
  return {
    forgotten: done.value.forgotten,
    refused: done.value.not_forgotten.map(
      (file) => `${file.path}: ${file.reason}`,
    ),
  };
}

function unreadDiscardMark(harness: FolderHarness): void {
  const db = new DatabaseSync(harness.folder.store);
  try {
    const changed = db
      .prepare(
        "UPDATE meta SET value = 'unreadable' WHERE key LIKE 'folder_discarding:%'",
      )
      .run();
    expect(changed.changes, "there was no record of the discard to spoil").toBe(
      1,
    );
  } finally {
    db.close();
  }
}

describe("a file a program holds open for writing", () => {
  it("leaves the file while the program holds it, and sends what the program wrote after the push", async () => {
    const harness = await noteFolder("folder-open-writer");
    holdOpen(harness);
    write("first half\n");
    const first = await push(harness);
    expect(lastSentBody(harness)).toContain("first half");
    expect(
      first.pull?.busy,
      "a pull rewrote the version line of a file a program held open",
    ).toBe(1);
    expect(first.pull?.flagged.map((file) => [file.path, file.flag])).toEqual([
      ["Note.md", "busy"],
    ]);
    expect(read(harness, "Note.md")).toContain("marfa_version: 1\n");

    write("second half\n");
    close();
    const second = await push(harness);
    expect(second.pull?.busy).toBe(0);
    const text = read(harness, "Note.md");
    expect(
      text,
      "what a program wrote through a descriptor it held across a push was lost",
    ).toContain("as read\nfirst half\nsecond half\n");
    expect(lastSentBody(harness)).toContain("second half");
    // The witness: once the program closed the file, the pull rewrote its
    // version line.
    expect(text).toContain("marfa_version: 3\n");
    expect(keptNames(harness)).toEqual([]);
  });

  it("writes the id into a new file once the program writing it closes it", async () => {
    harness = await folderHarness("folder-open-writer-id");
    scriptFolderWrites(harness);
    const text = "---\ntitle: New\n---\nwritten here\n";
    put(harness, "New.md", text);
    program = openSync(join(harness.dir, "New.md"), "a");
    const first = await push(harness);
    const [sent] = sentCreates(harness);
    expect(typeof sent?.id).toBe("string");
    expect(
      read(harness, "New.md"),
      "a pull wrote the id into a file a program held open",
    ).toBe(text);
    expect(first.pull?.busy).toBe(1);

    write("more\n");
    close();
    const second = await push(harness);
    expect(second.pull?.busy).toBe(0);
    // The witness: once the program closed the file, the pull wrote the id.
    expect(idIn(harness, "New.md")).toBe(sent?.id);
    expect(read(harness, "New.md")).toContain("written here\nmore\n");
    expect(lastSentBody(harness)).toContain("more");
  });

  it("keeps a file it set aside where it cannot tell whether a program writes to it, and puts back what the program wrote", async () => {
    const harness = await noteFolder("folder-open-writer-unknown");
    holdOpen(harness);
    write("first half\n");
    const first = await setAsideUnknown(harness);
    // The witness: where it cannot tell, the pull writes the file.
    expect(first.pull?.busy).toBe(0);
    expect(read(harness, "Note.md")).toContain("marfa_version: 2\n");
    expect(
      keptNames(harness),
      "a file a program might still write to was not kept",
    ).toHaveLength(1);

    write("second half\n");
    close();
    await push(harness);
    expect(
      read(harness, "Note.md"),
      "what a program wrote to a file set aside was not put back",
    ).toContain("first half\nsecond half\n");
    expect(lastSentBody(harness)).toContain("second half");
    // The pull moved only the version line past the device's own edit, so what the program wrote goes on that edit's version.
    expect(sentUpdates(harness).at(-1)?.body.version).toBe(2);
    expect(keptNames(harness)).toEqual([]);
  });

  it("sends what a program wrote to a file it set aside as an edit of the version the file held, so another machine's edit meanwhile is kept", async () => {
    const { harness, door, editElsewhere } = await noteFolderEditedElsewhere(
      "folder-open-writer-elsewhere",
    );
    holdOpen(harness);
    editElsewhere("their edit\n");
    expect((await harness.folder.device().catchUp()).ok).toBe(true);
    const pulled = await withFault("writers-unknown", () =>
      harness.folder.pull(),
    );
    expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
    expect(read(harness, "Note.md")).toContain("their edit\n");
    expect(keptNames(harness)).toHaveLength(1);

    write("the program's line\n");
    close();
    await push(harness);
    expect(lastSentBody(harness)).toContain("the program's line");
    expect(
      sentUpdates(harness).at(-1)?.body.version,
      "what a program wrote over version 1 was sent as an edit of version 2, replacing the other machine's edit",
    ).toBe(1);
    const bodies = [
      door().rows.get(id)?.properties.body,
      ...door()
        .conflictedCopies()
        .map(([, copy]) => copy.properties.body),
    ];
    expect(bodies, "the two edits were not kept apart").toEqual(
      expect.arrayContaining(["their edit\n", "as read\nthe program's line\n"]),
    );
    expect(bodies).toHaveLength(2);
    expect(keptNames(harness)).toEqual([]);
  });

  it("sends what a program wrote to a .txt note it set aside as an edit of the version and fingerprint the folder held, so another machine's edit meanwhile is kept", async () => {
    const { harness, door, noteId, editElsewhere } =
      await textNoteEditedElsewhere("folder-open-writer-text");
    const before = sentUpdates(harness).length;
    holdOpen(harness, "Note.txt");
    editElsewhere("their edit\n");
    await pullAside(harness);
    expect(read(harness, "Note.txt")).toBe("their edit\n");

    write("the program's line\n");
    close();
    await push(harness);

    const sent = sentUpdates(harness).slice(before);
    expect(
      sent.map((update) => update.body.version),
      "what a program wrote over version 1 was sent as an edit of version 2, replacing the other machine's edit",
    ).toEqual([1]);
    expect(sent[0]?.body.fingerprint).toEqual(expect.any(String));
    // The witness: the program's text reached the server, in the copy.
    expect(door().rows.get(noteId)?.properties.body).toBe("their edit\n");
    expect(copiedBodies(door())).toEqual(["as read\nthe program's line\n"]);
    expect(keptNames(harness)).toEqual([]);
  });

  it("keeps what a program wrote to a file item it set aside as a conflicted copy, where another machine changed its bytes meanwhile", async () => {
    const { harness, door, editElsewhere } = await fileItemEditedElsewhere(
      "folder-open-writer-file-item",
    );
    holdOpen(harness, "photo.bin");
    editElsewhere(bytesB);
    await pullAside(harness);
    expect(readFileSync(join(harness.dir, "photo.bin"))).toEqual(bytesB);

    write("the program's line\n");
    close();
    await push(harness);
    await push(harness);

    const programs = Buffer.concat([
      bytesA,
      Buffer.from("the program's line\n"),
    ]);
    expect(
      door().rows.get(fileId)?.properties.blob_ref,
      "what a program wrote over the first bytes replaced the other machine's bytes",
    ).toBe(hashOf(bytesB));
    expect(
      sentUpdates(harness).filter((update) => update.id === fileId),
      "the put-back was sent as an edit, which last-writer-wins settles over the other machine's bytes",
    ).toEqual([]);
    // The witness: the program's bytes reached the server, in the copy.
    expect(
      door()
        .conflictedCopies()
        .map(([, copy]) => copy.properties.blob_ref),
    ).toEqual([hashOf(programs)]);
    expect(keptNames(harness)).toEqual([]);
  });

  it("holds what a program wrote to a .txt note it set aside whose version the server no longer holds, and keeps it as a copy rather than send it on another version", async () => {
    const { harness, door, noteId, editElsewhere } =
      await textNoteEditedElsewhere("folder-open-writer-text-thinned");
    const before = sentUpdates(harness).length;
    holdOpen(harness, "Note.txt");
    editElsewhere("their edit\n");
    await pullAside(harness);
    door().thin(noteId, 1);

    write("the program's line\n");
    close();
    await push(harness);
    await push(harness);

    const sent = sentUpdates(harness).slice(before);
    expect(
      sent.map((update) => update.body.version),
      "the put-back was sent again on the version the copy holds",
    ).toEqual([1]);
    expect(door().rows.get(noteId)?.properties.body).toBe("their edit\n");
    // The witness: the program's text reached the server, in the copy.
    expect(copiedBodies(door())).toEqual(["as read\nthe program's line\n"]);
  });

  it.each([
    ["a pull stopped after moving the note out", "out"],
    ["the device stopped after moving the note back", "back"],
  ] as const)(
    "sends what a program wrote to a .txt note it set aside on the version the folder held, where %s",
    async (_, stopped) => {
      const { harness, door, noteId, editElsewhere } =
        await textNoteEditedElsewhere("folder-open-writer-text-stopped");
      const before = sentUpdates(harness).length;
      holdOpen(harness, "Note.txt");
      editElsewhere("their edit\n");
      if (stopped === "out") {
        expect((await harness.folder.device().catchUp()).ok).toBe(true);
        await expect(
          withFault("writers-unknown,crash-after-exchange=Note.txt", () =>
            harness.folder.pull(),
          ),
        ).rejects.toThrow(/could not be run/);
        // The next pass settles what the stopped pull moved out.
        await setAsideUnknown(harness);
        expect(keptNames(harness)).toHaveLength(1);
      } else {
        await pullAside(harness);
      }

      write("the program's line\n");
      close();
      if (stopped === "back") {
        await expect(
          withFault("crash-after-put-back=Note.txt", () =>
            harness.folder.push(),
          ),
        ).rejects.toThrow(/could not be run/);
        expect(read(harness, "Note.txt")).toContain("the program's line\n");
        expect(keptNames(harness)).toEqual([]);
      }
      await push(harness);

      expect(
        sentUpdates(harness)
          .slice(before)
          .map((update) => update.body.version),
        "what a program wrote over version 1 was sent as an edit of version 2",
      ).toEqual([1]);
      expect(door().rows.get(noteId)?.properties.body).toBe("their edit\n");
      // The witness: the program's text reached the server, in the copy.
      expect(copiedBodies(door())).toEqual(["as read\nthe program's line\n"]);
    },
  );

  it("holds what a program wrote to a .txt note it moved back and then found as a new file after a stop, and keeps it as a copy rather than send it on the pull's version", async () => {
    const { harness, door, noteId, editElsewhere } =
      await textNoteEditedElsewhere("folder-open-writer-text-rewritten");
    const before = sentUpdates(harness).length;
    holdOpen(harness, "Note.txt");
    editElsewhere("their edit\n");
    await pullAside(harness);
    write("the program's line\n");
    close();
    await expect(
      withFault("crash-after-put-back=Note.txt", () => harness.folder.push()),
    ).rejects.toThrow(/could not be run/);
    const path = join(harness.dir, "Note.txt");
    const putBack = statSync(path).ino;
    const bytes = readFileSync(path);
    expect(bytes.toString()).toBe("as read\nthe program's line\n");
    // Saved again as a new file, as an editor's safe save does, before the next pass. Both files exist at once, so the new one cannot take the freed inode, as Linux would after a delete.
    const saving = join(harness.dir, "Note.txt.saving");
    writeFileSync(saving, bytes);
    renameSync(saving, path);
    expect(statSync(path).ino).not.toBe(putBack);

    await push(harness);
    await push(harness);

    expect(
      sentUpdates(harness)
        .slice(before)
        .map((update) => update.body.version),
      "the file at the path was sent as an edit of version 2, replacing the other machine's edit",
    ).not.toContain(2);
    expect(door().rows.get(noteId)?.properties.body).toBe("their edit\n");
    // The witness: the program's text reached the server, in the copy.
    expect(copiedBodies(door())).toEqual(["as read\nthe program's line\n"]);
  });

  it("holds what a program wrote to a .txt note set aside under a record an earlier release kept with no base, and keeps it as a copy", async () => {
    const { harness, door, noteId, editElsewhere } =
      await textNoteEditedElsewhere("folder-open-writer-text-no-base");
    const before = sentUpdates(harness).length;
    holdOpen(harness, "Note.txt");
    editElsewhere("their edit\n");
    await pullAside(harness);
    keptWithNoBase(harness);

    write("the program's line\n");
    close();
    await push(harness);
    await push(harness);

    expect(
      sentUpdates(harness).slice(before),
      "a put-back with no base was sent as an edit",
    ).toEqual([]);
    expect(door().rows.get(noteId)?.properties.body).toBe("their edit\n");
    // The witness: the program's text reached the server, in the copy.
    expect(copiedBodies(door())).toEqual(["as read\nthe program's line\n"]);
  });

  it("sends what a program wrote to a document set aside under a record an earlier release kept with no base as an edit of the version its line names", async () => {
    const { harness, door, editElsewhere } = await noteFolderEditedElsewhere(
      "folder-open-writer-document-no-base",
    );
    holdOpen(harness);
    editElsewhere("their edit\n");
    await pullAside(harness);
    keptWithNoBase(harness);

    write("the program's line\n");
    close();
    await push(harness);

    expect(sentUpdates(harness).at(-1)?.body.version).toBe(1);
    expect(door().rows.get(id)?.properties.body).toBe("their edit\n");
    expect(copiedBodies(door())).toEqual(["as read\nthe program's line\n"]);
  });

  it("keeps what a program wrote to a file it set aside beside the path, where a person saved over the path meanwhile", async () => {
    const harness = await noteFolder("folder-open-writer-beside");
    holdOpen(harness);
    write("first half\n");
    await setAsideUnknown(harness);
    expect(keptNames(harness)).toHaveLength(1);

    write("second half\n");
    close();
    const saved = read(harness, "Note.md").replace(
      "first half\n",
      "first half\nsaved by the person\n",
    );
    put(harness, "Note.md", saved);
    await push(harness);
    expect(
      read(harness, "Note.md"),
      "the person's save at the path was replaced by the kept file",
    ).toContain("saved by the person\n");
    expect(
      read(harness, "Note (2).md"),
      "what a program wrote to a file set aside was not kept beside the path",
    ).toContain("first half\nsecond half\n");
    expect(keptNames(harness)).toEqual([]);
  });

  it("keeps what a program wrote to a file it set aside under its kept name, where a person saved over the path and no numbered name beside it is free", async () => {
    const harness = await noteFolder("folder-open-writer-none-free");
    holdOpen(harness);
    write("first half\n");
    await setAsideUnknown(harness);
    expect(keptNames(harness)).toHaveLength(1);

    write("second half\n");
    close();
    const saved = read(harness, "Note.md").replace(
      "first half\n",
      "first half\nsaved by the person\n",
    );
    put(harness, "Note.md", saved);
    // Directories take every number the kept file could be moved to, and a pull reads none of them as a file.
    for (let n = 2; n <= 10_001; n += 1) {
      mkdirSync(join(harness.dir, `Note (${String(n)}).md`));
    }
    const pushed = await push(harness);
    expect(read(harness, "Note.md")).toContain("saved by the person\n");
    const kept = keptNames(harness);
    expect(kept).toHaveLength(1);
    expect(kept[0]).toMatch(/^\.marfa-kept-.+\.tmp$/);
    expect(
      read(harness, kept[0]!),
      "what a program wrote to a file set aside was not kept",
    ).toContain("first half\nsecond half\n");
    expect(
      [...(pushed.pull?.flagged ?? []), ...pushed.scan.flagged].map((file) => [
        file.path,
        file.flag,
      ]),
    ).toContainEqual([kept[0], "kept"]);
  });

  it("keeps a file it set aside while a program holds it open, and deletes it once the program closes it unchanged", async () => {
    const harness = await noteFolder("folder-open-writer-held");
    holdOpen(harness);
    write("first half\n");
    await setAsideUnknown(harness);
    expect(keptNames(harness)).toHaveLength(1);

    await push(harness);
    expect(
      keptNames(harness),
      "a file set aside was deleted while a program held it open",
    ).toHaveLength(1);
    const kept = await harness.folder.kept();
    expect(kept.ok && kept.value.kept.map((file) => file.writers)).toEqual([
      "open",
    ]);

    close();
    await push(harness);
    expect(
      keptNames(harness),
      "a file set aside was kept after the program closed it unchanged",
    ).toEqual([]);
    expect(read(harness, "Note.md")).toContain("as read\nfirst half\n");
  });

  it("keeps a file it set aside whose mode and times alone changed as unchanged, and deletes it once no program holds it", async () => {
    const harness = await noteFolder("folder-open-writer-metadata");
    holdOpen(harness);
    write("first half\n");
    close();
    await setAsideUnknown(harness);
    const [name] = keptNames(harness);
    expect(name).toBeDefined();
    const kept = join(harness.dir, name!);
    chmodSync(kept, 0o640);
    utimesSync(kept, new Date(1000), new Date(1000));
    const sent = sentUpdates(harness).length;

    await setAsideUnknown(harness);
    expect(
      keptNames(harness),
      "a kept file whose metadata alone changed was put back as a write",
    ).toEqual([name]);
    expect(sentUpdates(harness)).toHaveLength(sent);
    expect(read(harness, "Note.md")).toContain("marfa_version: 2\n");

    await push(harness);
    expect(keptNames(harness)).toEqual([]);
    expect(
      readdirSync(harness.dir).filter((file) => file.endsWith(".md")),
    ).toEqual(["Note.md"]);
    expect(read(harness, "Note.md")).toContain("marfa_version: 2\n");
  });

  it("deletes a file it set aside unchanged a week after it could not tell whether a program writes to it", async () => {
    const harness = await noteFolder("folder-open-writer-week");
    holdOpen(harness);
    write("first half\n");
    close();
    await setAsideUnknown(harness);
    expect(keptNames(harness)).toHaveLength(1);
    // The witness: a pass that still cannot tell keeps it.
    await setAsideUnknown(harness);
    expect(keptNames(harness)).toHaveLength(1);

    const db = new DatabaseSync(harness.folder.store);
    try {
      const weekAgo = Math.floor(Date.now() / 1000) - 7 * 24 * 60 * 60 - 60;
      db.prepare(
        "UPDATE meta SET value = json_set(value, '$.retained.since', CAST(? AS INTEGER)) WHERE key LIKE 'folder_retained:%'",
      ).run(weekAgo);
    } finally {
      db.close();
    }
    await setAsideUnknown(harness);
    expect(
      keptNames(harness),
      "a file set aside unchanged was kept past a week",
    ).toEqual([]);
  });

  it("lists a file it keeps for a program that might still write to it, and deletes it when the owner discards it", async () => {
    const harness = await noteFolder("folder-open-writer-discard");
    holdOpen(harness);
    write("first half\n");
    await setAsideUnknown(harness);
    const [name] = keptNames(harness);
    expect(name).toBeDefined();

    const kept = await harness.folder.kept();
    expect(kept.ok, JSON.stringify(kept)).toBe(true);
    if (!kept.ok) return;
    expect(kept.value.kept).toEqual([
      expect.objectContaining({
        path: name,
        from: "Note.md",
        writers: "unknown",
        until: expect.stringMatching(/^\d{4}-\d{2}-\d{2}$/),
        stopped_discard: false,
      }),
    ]);
    const status = await harness.folder.status();
    expect(status.ok, JSON.stringify(status)).toBe(true);
    if (!status.ok) return;
    const listed = status.value.files.filter((file) => file.path === name);
    expect(listed.map((file) => [file.status, file.flag])).toEqual([
      ["held", "kept"],
    ]);
    expect(listed[0]?.reason).toContain("cannot tell whether a program");

    const discarded = await harness.folder.discardKept();
    expect(discarded.ok, JSON.stringify(discarded)).toBe(true);
    if (!discarded.ok) return;
    expect(discarded.value.discarded).toEqual([name]);
    expect(discarded.value.kept).toEqual([]);
    expect(keptNames(harness)).toEqual([]);
    expect(read(harness, "Note.md")).toContain("marfa_version: 2\n");
  });

  it("lists a file it keeps under a record it cannot read, and deletes it when the owner discards it", async () => {
    const harness = await noteFolder("folder-open-writer-unread");
    holdOpen(harness);
    write("first half\n");
    close();
    await setAsideUnknown(harness);
    const [name] = keptNames(harness);
    expect(name).toBeDefined();
    const db = new DatabaseSync(harness.folder.store);
    try {
      db.prepare(
        "UPDATE meta SET value = json_set(value, '$.retained.since', 'soon') WHERE key LIKE 'folder_retained:%'",
      ).run();
    } finally {
      db.close();
    }

    await push(harness);
    expect(keptNames(harness)).toEqual([name]);
    const kept = await harness.folder.kept();
    expect(kept.ok, JSON.stringify(kept)).toBe(true);
    if (!kept.ok) return;
    expect(
      kept.value.kept,
      "a kept file whose record does not read was not listed",
    ).toEqual([
      expect.objectContaining({
        path: name,
        from: "Note.md",
        reason: "Marfa could not read its record",
      }),
    ]);

    const discarded = await harness.folder.discardKept();
    expect(discarded.ok, JSON.stringify(discarded)).toBe(true);
    if (!discarded.ok) return;
    expect(discarded.value.discarded).toEqual([name]);
    expect(discarded.value.kept).toEqual([]);
    expect(keptNames(harness)).toEqual([]);
    expect(read(harness, "Note.md")).toContain("marfa_version: 2\n");
  });

  it("keeps a file it keeps under a record it cannot read when a program wrote to it, though the owner discards", async () => {
    const harness = await noteFolder("folder-open-writer-unread-written");
    holdOpen(harness);
    write("first half\n");
    await setAsideUnknown(harness);
    const [name] = keptNames(harness);
    expect(name).toBeDefined();
    write("second half\n");
    close();
    const db = new DatabaseSync(harness.folder.store);
    try {
      db.prepare(
        "UPDATE meta SET value = json_set(value, '$.retained.since', 'soon') WHERE key LIKE 'folder_retained:%'",
      ).run();
    } finally {
      db.close();
    }

    const discarded = await harness.folder.discardKept();
    expect(discarded.ok, JSON.stringify(discarded)).toBe(true);
    if (!discarded.ok) return;
    expect(
      discarded.value.discarded,
      "a discard deleted a kept file a program wrote to, whose record does not read",
    ).toEqual([]);
    expect(keptNames(harness)).toEqual([name]);
    const kept = await harness.folder.kept();
    expect(kept.ok, JSON.stringify(kept)).toBe(true);
    if (!kept.ok) return;
    expect(kept.value.kept).toEqual([
      expect.objectContaining({
        path: name,
        reason: "Marfa could not read its record",
      }),
    ]);
  });

  it("puts back a file it kept that a program wrote to, when the owner discards the files it keeps", async () => {
    const harness = await noteFolder("folder-open-writer-discard-changed");
    holdOpen(harness);
    write("first half\n");
    await setAsideUnknown(harness);
    expect(keptNames(harness)).toHaveLength(1);
    write("second half\n");

    const discarded = await harness.folder.discardKept();
    expect(discarded.ok, JSON.stringify(discarded)).toBe(true);
    if (!discarded.ok) return;
    expect(
      [discarded.value.discarded, discarded.value.put_back.length],
      "a discard deleted a kept file a program wrote to",
    ).toEqual([[], 1]);
    expect(keptNames(harness)).toEqual([]);
    expect(read(harness, "Note.md")).toContain("first half\nsecond half\n");
  });

  it.each(["reads", "does not read"] as const)(
    "never deletes a kept file a program writes to as the owner discards it, where its record %s",
    async (record) => {
      const harness = await noteFolder(
        `folder-open-writer-discard-meanwhile-${record === "reads" ? "read" : "unread"}`,
      );
      holdOpen(harness);
      write("first half\n");
      close();
      await setAsideUnknown(harness);
      const [name] = keptNames(harness);
      expect(name).toBeDefined();
      if (record === "does not read") unreadRecord(harness);
      const before = read(harness, name!);

      const discarded = await withFault(`write-before-discard=${name!}`, () =>
        harness.folder.discardKept(),
      );
      expect(discarded.ok, JSON.stringify(discarded)).toBe(true);
      if (!discarded.ok) return;
      expect(
        discarded.value.discarded,
        "the discard deleted what a program wrote once the discard had looked",
      ).toEqual([]);
      const written = `${before}written before the discard\n`;
      if (record === "reads") {
        expect(discarded.value.put_back).toEqual(["Note.md"]);
        expect(keptNames(harness)).toEqual([]);
        expect(read(harness, "Note.md")).toBe(written);
      } else {
        expect(keptNames(harness)).toEqual([name]);
        expect(read(harness, name!)).toBe(written);
        expect(discarded.value.kept.map((file) => file.path)).toEqual([name]);
      }
    },
  );

  it("stops listing a file a stopped discard left once it is gone from the directory the discard used", async () => {
    const { harness, left } = await stoppedDiscardIn(
      "folder-discard-proved-gone",
      "Notes",
    );
    expect((await keptList(harness)).map((file) => file.path)).toContain(left);
    rmSync(join(harness.dir, left));

    expect((await harness.folder.scan()).ok).toBe(true);

    expect(await keptList(harness)).toEqual([]);
  });

  // The witness is `stops listing a file a stopped discard left once it is gone from the directory the discard used`.
  it("keeps listing a file a stopped discard left once another directory takes its directory's name, until the owner forgets it", async () => {
    const { harness, left } = await stoppedDiscardIn(
      "folder-discard-unproved",
      "Notes",
    );
    renameSync(join(harness.dir, "Notes"), join(harness.dir, "Elsewhere"));
    mkdirSync(join(harness.dir, "Notes"));

    expect((await harness.folder.scan()).ok).toBe(true);

    expect(await keptList(harness)).toContainEqual({
      path: left,
      reason: expect.stringMatching(
        /another directory now has the name.*`marfa folders kept <DIR> --forget <PATH>`/,
      ),
    });
    const moved = join(harness.dir, "Elsewhere", left.replace("Notes/", ""));
    expect(existsSync(moved)).toBe(true);
    expect(await forgotten(harness, [left])).toEqual({
      forgotten: [left],
      refused: [],
    });
    expect((await keptList(harness)).map((file) => file.path)).not.toContain(
      left,
    );
    expect(existsSync(moved), "forgetting the record deleted the file").toBe(
      true,
    );
  });

  // The witness is `stops listing a file a stopped discard left once it is gone from the directory the discard used`.
  it.each(["a symbolic link to it", "a symbolic link loop", "a file"] as const)(
    "keeps listing a file a stopped discard left once %s takes its directory's path, until the owner forgets it",
    async (replacement) => {
      const { harness, left } = await stoppedDiscardIn(
        `folder-discard-unproved-${replacement.replaceAll(" ", "-")}`,
        "Notes",
      );
      renameSync(join(harness.dir, "Notes"), join(harness.dir, "Elsewhere"));
      if (replacement === "a symbolic link to it") {
        symlinkSync(join(harness.dir, "Elsewhere"), join(harness.dir, "Notes"));
      } else if (replacement === "a symbolic link loop") {
        symlinkSync("Notes", join(harness.dir, "Notes"));
      } else {
        writeFileSync(join(harness.dir, "Notes"), "a file\n");
      }

      expect((await harness.folder.scan()).ok).toBe(true);

      expect(await keptList(harness)).toContainEqual({
        path: left,
        reason: expect.stringMatching(
          /directory Marfa set it aside in is no longer at its path.*`marfa folders kept <DIR> --forget <PATH>`/,
        ),
      });
      const kept = await harness.folder.kept();
      expect(
        kept.ok &&
          kept.value.kept.find((file) => file.path === left)?.stopped_discard,
        JSON.stringify(kept),
      ).toBe(true);
      const moved = join(harness.dir, "Elsewhere", left.replace("Notes/", ""));
      expect(await forgotten(harness, [left])).toEqual({
        forgotten: [left],
        refused: [],
      });
      expect((await keptList(harness)).map((file) => file.path)).not.toContain(
        left,
      );
      expect(existsSync(moved), "forgetting the record deleted the file").toBe(
        true,
      );
    },
  );

  it("keeps listing a file a stopped discard left while it cannot read the directory the discard used, and forgets its record only once it can", async () => {
    const { harness, left } = await stoppedDiscardIn(
      "folder-discard-unreadable-directory",
      "Notes",
    );
    const notes = join(harness.dir, "Notes");
    chmodSync(notes, 0o000);
    try {
      expect((await harness.folder.scan()).ok).toBe(true);
      expect(await keptList(harness)).toContainEqual({
        path: left,
        reason: expect.stringMatching(
          /cannot read the directory it set the file aside in/,
        ),
      });
      expect(await forgotten(harness, [left])).toEqual({
        forgotten: [],
        refused: [
          expect.stringMatching(/cannot read the directory this path is in/),
        ],
      });
    } finally {
      chmodSync(notes, 0o700);
    }
    expect(existsSync(join(harness.dir, left))).toBe(true);
    expect(await forgotten(harness, [left])).toEqual({
      forgotten: [],
      refused: [expect.stringMatching(/a file is at this path/)],
    });
    rmSync(join(harness.dir, left));
    expect((await harness.folder.scan()).ok).toBe(true);
    expect(await keptList(harness)).toEqual([]);
  });

  it("lists a file a stopped discard left under a record it cannot read until the owner forgets the record once the file is gone", async () => {
    const { harness, left } = await stoppedDiscardIn(
      "folder-discard-unread-mark",
      "",
    );
    unreadDiscardMark(harness);
    expect(await keptList(harness)).toContainEqual({
      path: left,
      reason: expect.stringMatching(/Delete the file when it is not needed/),
    });
    expect(await forgotten(harness, [left])).toEqual({
      forgotten: [],
      refused: [expect.stringMatching(/a file is at this path/)],
    });
    expect(existsSync(join(harness.dir, left))).toBe(true);

    rmSync(join(harness.dir, left));
    expect((await harness.folder.scan()).ok).toBe(true);
    expect((await harness.folder.scan()).ok).toBe(true);
    expect(await keptList(harness)).toContainEqual({
      path: left,
      reason: expect.stringMatching(
        /no file is at this path now.*`marfa folders kept <DIR> --forget <PATH>`/,
      ),
    });
    expect(await forgotten(harness, [left])).toEqual({
      forgotten: [left],
      refused: [],
    });
    expect((await keptList(harness)).map((file) => file.path)).not.toContain(
      left,
    );
  });

  it("forgets no file it keeps and no path it holds no record for", async () => {
    const harness = await noteFolder("folder-discard-forget-refused");
    holdOpen(harness);
    write("first half\n");
    close();
    await setAsideUnknown(harness);
    const [name] = keptNames(harness);
    expect(name).toBeDefined();

    expect(await forgotten(harness, [name!, "Missing.md"])).toEqual({
      forgotten: [],
      refused: [
        expect.stringMatching(/--discard/),
        expect.stringMatching(/^Missing\.md: it names no record/),
      ],
    });
    expect(keptNames(harness)).toEqual([name]);
    expect((await keptList(harness)).map((file) => file.path)).toEqual([name]);
  });

  it.each(["could not delete it", "stopped"] as const)(
    "lists a kept file under the name it is left at where a discard %s, until it is deleted",
    async (how) => {
      const harness = await noteFolder(
        `folder-open-writer-discard-${how === "stopped" ? "stopped" : "refused"}`,
      );
      holdOpen(harness);
      write("first half\n");
      close();
      await setAsideUnknown(harness);
      const [name] = keptNames(harness);
      expect(name).toBeDefined();
      const before = read(harness, name!);

      if (how === "stopped") {
        await expect(
          withFault(`crash-after-private-rename=${name!}`, () =>
            harness.folder.discardKept(),
          ),
          "the discard did not stop where the fault asks",
        ).rejects.toThrow(/crashing at/);
      } else {
        const discarded = await withFault(
          `discard-unlink-refused=${name!}`,
          () => harness.folder.discardKept(),
        );
        expect(discarded.ok, JSON.stringify(discarded)).toBe(true);
        if (!discarded.ok) return;
        expect(discarded.value.discarded).toEqual([]);
        expect(
          discarded.value.kept.map((file) =>
            keptNames(harness).includes(file.path),
          ),
          "the discard reported a kept file at a name that holds nothing",
        ).toEqual([true]);
      }
      const [left] = keptNames(harness);
      expect(keptNames(harness), "the file is not under one name").toHaveLength(
        1,
      );
      expect(left, "the witness: the discard moved the file").not.toBe(name);
      expect(read(harness, left!)).toBe(before);
      const kept = await harness.folder.kept();
      expect(kept.ok, JSON.stringify(kept)).toBe(true);
      if (!kept.ok) return;
      expect(
        kept.value.kept,
        "a kept file under the name a discard left it at was not listed there",
      ).toEqual([expect.objectContaining({ path: left, from: "Note.md" })]);

      const discarded = await harness.folder.discardKept();
      expect(discarded.ok, JSON.stringify(discarded)).toBe(true);
      if (!discarded.ok) return;
      expect(discarded.value.discarded).toEqual([name]);
      expect(keptNames(harness)).toEqual([]);
      const after = await harness.folder.kept();
      expect(after.ok && after.value.kept).toEqual([]);
    },
  );

  it.each(["unchanged", "written to"] as const)(
    "lists through a binding a file a folder keeps, and discards it %s as folders kept does",
    async (state) => {
      const harness = await noteFolder(
        `binding-kept-${state === "unchanged" ? "unchanged" : "written"}`,
      );
      holdOpen(harness);
      write("first half\n");
      await setAsideUnknown(harness);
      const [name] = keptNames(harness);
      expect(name).toBeDefined();
      if (state === "written to") write("second half\n");
      const bound = await openBindingFolder(harness);
      try {
        const kept = await bound.bound.kept();
        expect(kept.ok, JSON.stringify(kept)).toBe(true);
        if (!kept.ok) return;
        expect(kept.value).toEqual([
          expect.objectContaining({
            path: name,
            from: "Note.md",
            writers: "unknown",
            until: expect.stringMatching(/^\d{4}-\d{2}-\d{2}$/),
            stoppedDiscard: false,
          }),
        ]);

        const discarded = await bound.bound.discardKept();
        expect(discarded.ok, JSON.stringify(discarded)).toBe(true);
        if (!discarded.ok) return;
        expect(discarded.value.kept).toEqual([]);
        expect(keptNames(harness)).toEqual([]);
        if (state === "unchanged") {
          expect(discarded.value.discarded).toEqual([name]);
          expect(discarded.value.putBack).toEqual([]);
          expect(read(harness, "Note.md")).toContain("marfa_version: 2\n");
        } else {
          expect(
            discarded.value.discarded,
            "a discard through a binding deleted a kept file a program wrote to",
          ).toEqual([]);
          expect(discarded.value.putBack).toEqual(["Note.md"]);
          expect(read(harness, "Note.md")).toContain(
            "first half\nsecond half\n",
          );
        }
      } finally {
        await bound.device.close();
      }
    },
  );

  it.each(["unchanged", "written to"] as const)(
    "lists through a binding a file kept under a record it cannot read, and discards it only %s as set aside",
    async (state) => {
      const harness = await noteFolder(
        `binding-kept-unread-${state === "unchanged" ? "unchanged" : "written"}`,
      );
      holdOpen(harness);
      write("first half\n");
      await setAsideUnknown(harness);
      const [name] = keptNames(harness);
      expect(name).toBeDefined();
      if (state === "written to") write("second half\n");
      close();
      unreadRecord(harness);
      const bound = await openBindingFolder(harness);
      try {
        const kept = await bound.bound.kept();
        expect(kept.ok, JSON.stringify(kept)).toBe(true);
        if (!kept.ok) return;
        expect(kept.value).toEqual([
          expect.objectContaining({
            path: name,
            from: "Note.md",
            reason: "Marfa could not read its record",
          }),
        ]);

        const discarded = await bound.bound.discardKept();
        expect(discarded.ok, JSON.stringify(discarded)).toBe(true);
        if (!discarded.ok) return;
        if (state === "unchanged") {
          expect(discarded.value.discarded).toEqual([name]);
          expect(discarded.value.kept).toEqual([]);
          expect(keptNames(harness)).toEqual([]);
        } else {
          expect(
            discarded.value.discarded,
            "a discard through a binding deleted a kept file a program wrote to, whose record does not read",
          ).toEqual([]);
          expect(discarded.value.kept.map((file) => file.path)).toEqual([name]);
          expect(keptNames(harness)).toEqual([name]);
        }
      } finally {
        await bound.device.close();
      }
    },
  );
});
