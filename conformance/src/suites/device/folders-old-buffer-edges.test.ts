import { existsSync, readdirSync, rmSync } from "node:fs";
import { DatabaseSync } from "node:sqlite";
import { join } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  answers,
  edgeEvent,
  refusal,
  wireEdge,
} from "../../device/marfa-answers.js";
import type { WireEdgeOptions } from "../../device/marfa-answers.js";
import type { FolderDoor } from "../../device/folder-door.js";
import { StreamFeed } from "../../device/scripted-server.js";
import type {
  Answer,
  RecordedRequest,
  SseFrame,
} from "../../device/scripted-server.js";
import { asStoreBeforeItemRecord, folderHarness } from "./harness.js";
import type { FolderHarness } from "./harness.js";
import {
  EdgeDoor,
  heldEdges,
  put,
  read,
  scriptFolderWrites,
  sentEdgeWrites,
  sentUpdates,
} from "./folders.shared.js";

let harness: FolderHarness | undefined;

afterEach(async () => {
  await harness?.stop();
  harness = undefined;
});

const note = "01a00000-0000-7000-8000-00000000e2a1";
const shelf = "01a00000-0000-7000-8000-00000000e2a2";
const about: WireEdgeOptions = {
  id: "01a00000-0000-7000-8000-00000000e2a3",
  from_id: note,
  to_id: shelf,
  edge_type: "about",
};
const laterShelf = "01a00000-0000-7000-8000-00000000e2a4";
const later: WireEdgeOptions = {
  id: "01a00000-0000-7000-8000-00000000e2a5",
  from_id: note,
  to_id: laterShelf,
  edge_type: "about",
};

/** A note pulled into `Kept.md`, with `held` edges at the start, and a second shelf `Later` where `withLater`; the event stream is held open while `watching`. `creating` answers a create in place of the door, and `busy` an update or a tag write. */
async function pulled(
  label: string,
  held: WireEdgeOptions[] = [],
  withLater = false,
  {
    creating,
    busy,
  }: {
    creating?: (answer: Answer, request: RecordedRequest) => Answer;
    busy?: (request: RecordedRequest) => Answer | undefined;
  } = {},
) {
  const edges = new EdgeDoor();
  for (const edge of held) edges.hold(edge);
  const feed = new StreamFeed();
  const live = edges.held(feed);
  const replay = edges.stream();
  let watching = false;
  const drawn = (id: string) => ({
    about: {
      data: held
        .filter((edge) => edge.from_id === id)
        .map((edge) => wireEdge(edge)),
      next_cursor: null,
    },
  });
  const made = await folderHarness(label, {
    items: {
      "core.note": [
        {
          item: {
            id: note,
            properties: { title: "Kept", body: "Kept\n" },
            edges: drawn(note),
          },
          tags: ["a"],
        },
        {
          item: { id: shelf, properties: { title: "Shelf", body: "Shelf\n" } },
        },
        ...(withLater
          ? [
              {
                item: {
                  id: laterShelf,
                  properties: { title: "Later", body: "Later\n" },
                },
              },
            ]
          : []),
      ],
    },
    events: [(request) => (watching ? live : replay)(request)],
  });
  harness = made;
  let door: FolderDoor | undefined;
  scriptFolderWrites(made, {
    edges,
    door: (opened) => {
      door = opened;
    },
    ...(creating === undefined ? {} : { creating }),
    ...(busy === undefined ? {} : { updating: busy, tagging: busy }),
  });
  expect((await made.folder.pull()).ok).toBe(true);
  const tell = (frame: SseFrame) => {
    edges.events.push(frame);
    feed.push(frame);
  };
  const elsewhere = {
    /** Another client adds `about` to the note, which leaves its version as it was. */
    addAbout() {
      edges.hold(about);
      tell(
        edgeEvent(
          String(edges.events.length + 2),
          "edge.created",
          wireEdge(about),
        ),
      );
    },
    removeAbout() {
      const held = edges.edges.get(about.id)!;
      edges.edges.delete(about.id);
      tell(
        edgeEvent(
          String(edges.events.length + 2),
          "edge.deleted",
          wireEdge(held),
        ),
      );
    },
    /** Another client adds `about Later`, which leaves the note's version as it was. */
    addLater() {
      edges.hold(later);
      tell(
        edgeEvent(
          String(edges.events.length + 2),
          "edge.created",
          wireEdge(later),
        ),
      );
    },
    addTag(tag: string) {
      const row = door!.rows.get(note)!;
      const tags = [...(row.tags ?? []), tag];
      door!.rows.set(note, { ...row, tags });
      edges.logItem(
        "metadata.changed",
        answers.updated(door!.wire(note), tags),
      );
      feed.push(edges.events.at(-1)!);
    },
    removeTag(tag: string) {
      const row = door!.rows.get(note)!;
      const tags = (row.tags ?? []).filter((held) => held !== tag);
      door!.rows.set(note, { ...row, tags });
      edges.logItem(
        "metadata.changed",
        answers.updated(door!.wire(note), tags),
      );
      feed.push(edges.events.at(-1)!);
    },
    /** Another client moves the note to the bin, which leaves its version as it was. */
    trash() {
      door!.trash(note);
      const row = door!.rows.get(note)!;
      edges.logItem(
        "item.trashed",
        answers.updated(door!.wire(note), row.tags ?? []),
      );
      feed.push(edges.events.at(-1)!);
    },
    /** Another client purges the note from the bin. */
    purge() {
      const row = door!.rows.get(note)!;
      const wire = answers.updated(door!.wire(note), row.tags ?? []);
      door!.rows.delete(note);
      edges.logItem("item.purged", wire);
      feed.push(edges.events.at(-1)!);
    },
    restore() {
      const row = door!.rows.get(note)!;
      door!.rows.set(note, { ...row, trashed: false });
      edges.logItem(
        "item.restored",
        answers.updated(door!.wire(note), row.tags ?? []),
      );
      feed.push(edges.events.at(-1)!);
    },
    /** Another client edits the note's text, which raises its version. */
    editBody(body: string) {
      const row = door!.rows.get(note)!;
      edges.logItem(
        "item.updated",
        door!.update(note, {
          properties: { body },
          properties_mode: "merge",
          version: row.version,
        }),
      );
      feed.push(edges.events.at(-1)!);
    },
  };
  return {
    made,
    edges,
    feed,
    elsewhere,
    door: () => door!,
    watch: () => {
      watching = true;
      return made.folder.watch();
    },
  };
}

function withBody(text: string, body: string): string {
  return text.replace(/\n---\n[\s\S]*$/, `\n---\n${body}\n`);
}

function withoutAbout(text: string): string {
  return text.replace(/^about:.*\n(?: {2}- .*\n)*/m, "");
}

function edgeDeletes(made: FolderHarness, mark: number) {
  return made.server.requests
    .slice(mark)
    .filter(
      (request) =>
        request.method === "DELETE" && request.target.startsWith("/edges/"),
    );
}

function tagWrites(made: FolderHarness, mark: number) {
  return made.server.requests
    .slice(mark)
    .filter((request) => request.target.includes("/tags"));
}

/** Sets the store back to the shape a release before the item record left it, which the next push upgrades. */
function asStoreFromReleaseBeforeItemRecord(made: FolderHarness): void {
  asStoreBeforeItemRecord(join(made.dir, ".marfa", "core.sqlite"));
}

function storeVersion(made: FolderHarness): number {
  const db = new DatabaseSync(join(made.dir, ".marfa", "core.sqlite"));
  try {
    return Number(
      (db.prepare("PRAGMA user_version").get() as { user_version: number })
        .user_version,
    );
  } finally {
    db.close();
  }
}

/** Ends the binding of `path` and takes its file away, as when its item leaves the directory: no door ends a binding and leaves the item in the directory's query. */
function endBinding(made: FolderHarness, path: string): void {
  const db = new DatabaseSync(join(made.dir, ".marfa", "core.sqlite"));
  try {
    db.prepare("DELETE FROM folder_files WHERE path = ?").run(path);
  } finally {
    db.close();
  }
  rmSync(join(made.dir, path));
}

/** The body of a file the folder wrote. */
function bodyOf(text: string): string {
  return text.replace(/^[\s\S]*?\n---\n/, "").replace(/\n$/, "");
}

function edgeCreates(made: FolderHarness, mark: number) {
  return made.server.requests
    .slice(mark)
    .filter(
      (request) =>
        request.method === "POST" && request.pathname.startsWith("/edges"),
    )
    .map((request) => request.body);
}

function judgedFlags(
  pushed: Awaited<ReturnType<FolderHarness["folder"]["push"]>>,
): string[] {
  if (!pushed.ok) return [];
  return [...(pushed.value.drain.flagged ?? []), ...pushed.value.scan.flagged]
    .filter((file) => file.path === "Kept.md" && file.flag === "behind")
    .map((file) => file.reason);
}

describe("an edge line a buffer read before a pull never showed", () => {
  it("keeps the edge whose line a pull wrote into the file under the same version line after a buffer was read, when that buffer is saved", async () => {
    const { made, elsewhere } = await pulled("folder-edge-old-buffer");
    const buffer = read(made, "Kept.md");
    expect(buffer, "the buffer shows no edge").not.toContain("Shelf");
    expect(buffer).toMatch(/^marfa_version: 1$/m);
    elsewhere.addAbout();
    elsewhere.addTag("b");
    expect((await made.folder.push()).ok).toBe(true);
    const pulledText = read(made, "Kept.md");
    expect(pulledText, "the pull wrote the edge line").toContain("[[Shelf]]");
    expect(pulledText, "the pull wrote the tag").toContain("\n  - b\n");
    expect(pulledText, "under the buffer's version line").toMatch(
      /^marfa_version: 1$/m,
    );

    const mark = made.server.requests.length;
    put(made, "Kept.md", withBody(buffer, "Kept, mine"));
    const pushed = await made.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    // The witness that a save which takes out a line it showed deletes the edge is the next test.
    expect(
      edgeDeletes(made, mark),
      "the old buffer removed an edge whose line it never showed",
    ).toEqual([]);
    expect(
      tagWrites(made, mark),
      "the old buffer took away a tag another client added, which it never saw",
    ).toEqual([]);
    expect(
      sentUpdates(made).filter((sent) => sent.id === note),
      "the old buffer's edit never went",
    ).toHaveLength(1);
    expect(
      read(made, "Kept.md"),
      "the edge line did not come back into the file",
    ).toContain("[[Shelf]]");
    expect(read(made, "Kept.md")).toContain("Kept, mine");
    expect(
      pushed.ok &&
        pushed.value.scan.flagged
          .filter((file) => file.path === "Kept.md")
          .map((file) => file.reason),
      "the edge was kept without a word",
    ).toContainEqual(expect.stringMatching(/the “about” link to “Shelf”/));
  });

  it("deletes the edge whose line a buffer takes out after the file showed it under an earlier version line", async () => {
    const { made, elsewhere } = await pulled("folder-edge-shown-earlier");
    elsewhere.addAbout();
    expect((await made.folder.push()).ok).toBe(true);
    expect(read(made, "Kept.md")).toMatch(/^marfa_version: 1$/m);
    elsewhere.editBody("Kept, later\n");
    expect((await made.folder.push()).ok).toBe(true);
    const shown = read(made, "Kept.md");
    expect(shown).toContain("[[Shelf]]");
    expect(shown).toMatch(/^marfa_version: 2$/m);

    const mark = made.server.requests.length;
    put(made, "Kept.md", withBody(withoutAbout(shown), "Kept, mine"));
    const pushed = await made.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(
      edgeDeletes(made, mark).map((request) => request.pathname),
      "a line the buffer showed and the person took out left its edge",
    ).toEqual([`/edges/${about.id}`]);
    expect(read(made, "Kept.md")).not.toContain("[[Shelf]]");
  });

  it("keeps the edge, flagged, when a buffer read after the pull at the same version line takes its line out", async () => {
    const { made, elsewhere, edges } = await pulled(
      "folder-edge-same-line-taken",
    );
    elsewhere.addAbout();
    expect((await made.folder.push()).ok).toBe(true);
    const shown = read(made, "Kept.md");
    expect(shown).toContain("[[Shelf]]");
    expect(shown).toMatch(/^marfa_version: 1$/m);

    const mark = made.server.requests.length;
    put(made, "Kept.md", withBody(withoutAbout(shown), "Kept, mine"));
    const pushed = await made.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    // A buffer that showed the line cannot be told from one read before the pull: both carry line 1.
    expect(edgeDeletes(made, mark)).toEqual([]);
    expect(heldEdges(edges)).toEqual([`${note} about ${shelf}`]);
    expect(read(made, "Kept.md")).toContain("[[Shelf]]");
    expect(
      pushed.ok &&
        pushed.value.scan.flagged
          .filter((file) => file.path === "Kept.md")
          .map((file) => file.reason),
    ).toContainEqual(
      expect.stringMatching(
        /^Marfa didn't remove the “about” link to “Shelf”, because .*Make the change in Marfa, or edit the file's text, save, and make it again once the file updates\.$/,
      ),
    );
  });

  it("sends no edge removal from a buffer behind the version line a pull wrote an edge under, and flags it behind", async () => {
    const { made, elsewhere } = await pulled("folder-edge-older-line");
    const buffer = read(made, "Kept.md");
    expect(buffer).toMatch(/^marfa_version: 1$/m);
    elsewhere.addAbout();
    elsewhere.editBody("Kept\n\nAdded elsewhere.\n");
    expect((await made.folder.push()).ok).toBe(true);
    const pulledText = read(made, "Kept.md");
    expect(pulledText).toContain("[[Shelf]]");
    expect(pulledText).toMatch(/^marfa_version: 2$/m);

    const mark = made.server.requests.length;
    put(made, "Kept.md", withBody(buffer, "Kept, mine"));
    const pushed = await made.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    // The witness is "deletes the edge whose line a buffer takes out after the file showed it under an earlier version line".
    expect(
      edgeDeletes(made, mark),
      "a buffer behind the item removed an edge it never showed",
    ).toEqual([]);
    expect(
      sentUpdates(made).filter((sent) => sent.id === note),
      "the old buffer's edit never went",
    ).toHaveLength(1);
    expect(read(made, "Kept.md")).toContain("[[Shelf]]");
    expect(
      pushed.ok &&
        pushed.value.scan.flagged
          .filter((file) => file.path === "Kept.md" && file.flag === "behind")
          .map((file) => file.reason),
      "the unsent removal went without a word",
    ).toContainEqual(expect.stringMatching(/the “about” link to “Shelf”/));
  });

  it("does not make again an edge a pull removed under the same version line, when a buffer read before that pull still shows it", async () => {
    const { made, elsewhere, edges } = await pulled(
      "folder-edge-old-buffer-removed",
      [about],
    );
    const buffer = read(made, "Kept.md");
    expect(buffer, "the buffer shows the edge").toContain("[[Shelf]]");
    elsewhere.removeAbout();
    expect((await made.folder.push()).ok).toBe(true);
    const pulledText = read(made, "Kept.md");
    expect(pulledText, "the pull took the line out").not.toContain("[[Shelf]]");
    expect(pulledText).toMatch(/^marfa_version: 1$/m);

    const mark = made.server.requests.length;
    put(made, "Kept.md", withBody(buffer, "Kept, mine"));
    const pushed = await made.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    // The witness is the next test: a line added to a buffer read at a later version line is made.
    expect(
      made.server.requests
        .slice(mark)
        .filter(
          (request) =>
            request.method === "POST" && request.pathname.startsWith("/edges"),
        )
        .map((request) => request.body),
      "the old buffer made again an edge removed elsewhere",
    ).toEqual([]);
    expect(heldEdges(edges)).toEqual([]);
    expect(read(made, "Kept.md")).not.toContain("[[Shelf]]");
    expect(
      pushed.ok &&
        pushed.value.scan.flagged
          .filter((file) => file.path === "Kept.md")
          .map((file) => file.reason),
    ).toContainEqual(expect.stringMatching(/the “about” link to “Shelf”/));
  });

  it("does not make again an edge a pull removed under a later version line, when a buffer read before that pull is saved", async () => {
    const { made, elsewhere, edges } = await pulled(
      "folder-edge-older-line-removed",
      [about],
    );
    const buffer = read(made, "Kept.md");
    expect(buffer, "the buffer shows the edge").toContain("[[Shelf]]");
    elsewhere.removeAbout();
    elsewhere.editBody("Kept\n\nAdded elsewhere.\n");
    expect((await made.folder.push()).ok).toBe(true);
    const pulledText = read(made, "Kept.md");
    expect(pulledText).not.toContain("[[Shelf]]");
    expect(pulledText).toMatch(/^marfa_version: 2$/m);

    const mark = made.server.requests.length;
    put(made, "Kept.md", withBody(buffer, "Kept, mine"));
    const pushed = await made.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    // The witness is "makes the edge a buffer adds once the item moved past the version line its edge was removed under".
    expect(
      made.server.requests
        .slice(mark)
        .filter(
          (request) =>
            request.method === "POST" && request.pathname.startsWith("/edges"),
        )
        .map((request) => request.body),
      "the old buffer made again an edge removed elsewhere",
    ).toEqual([]);
    expect(
      sentUpdates(made).filter((sent) => sent.id === note),
      "the old buffer's edit never went",
    ).toHaveLength(1);
    expect(
      pushed.ok &&
        pushed.value.scan.flagged
          .filter((file) => file.path === "Kept.md" && file.flag === "behind")
          .map((file) => file.reason),
    ).toContainEqual(expect.stringMatching(/the “about” link to “Shelf”/));
    expect(heldEdges(edges)).toEqual([]);
  });

  it("does not make again a removed edge on a second save of the same old buffer before the next pull", async () => {
    const { made, elsewhere, edges } = await pulled(
      "folder-edge-older-line-removed-twice",
      [about],
    );
    const buffer = read(made, "Kept.md");
    expect(buffer, "the buffer shows the edge").toContain("[[Shelf]]");
    elsewhere.removeAbout();
    elsewhere.editBody("Kept\n\nAdded elsewhere.\n");
    expect((await made.folder.push()).ok).toBe(true);
    expect(read(made, "Kept.md")).toMatch(/^marfa_version: 2$/m);

    const mark = made.server.requests.length;
    const byId = buffer.replace("[[Shelf]]", `[[${shelf}]]`);
    put(made, "Kept.md", withBody(byId, "Kept, mine"));
    const first = await made.folder.scan();
    expect(first.ok, JSON.stringify(first)).toBe(true);
    // The witness that a buffer's line is made is "makes the edge a buffer adds once the item moved past the version line its edge was removed under".
    put(made, "Kept.md", withBody(byId, "Kept, mine, more"));
    expect((await made.folder.scan()).ok).toBe(true);
    const pushed = await made.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(
      made.server.requests
        .slice(mark)
        .filter(
          (request) =>
            request.method === "POST" &&
            request.pathname.startsWith("/edges") &&
            // The conflicted copy's own file asks for its place in the folder.
            !String(request.body).includes('"in-folder"'),
        )
        .map((request) => request.body),
      "the old buffer made again an edge removed elsewhere",
    ).toEqual([]);
    expect(heldEdges(edges)).toEqual([]);
  });

  it("makes the edge a buffer adds once the item moved past the version line its edge was removed under", async () => {
    const { made, elsewhere, edges } = await pulled(
      "folder-edge-removed-added-later",
      [about],
    );
    const buffer = read(made, "Kept.md");
    elsewhere.removeAbout();
    expect((await made.folder.push()).ok).toBe(true);
    elsewhere.editBody("Kept, later\n");
    expect((await made.folder.push()).ok).toBe(true);
    const shown = read(made, "Kept.md");
    expect(shown).toMatch(/^marfa_version: 2$/m);
    const aboutLine = buffer.match(/^about:.*\n(?: {2}- .*\n)*/m)![0];
    put(
      made,
      "Kept.md",
      withBody(
        shown.replace(/^marfa_version: 2\n/m, (line) => line + aboutLine),
        "Kept, mine",
      ),
    );
    const pushed = await made.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(sentEdgeWrites(made)).toEqual([`create ${note} about ${shelf}`]);
    expect(heldEdges(edges)).toEqual([`${note} about ${shelf}`]);
  });
});

function flagged(
  pushed: Awaited<ReturnType<FolderHarness["folder"]["push"]>>,
  flag?: string,
) {
  return pushed.ok
    ? pushed.value.scan.flagged
        .filter(
          (file) =>
            file.path === "Kept.md" &&
            (flag === undefined || file.flag === flag),
        )
        .map((file) => file.reason)
    : [];
}

describe("an edge or tag line a buffer read before its item left the folder never showed", () => {
  /** The note leaves the folder for the bin and comes back at the same version, with `meanwhile` done elsewhere once it is restored and before the folder pulls it back, and `whileAway` done to the store while the note is in the bin. The server refuses an edge or a tag on an item in the bin. */
  async function awayAndBack(
    pulledNote: Awaited<ReturnType<typeof pulled>>,
    meanwhile: () => void,
    whileAway: () => void = () => {},
  ) {
    const { made, elsewhere } = pulledNote;
    elsewhere.trash();
    expect((await made.folder.push()).ok).toBe(true);
    expect(
      existsSync(join(made.dir, "Kept.md")),
      "the pull left the binned note's file",
    ).toBe(false);
    whileAway();
    elsewhere.restore();
    meanwhile();
    expect((await made.folder.push()).ok).toBe(true);
    const back = read(made, "Kept.md");
    expect(back, "under the buffer's version line").toMatch(
      /^marfa_version: 1$/m,
    );
    return back;
  }

  it("keeps an edge another client added after its item came back from the bin, when a buffer read before the item left the folder is saved", async () => {
    const pulledNote = await pulled("folder-edge-away-and-back");
    const { made, elsewhere, edges } = pulledNote;
    const buffer = read(made, "Kept.md");
    expect(buffer).not.toContain("Shelf");
    const back = await awayAndBack(pulledNote, () => elsewhere.addAbout());
    expect(back, "the pull wrote the edge line").toContain("[[Shelf]]");

    const mark = made.server.requests.length;
    put(made, "Kept.md", withBody(buffer, "Kept, mine"));
    const pushed = await made.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    // The witness is "removes an edge whose line a buffer takes out after its item came back, once the item is past the version it came back at".
    expect(
      edgeDeletes(made, mark),
      "the old buffer removed an edge added while the item was away",
    ).toEqual([]);
    expect(heldEdges(edges)).toEqual([`${note} about ${shelf}`]);
    expect(
      sentUpdates(made).filter((sent) => sent.id === note),
      "the old buffer's edit never went",
    ).toHaveLength(1);
    expect(read(made, "Kept.md")).toContain("[[Shelf]]");
    expect(flagged(pushed, "behind")).toContainEqual(
      expect.stringMatching(
        /^Marfa didn't remove the “about” link to “Shelf”, because .*Make the change in Marfa, or edit the file's text, save, and make it again once the file updates\.$/,
      ),
    );
  });

  it("keeps an edge another client added after its item came back from the bin, when a buffer read before an upgrade from a release with no edge record is saved", async () => {
    const pulledNote = await pulled("folder-edge-upgraded-away-and-back");
    const { made, elsewhere, edges } = pulledNote;
    const current = storeVersion(made);
    const buffer = read(made, "Kept.md");
    expect(buffer).not.toContain("Shelf");
    asStoreFromReleaseBeforeItemRecord(made);
    const back = await awayAndBack(pulledNote, () => elsewhere.addAbout());
    expect(storeVersion(made), "the push upgraded the store").toBe(current);
    expect(back, "the pull wrote the edge line").toContain("[[Shelf]]");

    const mark = made.server.requests.length;
    put(made, "Kept.md", withBody(buffer, "Kept, mine"));
    const pushed = await made.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    // The witness is "removes an edge whose line a buffer takes out after its item came back, once the item is past the version it came back at".
    expect(
      edgeDeletes(made, mark),
      "the old buffer removed an edge added while the item was away",
    ).toEqual([]);
    expect(heldEdges(edges)).toEqual([`${note} about ${shelf}`]);
    expect(
      sentUpdates(made).filter((sent) => sent.id === note),
      "the old buffer's edit never went",
    ).toHaveLength(1);
    expect(flagged(pushed, "behind")).toContainEqual(
      expect.stringMatching(
        /^Marfa didn't remove the “about” link to “Shelf”, because .*Make the change in Marfa, or edit the file's text, save, and make it again once the file updates\.$/,
      ),
    );
  });

  it("keeps an edge and a tag another client added after its item came back from the bin, when the item was in the bin at an upgrade from a release with no edge record and a buffer read before is saved", async () => {
    const pulledNote = await pulled("folder-edge-upgraded-in-the-bin");
    const { made, elsewhere, edges } = pulledNote;
    const current = storeVersion(made);
    const buffer = read(made, "Kept.md");
    expect(buffer).not.toContain("Shelf");
    expect(buffer).not.toContain("\n  - k9\n");
    // That release kept no record for an item no file was bound to.
    const back = await awayAndBack(
      pulledNote,
      () => {
        elsewhere.addAbout();
        elsewhere.addTag("k9");
      },
      () => asStoreFromReleaseBeforeItemRecord(made),
    );
    expect(storeVersion(made), "the push upgraded the store").toBe(current);
    expect(back, "the pull wrote the edge line").toContain("[[Shelf]]");
    expect(back, "the pull wrote the tag").toContain("\n  - k9\n");

    const mark = made.server.requests.length;
    put(made, "Kept.md", withBody(buffer, "Kept, mine"));
    const pushed = await made.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    // The witness is "removes the edge whose line a buffer read after an upgrade from a release with no edge record takes out, at once": a line the upgrade proves lets a removal through.
    expect(
      edgeDeletes(made, mark),
      "the old buffer removed an edge added while the item was away",
    ).toEqual([]);
    expect(
      tagWrites(made, mark),
      "the old buffer took away a tag added while the item was away",
    ).toEqual([]);
    expect(heldEdges(edges)).toEqual([`${note} about ${shelf}`]);
    expect(
      sentUpdates(made).filter((sent) => sent.id === note),
      "the old buffer's edit never went",
    ).toHaveLength(1);
    expect(flagged(pushed, "behind")).toEqual(
      expect.arrayContaining([
        "Marfa didn't remove the “about” link to “Shelf”, because it doesn't have a full record of this version of the file, so it can't tell the file apart from an older copy of it. Make the change in Marfa, or edit the file's text, save, and make it again once the file updates.",
        "Marfa didn't remove the tag “k9”, because it doesn't have a full record of this version of the file, so it can't tell the file apart from an older copy of it. Make the change in Marfa, or edit the file's text, save, and make it again once the file updates.",
      ]),
    );

    // The save changed the text, so once the file updates the same change goes when made again.
    expect((await made.folder.push()).ok).toBe(true);
    const updated = read(made, "Kept.md");
    expect(updated, "the file updated").toMatch(/^marfa_version: 2$/m);
    expect(updated).toContain("[[Shelf]]");
    expect(updated).toContain("\n  - k9\n");
    const again = made.server.requests.length;
    put(made, "Kept.md", withoutAbout(updated).replace("\n  - k9\n", "\n"));
    const sent = await made.folder.push();
    expect(sent.ok, JSON.stringify(sent)).toBe(true);
    expect(edgeDeletes(made, again)).toHaveLength(1);
    expect(
      tagWrites(made, again).map(
        (request) => `${request.method} ${request.pathname}`,
      ),
    ).toEqual([`DELETE /items/${note}/tags/k9`]);
    expect(heldEdges(edges)).toEqual([]);
    expect(flagged(sent, "behind")).toEqual([]);
  });

  it("makes again no edge or tag another client removed after its item came back from the bin, when the item was in the bin at an upgrade from a release with no edge record and a buffer read before is saved", async () => {
    const pulledNote = await pulled("folder-edge-upgraded-in-the-bin-removed", [
      about,
    ]);
    const { made, elsewhere, edges } = pulledNote;
    const current = storeVersion(made);
    const buffer = read(made, "Kept.md");
    expect(buffer, "the buffer shows the edge").toContain("[[Shelf]]");
    expect(buffer, "the buffer shows the tag").toContain("\n  - a\n");
    // That release kept no record for an item no file was bound to.
    const back = await awayAndBack(
      pulledNote,
      () => {
        elsewhere.removeAbout();
        elsewhere.removeTag("a");
      },
      () => asStoreFromReleaseBeforeItemRecord(made),
    );
    expect(storeVersion(made), "the push upgraded the store").toBe(current);
    expect(back, "the pull took the edge line out").not.toContain("[[Shelf]]");
    expect(back, "the pull took the tag out").not.toContain("\n  - a\n");

    const mark = made.server.requests.length;
    put(made, "Kept.md", withBody(buffer, "Kept, mine"));
    const pushed = await made.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    // The witness is "makes the edge a buffer adds once the item moved past the version line its edge was removed under": a buffer's line no record shows taken out is made.
    expect(
      edgeCreates(made, mark),
      "the old buffer made again an edge removed after the upgrade",
    ).toEqual([]);
    expect(
      tagWrites(made, mark),
      "the old buffer made again a tag removed after the upgrade",
    ).toEqual([]);
    expect(heldEdges(edges)).toEqual([]);
    expect(
      sentUpdates(made).filter((sent) => sent.id === note),
      "the old buffer's edit never went",
    ).toHaveLength(1);
    expect(flagged(pushed, "behind")).toEqual(
      expect.arrayContaining([
        expect.stringMatching(/the “about” link to “Shelf”/),
        expect.stringMatching(/the tag “a”/),
      ]),
    );
  });

  it("removes an edge whose line a buffer takes out after its item came back, once the item is past the version it came back at", async () => {
    const pulledNote = await pulled("folder-edge-away-and-back-later");
    const { made, elsewhere, edges } = pulledNote;
    await awayAndBack(pulledNote, () => elsewhere.addAbout());
    elsewhere.editBody("Kept, later\n");
    expect((await made.folder.push()).ok).toBe(true);
    const later = read(made, "Kept.md");
    expect(later).toMatch(/^marfa_version: 2$/m);
    expect(later).toContain("[[Shelf]]");

    const mark = made.server.requests.length;
    put(made, "Kept.md", withBody(withoutAbout(later), "Kept, mine"));
    const pushed = await made.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(edgeDeletes(made, mark).map((request) => request.pathname)).toEqual([
      `/edges/${about.id}`,
    ]);
    expect(heldEdges(edges)).toEqual([]);
  });

  it("keeps an edge another client added before its item left the folder twice, when a buffer read before the edge was added is saved", async () => {
    const pulledNote = await pulled("folder-edge-away-twice");
    const { made, elsewhere, edges } = pulledNote;
    const buffer = read(made, "Kept.md");
    expect(buffer).not.toContain("Shelf");
    elsewhere.addAbout();
    expect((await made.folder.push()).ok).toBe(true);
    expect(read(made, "Kept.md"), "the pull wrote the edge line").toContain(
      "[[Shelf]]",
    );
    expect(await awayAndBack(pulledNote, () => {})).toContain("[[Shelf]]");
    expect(await awayAndBack(pulledNote, () => {})).toContain("[[Shelf]]");

    const mark = made.server.requests.length;
    put(made, "Kept.md", withBody(buffer, "Kept, mine"));
    const pushed = await made.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    // The witness is "removes an edge whose line a buffer takes out after its item came back, once the item is past the version it came back at".
    expect(
      edgeDeletes(made, mark),
      "the old buffer removed an edge it never showed",
    ).toEqual([]);
    expect(heldEdges(edges)).toEqual([`${note} about ${shelf}`]);
    expect(read(made, "Kept.md")).toContain("[[Shelf]]");
    expect(flagged(pushed, "behind")).toContainEqual(
      expect.stringMatching(/the “about” link to “Shelf”/),
    );
  });

  it("keeps a tag another client added after its item came back from the bin, when a buffer read before the item left the folder is saved", async () => {
    const pulledNote = await pulled("folder-tag-away-and-back");
    const { made, elsewhere } = pulledNote;
    const buffer = read(made, "Kept.md");
    expect(buffer).not.toContain("\n  - b\n");
    const back = await awayAndBack(pulledNote, () => elsewhere.addTag("b"));
    expect(back, "the pull wrote the tag").toContain("\n  - b\n");

    const mark = made.server.requests.length;
    put(made, "Kept.md", withBody(buffer, "Kept, mine"));
    const pushed = await made.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    // The witness is "removes a tag the file showed before its item left the folder, when a buffer read after it came back takes it out".
    expect(
      tagWrites(made, mark),
      "the old buffer took away a tag added while the item was away",
    ).toEqual([]);
    expect(
      sentUpdates(made).filter((sent) => sent.id === note),
      "the old buffer's edit never went",
    ).toHaveLength(1);
    expect(flagged(pushed)).toContainEqual(
      expect.stringMatching(
        /^Marfa didn't remove the tag “b”, because .*Make the change in Marfa, or edit the file's text, save, and make it again once the file updates\.$/,
      ),
    );
  });

  it("removes a tag the file showed before its item left the folder, when a buffer read after it came back takes it out", async () => {
    const pulledNote = await pulled("folder-tag-away-and-back-shown");
    const { made, elsewhere } = pulledNote;
    const back = await awayAndBack(pulledNote, () => elsewhere.addTag("b"));
    expect(back).toContain("\n  - a\n");

    const mark = made.server.requests.length;
    put(
      made,
      "Kept.md",
      withBody(back.replace("\n  - a\n", "\n"), "Kept, mine"),
    );
    const pushed = await made.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(
      tagWrites(made, mark).map(
        (request) => `${request.method} ${request.pathname}`,
      ),
    ).toEqual([`DELETE /items/${note}/tags/a`]);
  });
});

describe("an edge or tag line judging finds in an old buffer", () => {
  /** A pull takes `about Shelf` out under version 2; a buffer from version 1 that still shows it is saved, then saved again with the item's text, which a line standing for two buffers leaves to judging. */
  async function judgedSecondSave(label: string, own?: string, tagged = false) {
    const pulledNote = await pulled(label, [about], true);
    const { made, elsewhere } = pulledNote;
    if (tagged) {
      elsewhere.addTag("b");
      expect((await made.folder.push()).ok).toBe(true);
    }
    const stale = read(made, "Kept.md");
    expect(stale, "the buffer shows the edge").toContain("[[Shelf]]");
    if (tagged) {
      expect(stale, "the buffer shows the tag").toContain("\n  - b\n");
      elsewhere.removeTag("b");
    }
    elsewhere.removeAbout();
    elsewhere.editBody("Kept\n\nAdded elsewhere.\n");
    expect((await made.folder.push()).ok).toBe(true);
    const atTwo = read(made, "Kept.md");
    expect(atTwo).toMatch(/^marfa_version: 2$/m);
    expect(atTwo).not.toContain("[[Shelf]]");

    const mark = made.server.requests.length;
    put(made, "Kept.md", withBody(stale, "Kept, mine"));
    const first = await made.folder.push();
    expect(first.ok, JSON.stringify(first)).toBe(true);
    expect(judgedFlags(first)).toContainEqual(
      expect.stringMatching(/the “about” link to “Shelf”/),
    );
    const typed = tagged
      ? stale.replace("\n  - b\n", "\n  - b\n  - c\n")
      : stale;
    put(made, "Kept.md", withBody(typed, own ?? bodyOf(read(made, "Kept.md"))));
    const second = await made.folder.push();
    expect(second.ok, JSON.stringify(second)).toBe(true);
    return { ...pulledNote, atTwo, mark, second, stale };
  }

  function copyCreates(made: FolderHarness, mark: number) {
    return made.server.requests
      .slice(mark)
      .filter(
        (request) =>
          request.method === "POST" &&
          request.pathname === "/items" &&
          request.body.includes("conflicted_copy_of"),
      )
      .map((request) => JSON.parse(request.body) as { tags?: string[] });
  }

  it("does not make again a removed edge when a second save of the same old buffer is judged, and flags it", async () => {
    const { made, edges, mark, second } = await judgedSecondSave(
      "folder-edge-judged-second-save",
    );
    // The witness that judging makes a line the item lacks is "makes the tag a judged old buffer adds that no pull took out, and not one another client removed".
    expect(
      edgeCreates(made, mark),
      "judging made again an edge removed elsewhere",
    ).toEqual([]);
    expect(heldEdges(edges)).toEqual([]);
    expect(judgedFlags(second)).toContainEqual(
      expect.stringMatching(/the “about” link to “Shelf”/),
    );
  });

  it("gives a conflicted copy no edge line a pull took out of its original's file, when a second save of the same old buffer becomes the copy", async () => {
    const { made, edges, mark, second } = await judgedSecondSave(
      "folder-edge-judged-copy",
      "Kept, mine again",
    );
    const copies = made.server.requests
      .slice(mark)
      .filter(
        (request) =>
          request.method === "POST" &&
          request.pathname === "/items" &&
          request.body.includes("conflicted_copy_of"),
      );
    expect(copies, "the second save became a copy").not.toEqual([]);
    // The witness that a copy takes the lines its file shows is "keeps the edges a copy took from its original on a save of a buffer read before the copy was asked for, from a file left %s".
    expect(
      edgeCreates(made, mark).filter((body) =>
        body.includes(`"to_id":"${shelf}"`),
      ),
      "the copy took a line a pull took out of its original's file",
    ).toEqual([]);
    expect(heldEdges(edges).filter((edge) => edge.endsWith(shelf))).toEqual([]);
    expect(judgedFlags(second)).toContainEqual(
      expect.stringMatching(
        /^Marfa didn't add the “about” link to “Shelf”, because this file became a conflicted copy and still names the original item\. Make the change in Marfa\.$/,
      ),
    );
  });

  it("gives a conflicted copy no tag a pull took out of its original's file, when a second save of the same old buffer becomes the copy", async () => {
    const { made, mark, second } = await judgedSecondSave(
      "folder-tag-judged-copy",
      "Kept, mine again",
      true,
    );
    const asked = copyCreates(made, mark);
    expect(asked, "the second save became a copy").toHaveLength(1);
    // The witness: a tag the buffer adds, which no pull took out, goes on the copy's create.
    expect(asked[0]!.tags).toContain("c");
    expect(
      asked[0]!.tags,
      "the copy was asked for with a tag a pull took out of its original's file",
    ).not.toContain("b");
    expect(judgedFlags(second)).toContainEqual(
      expect.stringMatching(
        /add the tag “b”, because this file became a conflicted copy and still names the original item\. Make the changes? in Marfa\.$/,
      ),
    );
  });

  it("gives a conflicted copy no edge line a pull took out of its original's file, when a later save of the same old buffer names the original after it is purged", async () => {
    const { made, edges, elsewhere, mark, stale } = await judgedSecondSave(
      "folder-edge-judged-copy-purged",
      "Kept, mine again",
    );
    expect(
      copyCreates(made, mark),
      "the second save became a copy",
    ).toHaveLength(1);
    const copyFile = readdirSync(made.dir).find(
      (path) =>
        path.endsWith(".md") && read(made, path).includes("Kept, mine again"),
    );
    expect(copyFile, "the person's file is the copy's").toBeDefined();
    elsewhere.trash();
    elsewhere.purge();
    expect((await made.folder.push()).ok).toBe(true);

    const purged = made.server.requests.length;
    put(made, copyFile!, withBody(stale, "Kept, mine at last"));
    const pushed = await made.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    // The witness that a save naming the original adds a line the copy lacks is "keeps the edges a copy took from its original on a save of a buffer read before the copy was asked for, from a file left %s".
    expect(
      edgeCreates(made, purged).filter((body) =>
        body.includes(`"to_id":"${shelf}"`),
      ),
      "the copy took a line a pull took out of its purged original's file",
    ).toEqual([]);
    expect(heldEdges(edges).filter((edge) => edge.endsWith(shelf))).toEqual([]);
  });

  it("deletes no edge another client added under a version line after a judged save, when a buffer read at that line before the edge was added is saved", async () => {
    const { made, elsewhere, edges } = await judgedSecondSave(
      "folder-edge-judged-then-later",
    );
    const judged = read(made, "Kept.md");
    expect(judged, "the buffer shows no later edge").not.toContain("[[Later]]");
    elsewhere.addLater();
    expect((await made.folder.push()).ok).toBe(true);
    const withLater = read(made, "Kept.md");
    expect(withLater, "the pull wrote the edge line").toContain("[[Later]]");
    const line = withLater.match(/^marfa_version: (\d+)$/m)![1];
    expect(judged, "the buffer carries the line the pull wrote under").toMatch(
      new RegExp(`^marfa_version: ${line}$`, "m"),
    );

    const mark = made.server.requests.length;
    put(made, "Kept.md", withBody(judged, "Kept, mine after judging"));
    const pushed = await made.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    // The witness that a buffer's lack of a line it showed deletes the edge is "deletes the edge whose line a buffer takes out after the file showed it under an earlier version line".
    expect(
      edgeDeletes(made, mark),
      "a buffer that never showed the edge deleted it",
    ).toEqual([]);
    expect(heldEdges(edges)).toEqual([`${note} about ${laterShelf}`]);
    expect(flagged(pushed, "behind")).toContainEqual(
      expect.stringMatching(/the “about” link to “Later”/),
    );
  });

  it("does not make again a removed edge when a file showing its line comes back after its binding ended and is judged as its item", async () => {
    const pulledNote = await pulled("folder-edge-readopted", [about]);
    const { made, elsewhere, edges } = pulledNote;
    const stale = read(made, "Kept.md");
    elsewhere.removeAbout();
    elsewhere.editBody("Kept\n\nAdded elsewhere.\n");
    expect((await made.folder.push()).ok).toBe(true);
    const atTwo = read(made, "Kept.md");
    expect(atTwo).not.toContain("[[Shelf]]");
    endBinding(made, "Kept.md");

    const mark = made.server.requests.length;
    put(made, "Kept.md", withBody(stale, bodyOf(atTwo)));
    const pushed = await made.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(
      edgeCreates(made, mark),
      "adopting the file made again an edge removed elsewhere",
    ).toEqual([]);
    expect(heldEdges(edges)).toEqual([]);
    expect(judgedFlags(pushed)).toContainEqual(
      expect.stringMatching(/the “about” link to “Shelf”/),
    );
  });

  it("makes the tag a judged old buffer adds that no pull took out, and not one another client removed", async () => {
    const pulledNote = await pulled("folder-tag-readopted");
    const { made, elsewhere } = pulledNote;
    const stale = read(made, "Kept.md");
    expect(stale, "the buffer shows the tag").toContain("\n  - a\n");
    elsewhere.removeTag("a");
    elsewhere.editBody("Kept\n\nAdded elsewhere.\n");
    expect((await made.folder.push()).ok).toBe(true);
    const atTwo = read(made, "Kept.md");
    expect(atTwo).not.toContain("\n  - a\n");
    endBinding(made, "Kept.md");

    const mark = made.server.requests.length;
    put(
      made,
      "Kept.md",
      withBody(
        stale.replace("\n  - a\n", "\n  - a\n  - typed\n"),
        bodyOf(atTwo),
      ),
    );
    const pushed = await made.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(
      tagWrites(made, mark).map(
        (request) => `${request.method} ${request.pathname}`,
      ),
      "judging added back a tag another client removed, or not the one typed",
    ).toEqual([`POST /items/${note}/tags`]);
    expect(tagWrites(made, mark).map((request) => request.body)).toContainEqual(
      expect.stringContaining("typed"),
    );
    expect(judgedFlags(pushed)).toContainEqual(
      expect.stringMatching(/the tag “a”/),
    );
  });

  it("removes no edge, tag or state of a conflicted copy on a later save of a buffer naming the original, when the copy came from a save whose base the server refused, and says to make the change in Marfa", async () => {
    const { made, edges, door } = await pulled("folder-copy-adds-only", [
      about,
    ]);
    const first = read(made, "Kept.md");
    expect(first).toMatch(/^marfa_version: 1$/m);
    expect(first).toContain("[[Shelf]]");
    expect(first).toContain("\n  - a\n");
    // Another client edits the text, and the server no longer holds version 1, so it refuses the save's base.
    const row = door().rows.get(note)!;
    door().rows.set(note, {
      ...row,
      version: 2,
      properties: { ...row.properties, body: "Kept\n\nAdded elsewhere.\n" },
    });
    const mark = made.server.requests.length;
    put(made, "Kept.md", withBody(first, "Kept, mine"));
    let pushed = await made.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    const [asked] = made.server.requests
      .slice(mark)
      .filter(
        (request) =>
          request.method === "POST" &&
          request.pathname === "/items" &&
          request.body.includes("conflicted_copy_of"),
      )
      .map((request) => JSON.parse(request.body) as { id: string });
    expect(asked, "the save became a conflicted copy").toBeDefined();
    const copy = asked!.id;
    expect(heldEdges(edges)).toContain(`${copy} about ${shelf}`);
    expect(door().rows.get(copy)?.tags).toContain("a");
    const placed = readdirSync(made.dir)
      .filter((name) => name.endsWith(".md"))
      .find((name) => read(made, name).includes(`marfa_id: ${copy}`));
    expect(placed, "the copy has a file").toBeDefined();

    // In the editor, which followed the file to where the folder placed the copy, the person takes out the link and
    // the tag and archives, in a buffer that still names the note at version 1.
    const later = withoutAbout(first)
      .replace("\n  - a\n", "\n")
      .replace("type: core.note", "state: archived\ntype: core.note");
    expect(later).toMatch(/^state: archived$/m);
    put(made, placed!, withBody(later, "Kept, mine, more"));
    pushed = await made.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(door().rows.get(copy)?.properties.body).toBe("Kept, mine, more\n");
    expect(
      edgeDeletes(made, mark),
      "a save naming the original deleted the link the server gave the copy",
    ).toEqual([]);
    expect(
      tagWrites(made, mark).filter((request) => request.method === "DELETE"),
      "a save naming the original removed a tag of the copy",
    ).toEqual([]);
    expect(
      made.server.requests
        .slice(mark)
        .filter((request) => request.pathname.endsWith("/transition")),
      "a save naming the original moved the copy's state",
    ).toEqual([]);
    // The witness: the copy still holds the link and the tag the save took out.
    expect(heldEdges(edges)).toContain(`${copy} about ${shelf}`);
    expect(door().rows.get(copy)?.tags).toContain("a");
    expect(
      pushed.ok &&
        pushed.value.scan.flagged
          .filter((file) => file.path === placed && file.flag === "behind")
          .map((file) => file.reason),
    ).toEqual(
      expect.arrayContaining([
        "Marfa didn't remove the “about” link to “Shelf”, because this file became a conflicted copy and still names the original item. Make the change in Marfa.",
        "Marfa didn't remove the tag “a” or change the state to archived, because this file became a conflicted copy and still names the original item. Make the changes in Marfa.",
      ]),
    );
  });
});

describe("an edge line a save on this device wrote", () => {
  it("keeps the edge a save made, flagged, when a save of a buffer read before it at the same version line lacks its line", async () => {
    const { made, edges } = await pulled("folder-edge-saved-then-old");
    const buffer = read(made, "Kept.md");
    expect(buffer).toMatch(/^marfa_version: 1$/m);
    put(
      made,
      "Kept.md",
      buffer.replace(
        /^marfa_version: 1\n/m,
        (line) => `${line}about: "[[Shelf]]"\n`,
      ),
    );
    let pushed = await made.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(sentEdgeWrites(made)).toEqual([`create ${note} about ${shelf}`]);
    expect(read(made, "Kept.md")).toMatch(/^marfa_version: 1$/m);

    const mark = made.server.requests.length;
    put(made, "Kept.md", withBody(buffer, "Kept, mine"));
    pushed = await made.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    // The witness is "deletes the edge whose line a buffer takes out after the file showed it under an earlier version line".
    expect(
      edgeDeletes(made, mark),
      "a buffer read before the save removed the edge the save made",
    ).toEqual([]);
    expect(heldEdges(edges)).toEqual([`${note} about ${shelf}`]);
    expect(read(made, "Kept.md")).toContain("[[Shelf]]");
    expect(flagged(pushed)).toContainEqual(
      expect.stringMatching(/the “about” link to “Shelf”/),
    );
  });

  it("keeps a tag a save added, flagged, when a save of a buffer read before it at the same version line lacks it, before the server answers the first save", async () => {
    let answering = false;
    const { made } = await pulled("folder-tag-saved-then-old", [], false, {
      busy: () =>
        answering
          ? undefined
          : refusal(503, "unavailable", "The fixture's server is busy"),
    });
    const buffer = read(made, "Kept.md");
    expect(buffer).toMatch(/^marfa_version: 1$/m);
    expect(buffer).toContain("\n  - a\n");
    put(made, "Kept.md", buffer.replace("\n  - a\n", "\n  - a\n  - b\n"));
    let pushed = await made.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(read(made, "Kept.md")).toMatch(/^marfa_version: 1$/m);

    put(made, "Kept.md", withBody(buffer, "Kept, mine"));
    pushed = await made.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    answering = true;
    const mark = made.server.requests.length;
    expect((await made.folder.push()).ok).toBe(true);
    // The witness is "removes a tag the file showed before its item left the folder, when a buffer read after it came back takes it out".
    expect(
      tagWrites(made, mark).filter((request) => request.method === "DELETE"),
      "a buffer read before the save removed the tag the save added",
    ).toEqual([]);
    expect(
      tagWrites(made, mark).filter((request) => request.method === "POST"),
      "the save's tag never went",
    ).toHaveLength(1);
    expect(flagged(pushed, "behind")).toContainEqual(
      expect.stringMatching(/the tag “b”/),
    );
  });

  it("sends the tag and edge changes it held at one version once they are made again after a save that changes the text moves the file to a new version, and not in that save", async () => {
    const { made, edges } = await pulled("folder-own-reversal-text-route");
    const first = read(made, "Kept.md");
    expect(first).toMatch(/^marfa_version: 1$/m);
    put(
      made,
      "Kept.md",
      first
        .replace("\n  - a\n", "\n  - a\n  - b\n")
        .replace(
          /^marfa_version: 1\n/m,
          (line) => `${line}about: "[[Shelf]]"\n`,
        ),
    );
    expect((await made.folder.push()).ok).toBe(true);
    const added = read(made, "Kept.md");
    expect(added).toMatch(/^marfa_version: 1$/m);
    expect(added).toContain("\n  - b\n");
    expect(added).toContain("[[Shelf]]");
    expect(heldEdges(edges)).toEqual([`${note} about ${shelf}`]);
    const [madeEdge] = [...edges.edges.values()]
      .filter((edge) => edge.edge_type === "about")
      .map((edge) => edge.id);
    const reversed = (text: string) =>
      withoutAbout(text).replace("\n  - b\n", "\n");

    // Taking out what the save added, at the same version, is what a buffer read before that save shows.
    let mark = made.server.requests.length;
    put(made, "Kept.md", reversed(added));
    let pushed = await made.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(edgeDeletes(made, mark)).toEqual([]);
    expect(
      tagWrites(made, mark).filter((request) => request.method === "DELETE"),
    ).toEqual([]);
    expect(flagged(pushed, "behind")).toEqual(
      expect.arrayContaining([
        "Marfa didn't remove the tag “b”, because it can't tell this file apart from an older copy of it. Make the change in Marfa, or edit the file's text, save, and make it again once the file updates.",
        "Marfa didn't remove the “about” link to “Shelf”, because it can't tell this file apart from an older copy of it. Make the change in Marfa, or edit the file's text, save, and make it again once the file updates.",
      ]),
    );

    // The same change in the save that changes the text is judged at the old version too.
    mark = made.server.requests.length;
    put(made, "Kept.md", withBody(reversed(added), "Kept, edited"));
    pushed = await made.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(
      JSON.stringify(sentUpdates(made).at(-1)?.body),
      "the text went",
    ).toContain("Kept, edited");
    expect(edgeDeletes(made, mark)).toEqual([]);
    expect(
      tagWrites(made, mark).filter((request) => request.method === "DELETE"),
    ).toEqual([]);
    expect((await made.folder.push()).ok).toBe(true);
    const updated = read(made, "Kept.md");
    expect(updated, "the file updated").toMatch(/^marfa_version: 2$/m);
    expect(updated).toContain("\n  - b\n");
    expect(updated).toContain("[[Shelf]]");

    mark = made.server.requests.length;
    put(made, "Kept.md", reversed(updated));
    pushed = await made.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(edgeDeletes(made, mark).map((request) => request.pathname)).toEqual([
      `/edges/${madeEdge}`,
    ]);
    expect(
      tagWrites(made, mark).map(
        (request) => `${request.method} ${request.pathname}`,
      ),
    ).toEqual([`DELETE /items/${note}/tags/b`]);
    expect(heldEdges(edges)).toEqual([]);
    expect(flagged(pushed, "behind")).toEqual([]);
  });

  it("deletes the edge whose line a buffer takes out of the file its item's first pull wrote", async () => {
    const { made, edges } = await pulled("folder-edge-first-pull", [about]);
    const shown = read(made, "Kept.md");
    expect(shown).toContain("[[Shelf]]");
    expect(shown).toMatch(/^marfa_version: 1$/m);

    const mark = made.server.requests.length;
    put(made, "Kept.md", withBody(withoutAbout(shown), "Kept, mine"));
    const pushed = await made.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(edgeDeletes(made, mark).map((request) => request.pathname)).toEqual([
      `/edges/${about.id}`,
    ]);
    expect(heldEdges(edges)).toEqual([]);
  });
});

describe("an edge line in a file an earlier release bound", () => {
  it("removes the edge whose line a buffer read after an upgrade from a release with no edge record takes out, at once", async () => {
    const { made, edges } = await pulled("folder-edge-earlier-build", [about]);
    const current = storeVersion(made);
    asStoreFromReleaseBeforeItemRecord(made);
    const shown = read(made, "Kept.md");
    expect(shown).toContain("[[Shelf]]");
    expect(shown).toMatch(/^marfa_version: 1$/m);

    const mark = made.server.requests.length;
    put(made, "Kept.md", withBody(withoutAbout(shown), "Kept, mine"));
    const pushed = await made.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(storeVersion(made), "the push upgraded the store").toBe(current);
    expect(edgeDeletes(made, mark).map((request) => request.pathname)).toEqual([
      `/edges/${about.id}`,
    ]);
    expect(heldEdges(edges)).toEqual([]);
    expect(flagged(pushed, "behind")).toEqual([]);
  });
});

describe("a tag line in a file an earlier release bound", () => {
  it("removes the tag a buffer read after an upgrade from a release with no edge record takes out, at once", async () => {
    const { made } = await pulled("folder-tag-earlier-build");
    const current = storeVersion(made);
    asStoreFromReleaseBeforeItemRecord(made);
    const shown = read(made, "Kept.md");
    expect(shown).toContain("\n  - a\n");
    expect(shown).toMatch(/^marfa_version: 1$/m);

    const mark = made.server.requests.length;
    put(made, "Kept.md", shown.replace("\n  - a\n", "\n"));
    const pushed = await made.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(storeVersion(made), "the push upgraded the store").toBe(current);
    expect(
      tagWrites(made, mark).map(
        (request) => `${request.method} ${request.pathname}`,
      ),
    ).toEqual([`DELETE /items/${note}/tags/a`]);
    expect(flagged(pushed, "behind")).toEqual([]);
  });
});

describe("a tag line under the version line a pull last wrote", () => {
  it("does not add again a tag a pull took out under the same version line, when a buffer read before that pull still shows it", async () => {
    const { made, elsewhere } = await pulled("folder-tag-taken-out-same-line");
    const before = read(made, "Kept.md");
    expect(before).toContain("\n  - a\n");
    elsewhere.removeTag("a");
    expect((await made.folder.push()).ok).toBe(true);
    const shown = read(made, "Kept.md");
    expect(shown).not.toContain("\n  - a\n");
    expect(shown).toMatch(/^marfa_version: 1$/m);

    const mark = made.server.requests.length;
    // The witness: tag c, which no pull took out, is added from the same buffer.
    put(made, "Kept.md", before.replace("\n  - a\n", "\n  - a\n  - c\n"));
    const pushed = await made.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(
      tagWrites(made, mark).map(
        (request) => `${request.method} ${request.body}`,
      ),
    ).toEqual([`POST ${JSON.stringify({ tags: ["c"] })}`]);
    expect(judgedFlags(pushed)).toContainEqual(
      expect.stringMatching(
        /^Marfa didn't add the tag “a”, because it can't tell this file apart from an older copy of it\./,
      ),
    );
  });
});

describe("an edge line a buffer never showed, while a folder watch runs", () => {
  async function watchedUntil(
    watch: ReturnType<FolderHarness["folder"]["watch"]>,
    made: FolderHarness,
    shows: (text: string) => boolean,
    why: string,
  ) {
    await vi.waitFor(
      () =>
        expect(shows(read(made, "Kept.md")), `${why}\n${watch.stderr}`).toBe(
          true,
        ),
      { timeout: 20_000, interval: 50 },
    );
  }

  it("keeps the edge a running watch pulled under a buffer's version line, and flags it, when that buffer is saved", async () => {
    const {
      made,
      elsewhere,
      edges,
      watch: start,
    } = await pulled("folder-edge-old-buffer-watched");
    const buffer = read(made, "Kept.md");
    expect(buffer).not.toContain("Shelf");
    const watch = start();
    try {
      await vi.waitFor(() => expect(watch.stderr).toContain("watching"), {
        timeout: 20_000,
        interval: 50,
      });
      elsewhere.addAbout();
      await watchedUntil(
        watch,
        made,
        (text) => text.includes("[[Shelf]]"),
        "the watch never pulled the edge line",
      );
      expect(read(made, "Kept.md")).toMatch(/^marfa_version: 1$/m);
      const mark = made.server.requests.length;
      put(made, "Kept.md", withBody(buffer, "Kept, mine"));
      await vi.waitFor(
        () =>
          expect(
            sentUpdates(made).filter((sent) => sent.id === note),
            watch.stderr,
          ).toHaveLength(1),
        { timeout: 20_000, interval: 50 },
      );
      await watchedUntil(
        watch,
        made,
        (text) => text.includes("Kept, mine") && text.includes("[[Shelf]]"),
        "the edge line did not come back into the file",
      );
      await vi.waitFor(
        () => expect(watch.stdout).toMatch(/the “about” link to “Shelf”/),
        { timeout: 20_000, interval: 50 },
      );
      // The rewrite follows the push that carried the edit, so any edge removal had gone by now; the witness is the next test.
      expect(
        edgeDeletes(made, mark),
        "the old buffer removed an edge it never showed",
      ).toEqual([]);
      expect(heldEdges(edges)).toEqual([`${note} about ${shelf}`]);
      expect(watch.running(), watch.stderr).toBe(true);
    } finally {
      await watch.stop();
    }
  }, 60_000);
  it("deletes the edge whose line a buffer takes out while a running watch follows the file, once the file showed it under an earlier version line", async () => {
    const {
      made,
      elsewhere,
      edges,
      watch: start,
    } = await pulled("folder-edge-shown-earlier-watched");
    const watch = start();
    try {
      await vi.waitFor(() => expect(watch.stderr).toContain("watching"), {
        timeout: 20_000,
        interval: 50,
      });
      elsewhere.addAbout();
      await watchedUntil(
        watch,
        made,
        (text) => text.includes("[[Shelf]]"),
        "the watch never pulled the edge line",
      );
      elsewhere.editBody("Kept, later\n");
      await watchedUntil(
        watch,
        made,
        (text) => /^marfa_version: 2$/m.test(text),
        "the watch never pulled the later version",
      );
      const shown = read(made, "Kept.md");
      expect(shown).toContain("[[Shelf]]");
      const mark = made.server.requests.length;
      put(made, "Kept.md", withBody(withoutAbout(shown), "Kept, mine"));
      await vi.waitFor(
        () =>
          expect(
            edgeDeletes(made, mark).map((request) => request.pathname),
            watch.stderr,
          ).toEqual([`/edges/${about.id}`]),
        { timeout: 20_000, interval: 50 },
      );
      expect(heldEdges(edges)).toEqual([]);
      expect(watch.running(), watch.stderr).toBe(true);
    } finally {
      await watch.stop();
    }
  }, 60_000);
});

describe("an edge line in a file whose item a create was answered with", () => {
  /** `Kept.md` shows `about Shelf` from its first write and gains `about Later` under the same version line after `buffer` was read. A new file's create is answered with the note where `withTheNote`, which joins the two records; the new file is then removed so the note's own file is the one judged. */
  async function answered(label: string, withTheNote: boolean) {
    let answering = false;
    let opened: FolderDoor | undefined;
    const pulledNote = await pulled(label, [about], true, {
      creating: (answer) => {
        if (!answering || opened === undefined) return answer;
        return answers.created(opened.wire(note));
      },
    });
    const { made, elsewhere, door } = pulledNote;
    opened = door();
    const buffer = read(made, "Kept.md");
    expect(buffer).toContain("[[Shelf]]");
    expect(buffer).not.toContain("[[Later]]");
    expect(buffer).toMatch(/^marfa_version: 1$/m);
    elsewhere.addLater();
    expect((await made.folder.push()).ok).toBe(true);
    const pulledText = read(made, "Kept.md");
    expect(pulledText, "the pull wrote the edge line").toContain("[[Later]]");
    expect(pulledText, "under the buffer's version line").toMatch(
      /^marfa_version: 1$/m,
    );
    answering = withTheNote;
    const mark = made.server.requests.length;
    put(made, "New.md", '---\ntitle: New\nabout: ["[[Shelf]]"]\n---\nNew\n');
    const created = await made.folder.push();
    expect(created.ok, JSON.stringify(created)).toBe(true);
    answering = false;
    const creates = made.server.requests
      .slice(mark)
      .filter(
        (request) => request.method === "POST" && request.pathname === "/items",
      );
    expect(creates, "the new file's create was sent").toHaveLength(1);
    const asked = JSON.parse(creates[0]?.body ?? "{}") as { id?: string };
    expect(asked.id, "the create named an id of its own").not.toBe(note);
    // The answered create binds New.md to the note as well, and a scan claims that binding ahead of Kept.md, so the save would be a copy.
    rmSync(join(made.dir, "New.md"));
    const cleared = await made.folder.push();
    expect(cleared.ok, JSON.stringify(cleared)).toBe(true);
    expect(
      read(made, "Kept.md"),
      "the note's own file still holds the pull",
    ).toBe(pulledText);
    return { ...pulledNote, buffer };
  }

  function withoutShelf(text: string): string {
    return text
      .replace(/^ {2}- "\[\[Shelf\]\]"\n/m, "")
      .replace(/"\[\[Shelf\]\]", /, "");
  }

  function savedBuffer(buffer: string): string {
    const saved = withoutShelf(buffer);
    expect(saved).toMatch(/^marfa_version: 1$/m);
    expect(saved).not.toContain("[[Shelf]]");
    expect(saved).not.toContain("[[Later]]");
    return withBody(saved, "Kept, mine");
  }

  // The server never answers a folder's create with another item: this holds the device to its defence.
  it("deletes no edge a buffer at the item's version line lacks, when a new file's create is answered with the item and that buffer is saved", async () => {
    const { made, edges, buffer } = await answered(
      "folder-edge-answered-joined",
      true,
    );
    const mark = made.server.requests.length;
    put(made, "Kept.md", savedBuffer(buffer));
    const pushed = await made.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    // The witness that the same save deletes the edge where the records are not joined is the next test.
    expect(
      edgeDeletes(made, mark),
      "a buffer of the joined record's version line deleted an edge",
    ).toEqual([]);
    expect(heldEdges(edges)).toEqual(
      [`${note} about ${laterShelf}`, `${note} about ${shelf}`].sort(),
    );
    expect(
      made.server.requests
        .slice(mark)
        .filter((request) => request.body.includes("conflicted_copy_of")),
      "the save was kept as a copy",
    ).toEqual([]);
    expect(
      made.server.requests
        .slice(mark)
        .filter(
          (request) =>
            request.method === "PATCH" && request.pathname === `/items/${note}`,
        ),
      "the save was not judged as the note's own file",
    ).toHaveLength(1);
    expect(flagged(pushed, "behind")).toEqual([
      "Marfa didn't remove the “about” link to “Shelf”, because it doesn't have a full record of this version of the file, so it can't tell the file apart from an older copy of it. Make the change in Marfa, or edit the file's text, save, and make it again once the file updates.",
    ]);
    const written = read(made, "Kept.md");
    expect(written).toContain("Kept, mine");
    expect(written).toContain(`marfa_id: ${note}`);
    expect(written).toMatch(/^marfa_version: 1$/m);
  });

  it("deletes the edge whose line a buffer takes out after the item's first write showed it, when a new file's create is answered with an item of its own", async () => {
    const { made, edges, buffer } = await answered(
      "folder-edge-answered-own",
      false,
    );
    const mark = made.server.requests.length;
    put(made, "Kept.md", savedBuffer(buffer));
    const pushed = await made.folder.push();
    expect(pushed.ok, JSON.stringify(pushed)).toBe(true);
    expect(edgeDeletes(made, mark).map((request) => request.target)).toEqual([
      `/edges/${about.id}`,
    ]);
    expect(
      heldEdges(edges).filter((held) => held.startsWith(`${note} `)),
    ).toEqual([`${note} about ${laterShelf}`]);
    expect(flagged(pushed, "behind")).toEqual([
      expect.stringMatching(
        /^Marfa didn't remove the “about” link to “Later”, because .*Make the change in Marfa, or edit the file's text, save, and make it again once the file updates\.$/,
      ),
    ]);
  });
});
