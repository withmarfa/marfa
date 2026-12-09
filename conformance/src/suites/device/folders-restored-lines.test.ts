import { join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { answers, wireEdge } from "../../device/marfa-answers.js";
import type { WireEdgeOptions } from "../../device/marfa-answers.js";
import type { FolderDoor } from "../../device/folder-door.js";
import { asStoreBeforeItemRecord } from "./harness.js";
import type { FolderHarness } from "./harness.js";
import { put, read } from "./folders.shared.js";
import type { EdgeDoor } from "./folders.shared.js";
import { ID, filesIn, restored } from "./folders-unproven.shared.js";

const SHELF = "01a00000-0000-7000-8000-0000000c0e51";
const LATER = "01a00000-0000-7000-8000-0000000c0e52";
const shelf: WireEdgeOptions = {
  id: "01a00000-0000-7000-8000-0000000c0e53",
  from_id: ID,
  to_id: SHELF,
  edge_type: "about",
};
const later: WireEdgeOptions = {
  id: "01a00000-0000-7000-8000-0000000c0e54",
  from_id: ID,
  to_id: LATER,
  edge_type: "about",
};

let harness: FolderHarness | undefined;

afterEach(async () => {
  await harness?.stop();
  harness = undefined;
});

/** The note at version 3 with tag `a` and `about [[Shelf]]`, pulled into `Note.md`; `Later` is another note. */
async function pulledNote(label: string) {
  let door: FolderDoor | undefined;
  const made = await restored(label, undefined, {
    tags: ["a"],
    edges: [shelf],
    others: [
      { id: SHELF, properties: { title: "Shelf", body: "Shelf\n" } },
      { id: LATER, properties: { title: "Later", body: "Later\n" } },
    ],
    door: (opened) => {
      door = opened;
    },
  });
  harness = made.harness;
  const pulled = await made.harness.folder.pull();
  expect(pulled.ok, JSON.stringify(pulled)).toBe(true);
  return { made, door: () => door! };
}

/** Another client adds `tag` and `edge` to the note, which leaves its version as it was. */
function addedElsewhere(
  door: FolderDoor,
  edges: EdgeDoor,
  tag: string,
  edge: WireEdgeOptions,
): void {
  const row = door.rows.get(ID)!;
  const tags = [...(row.tags ?? []), tag];
  door.rows.set(ID, { ...row, tags });
  edges.logItem("metadata.changed", answers.updated(door.wire(ID), tags));
  edges.create(edge);
}

/** Another client edits the note's text, which raises its version. */
function editedElsewhere(door: FolderDoor, edges: EdgeDoor, body: string) {
  const row = door.rows.get(ID)!;
  edges.logItem(
    "item.updated",
    door.update(ID, {
      properties: { body },
      properties_mode: "merge",
      version: row.version,
    }),
  );
}

/** Puts the server back to a point where it holds version 3 of the note with "three" and every tag and edge it holds now, as a restore does, and the device reads it again. */
async function restoredToThree(
  made: FolderHarness,
  door: FolderDoor,
  edges: EdgeDoor,
): Promise<void> {
  const row = door.rows.get(ID)!;
  const properties = { title: "Note", body: "three\n" };
  door.rows.set(ID, { ...row, properties, version: 3 });
  const about = [...edges.edges.values()]
    .filter((edge) => edge.from_id === ID && edge.edge_type === "about")
    .map((edge) => wireEdge(edge));
  made.items["core.note"]![0] = {
    item: {
      id: ID,
      version: 3,
      properties,
      edges: { about: { data: about, next_cursor: null } },
    },
    tags: row.tags ?? [],
  };
  const hydrated = await made.folder.hydrate();
  expect(hydrated.ok, JSON.stringify(hydrated)).toBe(true);
}

function tagWrites(made: FolderHarness, mark: number): string[] {
  return made.server.requests.slice(mark).flatMap((request) => {
    const [, items, id, tags, tag] = request.pathname.split("/");
    if (items !== "items" || tags !== "tags" || id !== ID) return [];
    return request.method === "DELETE"
      ? [`remove ${decodeURIComponent(tag ?? "")}`]
      : [`${request.method} ${request.body}`];
  });
}

function edgeDeletes(made: FolderHarness, mark: number): string[] {
  return made.server.requests
    .slice(mark)
    .filter(
      (request) =>
        request.method === "DELETE" && request.pathname.startsWith("/edges/"),
    )
    .map((request) => request.pathname);
}

function behind(
  pushed: Awaited<ReturnType<FolderHarness["folder"]["push"]>>,
): string[] {
  if (!pushed.ok) return [];
  return [...(pushed.value.drain.flagged ?? []), ...pushed.value.scan.flagged]
    .filter((file) => file.path === "Note.md" && file.flag === "behind")
    .map((file) => file.reason);
}

function withoutLine(text: string, line: RegExp): string {
  expect(text).toMatch(line);
  return text.replace(line, "");
}

describe("a version line a restore brings back", () => {
  it("removes a tag and an edge every file written under the restored version line showed, at once, and keeps those a buffer read before the restore never showed", async () => {
    const { made, door } = await pulledNote("restored-line-fresh");
    const before = read(made.harness, "Note.md");
    expect(before).toMatch(/^marfa_version: 3$/m);
    expect(before).toContain("[[Shelf]]");
    expect(before).not.toContain("[[Later]]");

    addedElsewhere(door(), made.edges, "b", later);
    expect((await made.harness.folder.push()).ok).toBe(true);
    const shown = read(made.harness, "Note.md");
    expect(shown).toMatch(/^marfa_version: 3$/m);
    expect(shown).toContain("[[Later]]");
    expect(shown).toMatch(/^ {2}- b$/m);
    editedElsewhere(door(), made.edges, "four\n");
    expect((await made.harness.folder.push()).ok).toBe(true);
    expect(read(made.harness, "Note.md")).toMatch(/^marfa_version: 4$/m);

    await restoredToThree(made.harness, door(), made.edges);
    expect((await made.harness.folder.pull()).ok).toBe(true);
    // The file still holds version 4, which the restored server no longer holds: it is kept as a conflicted copy, and the
    // restored note is written in its place once the copy is placed.
    expect((await made.harness.folder.push()).ok).toBe(true);
    expect((await made.harness.folder.push()).ok).toBe(true);
    const kept = Object.entries(filesIn(made.harness)).filter(
      ([, file]) => file.body === "four\n",
    );
    expect(kept.map(([name]) => name)).not.toContain("Note.md");
    expect(kept).toHaveLength(1);
    const fresh = read(made.harness, "Note.md");
    expect(fresh).toMatch(/^marfa_version: 3$/m);
    expect(fresh).toContain("three\n");
    expect(fresh).toContain("[[Later]]");
    expect(fresh).toMatch(/^ {2}- b$/m);

    // A buffer read before the restore under the same version line, before b and Later were added.
    let mark = made.harness.server.requests.length;
    put(made.harness, "Note.md", before);
    const stale = await made.harness.folder.push();
    expect(stale.ok, JSON.stringify(stale)).toBe(true);
    expect(
      tagWrites(made.harness, mark),
      "a buffer read before the restore took away a tag it never showed",
    ).toEqual([]);
    expect(
      edgeDeletes(made.harness, mark),
      "a buffer read before the restore removed an edge it never showed",
    ).toEqual([]);
    expect(behind(stale)).toContainEqual(
      expect.stringMatching(/^tag b not sent: /),
    );
    expect(behind(stale)).toContainEqual(
      expect.stringMatching(/about \[\[Later\]\] not removed: /),
    );

    // A buffer read after the restore: every file under version line 3 showed tag a and Shelf.
    mark = made.harness.server.requests.length;
    put(
      made.harness,
      "Note.md",
      withoutLine(
        withoutLine(fresh, /^ {2}- a\n/m),
        /^ {2}- "?\[\[Shelf\]\]"?\n/m,
      ),
    );
    const taken = await made.harness.folder.push();
    expect(taken.ok, JSON.stringify(taken)).toBe(true);
    expect(tagWrites(made.harness, mark)).toEqual(["remove a"]);
    expect(edgeDeletes(made.harness, mark)).toEqual([`/edges/${shelf.id}`]);
    expect(behind(taken)).toEqual([]);
  });
});

describe("a tag line under the version line a pull last wrote", () => {
  it("does not add again a tag a pull took out under the same version line, when a buffer read before that pull still shows it", async () => {
    const { made, door } = await pulledNote("tag-taken-out-same-line");
    const before = read(made.harness, "Note.md");
    expect(before).toMatch(/^ {2}- a$/m);
    const row = door().rows.get(ID)!;
    door().rows.set(ID, { ...row, tags: [] });
    made.edges.logItem(
      "metadata.changed",
      answers.updated(door().wire(ID), []),
    );
    expect((await made.harness.folder.push()).ok).toBe(true);
    const pulled = read(made.harness, "Note.md");
    expect(pulled).not.toMatch(/^ {2}- a$/m);
    expect(pulled).toMatch(/^marfa_version: 3$/m);

    const mark = made.harness.server.requests.length;
    // The witness: tag c, which no pull took out, is added from the same buffer.
    put(
      made.harness,
      "Note.md",
      before.replace(/^ {2}- a\n/m, "  - a\n  - c\n"),
    );
    const pushed = await made.harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(tagWrites(made.harness, mark)).toEqual([
      `POST ${JSON.stringify({ tags: ["c"] })}`,
    ]);
    expect(behind(pushed)).toContainEqual(
      expect.stringMatching(
        /^tag a not sent: it changed at this file's version/,
      ),
    );
  });
});

describe("a tag line at the upgrade from a release with no edge record", () => {
  it("removes the tag a buffer read after an upgrade from a release with no edge record takes out, at once", async () => {
    const { made } = await pulledNote("tag-upgraded-proven");
    asStoreBeforeItemRecord(join(made.harness.dir, ".marfa", "core.sqlite"));
    const shown = read(made.harness, "Note.md");
    expect(shown).toMatch(/^marfa_version: 3$/m);

    const mark = made.harness.server.requests.length;
    put(made.harness, "Note.md", withoutLine(shown, /^ {2}- a\n/m));
    const pushed = await made.harness.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(tagWrites(made.harness, mark)).toEqual(["remove a"]);
    expect(behind(pushed)).toEqual([]);
  });
});
